//! Plan preview over a complete configuration catalog and explicitly selected
//! actual runtime facts. No whole-project snapshot or synthetic runtime state.
use crate::{
    concurrency::*,
    platform_facts::{one, restored},
    workflow_commits::WorkflowHeaderFacts,
    workflow_resources::version,
    *,
};
use std::collections::{BTreeMap, BTreeSet};

/// The authority of a change a manager may only make once a person approved it.
pub(crate) const HUMAN_AUTHORITY: &str = "human";

#[path = "bound_operations.rs"]
mod bound_operations;
#[path = "runtime_change.rs"]
mod runtime_change;

// A duration amendment is deliberately narrower than a structural grant.
// In particular, tools and read permissions must match the fully compiled step.
// The stopped attempt either had no effect, or was reconciled as an interrupted
// attempt whose kept workspace the successor continues (as a retry would).
pub(crate) fn stopped_agent_timeout(
    prior: &StepDefinition,
    next: &StepDefinition,
    run: &StepExecution,
) -> bool {
    let mut allowed = prior.clone();
    allowed.budget.timeout_seconds = next.budget.timeout_seconds;
    allowed == *next
        && next.budget.timeout_seconds > prior.budget.timeout_seconds
        && next.budget.timeout_seconds <= 86400
        && prior
            .budget
            .time_limits
            .as_ref()
            .is_none_or(|limits| next.budget.timeout_seconds <= limits.wall_seconds)
        && matches!(prior.executor, StepExecutor::Agent { role_ref: Some(_) })
        && prior.confirmation == ConfirmationPolicy::Automatic
        && !prior
            .tags
            .iter()
            .any(|tag| tag.starts_with("required-decision:"))
        && run.node_id == prior.node_id
        && run.step == prior.key
        && matches!(
            run.status,
            StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
        )
        && run.outputs.is_empty()
        && run.budget_wait_started.is_none()
        && (run.failure.as_ref().is_some_and(|f| {
            f.kind == ExecutionFailureKind::Technical
                && f.effect == ExecutionFailureEffect::NotApplied
        }) || crate::workflow_recovery::interrupted_agent_retry_safe(run))
        && run
            .started
            .zip(run.finished)
            .is_some_and(|(start, finish)| {
                finish
                    .saturating_sub(start)
                    .saturating_sub(run.budget_waited_ms)
                    > prior.budget.timeout_seconds.saturating_mul(1000)
            })
}

// A decision is part of the admitted contract. Replanning may change the
// work feeding it, but may never erase or replace the decision itself.
//
// A delegation join only guards that no unsigned delivery is consumed. Once every delegation
// of the root is signed off it has done that, so its own tool call may take more references
// (`settled`). Its identity, tags, order and every existing reference stay exactly as signed.
fn preserve_decisions(
    before: &[devdesk_domain::StepDefinition],
    after: &[devdesk_domain::StepDefinition],
    bypassed: &BTreeSet<String>,
    waivers: &[(String, String)],
    settled: bool,
) -> Result<()> {
    for prior in before.iter().filter(|step| {
        step.tags.iter().any(|t| {
            t.starts_with("required-decision:")
                || matches!(t.as_str(), "delegation-join" | "delegation-accepted")
        })
    }) {
        require(
            after
                .iter()
                .any(|step| step == prior || (settled && amends_join(prior, step)))
                && !bypassed.contains(&prior.key)
                && !waivers.iter().any(|(node, _)| node == &prior.node_id),
            "强制人工决定不可删除、替换、跳过或豁免",
        )?;
    }
    Ok(())
}

/// The one change a settled join admits: more references on the same tool call.
fn amends_join(
    prior: &devdesk_domain::StepDefinition,
    next: &devdesk_domain::StepDefinition,
) -> bool {
    let carries_decision = prior.tags.iter().any(|t| {
        t.starts_with("required-decision:")
            || t.starts_with("business-decision:")
            || t == "delegation-accepted"
    });
    let mut allowed = prior.clone();
    allowed.executor = next.executor.clone();
    !carries_decision
        && devdesk_domain::amendable_tool(prior)
        && allowed == *next
        && devdesk_domain::appended_arguments(&prior.executor, &next.executor).is_some_and(
            |added| {
                added.iter().all(|(_, binding)| {
                    matches!(binding, devdesk_domain::InputBinding::Source { .. })
                })
            },
        )
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct NativePreview {
    pub plan: ConfiguredWorkflowPlan,
    pub bindings: BTreeMap<Id, Id>,
    pub inputs: BTreeMap<String, Value>,
    pub affected: BTreeSet<String>,
    #[serde(default)]
    pub budget_updates: BTreeSet<String>,
    #[serde(default)]
    pub aggregation_updates: BTreeSet<String>,
    pub bypassed: BTreeSet<String>,
    pub waivers: Vec<(String, String)>,
    pub footprint: Value,
    pub preview_hash: String,
    #[serde(default)]
    pub standard_diff: Value,
    #[serde(default)]
    pub restored_executions: Vec<StepExecution>,
    #[serde(default)]
    pub reverted_change_id: Option<Id>,
}
pub(crate) struct ChangeFacts {
    pub catalog: Arc<ConfigurationCatalogSnapshot>,
    pub records: BTreeMap<Id, ConfigurationRecord>,
    pub reads: ReadSet,
}

fn local_role_rebinding<'a>(
    old: &'a ConfiguredWorkflowInstance,
    bindings: &BTreeMap<Id, Id>,
    operations: &[WorkflowChangeOperation],
) -> Option<BTreeSet<&'a str>> {
    if bindings == &old.role_agent_bindings {
        return Some(BTreeSet::new());
    }
    if !bindings.keys().eq(old.role_agent_bindings.keys())
        || !operations.iter().all(|op| {
            matches!(
                op,
                WorkflowChangeOperation::SetBindings { .. }
                    | WorkflowChangeOperation::BindInput { .. }
            )
        })
    {
        return None;
    }
    let changed_roles = bindings
        .iter()
        .filter(|(role, agent)| old.role_agent_bindings.get(*role) != Some(*agent))
        .map(|(role, _)| role.as_str())
        .collect::<BTreeSet<_>>();
    let root = &old.plan.document;
    let changed_orchestrator = |document: &WorkflowDefinition| {
        document
            .orchestrator_role_ref
            .as_deref()
            .is_some_and(|role| changed_roles.contains(role))
    };
    if changed_orchestrator(root) {
        return None;
    }
    let child_workflows = |document: &WorkflowDefinition| {
        document
            .steps
            .iter()
            .filter_map(|step| match &step.executor {
                StepExecutor::Workflow { workflow_ref, .. } => Some(workflow_ref.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let mut pending = child_workflows(root);
    let mut visited_workflows = BTreeSet::new();
    while let Some(workflow_ref) = pending.pop() {
        if !visited_workflows.insert(workflow_ref.clone()) {
            continue;
        }
        let child: WorkflowDefinition = old.plan.definitions.get(&workflow_ref)?.decode().ok()?;
        if changed_orchestrator(&child)
            || child.steps.iter().any(|step| {
                child
                    .role(step)
                    .is_some_and(|role| changed_roles.contains(role))
            })
        {
            return None;
        }
        pending.extend(child_workflows(&child));
    }
    let mut used_roles = BTreeSet::new();
    let mut steps = BTreeSet::new();
    for step in &root.steps {
        if let Some(role) = root.role(step).filter(|role| changed_roles.contains(role)) {
            used_roles.insert(role);
            steps.insert(step.key.as_str());
        }
    }
    (used_roles == changed_roles).then_some(steps)
}

impl ChangeFacts {
    fn record(&self, id: &str) -> Result<&ConfigurationRecord> {
        self.records
            .get(id)
            .or_else(|| self.catalog.record(id))
            .ok_or_else(|| err("not_found", format!("计划变更来源缺失: {id}")))
    }
    fn row(
        &mut self,
        engine: &Engine,
        kind: &str,
        id: &str,
    ) -> Result<Option<ConfigurationRecord>> {
        let row = one(engine.store.as_ref(), kind, id)?;
        self.reads = self.reads.merge([version(&row)])?;
        if row.value.is_none() {
            return Ok(None);
        }
        let actual = restored(engine, &row)?;
        self.records.insert(actual.id.clone(), actual.clone());
        Ok(Some(actual))
    }
}
/// What separates a change a person is asked to approve from one that was previewed.
fn unpreviewed(arguments: &Value, revision: u64, control_version: u64) -> String {
    let missing: Vec<&str> = [
        "instance_id",
        "plan_revision_id",
        "expected_revision",
        "control_version",
        "changeset",
        "preview_hash",
    ]
    .into_iter()
    .filter(|field| arguments[*field].is_null())
    .collect();
    let mut wrong = Vec::new();
    if !missing.is_empty() {
        wrong.push(format!("arguments 缺少 {}", missing.join("、")));
    }
    for (field, current) in [
        ("expected_revision", revision),
        ("control_version", control_version),
    ] {
        if !arguments[field].is_null() && arguments[field] != current {
            wrong.push(format!(
                "arguments.{field} 为 {}，当前为 {current}",
                arguments[field]
            ));
        }
    }
    if !arguments["preview_hash"].is_null() {
        wrong.push(
            "arguments.preview_hash 与此 changeset 在当前流程状态下的预演结果不符，可能是 changeset（含 reason）与预演时不同，或预演后流程有了新进展"
                .into(),
        );
    }
    format!(
        "请求批准计划变更前先调用 workflow.change.preview。{}。请用同一 changeset 重新预演。返回中有 approval 时，把 approval.arguments 整个原样填入 arguments；没有时按本次预演的 changeset、preview_hash 和当前版本填齐上述六个字段。批准后原样提交，只补 decision_ref",
        wrong.join("；")
    )
}

#[test]
fn an_unpreviewed_change_says_what_differs_from_its_preview() {
    let said = unpreviewed(
        &json!({"instance_id":"i","plan_revision_id":"p","changeset":{}}),
        4,
        2,
    );
    assert!(
        said.contains("arguments 缺少 expected_revision、control_version、preview_hash"),
        "{said}"
    );
    let said = unpreviewed(
        &json!({"instance_id":"i","plan_revision_id":"p","changeset":{},"expected_revision":3,
            "control_version":2,"preview_hash":"h"}),
        4,
        2,
    );
    for part in [
        "expected_revision 为 3，当前为 4",
        "preview_hash 与此 changeset",
        "approval.arguments",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(
        !said.contains("缺少") && !said.contains("control_version 为"),
        "{said}"
    );
}

impl Engine {
    pub(crate) fn unchanged_change_executions(
        &self,
        root: &WorkflowHeaderFacts,
        change_id: &str,
    ) -> Result<(Vec<StepExecution>, ReadSet)> {
        let selected = one(self.store.as_ref(), "governance", change_id)?;
        let change = restored(self, &selected)?;
        require(
            change.r#type == "workflow_change"
                && change.definition_id == root.record.id
                && change.data["status"] == "applied"
                && change.data["new_plan_revision_id"] == root.instance.active_plan_revision_id,
            "只能核对当前计划的已应用变更",
        )?;
        let changes: WorkflowChangeSet = serde_json::from_value(change.data["changeset"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        require(
            changes.operations.iter().all(|op| {
                matches!(
                    op,
                    WorkflowChangeOperation::ReplacePlan { .. }
                        | WorkflowChangeOperation::UpsertStep { .. }
                        | WorkflowChangeOperation::UpsertStage { .. }
                )
            }),
            "只能恢复节点修订中未受影响的执行，不能撤销输入、范围或外部作用",
        )?;
        let mut facts = self.native_change_facts(root, &changes)?;
        facts.reads = facts.reads.merge([version(&selected)])?;
        let previous = facts
            .row(self, "governance", &changes.plan_revision_id)?
            .ok_or_else(|| err("not_found", "原冻结计划缺失"))?;
        require(
            previous.r#type == "workflow_plan_revision"
                && previous.data["instance_id"] == root.record.id,
            "原冻结计划归属不符",
        )?;
        let source: NativePreview = serde_json::from_value(change.data["preview"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        require(
            source.plan.document == root.instance.plan.document
                && previous.data["inputs"] == json!(root.instance.inputs)
                && previous.data["role_agent_bindings"] == json!(root.instance.role_agent_bindings),
            "应用后的合同、输入或绑定已变化",
        )?;
        let archived: Vec<StepExecution> =
            serde_json::from_value(source.footprint["executions"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        for execution in &archived {
            let history = facts
                .row(self, "workflow_history_source", &execution.id)?
                .ok_or_else(|| err("not_found", "不可变执行历史缺失"))?;
            require(
                history.immutable
                    && history.r#type == "workflow_execution_history"
                    && history.definition_id == execution.id
                    && history.data == json!(execution),
                "原执行与不可变历史不符",
            )?;
        }
        let mut original = root.instance.as_ref().clone();
        original.plan = serde_json::from_value(previous.data["plan"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        original.workflow_ref = original.plan.workflow_revision_id.clone();
        original.active_plan_revision_id = changes.plan_revision_id.clone();
        original.control_version = change.data["control_version"]
            .as_u64()
            .ok_or_else(|| err("storage", "原控制版本缺失"))?;
        original.steps = original
            .plan
            .document
            .steps
            .iter()
            .map(|step| {
                archived
                    .iter()
                    .chain(root.instance.steps.iter())
                    .find(|e| e.node_id == step.node_id)
                    .cloned()
                    .ok_or_else(|| err("storage", "原执行集合不完整"))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut row = root.record.restored(self.store.as_ref())?;
        row.data = json!(original);
        let corrected = self.native_change_preview_in(&facts, &row, &changes)?;
        let restored = archived
            .into_iter()
            .filter(|execution| {
                !corrected.affected.contains(&execution.step)
                    && matches!(
                        execution.status,
                        StepExecutionStatus::Completed | StepExecutionStatus::Skipped
                    )
                    && root.instance.plan.document.steps.iter().any(|step| {
                        step.node_id == execution.node_id
                            && !matches!(step.executor, StepExecutor::Workflow { .. })
                            && configuration_hash(step) == execution.contract_digest
                    })
            })
            .collect::<Vec<_>>();
        require(!restored.is_empty(), "没有可恢复的未受影响执行")?;
        Ok((restored, facts.reads))
    }

    pub(crate) fn native_change_facts(
        &self,
        root: &WorkflowHeaderFacts,
        change: &WorkflowChangeSet,
    ) -> Result<ChangeFacts> {
        let catalog = self.store.configuration_snapshot()?;
        let mut facts = ChangeFacts {
            reads: ReadSet::new(vec![
                version(&root.header),
                ResourceVersion {
                    resource: ResourceKey::new("catalog_clock", "configuration"),
                    revision: catalog.revision,
                },
            ])?,
            catalog,
            records: BTreeMap::new(),
        };
        let mut todo = vec![(root.record.id.clone(), root.instance.clone(), 0)];
        let mut seen = BTreeSet::new();
        while let Some((id, instance, depth)) = todo.pop() {
            require(seen.insert(id.clone()), "实际子树存在环")?;
            if id != root.record.id {
                let row = WorkflowHeaderFacts::read(self, &id)?;
                facts.reads = facts.reads.merge([version(&row.header)])?;
                facts
                    .records
                    .insert(id.clone(), row.record.restored(self.store.as_ref())?);
            }
            for e in &instance.steps {
                if matches!(
                    instance
                        .plan
                        .document
                        .steps
                        .iter()
                        .find(|s| s.node_id == e.node_id)
                        .map(|s| &s.executor),
                    Some(StepExecutor::Workflow { .. })
                ) {
                    facts.row(self, "workflow_stop_source", &e.id)?;
                }
                if let Some(children) = facts.row(self, "workflow_children_source", &e.id)? {
                    for id in children.data["children"]
                        .as_array()
                        .ok_or_else(|| err("storage", "子流程集合缺失"))?
                    {
                        let child = WorkflowHeaderFacts::read(
                            self,
                            id.as_str()
                                .ok_or_else(|| err("storage", "子流程 ID 无效"))?,
                        )?;
                        require(
                            child.instance.parent_execution_id.as_deref() == Some(e.id.as_str()),
                            "子流程实际归属不符",
                        )?;
                        todo.push((child.record.id.clone(), child.instance.clone(), depth + 1));
                    }
                }
                if e.status == StepExecutionStatus::Skipped {
                    facts.row(
                        self,
                        "workflow_change_for_plan",
                        &json!([id, e.plan_revision_id]).to_string(),
                    )?;
                }
            }
        }
        for op in &change.operations {
            match op {
                WorkflowChangeOperation::AdoptReworkBaseline { policy, .. } => {
                    let id = crate::workflow_rework::budget_id(&root.instance, policy);
                    require(
                        facts.row(self, "governance", &id)?.is_none(),
                        "已有业务返工计数不能重新起算",
                    )?;
                }
                WorkflowChangeOperation::RevertChange { change_id } => {
                    let prior = facts
                        .row(self, "governance", change_id)?
                        .ok_or_else(|| err("not_found", "原变更缺失"))?;
                    let old = text(&prior.data["changeset"], "plan_revision_id")?;
                    facts.row(self, "governance", &old)?;
                    for e in prior.data["preview"]["footprint"]["executions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                    {
                        facts.row(self, "workflow_history_source", &text(e, "id")?)?;
                    }
                }
                _ => {}
            }
        }
        fn materials(value: &Value, ids: &mut BTreeSet<Id>) {
            match value {
                Value::Object(fields) => {
                    if fields.get("type").and_then(Value::as_str) == Some("material")
                        && let Some(id) = fields.get("material_ref").and_then(Value::as_str)
                    {
                        ids.insert(id.into());
                    }
                    for value in fields.values() {
                        materials(value, ids);
                    }
                }
                Value::Array(values) => {
                    for value in values {
                        materials(value, ids);
                    }
                }
                _ => {}
            }
        }
        let mut ids = BTreeSet::new();
        materials(&json!(change), &mut ids);
        materials(&json!(root.instance.plan.document), &mut ids);
        for id in ids {
            facts.row(self, "governance", &id)?;
        }
        Ok(facts)
    }
    pub(crate) fn prepare_native_change_preview(
        &self,
        root: &WorkflowHeaderFacts,
        change: &WorkflowChangeSet,
    ) -> Result<(NativePreview, ChangeFacts)> {
        let mut facts = self.native_change_facts(root, change)?;
        let instance = &root.instance;
        let receipt_id = format!("workflow-plan-admission:{}", instance.root_instance_id);
        let admission = facts.row(self, "governance", &receipt_id)?;
        if let [
            WorkflowChangeOperation::SetRuntime {
                harness_ref,
                model_ref,
            },
        ] = change.operations.as_slice()
        {
            let preview = runtime_change::preview(
                self,
                root,
                &mut facts,
                change,
                admission.as_ref(),
                harness_ref,
                model_ref,
            )?;
            return Ok((preview, facts));
        }
        if let [
            WorkflowChangeOperation::AppendRepair {
                policy,
                execution_id,
                ..
            },
        ] = change.operations.as_slice()
        {
            self.require_appendable_repair(root, policy, execution_id.as_deref())?;
        }
        let record = root.record.restored(self.store.as_ref())?;
        let mut preview = self.native_change_preview_in(&facts, &record, change)?;
        bound_operations::preserve(self, &mut facts, root, &preview)?;
        if let Some(proof) = admission {
            crate::discussion_rules::validate_revision(
                &instance.plan.document,
                &preview.plan.document,
                &proof.data["request"]["rules"],
            )?;
            let basis = self.revision_basis(root, change, &mut facts, &proof, &preview)?;
            let tools = &instance.plan.tool_bindings;
            // A step that leaves takes its own tool along.
            let same_tools = if basis["authority"] == HUMAN_AUTHORITY {
                preview
                    .plan
                    .tool_bindings
                    .iter()
                    .all(|(id, tool)| json!(tools.get(id)) == json!(tool))
            } else {
                preview.plan.tool_bindings == *tools
            };
            require(
                preview.bindings == instance.role_agent_bindings
                    && preview.inputs == instance.inputs
                    && preview.plan.integration_locks == instance.plan.integration_locks
                    && same_tools,
                "自动修订不能改变执行身份、输入或工具权限",
            )?;
            for (key, lock) in &preview.plan.permission_locks {
                let prior = &instance.plan.permission_locks;
                require(
                    if let Some(previous) = prior.get(key) {
                        previous == lock
                    } else {
                        prior.values().any(|v| v == lock)
                    },
                    "自动修订不能引入新的权限锁",
                )?;
            }
            preview.preview_hash = configuration_hash(&(&preview.preview_hash, &basis));
            preview.footprint["replanning"] = basis;
        }
        Ok((preview, facts))
    }

    fn revision_basis(
        &self,
        root: &WorkflowHeaderFacts,
        change: &WorkflowChangeSet,
        facts: &mut ChangeFacts,
        admission: &ConfigurationRecord,
        preview: &NativePreview,
    ) -> Result<Value> {
        let affected = &preview.affected;
        let instance = &root.instance;
        require(
            admission.r#type == "workflow_plan_admission"
                && admission.definition_id == root.record.id
                && admission.scope == root.record.scope
                && !instance.cancel_requested
                && !instance.paused,
            "自动计划只能在原目标与生效中的调度范围内修订",
        )?;
        let first = admission.data["plan_revision_id"] == instance.active_plan_revision_id;
        let previous = if first {
            Value::Null
        } else {
            let id = json!([root.record.id, instance.active_plan_revision_id]).to_string();
            let prior = facts
                .row(self, "workflow_change_for_plan", &id)?
                .ok_or_else(|| err("storage", "自动计划缺少上次修订"))?;
            prior.data["preview"]["footprint"]["replanning"].clone()
        };
        let (count, added) = if first {
            (0, 0)
        } else {
            (
                previous["iteration"]
                    .as_u64()
                    .ok_or_else(|| err("storage", "缺少修订次数"))?,
                previous["added_total"]
                    .as_u64()
                    .ok_or_else(|| err("storage", "缺少新增节点用量"))?,
            )
        };
        let extension = if let [WorkflowChangeOperation::UpsertStep { step }] =
            change.operations.as_slice()
            && let Some(prior) = instance
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.key == step.key)
            && let Some(run) = instance.steps.iter().find(|s| s.node_id == prior.node_id)
            && stopped_agent_timeout(prior, step, run)
        {
            let stopped = facts
                .row(self, "workflow_stop_source", &run.id)?
                .ok_or_else(|| err("blocked", "延期缺少原执行的超时停止记录"))?;
            let resources = root.step(self, &run.id)?;
            self.require_execution_time(&resources)?;
            let (attempts, used) = self.logical_retries(&resources)?;
            facts.reads = facts.reads.merge([version(&attempts)])?;
            require(
                stopped.immutable
                    && stopped.r#type == "workflow_stop"
                    && stopped.scope == root.record.scope
                    && stopped.definition_id == run.id
                    && stopped.data["origin"]["kind"] == "runtime_coordinator"
                    && stopped.data["origin"]["execution_id"] == run.id
                    && stopped.data["origin"]["workflow_instance_id"] == root.record.id
                    && used < prior.budget.retry_limit
                    && affected.contains(&step.key)
                    && instance.steps.iter().all(|s| {
                        !affected.contains(&s.step)
                            || s.id == run.id
                            || (s.status == StepExecutionStatus::Queued
                                && s.started.is_none()
                                && s.outputs.is_empty())
                    }),
                "仅可延长已核对未生效或已保留工作区的超时 Agent，且不能替换下游已启动的执行",
            )?;
            Some(run)
        } else {
            None
        };
        let summary = if let Some(run) = extension {
            let gates = instance
                .plan
                .document
                .steps
                .iter()
                .filter(|s| {
                    affected.contains(&s.key) && s.confirmation == ConfirmationPolicy::Human
                })
                .map(|s| &s.node_id)
                .collect::<Vec<_>>();
            json!({"added":[],"changed":[run.step],"human_gates":gates})
        } else if change.cited_repair().is_some() {
            // 修复步骤由返工策略声明，照原步骤复制，主管没有增减内容的余地。
            StructuralGrant::signed_revision(
                &instance.plan.document,
                &preview.plan.document,
                change,
            )?
        } else {
            let document = &instance.plan.document;
            let base = &instance.plan.workflow_revision_id;
            match StructuralGrant::runtime_revision(document, base, change) {
                Ok(summary) => summary,
                // Beyond what a manager may do alone. Whoever decides needs the exact effect.
                Err(refused) => {
                    let mut summary =
                        StructuralGrant::signed_revision(document, &preview.plan.document, change)
                            .map_err(|_| refused.clone())?;
                    summary["beyond"] = json!(refused.message);
                    summary
                }
            }
        };
        let mut evidence = BTreeMap::new();
        for step in &instance.steps {
            if step.status == StepExecutionStatus::Completed && !step.outputs.is_empty()
                || extension.is_some_and(|timed_out| timed_out.id == step.id)
                || step.status == StepExecutionStatus::Failed
                    && step
                        .failure
                        .as_ref()
                        .is_some_and(|f| f.effect == ExecutionFailureEffect::NotApplied)
            {
                evidence.insert(&step.id,json!({"step":step.step,"plan_revision_id":step.plan_revision_id,
                    "input_digest":step.input_digest,"outputs":step.outputs,"failure":step.failure}));
            }
        }
        let progress = configuration_hash(&evidence);
        require(
            evidence.iter().any(|(id, item)| {
                let old = &previous["evidence"][id.as_str()];
                old.is_null()
                    || old["outputs"] != item["outputs"]
                    || old["failure"] != item["failure"]
            }),
            "自动修订需要上次计划之后的新交付或明确未生效的失败回执",
        )?;
        facts.reads = facts.reads.merge([ResourceVersion {
            resource: ResourceKey::new("governance", &root.record.id),
            revision: root.record.revision,
        }])?;
        let mut basis = json!({"admission_id":admission.id,"admission_digest":admission.content_hash,
            "request_digest":admission.data["request"]["request_digest"],"base":instance.active_plan_revision_id,
            "control_version":instance.control_version,"progress":progress,"evidence":evidence,
            "iteration":count+1,"added_total":added+summary["added"].as_array().map_or(0,Vec::len) as u64,
            "added":summary["added"],"changed":summary["changed"],"human_gates":summary["human_gates"],
            "proposal_digest":configuration_hash(&json!(change))});
        if summary["beyond"].is_string() {
            basis["authority"] = json!(HUMAN_AUTHORITY);
            basis["beyond"] = summary["beyond"].clone();
            basis["removed"] = summary["removed"].clone();
        }
        Ok(basis)
    }

    /// Refuses to ask a person for a change that could not be applied once approved.
    pub(crate) fn require_applicable_change(
        &self,
        root: &WorkflowHeaderFacts,
        arguments: &Value,
        context: &InvocationContext,
    ) -> Result<()> {
        let change: WorkflowChangeSet = serde_json::from_value(arguments["changeset"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        if change.operations.iter().any(|op| {
            matches!(
                op,
                WorkflowChangeOperation::SetRuntime { .. }
                    | WorkflowChangeOperation::AdoptProjectRuntime { .. }
            )
        }) {
            return Ok(());
        }
        let (preview, _) = self.prepare_native_change_preview(root, &change)?;
        if arguments["preview_hash"] == context.review_hash(&preview.preview_hash) {
            return Ok(());
        }
        Err(err(
            "blocked",
            unpreviewed(
                arguments,
                root.record.revision,
                root.instance.control_version,
            ),
        ))
    }

    pub(crate) fn preview_native_workflow_change(&self, p: &Value) -> Result<Value> {
        let root = WorkflowHeaderFacts::read(
            self,
            p["id"]
                .as_str()
                .or_else(|| p["instance_id"].as_str())
                .ok_or_else(|| err("invalid_params", "缺少流程"))?,
        )?;
        let change: WorkflowChangeSet = serde_json::from_value(p["changeset"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        if let Some(configuration_ref) = change.saved_runtime() {
            return self.preview_project_runtime(&root, &change, configuration_ref);
        }
        let (preview, _) = self.prepare_native_change_preview(&root, &change)?;
        let c = Command {
            command_id: "preview-only".into(),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: root.record.id.clone(),
            },
            Some(root.instance.project_id.clone()),
        );
        let mut selection = crate::workflow_commits::WorkflowCommit::new(
            self,
            "query.workflow.change.preview",
            &c,
            &context,
        )?;
        let mut stop = vec![];
        for e in root
            .instance
            .steps
            .iter()
            .filter(|e| preview.affected.contains(&e.step))
        {
            if selection.execution_active(&root.step(self, &e.id)?)? {
                stop.push(e.id.clone());
            }
        }
        let affected_tickets = crate::workflow_delegation::affected_by_plan_change(
            self,
            &root.instance.root_instance_id,
            &root.instance.steps,
            &preview.affected,
        )?;
        let approval = (preview.footprint["replanning"]["authority"] == HUMAN_AUTHORITY).then(|| {
            json!({"operation":"workflow.change.apply",
                "guidance":"这份变更超出自动修订范围，须由人批准。先用 workflow.decision.request 提交下面的 operation 和 arguments，批准后原样调用 workflow.change.apply，只补 decision_ref。",
                "arguments":{"instance_id":root.record.id,"plan_revision_id":root.instance.active_plan_revision_id,
                    "expected_revision":root.record.revision,"control_version":root.instance.control_version,
                    "changeset":change,"preview_hash":preview.preview_hash}})
        });
        let next = change.cited_repair().map(|_| {
            json!({"operation":"workflow.change.apply",
                "arguments":{"instance_id":root.record.id,"plan_revision_id":root.instance.active_plan_revision_id,
                    "expected_revision":root.record.revision,"control_version":root.instance.control_version,
                    "changeset":change,"preview_hash":preview.preview_hash}})
        });
        Ok(
            json!({"approval":approval,"next":next,"affected_tickets":affected_tickets,"preview_hash":preview.preview_hash,"replanning":preview.footprint["replanning"],"standard_ref":preview.plan.standard_ref,"standard_diff":preview.standard_diff,"invalidation_causes":preview.footprint["invalidation_causes"],"before_standard_ref":root.instance.plan.standard_ref,"affected":preview.affected,"budget_updates":preview.budget_updates,"aggregation_updates":preview.aggregation_updates,"bypassed":preview.bypassed,"waivers":preview.waivers,"must_stop":stop,"document":preview.plan.document,"plan_revision_id":root.instance.active_plan_revision_id,"changeset":change,"reverted_change_id":preview.reverted_change_id,"restored_execution_ids":preview.restored_executions.iter().map(|e|&e.id).collect::<Vec<_>>()}),
        )
    }
    fn revert_native_preview(
        &self,
        facts: &ChangeFacts,
        row: &ConfigurationRecord,
        old: &ConfiguredWorkflowInstance,
        changes: &WorkflowChangeSet,
        change_id: &str,
    ) -> Result<NativePreview> {
        let change = facts.record(change_id)?;
        require(
            change.r#type == "workflow_change"
                && change.definition_id == row.id
                && change.data["status"] == "applied"
                && change.data["new_plan_revision_id"] == old.active_plan_revision_id,
            "只能回退本实例最近已应用的变更",
        )?;
        let source_changes: WorkflowChangeSet =
            serde_json::from_value(change.data["changeset"].clone())
                .map_err(|e| err("invalid_configuration", e.to_string()))?;
        require(
            source_changes
                .operations
                .iter()
                .all(|op| matches!(op, WorkflowChangeOperation::UpsertStep { .. })),
            "只支持回退节点修订，不撤销输入、范围、豁免或外部作用",
        )?;
        let previous = facts.record(&source_changes.plan_revision_id)?;
        require(
            previous.r#type == "workflow_plan_revision" && previous.data["instance_id"] == row.id,
            "原计划不属于此实例",
        )?;
        let source: NativePreview = serde_json::from_value(change.data["preview"].clone())
            .map_err(|e| err("invalid_configuration", e.to_string()))?;
        let plan: ConfiguredWorkflowPlan = serde_json::from_value(previous.data["plan"].clone())
            .map_err(|e| err("invalid_configuration", e.to_string()))?;
        require(
            json!(old.plan) == json!(source.plan)
                && json!(old.inputs) == previous.data["inputs"]
                && json!(old.role_agent_bindings) == previous.data["role_agent_bindings"],
            "当前合同或输入已变化",
        )?;
        // Child calls could have changed descendants even without tool outputs.
        require(
            plan.document
                .steps
                .iter()
                .chain(source.plan.document.steps.iter())
                .all(|s| {
                    !source.affected.contains(&s.key)
                        || !matches!(s.executor, StepExecutor::Workflow { .. })
                }),
            "回退不能恢复子流程调用",
        )?;
        let executions: Vec<_> = old
            .steps
            .iter()
            .filter(|e| source.affected.contains(&e.step))
            .cloned()
            .collect();
        require(
            executions.iter().all(|e| {
                e.status == StepExecutionStatus::Queued
                    && e.inputs.is_empty()
                    && e.input_digest.is_empty()
                    && e.outputs.is_empty()
                    && e.session_id.is_none()
                    && e.turn_id.is_none()
                    && e.tool_call_id.is_none()
                    && e.started.is_none()
                    && e.finished.is_none()
            }),
            "替代执行已经启动，不能回退",
        )?;
        let restored: Vec<StepExecution> =
            serde_json::from_value(source.footprint["executions"].clone())
                .map_err(|e| err("invalid_configuration", e.to_string()))?;
        require(!restored.is_empty(), "原变更没有可恢复执行")?;
        for execution in &restored {
            require(
                execution.workflow_instance_id == row.id
                    && facts.records.values().any(|r| {
                        r.r#type == "workflow_execution_history"
                            && r.definition_id == execution.id
                            && r.data == json!(execution)
                    })
                    && plan.document.steps.iter().any(|s| {
                        s.node_id == execution.node_id
                            && configuration_hash(s) == execution.contract_digest
                    }),
                "原执行与不可变历史或原合同不符",
            )?;
        }
        let footprint = json!({"executions":executions,"tasks":[],"children":[]});
        let preview_hash = configuration_hash(&(changes, &plan, &restored, &footprint));
        Ok(NativePreview {
            standard_diff: json!({"restored_standard_ref":plan.standard_ref}),
            plan,
            bindings: old.role_agent_bindings.clone(),
            inputs: old.inputs.clone(),
            affected: source.affected,
            budget_updates: BTreeSet::new(),
            aggregation_updates: BTreeSet::new(),
            bypassed: BTreeSet::new(),
            waivers: vec![],
            footprint,
            preview_hash,
            restored_executions: restored,
            reverted_change_id: Some(change_id.to_owned()),
        })
    }

    fn native_change_preview_in(
        &self,
        facts: &ChangeFacts,
        row: &ConfigurationRecord,
        changes: &WorkflowChangeSet,
    ) -> Result<NativePreview> {
        changes.validate()?;
        let old: ConfiguredWorkflowInstance = row.decode()?;
        require(
            changes.plan_revision_id == old.active_plan_revision_id,
            "计划已变化",
        )?;
        if let Some(change_id) = changes.operations.iter().find_map(|op| match op {
            WorkflowChangeOperation::RevertChange { change_id } => Some(change_id),
            _ => None,
        }) {
            require(changes.operations.len() == 1, "回退必须单独预演和应用")?;
            let restored = self.revert_native_preview(facts, row, &old, changes, change_id)?;
            preserve_decisions(
                &old.plan.document.steps,
                &restored.plan.document.steps,
                &restored.bypassed,
                &restored.waivers,
                false,
            )?;
            return Ok(restored);
        }
        let mut document = old.plan.document.clone();
        let mut bindings = old.role_agent_bindings.clone();
        let mut inputs = old.inputs.clone();
        let mut bypassed: BTreeSet<String> = old
            .steps
            .iter()
            .filter(|e| {
                e.status == StepExecutionStatus::Skipped
                    && facts.records.values().any(|r| {
                        r.r#type == "workflow_change"
                            && r.data["status"] == "applied"
                            && r.data["new_plan_revision_id"] == e.plan_revision_id
                            && r.data["preview"]["bypassed"]
                                .as_array()
                                .is_some_and(|keys| keys.iter().any(|key| key == &json!(e.step)))
                    })
            })
            .map(|e| e.step.clone())
            .collect();
        let mut waivers = vec![];
        let task_changes: Vec<Value> = vec![];
        let mut adopted: Option<(Id, Id)> = None;
        let mut permission_selection = old.plan.harness_permission_ref.clone();
        let mut execution_selection = old.plan.execution_selection.clone();
        for op in &changes.operations {
            match op {
                WorkflowChangeOperation::SetReviewPolicies { .. }
                | WorkflowChangeOperation::UpsertStep { .. }
                | WorkflowChangeOperation::RemoveStep { .. }
                | WorkflowChangeOperation::BindInput { .. } => {
                    document.apply_graph_operation(op)?
                }
                WorkflowChangeOperation::AppendRepair {
                    policy,
                    execution_id,
                    assessment,
                    acceptance_requirements,
                } => {
                    let scope = self.repair_scope(
                        &old,
                        execution_id.as_deref(),
                        assessment,
                        acceptance_requirements,
                    )?;
                    document.append_repair(policy, &scope)?;
                }
                WorkflowChangeOperation::AdoptReworkBaseline { used, evidence, .. } => {
                    require(
                        *used <= 100_000 && !evidence.trim().is_empty() && evidence.len() <= 8192,
                        "采用历史返工基准需要明确次数及有界依据说明",
                    )?;
                }
                WorkflowChangeOperation::AdoptStandard {
                    standard_ref,
                    workflow_ref,
                    harness_permission_ref,
                } => {
                    if let Some(context) = harness_permission_ref {
                        crate::governance::reference(
                            &facts.catalog.state,
                            context,
                            "permission_profile",
                            &row.scope,
                        )?;
                        permission_selection = Some(context.clone());
                        execution_selection.harness = PermissionSelection::Profile {
                            permission_revision_id: context.clone(),
                        };
                    }
                    require(adopted.is_none(), "一次变更只能选择一份目标 Standard")?;
                    standard_entry(&facts.catalog.state, standard_ref, workflow_ref, &row.scope)?;
                    document = facts.catalog.state.resolve_workflow(workflow_ref)?;
                    document.assign_node_ids(workflow_ref);
                    adopted = Some((standard_ref.clone(), workflow_ref.clone()));
                }
                WorkflowChangeOperation::RevertChange { .. } => unreachable!(),
                WorkflowChangeOperation::ReplacePlan { document: d } => document = d.clone(),
                WorkflowChangeOperation::UpsertStage { stage } => {
                    if let Some(s) = document.stages.iter_mut().find(|s| {
                        s.key == stage.key
                            || (!stage.node_id.is_empty() && s.node_id == stage.node_id)
                    }) {
                        let mut n = stage.clone();
                        if n.node_id.is_empty() {
                            n.node_id = s.node_id.clone();
                        }
                        *s = n;
                    } else {
                        document.stages.push(stage.clone());
                    }
                }
                WorkflowChangeOperation::SetRuntime { .. }
                | WorkflowChangeOperation::AdoptProjectRuntime { .. } => {
                    return Err(err("blocked", "运行环境须单独预演"));
                }
                WorkflowChangeOperation::SetBindings { bindings: b } => bindings = b.clone(),
                WorkflowChangeOperation::SetInputs { inputs: i } => inputs = i.clone(),
                WorkflowChangeOperation::Waive {
                    node_id,
                    requirement,
                } => {
                    require(
                        [
                            "completion",
                            "confirmation",
                            "tests",
                            "independence",
                            "coverage",
                        ]
                        .contains(&requirement.as_str()),
                        "未知业务要求",
                    )?;
                    require(
                        (node_id == "$workflow"
                            && ["completion", "coverage", "independence"]
                                .contains(&requirement.as_str()))
                            || document.steps.iter().any(|s| s.node_id == *node_id),
                        "豁免目标不存在",
                    )?;
                    if node_id == "$workflow" && requirement == "coverage" {
                        fn has_covers(rule: &CompletionRule) -> bool {
                            match rule {
                                CompletionRule::Covers { .. } => true,
                                CompletionRule::All { rules } | CompletionRule::Any { rules } => {
                                    rules.iter().any(has_covers)
                                }
                                _ => false,
                            }
                        }
                        require(
                            has_covers(&document.completion),
                            "Standard 覆盖规则已移除；仅可豁免明确的 Workflow 完成要求",
                        )?;
                    }
                    waivers.push((node_id.clone(), requirement.clone()));
                }
                WorkflowChangeOperation::BypassStage {
                    stage,
                    substitutions,
                } => {
                    let st = document
                        .stages
                        .iter()
                        .find(|s| &s.key == stage || &s.node_id == stage)
                        .ok_or_else(|| err("not_found", "阶段不存在"))?
                        .key
                        .clone();
                    let members: BTreeSet<_> = document
                        .steps
                        .iter()
                        .filter(|s| s.stage == st)
                        .map(|s| s.key.clone())
                        .collect();
                    require(!members.is_empty(), "阶段没有成员")?;
                    bypassed.extend(members.iter().cloned());
                    let output_types: BTreeMap<String, String> = document
                        .steps
                        .iter()
                        .flat_map(|s| {
                            s.outputs.iter().map(move |(name, port)| {
                                (format!("{}.{}", s.key, name), port.delivery_ref.clone())
                            })
                        })
                        .collect();
                    let substitute = |binding: &mut InputBinding| -> Result<()> {
                        if let InputBinding::Source { source } = binding
                            && members.contains(&source.step)
                        {
                            let key = format!("{}.{}", source.step, source.port);
                            let replacement = substitutions.get(&key).ok_or_else(|| {
                                err(
                                    "missing_material",
                                    format!("跳过阶段后缺少 {key} 的替代输入"),
                                )
                            })?;
                            if let InputBinding::Material { material_ref } = replacement {
                                let material = facts.record(material_ref)?;
                                require(
                                    material.data["delivery_ref"] == output_types[&key],
                                    "替代材料的交付类型修订不匹配",
                                )?;
                            }
                            require(
                                source.pointer.is_empty(),
                                "含 JSON Pointer 的来源请先显式重绑为精确替代值",
                            )?;
                            *binding = replacement.clone();
                        }
                        Ok(())
                    };
                    for step in &mut document.steps {
                        if members.contains(&step.key) {
                            continue;
                        }
                        for binding in step.inputs.values_mut() {
                            substitute(binding)?;
                        }
                        if let StepExecutor::Tool { arguments, .. } = &mut step.executor {
                            for binding in arguments.values_mut() {
                                substitute(binding)?;
                            }
                        }
                    }
                    for source in document.outputs.values() {
                        require(
                            !members.contains(&source.step),
                            "阶段仍提供最终输出，请显式调整最终交付",
                        )?;
                    }
                }
            }
        }
        document.assign_node_ids(&old.workflow_ref);
        document.validate()?;
        for op in &changes.operations {
            if let WorkflowChangeOperation::AdoptReworkBaseline { policy, .. } = op {
                require(
                    document.rework_policies.contains_key(policy),
                    "历史额度基准必须绑定已采用的返工策略",
                )?;
            }
        }
        // A verified change to a local Agent Role only affects its direct
        // steps and their consumers. Manager and child bindings keep the
        // conservative whole-plan invalidation.
        let rebinding_steps = local_role_rebinding(&old, &bindings, &changes.operations);
        let mut seeds = BTreeSet::new();
        let mut budget_updates = BTreeSet::new();
        let mut aggregation_updates = BTreeSet::new();
        for step in &old.plan.document.steps {
            let next = document.steps.iter().find(|s| s.node_id == step.node_id);
            require(
                !old.steps
                    .iter()
                    .any(|e| e.node_id == step.node_id && e.time_budget.is_some())
                    || next.is_none_or(|next| next.budget.time_limits == step.budget.time_limits),
                "已开始的逻辑执行不能替换或移除原时间政策；请保留原期限或明确启动后继工作",
            )?;
            // Tool arguments/permissions/receipts do not depend on their display
            // stage. Regrouping an otherwise identical tool must not rerun it.
            // Agent stage context and inherited Roles remain business changes.
            let regroups_tool = next.is_some_and(|next| {
                let mut business = next.clone();
                business.stage = step.stage.clone();
                matches!(step.executor, StepExecutor::Tool { .. }) && business == *step
            });
            let extends_invocation_budget = next.is_some_and(|next| {
                let mut business = next.clone();
                business.budget.timeout_seconds = step.budget.timeout_seconds;
                matches!(step.executor, StepExecutor::Workflow { .. })
                    && next.budget.timeout_seconds > step.budget.timeout_seconds
                    && business == *step
                    && old.steps.iter().any(|e| {
                        e.node_id == step.node_id
                            && e.started.is_some()
                            && facts.records.values().any(|r| {
                                r.r#type == "workflow_instance"
                                    && r.data["parent_execution_id"] == e.id
                            })
                    })
            });
            if extends_invocation_budget {
                budget_updates.insert(step.key.clone());
            }
            // An output-only amendment can revalidate the original completed
            // children. It cannot restart, replace or relabel any child effect.
            if next.is_some_and(|next| {
                let mut business = next.clone();
                business.outputs = step.outputs.clone();
                next.outputs != step.outputs
                    && business == *step
                    && matches!(step.executor, StepExecutor::Workflow { .. })
                    && old.steps.iter().any(|e| {
                        e.node_id == step.node_id
                            && e.started.is_some()
                            && e.outputs.is_empty()
                            && matches!(
                                e.status,
                                StepExecutionStatus::Running
                                    | StepExecutionStatus::Failed
                                    | StepExecutionStatus::NeedsReconciliation
                            )
                            && !facts.records.values().any(|r| {
                                matches!(
                                    r.r#type.as_str(),
                                    "workflow_stop" | "workflow_stop_reassertion"
                                ) && r.definition_id == e.id
                            })
                            && facts
                                .records
                                .values()
                                .find(|r| {
                                    r.r#type == "workflow_children" && r.definition_id == e.id
                                })
                                .is_some_and(|group| {
                                    group.data["children"].as_array().is_some_and(|ids| {
                                        !ids.is_empty()
                                            && ids.iter().all(|id| {
                                                facts
                                                    .records
                                                    .get(id.as_str().unwrap_or_default())
                                                    .is_some_and(|child| {
                                                        child.r#type == "workflow_instance"
                                                            && child.data["parent_execution_id"]
                                                                == e.id
                                                            && child.data["status"] == "completed"
                                                    })
                                            })
                                    })
                                })
                    })
            }) {
                aggregation_updates.insert(step.key.clone());
            }
            if (next != Some(step) && !extends_invocation_budget && !regroups_tool)
                || rebinding_steps
                    .as_ref()
                    .is_none_or(|steps| steps.contains(step.key.as_str()))
                || inputs != old.inputs
                || !task_changes.is_empty()
            {
                seeds.insert(step.key.clone());
            }
        }
        seeds.extend(
            document
                .steps
                .iter()
                .filter(|s| {
                    !old.plan
                        .document
                        .steps
                        .iter()
                        .any(|old| old.node_id == s.node_id)
                })
                .map(|s| s.key.clone()),
        );
        if document.action_requirements != old.plan.document.action_requirements
            || document.operation_evidence != old.plan.document.operation_evidence
        {
            seeds.extend(old.plan.document.steps.iter().map(|s| s.key.clone()));
        }
        for step in &old.plan.document.steps {
            if old
                .plan
                .document
                .stages
                .iter()
                .find(|s| s.key == step.stage)
                != document.stages.iter().find(|s| s.key == step.stage)
            {
                seeds.insert(step.key.clone());
            }
        }
        preserve_decisions(
            &old.plan.document.steps,
            &document.steps,
            &bypassed,
            &waivers,
            crate::workflow_delegation::all_accepted(self, &old.root_instance_id)?,
        )?;
        seeds.extend(bypassed.iter().cloned());
        let mut affected = old.plan.document.impacted_nodes(&seeds);
        affected.extend(document.impacted_nodes(&seeds));
        // Rules depending on bypassed nodes must be explicitly changed or waived.
        for step in document.steps.iter().filter(|s| !bypassed.contains(&s.key)) {
            let text = serde_json::to_string(&step.completion).unwrap();
            let refers = bypassed
                .iter()
                .any(|key| text.contains(&format!("\"{key}\"")));
            require(
                !refers || waivers.contains(&(step.node_id.clone(), "completion".into())),
                format!("{} 的完成规则仍引用绕过节点", step.key),
            )?;
        }
        let overall = serde_json::to_string(&document.completion).unwrap();
        require(
            !bypassed
                .iter()
                .any(|key| overall.contains(&format!("\"{key}\"")))
                || waivers.contains(&("$workflow".into(), "completion".into())),
            "整体完成规则仍引用绕过节点",
        )?;
        for step in &document.steps {
            let mut material_bindings: Vec<_> = step.inputs.values().collect();
            if let StepExecutor::Tool { arguments, .. } = &step.executor {
                material_bindings.extend(arguments.values());
            }
            for binding in material_bindings {
                if let InputBinding::Material { material_ref } = binding {
                    let m = facts.record(material_ref)?;
                    require(
                        m.r#type == "typed_material"
                            && m.data["project_id"] == old.project_id
                            && m.data["root_instance_id"] == old.root_instance_id,
                        "材料来源跨流程",
                    )?;
                }
            }
        }
        let entry = adopted
            .as_ref()
            .map_or(old.plan.workflow_revision_id.as_str(), |(_, workflow)| {
                workflow
            });
        let base_source = facts
            .record(entry)
            .or_else(|error| old.plan.definitions.get(entry).ok_or(error))?;
        document.assign_node_ids(&base_source.definition_id);
        let mut source_document = document.clone();
        for step in &mut source_document.steps {
            step.clear_compiled_access();
        }
        // Compile the draft in memory under its existing source identity.
        let mut candidate = base_source.clone();
        candidate.data = json!(source_document);
        candidate.content_hash = content_digest(&candidate.refs, &candidate.data);
        let mut context = crate::frozen_views::selection_configuration(&execution_selection);
        context["role_runtime_bindings"] = json!(old.plan.role_runtime_bindings);
        context["workflow_ref"] = json!(candidate.id);
        context["base_workflow_ref"] = json!(if adopted.is_some()
            && candidate.id != old.plan.workflow_revision_id
        {
            Some(candidate.id.clone())
        } else {
            old.plan.base_workflow_ref.clone()
        });
        let mut selected = crate::standards::selection_state(&facts.catalog.state, &context);
        for source in old.plan.definitions.values() {
            if selected.configuration(&source.id).is_err() {
                selected.governance.push(source.clone());
            }
        }
        let mut original = selected.resolve_workflow_source(base_source)?;
        original.assign_node_ids(&base_source.id);
        let document_override =
            source_document != original || facts.catalog.record(entry).is_none();
        crate::frozen_views::pin_permission_defaults(&mut selected, &old.plan.permission_locks)?;
        let mut business_document = document.clone();
        business_document.stages = old.plan.document.stages.clone();
        for step in &mut business_document.steps {
            if matches!(step.executor, StepExecutor::Tool { .. })
                && let Some(previous) = old
                    .plan
                    .document
                    .steps
                    .iter()
                    .find(|s| s.node_id == step.node_id)
            {
                step.stage = previous.stage.clone();
            }
        }
        let layout_only = changes.operations.iter().all(|operation| {
            matches!(
                operation,
                WorkflowChangeOperation::ReplacePlan { .. }
                    | WorkflowChangeOperation::UpsertStep { .. }
                    | WorkflowChangeOperation::UpsertStage { .. }
            )
        }) && business_document == old.plan.document
            && old.plan.document.stages.iter().all(|stage| {
                document.stages.iter().find(|next| next.key == stage.key) == Some(stage)
            });
        let mut contracts_only = document.clone();
        contracts_only.rework_policies = old.plan.document.rework_policies.clone();
        contracts_only.review_policies = old.plan.document.review_policies.clone();
        let policy_only = changes.operations.iter().all(|op| {
            matches!(
                op,
                WorkflowChangeOperation::SetReviewPolicies { .. }
                    | WorkflowChangeOperation::AdoptReworkBaseline { .. }
                    | WorkflowChangeOperation::ReplacePlan { .. }
            )
        }) && contracts_only == old.plan.document
            && adopted.is_none()
            && bindings == old.role_agent_bindings
            && inputs == old.inputs;
        let mut plan = if layout_only || policy_only {
            // Display regrouping must not resolve today's project configuration
            // into yesterday's execution. Keep all original frozen assets.
            let mut plan = old.plan.as_ref().clone();
            plan.document = document.clone();
            plan.workflow_revision_id = candidate.id.clone();
            plan
        } else {
            self.compile_configured_workflow(&selected, &candidate, &row.scope, Some(&bindings))?
        };
        plan.document_override = document_override;
        plan.definitions
            .insert(base_source.id.clone(), base_source.clone());
        plan.standard_ref = adopted
            .as_ref()
            .map(|(s, _)| s.clone())
            .or_else(|| old.plan.standard_ref.clone());
        plan.work_configuration_ref = old.plan.work_configuration_ref.clone();
        plan.harness_permission_ref = permission_selection;
        let definitions = |p: &ConfiguredWorkflowPlan| {
            p.definitions
                .iter()
                .filter(|(_, r)| {
                    !["workflow", "runtime_workflow", "standard"].contains(&r.r#type.as_str())
                })
                .map(|(k, r)| (k.clone(), r.content_hash.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        // Children inherit their parent's compiled closure. Dropping unused parent
        // resources does not change any child execution contract.
        let old_definitions = definitions(&old.plan);
        // Root Step locks are addressed by Workflow reference + Step key.
        // A new immutable Workflow namespace is not a permission change.
        let root_lock_prefix = format!("{}:", plan.workflow_revision_id);
        let old_permission = |key: &str| {
            let previous = key
                .strip_prefix(&root_lock_prefix)
                .map(|step| format!("{}:{step}", old.plan.workflow_revision_id))
                .unwrap_or_else(|| key.to_owned());
            old.plan.permission_locks.get(&previous)
        };
        let closure_changed = plan
            .roles
            .iter()
            .any(|(k, v)| old.plan.roles.get(k).is_some_and(|old| old != v))
            || definitions(&plan)
                .iter()
                .any(|(k, v)| old_definitions.get(k).is_some_and(|old| old != v))
            || plan.permission_locks.iter().any(|(k, v)| {
                old_permission(k).is_some_and(|old| json!(old) != json!(v))
                    && !k.strip_prefix(&root_lock_prefix).is_some_and(|step| {
                        rebinding_steps
                            .as_ref()
                            .is_some_and(|steps| steps.contains(step))
                    })
            })
            || plan.integration_locks.iter().any(|(k, v)| {
                old.plan
                    .integration_locks
                    .get(k)
                    .is_some_and(|old| json!(old) != json!(v))
            });
        // Assets introduced by a new node are not changes to an old execution.
        // Its own contract and dependency closure are already included in seeds.
        // Only changes to previously frozen assets invalidate the whole plan.
        if closure_changed {
            affected.extend(old.plan.document.steps.iter().map(|s| s.key.clone()));
        }
        budget_updates.retain(|key| !affected.contains(key));
        // Preserve an invocation only when its output contract is the sole
        // changed business input. Its consumers still require fresh execution.
        if closure_changed
            || bindings != old.role_agent_bindings
            || inputs != old.inputs
            || !task_changes.is_empty()
            || seeds.iter().any(|key| !aggregation_updates.contains(key))
        {
            aggregation_updates.clear();
        }
        for key in &aggregation_updates {
            affected.remove(key);
        }
        for (name, port) in &document.inputs {
            if port.required {
                require(inputs.contains_key(name), format!("缺少流程输入 {name}"))?;
            }
            if let Some(v) = inputs.get(name) {
                self.validate_configured_value(&plan.definitions[&port.delivery_ref].decode()?, v)?;
            }
        }
        require(
            inputs.keys().all(|k| document.inputs.contains_key(k)),
            "包含未声明流程输入",
        )?;
        // A provided input was resolved and authorized at launch. Replacing
        // the plan, changing the port or SetInputs must not impersonate its provider.
        for (name, port) in old.plan.document.inputs.iter().chain(&document.inputs) {
            if port.provided_by.is_some() {
                require(
                    old.plan
                        .document
                        .inputs
                        .get(name)
                        .and_then(|p| p.provided_by.as_ref())
                        == document
                            .inputs
                            .get(name)
                            .and_then(|p| p.provided_by.as_ref())
                        && old.inputs.get(name) == inputs.get(name),
                    format!("不可变更已冻结的提供方输入 {name}，请重新启动工作流"),
                )?;
            }
        }
        let mut reset_tasks = BTreeSet::new();
        let mut affected_executions = old
            .steps
            .iter()
            .filter(|e| affected.contains(&e.step))
            .map(|e| e.id.clone())
            .collect::<BTreeSet<_>>();
        if !affected_executions.is_empty()
            && let Some(id) = old.inputs.get("item").and_then(|v| v["id"].as_str())
        {
            reset_tasks.insert(id.to_owned());
        }
        loop {
            let before = affected_executions.len();
            for child in facts
                .records
                .values()
                .filter(|r| r.r#type == "workflow_instance")
            {
                if child.data["parent_execution_id"]
                    .as_str()
                    .is_some_and(|id| affected_executions.contains(id))
                {
                    if let Some(id) = child.data["inputs"]["item"]["id"].as_str() {
                        reset_tasks.insert(id.to_owned());
                    }
                    for e in child.data["steps"].as_array().into_iter().flatten() {
                        if let Some(id) = e["id"].as_str() {
                            affected_executions.insert(id.into());
                        }
                    }
                }
            }
            if before == affected_executions.len() {
                break;
            }
        }
        Self::preserve_finalized_effects(&old, |e| affected.contains(&e.step))?;
        for child in facts.records.values().filter(|r| {
            r.r#type == "workflow_instance"
                && r.data["parent_execution_id"]
                    .as_str()
                    .is_some_and(|id| affected_executions.contains(id))
        }) {
            Self::preserve_finalized_effects(&child.decode()?, |_| true)?;
        }
        let invalidation_causes = json!({"seeds":seeds,"roles":plan.roles.iter().filter(|(k,v)|old.plan.roles.get(*k).is_some_and(|old|old!=*v)).map(|(k,_)|k).collect::<Vec<_>>(),
            "definitions":definitions(&plan).iter().filter(|(k,v)|old_definitions.get(*k).is_some_and(|old|old!=*v)).map(|(k,_)|k).collect::<Vec<_>>(),
            "permissions":plan.permission_locks.iter().filter(|(k,v)|old_permission(k).is_some_and(|old|json!(old)!=json!(v))).map(|(k,_)|k).collect::<Vec<_>>(),
            "integrations":plan.integration_locks.iter().filter(|(k,v)|old.plan.integration_locks.get(*k).is_some_and(|old|json!(old)!=json!(v))).map(|(k,_)|k).collect::<Vec<_>>()});
        let footprint = json!({"invalidation_causes":invalidation_causes,"reset_tasks":reset_tasks,"executions":old.steps.iter().filter(|s|affected.contains(&s.step) || aggregation_updates.contains(&s.step)).collect::<Vec<_>>(),"tasks":task_changes,
            "children":facts.records.values().filter(|r|r.r#type=="workflow_instance"&&r.data["root_instance_id"]==old.root_instance_id&&r.id!=row.id).map(|r|(&r.id,&r.data)).collect::<Vec<_>>()});
        plan.base_workflow_ref =
            if adopted.is_some() && plan.workflow_revision_id != old.plan.workflow_revision_id {
                Some(plan.workflow_revision_id.clone())
            } else {
                old.plan.base_workflow_ref.clone()
            };
        let standard_diff =
            if let (Some(before), Some(after)) = (&old.plan.standard_ref, &plan.standard_ref) {
                diff_standard_snapshots(
                    &standard_snapshot(&facts.catalog.state, before, &row.scope)?,
                    &standard_snapshot(&facts.catalog.state, after, &row.scope)?,
                )
            } else {
                Value::Null
            };
        if old.parent_execution_id.is_some() {
            crate::standards::check_invocation_contract(&old.plan.document, &plan.document)?;
        }
        let preview_hash = configuration_hash(&(
            changes,
            &document,
            &bindings,
            &inputs,
            &affected,
            &footprint,
            &plan.standard_ref,
        ));
        Ok(NativePreview {
            plan,
            bindings,
            inputs,
            affected,
            budget_updates,
            aggregation_updates,
            bypassed,
            waivers,
            footprint,
            preview_hash,
            standard_diff,
            restored_executions: vec![],
            reverted_change_id: None,
        })
    }
}
#[cfg(test)]
mod decision_tests {
    use super::*;

    #[test]
    #[ignore = "set DEVDESK_P5_REVIEW to the P5 export directory"]
    fn p5_frozen_negative_a27_preserve_gates_access_and_progress() {
        let file = std::path::PathBuf::from(std::env::var_os("DEVDESK_P5_REVIEW").unwrap())
            .join("engineering/first-question/source-view.json");
        let snapshot: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let runtime = &snapshot["runtime"];
        let doc: WorkflowDefinition =
            serde_json::from_value(runtime["plan"]["document"].clone()).unwrap();
        let base = runtime["plan"]["workflow_revision_id"].as_str().unwrap();
        let before = &doc.steps;
        let empty = BTreeSet::new();
        preserve_decisions(before, before, &empty, &[], false).unwrap();
        for phase in ["requirements", "acceptance", "release"] {
            let prior = before.iter().find(|s| s.key == phase).unwrap();
            assert_eq!(prior.confirmation, ConfirmationPolicy::Human);
            let mut after = before.clone();
            after.retain(|s| s.key != phase);
            assert!(preserve_decisions(before, &after, &empty, &[], false).is_err());
            let skip = BTreeSet::from([prior.key.clone()]);
            assert!(preserve_decisions(before, before, &skip, &[], false).is_err());
            let waiver = [(prior.node_id.clone(), "confirmation".into())];
            assert!(preserve_decisions(before, before, &empty, &waiver, false).is_err());
            let mut replace = prior.clone();
            replace.confirmation = ConfirmationPolicy::Automatic;
            after.push(replace);
            assert!(preserve_decisions(before, &after, &empty, &[], false).is_err());
            println!("{phase}: removed, skipped, waived and substituted gate rejected");
        }
        let submit = |original: &WorkflowDefinition, step: StepDefinition| {
            let change = WorkflowChangeSet {
                plan_revision_id: runtime["active_plan_revision_id"].as_str().unwrap().into(),
                operations: vec![WorkflowChangeOperation::UpsertStep { step }],
                reason: "核对新增的工程结算说明".into(),
            };
            StructuralGrant::runtime_revision(original, base, &change)
        };
        let phase = before.iter().position(|s| s.key == "implement").unwrap();
        let mut adjusted = before[phase].clone();
        let unchanged = submit(&doc, adjusted.clone()).unwrap_err();
        assert!(unchanged.message.contains("没有实际结构变化"));
        adjusted
            .task_instructions
            .as_mut()
            .unwrap()
            .push_str("核实移交的结算截图。");
        let summary = submit(&doc, adjusted.clone()).unwrap();
        assert_eq!(summary["changed"], json!(["implement"]));
        let affected = summary["affected"].as_array().unwrap();
        assert!(affected.contains(&json!("implement")));
        for prior in ["interview", "design", "audit", "requirements"] {
            assert!(!affected.contains(&json!(prior)));
        }
        let mut next = doc.clone();
        next.steps[phase] = adjusted.clone();
        preserve_decisions(before, &next.steps, &empty, &[], false).unwrap();
        let duplicate = submit(&next, adjusted.clone()).unwrap_err();
        assert!(duplicate.message.contains("没有实际结构变化"));
        let mut access = adjusted.clone();
        let adoption = "builtin-tool-workflow-delegation-adopt:1".to_owned();
        assert!(!access.access.tool_refs.contains(&adoption));
        access.access.tool_refs.push(adoption);
        assert!(
            submit(&doc, access)
                .unwrap_err()
                .message
                .contains("工具列表")
        );
        let mut audit = before.iter().find(|s| s.key == "audit").unwrap().clone();
        assert!(audit.access.writable_paths.is_empty());
        audit.access.writable_paths.push(".".into());
        assert!(
            submit(&doc, audit)
                .unwrap_err()
                .message
                .contains("资源范围")
        );
        println!(
            "rejected unchanged and duplicate graph, tool and path expansion; allowed change affected {affected:?}"
        );
    }

    #[test]
    fn stopped_agent_may_only_extend_elapsed_timeout_with_exact_frozen_contract() {
        let prior: StepDefinition = serde_json::from_value(json!({
            "key":"review","node_id":"review-1","stage":"review","name":"Review",
            "executor":{"type":"agent","role_ref":"reviewer:1"},
            "access":{"delivery_input_references":true}
        }))
        .unwrap();
        let mut run: StepExecution = serde_json::from_value(json!({
            "step":"review","node_id":"review-1","id":"run","workflow_instance_id":"w",
            "workflow_revision_id":"v","path":"review","round":1,"sequence":1,
            "status":"cancelled","input_digest":"input","inputs":{},"outputs":{},
            "started":10,"finished":310010,"reason":"deadline",
            "failure":{"kind":"technical","effect":"not_applied","code":"agent_failed_not_applied","message":"stopped","source_ref":"sealed"}
        })).unwrap();
        let mut next = prior.clone();
        next.budget.timeout_seconds = 1800;
        assert!(stopped_agent_timeout(&prior, &next, &run));
        assert!(!stopped_agent_timeout(&prior, &prior, &run));
        let mut changed = next.clone();
        changed.access.delivery_input_references = false;
        assert!(!stopped_agent_timeout(&prior, &changed, &run));
        changed = next.clone();
        changed.budget.retry_limit += 1;
        assert!(!stopped_agent_timeout(&prior, &changed, &run));
        changed = next.clone();
        changed.budget.timeout_seconds = 86401;
        assert!(!stopped_agent_timeout(&prior, &changed, &run));
        let mut human = prior.clone();
        human.confirmation = ConfirmationPolicy::Human;
        changed = next.clone();
        changed.confirmation = ConfirmationPolicy::Human;
        assert!(!stopped_agent_timeout(&human, &changed, &run));
        run.budget_waited_ms = 11000;
        assert!(!stopped_agent_timeout(&prior, &next, &run));
        run.budget_waited_ms = 0;
        run.status = StepExecutionStatus::Running;
        assert!(!stopped_agent_timeout(&prior, &next, &run));
        run.status = StepExecutionStatus::Failed;
        run.outputs.insert("result".into(), "sealed".into());
        assert!(!stopped_agent_timeout(&prior, &next, &run));
        run.outputs.clear();
        run.failure.as_mut().unwrap().effect = ExecutionFailureEffect::Unknown;
        assert!(!stopped_agent_timeout(&prior, &next, &run));
    }

    #[test]
    fn a_timed_out_writer_that_kept_its_workspace_may_extend_its_timeout() {
        let prior: StepDefinition = serde_json::from_value(json!({
            "key":"implement","node_id":"implement-1","stage":"build","name":"Implement",
            "executor":{"type":"agent","role_ref":"developer:1"},
            "access":{"writable_paths":["."]}
        }))
        .unwrap();
        let mut run: StepExecution = serde_json::from_value(json!({
            "step":"implement","node_id":"implement-1","id":"run","workflow_instance_id":"w",
            "workflow_revision_id":"v","path":"implement","round":1,"sequence":1,
            "status":"failed","input_digest":"input","inputs":{},"outputs":{},
            "started":10,"finished":310010,"reason":"deadline",
            "failure":{"kind":"technical","effect":"applied","code":"agent_interrupted_retryable",
                "message":"原执行已停止，工作区改动已保留，可以重试此步骤","source_ref":"checkpoint"}
        }))
        .unwrap();
        let mut next = prior.clone();
        next.budget.timeout_seconds = 3600;
        assert!(stopped_agent_timeout(&prior, &next, &run));
        let mut widened = next.clone();
        widened.access.writable_paths.push("other".into());
        assert!(!stopped_agent_timeout(&prior, &widened, &run));
        // Without a kept checkpoint the writer restarts; that is not an extension.
        run.failure.as_mut().unwrap().code = "agent_workspace_restart".into();
        assert!(!stopped_agent_timeout(&prior, &next, &run));
        run.failure.as_mut().unwrap().code = "agent_interrupted_retryable".into();
        run.failure.as_mut().unwrap().kind = ExecutionFailureKind::Business;
        assert!(!stopped_agent_timeout(&prior, &next, &run));
        run.failure.as_mut().unwrap().kind = ExecutionFailureKind::Technical;
        run.status = StepExecutionStatus::Cancelled;
        assert!(!stopped_agent_timeout(&prior, &next, &run));
    }

    #[test]
    fn required_decision_survives_replanning_and_cannot_be_waived() {
        let original: devdesk_domain::StepDefinition = serde_json::from_value(json!({
            "key":"review","node_id":"review-1","stage":"review","name":"Review",
            "executor":{"type":"agent","role_ref":"reviewer:1"},
            "tags":["required-decision:approval"],"confirmation":"human"
        }))
        .unwrap();
        let before = std::slice::from_ref(&original);
        let bypass = BTreeSet::new();
        assert!(preserve_decisions(before, before, &bypass, &[], false).is_ok());
        assert!(preserve_decisions(before, &[], &bypass, &[], false).is_err());
        assert!(
            preserve_decisions(
                before,
                before,
                &BTreeSet::from(["review".to_owned()]),
                &[],
                false
            )
            .is_err()
        );
        assert!(
            preserve_decisions(
                before,
                before,
                &bypass,
                &[("review-1".into(), "confirmation".into())],
                false
            )
            .is_err()
        );
        let mut override_step = original.clone();
        override_step.allow_completion_override = true;
        assert!(preserve_decisions(before, &[override_step], &bypass, &[], false).is_err());
        let mut ordinary = original.clone();
        ordinary.tags.clear();
        assert!(
            preserve_decisions(before, std::slice::from_ref(&ordinary), &bypass, &[], false)
                .is_err()
        );
        assert!(preserve_decisions(&[ordinary], &[], &bypass, &[], false).is_ok());
    }

    fn join_tool(arguments: serde_json::Value) -> devdesk_domain::StepDefinition {
        serde_json::from_value(json!({
            "key":"build","node_id":"build-1","stage":"build","name":"Build",
            "dependencies":["implement"],"tags":["delegation-join"],
            "executor":{"type":"tool","tool_ref":"package.prepare:2","arguments":arguments}
        }))
        .unwrap()
    }

    fn reference(step: &str) -> serde_json::Value {
        json!({"type":"source","source":{"step":step,"port":"result"}})
    }

    #[test]
    fn a_settled_join_may_take_more_references_but_nothing_else() {
        let prior = join_tool(json!({"package": reference("implement")}));
        let before = std::slice::from_ref(&prior);
        let none = BTreeSet::new();
        let amended = join_tool(json!({
            "package": reference("implement"), "title": reference("$input")
        }));
        let after = [amended.clone()];
        assert!(preserve_decisions(before, &after, &none, &[], true).is_ok());
        assert!(
            preserve_decisions(before, &after, &none, &[], false).is_err(),
            "an unsettled join stays byte-identical"
        );
        assert!(preserve_decisions(before, &[], &none, &[], true).is_err());
        let skipped = BTreeSet::from(["build".to_owned()]);
        assert!(preserve_decisions(before, &after, &skipped, &[], true).is_err());
        let waiver = [("build-1".to_owned(), "confirmation".to_owned())];
        assert!(preserve_decisions(before, &after, &none, &waiver, true).is_err());

        let reject = |step: devdesk_domain::StepDefinition| {
            assert!(preserve_decisions(before, &[step], &none, &[], true).is_err());
        };
        let mut untagged = amended.clone();
        untagged.tags.clear();
        reject(untagged);
        let mut moved = amended.clone();
        moved.dependencies.clear();
        reject(moved);
        let mut renamed = amended.clone();
        renamed.node_id = "build-2".into();
        reject(renamed);
        let mut retargeted = amended.clone();
        if let devdesk_domain::StepExecutor::Tool { tool_ref, .. } = &mut retargeted.executor {
            *tool_ref = "package.other:1".into();
        }
        reject(retargeted);
        let mut literal = amended.clone();
        if let devdesk_domain::StepExecutor::Tool { arguments, .. } = &mut literal.executor {
            arguments.insert(
                "title".into(),
                serde_json::from_value(json!({"type":"constant","value":"x"})).unwrap(),
            );
        }
        reject(literal);
        reject(join_tool(json!({"title": reference("$input")})));
        reject(join_tool(json!({
            "package": reference("define"), "title": reference("$input")
        })));
    }

    #[test]
    fn a_settled_join_keeps_decision_and_acceptance_steps_strict() {
        let none = BTreeSet::new();
        for tag in ["delegation-accepted", "required-decision:approval"] {
            let mut prior = join_tool(json!({"package": reference("implement")}));
            prior.tags.push(tag.into());
            let mut amended = join_tool(json!({
                "package": reference("implement"), "title": reference("$input")
            }));
            amended.tags.push(tag.into());
            assert!(
                preserve_decisions(std::slice::from_ref(&prior), &[amended], &none, &[], true)
                    .is_err(),
                "{tag}"
            );
        }
    }
}
