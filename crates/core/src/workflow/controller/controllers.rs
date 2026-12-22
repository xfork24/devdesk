//! Durable manager sessions and native workflow tool calls.
use crate::*;

const CONTROL: &[ToolCategory] = &[ToolCategory::Control];
/// Queries a controller answers from recorded facts; old revisions never advertised them as
/// read-only calls, so the default keeps the standard semantics.
const CONTROL_READ: HandlerContract =
    HandlerContract::pure(CONTROL).with(ToolSemantics::standard());
const CONTROL_WRITE: HandlerContract = HandlerContract::project_write(CONTROL);

crate::handler_registrations! {
    /// Native workflow tools a controller calls; dispatched by the controller calls below.
    pub(crate) const HANDLERS = [
        "workflow.start" => CONTROL_WRITE,
        "workflow.inspect" => CONTROL_READ,
        "workflow.events.read" => CONTROL_READ,
        "workflow.outputs.read" => HandlerContract::pure(CONTROL),
        "workflow.execution.inspect" => CONTROL_READ,
        "workflow.step.dispatch" => CONTROL_WRITE,
        "workflow.step.accept" => CONTROL_WRITE,
        "workflow.delegation.adopt" => CONTROL_WRITE,
        "workflow.service" => CONTROL_WRITE,
        "workflow.step.input" => CONTROL_WRITE,
        "workflow.step.retry" => CONTROL_WRITE,
        "workflow.step.rework" => CONTROL_WRITE,
        "workflow.rework.preview" => CONTROL_READ,
        "workflow.execution.stop" => CONTROL_WRITE,
        "workflow.pause" => CONTROL_WRITE,
        "workflow.resume" => CONTROL_WRITE,
        "workflow.cancel" => CONTROL_WRITE,
        "workflow.change.preview" => CONTROL_READ,
        "workflow.change.apply" => CONTROL_WRITE,
        "workflow.materials.import" => CONTROL_WRITE,
        "workflow.decision.request" => CONTROL_WRITE,
        "workflow.decision.accept" => CONTROL_WRITE,
        "workflow.execution.reconcile" => CONTROL_WRITE,
        "workflow.complete" => CONTROL_WRITE,
        "workflow.segment.dispatch" => CONTROL_WRITE,
        "workflow.controller.wait" => CONTROL_WRITE,
        "workflow.controller.notify" => CONTROL_WRITE,
    ];
}

/// Tools offered to a workflow controller: the handlers whose category is `control`, in
/// registration order.
pub fn control_tools() -> Vec<&'static str> {
    crate::handler_registry::handlers_in_category(ToolCategory::Control)
}

/// Whether `method` is a controller tool.
pub fn is_control_tool(method: &str) -> bool {
    crate::handler_registry::handler_in_category(method, ToolCategory::Control)
}

/// A controller query: a control tool whose code changes nothing.
pub(crate) fn control_query(method: &str) -> bool {
    crate::handler_registry::handler_contract(method).is_some_and(|contract| {
        contract.categories.contains(&ToolCategory::Control)
            && contract.side_effect == SideEffect::Pure
    })
}

pub(crate) fn native_reply_value(method: &str, call_id: &str, mut value: Value) -> Value {
    if method == "workflow.inspect"
        && let Some(result) = value.as_object_mut()
    {
        result.remove("inspection_basis");
    }
    if method.starts_with("workflow.step.")
        && let Some(execution) = value.get_mut("execution").and_then(Value::as_object_mut)
    {
        let inputs = execution.remove("inputs").is_some();
        let context = execution.remove("runtime_context").is_some();
        if inputs {
            execution.insert("inputs_omitted".into(), json!(true));
        }
        if context {
            execution.insert("runtime_context_omitted".into(), json!(true));
        }
        if inputs || context {
            value["receipt_ref"] = json!(call_id);
        }
    }
    value
}

pub(crate) fn operation(method: &str) -> &str {
    match method {
        "workflow.events.read" | "workflow.outputs.read" | "workflow.execution.inspect" => {
            "inspect"
        }
        "workflow.delegation.adopt" => "accept",
        "workflow.service" => "dispatch",
        "workflow.materials.import" => "import",
        "workflow.decision.request" => "request_decision",
        "workflow.segment.dispatch" => "segment",
        "workflow.controller.wait" | "workflow.controller.notify" => "inspect",
        _ => method.rsplit('.').next().unwrap_or(""),
    }
}

pub(crate) fn binding<'a>(s: &'a ProjectState, sid: &str) -> Option<&'a ConfigurationRecord> {
    s.governance
        .iter()
        .find(|r| r.r#type == "controller_session" && r.definition_id == sid)
}
pub(crate) fn authorized_send(s: &ProjectState, c: &Command) -> bool {
    let Some(target) = c.target.as_deref() else {
        return false;
    };
    let Some(binding) = binding(s, target) else {
        return false;
    };
    let Ok(row) = s.configuration(binding.data["controller_id"].as_str().unwrap_or("")) else {
        return false;
    };
    row.r#type == "workflow_controller"
        && row.data["status"] == "active"
        && row.data["session_id"] == target
        && row.data["epoch"] == binding.data["epoch"]
        && c.payload["controller_epoch"] == row.data["epoch"]
        && s.governance.iter().any(|r| {
            r.r#type == "workflow_intent"
                && r.definition_id == row.id
                && r.data["method"] == "conversation.send"
                && r.data["command"] == json!(c)
        })
}

#[cfg(test)]
fn controller_platform_wait_ms(state: &ProjectState, turn: &str, start: u64, end: u64) -> u64 {
    let mut intervals: Vec<_> = state
        .governance
        .iter()
        .filter(|row| row.r#type == "controller_tool_call" && row.data["turn_id"] == turn)
        .map(|call| {
            let reply = state
                .governance
                .iter()
                .find(|row| row.r#type == "controller_tool_reply" && row.definition_id == call.id);
            (
                call.created_at.max(start).min(end),
                reply.map_or(end, |row| row.created_at).max(start).min(end),
            )
        })
        .filter(|(a, b)| a < b)
        .collect();
    intervals.sort_unstable();
    let (mut total, mut last) = (0u64, start);
    for (a, b) in intervals {
        total = total.saturating_add(b.saturating_sub(a.max(last)));
        last = last.max(b);
    }
    total
}

#[cfg(test)]
mod reply_tests {
    use super::*;
    use crate::governance::record;

    #[test]
    fn platform_wait_counts_overlaps_once_and_clamps_to_the_turn() {
        let mut state = ProjectState::default();
        for (id, start, finish) in [("a", 10, Some(50)), ("b", 40, Some(70)), ("c", 80, None)] {
            let mut call = record(
                "controller_tool_call",
                "manager".into(),
                Scope::global(),
                id.into(),
                1,
                None,
                json!({"turn_id":"turn"}),
                false,
            );
            call.id = id.into();
            call.created_at = start;
            state.governance.push(call);
            if let Some(finish) = finish {
                let mut reply = record(
                    "controller_tool_reply",
                    id.into(),
                    Scope::global(),
                    "reply".into(),
                    1,
                    None,
                    json!({}),
                    true,
                );
                reply.created_at = finish;
                state.governance.push(reply);
            }
        }
        assert_eq!(controller_platform_wait_ms(&state, "turn", 20, 100), 70);
        assert_eq!(controller_platform_wait_ms(&state, "turn", 50, 60), 10);
        assert_eq!(controller_platform_wait_ms(&state, "another", 20, 100), 0);
    }

    #[test]
    fn step_receipts_keep_control_identity_without_repeating_frozen_inputs() {
        let original = json!({"id":"root","revision":4,"plan_revision_id":"plan","control_version":7,"step_revision":3,"execution":{"id":"execution","step":"implementation","status":"running","input_digest":"exact-input","outputs":{"result":"exact-output"},"round":2,"inputs":{"task":"x".repeat(400_000)},"runtime_context":{"instructions":"y".repeat(400_000)}}});
        let projected =
            native_reply_value("workflow.step.dispatch", "original-call", original.clone());
        assert!(serde_json::to_vec(&projected).unwrap().len() < 4096);
        for field in [
            "id",
            "revision",
            "plan_revision_id",
            "control_version",
            "step_revision",
        ] {
            assert_eq!(projected[field], original[field]);
        }
        for field in ["id", "step", "status", "input_digest", "outputs", "round"] {
            assert_eq!(projected["execution"][field], original["execution"][field]);
        }
        assert!(projected["execution"].get("inputs").is_none());
        assert_eq!(projected["execution"]["inputs_omitted"], true);
        assert_eq!(projected["receipt_ref"], "original-call");
        assert_eq!(
            original["execution"]["inputs"]["task"]
                .as_str()
                .unwrap()
                .len(),
            400_000
        );
    }

    #[test]
    fn large_inspection_retains_real_gate_conditions_in_the_native_reply() {
        let result = json!({"steps":[{"step":"review","human_satisfied":true}],"contract":"x".repeat(160 * 1024)});
        assert_eq!(
            native_reply_value("workflow.inspect", "source", result.clone()),
            result
        );
        // No size limit: a large mutation reply is also returned as is.
        let mutation = native_reply_value("workflow.change.apply", "source", result.clone());
        assert_eq!(mutation, result);
    }
}
