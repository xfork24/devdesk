//! A refund after the sale is over is a request of its own, with its own approval. It names the
//! target's entry and shares that entry's balance with everything already paid back.
use super::*;

/// The entry the input names, once the request it belongs to has ended.
pub(super) fn origin(
    t: &mut Tx,
    r: &Value,
    ledger: &Value,
    rule: &binding::TransactionDeclaration,
    route: &Value,
    pointer: &str,
) -> Outcome<Value> {
    let receipt = r["input"]
        .pointer(pointer)
        .and_then(Value::as_str)
        .ok_or("invalid_original")?;
    let mut found = tx::saga::refund_origin(ledger, &rule.target, receipt).map_err(|e| e.code)?;
    let sale = t.peek("request", text(&found, "request")?)?;
    // An open request may still undo its entry itself.
    checked(terminal(&sale), "original_unsettled")?;
    let meta = &sale["saga_ops"][text(&found, "key")?];
    checked(meta["action"] == "charge", "original_not_refundable")?;
    same_target(meta, route)?;
    let until = meta["reversible_until"]
        .as_u64()
        .ok_or("invalid_deadline")?;
    checked(t.now < until, "refund_window_closed")?;
    found["subject"] = meta["subject"].clone();
    found["until"] = json!(until);
    Ok(found)
}
