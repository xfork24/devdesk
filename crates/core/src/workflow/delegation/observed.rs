//! A wait must compare against what the manager was actually told. If the
//! ledger changes after inspection but before registration, storing the new
//! state as already seen would lose the only cancellation or completion wakeup.
use super::{Result, Value, wait_state};
use crate::{
    platform_facts::{one, restored},
    workflow_commits::WorkflowCommit,
    workflow_resources::version,
};
use serde_json::json;

fn observed_state(watch: &Value, receipt: &Value) -> Value {
    let seen = &receipt["structured_content"];
    if receipt["success"] != true || !seen["status"].is_string() {
        return watch.clone();
    }
    let mut state = wait_state(seen);
    state["id"] = watch["id"].clone();
    state["service"] = watch["service"].clone();
    state["execution"] = watch["execution"].clone();
    state
}

pub(crate) fn observed_watches(
    commit: &mut WorkflowCommit<'_>,
    controller: &str,
    turn: &str,
    mut watches: Vec<Value>,
) -> Result<Vec<Value>> {
    let store = commit.engine.store.as_ref();
    let page = one(
        store,
        "controller_delegation_reads",
        &json!([controller, turn]).to_string(),
    )?;
    commit.witness([version(&page)])?;
    // A fast service can finish or ask a question between the original call
    // and the first registration. Only an actual delivered read acknowledges
    // that state. A new actionable state must still wake the manager.
    for watch in &mut watches {
        if watch["service"].is_string()
            && matches!(
                watch["status"].as_str(),
                Some("waiting_input" | "reported" | "blocked" | "failed")
            )
        {
            watch["status"] = json!("unseen");
        }
    }
    for item in page
        .value
        .as_ref()
        .and_then(|p| p["items"].as_array())
        .into_iter()
        .flatten()
    {
        let Some(watch) = watches.iter_mut().find(|w| w["id"] == item["id"]) else {
            continue;
        };
        let row = one(store, "governance", &crate::text(item, "reply")?)?;
        commit.witness([version(&row)])?;
        let reply = restored(commit.engine, &row)?;
        *watch = observed_state(watch, &reply.data["receipt"]);
    }
    Ok(watches)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_between_inspection_and_wait_wakes_without_a_deadline() {
        let current = wait_state(&json!({"id":"ticket", "execution":"work", "status":"cancelled"}));
        let receipt = json!({"success":true,"structured_content":{"status":"cancelling"}});
        let previous = observed_state(&current, &receipt);
        assert_eq!(previous["id"], "ticket");
        assert_eq!(previous["execution"], "work");
        assert_eq!(previous["status"], "cancelling");
        assert_ne!(previous, current);
        let read_again = json!({"success":true,"structured_content":{"status":"cancelled"}});
        assert_eq!(observed_state(&current, &read_again), current);
    }

    #[test]
    fn detect_new_question_and_report_but_ignore_routine_progress() {
        for (new, old, changed) in [
            (
                json!({"status":"running"}),
                json!({"status":"admitted"}),
                false,
            ),
            (
                json!({"status":"waiting_input","question":{"id":"b"}}),
                json!({"status":"waiting_input","question":{"id":"a"}}),
                true,
            ),
            (
                json!({"status":"reported","report_digest":"b"}),
                json!({"status":"reported","report_digest":"a"}),
                true,
            ),
        ] {
            let watch = wait_state(&new);
            let receipt = json!({"success":true,"structured_content":old});
            assert_eq!(observed_state(&watch, &receipt) != watch, changed);
            assert_eq!(observed_state(&watch, &json!({"success":false})), watch);
        }
    }
}
