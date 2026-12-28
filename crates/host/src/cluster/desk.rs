//! What the people who approve and operate read before they act. Nothing here writes: an offer
//! is made by asking the very function that will carry the action out, on a copy.
use super::*;
use devdesk_adapters::service_cluster::{Asked, Position, Search};
use devdesk_core::service_transactions as tx;
mod approvals;
mod requests;
mod review;

pub(super) const METHODS: [&str; 3] = ["service.approvals", "service.requests", "service.review"];

pub(super) fn handle(c: &Cluster, a: &Value, method: &str, p: &Value) -> Outcome<Value> {
    c.viewed(a, |t| {
        let mut found = match method {
            "service.approvals" => approvals::list(c, t, a, p),
            "service.requests" => requests::list(c, t, a, p),
            _ => review::show(c, t, a, p),
        }?;
        found["actor"] = json!({"principal":a["principal"],"role":a["role"],
            "expires_at":a["expires_at"]});
        found["feed_cursor"] = json!(t.feed_position()?);
        found["at"] = json!(t.now);
        Ok(found)
    })
}

/// How many entries a caller wants on one page.
pub(super) fn size(p: &Value) -> Outcome<usize> {
    match &p["limit"] {
        Value::Null => Ok(50),
        n => n
            .as_u64()
            .filter(|n| (1..=100).contains(n))
            .map(|n| n as usize)
            .ok_or_else(|| "invalid_limit".into()),
    }
}

/// The last request a page has looked at, as `accepted_at.request_id`.
fn position(p: &Value) -> Outcome<Option<(i64, String)>> {
    let Some(cursor) = p.get("cursor").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    cursor
        .as_str()
        .and_then(|s| s.split_once('.'))
        .and_then(|(at, id)| Some((at.parse().ok()?, id.to_owned())))
        .map(Some)
        .ok_or_else(|| "invalid_cursor".into())
}

fn after(r: &Value) -> Option<(i64, String)> {
    Some((r["created_at"].as_i64()?, r["id"].as_str()?.to_owned()))
}

fn borrowed(position: &Option<(i64, String)>) -> Position<'_> {
    position.as_ref().map(|(at, id)| (*at, id.as_str()))
}

fn cursor(position: &Option<(i64, String)>) -> Value {
    json!(position.as_ref().map(|(at, id)| format!("{at}.{id}")))
}

/// Tells a refusal, which is an answer here, from a question that could not be asked.
fn verdict<T>(asked: Outcome<T>) -> Outcome<Result<T, String>> {
    match asked {
        Err(code)
            if matches!(
                code.as_str(),
                "too_narrow" | "runtime_storage" | "authority_closed" | "transaction_rolled_back"
            ) =>
        {
            Err(code)
        }
        answered => Ok(answered),
    }
}

/// Whether this deployment takes commands on business transactions.
fn transactional(c: &Cluster) -> bool {
    c.cfg["transaction_only"] == true || c.cfg["transaction_targets"].is_object()
}
