//! Human manager lifecycle commands carry explicit owner/controller versions.
//! Successor snapshots are sealed through the same durable artifact protocol.
use crate::{
    concurrency::*,
    controller_definitions::{controller_definition, controller_definition_on},
    governance::record,
    material_commands::{material_project, stable_object_id},
    platform_facts::{one, restored},
    runtime_adoption::ResumeRuntime,
    work_owners::WorkOwnerFacts,
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::version,
    *,
};
impl Engine {
    fn attribute_controller_input(
        &self,
        commit: &mut WorkflowCommit<'_>,
        input_id: &str,
    ) -> Result<Value> {
        let payload = &commit.command.payload;
        let original_command_id = text(payload, "original_command_id")?;
        require(
            stable_object_id(
                self.store.as_ref(),
                &original_command_id,
                "controller-input",
            )? == input_id,
            "来源证据与原提交不匹配",
        )?;
        let selected = one(self.store.as_ref(), "governance", input_id)?;
        let input = restored(self, &selected)?;
        require(
            input.r#type == "controller_input"
                && input.data["actor"]["kind"] == "human"
                && input.data["consumed"] == true
                && input.data["message_source"].is_null(),
            "只能补录已派发且缺少来源的原聊天输入",
        )?;
        if commit.command.expected_revision != Some(selected.revision) {
            return Err(err("revision_conflict", "聊天原输入的版本已变化"));
        }
        let name = controller_message_agent_name(&payload["message_source"])?;
        let evidence = text(payload, "evidence")?;
        require(
            !evidence.trim().is_empty() && evidence.chars().count() <= 256,
            "补录来源需要有效的原提交证据",
        )?;
        let base_id = crate::conversations::controller_input_attribution_id(input_id);
        let supersedes = payload["supersedes"].as_str().map(str::to_owned);
        let attribution_id = if let Some(prior_id) = &supersedes {
            require(prior_id == &base_id, "身份更正必须引用本消息的原来源记录")?;
            let prior = one(self.store.as_ref(), "governance", prior_id)?;
            require(
                prior.value.as_ref().is_some_and(|row| {
                    row["type"] == "controller_input_attribution"
                        && row["definition_id"] == input_id
                        && row["immutable"] == true
                        && row["data"]["original_command_id"] == original_command_id
                }),
                "原来源记录与提交不匹配",
            )?;
            commit.witness([version(&prior)])?;
            crate::conversations::controller_input_identity_id(input_id)
        } else {
            base_id
        };
        let mut attribution = record(
            "controller_input_attribution",
            input.id.clone(),
            input.scope,
            "历史聊天消息来源".into(),
            if supersedes.is_some() { 2 } else { 1 },
            supersedes,
            json!({"message_source":{"kind":"agent","name":name},"original_command_id":original_command_id,"evidence":evidence}),
            true,
        );
        attribution.id = attribution_id;
        commit.witness([version(&selected)])?;
        commit.insert_record(&attribution)?;
        Ok(
            json!({"id":attribution.id,"input_id":input_id,"message_source":attribution.data["message_source"]}),
        )
    }

    pub(crate) fn prepare_controller_restart(
        &self,
        commit: &mut WorkflowCommit<'_>,
        controller: &mut WorkflowController,
        root: Option<(&str, &ConfiguredWorkflowInstance)>,
        catalog: &ProjectState,
        payload: &Value,
    ) -> Result<(WorkflowController, Option<(ArtifactSeal, String)>)> {
        let mut payload = payload.clone();
        for (key, value) in [
            ("role_ref", controller.role_ref.as_str()),
            ("agent_ref", controller.agent_revision_id.as_str()),
            (
                "harness_permission_ref",
                controller.harness_permission_ref.as_str(),
            ),
        ] {
            if payload.get(key).is_none() {
                payload[key] = json!(value);
            }
        }
        if controller.planning.is_some() {
            // No workflow says yet how long a turn may take: the request that is planned did.
            payload["budget"] = json!(AgentSchedulingBudget {
                max_turns_per_wakeup: controller.policy.max_turns_per_wakeup,
                max_tool_calls_per_turn: controller.policy.max_tool_calls_per_turn,
                timeout_seconds: controller.policy.timeout_seconds,
            });
        }
        let mut next = controller_definition_on(
            catalog,
            &controller.project_id,
            &controller.owner_id,
            root,
            controller.workspace_only,
            &payload,
            self.project_orchestrator_role(&controller.project_id)?
                .as_deref(),
            controller
                .planning
                .is_some()
                .then(|| controller.role_runtime_binding.clone()),
        )?;
        if let Some(request) = &controller.planning {
            require(
                next.agent_revision_id == controller.agent_revision_id
                    && next.role_ref == controller.role_ref
                    && next.harness_permission_ref == controller.harness_permission_ref
                    && next.policy_digest == controller.policy_digest,
                "规划会话不能改派或扩权，请先取消后重新发起",
            )?;
            let mut refreshed = crate::auto_planning::renewed_planning(catalog, request)?;
            refreshed["expires_at"] = json!(now() + next.policy.timeout_seconds * 3000);
            next.planning = Some(refreshed);
        }
        next.epoch = controller.epoch + 1;
        next.checkpoint = controller.checkpoint.clone();
        // Wakeup cursors remain monotonic across restarts of the same Controller ID.
        next.event_cursor = controller.event_cursor;
        let handoff = self.prepare_controller_handoff(commit, controller)?;
        next.predecessor_session_id = controller.predecessor_session_id.clone();
        next.snapshot_id = controller.snapshot_id.clone();
        Ok((next, handoff))
    }

    pub(crate) fn prepare_controller_turn_cancellation(
        &self,
        commit: &mut WorkflowCommit<'_>,
        controller: &WorkflowController,
    ) -> Result<()> {
        if let Some(sid) = &controller.session_id {
            let active = one(self.store.as_ref(), "session_active_turns", sid)?;
            commit.witness([version(&active)])?;
            for raw in active
                .value
                .as_ref()
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                require(raw["session_id"] == *sid, "原经理轮次归属不符")?;
                let revision = raw["revision"]
                    .as_u64()
                    .ok_or_else(|| err("storage", "原经理轮次版本缺失"))?;
                let key = ResourceKey::new("turn", text(raw, "id")?);
                commit.witness([ResourceVersion {
                    resource: key.clone(),
                    revision,
                }])?;
                if raw["cancel_requested"] != true {
                    let mut next = raw.clone();
                    next["cancel_requested"] = json!(true);
                    next["revision"] = json!(revision + 1);
                    if raw["status"] == "queued" {
                        next["status"] = json!("cancelled");
                        next["finished"] = json!(now());
                    }
                    commit.change(ResourceChange {
                        resource: key,
                        value: next,
                    })?;
                }
            }
        }
        Ok(())
    }
    pub(crate) fn prepare_controller_lease(
        &self,
        commit: &mut WorkflowCommit<'_>,
        id: &str,
        controller: &WorkflowController,
        active: bool,
    ) -> Result<()> {
        let selected = one(self.store.as_ref(), "orchestration_lease", id)?;
        commit.witness([version(&selected)])?;
        let lease = OrchestrationLease {
            id: id.into(),
            controller_id: id.into(),
            owner_id: controller.owner_id.clone(),
            root_instance_id: if active {
                controller.root_instance_id.clone()
            } else {
                None
            },
            epoch: controller.epoch,
            expires_at: if active {
                now() + controller.policy.timeout_seconds * 1000
            } else {
                now()
            },
        };
        commit.change(ResourceChange {
            resource: selected.resource,
            value: json!(lease),
        })
    }
    pub(crate) fn controller_instance_current(
        &self,
        controller: &WorkflowController,
    ) -> Result<(bool, ReadSet)> {
        let (current, reads, _) = self.controller_instance_session(controller)?;
        Ok((current, reads))
    }
    pub(crate) fn controller_instance_session(
        &self,
        controller: &WorkflowController,
    ) -> Result<(bool, ReadSet, Option<Session>)> {
        let catalog = self.store.configuration_snapshot()?;
        let mut reads = ReadSet::new(vec![ResourceVersion {
            resource: ResourceKey::new("catalog_clock", "configuration"),
            revision: catalog.revision,
        }])?;
        let Some(sid) = &controller.session_id else {
            return Ok((true, reads, None));
        };
        let selected = one(self.store.as_ref(), "session", sid)?;
        reads = reads.merge([version(&selected)])?;
        let session: Session = serde_json::from_value(
            self.store.restore_runtime_value(
                selected
                    .value
                    .as_ref()
                    .ok_or_else(|| err("not_found", "原经理会话缺失"))?,
            )?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let Some(instance) = session
            .runtime_binding
            .as_ref()
            .and_then(|b| b.agent_configuration.as_ref())
            .and_then(|a| catalog.record(&a.agent_instance_id))
        else {
            return Ok((false, reads, None));
        };
        Ok((
            !configuration_retired(&catalog.state, instance) && catalog.is_head(instance),
            reads,
            Some(session),
        ))
    }
    fn prepare_controller_handoff(
        &self,
        commit: &mut WorkflowCommit<'_>,
        controller: &mut WorkflowController,
    ) -> Result<Option<(ArtifactSeal, String)>> {
        let Some(sid) = &controller.session_id else {
            return Ok(None);
        };
        let selected = one(self.store.as_ref(), "session", sid)?;
        let session: Session = serde_json::from_value(
            self.store.restore_runtime_value(
                selected
                    .value
                    .as_ref()
                    .ok_or_else(|| err("not_found", "原经理会话缺失"))?,
            )?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let owner = WorkOwnerFacts::read(self.store.as_ref(), &controller.owner_id)?;
        let source_owner = if matches!(owner.work_reference(), WorkReference::Entity { .. }) {
            let source = one(
                self.store.as_ref(),
                "governance",
                &format!("formal-session-source:{sid}"),
            )?;
            let matched = source.value.as_ref().is_some_and(|row| {
                row["type"] == "controller_session"
                    && row["data"]["work_owner"] == json!(owner.work_reference())
                    && session.owner_id == controller.project_id
            });
            commit.witness([version(&source)])?;
            matched
        } else {
            session.owner_id == controller.owner_id
        };
        require(
            session.project_id.as_deref() == Some(controller.project_id.as_str()) && source_owner,
            "原经理会话归属不符",
        )?;
        let workers = one(self.store.as_ref(), "session_live_workers", sid)?;
        let inputs = one(self.store.as_ref(), "session_input_state", sid)?;
        require(
            workers
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
                && inputs.value.as_ref().is_some_and(|v| v["active"] == false),
            "请先停止并核对原经理 worker 和轮次",
        )?;
        commit.witness([version(&selected), version(&workers), version(&inputs)])?;
        let facts = self.store.conversation_input_facts(&session, None)?;
        commit.witness(facts.read_set.versions().iter().cloned())?;
        commit.witness(owner.read_set.versions().iter().cloned())?;
        let id = commit.object_id("controller-handoff-snapshot")?;
        let project_id = material_project(&owner.material);
        let snapshot = Snapshot {
            id: id.clone(),
            project_id,
            kind: "orchestration_handoff".into(),
            content: serde_json::to_string(&facts.content)
                .map_err(|e| err("serialization", e.to_string()))?,
            documents: facts.documents.clone(),
            inherited_from: session.snapshot_id.clone(),
            capture: SnapshotCapture {
                step_execution_ids: vec![],
                sessions: vec![session.id.clone()],
                captured_at: Some(now()),
                reason: "Actual human authorized manager successor".into(),
            },
            runtime_bindings: session.runtime_binding.iter().cloned().collect(),
            execution_instances: facts.execution_ids.clone(),
        };
        let body = serde_json::to_string_pretty(&snapshot)
            .map_err(|e| err("serialization", e.to_string()))?;
        let seal = ArtifactSeal::prepare(
            commit.object_id("controller-handoff-artifact")?,
            &owner.material,
            "snapshots",
            &body,
            Origin::External,
        )?;
        let key = ResourceKey::new("snapshot", &id);
        commit.witness([ResourceVersion {
            resource: key.clone(),
            revision: 0,
        }])?;
        commit.change(ResourceChange {
            resource: key,
            value: self.store.encode_runtime_value(&json!(snapshot))?,
        })?;
        if let Some(change) =
            self.captured_snapshot_experience(&facts, &session, &snapshot, &seal, None)?
        {
            commit.witness([ResourceVersion {
                resource: change.resource.clone(),
                revision: 0,
            }])?;
            commit.change(change)?;
        }
        crate::controller_messages::redeliver(self, commit, controller, &session.id)?;
        controller.snapshot_id = Some(id);
        controller.predecessor_session_id = Some(session.id);
        controller.session_id = None;
        Ok(Some((seal, body)))
    }
    pub(crate) fn native_controller_command(
        &self,
        method: &str,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Option<Value>> {
        if !matches!(
            method,
            "manager.open"
                | "orchestration.open"
                | "orchestration.input"
                | "orchestration.input.attribute"
                | "orchestration.takeover"
                | "orchestration.resume"
        ) {
            return Ok(None);
        }
        require(
            matches!(context.actor(), WorkflowActor::Human),
            "经理生命周期和用户输入需要实际 Human 来源",
        )?;
        if let Some(result) = self.replay_sealed_command(&c.command_id, fingerprint)? {
            return Ok(Some(result));
        }
        if let Some(r) = self.store.replay_commit(&c.command_id, fingerprint)? {
            return self.settle_runtime_adoption(r.result).map(Some);
        }
        let target = c
            .target
            .as_deref()
            .ok_or_else(|| err("invalid_params", "缺少经理归属"))?;
        let mut commit = WorkflowCommit::new(self, method, c, context)?;
        if method == "orchestration.input.attribute" {
            let attribution = self.attribute_controller_input(&mut commit, target)?;
            return commit.finish(fingerprint, attribution).map(Some);
        }
        let catalog = self.store.configuration_snapshot()?;
        commit.witness([ResourceVersion {
            resource: ResourceKey::new("catalog_clock", "configuration"),
            revision: catalog.revision,
        }])?;
        let mut handoff = None;
        let mut approval = Value::Null;
        let mut runtime = Value::Null;
        let (id, controller) = if matches!(method, "manager.open" | "orchestration.open") {
            let workspace_only = method == "manager.open";
            let root = if workspace_only {
                None
            } else {
                let selected = one(self.store.as_ref(), "governance", target)?;
                if selected
                    .value
                    .as_ref()
                    .is_some_and(|v| v["type"] == "workflow_instance")
                {
                    Some(WorkflowHeaderFacts::read(self, target)?)
                } else {
                    None
                }
            };
            let owner_id = root
                .as_ref()
                .map(|r| r.instance.owner_id.as_str())
                .unwrap_or(target);
            let owner = WorkOwnerFacts::read(self.store.as_ref(), owner_id)?;
            context.require_project(&owner.project)?;
            require(
                !workspace_only || owner.owner.resource.kind == "project",
                "经理工作台需要项目归属",
            )?;
            if let Some(root) = &root {
                root.guard_request(c, None)?;
                commit.witness([version(&root.header)])?;
            } else {
                owner.require_revision(c.expected_revision)?;
            }
            commit.witness(owner.read_set.versions().iter().cloned())?;
            let chosen = one(
                self.store.as_ref(),
                "controller_owner_source",
                &json!([owner_id, workspace_only]).to_string(),
            )?;
            commit.witness([version(&chosen)])?;
            let mut controller = controller_definition(
                &catalog.state,
                &owner.project,
                owner_id,
                root.as_ref()
                    .map(|r| (r.record.id.as_str(), r.instance.as_ref())),
                workspace_only,
                &c.payload,
                self.project_orchestrator_role(&owner.project)?.as_deref(),
            )?;
            let id = commit.object_id("workflow-controller")?;
            if chosen.value.is_some() {
                let previous = restored(self, &chosen)?;
                let mut actual: WorkflowController = previous.decode()?;
                let same = actual.agent_revision_id == controller.agent_revision_id
                    && actual.harness_permission_ref == controller.harness_permission_ref
                    && actual.role_ref == controller.role_ref
                    && actual.root_instance_id == controller.root_instance_id;
                let selected = ResourceSnapshot {
                    resource: ResourceKey::new("governance", &previous.id),
                    revision: chosen.revision,
                    value: chosen.value.clone(),
                };
                if same {
                    let result = json!({"id":previous.id,"reused":true,"controller":actual});
                    commit.witness([version(&selected)])?;
                    return commit.finish(fingerprint, result).map(Some);
                }
                if c.payload["controller_id"] != previous.id
                    || c.payload["expected_controller_revision"].as_u64() != Some(previous.revision)
                    || c.payload["epoch"].as_u64() != Some(actual.epoch)
                {
                    return Err(err("revision_conflict", "采用后继需要原经理版本和代次"));
                }
                require(actual.planning.is_none(), "请取消待规划请求后再更换角色")?;
                require(actual.status != "active", "请先接管原经理再采用后继配置")?;
                handoff = self.prepare_controller_handoff(&mut commit, &mut actual)?;
                controller.snapshot_id = actual.snapshot_id.clone();
                controller.predecessor_session_id = actual.predecessor_session_id.clone();
                actual.epoch += 1;
                actual.status = "closed".into();
                commit.replace_record(&selected, previous.clone(), json!(actual))?;
                self.prepare_controller_lease(&mut commit, &previous.id, &actual, false)?;
                commit.new_record(record("controller_selection",id.clone(),Scope::project(&owner.project),"人类采用后继经理".into(),1,None,json!({"predecessor_controller_id":previous.id,"successor_controller_id":id,"actor":context.actor(),"agent_ref":controller.agent_revision_id,"harness_permission_ref":controller.harness_permission_ref}),true),"controller-selection")?;
                if let Some(root) = &root {
                    let selected = one(
                        self.store.as_ref(),
                        "workflow_driver_root",
                        &root.instance.root_instance_id,
                    )?;
                    if selected.value.is_some() {
                        let driver = restored(self, &selected)?;
                        if agent_driver(&driver.data["mode"]) {
                            require(
                                driver.data["controller_id"] == previous.id,
                                "根控制权已变化",
                            )?;
                            let actual = ResourceSnapshot {
                                resource: ResourceKey::new("governance", &driver.id),
                                revision: selected.revision,
                                value: selected.value,
                            };
                            let mut data = driver.data.clone();
                            data["controller_id"] = json!(id);
                            data["epoch"] = json!(data["epoch"].as_u64().unwrap_or(0) + 1);
                            commit.replace_record(&actual, driver, data)?;
                        }
                    }
                }
            }
            let mut row = record(
                "workflow_controller",
                owner_id.into(),
                Scope::project(&owner.project),
                "工作经理".into(),
                1,
                None,
                json!(controller),
                false,
            );
            row.id = id.clone();
            commit.insert_record(&row)?;
            self.prepare_controller_lease(&mut commit, &id, &controller, true)?;
            (id, controller)
        } else {
            let selected = one(self.store.as_ref(), "governance", target)?;
            let row = restored(self, &selected)?;
            require(row.r#type == "workflow_controller", "不是经理控制器")?;
            let mut controller: WorkflowController = row.decode()?;
            context.require_project(&controller.project_id)?;
            if c.expected_revision != Some(selected.revision)
                || c.payload["epoch"].as_u64() != Some(controller.epoch)
            {
                return Err(err(
                    "revision_conflict",
                    "原经理版本或代次已变化，请保留输入并刷新",
                ));
            }
            require(controller.status != "closed", "已交接的经理不能恢复")?;
            if method == "orchestration.input" {
                require(
                    matches!(controller.status.as_str(), "active" | "budget_exhausted"),
                    "请先恢复经理再输入指令",
                )?;
                let input = text(&c.payload, "input")?;
                let message_source = match c.payload.get("message_source") {
                    None => json!({"kind":"user"}),
                    Some(source) if source["kind"] == "user" => json!({"kind":"user"}),
                    Some(source) => {
                        json!({"kind":"agent","name":controller_message_agent_name(source)?})
                    }
                };
                if matches!(context.actor(), WorkflowActor::Human)
                    && message_source["kind"] != "agent"
                    && let Some(root) = controller.root_instance_id.as_deref()
                {
                    let pending = self.controller_approval_context(root)?;
                    let observed = c.payload["approval_context"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    if pending.len() == 1 && observed.len() == 1 {
                        let decision = &pending[0];
                        let operation = decision["data"]["request"]["operation"]
                            .as_str()
                            .unwrap_or("");
                        if ["workflow.step.confirm", "workflow.step.accept"].contains(&operation)
                            && crate::controller_interactions::explicit_approval(
                                &input,
                                &decision["data"]["request"]["interaction"],
                            )
                        {
                            require(
                                observed[0]["id"] == decision["id"]
                                    && observed[0]["revision"] == decision["revision"],
                                "待审批事项已变化，请保留原消息并重新确认",
                            )?;
                            if decision["approval_source"] == "workflow_step" {
                                let owner = WorkflowHeaderFacts::read(
                                    self,
                                    &text(decision, "definition_id")?,
                                )?;
                                let mut payload = decision["data"]["request"]["arguments"].clone();
                                payload["reason"] = json!(input);
                                let resources =
                                    owner.step(self, &text(&payload, "execution_id")?)?;
                                require(
                                    payload["expected_step_revision"] == resources.step.revision,
                                    "原审批执行已变化",
                                )?;
                                let definition = resources
                                    .instance
                                    .plan
                                    .document
                                    .steps
                                    .iter()
                                    .find(|s| s.node_id == resources.execution.node_id)
                                    .ok_or_else(|| err("storage", "审批步骤合同缺失"))?;
                                let mut selection = crate::workflow_facts::FactSelection::default();
                                selection.rule(&definition.completion);
                                let facts =
                                    resources.selected_facts(self.store.as_ref(), &selection)?;
                                commit.witness(facts.reads.versions().iter().cloned())?;
                                self.prepare_native_confirmation(
                                    &mut commit,
                                    &resources,
                                    &payload,
                                    false,
                                    &facts.facts,
                                )?;
                                self.settle_matching_step_decisions(
                                    &mut commit,
                                    &resources,
                                    &input,
                                    None,
                                )?;
                                commit.decision(
                                    &owner,
                                    Some(&resources.execution),
                                    "confirm",
                                    &input,
                                )?;
                                approval = json!({"id":decision["id"],"status":"approved"});
                            } else {
                                let selected =
                                    one(self.store.as_ref(), "governance", &text(decision, "id")?)?;
                                require(decision["revision"] == selected.revision, "原决定已变化")?;
                                let row = restored(self, &selected)?;
                                approval = self.prepare_controller_decision(
                                    &mut commit,
                                    &selected,
                                    row,
                                    true,
                                    &input,
                                )?;
                            }
                        }
                    }
                }

                commit.new_record(
                    record(
                        "controller_input",
                        row.id.clone(),
                        row.scope.clone(),
                        "实际用户指令".into(),
                        1,
                        None,
                        json!({"input":input,"consumed":false,"actor":context.actor(),
                            "message_source":message_source}),
                        false,
                    ),
                    "controller-input",
                )?;
                controller.status = "active".into();
                controller.plan_rejections.clear();
                if matches!(context.actor(), WorkflowActor::Human) {
                    self.readmit_planning(&mut controller, &catalog.state)?;
                }
                // A message does not lift the provider's limit; it is delivered on wake-up.
                let held = controller_provider_wait(&controller).is_some();
                if !held {
                    controller.run_state = "runnable".into();
                    controller.reason.clear();
                    controller.resume_at = None;
                }
                controller.timeout_restarts = 0;
                controller.wakeup_turns = 0;
                if !held && let Some(planning) = controller.planning.as_mut() {
                    planning["expires_at"] =
                        json!(now() + controller.policy.timeout_seconds * 3000);
                }
            } else if method == "orchestration.takeover" {
                self.withdraw_runtime_adoption(&mut commit, &mut controller)?;
                controller.epoch += 1;
                crate::workflow_recovery::release_controller(&mut controller);
                if c.payload["cancel_planning"] == true {
                    require(
                        controller.planning.is_some() && controller.root_instance_id.is_none(),
                        "只有待规划会话可取消",
                    )?;
                    controller.status = "closed".into();
                } else {
                    controller.status = "paused".into();
                }
                controller.wakeup_turns = 0;
                controller.reason.clear();
                self.prepare_controller_turn_cancellation(&mut commit, &controller)?;
            } else {
                require(
                    c.payload.get("policy").is_none(),
                    "控制策略必须选择确切 Profile 源",
                )?;
                let choice = ResumeRuntime::parse(&c.payload)?;
                let withdrawn = self.withdraw_runtime_adoption(&mut commit, &mut controller)?;
                // Naming another role, Agent or permission asks for a different manager,
                // not for the same run on another model.
                let same_manager = [
                    ("role_ref", &controller.role_ref),
                    ("agent_ref", &controller.agent_revision_id),
                    ("harness_permission_ref", &controller.harness_permission_ref),
                ]
                .into_iter()
                .all(|(key, value)| c.payload[key].as_str().is_none_or(|v| v == value));
                let kept = choice == ResumeRuntime::Frozen;
                // The manager does not move the run to what this person just turned down.
                let declined = kept
                    .then(|| {
                        crate::standards::project_configuration(
                            &catalog.state,
                            &controller.project_id,
                        )
                    })
                    .flatten()
                    .map(|row| json!({"configuration_ref":row.id}));
                crate::controller_progress::set(
                    &mut controller,
                    crate::runtime_decisions::KEPT,
                    declined.unwrap_or_default(),
                );
                runtime = json!({"status":if kept { "frozen" } else { "unchanged" }});
                if !kept
                    && same_manager
                    && !controller.workspace_only
                    && let Some(result) = self.begin_runtime_adoption(
                        &mut commit,
                        &selected,
                        &row,
                        &controller,
                        &catalog,
                        withdrawn.as_deref(),
                    )?
                {
                    let receipt = commit.finish(fingerprint, result)?;
                    return self.settle_runtime_adoption(receipt).map(Some);
                }
                self.readmit_planning(&mut controller, &catalog.state)?;
                let root = controller
                    .root_instance_id
                    .as_ref()
                    .map(|id| WorkflowHeaderFacts::read(self, id))
                    .transpose()?;
                let (mut next, snapshot) = self.prepare_controller_restart(
                    &mut commit,
                    &mut controller,
                    root.as_ref()
                        .map(|r| (r.record.id.as_str(), r.instance.as_ref())),
                    &catalog.state,
                    &c.payload,
                )?;
                handoff = snapshot;
                if next.agent_revision_id != controller.agent_revision_id
                    || next.role_ref != controller.role_ref
                    || next.harness_permission_ref != controller.harness_permission_ref
                {
                    let next_id = commit.object_id("workflow-controller")?;
                    next.epoch = 1;
                    next.event_cursor = 0;
                    controller.epoch += 1;
                    controller.status = "closed".into();
                    commit.replace_record(&selected, row.clone(), json!(controller))?;
                    self.prepare_controller_lease(&mut commit, &row.id, &controller, false)?;
                    let mut next_row = record(
                        "workflow_controller",
                        next.owner_id.clone(),
                        row.scope.clone(),
                        row.name.clone(),
                        1,
                        None,
                        json!(next),
                        false,
                    );
                    next_row.id = next_id.clone();
                    commit.insert_record(&next_row)?;
                    self.prepare_controller_lease(&mut commit, &next_id, &next, true)?;
                    commit.new_record(record("controller_selection",next_id.clone(),row.scope.clone(),"人类采用后继经理".into(),1,None,json!({"predecessor_controller_id":row.id,"successor_controller_id":next_id,"actor":context.actor(),"agent_ref":next.agent_revision_id,"harness_permission_ref":next.harness_permission_ref}),true),"controller-selection")?;
                    if let Some(root) = &root {
                        let driver = one(
                            self.store.as_ref(),
                            "workflow_driver_root",
                            &root.instance.root_instance_id,
                        )?;
                        if driver
                            .value
                            .as_ref()
                            .is_some_and(|r| agent_driver(&r["data"]["mode"]))
                        {
                            let actual = restored(self, &driver)?;
                            require(actual.data["controller_id"] == row.id, "根控制权已变化")?;
                            let selected = ResourceSnapshot {
                                resource: ResourceKey::new("governance", &actual.id),
                                revision: driver.revision,
                                value: driver.value,
                            };
                            let mut data = actual.data.clone();
                            data["controller_id"] = json!(next_id);
                            data["epoch"] = json!(data["epoch"].as_u64().unwrap_or(0) + 1);
                            commit.replace_record(&selected, actual, data)?;
                        } else {
                            commit.witness([version(&driver)])?;
                        }
                    }
                    let prepared =
                        commit.prepare(fingerprint, json!({"id":next_id,"controller":next}))?;
                    return if let Some((seal, body)) = handoff {
                        self.seal_command_changes(
                            prepared,
                            seal,
                            &body,
                            Scope::project(&next.project_id),
                        )
                        .map(Some)
                    } else {
                        self.store.commit_changes(&prepared).map(|r| Some(r.result))
                    };
                }
                controller = next;
            }
            commit.replace_record(&selected, row.clone(), json!(controller))?;
            self.prepare_controller_lease(
                &mut commit,
                &row.id,
                &controller,
                controller.status == "active",
            )?;
            (row.id, controller)
        };
        let scope = Scope::project(&controller.project_id);
        let prepared = commit.prepare(
            fingerprint,
            json!({"id":id,"controller":controller,"approval":approval,"runtime":runtime}),
        )?;
        if let Some((seal, body)) = handoff {
            self.seal_command_changes(prepared, seal, &body, scope)
                .map(Some)
        } else {
            self.store.commit_changes(&prepared).map(|r| Some(r.result))
        }
    }
}

fn controller_message_agent_name(source: &Value) -> Result<String> {
    if source["kind"] != "agent" {
        return Err(err("invalid_params", "无效的消息来源"));
    }
    let name = text(source, "name")?;
    let name = name.trim();
    require(
        !name.is_empty() && name.chars().count() <= 100,
        "转交消息需要 Agent 名称",
    )?;
    Ok(name.into())
}
