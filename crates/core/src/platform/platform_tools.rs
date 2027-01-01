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
/// The same processor may be used by read-only reviewers and by producers.
/// Tool-call authorization uses the actual operation. Recovery of a whole
/// Agent session needs the stronger guarantee that *all* calls are reads: every operation the
/// tool allows is a declared read, and it cannot select the argument that makes one effectful.
pub(crate) fn inspection_only_tool(tool: &Value) -> bool {
    let schema = &tool["input_schema"];
    let Some(semantics) = crate::handler_registry::stored_definition_semantics(tool)
        .filter(|semantics| !semantics.read_only_operations.is_empty())
    else {
        return false;
    };
    let operations = schema["properties"]["operation"]["enum"].as_array();
    tool["implementation"] == "platform"
        && operations.is_some_and(|operations| {
            !operations.is_empty()
                && operations.iter().all(|operation| {
                    operation
                        .as_str()
                        .is_some_and(|name| semantics.read_only_operations.contains(&name))
                })
        })
        && semantics
            .effectful_when_argument
            .is_none_or(|argument| schema["properties"].get(argument).is_none())
        && schema["required"]
            .as_array()
            .is_some_and(|keys| keys.contains(&json!("operation")))
}

impl PlatformToolRequest {
    /// The sandbox frozen for this call: the project's own for its tests, else the tool's.
    pub fn sandbox_ref(&self) -> Option<&Id> {
        let declared = &self.definition.runtime.as_ref()?.sandbox_ref;
        let project = crate::handler_registry::definition_semantics(&self.definition)
            .is_some_and(|semantics| semantics.runs_project_tests());
        match &self.permissions {
            Some(lock) if project => Some(&lock.sandbox.binding.target.revision_id),
            _ => Some(declared),
        }
    }

    pub(crate) fn read_only_call(&self) -> bool {
        crate::handler_registry::definition_semantics(&self.definition).is_some_and(|semantics| {
            semantics.read_only_agent_call
                || (self.definition.implementation == "platform"
                    && self.arguments["operation"]
                        .as_str()
                        .is_some_and(|operation| {
                            semantics.read_only_operations.contains(&operation)
                        })
                    && semantics
                        .effectful_when_argument
                        .is_none_or(|argument| self.arguments.get(argument).is_none()))
        })
    }

    /// Why a caller that may only read is refused this call, and what of the
    /// same tool it may still use, so it does not have to try them out.
    pub(crate) fn write_refusal(&self) -> String {
        let name = self.definition.qualified_name.as_str();
        let operation = self.arguments["operation"].as_str();
        let called = operation.map_or_else(|| name.to_owned(), |o| format!("{name} 的 {o}"));
        let mut text = format!("此权限不能直接执行平台写操作：{called} 会写入数据或产生费用");
        let Some(semantics) = crate::handler_registry::definition_semantics(&self.definition)
        else {
            return text;
        };
        if let (Some(operation), Some(argument)) = (operation, semantics.effectful_when_argument)
            && semantics.read_only_operations.contains(&operation)
        {
            text.push_str(&format!("，不带 {argument} 参数时可以调用"));
        }
        if operation.is_some() && !semantics.read_only_operations.is_empty() {
            text.push_str(&format!(
                "。只读权限可用的操作：{}",
                semantics.read_only_operations.join("、")
            ));
        }
        text
    }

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

#[cfg(test)]
mod material_semantics_tests {
    use super::*;

    fn call(arguments: Value) -> PlatformToolRequest {
        serde_json::from_value(json!({
            "execution_id":"e","instance_id":"w","project_id":"p","owner_id":"o",
            "definition":{"qualified_name":"material.process","implementation":"platform",
                "input_schema":{"type":"object"},"output_schema":{"type":"object"}},
            "arguments":arguments,"runtime":null,"permissions":null
        }))
        .unwrap()
    }

    #[test]
    fn operations_are_read_only_as_the_handler_declares() {
        assert!(call(json!({"operation":"inspect"})).read_only_call());
        assert!(call(json!({"operation":"pdf_read"})).read_only_call());
        assert!(!call(json!({"operation":"pdf_merge"})).read_only_call());
        assert!(!call(json!({})).read_only_call());
    }

    #[test]
    fn a_selected_ocr_profile_makes_recognition_effectful() {
        assert!(call(json!({"operation":"recognize"})).read_only_call());
        assert!(!call(json!({"operation":"recognize","ocr":{"profile":"x"}})).read_only_call());
    }

    #[test]
    fn a_refused_write_names_the_operation_and_what_may_be_called_instead() {
        let render = call(json!({"operation":"render"})).write_refusal();
        assert!(render.contains("material.process 的 render"), "{render}");
        assert!(
            render.contains("inspect") && render.contains("image_info"),
            "{render}"
        );
        let paid = call(json!({"operation":"recognize","ocr":{"profile":"x"}})).write_refusal();
        assert!(paid.contains("不带 ocr 参数时可以调用"), "{paid}");
        assert!(call(json!({})).write_refusal().contains("material.process"));
    }

    fn tool(operations: Value, extra: Value) -> Value {
        let mut properties = json!({"operation":{"enum":operations}});
        properties
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({"implementation":"platform","qualified_name":"material.process",
            "input_schema":{"type":"object","properties":properties,"required":["operation"]}})
    }

    #[test]
    fn a_tool_that_can_only_read_is_inspection_only() {
        assert!(inspection_only_tool(&tool(json!(["inspect"]), json!({}))));
        assert!(!inspection_only_tool(&tool(
            json!(["inspect", "pdf_merge"]),
            json!({})
        )));
        assert!(!inspection_only_tool(&tool(json!([]), json!({}))));
        // The tool could still select the billable argument.
        assert!(!inspection_only_tool(&tool(
            json!(["recognize"]),
            json!({"ocr":{}})
        )));
        assert!(inspection_only_tool(&tool(json!(["recognize"]), json!({}))));
        // A handler without declared read-only operations never qualifies.
        let mut other = tool(json!(["inspect"]), json!({}));
        other["qualified_name"] = json!("materials.capture");
        assert!(!inspection_only_tool(&other));
    }
}
