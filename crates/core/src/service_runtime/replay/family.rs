//! The private children of a request work inside it: their steps and failures are events of their
//! parent, which goes on when what it waits for has happened.
use super::*;
use children::private::Path;

/// What an event did to a child.
#[derive(Clone, Copy)]
pub(super) enum Change {
    Step,
    Failure,
}

/// The child below the request that this event moved.
pub(super) fn moved(before: &Value, after: &Value) -> Option<(Path, Change)> {
    private::slots(after).find_map(|(slot, new)| {
        let old = private::at(before, slot);
        if old["id"] != new["id"] {
            return None;
        }
        let (mut path, change) = if old["continuation"] != new["continuation"] {
            (Path::new(), Change::Step)
        } else if old["decision"] != new["decision"] {
            (Path::new(), Change::Failure)
        } else {
            moved(old, new)?
        };
        path.insert(0, slot);
        Some((path, change))
    })
}

/// The event and the time it was decided at, or what cannot be decided again.
type Made = std::result::Result<(String, u64), Found>;

pub(super) fn child(before: &Value, event: &Value, moved: &(Path, Change)) -> Result<Found> {
    let after = &event["checkpoint"];
    let mut row = before.clone();
    let (name, now) = match descend(&mut row, after, &moved.0, moved.1)? {
        Ok(made) => made,
        Err(found) => return Ok(found),
    };
    // The host gives the request back only when no other child computes, which is not recorded.
    let due = private::due(&row, now);
    let asleep = private::active(&row) && due.now.is_empty() && due.at.is_some();
    let queued = asleep && after["status"] == "queued";
    row["status"] = json!(if queued { "queued" } else { "running" });
    row["lease_losses"] = json!(0);
    failure::resolved(&mut row);
    if let Some(why) = private::held_up(&row).cloned() {
        row["last_step_error"] = why;
    }
    Ok(compare(row, event, &name))
}

fn descend(row: &mut Value, after: &Value, path: &[usize], change: Change) -> Result<Made> {
    let (slot, below) = path.split_first().ok_or_else(invalid)?;
    let new = private::at(after, *slot);
    let child = private::at_mut(row, *slot).ok_or_else(invalid)?;
    let made = match (below, change) {
        ([], Change::Step) => step(child, new)?,
        ([], Change::Failure) => failed(child, new)?,
        _ => descend(child, new, below, change)?,
    };
    let Ok(made) = made else {
        return Ok(made);
    };
    let found = first_of([equal(child, new, CHILD), checkpoints(child, new)]);
    if found != Found::Same {
        return Ok(Err(found));
    }
    *child = new.clone();
    if child["status"] != "running" {
        private::resume(row, *slot);
    }
    Ok(Ok(made))
}

fn step(child: &mut Value, new: &Value) -> Result<Made> {
    let next = match reduced(child, new, true)? {
        Ok(next) => next,
        Err(found) => return Ok(Err(found)),
    };
    let name = match next {
        Next::Wake(_) => "child.waiting",
        Next::Suspended(ANSWERED, _) if child["status"] == "waiting_interaction" => {
            "interaction.required"
        }
        Next::Suspended(ANSWERED, _) | Next::Progress | Next::File => "child.progress",
        Next::Suspended(name, _) => name,
    };
    failure::resolved(child);
    let now = new["continuation"]["operation"]["at"].as_u64();
    Ok(Ok((name.into(), now.ok_or_else(invalid)?)))
}

/// The error of a child whose parent asked to be told.
fn failed(child: &mut Value, new: &Value) -> Result<Made> {
    let recorded = &new["decision"];
    let now = recorded["at"].as_u64().ok_or_else(invalid)?;
    let reason = recorded["verdict"]["reason"].as_str().unwrap_or_default();
    let error = told_error(new, reason);
    if !private::absorb(child, &error, now) || child["decision"] != *recorded {
        let now = &child["decision"]["verdict"];
        return Ok(Err(differs("verdict", now, &recorded["verdict"])));
    }
    let running = child["status"] == "running";
    let name = if running {
        "child.waiting"
    } else {
        "child.completed"
    };
    Ok(Ok((name.into(), now)))
}
