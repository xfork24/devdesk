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

pub(super) fn changed(w: &Workspace, r: &Value) -> Result<bool> {
    let Some(before) = r["watch"].as_str() else {
        return Ok(false);
    };
    Ok(state(w, r)? != before)
}

pub(super) fn next_look(r: &Value) -> u64 {
    let look = now() + LOOK_MS;
    r["wake_at"].as_u64().map_or(look, |until| until.min(look))
}

#[cfg(test)]
mod tests {
    use super::*;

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
