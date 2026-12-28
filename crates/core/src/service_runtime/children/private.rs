//! Children that live inside the row of their parent, so that one lease, one cancel and one
//! archive cover them all. The first one that is called alone is in `child`, as in rows of older
//! versions. Every other one is in `children`, and `join` says which of them the parent waits for.
use super::*;
use decision::Action;
use devdesk_domain::Error;

/// What a child may ask for. It has nothing outside its parent: it computes, waits, asks a
/// person through its parent and calls other private services.
pub fn may(effect: &Value) -> bool {
    matches!(
        effect.as_str(),
        Some(
            "interaction"
                | "complete"
                | "fail"
                | "continue"
                | "wait"
                | "call"
                | "observe"
                | "forward"
                | "adopt"
                | "cancel_call"
        )
    )
}

/// From a request down to one of the children below it.
pub type Path = Vec<usize>;

/// Slot 0 is `child`.
pub fn at(r: &Value, slot: usize) -> &Value {
    match slot.checked_sub(1) {
        None => &r["child"],
        Some(n) => &r["children"][n],
    }
}

pub fn at_mut(r: &mut Value, slot: usize) -> Option<&mut Value> {
    match slot.checked_sub(1) {
        None => r.get_mut("child"),
        Some(n) => r.get_mut("children")?.get_mut(n),
    }
    .filter(|child| child.is_object())
}

pub fn slots(r: &Value) -> impl Iterator<Item = (usize, &Value)> {
    (0..=r["children"].as_array().map_or(0, Vec::len))
        .map(|slot| (slot, at(r, slot)))
        .filter(|(_, child)| child.is_object())
}

/// The child under exactly this key and number.
pub fn named(r: &Value, call: &Value) -> Option<usize> {
    slots(r)
        .find(|(_, c)| {
            c["call_key"] == call["call_key"] && c["call_revision"] == call["call_revision"]
        })
        .map(|(slot, _)| slot)
}

/// The last child under this key, and whether it has ended.
pub fn latest<'a>(r: &'a Value, key: &Value) -> Option<(&'a Value, bool)> {
    slots(r)
        .map(|(_, child)| child)
        .filter(|child| child["call_key"] == *key)
        .max_by_key(|child| child["call_revision"].as_u64())
        .map(|child| (child, ended(&child["status"])))
}

/// Keeps a new child and returns its slot.
pub fn add(r: &mut Value, child: Value, alone: bool) -> Result<usize> {
    if alone && r["child"].is_null() {
        r["child"] = child;
        return Ok(0);
    }
    if r["children"].is_null() {
        r["children"] = json!([]);
    }
    let children = r["children"].as_array_mut().ok_or_else(invalid)?;
    children.push(child);
    Ok(children.len())
}

fn runs(child: &Value) -> bool {
    child["status"] == "running"
}

/// The request waits for children below it and takes no step of its own.
pub fn active(r: &Value) -> bool {
    runs(&r["child"]) || r["join"].is_object()
}

fn joined(r: &Value) -> impl Iterator<Item = usize> {
    let calls = r["join"]["calls"].as_array().into_iter().flatten();
    calls.filter_map(|call| named(r, call))
}

/// What can go on below a request that waits.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Due {
    pub now: Vec<Path>,
    /// When the next one is due, if none is now.
    pub at: Option<u64>,
}

pub fn due(r: &Value, now: u64) -> Due {
    let mut due = Due::default();
    walk(r, now, &mut Path::new(), &mut due);
    due
}

fn walk(r: &Value, now: u64, path: &mut Path, due: &mut Due) {
    let waits_for: Vec<_> = if runs(&r["child"]) {
        vec![0]
    } else {
        joined(r).filter(|slot| runs(at(r, *slot))).collect()
    };
    for slot in waits_for {
        let child = at(r, slot);
        path.push(slot);
        match child["wake_at"].as_u64().filter(|at| *at > now) {
            _ if active(child) => walk(child, now, path, due),
            Some(at) => due.at = Some(due.at.map_or(at, |first| first.min(at))),
            None => due.now.push(path.clone()),
        }
        path.pop();
    }
}

/// What a parent learns about a child without taking its result.
pub fn seen(child: &Value) -> Value {
    let mut view = json!({"status":child["status"],"call_key":child["call_key"],
        "call_revision":child["call_revision"],"interaction":child["interaction"]});
    reason(&mut view, &child["error"]);
    view
}

/// Gives the parent its receipt once what it waits for has happened. `slot`: the child that
/// changed.
pub fn resume(r: &mut Value, slot: usize) {
    if r["join"].is_null() {
        if slot == 0 && !runs(&r["child"]) {
            r["receipt"] = seen(&r["child"]);
        }
        return;
    }
    let children: Vec<_> = joined(r).map(|slot| at(r, slot)).collect();
    let statuses: Vec<_> = children.iter().map(|c| c["status"].clone()).collect();
    if !satisfied(&r["join"], &statuses) {
        return;
    }
    let mut views: Vec<_> = children.into_iter().map(seen).collect();
    r["receipt"] = if r["join"]["alone"] == true && views.len() == 1 {
        views.remove(0)
    } else {
        json!({"calls":views.iter().map(listed).collect::<Vec<_>>()})
    };
    r["join"] = Value::Null;
}

/// Keeps the error of a child with the child, for its parent to deal with. `false`: it is the
/// error of the whole request. A child that an older version started alone is not `told`.
pub fn absorb(child: &mut Value, error: &Error, now: u64) -> bool {
    if child["told"] != true || error.code.is_empty() {
        return false;
    }
    let verdict = decision::decide(child, error, now);
    match verdict.action {
        Action::Defer if verdict.event != "storage.retry" => {
            decision::record_failure(child, error, now, false);
            child["wake_at"] = json!(verdict.wake_at);
            true
        }
        Action::Close => {
            decision::record_failure(child, error, now, false);
            transition::stop_private(child);
            true
        }
        _ => false,
    }
}

/// Why a child that is going to be tried again did not go on.
pub fn held_up(r: &Value) -> Option<&Value> {
    slots(r)
        .filter(|(_, child)| runs(child))
        .find_map(|(_, child)| match &child["last_step_error"] {
            Value::Null => held_up(child),
            detail => Some(detail),
        })
}

/// Whether the request may complete.
pub fn settled(r: &Value) -> bool {
    let calls: Vec<_> = slots(r)
        .map(|(_, child)| (child, ended(&child["status"])))
        .collect();
    concluded(&calls)
}
