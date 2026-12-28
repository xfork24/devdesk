//! Wrong rules that a test switches on, to prove that the table of expectations of
//! `runtime_parity.py` finds what a comparison of the two hosts cannot see: both use this kernel.
//! Only a debug build with the feature `planted-rules` has them.
use super::*;
use decision::Status;
use std::sync::OnceLock;

#[cfg(not(debug_assertions))]
compile_error!("the feature planted-rules must not be part of a released Host");

/// A cancelled request ends as failed.
const STATE: &str = "state";
/// A refused step names another reason.
const REASON: &str = "reason";
/// The step after a first write of state is lost, so the handler writes once more.
const WRITE: &str = "write";

static CHOSEN: OnceLock<String> = OnceLock::new();

/// Called once, when the process starts. Without a choice every rule is the right one.
pub fn choose(rule: &str) -> Result<()> {
    require([STATE, REASON, WRITE].contains(&rule), "没有这条植入规则")?;
    CHOSEN.set(rule.into()).map_err(|_| invalid())
}

fn on(rule: &str) -> bool {
    CHOSEN.get().is_some_and(|chosen| chosen == rule)
}

pub(super) fn other_state(status: Status) -> Status {
    if on(STATE) && status == Status::Cancelled {
        Status::Failed
    } else {
        status
    }
}

pub(super) fn other_reason(r: &mut Value) {
    if on(REASON) && r["error"].is_object() {
        r["error"]["code"] = json!("internal");
    }
}

pub(super) fn write_again(before: &Value, r: &mut Value, effect: &Value) {
    if on(WRITE) && effect["expected_revision"] == 0 {
        r["state"] = before["state"].clone();
    }
}
