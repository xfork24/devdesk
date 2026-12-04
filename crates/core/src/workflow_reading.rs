//! Scope-aware readers backed by bounded native projections.
use crate::read_models::WorkflowReadingView;
use crate::*;

pub(crate) fn unstarted_execution_actor(
    catalog: &EngineeringState,
    execution: &Value,
    step: &Value,
    definitions: &Value,
) -> Value {
    let kind = step["executor"]["type"].as_str().unwrap_or("unknown");
    let tool_ref = step["executor"]["tool_ref"].as_str().unwrap_or("");
    let assigned_agent_name = execution["agent_revision_id"]
        .as_str()
        .and_then(|id| {
            definitions[id]["name"]
                .as_str()
                .or_else(|| catalog.configuration(id).ok().map(|r| r.name.as_str()))
        })
        .map(|name| format!("{name}（尚未启动）"));
    let name: String = definitions[tool_ref]["name"]
        .as_str()
        .or_else(|| {
            catalog
                .configuration(tool_ref)
                .ok()
                .map(|r| r.name.as_str())
        })
        .map(str::to_owned)
        .unwrap_or_else(|| match kind {
            "agent" => assigned_agent_name.unwrap_or_else(|| "Agent 尚未启动".into()),
            "workflow" => "子流程".into(),
            "control" => "流程控制".into(),
            "tool" => tool_ref.into(),
            _ => "未记录执行方式".into(),
        });
    json!({"kind":kind,"name":name,"assigned_agent_ref":execution["agent_revision_id"],"role_ref":step["executor"]["role_ref"]})
}
impl Engine {
    pub(crate) fn workflow_contexts(&self, p: &Value) -> Result<Value> {
        self.store
            .workflow_reading(WorkflowReadingView::Contexts, p)
    }
    pub(crate) fn workflow_executions(&self, p: &Value) -> Result<Value> {
        self.store
            .workflow_reading(WorkflowReadingView::Executions, p)
    }
    pub(crate) fn workflow_record(&self, p: &Value) -> Result<Value> {
        self.store.workflow_reading(WorkflowReadingView::Record, p)
    }
}
