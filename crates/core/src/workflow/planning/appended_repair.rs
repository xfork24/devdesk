//! 已合入的工作不能重做时，由主管追加一轮修复。能否追加、依据是什么都在这里判断一次，
//! 动作清单、预演和提交用同一个结论。
use crate::{
    platform_facts::{one, restored},
    workflow_commits::WorkflowHeaderFacts,
    *,
};
use std::collections::BTreeSet;

/// 本流程内能说明已交付工作有缺陷的恢复依据。
const FINDINGS: [&str; 3] = ["review_rework", "confirmation_blocked", "upstream_defect"];

fn finding(readiness: &Value) -> bool {
    let recovery = &readiness["recovery"];
    readiness["contradicts_review"].is_object()
        || recovery["status"] == "needs_manager"
            && recovery["kind"]
                .as_str()
                .is_some_and(|kind| FINDINGS.contains(&kind))
}

impl Engine {
    /// 重做 `step` 会不会重复已合入的外部交付。
    fn delivered_for_good(&self, root: &WorkflowHeaderFacts, step: &str) -> Result<bool> {
        let affected = root
            .instance
            .plan
            .document
            .impacted_nodes(&BTreeSet::from([step.to_owned()]));
        match self.rework_budget_scopes(root, &affected) {
            Ok(_) => Ok(false),
            Err(error) if error.code == "protected_delivery" => Ok(true),
            Err(error) => Err(error),
        }
    }

    /// 只有最近一轮已经交付且不能重做，才追加下一轮。引用执行时，该执行须指出了
    /// 这份交付的缺陷，并且返工额度还有剩余。
    pub(crate) fn require_appendable_repair(
        &self,
        root: &WorkflowHeaderFacts,
        policy: &str,
        execution: Option<&str>,
    ) -> Result<()> {
        let document = &root.instance.plan.document;
        let sink = document.latest_repair_sink(policy).ok_or_else(|| {
            err(
                "invalid_params",
                format!("返工策略 {policy} 没有声明可追加的修复步骤"),
            )
        })?;
        require(
            root.instance
                .steps
                .iter()
                .any(|e| e.step == sink && e.status == StepExecutionStatus::Completed),
            format!("上一轮工作（{sink}）尚未交付，不能再追加一轮修复"),
        )?;
        require(
            self.delivered_for_good(root, &sink)?,
            "这份工作尚未合入，可以直接返工，不需要追加修复。按 workflow.inspect 的 possible_actions 办理",
        )?;
        let Some(execution) = execution else {
            return Ok(());
        };
        let resources = root.step(self, execution)?;
        let step = document
            .steps
            .iter()
            .find(|step| step.key == resources.execution.step)
            .ok_or_else(|| err("storage", "原步骤定义缺失"))?;
        require(
            document.ancestors(step).contains(sink.as_str())
                && finding(&self.native_step_readiness(root, &resources)?),
            "execution_id 须是当前指出这份交付有缺陷的执行：被驳回的评审，或报告上游缺陷的核验步骤",
        )?;
        let (_, budget) = self.rework_budget_view(root, policy)?;
        if budget["history_baseline_known"] == true && budget["remaining"] == 0 {
            return Err(err(
                "rework_budget_exhausted",
                format!(
                    "业务返工额度已耗尽：limit={}, remaining=0。需要人决定",
                    budget["limit"]
                ),
            ));
        }
        Ok(())
    }

    /// 新一轮规划和评审读到的缺陷说明：主管的判断和验收要求，加上原执行的完整结论。
    pub(crate) fn repair_scope(
        &self,
        instance: &ConfiguredWorkflowInstance,
        execution: Option<&str>,
        assessment: &str,
        acceptance_requirements: &str,
    ) -> Result<Value> {
        let mut scope =
            json!({"assessment":assessment,"acceptance_requirements":acceptance_requirements});
        let Some(id) = execution else {
            return Ok(scope);
        };
        let source = instance
            .steps
            .iter()
            .find(|e| e.id == id)
            .ok_or_else(|| err("not_found", "指出缺陷的执行不在当前计划"))?;
        let mut outputs = json!({});
        for (port, output) in &source.outputs {
            let row = restored(self, &one(self.store.as_ref(), "governance", output)?)?;
            outputs[port] = json!({"output_id":output,"value":row.data["value"]});
        }
        scope["report"] = json!({"step":source.step,"execution_id":id,
            "outputs":outputs,"failure":source.failure});
        Ok(scope)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_named_defect_of_delivered_work_opens_a_repair() {
        for kind in FINDINGS {
            assert!(finding(
                &json!({"recovery":{"kind":kind,"status":"needs_manager"}})
            ));
            assert!(!finding(
                &json!({"recovery":{"kind":kind,"status":"exhausted"}})
            ));
        }
        assert!(finding(&json!({"contradicts_review":{"evidence":"e"}})));
        assert!(!finding(
            &json!({"recovery":{"kind":"technical_failure","status":"needs_manager"}})
        ));
        assert!(!finding(&json!({})));
    }
}
