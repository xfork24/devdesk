//! Carries out what the core decided about a step that did not go through.
use super::*;
use kernel::decision::{Action, record_failure};
use kernel::failure::{Class, class, weigh};
use kernel::{events::recorded, transition};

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
        if e.code == transition::BINDING_STALE {
            let verdict = transition::awaits_binding(&mut current, now());
            let detail = json!({"pending":current["pending"],"message":e.message});
            tx.save(&mut current, recorded(&verdict.event), detail)?;
            return tx.defer(id, verdict.wake_at.ok_or_else(invalid)?);
        }
        let e = &weigh(e, || port.uncertain(&current))?;
        if !quiet {
            // Whether its children have ended decides what the error means.
            calls::project(tx, &mut current)?;
        }
        let verdict = record_failure(&mut current, e, now(), trial);
        let deferred = verdict.action == Action::Defer;
        let told = if deferred { "last_step_error" } else { "error" };
        if trial && r["receipt"].is_object() && e.code == "domain_handler_rejected" {
            current[told]["receipt_outline"] = receipt_outline(&r["receipt"], 6);
        }
        let detail = current[told].clone();
        match verdict.action {
            Action::Defer => {
                let until = verdict.wake_at.ok_or_else(invalid)?;
                if !class(e).retried() {
                    // A change in the work it waits for may resolve this sooner.
                    current["wake_at"] = json!(until);
                }
                tx.save(&mut current, recorded(&verdict.event), detail)?;
                tx.defer(id, until)
            }
            Action::Compensate => {
                calls::wind_down(tx, &mut current, transition::HOST, &Value::Null, &detail)
            }
            _ => tx.save(&mut current, recorded(&verdict.event), detail),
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
