//! A delegated workflow that waits for its model provider makes no progress it could be
//! blamed for. Its ticket says so, and the ticket's deadline stands still meanwhile.
use super::{NAMESPACE, get, update};
use crate::{Engine, ExtensionRecord, now, provider_wait_view};
use devdesk_domain::{ProviderWait, Result, err};
use serde_json::{Value, json};

/// The wait that ends last among everything the receiving root depends on, including
/// the planning before the root exists and the root's own delegations.
fn receiving_wait(target: &Engine, root: Option<&str>, owner: Option<&str>) -> Result<Value> {
    let mut waits: Vec<Value> = Vec::new();
    let view = |wait: &ProviderWait| provider_wait_view(wait);
    if let Some(root) = root {
        waits.extend(
            target
                .provider_waits(root)?
                .iter()
                .map(|entry| view(&entry.wait)),
        );
        if let Some(gate) = get(target, &format!("root:{root}"))? {
            for id in gate.value["pending"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if let Some(ticket) = get(target, &format!("out:{id}"))?
                    && ticket.value["provider_wait"].is_object()
                {
                    waits.push(ticket.value["provider_wait"].clone());
                }
            }
        }
    }
    if waits.is_empty()
        && let Some(owner) = owner
        && let Some(wait) = target.planning_provider_wait(owner)?
    {
        waits.push(view(&wait));
    }
    Ok(waits
        .into_iter()
        .max_by_key(|wait| wait["wake_at"].as_u64())
        .unwrap_or_default())
}

/// Mirrors the receiver's provider wait onto the sender's ticket `out` and moves the
/// deadline on both sides. Call it before comparing the deadline with the clock.
pub fn hold_for_provider(
    source: &Engine,
    target: &Engine,
    out: &ExtensionRecord,
) -> Result<ExtensionRecord> {
    let ticket = &out.value;
    let status = ticket["status"].as_str().unwrap_or_default();
    if !matches!(
        status,
        "starting" | "running" | "answer_pending" | "waiting_input" | "blocked"
    ) {
        return Ok(out.clone());
    }
    let id = ticket["id"]
        .as_str()
        .ok_or_else(|| err("storage", "委托缺少编号"))?;
    let Some(local) = get(target, &format!("in:{id}"))? else {
        return Ok(out.clone());
    };
    let named = |key: &str| {
        ticket[key]
            .as_str()
            .or_else(|| local.value[key].as_str())
            .map(str::to_owned)
    };
    let owner = named("target_owner");
    let mut wait = receiving_wait(target, named("target_root").as_deref(), owner.as_deref())?;
    let held = &ticket["provider_wait"];
    let deadline = if wait.is_object() {
        let wake_at = wait["wake_at"].as_u64().unwrap_or_default();
        let remaining = match held["remaining_ms"].as_u64() {
            Some(remaining) => Some(remaining),
            // Nothing to stop: the ticket states no deadline.
            None if ticket["deadline"].is_null() => None,
            None => {
                let since = wait["since"].as_u64().unwrap_or_default();
                let deadline = ticket["deadline"].as_u64().unwrap_or_default();
                if deadline <= since {
                    // It was already overdue before the provider refused anything.
                    return Ok(out.clone());
                }
                Some(deadline - since)
            }
        };
        wait["remaining_ms"] = json!(remaining);
        if &wait == held {
            return Ok(out.clone());
        }
        remaining.map(|remaining| wake_at.saturating_add(remaining))
    } else if held.is_object() {
        let remaining = held["remaining_ms"].as_u64();
        remaining.map(|remaining| now().saturating_add(remaining))
    } else {
        return Ok(out.clone());
    };
    move_receiver_deadline(target, ticket, deadline)?;
    update(
        source,
        out,
        status,
        json!({"provider_wait":wait,"deadline":deadline}),
    )
}

/// Gives the receiver's copies of a ticket the same deadline, or none.
pub(super) fn move_receiver_deadline(
    target: &Engine,
    ticket: &Value,
    deadline: Option<u64>,
) -> Result<()> {
    let id = ticket["id"].as_str().unwrap_or_default();
    let Some(local) = get(target, &format!("in:{id}"))? else {
        return Ok(());
    };
    let status = local.value["status"].as_str().unwrap_or_default();
    if !matches!(status, "accepted" | "cancelled" | "rejected") {
        update(target, &local, status, json!({"deadline":deadline}))?;
    }
    let owner = ticket["target_owner"]
        .as_str()
        .or_else(|| local.value["target_owner"].as_str());
    if let Some(owner) = owner
        && let Some(parent) = get(target, &format!("parent:{owner}"))?
        && parent.value["id"] == id
    {
        let mut next = parent.value.clone();
        next["deadline"] = json!(deadline);
        target
            .store
            .extension_state_put(NAMESPACE, &parent.key, Some(parent.revision), &next)?;
    }
    Ok(())
}
