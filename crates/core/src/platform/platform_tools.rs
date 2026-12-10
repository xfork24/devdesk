//! Managed platform tool requests and dynamic handler registry facade.
use crate::*;

/// Every platform handler registered on this Host (kernel + registered extensions).
pub fn platform_handlers() -> Vec<String> {
    crate::handler_registry::registered_platform_handlers()
        .into_iter()
        .map(std::borrow::Cow::into_owned)
        .collect()
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformToolRequest {
    #[serde(default)]
    pub definition_ref: Option<Id>,
    pub execution_id: Id,
    pub instance_id: Id,
    pub owner_id: Id,
    pub project_id: Id,
    pub definition: ToolDefinition,
    pub arguments: Value,
    pub runtime: Option<ExecutionInstance>,
    pub permissions: Option<VersionedPermissionLock>,
    #[serde(default)]
    pub caller: Option<AgentPlatformCaller>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentPlatformCaller {
    pub execution_id: Id,
    pub session_id: Id,
    pub turn_id: Id,
    pub operation_id: Id,
    pub request_id: Value,
    pub call_id: String,
    pub tool_ref: Id,
}
impl PlatformToolRequest {
    pub fn step_execution_id(&self) -> &str {
        self.caller
            .as_ref()
            .map_or(&self.execution_id, |caller| &caller.execution_id)
    }
}

/// Common call-history projection; the stored platform request and receipt retain their own protocol.
pub(crate) fn project_platform_call(
    state: &ProjectState,
    record: &ConfigurationRecord,
) -> ConfigurationRecord {
    let mut projected = record.clone();
    let request = &record.data["request"];
    let caller = &request["caller"];
    let session = caller["session_id"]
        .as_str()
        .and_then(|id| state.sessions.iter().find(|session| session.id == id));
    let agent_instance = session
        .and_then(|session| session.runtime_binding.as_ref())
        .and_then(|binding| binding.agent_configuration.as_ref())
        .map(|configuration| &configuration.agent_instance_id);
    let definition = caller["tool_ref"].as_str().or_else(|| {
        state
            .governance
            .iter()
            .find(|definition| {
                definition.r#type == "tool" && definition.data == request["definition"]
            })
            .map(|definition| definition.id.as_str())
    });
    projected.data["invocation"] = json!({"id":record.id,"project_id":request["project_id"],"owner_id":request["owner_id"],"agent_instance_id":agent_instance,"session_id":caller["session_id"],"turn_id":caller["turn_id"],"operation_id":caller["operation_id"].as_str().unwrap_or(&record.id),"tool":{"revision_id":definition,"definition":request["definition"]},"arguments":request["arguments"],"input_hash":configuration_hash(&request["arguments"])});
    projected.data["platform_receipt"] = record.data["receipt"].clone();
    projected.data["receipt"]=state.governance.iter().find(|reply|reply.r#type=="platform_tool_reply"&&reply.definition_id==record.id).map(|reply|reply.data["receipt"].clone()).unwrap_or_else(||json!({"success":record.data["status"]=="succeeded","structured_content":record.data["receipt"],"error":record.data["error"]}));
    projected
}
