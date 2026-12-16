//! A workflow can check a draft against a frozen Delivery only. The management
//! workspace can also check proposed definitions, using the full source schema.
use crate::*;
use std::collections::BTreeMap;

const USAGE: &str = "spec.lint 仅传 delivery_ref 和 value。delivery_ref 用本步骤输入或输出的完整 Delivery 类型修订（输出见 definition.id），不能用端口名或执行编号。value 按交付 Schema 直接传草稿，JSON 对象不要转成字符串。";

/// Project the provider view without modifying the frozen capability or
/// replacing the original schema and authority checks in the Host.
pub fn workflow_lint_schema(definition: &ToolDefinition, work: WorkType) -> Option<Value> {
    if work != WorkType::Workflow || !is_lint(definition) {
        return None;
    }
    let mut schema = definition.input_schema.clone();
    let root = schema.as_object_mut()?;
    let fields = root.get_mut("properties")?.as_object_mut()?;
    fields.get_mut("delivery_ref")?.as_object_mut()?.insert(
        "description".into(),
        json!("完整的冻结 Delivery 类型修订，含冒号和版本号"),
    );
    fields.get_mut("value")?.as_object_mut()?.insert(
        "description".into(),
        json!(
            "当前端口的完整草稿。对象直接传对象，文本直接传字符串，不包装为 outputs 或 delivery。"
        ),
    );
    fields.retain(|k, _| matches!(k.as_str(), "delivery_ref" | "value"));
    root.remove("oneOf");
    root.insert("required".into(), json!(["delivery_ref", "value"]));
    root.insert("description".into(), json!(USAGE));
    Some(schema)
}

fn is_lint(definition: &ToolDefinition) -> bool {
    definition.implementation == "platform" && definition.qualified_name == "spec.lint"
}

pub(crate) fn guidance(outputs: &BTreeMap<String, PortDefinition>) -> String {
    let examples = outputs
        .iter()
        .take(8)
        .map(|(port, decl)| format!("{port} → {}", decl.delivery_ref))
        .collect::<Vec<_>>()
        .join("，");
    if examples.is_empty() {
        USAGE.into()
    } else {
        format!(
            "{USAGE} 当前输出 {}",
            examples.chars().take(512).collect::<String>()
        )
    }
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
            format!("{mismatch}。{}", guidance(outputs)),
        ),
    ))
}

fn shape_error(
    args: &Value,
    outputs: &BTreeMap<String, PortDefinition>,
    requires_object: impl FnOnce() -> bool,
) -> Option<&'static str> {
    let reference = args["delivery_ref"].as_str().unwrap_or_default();
    if args.get("value").is_none() {
        return Some("缺少必填字段 value，请将交付草稿放入 value");
    }
    if reference.trim().is_empty() {
        return Some("缺少有效的 delivery_ref");
    }
    if args.as_object()?.len() != 2 {
        return Some("工作流不接受额外参数");
    }
    // Untyped tool arguments on some providers serialize object drafts as a
    // JSON string. Reject invalid/non-object strings here while letting valid
    // JSON object drafts reach the shared read-only Spec checker.
    if let Some(encoded) = args["value"].as_str()
        && outputs.values().any(|p| p.delivery_ref == reference)
        && !outputs
            .values()
            .any(|p| p.delivery_ref == reference && p.content_checks)
        && requires_object()
    {
        let valid_json_object = encoded.len() <= SPEC_VALUE_LIMIT
            && serde_json::from_str::<Value>(encoded)
                .ok()
                .is_some_and(|decoded| decoded.is_object());
        if !valid_json_object {
            return Some(
                "value 要求 JSON 对象，实际是无效字符串或非对象。保留 delivery_ref，只改 value 的传参类型",
            );
        }
    }
    None
}
