//! Temporary operator selection for a quiescent workflow. This cannot edit the
//! graph, its inputs, permissions, Agent/Skill identities or project defaults.
use super::*;

pub(super) fn preview(
    engine: &Engine,
    root: &WorkflowHeaderFacts,
    facts: &mut ChangeFacts,
    change: &WorkflowChangeSet,
    admission: Option<&ConfigurationRecord>,
    harness: &str,
    model: &str,
) -> Result<NativePreview> {
    change.validate()?;
    let old = &root.instance;
    require(
        change.plan_revision_id == old.active_plan_revision_id,
        "计划已变化",
    )?;
    require(
        old.parent_execution_id.is_none()
            && !old.cancel_requested
            && !old
                .plan
                .document
                .steps
                .iter()
                .any(|s| matches!(s.executor, StepExecutor::Workflow { .. }))
            && old.steps.iter().all(|s| match s.status {
                StepExecutionStatus::Completed | StepExecutionStatus::Skipped => true,
                StepExecutionStatus::Queued => {
                    s.started.is_none()
                        && s.outputs.is_empty()
                        && s.session_id.is_none()
                        && s.tool_call_id.is_none()
                        && s.turn_id.is_none()
                }
                _ => false,
            }),
        "切换要求独立根流程，且仅有已完成、跳过或尚未启动的执行",
    )?;
    if let Some(row) = facts.row(
        engine,
        "controller_owner_source",
        &json!([old.owner_id, false]).to_string(),
    )? {
        require(
            row.data["status"] == "paused" && row.data["root_instance_id"] == root.record.id,
            "请先接管原调度会话，切换后再恢复",
        )?;
    }
    let binding = AgentRuntimeBinding {
        harness_ref: Some(harness.into()),
        model_ref: Some(model.into()),
    };
    let mut plan = old.plan.as_ref().clone();
    let mut state = crate::standards::selection_state(
        &facts.catalog.state,
        &crate::frozen_views::selection_configuration(&plan.execution_selection),
    );
    crate::frozen_views::pin_permission_defaults(&mut state, &plan.permission_locks)?;
    for (role, agent) in &old.role_agent_bindings {
        let composition = state.resolve_agent_with_runtime(agent, Some(&binding))?;
        crate::governance::validate_composition(&state, &composition, &root.record.scope)?;
        for id in [harness, model]
            .into_iter()
            .chain(composition.tools.iter().map(String::as_str))
        {
            plan.definitions
                .insert(id.into(), state.configuration(id)?.clone());
        }
        plan.role_runtime_bindings
            .insert(role.clone(), binding.clone());
    }
    require(
        plan.role_runtime_bindings != old.plan.role_runtime_bindings,
        "运行环境已相同",
    )?;
    for step in &plan.document.steps {
        if !matches!(step.executor, StepExecutor::Agent { .. }) {
            continue;
        }
        let key = format!("{}:{}", plan.workflow_revision_id, step.key);
        let lock = plan
            .permission_locks
            .get_mut(&key)
            .ok_or_else(|| err("storage", "缺少步骤权限锁"))?;
        let selection = step_permission_selection(&state, step)?;
        let next = resolve_scoped_permission_lock(&state, harness, &selection)?;
        require(
            next.harness.profile == lock.harness.profile && next.sandbox == lock.sandbox,
            "运行环境变更不能改变权限",
        )?;
        lock.harness = next.harness;
    }
    let mut footprint = json!({"runtime_change": binding,"executions":[],"reset_tasks":[],"children":[],"tasks":[],"invalidation_causes":{}});
    if let Some(proof) = admission {
        footprint["replanning"] = replanning_trace(engine, root, facts, change, proof)?;
    }
    let preview_hash = configuration_hash(&(
        change,
        &plan,
        &footprint,
        root.record.revision,
        old.control_version,
    ));
    Ok(NativePreview {
        plan,
        bindings: old.role_agent_bindings.clone(),
        inputs: old.inputs.clone(),
        affected: BTreeSet::new(),
        budget_updates: BTreeSet::new(),
        aggregation_updates: BTreeSet::new(),
        bypassed: BTreeSet::new(),
        waivers: vec![],
        footprint,
        preview_hash,
        standard_diff: Value::Null,
        restored_executions: vec![],
        reverted_change_id: None,
    })
}

/// Operator-only selection is not a replan. Preserve the original admission and its
/// cumulative budget/evidence for the next structural change.
fn replanning_trace(
    engine: &Engine,
    root: &WorkflowHeaderFacts,
    facts: &mut ChangeFacts,
    change: &WorkflowChangeSet,
    proof: &ConfigurationRecord,
) -> Result<Value> {
    let old = &root.instance;
    require(
        proof.r#type == "workflow_plan_admission"
            && proof.definition_id == root.record.id
            && proof.scope == root.record.scope,
        "计划归属不符",
    )?;
    let mut trace = if proof.data["plan_revision_id"] == old.active_plan_revision_id {
        json!({"iteration":0,"added_total":0,"evidence":{}})
    } else {
        let key = json!([root.record.id, old.active_plan_revision_id]).to_string();
        let prior = facts
            .row(engine, "workflow_change_for_plan", &key)?
            .ok_or_else(|| err("storage", "缺少上次计划修订"))?;
        let basis = &prior.data["preview"]["footprint"]["replanning"];
        require(
            basis["iteration"].is_u64() && basis["added_total"].is_u64(),
            "缺少修订额度记录",
        )?;
        json!({"iteration":basis["iteration"],"added_total":basis["added_total"],"evidence":basis["evidence"]})
    };
    trace["admission_id"] = json!(proof.id);
    trace["admission_digest"] = json!(proof.content_hash);
    trace["request_digest"] = proof.data["request"]["request_digest"].clone();
    trace["base"] = json!(old.active_plan_revision_id);
    trace["proposal_digest"] = json!(configuration_hash(&json!(change)));
    trace["added"] = json!([]);
    trace["changed"] = json!([]);
    Ok(trace)
}

impl Engine {
    /// The trace an operator's runtime switch leaves in a planned workflow, or None for a
    /// workflow nobody planned.
    pub(crate) fn operator_change_trace(
        &self,
        root: &WorkflowHeaderFacts,
        change: &WorkflowChangeSet,
    ) -> Result<Option<Value>> {
        let mut facts = self.native_change_facts(root, change)?;
        let receipt = format!("workflow-plan-admission:{}", root.instance.root_instance_id);
        let Some(proof) = facts.row(self, "governance", &receipt)? else {
            return Ok(None);
        };
        replanning_trace(self, root, &mut facts, change, &proof).map(Some)
    }
}
