//! A workflow can check a draft against a frozen Delivery only. The management
//! workspace can also check proposed definitions, using the full source schema.
use crate::*;
use std::collections::BTreeMap;

/// Purpose under which the factory catalog selects the step variant of `spec.lint`: the same
/// handler with the narrower schema and usage a workflow step needs. The variant is a
/// published tool revision of the installed factory catalog, so the provider view never
/// depends on what a project happens to have installed.
const WORKFLOW_VARIANT: &str = "spec.lint.workflow_step";

fn workflow_variant() -> Result<ToolDefinition> {
    crate::selected_tools(WORKFLOW_VARIANT)?
        .into_iter()
        .next()
        .ok_or_else(|| err("invalid_template", "出厂目录未选定 spec.lint 的工作流变体"))
}

fn usage(variant: &ToolDefinition) -> &str {
    variant.description.as_deref().unwrap_or_default()
}

/// In a workflow step, a tool bound to the variant's handler is offered as the published step
/// variant. The frozen capability and the Host's original schema and authority checks stay as
/// they are; only the provider view is selected here, never rewritten.
pub fn workflow_lint_schema(definition: &ToolDefinition, work: WorkType) -> Result<Option<Value>> {
    if work != WorkType::Workflow || definition.implementation != "platform" {
        return Ok(None);
    }
    let variant = workflow_variant()?;
    Ok((definition.handler_id() == variant.handler_id()).then(|| variant.input_schema.clone()))
}

pub(crate) fn guidance(outputs: &BTreeMap<String, PortDefinition>) -> Result<String> {
    let variant = workflow_variant()?;
    let examples = outputs
        .iter()
        .take(8)
        .map(|(port, decl)| format!("{port} → {}", decl.delivery_ref))
        .collect::<Vec<_>>()
        .join("，");
    Ok(if examples.is_empty() {
        usage(&variant).into()
    } else {
        format!(
            "{} 当前输出 {}",
            usage(&variant),
            examples.chars().take(512).collect::<String>()
        )
    })
}

/// Whether the call runs the variant's handler. Without the factory catalog nothing is
/// collapsed early; the shared checker still sees the call.
fn is_lint(definition: &ToolDefinition) -> bool {
    definition.implementation == "platform"
        && workflow_variant().is_ok_and(|variant| variant.handler_id() == definition.handler_id())
}

/// Only collapse deterministic failures *before* a draft can be inspected.
/// Preserve the actual arguments in the request ledger. A new object draft,
/// even one with bad content, must always reach the shared Spec checker.
pub(crate) fn invalid_call(
    instance: &ConfiguredWorkflowInstance,
    execution: &StepExecution,
    request: &PlatformToolRequest,
) -> Option<(String, Error)> {
    if !is_lint(&request.definition) {
        return None;
    }
    let outputs = &instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.node_id == execution.node_id)?
        .outputs;
    let args = &request.arguments;
    let reference = args["delivery_ref"].as_str().unwrap_or_default();
    let mismatch = shape_error(args, outputs, || {
        instance
            .plan
            .definitions
            .get(reference)
            .is_some_and(|d| d.data["content_schema"]["type"] == "object")
    })?;
    let key = configuration_hash(&(
        "invalid-workflow-lint/v1",
        &request.definition_ref,
        &execution.contract_digest,
        reference,
        mismatch,
    ));
    Some((
        key,
        err(
            "schema_validation",
            format!("{mismatch}。{}", guidance(outputs).ok()?),
        ),
    ))
}

fn shape_error(
    args: &Value,
    outputs: &BTreeMap<String, PortDefinition>,
    requires_object: impl FnOnce() -> bool,
) -> Option<&'static str> {
    let reference = args["delivery_ref"].as_str().unwrap_or_default();
    let edits = args.get("edits");
    if args.get("value").is_some() == edits.is_some() {
        return Some("value 与 edits 须二选一：首次放完整草稿用 value，局部修改或分段提交用 edits");
    }
    if reference.trim().is_empty() {
        return Some("缺少有效的 delivery_ref");
    }
    if args.as_object()?.len() != 2 {
        return Some("工作流不接受额外参数");
    }
    if edits.is_some() {
        return (!requires_object()).then_some("该交付不是 JSON 对象，请用 value 提交完整内容");
    }
    // Some providers serialize the draft as a JSON string. A syntax error
    // depends on the actual draft: keep its argument hash and let the shared
    // reader report the parser location. Only collapse a known type mismatch.
    if let Some(encoded) = args["value"].as_str()
        && !encoded.trim_start().starts_with('{')
        && outputs.values().any(|p| p.delivery_ref == reference)
        && !outputs
            .values()
            .any(|p| p.delivery_ref == reference && p.content_checks)
        && requires_object()
    {
        return Some("value 要求 JSON 对象，保留 delivery_ref 并直接传入草稿对象");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_drafts_keep_their_own_operation_and_parser_error() {
        let outputs: BTreeMap<String, PortDefinition> =
            serde_json::from_value(json!({"result":{"delivery_ref":"draft:1"}})).unwrap();
        for encoded in [r#"{"a":1"#, r#"{"b":2"#, r#"{"a":1}"#] {
            let args = json!({"delivery_ref":"draft:1","value":encoded});
            assert_eq!(shape_error(&args, &outputs, || true), None);
        }
        let array = json!({"delivery_ref":"draft:1","value":"[]"});
        assert!(shape_error(&array, &outputs, || true).is_some());
        assert!(shape_error(&array, &outputs, || false).is_none());
    }

    #[test]
    fn a_call_carries_a_whole_draft_or_edits_of_a_json_draft() {
        let outputs = BTreeMap::new();
        let edits = json!([{"path":"/a","value":1}]);
        let shape = |args: Value, object: bool| shape_error(&args, &outputs, || object);
        assert_eq!(
            shape(json!({"delivery_ref":"draft:1","edits":edits}), true),
            None
        );
        assert!(shape(json!({"delivery_ref":"draft:1","edits":edits}), false).is_some());
        assert!(
            shape(
                json!({"delivery_ref":"draft:1","edits":edits,"value":{}}),
                true
            )
            .is_some()
        );
        assert!(shape(json!({"delivery_ref":"draft:1"}), true).is_some());
    }

    fn tool(source: &str) -> ToolDefinition {
        let source: Value = serde_json::from_str(source).unwrap();
        serde_json::from_value(source["data"].clone()).unwrap()
    }

    /// A step's frozen capability names `spec.lint:2` and its arguments are checked against
    /// that schema, so whatever the step view offers has to be a field the original takes.
    #[test]
    fn the_published_step_variant_offers_only_what_the_original_accepts() {
        let v2 = tool(include_str!(
            "../../../../kernel/core/tools/builtin-tool-spec-lint-v2.json"
        ));
        let variant = tool(include_str!(
            "../../../../kernel/core/tools/builtin-tool-workflow-spec-lint-v1.json"
        ));
        assert_eq!(variant.handler_id(), v2.handler_id());
        assert_eq!(variant.qualified_name, v2.qualified_name);
        let fields = |tool: &ToolDefinition| tool.input_schema["properties"].clone();
        for (name, field) in fields(&variant).as_object().unwrap() {
            assert_eq!(fields(&v2)[name]["type"], field["type"], "{name}");
        }
        assert_eq!(fields(&variant)["edits"], fields(&v2)["edits"]);
        assert_eq!(usage(&variant), variant.input_schema["description"]);
        assert!(
            workflow_lint_schema(&v2, WorkType::Discussion)
                .unwrap()
                .is_none()
        );
    }
}
