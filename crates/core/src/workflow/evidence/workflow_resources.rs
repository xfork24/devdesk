//! Actual workflow resources, with independent native step/header epochs.
use crate::{
    concurrency::*,
    tool_calls::WorkflowToolAuthority,
    workflow_commits::{WorkflowRecord, decoded, is_header_of},
    *,
};
use std::collections::BTreeMap;

pub fn version(row: &ResourceSnapshot) -> ResourceVersion {
    ResourceVersion {
        resource: if row.resource.kind != "governance"
            && row
                .value
                .as_ref()
                .is_some_and(|v| v["type"].is_string() && v["id"].is_string())
        {
            ResourceKey::new(
                "selected_record",
                json!([
                    row.resource.kind,
                    row.resource.id,
                    row.value.as_ref().unwrap()["id"]
                ])
                .to_string(),
            )
        } else {
            row.resource.clone()
        },
        revision: row.revision,
    }
}
/// What tells two values of a field apart. Errors are stored and shown, and a field can hold
/// whole documents, so those are named by their size and digest.
fn described(value: Option<&Value>) -> Value {
    match value {
        None => json!("absent"),
        Some(value) if value.is_object() || value.is_array() || value.is_string() => {
            let text = value.to_string();
            // A status, an identity or a time says more than its digest.
            if text.len() <= 100 {
                return value.clone();
            }
            json!({"bytes":text.len(),"digest":configuration_hash(value)})
        }
        Some(value) => value.clone(),
    }
}
pub struct WorkflowResources {
    pub record: Arc<WorkflowRecord>,
    pub instance: Arc<ConfiguredWorkflowInstance>,
    pub header: ResourceSnapshot,
    pub execution: StepExecution,
    pub step: ResourceSnapshot,
    pub reads: ReadSet,
}
impl WorkflowResources {
    pub fn read(store: &dyn ProjectStore, instance: &str, execution: &str) -> Result<Self> {
        let keys = [
            ResourceKey::new("governance", instance),
            ResourceKey::new("workflow_header", instance),
            ResourceKey::new("workflow_step", json!([instance, execution]).to_string()),
        ];
        let mut rows = store.read_resources(&keys)?;
        require(
            rows.len() == 3 && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
            "步骤与流程头事实不完整",
        )?;
        let raw = rows[0]
            .value
            .as_ref()
            .ok_or_else(|| err("not_found", "原流程不存在"))?;
        let selected = rows[2]
            .value
            .as_ref()
            .ok_or_else(|| err("not_found", "原步骤不存在或已替换"))?;
        require(
            rows[1]
                .value
                .as_ref()
                .is_some_and(|header| is_header_of(header, &raw["data"]))
                && raw["data"]["steps"]
                    .as_array()
                    .is_some_and(|s| s.iter().any(|s| s == selected)),
            "流程头与步骤不属于同一已提交事实",
        )?;
        let raw = rows[0].value.take().unwrap_or_default();
        let (record, instance) = decoded(store, raw)?;
        require(
            record.r#type == "workflow_instance"
                && record.scope.project_id() == store.project_id().as_deref(),
            "原流程不属于此项目库",
        )?;
        let execution = instance
            .steps
            .iter()
            .find(|e| e.id == execution)
            .cloned()
            .ok_or_else(|| err("not_found", "原步骤已失效"))?;
        let mut reads = ReadSet::new(vec![version(&rows[1]), version(&rows[2])])?;
        let definition = instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == execution.step)
            .ok_or_else(|| err("storage", "原步骤定义缺失"))?;
        // The task renderer identifies upstream outputs. Witness precisely
        // those native siblings, rather than using the parent record epoch.
        for binding in definition.inputs.values() {
            if let InputBinding::Source { source } = binding
                && source.step != "$input"
            {
                let upstream = instance
                    .steps
                    .iter()
                    .find(|e| e.step == source.step)
                    .ok_or_else(|| err("storage", "任务输入步骤缺失"))?;
                if upstream.id == execution.id {
                    continue;
                }
                let key =
                    ResourceKey::new("workflow_step", json!([record.id, upstream.id]).to_string());
                let selected = store
                    .read_resources(std::slice::from_ref(&key))?
                    .into_iter()
                    .next()
                    .ok_or_else(|| err("storage", "任务来源步骤事实缺失"))?;
                if !selected
                    .value
                    .as_ref()
                    .is_some_and(|s| s["outputs"] == json!(upstream.outputs))
                {
                    return Err(err("revision_conflict", "任务来源产物在准备期间变化")
                        .with_context("WorkflowResources::read", json!({"workflow_instance_id":record.id,"execution_id":execution.id,"upstream_execution_id":upstream.id,"expected_outputs":upstream.outputs,"actual_outputs":selected.value.as_ref().map(|v|&v["outputs"]),"actual_resource_revision":selected.revision})));
                }
                reads = reads.merge([version(&selected)])?;
            }
        }
        Ok(Self {
            record,
            instance,
            header: rows[1].clone(),
            execution,
            step: rows[2].clone(),
            reads,
        })
    }
    /// Reuse the actual decoded source view for this selected root. Only the
    /// selected native step and declared upstream witnesses are read again.
    pub fn from_header(
        store: &dyn ProjectStore,
        record: &Arc<WorkflowRecord>,
        instance: &Arc<ConfiguredWorkflowInstance>,
        header: &ResourceSnapshot,
        id: &str,
    ) -> Result<Self> {
        Self::from_known(store, (record, instance, header), id, &BTreeMap::new())
    }
    /// `known` holds step rows that were just read; others are read here.
    pub(crate) fn from_known(
        store: &dyn ProjectStore,
        (record, instance, header): (
            &Arc<WorkflowRecord>,
            &Arc<ConfiguredWorkflowInstance>,
            &ResourceSnapshot,
        ),
        id: &str,
        known: &BTreeMap<ResourceKey, ResourceSnapshot>,
    ) -> Result<Self> {
        let read = |id: &str| -> Result<ResourceSnapshot> {
            let key = ResourceKey::new("workflow_step", json!([record.id, id]).to_string());
            match known.get(&key) {
                Some(row) => Ok(row.clone()),
                None => Ok(store.read_resources(std::slice::from_ref(&key))?.remove(0)),
            }
        };
        let execution = instance
            .steps
            .iter()
            .find(|e| e.id == id)
            .ok_or_else(|| err("not_found", "原步骤不存在"))?
            .clone();
        let step = read(id)?;
        let original = store.encode_runtime_value(&json!(execution))?;
        if step.value.as_ref() != Some(&original) {
            let mut changed = serde_json::Map::new();
            let keys: std::collections::BTreeSet<_> = original
                .as_object()
                .into_iter()
                .flat_map(|v| v.keys())
                .chain(
                    step.value
                        .as_ref()
                        .and_then(Value::as_object)
                        .into_iter()
                        .flat_map(|v| v.keys()),
                )
                .collect();
            for key in keys {
                let expected = original.get(key);
                let actual = step.value.as_ref().and_then(|v| v.get(key));
                if expected != actual {
                    changed.insert(
                        key.clone(),
                        json!({"expected":described(expected),"actual":described(actual)}),
                    );
                }
            }
            return Err(err("revision_conflict", "原步骤在准备期间已变化")
                .with_context("WorkflowResources::from_header", json!({"project_id":store.project_id(),"workflow_instance_id":record.id,"execution_id":id,"step":execution.step,"node_id":execution.node_id,"plan_revision_id":execution.plan_revision_id,"snapshot_revision":record.revision,"header_revision":header.revision,"actual_step_revision":step.revision,"actual_step_exists":step.value.is_some(),"changed_fields":changed})));
        }
        let mut reads = ReadSet::new(vec![version(header), version(&step)])?;
        let definition = instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == execution.step)
            .ok_or_else(|| err("storage", "原步骤定义缺失"))?;
        for binding in definition.inputs.values() {
            if let InputBinding::Source { source } = binding
                && source.step != "$input"
            {
                let upstream = instance
                    .steps
                    .iter()
                    .find(|e| e.step == source.step)
                    .ok_or_else(|| err("storage", "原输入步骤缺失"))?;
                if upstream.id == execution.id {
                    continue;
                }
                let row = read(&upstream.id)?;
                if !row
                    .value
                    .as_ref()
                    .is_some_and(|v| v["outputs"] == json!(upstream.outputs))
                {
                    return Err(err("revision_conflict", "原输入产物已变化")
                        .with_context("WorkflowResources::from_header", json!({"workflow_instance_id":record.id,"execution_id":id,"upstream_execution_id":upstream.id,"expected_outputs":upstream.outputs,"actual_outputs":row.value.as_ref().map(|v|&v["outputs"]),"actual_resource_revision":row.revision})));
                }
                reads = reads.merge([version(&row)])?;
            }
        }
        Ok(Self {
            record: record.clone(),
            instance: instance.clone(),
            header: header.clone(),
            execution,
            step,
            reads,
        })
    }
    pub fn changed_step(
        &self,
        store: &dyn ProjectStore,
        next: &StepExecution,
    ) -> Result<ResourceChange> {
        require(
            next.id == self.execution.id && next.workflow_instance_id == self.record.id,
            "步骤变化不能替换原身份",
        )?;
        Ok(ResourceChange {
            resource: self.step.resource.clone(),
            value: store.encode_runtime_value(&json!(next))?,
        })
    }
}

pub fn live_workflow_chain(
    store: &dyn ProjectStore,
    instance: &str,
    execution: &str,
    leaf_status: StepExecutionStatus,
) -> Result<(WorkflowToolAuthority, ReadSet)> {
    workflow_chain(store, instance, execution, leaf_status, false)
}

pub(crate) fn technical_resume_workflow_chain(
    store: &dyn ProjectStore,
    instance: &str,
    execution: &str,
) -> Result<(WorkflowToolAuthority, ReadSet)> {
    workflow_chain(
        store,
        instance,
        execution,
        StepExecutionStatus::Failed,
        true,
    )
}

fn workflow_chain(
    store: &dyn ProjectStore,
    instance: &str,
    execution: &str,
    leaf_status: StepExecutionStatus,
    resume_child_failure: bool,
) -> Result<(WorkflowToolAuthority, ReadSet)> {
    let mut instance = instance.to_owned();
    let mut execution = execution.to_owned();
    let mut instances = Vec::new();
    let mut executions = Vec::new();
    let mut reads = ReadSet::default();
    let mut leaf = None;
    for depth in 0.. {
        require(!instances.contains(&instance), "流程祖先存在环")?;
        let keys = [
            ResourceKey::new("workflow_run_authority", &instance),
            ResourceKey::new(
                "workflow_step_authority",
                json!([instance, execution]).to_string(),
            ),
        ];
        let rows = store.read_resources(&keys)?;
        require(
            rows.len() == 2 && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
            "流程资格读取不完整",
        )?;
        let run = rows[0]
            .value
            .as_ref()
            .ok_or_else(|| err("not_found", "原流程祖先缺失"))?;
        let step = rows[1]
            .value
            .as_ref()
            .ok_or_else(|| err("not_found", "原祖先执行缺失"))?;
        require(
            run["project_id"].as_str() == store.project_id().as_deref()
                && run["paused"] != true
                && run["cancel_requested"] != true
                && !matches!(run["status"].as_str(), Some("completed" | "cancelled")),
            "原流程或祖先已暂停、终止或撤销。先检查当前状态。若是本轮主动暂停，按原授权恢复后读取最新版本再派发",
        )?;
        let status = &step["status"];
        let live = if depth == 0 {
            *status == json!(leaf_status)
        } else {
            status == "running"
                || (resume_child_failure
                    && matches!(status.as_str(), Some("failed" | "needs_reconciliation"))
                    && step["failure_code"] == "child_execution_failed")
                || (leaf_status == StepExecutionStatus::NeedsReconciliation
                    && status == "needs_reconciliation")
        };
        require(
            step["stop_requested"] != true && live,
            "原步骤或祖先执行资格已经变化",
        )?;
        reads = reads.merge(rows.iter().map(version))?;
        if leaf.is_none() {
            leaf = Some(step.clone());
        }
        instances.push(instance.clone());
        executions.push(execution.clone());
        let Some(parent) = run["parent_execution_id"].as_str() else {
            let leaf = leaf.unwrap();
            return Ok((
                WorkflowToolAuthority {
                    instances,
                    executions,
                    execution_id: leaf["id"].as_str().unwrap_or(&execution).into(),
                    plan_revision_id: text(&leaf, "plan_revision_id")?,
                    input_digest: if leaf_status == StepExecutionStatus::Queued {
                        leaf["input_digest"].as_str().unwrap_or("").into()
                    } else {
                        text(&leaf, "input_digest")?
                    },
                    contract_digest: text(&leaf, "contract_digest")?,
                    node_id: text(&leaf, "node_id")?,
                    session_id: opt(&leaf, "session_id"),
                },
                reads,
            ));
        };
        let key = ResourceKey::new("workflow_execution_owner", parent);
        let owner = store
            .read_resources(std::slice::from_ref(&key))?
            .into_iter()
            .next()
            .ok_or_else(|| err("storage", "流程祖先归属读取不完整"))?;
        instance = text(
            owner
                .value
                .as_ref()
                .ok_or_else(|| err("not_found", "流程祖先归属缺失"))?,
            "instance_id",
        )?;
        execution = parent.into();
        reads = reads.merge([version(&owner)])?;
    }
    unreachable!("the ancestor walk returns at the root or fails on a cycle")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reported_difference_never_carries_the_documents_it_compares() {
        let report = "报告".repeat(100_000);
        let long = json!({ "report": report });
        let described_long = described(Some(&long));
        assert_eq!(described_long["bytes"], long.to_string().len());
        assert!(described_long.to_string().len() < 200);
        assert_ne!(described_long, described(Some(&json!({"report":"other"}))));
        assert_eq!(described(Some(&json!("running"))), "running");
        assert_eq!(described(Some(&json!(7))), 7);
        assert_eq!(described(None), "absent");
    }
}
