//! Foreach expands the declared collection into actual child roots in one
//! native grant. Work bindings validate each selected owner and frozen catalog.
use crate::{
    concurrency::*,
    governance::record,
    material_commands::stable_object_id,
    platform_facts::one,
    work_owners::WorkOwnerFacts,
    workflow_commits::WorkflowCommit,
    workflow_resources::{WorkflowResources, version},
    workflow_start::queued_execution,
    *,
};
use std::collections::{BTreeMap, BTreeSet};
/// Which works of a collection wait for which others, by owner. A registered work names the
/// ones before it by the key it was planned under. A name outside this collection was dealt
/// with earlier and holds nobody back.
fn members_before(members: &[Value]) -> BTreeMap<String, Vec<String>> {
    let owner = |member: &Value| member["work_ref"]["id"].as_str().map(str::to_owned);
    let owners: BTreeMap<&str, String> = members
        .iter()
        .filter_map(|member| Some((member["data"]["key"].as_str()?, owner(member)?)))
        .collect();
    members
        .iter()
        .filter_map(|member| {
            let before: Vec<String> = member["data"]["dependencies"]
                .as_array()?
                .iter()
                .filter_map(|key| owners.get(key.as_str()?).cloned())
                .collect();
            (!before.is_empty()).then_some((owner(member)?, before))
        })
        .collect()
}

impl WorkflowCommit<'_> {
    pub fn dispatch_native_children(
        &mut self,
        resources: &WorkflowResources,
        step: &StepDefinition,
        execution: &StepExecution,
        facts: &WorkflowFacts,
        existing: usize,
    ) -> Result<()> {
        let StepExecutor::Workflow {
            workflow_ref,
            foreach,
            work_binding,
        } = &step.executor
        else {
            return Err(err("storage", "子流程派发缺少原调用定义"));
        };
        let instance = &resources.instance;
        let child = instance
            .plan
            .definitions
            .get(workflow_ref)
            .ok_or_else(|| err("configuration_required", "子流程不在冻结闭包"))?
            .clone();
        let before = self.engine.store.configuration_snapshot()?;
        let mut catalog = before.state.as_ref().clone();
        let mut source = catalog.resolve_workflow_source(&child)?;
        source.assign_node_ids(&child.id);
        let members = if let Some(collection) = foreach {
            let values = facts
                .value(&collection.source)
                .and_then(Value::as_array)
                .ok_or_else(|| err("invalid_workflow", "集合输入必须为数组"))?;
            require(
                values.len() as u64 >= collection.min_items,
                "集合成员数量不满足冻结配置",
            )?;
            values.iter().cloned().map(Some).collect::<Vec<_>>()
        } else {
            vec![None]
        };
        let frozen_members = members.iter().flatten().cloned().collect::<Vec<_>>();
        let after = members_before(&frozen_members);
        let (_, guards) = crate::workflow_resources::live_workflow_chain(
            self.engine.store.as_ref(),
            &resources.record.id,
            &execution.id,
            resources.execution.status.clone(),
        )?;
        self.witness(guards.versions().iter().cloned())?;
        let group = one(
            self.engine.store.as_ref(),
            "workflow_children_source",
            &execution.id,
        )?;
        require(group.value.is_none(), "原执行已展开子流程")?;
        self.witness([version(&group)])?;
        let input_origins: BTreeMap<_, _> = step
            .inputs
            .iter()
            .filter_map(|(name, binding)| {
                let InputBinding::Source { source } = binding else {
                    return None;
                };
                // The foreach member replaces this port, so it cannot inherit
                // provenance from the invocation binding.
                if foreach
                    .as_ref()
                    .is_some_and(|collection| collection.item_input == *name)
                    || execution.inputs.get(name) != facts.value(source)
                {
                    return None;
                }
                instance
                    .input_origin(source)
                    .map(|origin| (name.clone(), origin))
            })
            .collect();
        let mut records = vec![];
        let mut children = vec![];
        let mut count = existing;
        let mut owners = BTreeSet::new();
        for (item, member) in members.into_iter().enumerate() {
            let child_id = stable_object_id(
                self.engine.store.as_ref(),
                &self.command.command_id,
                &format!("child-instance:{item}"),
            )?;
            let mut inputs = execution.inputs.clone();
            if let (Some(collection), Some(member)) = (foreach, member) {
                inputs.insert(collection.item_input.clone(), member);
            }
            let mut owner = instance.owner_id.clone();
            let mut scope = resources.record.scope.clone();
            let mut bindings = instance.role_agent_bindings.clone();
            let mut plan = instance.plan.as_ref().clone();
            let mut effective = child.clone();
            let mut document = source.clone();
            if let Some(binding) = work_binding {
                let work: WorkReference = serde_json::from_value(
                    inputs
                        .get(&binding.input)
                        .and_then(|v| v.pointer(&binding.pointer))
                        .ok_or_else(|| {
                            err("work_configuration_required", "调用缺少类型化工作引用")
                        })?
                        .clone(),
                )
                .map_err(|e| err("invalid_params", e.to_string()))?;
                let actual = WorkOwnerFacts::read(self.engine.store.as_ref(), work.id())?;
                actual.require_editable()?;
                require(actual.project == instance.project_id, "子工作跨项目")?;
                require(
                    matches!(
                        (&work, actual.owner.resource.kind.as_str()),
                        (WorkReference::Project { .. }, "project")
                            | (WorkReference::Entity { .. }, "governance")
                    ),
                    "工作引用类型与实际对象不符",
                )?;
                require(owners.insert(work.id().to_owned()), "集合重复调用同一工作")?;
                self.witness(actual.read_set.versions().iter().cloned())?;
                let active = one(
                    self.engine.store.as_ref(),
                    "workflow_any_active_owner",
                    work.id(),
                )?;
                require(active.revision == 0, "该工作已有活动流程")?;
                self.witness([version(&active)])?;
                owner = work.id().into();
                scope = actual.scope;
                let inherited = crate::standards::work_configuration(&catalog, &owner).cloned();
                let selection = if let Some(selection) = inherited {
                    selection
                } else {
                    let parent_selection = instance
                        .plan
                        .work_configuration_ref
                        .as_deref()
                        .and_then(|id| catalog.configuration(id).ok())
                        .cloned();
                    // A bound plan has a generated entry; resolve the child
                    // against the project Standard frozen at its admission.
                    let parent_selection = if resources
                        .record
                        .refs
                        .get("sampled_delivery")
                        .is_some_and(|proof| proof["revision"] == instance.active_plan_revision_id)
                    {
                        let id = parent_selection
                            .as_ref()
                            .and_then(|s| s.data["source_configuration_ref"].as_str())
                            .ok_or_else(|| err("invalid_configuration", "交付计划缺少来源配置"))?;
                        Some(catalog.configuration(id)?.clone())
                    } else {
                        parent_selection
                    };
                    let standard = parent_selection
                        .as_ref()
                        .and_then(|r| r.data["standard_ref"].as_str())
                        .or(instance.plan.standard_ref.as_deref());
                    crate::standards::select_work_configuration_for(
                        &mut catalog,
                        &work,
                        &scope,
                        &json!({"standard_ref":standard,"workflow_ref":child.id,"role_agent_bindings":instance.role_agent_bindings,"harness_permission_ref":instance.plan.harness_permission_ref}),
                        parent_selection.as_ref(),
                    )?
                };
                let selected =
                    crate::standards::work_selection_state(&catalog, &selection.data, &scope)?;
                effective = crate::governance::reference(
                    &selected,
                    &text(&selection.data, "workflow_ref")?,
                    "workflow",
                    &scope,
                )?
                .clone();
                if let Some(standard) = selection.data["standard_ref"].as_str() {
                    let base = selection.data["base_workflow_ref"]
                        .as_str()
                        .unwrap_or(&effective.id);
                    standard_entry(&catalog, standard, base, &scope)?;
                }
                bindings = serde_json::from_value(selection.data["role_agent_bindings"].clone())
                    .map_err(|e| err("invalid_configuration", e.to_string()))?;
                plan = self.engine.compile_configured_workflow(
                    &selected,
                    &effective,
                    &scope,
                    Some(&bindings),
                )?;
                plan.standard_ref = selection.data["standard_ref"].as_str().map(str::to_owned);
                plan.base_workflow_ref = selection.data["base_workflow_ref"]
                    .as_str()
                    .map(str::to_owned);
                plan.document_override = catalog.configuration(&effective.id).is_err();
                plan.work_configuration_ref = Some(selection.id);
                document = plan.document.clone();
                crate::standards::check_invocation_contract(&source, &document)?;
            }
            count = count
                .checked_add(document.steps.len())
                .ok_or_else(|| err("resource_exhausted", "子流程展开计数溢出"))?;
            let child_roles: Vec<Option<Id>> = document
                .steps
                .iter()
                .map(|child_step| document.role(child_step).map(str::to_owned))
                .collect();
            for (child_step, role) in document.steps.iter_mut().zip(child_roles) {
                if let Some(lock) = plan
                    .permission_locks
                    .get(&format!("{}:{}", effective.id, child_step.key))
                {
                    let (write, read) =
                        profile_pair_workspace_access(&lock.harness.profile, &lock.sandbox.profile);
                    child_step.access.writable_paths = write;
                    child_step.access.read_only_paths = read;
                    let integration = role
                        .as_deref()
                        .and_then(|role_id| bindings.get(role_id))
                        .and_then(|agent_id| plan.integration_locks.get(agent_id));
                    child_step.access.tool_refs =
                        crate::configured_workflows::effective_step_tool_refs(lock, integration);
                }
            }
            for (name, port) in &document.inputs {
                if port.required {
                    require(inputs.contains_key(name), format!("子流程缺少输入 {name}"))?;
                }
                if let Some(value) = inputs.get(name) {
                    self.engine.enforce_delivery_value(
                        &catalog,
                        plan.definitions
                            .get(&port.delivery_ref)
                            .ok_or_else(|| err("configuration_required", "子流程输入类型未冻结"))?,
                        value,
                    )?;
                }
            }
            let steps = document
                .steps
                .iter()
                .map(|s| {
                    let e = queued_execution(
                        &child_id,
                        &effective.id,
                        s,
                        stable_object_id(
                            self.engine.store.as_ref(),
                            &self.command.command_id,
                            &format!("child-step:{item}:{}", s.node_id),
                        )?,
                        format!("{}/{item}/{}", execution.path, s.key),
                    );
                    Ok(e)
                })
                .collect::<Result<Vec<_>>>()?;
            plan.workflow_revision_id = effective.id.clone();
            plan.document = document;
            let mut runtime = ConfiguredWorkflowInstance {
                active_plan_revision_id: String::new(),
                control_version: 1,
                schema_version: WORKFLOW_INSTANCE_SCHEMA,
                owner_id: owner.clone(),
                workflow_ref: effective.id.clone(),
                project_id: instance.project_id.clone(),
                plan: Arc::new(plan),
                role_agent_bindings: bindings,
                inputs,
                input_origins: input_origins.clone(),
                user_request: instance.user_request.clone(),
                human_governance: instance.human_governance,
                steps,
                status: StepExecutionStatus::Queued,
                paused: false,
                parent_execution_id: Some(execution.id.clone()),
                root_instance_id: instance.root_instance_id.clone(),
                cancel_requested: false,
                approval_grant: None,
            };
            let frozen = crate::orchestration::freeze_plan_record(&mut runtime, &scope, "child")?;
            records.push(frozen);
            let mut invocation = record(
                "workflow_invocation",
                execution.id.clone(),
                resources.record.scope.clone(),
                step.name.clone(),
                1,
                None,
                json!({"parent_execution_id":execution.id,"parent_plan_revision_id":execution.plan_revision_id,"child_instance_id":child_id,"initial_plan_revision_id":runtime.active_plan_revision_id,"owner_id":owner,"member_identity":if work_binding.is_some(){owner}else{item.to_string()},"standard_ref":runtime.plan.standard_ref,"workflow_ref":runtime.workflow_ref,"work_configuration_ref":runtime.plan.work_configuration_ref,"input_digest":configuration_hash(&runtime.inputs)}),
                true,
            );
            invocation.id = stable_object_id(
                self.engine.store.as_ref(),
                &self.command.command_id,
                &format!("workflow-invocation:{item}"),
            )?;
            records.push(invocation);
            self.initialize_rework_budgets(&runtime, &scope, None)?;
            let mut row = record(
                "workflow_instance",
                runtime.owner_id.clone(),
                scope,
                format!("{} · {}", step.name, item + 1),
                1,
                None,
                json!(runtime),
                false,
            );
            row.id = child_id.clone();
            records.push(row);
            children.push(child_id);
        }
        register_template_members(&mut catalog, template_catalog_generation(&before.state));
        let candidate =
            ConfigurationCatalogSnapshot::new(catalog, before.revision, before.repository_ready)?;
        let publication =
            prepare_configuration_publication(self.engine.store.as_ref(), &before, &candidate)?;
        self.witness(publication.read_set.versions().iter().cloned())?;
        for change in publication.changes {
            self.change(change)?;
        }
        for row in records {
            let key = ResourceKey::new("governance", &row.id);
            self.witness([ResourceVersion {
                resource: key.clone(),
                revision: 0,
            }])?;
            self.change(ResourceChange {
                resource: key,
                value: self
                    .engine
                    .store
                    .encode_configuration_record(&candidate, &row)?,
            })?;
        }
        self.new_record(record("workflow_children",execution.id.clone(),resources.record.scope.clone(),step.name.clone(),1,None,json!({"children":children,"foreach":foreach.is_some(),"collection":{"value":frozen_members},"after":after,"max_concurrency":foreach.as_ref().map_or(1,|c|c.max_concurrency)}),true),"workflow-children")?;
        Ok(())
    }
}
