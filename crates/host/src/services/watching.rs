//! `wait` with `until: "workflow"`: the request sleeps until its workflow, that
//! workflow's manager or its release moves on, or its `seconds` pass. The
//! handler reacts to what happened instead of counting how often it looked.
use super::*;

const LOOK_MS: u64 = 2_000;

/// The revision of everything the request may be waiting for.
pub(super) fn state(w: &Workspace, r: &Value) -> Result<String> {
    use devdesk_core::extension_runtime::one;
    let engine = w.project_engine(Some(text(r, "project_id")?))?;
    let mut seen = vec![workflow::manager(w, r)?];
    for id in r["workflows"].as_array().into_iter().flatten() {
        let id = id.as_str().ok_or_else(invalid)?;
        seen.push(json!(
            one(engine.store.as_ref(), "governance", id)?.revision
        ));
        seen.push(crate::domains::release::release_revisions(&engine, id)?);
    }
    Ok(hash(&seen))
}

// Bind to the ticket the observer actually saw, not a later read at commit.
// Routine ledger revision bumps do not change the handler's decision.
pub(super) fn delegation(ticket: &Value) -> String {
    format!(
        "delegation:{}",
        hash(&(
            &ticket["delegation_id"],
            &ticket["request_key"],
            &ticket["request_revision"],
            &ticket["status"],
            &ticket["question"],
            &ticket["progress"],
            &ticket["target_root"],
            &ticket["report_digest"]
        ))
    )
}

pub(super) fn changed(w: &Workspace, r: &Value) -> Result<bool> {
    let Some(before) = r["watch"].as_str() else {
        return Ok(false);
    };
    if before.starts_with("delegation:") {
        return Ok(calls::ticket(w, r)?
            .as_ref()
            .is_some_and(|current| delegation(current) != before));
    }
    Ok(state(w, r)? != before)
}

pub(super) fn next_look(r: &Value) -> u64 {
    let interval = if r["watch"]
        .as_str()
        .is_some_and(|key| key.starts_with("delegation:"))
    {
        5_000
    } else {
        LOOK_MS
    };
    let look = now() + interval;
    r["wake_at"].as_u64().map_or(look, |until| until.min(look))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delegation_watch_ignores_bookkeeping_but_not_new_questions() {
        let mut ticket = json!({"delegation_id":"D","request_revision":1,"status":"running"});
        let first = delegation(&ticket);
        for revision in 1..=720 {
            ticket["revision"] = json!(revision);
            assert_eq!(delegation(&ticket), first);
        }
        ticket["question"] = json!({"id":"q1"});
        assert_ne!(delegation(&ticket), first);
        let second = delegation(&ticket);
        ticket["question"]["id"] = json!("q2");
        assert_ne!(delegation(&ticket), second);
    }

    #[test]
    fn a_waiting_request_looks_often_but_never_past_its_own_time() {
        let soon = now() + 500;
        assert_eq!(next_look(&json!({"wake_at":soon})), soon);
        assert!(next_look(&json!({"wake_at":now() + 600_000})) <= now() + LOOK_MS);
    }

    #[test]
    fn a_request_without_a_workflow_waits_only_for_its_time() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        assert!(!changed(&w, &json!({"wake_at":1}))?);
        Ok(())
    }
}
