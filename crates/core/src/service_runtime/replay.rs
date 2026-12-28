//! Decides a recorded history once more, event by event, with the rules of this build, and
//! compares what comes out with what was recorded. Nothing outside is asked: what a handler, a
//! target, the ledger or a person answered stands in the record.
use super::*;
use decision::{Action, FORMAT, SEMANTICS, STEP, Verdict};
use devdesk_domain::Error;
use transition::{GIVEN_UP, LEASE_LOST, Open, WITHDRAWN};
mod rules;
use rules::*;

/// What comes out for one event.
#[derive(Debug, PartialEq)]
pub enum Found {
    /// Decided again: the same verdict, state and event.
    Same,
    /// Reports what came from outside, or who works on it. Only its state could be checked.
    Told,
    /// The record does not have this field, so the event cannot be decided again.
    Lacks(&'static str),
    Differs {
        field: String,
        now: Value,
        recorded: Value,
    },
}

fn differs(field: &str, now: &Value, recorded: &Value) -> Found {
    Found::Differs {
        field: field.into(),
        now: now.clone(),
        recorded: recorded.clone(),
    }
}

fn missing(message: &str) -> Error {
    err("missing_fact", message)
}

fn kind(event: &Value) -> &str {
    event["type"].as_str().unwrap_or_default()
}

fn ended(r: &Value) -> bool {
    matches!(
        r["status"].as_str(),
        Some("completed" | "failed" | "cancelled")
    )
}

/// A checkpoint of another interpreter is not decided by this one.
fn compatible(r: &Value) -> Result<()> {
    let cp = &r["continuation"];
    if cp.is_object() && (cp["version"] != FORMAT || cp["interpreter"] != SEMANTICS) {
        return Err(err("incompatible_checkpoint", "解释器语义不符"));
    }
    if r["child"].is_object() {
        compatible(&r["child"])?;
    }
    Ok(())
}

/// The events belong to one request and follow each other, and each says the same as its
/// checkpoint.
fn consistent(before: &Value, event: &Value) -> Result<()> {
    let after = &event["checkpoint"];
    let next = before["revision"].as_u64().map(|n| n + 1);
    if !after["id"].is_string()
        || event["revision"] != after["revision"]
        || event["status"] != after["status"]
        || event["step"] != after["step"]
        || (!before.is_null()
            && (before["id"] != after["id"] || next != event["revision"].as_u64()))
    {
        return Err(missing("历史不连续，或事件与检查点不一致"));
    }
    compatible(after)
}

/// The outcome of a history: `equal`, `not_comparable` or `different`, and what every event
/// came to.
pub fn history(events: &[Value]) -> Result<Value> {
    let first = events.first().ok_or_else(|| missing("没有可回放的事件"))?;
    let (mut before, mut steps) = (&Value::Null, Vec::new());
    let (mut decided, mut told, mut result) = (0, 0, "equal");
    for event in events {
        consistent(before, event)?;
        let mut row = json!({"revision":event["revision"],"event":event["type"],
            "status":event["status"],"step":event["step"]});
        match again(before, event)? {
            Found::Same => {
                decided += 1;
                row["found"] = json!("same");
            }
            Found::Told => {
                told += 1;
                row["found"] = json!("told");
            }
            Found::Lacks(field) => {
                if result == "equal" {
                    result = "not_comparable";
                }
                row["found"] = json!("not_comparable");
                row["missing"] = json!(field);
            }
            Found::Differs {
                field,
                now,
                recorded,
            } => {
                result = "different";
                row["found"] = json!("different");
                row["field"] = json!(field);
                row["now"] = now;
                row["recorded"] = recorded;
            }
        }
        steps.push(row);
        before = &event["checkpoint"];
    }
    Ok(
        json!({"request_id":first["checkpoint"]["id"],"result":result,"events":events.len(),
        "decided":decided,"told":told,"steps":steps}),
    )
}

/// Which rule made this event is seen from what it changed.
fn again(before: &Value, event: &Value) -> Result<Found> {
    let after = &event["checkpoint"];
    if before.is_null() {
        let whole = event["revision"] == 1 && kind(event) == "request.accepted";
        return Ok(if whole {
            equal(
                &json!({"status":"queued","step":0}),
                after,
                &["status", "step"],
            )
        } else {
            Found::Lacks("the events before this one")
        });
    }
    if let Some(field) = PINNED.iter().find(|key| before[**key] != after[**key]) {
        return Ok(differs(field, &before[*field], &after[*field]));
    }
    if after["continuation"] != before["continuation"] && kind(event) != "request.migrated" {
        return step(before, event);
    }
    if stepped(&before["child"], &after["child"]) {
        return child(before, event);
    }
    if after["decision"] != before["decision"] {
        return refused(before, event);
    }
    match kind(event) {
        "request.resumed" => resumed(before, event),
        "transaction.disputed" => {
            let mut row = before.clone();
            let entry = after["posting_conflict"].as_str().unwrap_or_default();
            let verdict = transition::disputed(&mut row, entry);
            Ok(compare(row, event, &verdict.event))
        }
        _ if ended(after) && !ended(before) => closed(before, event),
        _ if after["status"] == "cancelling" && before["status"] != "cancelling" => {
            stopped(before, event)
        }
        _ => Ok(outside(before, event)),
    }
}

fn stepped(before: &Value, after: &Value) -> bool {
    after["continuation"] != before["continuation"] || {
        after["child"].is_object() && stepped(&before["child"], &after["child"])
    }
}

/// The step that led from `row` to `after`, with what the ports answered then. `Err` inside: the
/// record lacks something, or the present rules refuse the step.
fn reduced(
    row: &mut Value,
    after: &Value,
    private: bool,
) -> Result<std::result::Result<Next, Found>> {
    decision::restore(after)?;
    let cp = &after["continuation"];
    let next = if row["intent"]["effect"].is_object() {
        row["intent"].clone()
    } else if cp["asked"].is_object() {
        json!({"state":after["state"],"effect":cp["asked"],"progress":after["progress"]})
    } else {
        return Ok(Err(Found::Lacks("continuation.asked")));
    };
    if hash(&next["effect"]) != cp["operation"]["effect"] {
        return Err(missing("记录的操作与检查点不符"));
    }
    let clock = cp["operation"]["at"].as_u64().ok_or_else(invalid)?;
    let receipt = if matches!(cp["kind"].as_str(), Some("file" | "material")) {
        after["receipt"].clone()
    } else {
        Value::Null
    };
    let scope = ExecutionScope::bind(row)?;
    let made = reduce(
        &scope,
        row,
        &next,
        Facts::of(receipt),
        clock,
        |row, op, effect| answered(row, after, op, effect, clock, private),
    );
    Ok(made.map_err(|error| differs("verdict", &json!(error.code), &cp["verdict"])))
}

/// Stands for the port of the host: the rules that the core has are applied, and for the rest the
/// recorded answer is taken.
fn answered(
    row: &mut Value,
    after: &Value,
    op: ServiceOperation,
    effect: &Value,
    clock: u64,
    private: bool,
) -> Result<Next> {
    use ServiceOperation as Op;
    if private {
        row["receipt"] = Value::Null;
    }
    match op {
        Op::Interaction => {
            let question = &after["continuation"]["generated"]["question"];
            let question = question.as_str().ok_or_else(|| missing("缺少问题编号"))?;
            let prior = if private { "step" } else { "revision" };
            let revision = row[prior].as_u64().unwrap_or(0) + 1;
            ask(row, effect, question, revision, clock);
            Ok(Next::Suspended(
                if private {
                    "child.question"
                } else {
                    "interaction.required"
                },
                None,
            ))
        }
        Op::Complete => {
            complete(row, effect)?;
            Ok(Next::Suspended(
                if private {
                    "child.completed"
                } else {
                    "request.completed"
                },
                None,
            ))
        }
        Op::Business => {
            row["receipt"] = after["receipt"].clone();
            Ok(Next::Progress)
        }
        _ => {
            for (key, value) in after.as_object().into_iter().flatten() {
                if !OWN.contains(&key.as_str()) && row[key] != *value {
                    row[key] = value.clone();
                }
            }
            Ok(Next::Suspended(ANSWERED, None))
        }
    }
}

fn step(before: &Value, event: &Value) -> Result<Found> {
    let after = &event["checkpoint"];
    let mut row = before.clone();
    let next = match reduced(&mut row, after, false)? {
        Ok(next) => next,
        Err(found) => return Ok(found),
    };
    let mut name = stands(&mut row, &next).to_owned();
    if name == ANSWERED {
        // The state comes from the port, so it has to be one that such an answer can lead to.
        if !ANSWERS.contains(&(kind(event), after["status"].as_str().unwrap_or_default())) {
            return Ok(differs("status", &Value::Null, &after["status"]));
        }
        name = kind(event).to_owned();
    }
    if after["barrier"].is_object() && before["barrier"].is_null() {
        row["wake_at"] = Value::Null;
        row["status"] = json!("waiting_signals");
        name = "signals.required".into();
    } else if after["receipt"]["signals"].is_array() && matches!(next, Next::Wake(_)) {
        row["wake_at"] = Value::Null;
        row["receipt"] = after["receipt"].clone();
        name = "signals.resolved".into();
    }
    row["lease_losses"] = json!(0);
    failure::resolved(&mut row);
    Ok(compare(row, event, &name))
}

/// A private child works inside its parent, which stays where it is.
fn child(before: &Value, event: &Value) -> Result<Found> {
    let after = &event["checkpoint"];
    let (mut old, mut new) = (&before["child"], &after["child"]);
    while old["continuation"] == new["continuation"] {
        (old, new) = (&old["child"], &new["child"]);
    }
    let mut row = old.clone();
    let next = match reduced(&mut row, new, true)? {
        Ok(next) => next,
        Err(found) => return Ok(found),
    };
    let (name, status) = match next {
        Next::Wake(_) => ("child.waiting", "queued"),
        Next::Progress | Next::File => ("child.progress", "running"),
        Next::Suspended(ANSWERED, _) => (kind(event), "running"),
        Next::Suspended(name, _) => (name, "running"),
    };
    let mut parent = json!({"status":status});
    for key in ["step", "state", "result"] {
        parent[key] = before[key].clone();
    }
    let found = [
        equal(&row, new, CHILD),
        checkpoints(&row, new),
        equal(&parent, after, &["status", "step", "state", "result"]),
        equal(&json!({"type":name}), event, &["type"]),
    ];
    Ok(first_of(found))
}

/// The error of a step, or of something that ended the request, with the verdict of its rule.
fn refused(before: &Value, event: &Value) -> Result<Found> {
    let after = &event["checkpoint"];
    let recorded = &after["decision"];
    let now = recorded["at"].as_u64().ok_or_else(invalid)?;
    let known: Verdict =
        serde_json::from_value(recorded["verdict"].clone()).map_err(|_| invalid())?;
    let mut row = before.clone();
    let error = told_error(after, &known.reason);
    let entry = recorded["entry"].as_str();
    let verdict = match entry {
        Some(LEASE_LOST) => {
            let Some(limit) = recorded["limit"].as_u64() else {
                return Ok(Found::Lacks("decision.limit"));
            };
            match transition::lease_lost(&mut row, limit, now) {
                Some(verdict) => verdict,
                None => return Ok(differs("verdict", &Value::Null, &recorded["verdict"])),
            }
        }
        Some(WITHDRAWN) => transition::withdrawn(&mut row, &known.reason, now),
        Some(GIVEN_UP) => transition::given_up(&mut row, &error, &known.event, now),
        Some(STEP) | None => decision::record_failure(&mut row, &error, now, false),
        Some(_) => return Ok(Found::Lacks("decision.entry")),
    };
    if verdict.action == Action::Defer {
        row["status"] = json!("queued");
    }
    let found = compare(row, event, &verdict.event);
    // An older record does not say which rule it asked.
    let unknown = entry.is_none() && matches!(found, Found::Differs { .. });
    Ok(if unknown {
        Found::Lacks("decision.entry")
    } else {
        found
    })
}

/// The recorded error, as far as a rule looks at it.
fn told_error(after: &Value, code: &str) -> Error {
    let told = [&after["error"], &after["last_step_error"]]
        .into_iter()
        .find(|detail| detail["code"] == code)
        .unwrap_or(&Value::Null);
    let mut error = err(code, told["message"].as_str().unwrap_or_default());
    if told["handler_code"].is_string() {
        let refused = json!({"handler_code":told["handler_code"]});
        error = error.with_context("domain handler", refused);
    }
    if !told["reason"].is_null() {
        error = error.with_context("admission", json!({"reason":told["reason"]}));
    }
    error
}

fn resumed(before: &Value, event: &Value) -> Result<Found> {
    let notes = &event["checkpoint"]["resolutions"];
    let note = notes.as_array().and_then(|all| all.last());
    let note = note.ok_or_else(|| missing("缺少恢复的决定"))?;
    let text = |key: &str| note[key].as_str().unwrap_or_default();
    let at = note["at"].as_u64().ok_or_else(invalid)?;
    let mut row = before.clone();
    match handling::resume(&mut row, text("by"), text("reason"), at) {
        Ok(()) => Ok(compare(row, event, "request.resumed")),
        Err(error) => Ok(differs("verdict", &json!(error.code), &json!("resume"))),
    }
}

/// Somebody wants the request to stop, or its business can no longer be carried out.
fn stopped(before: &Value, event: &Value) -> Result<Found> {
    let after = &event["checkpoint"];
    let mut row = before.clone();
    let actor = after["cancelled_by"].as_str().unwrap_or_default();
    if transition::cancel(&mut row, actor)?.is_none() {
        return Ok(differs("status", &row["status"], &after["status"]));
    }
    if after["tx_abort"] == true {
        if after["error"]["code"] != before["error"]["code"] {
            let reason = after["error"]["code"].as_str().unwrap_or_default();
            transition::abandoned(&mut row, reason);
        }
        row["tx_abort"] = json!(true);
    }
    let business = row["has_transactions"] == true && business(kind(event));
    let name = if business {
        kind(event)
    } else {
        "request.cancelling"
    };
    Ok(compare(row, event, name))
}

/// The end of a request that was stopping, or whose business was carried out by its operator.
fn closed(before: &Value, event: &Value) -> Result<Found> {
    let after = &event["checkpoint"];
    let mut row = before.clone();
    let stopping = before["status"] == "cancelling";
    let finished = after["transaction"]["operation"] == "finish" && business(kind(event));
    if finished || (stopping && before["has_transactions"] == true) {
        let left = after["settlement"]["items"].as_array();
        let left = left.cloned().unwrap_or_default();
        let status = if stopping {
            transition::undone_as(&row, &left)
        } else {
            after["status"].as_str().unwrap_or_default()
        };
        transition::finish(&mut row, status, left)?;
        if stopping {
            row["result"] = Value::Null;
        }
        return Ok(compare(row, event, kind(event)));
    }
    let verdict = if stopping && before["undo"].is_object() {
        Some(transition::undone(&mut row))
    } else {
        transition::settled(&mut row, &Open::default())
    };
    Ok(match verdict {
        Some(verdict) => compare(row, event, &verdict.event),
        None => differs("status", &row["status"], &after["status"]),
    })
}

/// Work was taken, or an answer arrived. Neither moves the request to another step or ends it.
fn outside(before: &Value, event: &Value) -> Found {
    let after = &event["checkpoint"];
    let mut row = before.clone();
    match kind(event) {
        "request.started" if before["status"] == "running" => {
            // Below the limit a lost lease only counts.
            let _ = transition::lease_lost(&mut row, u64::MAX, 0);
        }
        "effect.deferred" if after["last_step_error"]["code"] == "missing_package" => {
            let _ = transition::elsewhere(&mut row, 0);
        }
        _ => (),
    }
    let state = STATES.iter().find(|(name, _)| *name == kind(event));
    if let Some((_, status)) = state {
        row["status"] = json!(status);
    } else if business(kind(event)) && before["status"] == "blocked" && after["status"] == "queued"
    {
        // The ledger has a receipt for everything the step waited for.
        row["status"] = json!("queued");
    }
    match equal(&row, after, KEPT) {
        Found::Same => Found::Told,
        found => found,
    }
}

/// `row` as the cluster would save it, against what it saved.
fn compare(mut row: Value, event: &Value, name: &str) -> Found {
    let after = &event["checkpoint"];
    let mut name = name.to_owned();
    if ended(&row) && after["status"] == "cancelling" {
        let open = Open {
            delegate: row["delegating"].is_string(),
            ledger: row["has_transactions"] == true,
        };
        if let Some(verdict) = transition::hold(&mut row, &open) {
            name = verdict.event;
        }
    }
    if matches!(
        row["status"].as_str(),
        Some("cancelling" | "cancelled" | "failed")
    ) {
        clear_wait(&mut row);
        transition::stop_private(&mut row);
    }
    let code = |r: &Value| {
        json!({"error":r["error"]["code"],"last_step_error":r["last_step_error"]["code"],
            "verdict":r["decision"]["verdict"],"child":r["child"]["status"]})
    };
    first_of([
        equal(&row, after, DECIDED),
        equal(
            &code(&row),
            &code(after),
            &["error", "last_step_error", "verdict", "child"],
        ),
        checkpoints(&row, after),
        equal(&json!({"type":name}), event, &["type"]),
    ])
}

fn equal(now: &Value, recorded: &Value, fields: &[&str]) -> Found {
    match fields.iter().find(|key| now[**key] != recorded[**key]) {
        Some(key) => differs(key, &now[*key], &recorded[*key]),
        None => Found::Same,
    }
}

/// Everything the recorded checkpoint says. An older one says less.
fn checkpoints(now: &Value, recorded: &Value) -> Found {
    let (now, recorded) = (&now["continuation"], &recorded["continuation"]);
    for (key, value) in recorded.as_object().into_iter().flatten() {
        if !["seal", "repin"].contains(&key.as_str()) && now[key] != *value {
            return differs(&format!("continuation.{key}"), &now[key], value);
        }
    }
    Found::Same
}

fn first_of<const N: usize>(all: [Found; N]) -> Found {
    let found = all.into_iter().find(|found| *found != Found::Same);
    found.unwrap_or(Found::Same)
}

#[cfg(test)]
mod tests;
