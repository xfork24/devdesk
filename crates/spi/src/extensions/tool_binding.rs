//! Binds a tool definition to its registered implementation and resolves the semantics it runs
//! with (§2.1–2.2 of the tool-definition plan).
//!
//! The definition (JSON) owns names, schemas, categories and behavior; the implementation
//! contract (Rust, next to the code) owns the safety facts. A definition may only be equal to or
//! stricter than its contract: it may not claim `read_only` for code that writes, must declare
//! the network when the code may use it, and must name the same verifier and recovery class.
use crate::handler_registry::{
    HandlerContract, ReconciliationKind, SideEffect, ToolSemantics, handler_contract,
};
use devdesk_domain::{
    DeclaredToolSemantics, InputFieldRef, Result, ToolCategory, ToolDefinition, err,
};

/// The wire name of a recovery class, as definitions write it: its serialized form, so the
/// names published manifests already use are the only ones. `None` has no name.
pub fn reconciliation_name(kind: ReconciliationKind) -> Option<String> {
    if kind == ReconciliationKind::None {
        return None;
    }
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
}

/// The declaration that reproduces a contract's default semantics exactly. Publishing a new
/// revision with this declaration changes nothing about how the tool runs.
pub fn declared_from_contract(contract: &HandlerContract) -> DeclaredToolSemantics {
    let s = &contract.semantics;
    DeclaredToolSemantics {
        read_only: s.read_only_agent_call,
        requires_network: s.requires_network,
        requires_runtime_lease: s.requires_runtime_lease,
        produces_workspace_snapshot: s.produces_workspace_snapshot,
        preserves_workspace_continuation: s.preserves_workspace_continuation,
        emits_verification_report: s.emits_verification_report,
        reports_external_verification_failure: s.reports_external_verification_failure,
        supports_independent_check_authoring: s.supports_independent_check_authoring,
        optional_when_input_field_null: s.optional_when_input_field_null.map(|(input, field)| {
            InputFieldRef {
                input: input.into(),
                field: field.into(),
            }
        }),
        read_only_operations: s
            .read_only_operations
            .iter()
            .map(|op| (*op).to_owned())
            .collect(),
        effectful_when_argument: s.effectful_when_argument.map(str::to_owned),
        verifier: s.verifier.map(|v| v.contract().to_owned()),
        reconciliation: reconciliation_name(s.reconciliation),
    }
}

fn violation(handler: &str, field: &str, detail: &str) -> devdesk_domain::Error {
    err(
        "tool_contract_violation",
        format!("工具定义的 semantics.{field} 比处理器 {handler} 的实现契约更宽松：{detail}"),
    )
}

/// Rejects a declaration that is looser than the implementation contract. The error names the
/// field and the contract fact it contradicts.
pub fn check_declared(
    handler: &str,
    contract: &HandlerContract,
    declared: &DeclaredToolSemantics,
) -> Result<()> {
    let code = &contract.semantics;
    if declared.read_only && contract.side_effect != SideEffect::Pure {
        return Err(violation(
            handler,
            "read_only",
            &format!(
                "实现的副作用上限是 {:?}，不能声明只读",
                contract.side_effect
            ),
        ));
    }
    if code.requires_network && !declared.requires_network {
        return Err(violation(
            handler,
            "requires_network",
            "实现可能联网，定义必须声明 requires_network: true",
        ));
    }
    let verifier = code.verifier.map(|v| v.contract());
    if declared.verifier.as_deref() != verifier {
        return Err(violation(
            handler,
            "verifier",
            &format!("必须与实现契约相等（{}）", verifier.unwrap_or("无")),
        ));
    }
    let reconciliation = reconciliation_name(code.reconciliation);
    if declared.reconciliation != reconciliation {
        return Err(violation(
            handler,
            "reconciliation",
            &format!(
                "必须与实现契约相等（{}）",
                reconciliation.as_deref().unwrap_or("无")
            ),
        ));
    }
    if !declared.read_only_operations.is_empty() {
        let same = declared.read_only_operations.len() == code.read_only_operations.len()
            && declared
                .read_only_operations
                .iter()
                .all(|op| code.read_only_operations.contains(&op.as_str()));
        if !same {
            return Err(violation(
                handler,
                "read_only_operations",
                "只能为空或与实现契约允许的只读操作集合相同",
            ));
        }
        if declared.effectful_when_argument.as_deref() != code.effectful_when_argument {
            return Err(violation(
                handler,
                "effectful_when_argument",
                "声明只读操作时必须与实现契约相等",
            ));
        }
    }
    if let Some(field) = &declared.optional_when_input_field_null
        && code.optional_when_input_field_null != Some((field.input.as_str(), field.field.as_str()))
    {
        return Err(violation(
            handler,
            "optional_when_input_field_null",
            "实现不支持该输入字段为空时跳过",
        ));
    }
    Ok(())
}

/// The semantics a definition runs with. Without a declaration it is the contract's default
/// (how every revision before declarations behaved). With one, behavior comes from the
/// declaration and each safety fact is the stricter of the two, so even an unchecked
/// definition can never loosen what the code allows.
pub fn resolve(contract: &HandlerContract, definition: &ToolDefinition) -> ToolSemantics {
    let code = contract.semantics;
    let Some(declared) = &definition.semantics else {
        return code;
    };
    let same_operations = declared.read_only_operations.len() == code.read_only_operations.len()
        && declared
            .read_only_operations
            .iter()
            .all(|op| code.read_only_operations.contains(&op.as_str()));
    ToolSemantics {
        read_only_agent_call: declared.read_only && contract.side_effect == SideEffect::Pure,
        requires_network: declared.requires_network || code.requires_network,
        requires_runtime_lease: declared.requires_runtime_lease,
        produces_workspace_snapshot: declared.produces_workspace_snapshot,
        preserves_workspace_continuation: declared.preserves_workspace_continuation,
        verifier: code.verifier,
        emits_verification_report: declared.emits_verification_report,
        reports_external_verification_failure: declared.reports_external_verification_failure,
        supports_independent_check_authoring: declared.supports_independent_check_authoring,
        optional_when_input_field_null: declared.optional_when_input_field_null.as_ref().and_then(
            |field| {
                code.optional_when_input_field_null
                    .filter(|(input, name)| *input == field.input && *name == field.field)
            },
        ),
        reconciliation: code.reconciliation,
        read_only_operations: if same_operations {
            code.read_only_operations
        } else {
            &[]
        },
        effectful_when_argument: code.effectful_when_argument,
        replayed_by_receipt: code.replayed_by_receipt,
    }
}

/// Checks a `platform` definition against the registered implementation it binds to.
pub fn validate_platform_definition(definition: &ToolDefinition) -> Result<()> {
    let handler = definition.handler_id();
    let contract = handler_contract(handler).ok_or_else(|| {
        err(
            "invalid_configuration",
            format!("平台工具绑定的处理器 {handler} 未在本 Host 注册"),
        )
    })?;
    if let Some(declared) = &definition.semantics {
        check_declared(handler, &contract, declared)?;
    }
    Ok(())
}

/// The semantics a `platform` definition runs with on this Host, or `None` when its handler
/// is not registered.
pub fn definition_semantics(definition: &ToolDefinition) -> Option<ToolSemantics> {
    handler_contract(definition.handler_id()).map(|contract| resolve(&contract, definition))
}

/// The categories of a definition: its own, or its implementation's default for a revision
/// that predates the field.
pub fn definition_categories(definition: &ToolDefinition) -> Vec<ToolCategory> {
    if !definition.categories.is_empty() {
        return definition.categories.clone();
    }
    if definition.implementation != "platform" {
        return Vec::new();
    }
    handler_contract(definition.handler_id())
        .map(|contract| contract.categories.to_vec())
        .unwrap_or_default()
}

/// Whether a registered handler's default categories include `category`. Used where only a
/// handler id is at hand (an RPC method or a recorded call name).
pub fn handler_in_category(handler: &str, category: ToolCategory) -> bool {
    handler_contract(handler).is_some_and(|contract| contract.categories.contains(&category))
}

/// Registered handlers whose default categories include `category`, in registration order.
pub fn handlers_in_category(category: ToolCategory) -> Vec<&'static str> {
    crate::handler_registry::kernel_handler_registrations()
        .iter()
        .filter(|registration| registration.contract.categories.contains(&category))
        .map(|registration| registration.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handler_registry::ToolSemantics;
    use serde_json::json;

    fn definition(semantics: serde_json::Value) -> ToolDefinition {
        serde_json::from_value(json!({
            "qualified_name": "sample.op", "implementation": "platform",
            "input_schema": {}, "output_schema": {}, "semantics": semantics
        }))
        .unwrap()
    }

    #[test]
    fn a_declaration_may_only_be_stricter_than_the_contract() {
        let writer = HandlerContract::project_write(&[ToolCategory::DataPlane]);
        let error = check_declared(
            "sample.op",
            &writer,
            &definition(json!({"read_only": true})).semantics.unwrap(),
        )
        .unwrap_err();
        assert_eq!(error.code, "tool_contract_violation");
        assert!(error.message.contains("read_only"), "{}", error.message);

        let network = HandlerContract::external(&[]).with(ToolSemantics {
            requires_network: true,
            ..ToolSemantics::standard()
        });
        let error =
            check_declared("sample.op", &network, &DeclaredToolSemantics::default()).unwrap_err();
        assert!(
            error.message.contains("requires_network"),
            "{}",
            error.message
        );

        // Declaring the network for code that never uses it is stricter, so it is accepted.
        let reader = HandlerContract::pure(&[]);
        check_declared(
            "sample.op",
            &reader,
            &definition(json!({"read_only": true, "requires_network": true}))
                .semantics
                .unwrap(),
        )
        .unwrap();
        assert!(
            check_declared(
                "sample.op",
                &reader,
                &definition(json!({"reconciliation": "remote_publish"}))
                    .semantics
                    .unwrap()
            )
            .is_err()
        );
    }

    #[test]
    fn an_old_revision_runs_with_the_contract_default() {
        let contract = HandlerContract::pure(&[ToolCategory::Manager]);
        let old: ToolDefinition = serde_json::from_value(json!({
            "qualified_name": "sample.op", "implementation": "platform",
            "input_schema": {}, "output_schema": {}
        }))
        .unwrap();
        assert_eq!(old.handler_id(), "sample.op");
        assert_eq!(resolve(&contract, &old), contract.semantics);
        let same = definition(serde_json::to_value(declared_from_contract(&contract)).unwrap());
        assert_eq!(resolve(&contract, &same), contract.semantics);
        // An unchecked looser declaration still cannot make writing code read-only.
        let writer = HandlerContract::project_write(&[]);
        let loose = definition(json!({"read_only": true}));
        assert!(!resolve(&writer, &loose).read_only_agent_call);
    }
}
