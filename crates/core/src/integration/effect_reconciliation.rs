//! Unified Intent-First effect reconciliation engine shared by L1 platform
//! extensions (`platform_runtime`) and L2 external integration calls (`tool_calls`).
//!
//! Invariant: once a write intent is durable, reconciliation ONLY performs
//! read-only inspection (`reconcile_tool` / `reconcile_read_only`), records an
//! immutable observation, and never replays the original write side effect.
use crate::{ExtensionReconcileOutcome, *};
use devdesk_domain::{ExternalTool, Origin, ReconcileOperationSpec, ToolReceipt};

/// Normalized reconciliation verdict shared across platform extensions and
/// external HTTP/MCP integration calls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum ReconcileVerdict {
    /// Read-only inspection proved the remote side effect WAS applied.
    Applied { receipt: Value },
    /// Read-only inspection proved the remote side effect was NOT applied.
    NotApplied { reason: String },
    /// Operation is still in flight; poll/reconcile again on a later tick.
    Pending,
    /// Read-only inspection could not prove either way; keep `needs_reconciliation`.
    Unknown { reason: String },
}

/// Converts an L1 `PlatformExtension::reconcile_tool` outcome into the unified verdict.
pub fn from_extension_outcome(outcome: ExtensionReconcileOutcome) -> ReconcileVerdict {
    match outcome {
        ExtensionReconcileOutcome::Completed(receipt) => ReconcileVerdict::Applied { receipt },
        ExtensionReconcileOutcome::Pending => ReconcileVerdict::Pending,
        ExtensionReconcileOutcome::Unknown(reason) => ReconcileVerdict::Unknown { reason },
    }
}

/// Projects a unified verdict into the `platform_runtime` observation result shape.
pub fn verdict_to_platform_result(verdict: ReconcileVerdict) -> Result<Option<Value>> {
    match verdict {
        ReconcileVerdict::Applied { receipt } => Ok(Some(receipt)),
        ReconcileVerdict::Pending => Ok(None),
        ReconcileVerdict::NotApplied { reason } => {
            Err(err("external_not_applied", reason).technical_not_applied())
        }
        ReconcileVerdict::Unknown { reason } => Err(err("needs_reconciliation", reason)),
    }
}

/// Evaluates a declarative `ReconcileOperationSpec` against the structured JSON
/// response returned by the read-only reconciliation probe.
pub fn evaluate_reconcile_verdict(
    spec: &ReconcileOperationSpec,
    probe_result: &Value,
) -> ReconcileVerdict {
    if spec.applied_when.matches(probe_result) {
        return ReconcileVerdict::Applied {
            receipt: probe_result.clone(),
        };
    }
    if let Some(not_applied) = &spec.not_applied_when
        && not_applied.matches(probe_result)
    {
        return ReconcileVerdict::NotApplied {
            reason: format!("只读核对 {} 确认远端操作未生效", spec.operation),
        };
    }
    ReconcileVerdict::Unknown {
        reason: format!("只读核对 {} 未匹配生效或未生效条件", spec.operation),
    }
}

/// Builds a frozen read-only `ExternalTool` descriptor from a tool's `ReconcileOperationSpec`.
pub fn build_reconcile_tool(
    original: &ExternalTool,
    spec: &ReconcileOperationSpec,
) -> Result<ExternalTool> {
    spec.validate()?;
    let implementation = spec.implementation.clone().ok_or_else(|| {
        err(
            "invalid_configuration",
            format!("核对操作 {} 缺少只读端点实现", spec.operation),
        )
    })?;
    let tool = ExternalTool {
        schema_version: original.schema_version,
        qualified_name: spec.operation.clone(),
        description: format!("Read-only reconcile probe for {}", original.qualified_name),
        integration_ref: original.integration_ref.clone(),
        implementation,
        input_schema: json!({"type": "object"}),
        output_schema: None,
        effect: "read_only".into(),
        constraints: Default::default(),
        sensitive_parameters: Vec::new(),
        required_auth: original.required_auth.clone(),
        reconcile_operation: None,
    };
    tool.validate()?;
    Ok(tool)
}

/// Applies a reconciled verdict onto a `tool_call` record's `data` JSON object.
pub fn apply_verdict_to_tool_data(
    data: &mut Value,
    call_id: &str,
    verdict: &ReconcileVerdict,
    observation_id: &str,
) {
    data["reconcile_observation_id"] = json!(observation_id);
    data["reconcile_verdict"] = json!(verdict);
    match verdict {
        ReconcileVerdict::Applied { receipt } => {
            let reconciled = ToolReceipt {
                invocation_id: call_id.to_owned(),
                success: true,
                content: vec![json!({"type": "text", "text": "reconciled_applied"})],
                structured_content: Some(receipt.clone()),
                remote_effect: "applied".into(),
                error: None,
                origin: Origin::External,
            };
            if data["receipt"].is_object() {
                data["original_receipt"] = data["receipt"].clone();
            }
            data["status"] = json!("succeeded");
            data["remote_effect"] = json!("applied");
            data["receipt"] = json!(reconciled);
            data["reconciled"] = json!(true);
            data["finished_at"] = json!(now());
        }
        ReconcileVerdict::NotApplied { reason } => {
            let reconciled = ToolReceipt {
                invocation_id: call_id.to_owned(),
                success: false,
                content: vec![json!({"type": "text", "text": reason})],
                structured_content: None,
                remote_effect: "not_applied".into(),
                error: Some(json!({"code": "reconciled_not_applied", "message": reason})),
                origin: Origin::External,
            };
            if data["receipt"].is_object() {
                data["original_receipt"] = data["receipt"].clone();
            }
            data["status"] = json!("failed");
            data["remote_effect"] = json!("not_applied");
            data["receipt"] = json!(reconciled);
            data["reconciled"] = json!(true);
            data["finished_at"] = json!(now());
        }
        ReconcileVerdict::Pending | ReconcileVerdict::Unknown { .. } => {
            data["status"] = json!("needs_reconciliation");
            data["remote_effect"] = json!("unknown");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devdesk_domain::ReconcileCondition;

    #[test]
    fn reconcile_verdict_distinguishes_applied_not_applied_and_unknown() {
        let spec = ReconcileOperationSpec {
            operation: "wms_get_dispatch".into(),
            argument_map: std::collections::BTreeMap::from([(
                "order_id".into(),
                "/arguments/order_id".into(),
            )]),
            applied_when: ReconcileCondition {
                pointer: "/status".into(),
                equals: Some(json!("committed")),
                exists: None,
            },
            not_applied_when: Some(ReconcileCondition {
                pointer: "/status".into(),
                equals: Some(json!("not_found")),
                exists: None,
            }),
            implementation: None,
        };
        assert_eq!(
            evaluate_reconcile_verdict(&spec, &json!({"status": "committed", "ref": "WMS-1"})),
            ReconcileVerdict::Applied {
                receipt: json!({"status": "committed", "ref": "WMS-1"}),
            }
        );
        assert!(matches!(
            evaluate_reconcile_verdict(&spec, &json!({"status": "not_found"})),
            ReconcileVerdict::NotApplied { .. }
        ));
        assert!(matches!(
            evaluate_reconcile_verdict(&spec, &json!({"status": "processing"})),
            ReconcileVerdict::Unknown { .. }
        ));
    }
}
