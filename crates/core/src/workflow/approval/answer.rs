//! A question for the applicant in a run nobody attends. The manager may answer it from
//! what the applicant already gave, and has to name where; anything else stops the run.
use crate::{
    governance::record,
    platform_facts::one,
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::{WorkflowResources, version},
    *,
};

pub(crate) const SOURCE_FORM: &str = "写成「依据 <来源>：<说明>」。来源是 request:<JSON 指针>（受理时的申请），或本流程内材料、已签契约的 output_id";

fn source(reason: &str) -> Option<&str> {
    let (source, _) = reason.strip_prefix("依据 ")?.split_once('：')?;
    Some(source.trim()).filter(|source| !source.is_empty())
}

impl WorkflowCommit<'_> {
    /// Records a manager's answer as given on the grantor's behalf, with its source.
    /// Answers in attended runs and relayed platform material need no such record.
    pub(crate) fn record_delegate_answer(
        &mut self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<()> {
        let WorkflowActor::Controller { .. } = self.context.actor() else {
            return Ok(());
        };
        let run = &root.instance.root_instance_id;
        if resources.execution.status != StepExecutionStatus::WaitingInput
            || !self.material_inputs.is_empty()
            || self.command.payload["decision_ref"].is_string()
            || !self.engine.silent_run(run)?
        {
            return Ok(());
        }
        let reason = self.command.payload["reason"].as_str().unwrap_or_default();
        let named = source(reason).ok_or_else(|| {
            err(
                "answer_source_required",
                format!("代申请人作答须写明依据。reason {SOURCE_FORM}。来源里没有答案时改用 workflow.decision.request，流程以“需申请人答复”停下"),
            )
        })?;
        let found = if let Some(pointer) = named.strip_prefix("request:") {
            let top = WorkflowHeaderFacts::read(self.engine, run)?;
            // The whole request names nothing in particular.
            require(
                pointer.starts_with('/'),
                "request: 之后要写具体字段的 JSON 指针",
            )?;
            [&top.instance.user_request, &json!(top.instance.inputs)]
                .iter()
                .any(|given| given.pointer(pointer).is_some_and(|value| !value.is_null()))
        } else {
            let row = one(self.engine.store.as_ref(), "governance", named)?;
            self.witness([version(&row)])?;
            row.value.as_ref().is_some_and(|raw| {
                matches!(
                    raw["type"].as_str(),
                    Some("workflow_output" | "typed_material")
                ) && raw["scope"] == json!(root.record.scope)
            })
        };
        require(found, format!("依据 {named} 不在本次申请、材料或契约中"))?;
        let grant = self
            .engine
            .effective_approval_grant(run)?
            .ok_or_else(|| err("approval_grant_inactive", "静默授权已撤销"))?;
        let mut actor = json!(self.context.actor());
        actor["kind"] = json!("delegate");
        actor["on_behalf_of"] = grant.granted_by;
        self.new_record(
            record(
                "workflow_delegate_answer",
                resources.execution.id.clone(),
                root.record.scope.clone(),
                "主管代申请人作答".into(),
                1,
                None,
                json!({"question":resources.execution.reason,"answer":self.command.payload["input"],
                    "source":named,"reason":reason,"actor":actor,"at":now()}),
                true,
            ),
            "workflow-delegate-answer",
        )?;
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn an_answer_names_its_source_before_its_explanation() {
    assert_eq!(
        source("依据 request:/title：原文如此"),
        Some("request:/title")
    );
    for wrong in ["原文如此", "依据 ：说明", "依据 request:/title"] {
        assert_eq!(source(wrong), None, "{wrong}");
    }
}
