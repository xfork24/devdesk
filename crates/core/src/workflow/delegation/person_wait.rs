//! A stated deadline limits work, never a person. While somebody on either side of a
//! delegation is awaited, its clock stands still, however many days that takes.
use super::{provider_wait::move_receiver_deadline, update};
use crate::{Engine, ExtensionRecord, now, workflow_commits::WorkflowHeaderFacts};
use devdesk_domain::{Result, StepExecutionStatus as Status};
use serde_json::{Value, json};

/// Whether the ticket may still move at `at`. Without a stated deadline it always may.
pub fn within_deadline(ticket: &Value, at: u64) -> bool {
    ticket["deadline"]
        .as_u64()
        .is_none_or(|deadline| deadline > at)
}

/// Whether anything in the tree of `root` waits for a person: an answer, a decision, or
/// an operator who paused the run.
fn awaits_person(engine: &Engine, root: &str) -> Result<bool> {
    let mut cursor = String::new();
    loop {
        let page = engine.native_workflow_members(root, &cursor)?;
        let Some(last) = page.last() else {
            return Ok(false);
        };
        cursor.clone_from(last);
        for id in &page {
            let member = WorkflowHeaderFacts::read(engine, id)?.instance;
            if member.paused
                || member.steps.iter().any(|step| {
                    matches!(
                        step.status,
                        Status::WaitingInput | Status::WaitingConfirmation
                    )
                })
            {
                return Ok(true);
            }
        }
    }
}

/// What the clock does when somebody starts or stops being awaited: the wait to note
/// and the deadline to set, or `None` when nothing changes.
fn clock(ticket: &Value, waiting: bool, at: u64) -> Option<(Value, Option<u64>)> {
    match (waiting, ticket["person_wait"]["remaining_ms"].as_u64()) {
        (true, None) => {
            let deadline = ticket["deadline"].as_u64()?;
            // An older ticket may have run out while somebody was awaited. When that
            // wait began is unknown, so it gets the time it was given once more.
            let left = match deadline.saturating_sub(at) {
                0 => deadline.saturating_sub(ticket["created_at"].as_u64().unwrap_or(deadline)),
                left => left,
            };
            Some((json!({"since":at,"remaining_ms":left}), None))
        }
        (false, Some(left)) => Some((Value::Null, Some(at.saturating_add(left)))),
        _ => None,
    }
}

/// Takes the deadline off both sides of `out` while a person is awaited and puts the
/// remaining time back afterwards. Call it before comparing the deadline with the clock.
pub fn hold_for_person(
    source: &Engine,
    target: &Engine,
    out: &ExtensionRecord,
) -> Result<ExtensionRecord> {
    let ticket = &out.value;
    if ticket["deadline"].is_null() && ticket["person_wait"].is_null() {
        return Ok(out.clone());
    }
    let status = ticket["status"].as_str().unwrap_or_default();
    let side = |engine: &Engine, key: &str| match ticket[key].as_str() {
        Some(root) => awaits_person(engine, root),
        None => Ok(false),
    };
    let waiting =
        status == "waiting_input" || side(source, "root")? || side(target, "target_root")?;
    let Some((wait, deadline)) = clock(ticket, waiting, now()) else {
        return Ok(out.clone());
    };
    move_receiver_deadline(target, ticket, deadline)?;
    update(
        source,
        out,
        status,
        json!({"person_wait":wait,"deadline":deadline}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ticket_without_a_stated_deadline_never_runs_out() {
        assert!(within_deadline(&json!({"deadline":null}), u64::MAX));
        assert!(within_deadline(&json!({}), u64::MAX));
        assert!(within_deadline(&json!({"deadline":11}), 10));
        assert!(!within_deadline(&json!({"deadline":10}), 10));
    }

    #[test]
    fn days_of_waiting_for_a_person_cost_the_work_nothing() {
        let day = 86_400_000;
        let mut ticket = json!({"created_at":0,"deadline":1_000});
        let (wait, deadline) = clock(&ticket, true, 400).unwrap();
        assert_eq!((deadline, &wait["remaining_ms"]), (None, &json!(600)));
        ticket["person_wait"] = wait;
        ticket["deadline"] = json!(deadline);
        assert_eq!(clock(&ticket, true, 9 * day), None);
        assert!(within_deadline(&ticket, 9 * day));
        let (wait, deadline) = clock(&ticket, false, 9 * day).unwrap();
        assert!(wait.is_null());
        assert_eq!(deadline, Some(9 * day + 600));
        assert_eq!(clock(&json!({"deadline":null}), true, 5), None);
        assert_eq!(clock(&json!({"deadline":9}), false, 5), None);
    }
}
