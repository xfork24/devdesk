//! Carries out what the core decided about a step that did not go through.
use super::*;
use kernel::decision::{Action, record_failure};
use kernel::failure::{Class, class, coded, describe};

/// Waiting for a new authorization is not a failing step: it never counts towards stopping the
/// work the request started.
fn awaits_binding(tx: &Tx<'_>, r: &mut Value, id: &str, e: &Error) -> Result<()> {
    let until = now() + 30_000;
    r["pending"] = json!("binding_stale");
    r["wake_at"] = json!(until);
    tx.save(
        r,
        "message",
        json!({"pending":"binding_stale","message":e.message}),
    )?;
    tx.defer(id, until)
}

/// An external operation whose receipt is missing outweighs the error that hid it. An error of
/// the first group says that nothing was sent, or already asks for a decision.
fn effective(port: &Local<'_>, r: &Value, e: &Error) -> Result<Error> {
    let certain = matches!(
        class(e),
        Class::Store | Class::Busy | Class::Unsettled | Class::Unauthorized
    );
    if !certain && port.uncertain(r)? {
        return Ok(coded("receipt_unknown").with_context("cause", json!({"code":e.code})));
    }
    Ok(e.clone())
}

pub(super) fn settle(port: &Local<'_>, db: &mut Ledger, r: &Value, e: &Error) -> Result<()> {
    let id = text(r, "id")?;
    let quiet = matches!(class(e), Class::Store | Class::Busy);
    if !quiet {
        eprintln!("service {id} step {}: {} {}", r["step"], e.code, e.message);
        port.report_handover(r, e)?;
    }
    // Only the disposable trial Host tells it, as with trial_materials.
    let trial = std::env::var_os("DEVDESK_ISOLATED_TRIAL").is_some();
    db.write(|tx| {
        let mut current = tx.load(id)?;
        if current["status"] != "running" || (quiet && current["step"] != r["step"]) {
            return Ok(());
        }
        if e.code == registry::BINDING_STALE {
            return awaits_binding(tx, &mut current, id, e);
        }
        let e = &effective(port, &current, e)?;
        let verdict = record_failure(&mut current, e, now(), trial);
        let mut detail = describe(e, &r["step"], trial);
        if trial && r["receipt"].is_object() && e.code == "domain_handler_rejected" {
            detail["receipt_outline"] = receipt_outline(&r["receipt"], 6);
        }
        match verdict.action {
            Action::Defer => {
                let until = verdict.wake_at.ok_or_else(invalid)?;
                current["last_step_error"] = detail.clone();
                if !class(e).retried() {
                    // A change in the work it waits for may resolve this sooner.
                    current["wake_at"] = json!(until);
                }
                tx.save(&mut current, "message", detail)?;
                tx.defer(id, until)
            }
            Action::Compensate => {
                current["error"] = detail.clone();
                calls::cancel(tx, &mut current, "host", &detail)
            }
            _ => {
                current["error"] = detail.clone();
                let event = if verdict.event == "request.blocked" {
                    current["status"] = json!("blocked");
                    current["pending"] = json!(verdict.reason);
                    "message"
                } else {
                    current["status"] = json!("failed");
                    "request.failed"
                };
                tx.save(&mut current, event, detail)
            }
        }
    })
}

/// The step went through again: its earlier errors are resolved.
pub(super) fn resolved(db: &mut Ledger, r: &Value) -> Result<()> {
    if r["last_step_error"].is_null() && r["pending"] != "binding_stale" {
        return Ok(());
    }
    db.write(|tx| {
        let mut current = tx.load(text(r, "id")?)?;
        kernel::failure::resolved(&mut current);
        if current["pending"] == "binding_stale" {
            current["pending"] = Value::Null;
        }
        tx.save(&mut current, "message", json!({"step_errors":"resolved"}))
    })
}
