//! The public cases of a candidate check, and when their result is good enough
//! for a receipt. The delegating side's build asks for the evidence the signed
//! contract needs, so the check here asks for the same list by the same
//! function: a gap comes back to whoever can end it, before the delivery leaves.
use super::*;
use crate::domains::release::evidence::{self, Gap};

/// The parts of a trial that need a runner.
pub(in crate::domains) struct Local<'a> {
    /// Runs the stored cases and returns the runner's raw reply.
    pub run: &'a dyn Fn() -> Result<Value>,
    /// What a trial does not prove of the signed contract.
    pub gaps: &'a dyn Fn(&Value) -> Vec<Gap>,
}

/// Public cases that passed with all the evidence the contract needs.
#[derive(Debug)]
pub(in crate::domains) struct Tried {
    pub result: Value,
    pub verdict: Value,
    /// The cases ran here, so their result has to be kept.
    pub ran: bool,
}

/// `kept` is the result an earlier check of the same content left. One that
/// lacks evidence (a Host that did not ask for it wrote it) is not used.
pub(in crate::domains) fn settle(kept: Option<Value>, local: &Local) -> Result<Tried> {
    let complete = |result: &Value| (local.gaps)(&result["trial"]).is_empty();
    if let Some(result) = kept.filter(complete) {
        let verdict = acceptance::tests_verdict(&json!({"ok":true,"result":result}))?;
        return Ok(Tried {
            result,
            verdict,
            ran: false,
        });
    }
    // A runner that did not answer says nothing about the package.
    let reply = (local.run)().map_err(|e| e.technical_not_applied())?;
    let verdict = acceptance::tests_verdict(&reply)?;
    let result = reply["result"].clone();
    evidence::require_checkpoint(&(local.gaps)(&result["trial"]))?;
    Ok(Tried {
        result,
        verdict,
        ran: true,
    })
}

/// The signed definition as far as this side holds it: the contract and the
/// public cases. The hold-out cases stay with the delegating side.
pub(in crate::domains) fn signed(ticket: &Value, criteria: &Value) -> Value {
    json!({"contract":ticket["source_basis"]["contract"],"verification":criteria["verification"]})
}
