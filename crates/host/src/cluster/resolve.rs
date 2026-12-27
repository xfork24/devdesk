//! An administrator ends or resumes a request that does not go on by itself. The core says what
//! is allowed; the decision and its reason stay with the request.
use super::*;
use kernel::handling::{self, Move};

/// Ends a request that may still have work outside: its transactions are settled first.
pub(super) fn cancel(c: &Cluster, t: &mut Tx, r: &mut Value, actor: &str) -> Outcome<()> {
    checked(!material::uncertain(t, r)?, "ocr_needs_reconciliation")?;
    if terminal(r) || r["status"] == "cancelling" {
        return Ok(());
    }
    if c.cfg["transaction_only"] == true || r["has_transactions"] == true {
        let mut shared = t.get("meta", "transactions")?;
        transactions::cancel(&mut shared, r)?;
        t.put("meta", "transactions", &shared, None)?;
        return c.save(t, r, "request.cancelling", None);
    }
    kernel::begin_cancel(r, actor).map_err(|e| e.code)?;
    r["status"] = json!("cancelled");
    nested::cancel(r);
    r["interaction"] = Value::Null;
    c.save(t, r, "request.cancelled", None)
}

pub(super) fn apply(c: &Cluster, t: &mut Tx, r: &mut Value, actor: &str, p: &Value) -> Outcome<()> {
    checked(!r.is_null() && !terminal(r), "stale")?;
    checked(p["revision"] == r["revision"], "stale")?;
    let reason = p["reason"].as_str().unwrap_or_default();
    match p["action"].as_str().and_then(Move::parse) {
        Some(Move::Resume) => {
            handling::resume(r, actor, reason, t.now).map_err(|e| e.code)?;
            c.save(t, r, "request.resumed", Some(t.now))
        }
        Some(Move::Cancel) => {
            handling::note(r, Move::Cancel, actor, reason, t.now).map_err(|e| e.code)?;
            cancel(c, t, r, actor)
        }
        _ => Err("invalid_action".into()),
    }
}
