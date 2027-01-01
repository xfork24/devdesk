//! Work start compiles only the complete configuration catalog. Native owner
//! and active-root predicates protect creation, plan publication and source heads.
use crate::{
    concurrency::*,
    domain_entities::{extract, workflow_binding_key},
    governance::record,
    material_commands::stable_object_id,
    platform_facts::{one, restored},
    work_owners::WorkOwnerFacts,
    workflow_commits::WorkflowCommit,
    workflow_improvement::ImprovementLaunch,
    workflow_resources::version,
    *,
};
use std::collections::BTreeMap;

pub(crate) fn queued_execution(
    instance: &str,
    workflow: &str,
    step: &StepDefinition,
    id: Id,
    path: String,
) -> StepExecution {
    StepExecution {
        time_budget: None,
        plan_revision_id: String::new(),
        node_id: step.node_id.clone(),
        contract_digest: configuration_hash(step),
        id,
        workflow_instance_id: instance.into(),
        workflow_revision_id: workflow.into(),
        path,
        step: step.key.clone(),
        round: 1,
        sequence: 1,
        failure: None,
        retry_of: None,
        provider_wait: None,
        status: StepExecutionStatus::Queued,
        input_digest: String::new(),
        budget_wait_started: None,
        budget_waited_ms: 0,
        rework_workspace: None,
        rework: None,
        inputs: BTreeMap::new(),
        runtime_context: Value::Null,
        outputs: BTreeMap::new(),
        agent_revision_id: None,
        step_session_id: None,
        session_round: None,
        previous_execution_id: None,
        session_id: None,
        turn_id: None,
        tool_call_id: None,
        started: None,
        finished: None,
        reason: String::new(),
    }
}
impl Engine {
    pub(crate) fn native_workflow_start(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        self.start_workflow(c, fingerprint, context, None, None)
    }

    pub(crate) fn start_improvement_run(
        &self,
        command: &Command,
        launch: ImprovementLaunch,
    ) -> Result<Value> {
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: launch.request.id.clone(),
            },
            self.store.project_id(),
        );
        let fingerprint = configuration_hash(&("workflow.improvement.run", command, &context));
        self.start_workflow(command, &fingerprint, &context, None, Some(launch))
    }

    pub(crate) fn start_platform_improvement_delivery(
        &self,
        command: &Command,
        launch: ImprovementLaunch,
        binding: &DomainWorkflowBinding,
    ) -> Result<Value> {
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: launch.request.id.clone(),
            },
            self.store.project_id(),
        );
        let fingerprint =
            configuration_hash(&("platform.improvement.delivery", command, binding, &context));
        self.start_workflow(command, &fingerprint, &context, Some(binding), Some(launch))
    }

    pub fn start_domain_workflow(
        &self,
        c: &Command,
        binding: &DomainWorkflowBinding,
    ) -> Result<Value> {
        self.start_domain_workflow_in_context(
            c,
            binding,
            None,
            &InvocationContext::local_engine(self.store.project_id()),
        )
    }

    /// Configured launches keep their request identity independently of configuration lookup.
    pub fn start_domain_workflow_in_context(
        &self,
        c: &Command,
        binding: &DomainWorkflowBinding,
        fingerprint: Option<&str>,
        context: &InvocationContext,
    ) -> Result<Value> {
        context.authorize_method("domain.workflow.start", self.store.project_id().as_deref())?;
        let fingerprint = fingerprint
            .map(str::to_owned)
            .unwrap_or_else(|| configuration_hash(&("domain.workflow.start", c, binding, context)));
        // A neighboring start can publish its plan while this request is compiling.
        // Rebuild from the current catalog, retaining the original owner version and command ID.
        for attempt in 0..3 {
            match self.start_workflow(c, &fingerprint, context, Some(binding), None) {
                Err(error)
                    if attempt < 2
                        && error.code == "revision_conflict"
                        && error.retryable_conflict()
                        && error.context.iter().any(|context| {
                            context.details["resource"]["kind"] == "catalog_clock"
                                && context.details["resource"]["id"] == "configuration"
                        }) => {}
                result => return result,
            }
        }
        unreachable!()
    }

    /// Fills the workflow inputs that name an extension group as their provider. The group
    /// has to provide the input, and the package of the project has to require the group.
    pub(crate) fn fill_provided_inputs(
        &self,
        project: &str,
        plan: &ConfiguredWorkflowPlan,
        configuration: &ConfigurationRecord,
        inputs: &mut BTreeMap<String, Value>,
    ) -> Result<()> {
        for (name, port) in &plan.document.inputs {
            let Some(group) = &port.provided_by else {
                continue;
            };
            let source = extensions::input_provider(group, name).ok_or_else(|| {
                err(
                    "invalid_configuration",
                    format!("扩展组 {group} 不提供工作流输入 {name}"),
                )
            })?;
            // Without an active package the workflow comes from the kernel's own catalog,
            // so a provider it names is there by construction.
            let enabled = match self.domain_reader.as_ref() {
                None => true,
                Some(domain) => domain.extension_enabled(project, group)?,
            };
            if !enabled {
                return Err(err(
                    "extension_unavailable",
                    format!("工作流输入 {name} 的提供者 {group} 没有启用"),
                ));
            }
            let ctx = crate::ExtensionContext {
                materials: Some(self),
                store: self.store.as_ref(),
                artifacts: self.artifacts.as_ref(),
                domain_reader: self.domain_reader.as_deref(),
                project_id: Some(project),
                host_root: None,
            };
            let provided = if let Some(ext) = crate::extension_for_group(group) {
                ext.resolve_provided_input(&ctx, name, &configuration.data)?
            } else {
                None
            };
            let mut value = provided;
            if value.is_none() {
                for ext in crate::registered_engine_extensions() {
                    if let Some(v) =
                        ext.resolve_provided_input(self, &source, &configuration.data)?
                    {
                        value = Some(v);
                        break;
                    }
                }
            }
            let Some(value) = value else {
                return Err(err(
                    "extension_unavailable",
                    format!("工作流输入 {name} 的扩展提供者 {group} 未返回可用配置"),
                ));
            };
            require(
                inputs.get(name).is_none_or(|given| given == &value),
                "不能覆盖内核提供的工作流输入",
            )?;
            inputs.insert(name.clone(), value);
        }
        Ok(())
    }

    fn start_workflow(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
        domain: Option<&DomainWorkflowBinding>,
        improvement: Option<ImprovementLaunch>,
    ) -> Result<Value> {
        if let Some(receipt) = self.store.replay_commit(&c.command_id, fingerprint)? {
            return self.store.restore_runtime_record(&receipt.result);
        }
        let owner = WorkOwnerFacts::read(
            self.store.as_ref(),
            c.target
                .as_deref()
                .ok_or_else(|| err("invalid_params", "缺少工作归属"))?,
        )?;
        owner.require_revision(c.expected_revision)?;
        owner.require_editable()?;
        context.require_project(&owner.project)?;
        let proposal = self.planning_submission(c, context)?;
        let c = proposal.as_ref().map(|v| &v.command).unwrap_or(c);
        let domain = proposal.as_ref().and_then(|v| v.domain.as_ref()).or(domain);
        let frozen_entity = match domain {
            Some(binding) => {
                let entity = extract(&owner.owner, &owner.project)?
                    .ok_or_else(|| err("not_found", "原领域对象缺失"))?;
                require(
                    entity["type_ref"] == binding.owner_type,
                    "原对象类型未授权此工作流",
                )?;
                Some((binding, entity))
            }
            None if matches!(owner.work_reference(), WorkReference::Entity { .. }) => {
                return Err(err(
                    "permission_denied",
                    "领域对象需要通过已激活领域启动工作流",
                ));
            }
            None => None,
        };
        let before = self.store.configuration_snapshot()?;
        let mut catalog = before.state.as_ref().clone();
        let inherited = match c.payload["work_configuration_ref"].as_str() {
            Some(id) => Some(catalog.configuration(id)?),
            None => {
                crate::standards::current_work_configuration(&catalog, &owner.id, &owner.project)
            }
        };
        let prior = inherited.map(|row| &row.data).unwrap_or(&Value::Null);
        // Resolve the release only on a first launch. Keep the resolved choice
        // in the planning request so admission cannot pick up a later default.
        let mut resolved;
        let c = if c.payload.get("orchestration").is_none() && prior.get("orchestration").is_none()
        {
            resolved = c.clone();
            resolved.payload["orchestration"] =
                if matches!(context.actor(), WorkflowActor::Controller { .. }) {
                    // The controller is already planning this work.
                    json!({"mode":"agent-workflow"})
                } else {
                    self.release_orchestration(Some(&owner.project))?
                };
            &resolved
        } else {
            c
        };
        let mut commit = WorkflowCommit::new(self, "workflow.start", c, context)?;
        let existing = self.guard_planning_owner(&mut commit, &owner, proposal.as_ref())?;
        self.witness_start_authority(
            &mut commit,
            &owner,
            domain,
            improvement.as_ref(),
            proposal.as_ref(),
        )?;
        // Controller authority (including its worker and lease) was checked
        // above. Restore the coordinator's grant independently, never from
        // fields supplied by the controller.
        let improvement = match proposal.as_ref() {
            Some(p) if p.improvement_request.is_some() => Some(ImprovementLaunch::resume_delivery(
                self,
                &mut commit,
                p,
                &owner.project,
                &owner.id,
                p.improvement_request.as_deref().expect("checked"),
            )?),
            _ => improvement,
        };
        if let Some(launch) = &improvement
            && launch.run == ImprovementRun::Delivery
        {
            let selected =
                crate::standards::current_work_configuration(&catalog, &owner.id, &owner.project);
            require(
                selected.is_some_and(|s| launch.request.data["policy"]["selection_ref"] == s.id),
                "项目配置与交付授权不一致，请重新确认",
            )?;
        }
        let choice = c
            .payload
            .get("orchestration")
            .unwrap_or(&prior["orchestration"]);
        let automatic = choice["mode"] == "agent-auto";
        require(
            automatic || c.payload.get("rule_handoff").is_none(),
            "已确认规则交接仅适用于全自动规划",
        )?;
        if automatic && proposal.is_none() {
            let current =
                crate::standards::current_work_configuration(&catalog, &owner.id, &owner.project);
            if current.map(|r| &r.id) != inherited.map(|r| &r.id) {
                return Err(err(
                    "revision_conflict",
                    "全自动规划必须使用当前生效的项目配置",
                ));
            }
        }
        if let Some(submission) = &proposal {
            require(
                automatic
                    && submission.request["authority_digest"]
                        == crate::auto_planning::planning_digest(&before.state, &owner),
                "规划期间项目配置已变化，请重新发起",
            )?;
            submission.materialize(&mut catalog, &owner.scope)?;
        } else if automatic {
            require(!existing, "请先结束现有主管会话再发起全自动规划")?;
            require(
                improvement
                    .as_ref()
                    .is_none_or(|i| domain.is_some() && i.run == ImprovementRun::Delivery),
                "仅已授权的领域交付可用全自动规划",
            )?;
            if domain.is_none() {
                require(
                    c.payload["work_configuration_ref"].is_null()
                        || inherited.is_some_and(|r| {
                            r.definition_id == owner.id && r.r#type == "project_configuration"
                        }),
                    "规划配置不属于当前项目",
                )?;
                crate::workflow_driving::validate_selection(&catalog, choice, &owner.scope)?;
                return self.reserve_plan(commit, fingerprint, &owner, &before, None, None, None);
            }
        }
        let (instance_id, configuration) = self.select_launch_configuration(
            &commit,
            &owner,
            &mut catalog,
            domain,
            improvement.as_ref(),
            proposal.as_ref(),
        )?;
        require(
            automatic == (configuration.data["orchestration"]["mode"] == "agent-auto"),
            "调度模式与启动选择不符",
        )?;
        let sources = proposal
            .as_ref()
            .filter(|p| p.delivery_baseline.is_some())
            .map(|p| p.delivery_catalog(&catalog, &owner.scope))
            .transpose()?;
        let selected = crate::standards::work_selection_state(
            sources.as_ref().unwrap_or(&catalog),
            &configuration.data,
            &owner.scope,
        )?;
        let mut workflow = crate::governance::reference(
            &selected,
            &text(&configuration.data, "workflow_ref")?,
            "workflow",
            &owner.scope,
        )?
        .clone();
        if let Some(submission) = &proposal {
            let rules = self.rule_handoff(&mut commit, &owner.project, &c.payload, false)?;
            require(
                rules == submission.request["rules"],
                "确认后的规则或澄清已变化，请重新核对",
            )?;
            submission.apply(&mut workflow, &configuration)?;
            let tool_fallback_id = format!(
                "{}:1",
                crate::auto_planning::tool_fallback_definition(&submission.instance)
            );
            catalog
                .governance
                .retain(|r| r.id != workflow.id && r.id != tool_fallback_id);
        }
        if let Some(launch) = &improvement {
            require(
                proposal.as_ref().map_or_else(
                    || workflow.id == launch.workflow_ref,
                    |p| {
                        launch.run == ImprovementRun::Delivery
                            && p.improvement_request.as_ref() == Some(&launch.request.id)
                            && p.request["workflow_ref"] == workflow.id
                            && p.request["compose_contract"]["required_outputs"]["result"]
                                .is_string()
                    },
                ),
                "实际启动版本不符，需重新评价或采用",
            )?;
        }
        let bindings = serde_json::from_value(configuration.data["role_agent_bindings"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        let mut plan =
            self.compile_configured_workflow(&selected, &workflow, &owner.scope, Some(&bindings))?;
        plan.standard_ref = configuration.data["standard_ref"]
            .as_str()
            .map(str::to_owned);
        plan.base_workflow_ref = configuration.data["base_workflow_ref"]
            .as_str()
            .map(str::to_owned);
        plan.document_override = automatic || catalog.configuration(&workflow.id).is_err();
        plan.work_configuration_ref = Some(configuration.id.clone());
        let inputs = self.bind_launch_inputs(
            c,
            &owner.project,
            &catalog,
            &configuration,
            &plan,
            frozen_entity.as_ref(),
        )?;
        for (name, port) in &plan.document.inputs {
            if let (Some(delivery), Some(input)) =
                (plan.definitions.get(&port.delivery_ref), inputs.get(name))
            {
                let field = &delivery.data["content_schema"]["x-devdesk-material-list"];
                commit.witness(self.material_list_versions(field, input)?)?;
            }
        }
        if let Some(submission) = &proposal {
            if let Some(rules) = submission.request["rules"]["draft"]["rules"].as_array() {
                for rule in rules {
                    let key = format!("{}:{}", workflow.id, text(rule, "id")?);
                    let lock = plan
                        .permission_locks
                        .get(&key)
                        .ok_or_else(|| err("permission_denied", "规则缺少确切的权限锁"))?;
                    require(
                        profile_pair_workspace_access(&lock.harness.profile, &lock.sandbox.profile)
                            .0
                            .is_empty(),
                        "规则的执行身份必须满足只读权限",
                    )?;
                }
            }
            require(
                submission.request["materials_digest"] == configuration_hash(&inputs),
                "规划期间输入资料已变化，请重新发起",
            )?;
        } else if automatic {
            return self.reserve_plan(
                commit,
                fingerprint,
                &owner,
                &before,
                domain,
                Some((&configuration, &workflow, &inputs)),
                improvement.as_ref(),
            );
        }
        for (port, value) in &inputs {
            let definition = plan
                .document
                .inputs
                .get(port)
                .and_then(|input| plan.definitions.get(&input.delivery_ref))
                .ok_or_else(|| err("configuration_required", "输入类型不在冻结闭包中"))?;
            let id = format!("workflow-input-delivery:{instance_id}:{port}");
            let manifest =
                commit.delivery_manifest(&id, &plan, None, definition, value, "sealed")?;
            let mut input = record(
                "workflow_input_delivery",
                instance_id.clone(),
                owner.scope.clone(),
                definition.name.clone(),
                1,
                None,
                json!({"instance_id":instance_id,"port":port,"delivery":manifest,
                "source":{"owner_id":owner.id,"command_id":c.command_id}}),
                true,
            );
            input.id = id;
            commit.insert_record(&input)?;
        }
        let steps = plan
            .document
            .steps
            .iter()
            .map(|step| {
                Ok(queued_execution(
                    &instance_id,
                    &workflow.id,
                    step,
                    stable_object_id(
                        self.store.as_ref(),
                        &c.command_id,
                        &format!("workflow-step:{}", step.node_id),
                    )?,
                    format!("/{}", step.key),
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let user_request = c
            .payload
            .get("user_request")
            .cloned()
            .or_else(|| {
                frozen_entity
                    .as_ref()
                    .map(|(_, entity)| entity["data"].clone())
            })
            .unwrap_or(Value::Null);
        let mut instance = ConfiguredWorkflowInstance {
            active_plan_revision_id: String::new(),
            control_version: 1,
            schema_version: WORKFLOW_INSTANCE_SCHEMA,
            owner_id: owner.id.clone(),
            workflow_ref: workflow.id.clone(),
            project_id: owner.project.clone(),
            plan: Arc::new(plan),
            role_agent_bindings: bindings,
            inputs,
            input_origins: BTreeMap::new(),
            user_request,
            human_governance: false,
            steps,
            status: StepExecutionStatus::Queued,
            paused: false,
            parent_execution_id: None,
            root_instance_id: instance_id.clone(),
            cancel_requested: false,
            approval_grant: None,
        };
        let frozen =
            crate::orchestration::freeze_plan_record(&mut instance, &owner.scope, "initial")?;
        register_template_members(&mut catalog, template_catalog_generation(&before.state));
        let candidate =
            ConfigurationCatalogSnapshot::new(catalog, before.revision, before.repository_ready)?;
        let publication =
            prepare_configuration_publication(self.store.as_ref(), &before, &candidate)?;
        commit.witness(publication.read_set.versions().iter().cloned())?;
        for change in publication.changes {
            commit.change(change)?;
        }
        let mut row = record(
            "workflow_instance",
            owner.id.clone(),
            owner.scope.clone(),
            workflow.name,
            1,
            None,
            json!(instance),
            false,
        );
        row.id = instance_id;
        if let Some(submission) = &proposal
            && let Some(base) = &submission.delivery_baseline
            && improvement.is_none()
        {
            row.refs.insert(
                "sampled_delivery".into(),
                json!({"workflow":base,"revision":instance.active_plan_revision_id}),
            );
        }
        if let Some(launch) = improvement {
            launch.seal_evaluation(self, &mut commit, &mut row, &instance.plan)?;
            let resource = launch.selected.resource.clone();
            let admitted = launch.admitted(&row.id, &c.command_id, Some(&configuration))?;
            commit.change(ResourceChange {
                resource,
                value: self.store.encode_runtime_record(&admitted)?,
            })?;
        }
        for fact in [&frozen, &row] {
            let key = ResourceKey::new("governance", &fact.id);
            commit.witness([ResourceVersion {
                resource: key.clone(),
                revision: 0,
            }])?;
            commit.change(ResourceChange {
                resource: key,
                value: self.store.encode_configuration_record(&candidate, fact)?,
            })?;
        }
        if let Some((binding, entity)) = &frozen_entity {
            let mut contract = record(
                "domain_workflow_binding",
                row.id.clone(),
                owner.scope.clone(),
                "Domain workflow binding".into(),
                1,
                None,
                json!({"owner_revision":entity["revision"],"owner_id":owner.id,
                    "contract":serde_json::to_string(binding).map_err(|e| err("storage",e.to_string()))?}),
                true,
            );
            contract.id = workflow_binding_key(&row.id);
            commit.insert_record(&contract)?;
        }
        if let Some(submission) = &proposal {
            let mut proof = record(
                "workflow_plan_admission",
                row.id.clone(),
                row.scope.clone(),
                "规划接纳".into(),
                1,
                None,
                json!({"request":submission.request,"proposal":submission.plan,"proposal_digest":configuration_hash(&submission.plan),
                    "actor":context.actor(),"plan_revision_id":instance.active_plan_revision_id,"configuration_ref":configuration.id}),
                true,
            );
            proof.id = format!("workflow-plan-admission:{}", row.id);
            commit.insert_record(&proof)?;
        }
        commit.initialize_rework_budgets(&instance, &row.scope, None)?;
        self.prepare_initial_native_driver(
            &mut commit,
            &row.id,
            &row.scope,
            &instance,
            &configuration.data["orchestration"],
            &candidate,
        )?;
        let result = self.store.encode_configuration_record(&candidate, &row)?;
        let receipt = commit.finish(fingerprint, result)?;
        self.store.restore_runtime_record(&receipt)
    }

    fn witness_start_authority(
        &self,
        commit: &mut WorkflowCommit<'_>,
        owner: &WorkOwnerFacts,
        domain: Option<&DomainWorkflowBinding>,
        improvement: Option<&ImprovementLaunch>,
        proposal: Option<&crate::auto_planning::Proposal>,
    ) -> Result<()> {
        let c = commit.command;
        let context = commit.context;
        commit.witness(owner.read_set.versions().iter().cloned())?;
        // A trial owns its request, never the business root. Launch and the request's
        // transition to a single observed execution share the same OCC commit.
        if improvement.is_none_or(|launch| {
            matches!(launch.run, ImprovementRun::Use | ImprovementRun::Delivery)
        }) {
            let active = one(self.store.as_ref(), "workflow_active_owner", &owner.id)?;
            require(
                active.value.as_ref().is_some_and(|v| v["active"] == false),
                "同一工作已有未结束根流程",
            )?;
            commit.witness([version(&active)])?;
        }
        if let Some(launch) = improvement {
            require(
                (if domain.is_some() {
                    launch.run == ImprovementRun::Delivery
                        && launch.request.data["delivery_work"]["id"] == owner.id
                        && launch.request.data["delivery_work"]["project"] == owner.project
                } else {
                    owner.id == owner.project
                }) && matches!(context.actor(), WorkflowActor::Coordinator { source_id } if source_id == &launch.request.id)
                    && launch.request.scope == Scope::project(&owner.project)
                    && c.payload["workflow_ref"]
                        .as_str()
                        .is_none_or(|r| r == launch.workflow_ref),
                "改进流程启动必须匹配冻结的项目和策略",
            )?;
            commit.witness([version(&launch.selected), version(&launch.policy)])?;
            commit.coordinator_origin =
                Some(json!({"kind":"workflow_improvement","request_id":launch.request.id}));
        } else if !matches!(context.actor(), WorkflowActor::Human) {
            let WorkflowActor::Controller {
                controller_id,
                session_id,
                turn_id,
                epoch,
            } = context.actor()
            else {
                return Err(err("permission_denied", "此来源不能启动新的工作根"));
            };
            let source = one(self.store.as_ref(), "governance", controller_id)?;
            let row = restored(self, &source)?;
            let controller: WorkflowController = row.decode()?;
            require(
                row.r#type == "workflow_controller"
                    && controller.project_id == owner.project
                    && controller.owner_id == owner.id
                    && controller.session_id.as_deref() == Some(session_id)
                    && controller.epoch == *epoch
                    && controller.status == "active",
                "原经理不拥有此工作",
            )?;
            controller.policy.permits("start")?;
            require(
                !controller.policy.human_operations.contains("start"),
                "启动需要实际人类决定",
            )?;
            let governed = one(self.store.as_ref(), "workflow_governed_owner", &owner.id)?;
            // Only a human can reserve a plan. Admitting that exact, still
            // leased request creates its reserved root, not another start.
            // A controller without the reservation may not launch a successor.
            require(
                governed.revision == 0
                    || proposal.is_some_and(|p| {
                        p.controller.resource.id == *controller_id
                            && p.request["request_id"]
                                == format!("workflow-plan-request:{}", p.instance)
                    }),
                "受人工决策保护的工作需要人类启动后继流程",
            )?;
            let lease = one(
                self.store.as_ref(),
                "controller_lease_active",
                &json!([controller_id, epoch]).to_string(),
            )?;
            require(lease.revision == 1, "经理租约已失效")?;
            let workers = one(self.store.as_ref(), "session_live_workers", session_id)?;
            let actual = workers
                .value
                .as_ref()
                .and_then(Value::as_array)
                .ok_or_else(|| err("storage", "经理原生 worker 缺失"))?;
            let native = actual
                .iter()
                .filter(|w| w["kind"] == "harness")
                .collect::<Vec<_>>();
            require(native.len() == 1, "经理需要唯一原生 worker")?;
            let guards =
                self.native_worker_guards(session_id, turn_id, &text(native[0], "operation_id")?)?;
            commit.witness(guards.versions().iter().cloned())?;
            commit.witness([
                version(&source),
                version(&lease),
                version(&workers),
                version(&governed),
            ])?;
        }
        Ok(())
    }

    fn select_launch_configuration(
        &self,
        commit: &WorkflowCommit<'_>,
        owner: &WorkOwnerFacts,
        catalog: &mut ProjectState,
        domain: Option<&DomainWorkflowBinding>,
        improvement: Option<&ImprovementLaunch>,
        proposal: Option<&crate::auto_planning::Proposal>,
    ) -> Result<(Id, ConfigurationRecord)> {
        let reserved = proposal.map(|p| p.instance.as_str());
        let c = commit.command;
        let current_configuration =
            || crate::standards::current_work_configuration(catalog, &owner.id, &owner.project);
        let requested_configuration = c.payload["work_configuration_ref"].as_str();
        let inherited = match requested_configuration {
            Some(id) => Some(catalog.configuration(id)?.clone()),
            None => current_configuration().cloned(),
        };
        if let Some(row) = &inherited {
            require(
                (row.r#type == "work_configuration" && row.definition_id == owner.id)
                    || (row.r#type == "project_configuration"
                        && row.definition_id == owner.project),
                "工作配置不属于此工作",
            )?;
        }
        let work = owner.work_reference();
        let pinned_domain_selection = domain.is_some() && requested_configuration.is_some();
        if pinned_domain_selection {
            let selected = inherited
                .as_ref()
                .expect("explicit configuration was resolved");
            let dynamic_auto =
                reserved.is_some() || c.payload["orchestration"]["mode"] == "agent-auto";
            if current_configuration().map(|row| row.id.as_str()) != Some(selected.id.as_str())
                || (!dynamic_auto && c.payload["workflow_ref"] != selected.data["workflow_ref"])
            {
                return Err(err(
                    "revision_conflict",
                    "启动时工作配置已变化，请重新读取执行规范后启动",
                ));
            }
        }
        // Domain starts use package bindings as defaults for roles the owner has not configured.
        let mut selection_override = domain.map(|_| c.payload.clone());
        if let Some(selection) = &mut selection_override {
            if pinned_domain_selection {
                selection
                    .as_object_mut()
                    .unwrap()
                    .remove("role_agent_bindings");
            } else if let Some(configured) = inherited
                .as_ref()
                .and_then(|row| row.data["role_agent_bindings"].as_object())
                && let Some(defaults) = c.payload["role_agent_bindings"].as_object()
            {
                let bindings = crate::launch_bindings::launch_bindings(
                    self,
                    catalog,
                    c.payload["workflow_ref"].as_str(),
                    &owner.scope,
                    defaults,
                    configured,
                )?;
                selection["role_agent_bindings"] = Value::Object(bindings);
            }
        }
        let selection_payload = selection_override.as_ref().unwrap_or(&c.payload);
        let instance_id = match reserved {
            Some(id) => id.to_owned(),
            None => stable_object_id(self.store.as_ref(), &c.command_id, "workflow-instance")?,
        };
        let inherited_project = owner.id == owner.project
            && inherited
                .as_ref()
                .is_some_and(|r| r.r#type == "project_configuration");
        let configuration = crate::standards::select_work_configuration_for_run(
            catalog,
            &work,
            &owner.scope,
            selection_payload,
            inherited.as_ref(),
            reserved.or_else(|| {
                (improvement.is_some() || inherited_project).then_some(instance_id.as_str())
            }),
            proposal.and_then(|p| p.selected_workflow.as_deref()),
        )?;
        Ok((instance_id, configuration))
    }

    fn bind_launch_inputs(
        &self,
        c: &Command,
        project: &str,
        catalog: &ProjectState,
        configuration: &ConfigurationRecord,
        plan: &ConfiguredWorkflowPlan,
        frozen_entity: Option<&(&DomainWorkflowBinding, Value)>,
    ) -> Result<BTreeMap<String, Value>> {
        let mut inputs: BTreeMap<String, Value> =
            serde_json::from_value(c.payload.get("inputs").cloned().unwrap_or(json!({})))
                .map_err(|e| err("invalid_params", e.to_string()))?;
        if let Some((binding, entity)) = frozen_entity {
            if let Some(saved) = entity["workflow_inputs"].as_object() {
                for (name, value) in saved {
                    inputs.entry(name.clone()).or_insert_with(|| value.clone());
                }
            }
            require(
                !inputs.contains_key(&binding.input),
                "工作流输入不可覆盖冻结的领域对象",
            )?;
            require(
                binding.outputs.keys().all(|port| {
                    plan.document.outputs.get(port).is_some_and(|source| {
                        source.pointer.is_empty() && !source.step.starts_with('$')
                    })
                }),
                "领域交付必须绑定完整的已接纳步骤产物",
            )?;
            inputs.insert(binding.input.clone(), entity["data"].clone());
        }
        self.fill_provided_inputs(project, plan, configuration, &mut inputs)?;
        self.validate_workflow_inputs(catalog, plan, &inputs)?;
        Ok(inputs)
    }
}
