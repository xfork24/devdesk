//! Exact read-only control facts do not reconstruct an unrelated frozen plan.
use crate::{
    platform_facts::{one, restored},
    *,
};
/// A read looks at a run more than once, and a step can move in between. Nothing was written,
/// so it starts over. Only a run that moves every time is reported.
pub(crate) fn reread<T>(mut read: impl FnMut() -> Result<T>) -> Result<T> {
    for _ in 0..4 {
        match read() {
            Err(error) if error.retryable_conflict() => {}
            settled => return settled,
        }
    }
    read()
}

impl Engine {
    pub(crate) fn finite_workflow_control_read(
        &self,
        method: &str,
        p: &Value,
    ) -> Option<Result<Value>> {
        if !p["decision_ref"].is_null()
            || !matches!(
                method,
                "workflow.outputs.read" | "workflow.execution.inspect"
            )
            || p["part"] == "contract"
        {
            return None;
        }
        Some(reread(|| {
            let instance = p["id"]
                .as_str()
                .or_else(|| p["instance_id"].as_str())
                .ok_or_else(|| err("invalid_params", "缺少流程"))?;
            let run = one(self.store.as_ref(), "workflow_run_authority", instance)?;
            let run = run
                .value
                .as_ref()
                .ok_or_else(|| err("not_found", "原流程缺失"))?;
            let project = text(run, "project_id")?;
            let root = text(run, "root_instance_id")?;
            require(
                self.store.project_id().as_deref() == Some(project.as_str())
                    && serde_json::from_value::<Scope>(run["scope"].clone())
                        .is_ok_and(|scope| scope.project_id() == Some(project.as_str()))
                    && p["project_id"].as_str().is_none_or(|id| id == project),
                "项目不匹配",
            )?;
            if method == "workflow.outputs.read" {
                return self.native_root_outputs(&project, &root, p);
            }
            let id = text(p, "execution_id")?;
            let member = self.execution_member(&project, &root, instance, &id)?;
            let instance = member.as_str();
            let current = one(
                self.store.as_ref(),
                "workflow_step",
                &json!([instance, id]).to_string(),
            )?;
            let execution: StepExecution = if let Some(raw) = current.value {
                serde_json::from_value(self.store.restore_runtime_value(&raw)?)
                    .map_err(|e| err("storage", e.to_string()))?
            } else {
                let row = restored(
                    self,
                    &one(self.store.as_ref(), "workflow_history_source", &id)?,
                )?;
                require(
                    row.r#type == "workflow_execution_history"
                        && row.scope.project_id() == Some(project.as_str()),
                    "原执行历史跨项目",
                )?;
                row.decode()?
            };
            require(
                execution.id == id && execution.workflow_instance_id == instance,
                "原执行不属于当前流程",
            )?;
            if let Some(part) = p["part"].as_str() {
                if part != "inputs" {
                    let header =
                        crate::workflow_commits::WorkflowHeaderFacts::read(self, instance)?;
                    let mut reads = crate::concurrency::ReadSet::default();
                    let receipt_id = p["receipt_id"].as_str();
                    for ext in crate::registered_engine_extensions() {
                        if let Some(value) = ext.read_execution_evidence(
                            self, &header, &execution, part, receipt_id, &mut reads,
                        )? {
                            return crate::orchestration::read_chunk(&value, p);
                        }
                    }
                    return Err(err("invalid_params", "未知执行读取部分"));
                }
                let mut out = crate::orchestration::read_chunk(&json!(execution.inputs), p)?;
                out["execution_id"] = json!(id);
                out["plan_revision_id"] = json!(execution.plan_revision_id);
                out["part"] = json!(part);
                return Ok(out);
            }
            let mut out = json!(execution);
            if execution.status == StepExecutionStatus::NeedsReconciliation {
                let mut recovery_src = None;
                for ext in crate::registered_engine_extensions() {
                    if let Some(found) = ext.workspace_recovery_source(self, &execution)? {
                        recovery_src = Some(found);
                        break;
                    }
                }
                if let Some((failed, previous)) = recovery_src {
                    out["reconciliation"] = json!({"operation":"workflow.step.retry","available_without_human_signature":true,"failed_turn_id":failed,"checkpoint_turn_id":previous,"basis":"Original startup reported not_applied and this execution has a sealed workspace continuation checkpoint. Retry verifies the checkpoint and restores it after the original worker stops."});
                }
            }
            if let Some(progress) = self.publication_read_progress(&project, &root, &execution)? {
                out["publication"] = progress;
            }
            Ok(out)
        }))
    }
    /// The workflow of an execution under the same root. A manager names an execution that a step
    /// or a report cites, and often does not know which subtask ran it.
    fn execution_member(
        &self,
        project: &str,
        root: &str,
        named: &str,
        execution: &str,
    ) -> Result<Id> {
        let own = one(
            self.store.as_ref(),
            "workflow_step",
            &json!([named, execution]).to_string(),
        )?;
        if own.value.is_some() {
            return Ok(named.into());
        }
        let (owner, _) = self.execution_owner(execution)?;
        let Some(owner) = owner else {
            return Ok(named.into());
        };
        if owner != named {
            let run = one(self.store.as_ref(), "workflow_run_authority", &owner)?;
            require(
                run.value
                    .as_ref()
                    .is_some_and(|r| r["root_instance_id"] == root && r["project_id"] == project),
                "执行属于另一个根流程，本流程不能读取",
            )?;
        }
        Ok(owner)
    }
    pub(crate) fn publication_read_progress(
        &self,
        project: &str,
        root: &str,
        execution: &StepExecution,
    ) -> Result<Option<Value>> {
        for ext in crate::registered_engine_extensions() {
            if let Some(progress) =
                ext.read_execution_publication_progress(self, project, root, execution)?
            {
                return Ok(Some(progress));
            }
        }
        Ok(None)
    }
    /// What a running step waits for outside the platform, as its extension last saw it.
    pub(crate) fn step_waits_for(&self, instance: &str, execution: &str) -> Result<Option<Value>> {
        let root = crate::workflow_commits::WorkflowHeaderFacts::read(self, instance)?;
        let resources = root.step(self, execution)?;
        let progress = self.publication_read_progress(
            &root.instance.project_id,
            &root.instance.root_instance_id,
            &resources.execution,
        )?;
        Ok(progress
            .map(|progress| progress["waiting"].clone())
            .filter(|waiting| !waiting.is_null()))
    }
    pub(crate) fn native_root_outputs(
        &self,
        project: &str,
        root: &str,
        p: &Value,
    ) -> Result<Value> {
        let ids: Vec<Id> = serde_json::from_value(p.get("ids").cloned().unwrap_or(json!([])))
            .map_err(|e| err("invalid_params", e.to_string()))?;
        let mut out = vec![];
        let budget =
            p["max_bytes"].as_u64().unwrap_or(16384).clamp(1024, 65536) / ids.len().max(1) as u64;
        for id in ids {
            let pointer = p["pointer"].as_str().unwrap_or("");
            let (row, value, _) = self.workflow_material_source(project, root, &id, pointer)?;
            let input_ref = crate::workflow_material_inputs::MaterialInput {
                source_id: id,
                pointer: pointer.into(),
                value_digest: configuration_hash(&value),
            }
            .reference();
            let mut request = p.clone();
            request["max_bytes"] = json!(budget.max(1));
            let chunk = crate::orchestration::read_chunk(&value, &request)?;
            let mut raw = if chunk["next_offset"].is_null() && chunk["offset"] == 0 {
                let mut raw = json!(row);
                raw["data"]["value"] = value.clone();
                raw
            } else {
                let mut data = row.data.clone();
                data.as_object_mut().unwrap().remove("value");
                let mut raw = chunk;
                raw["id"] = json!(row.id);
                raw["data"] = data;
                raw
            };
            raw["input_ref"] = json!(input_ref);
            out.push(raw);
        }
        Ok(
            json!({"outputs":out,"material_transfer":{"tool":"workflow.step.input","input":"When the receiver is waiting_input, forward the returned input_ref verbatim as workflow.step.input's input string. Several sources go in one reply, one input_ref per line and nothing else. This grants read access to those exact source fields; previously granted references remain readable for the same execution. Copying IDs or input_ref strings into prose, constant JSON, or a list of step inputs does not grant source access. The source may belong to any workflow of the same root, never to another root. Existing platform evidence is not a Human answer or approval. Decide separately whether Human judgment is needed; an explicit decision.request remains a Human request and is never automatically bypassed."}}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_starts_over_when_a_step_moved_and_reports_anything_else() {
        let run = |codes: &[&'static str]| {
            let mut left = codes.iter();
            let mut reads = 0;
            let result = reread(|| {
                reads += 1;
                match left.next() {
                    Some(code) => Err(err(*code, "moved")),
                    None => Ok(reads),
                }
            });
            (result.map_err(|e| e.code.to_string()), reads)
        };
        assert_eq!(run(&[]), (Ok(1), 1));
        assert_eq!(run(&["revision_conflict", "storage_busy"]), (Ok(3), 3));
        assert_eq!(run(&["not_found"]), (Err("not_found".into()), 1));
        assert_eq!(
            run(&["revision_conflict"; 9]),
            (Err("revision_conflict".into()), 5)
        );
    }
}
