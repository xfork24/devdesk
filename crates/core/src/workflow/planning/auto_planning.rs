//! Two commits: retain the owner's immutable goal under an exclusive controller,
//! then bind its leased proposal to the reserved root through normal workflow.start.
use crate::{
    concurrency::*,
    controller_definitions::controller_definition,
    governance::record,
    material_commands::stable_object_id,
    platform_facts::{one, restored},
    work_owners::WorkOwnerFacts,
    workflow_commits::WorkflowCommit,
    workflow_resources::version,
    *,
};
use std::collections::BTreeMap;

pub(crate) fn require_planner(
    state: &ProjectState,
    agent: &AgentComposition,
    policy: Option<&WorkflowControlPolicy>,
) -> Result<()> {
    for (operation, method) in [
        ("inspect", "workflow.inspect"),
        ("start", "workflow.start"),
        ("dispatch", "workflow.step.dispatch"),
    ] {
        if let Some(policy) = policy {
            policy.permits(operation)?;
            require(
                !policy.human_operations.contains(operation),
                format!("规划 Agent 缺少自主 {operation} 授权"),
            )?;
        }
        require(
            agent.tools.iter().any(|id| {
                state
                    .configuration(id)
                    .is_ok_and(|r| r.data["qualified_name"] == method)
            }),
            format!("规划 Agent 缺少 {method} 工具"),
        )?;
    }
    Ok(())
}

pub(crate) struct Proposal {
    pub command: Command,
    pub domain: Option<DomainWorkflowBinding>,
    pub instance: Id,
    pub plan: AgentPlanProposal,
    pub request: Value,
    pub controller: ResourceSnapshot,
}

// Opening a native session advances the catalog clock and can materialize
// an agent instance. Those runtime identities do not alter the planning grant.
pub(crate) fn planning_digest(state: &ProjectState, owner: &WorkOwnerFacts) -> String {
    let authorities = state
        .governance
        .iter()
        .filter(|r| {
            crate::configuration_changes::is_authority(r)
                && r.scope.project_id().is_none_or(|p| p == owner.project)
                && match r.r#type.as_str() {
                    "agent_instance" => false,
                    "work_configuration" => {
                        r.definition_id == owner.id && r.data["execution_only"] != true
                    }
                    "project_configuration" => r.definition_id == owner.project,
                    _ => true,
                }
        })
        .map(|r| (&r.id, (&r.content_hash, r.revision)))
        .collect::<BTreeMap<_, _>>();
    configuration_hash(&authorities)
}

fn generated(instance: &str) -> String {
    format!("runtime-plan-{instance}")
}

impl Proposal {
    pub fn materialize(&self, catalog: &mut ProjectState, scope: &Scope) -> Result<()> {
        if self.request["required"].is_null() {
            let bindings = serde_json::from_value(self.request["role_agent_bindings"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
            let mut document = self.plan.compose(
                &text(&self.request, "planner_role")?,
                &bindings,
                "builtin-devdesk-delivery-text:1",
            )?;
            for step in &mut document.steps {
                step.harness_permission_ref = Some(crate::discussion_rules::READ_HARNESS.into());
                step.sandbox_permission_ref = Some(crate::discussion_rules::READ_SANDBOX.into());
            }
            let definition = generated(&self.instance);
            document.assign_node_ids(&definition);
            let workflow = record(
                "workflow",
                definition,
                scope.clone(),
                "目标交付".into(),
                1,
                None,
                json!(document),
                true,
            );
            require(
                catalog.configuration(&workflow.id).is_err(),
                "运行计划标识已存在",
            )?;
            catalog.governance.push(workflow);
        }
        Ok(())
    }
    pub fn apply(
        &self,
        workflow: &mut ConfigurationRecord,
        configuration: &ConfigurationRecord,
    ) -> Result<()> {
        require(
            self.request["workflow_ref"] == workflow.id
                && self.request["role_agent_bindings"] == configuration.data["role_agent_bindings"],
            "选中工作流或角色绑定已变化",
        )?;
        let generated = self.request["required"].is_null();
        let mut document = if !generated {
            require(
                self.request["source_digest"] == workflow.content_hash,
                "工作流内容已变化",
            )?;
            self.plan.refine(workflow.decode()?)?
        } else {
            workflow.decode()?
        };
        crate::discussion_rules::constrain(&mut document, &self.request["rules"], generated)?;
        crate::governance::update_record(workflow, json!(document));
        Ok(())
    }
}

impl Engine {
    pub(crate) fn rule_handoff(
        &self,
        commit: &mut WorkflowCommit<'_>,
        project: &str,
        payload: &Value,
        reserving: bool,
    ) -> Result<Value> {
        let Some(link) = payload.get("rule_handoff") else {
            return Ok(Value::Null);
        };
        crate::read_models::fields(link, &["rules", "reply", "peer"])?;
        let reference: RuleReference = serde_json::from_value(link["rules"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        let who = if reserving {
            Some(json!(commit.context.operator_identity().ok_or_else(
                || err("permission_denied", "交接需要原确认人")
            )?))
        } else {
            None
        };
        let (mut rules, guards) = self.confirmed_rules(&reference, project, who.as_ref())?;
        commit.witness(guards)?;
        if let Some(reply) = link.get("reply") {
            let (answer, guards) = self.rule_answer(project, &reference, reply, who.as_ref())?;
            commit.witness(guards)?;
            rules["clarification"] = answer;
        }
        if let Some(peer) = link.get("peer") {
            let (reference, guards) = self.planning_peer(project, peer, who.as_ref())?;
            commit.witness(guards)?;
            rules["peer"] = reference;
        }
        Ok(rules)
    }

    fn planning_package(&self, project: &str) -> Result<Value> {
        Ok(json!(
            self.domain_reader
                .as_ref()
                .map(|r| r.project_package_revision(project))
                .transpose()?
                .flatten()
        ))
    }

    pub(crate) fn planning_submission(
        &self,
        c: &Command,
        context: &InvocationContext,
    ) -> Result<Option<Proposal>> {
        let WorkflowActor::Controller { controller_id, .. } = context.actor() else {
            return Ok(None);
        };
        let controller = one(self.store.as_ref(), "governance", controller_id)?;
        let current: WorkflowController = restored(self, &controller)?.decode()?;
        let Some(request) = current.planning else {
            return Ok(None);
        };
        let stored = restored(
            self,
            &one(
                self.store.as_ref(),
                "governance",
                &text(&request, "request_id")?,
            )?,
        )?;
        require(
            stored.r#type == "workflow_plan_request"
                && stored.immutable
                && stored.definition_id == current.owner_id
                && request["request_digest"] == stored.content_hash
                && current.root_instance_id.is_none()
                && request["expires_at"].as_u64().is_some_and(|t| t > now()),
            "规划请求不存在、已过期或已完成",
        )?;
        require(
            c.expected_revision == request["expected_revision"].as_u64()
                && c.payload["workflow_ref"] == request["workflow_ref"]
                && c.payload["role_agent_bindings"] == request["role_agent_bindings"]
                && c.payload["inputs"]
                    .as_object()
                    .is_some_and(|v| v.len() == 1 && v.contains_key("plan"))
                && c.payload.as_object().is_some_and(|o| {
                    o.keys().all(|k| {
                        matches!(
                            k.as_str(),
                            "reason"
                                | "decision_ref"
                                | "expected_revision"
                                | "workflow_ref"
                                | "role_agent_bindings"
                                | "inputs"
                        )
                    })
                }),
            "候选只能提交原请求版本、角色和 inputs.plan",
        )?;
        require(
            request["package"] == self.planning_package(&current.project_id)?,
            "规划期间领域包已变化，请重新发起",
        )?;
        let plan = serde_json::from_value(c.payload["inputs"]["plan"].clone())
            .map_err(|e| err("invalid_workflow", e.to_string()))?;
        let domain = serde_json::from_value(stored.data["binding"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let mut command = c.clone();
        command.payload = stored.data["payload"].clone();
        if request["required"].is_null() {
            command.payload["workflow_ref"] = request["workflow_ref"].clone();
            command.payload["role_agent_bindings"] = request["role_agent_bindings"].clone();
        }
        Ok(Some(Proposal {
            command,
            domain,
            instance: text(&request, "instance_id")?,
            plan,
            request,
            controller,
        }))
    }

    pub(crate) fn guard_planning_owner(
        &self,
        commit: &mut WorkflowCommit<'_>,
        owner: &WorkOwnerFacts,
        proposal: Option<&Proposal>,
    ) -> Result<bool> {
        let source = one(
            self.store.as_ref(),
            "controller_owner_source",
            &json!([owner.id, false]).to_string(),
        )?;
        commit.witness([version(&source)])?;
        if let Some(proposal) = proposal {
            commit.witness([version(&proposal.controller)])?;
            require(
                source.value.is_some()
                    && restored(self, &source)?.id == proposal.controller.resource.id,
                "规划租约归属已变化",
            )?;
        } else if source.value.is_some() {
            let control: WorkflowController = restored(self, &source)?.decode()?;
            require(
                control.planning.is_none(),
                "同一工作已有规划请求，请先完成或取消",
            )?;
        }
        Ok(source.value.is_some())
    }

    pub(crate) fn reserve_plan(
        &self,
        mut commit: WorkflowCommit<'_>,
        fingerprint: &str,
        owner: &WorkOwnerFacts,
        catalog: &ConfigurationCatalogSnapshot,
        domain: Option<&DomainWorkflowBinding>,
        selection: Option<(
            &ConfigurationRecord,
            &ConfigurationRecord,
            &BTreeMap<String, Value>,
        )>,
    ) -> Result<Value> {
        require(
            matches!(commit.context.actor(), WorkflowActor::Human),
            "全自动规划需要工作所有者发起",
        )?;
        let c = commit.command;
        let rules = self.rule_handoff(&mut commit, &owner.project, &c.payload, true)?;
        let instance = stable_object_id(self.store.as_ref(), &c.command_id, "workflow-instance")?;
        let peer = &rules["peer"];
        if peer["kind"] == "delegate" {
            let mut claim = record(
                "workflow_peer_admission",
                instance.clone(),
                Scope::project(&owner.project),
                "受托计划登记".into(),
                1,
                None,
                json!({"peer":peer,"owner_id":owner.id,"instance_id":instance}),
                true,
            );
            claim.id = format!(
                "workflow-peer-admission:{}",
                configuration_hash(&(&peer["binding"], &peer["delegation_id"]))
            );
            commit.insert_record(&claim)?;
        }
        let goal = c
            .payload
            .get("user_request")
            .cloned()
            .or_else(|| {
                domain.and_then(|_| {
                    crate::domain_entities::extract(&owner.owner, &owner.project)
                        .ok()
                        .flatten()
                        .map(|v| v["data"].clone())
                })
            })
            .unwrap_or_default();
        require(
            goal.as_str().is_some_and(|s| !s.trim().is_empty())
                || goal.as_object().is_some_and(|o| !o.is_empty()),
            "全自动规划需要明确目标",
        )?;
        let project =
            crate::standards::current_work_configuration(&catalog.state, &owner.id, &owner.project);
        let data = selection
            .map(|(config, ..)| &config.data)
            .or(project.map(|r| &r.data))
            .unwrap_or(&Value::Null);
        let mut bindings: BTreeMap<Id, Id> = serde_json::from_value(
            data.get("role_agent_bindings")
                .or_else(|| c.payload.get("role_agent_bindings"))
                .cloned()
                .unwrap_or(json!({})),
        )
        .map_err(|e| err("invalid_params", e.to_string()))?;
        let base: Option<WorkflowDefinition> = selection
            .map(|(_, workflow, _)| workflow.decode())
            .transpose()?;
        let role = base
            .as_ref()
            .and_then(|w| w.orchestrator_role_ref.as_deref())
            .or(data["orchestrator_role_ref"].as_str())
            .or(c.payload["orchestrator_role_ref"].as_str());
        let params = json!({"role_ref":role,"agent_ref":role.and_then(|r|bindings.get(r)),"harness_permission_ref":data["harness_permission_ref"],"budget":base.as_ref().map(|w|&w.scheduling.agent)});
        let mut controller = controller_definition(
            &catalog.state,
            &owner.project,
            &owner.id,
            None,
            false,
            &params,
            self.project_orchestrator_role(&owner.project)?.as_deref(),
        )?;
        let agent = catalog.state.resolve_agent_with_runtime(
            &controller.agent_revision_id,
            controller.role_runtime_binding.as_ref(),
        )?;
        require_planner(&catalog.state, &agent, Some(&controller.policy))?;
        if selection.is_none() {
            bindings
                .entry(controller.role_ref.clone())
                .or_insert(controller.agent_revision_id.clone());
        }
        require(
            bindings.get(&controller.role_ref) == Some(&controller.agent_revision_id),
            "规划角色与实际项目授权不一致",
        )?;
        crate::discussion_rules::validate_bindings(&rules, &bindings)?;
        let mut stored = record(
            "workflow_plan_request",
            owner.id.clone(),
            owner.scope.clone(),
            "全自动规划请求".into(),
            1,
            None,
            json!({"payload":c.payload,"binding":domain,"command_id":c.command_id,"goal":goal,"owner_revision":owner.owner.revision,"configuration":project.map(|r|&r.id)}),
            true,
        );
        stored.id = format!("workflow-plan-request:{instance}");
        let materials_digest = match selection {
            Some((_, _, inputs)) => configuration_hash(inputs),
            None => {
                require(
                    c.payload
                        .get("inputs")
                        .is_none_or(|v| v.as_object().is_some_and(|o| o.is_empty())),
                    "未选择执行规范时请在目标中提供资料",
                )?;
                configuration_hash(&json!({}))
            }
        };
        let required=base.as_ref().map(|b|b.steps.iter().map(|s|json!({"key":s.key,"name":s.name,"dependencies":s.dependencies,"agent":matches!(s.executor,StepExecutor::Agent{..}),"confirmation":s.confirmation})).collect::<Vec<_>>());
        controller.planning = Some(
            json!({"instance_id":instance,"request_id":stored.id,"request_digest":stored.content_hash,
            "expected_revision":owner.owner.revision,"goal":goal,"materials_digest":materials_digest,
            "rules":rules,"required":required,"workflow_ref":selection.map(|(_,w,_)|w.id.clone()).unwrap_or_else(||format!("{}:1",generated(&instance))),
            "source_digest":selection.map(|(_,w,_)|&w.content_hash),"catalog_revision":catalog.revision,"authority_digest":planning_digest(&catalog.state,owner),"package":self.planning_package(&owner.project)?,
            "role_agent_bindings":bindings,"planner_role":controller.role_ref,"expires_at":now()+controller.policy.timeout_seconds*3000}),
        );
        commit.witness([ResourceVersion {
            resource: ResourceKey::new("catalog_clock", "configuration"),
            revision: catalog.revision,
        }])?;
        commit.insert_record(&stored)?;
        let controller_id = self.insert_root_controller(&mut commit, controller)?;
        let mut receipt = record(
            "workflow_planning",
            owner.id.clone(),
            owner.scope.clone(),
            "规划中".into(),
            1,
            None,
            json!({"status":"planning","owner_id":owner.id,"project_id":owner.project,"controller_id":controller_id,"request_id":stored.id}),
            true,
        );
        receipt.id = instance;
        let result = self.store.encode_runtime_record(&receipt)?;
        let result = commit.finish(fingerprint, result)?;
        self.store.restore_runtime_record(&result)
    }
}
