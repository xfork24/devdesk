//! Finds out whether a person is being waited for in the tree of a request. What that means for
//! its deadline is decided in the core.
use super::*;
use devdesk_core::service_runtime::deadline::{self as clock, asks, extend};

/// Whether anyone is being waited for in this request or below it.
pub(super) fn waits(tx: &Tx<'_>, r: &Value) -> Result<bool> {
    if asks(r) {
        return Ok(true);
    }
    for edge in calls::edges(r) {
        let child = tx.load(text(edge, "child")?)?;
        if !terminal(&child) && waits(tx, &child)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn expired(tx: &Tx<'_>, r: &Value) -> Result<bool> {
    clock::expired(r, now(), || waits(tx, r))
}

/// Keeps the clock when `r` is saved, also that of everything that called it.
pub(super) fn track(tx: &Tx<'_>, r: &mut Value) -> Result<()> {
    let Some(waited) = clock::track(r, now()) else {
        return Ok(());
    };
    let mut parent = r["parent_request_id"].as_str().map(str::to_owned);
    while let Some(id) = parent {
        let mut above = tx.load(&id)?;
        // Its own wait already covers this time.
        if !asks(&above) {
            extend(&mut above, waited);
            tx.replace(&above)?;
        }
        parent = above["parent_request_id"].as_str().map(str::to_owned);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: &str, status: &str) -> Value {
        json!({"id":id,"scope":"s","owner":"o","status":status,"deadline":now() - 1,"calls":[],
            "revision":0,"interaction":null})
    }

    #[test]
    fn nobody_is_hurried_and_the_time_they_took_is_given_back() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut db = Ledger::open(&w)?;
        let mut parent = request("parent", "running");
        parent["calls"] = json!([{"child":"child"}]);
        let mut child = request("child", "waiting_interaction");
        child["parent_request_id"] = json!("parent");
        db.write(|tx| {
            tx.save(&mut parent, "progress", json!({}))?;
            tx.save(&mut child, "interaction.required", json!({}))?;
            assert!(!expired(tx, &child)?);
            assert!(!expired(tx, &parent)?, "the caller waits with it");
            // The person answers an hour later.
            child["person_wait_since"] = json!(now() - 3_600_000);
            child["status"] = json!("running");
            tx.save(&mut child, "interaction.resolved", json!({}))?;
            assert!(!expired(tx, &child)?);
            let parent = tx.load("parent")?;
            assert!(!expired(tx, &parent)?);
            assert!(parent["deadline"].as_u64().unwrap() > now() + 3_000_000);
            Ok(())
        })
    }

    #[test]
    fn work_itself_still_has_its_deadline() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut db = Ledger::open(&w)?;
        db.write(|tx| {
            let mut r = request("r", "running");
            tx.save(&mut r, "progress", json!({}))?;
            assert!(expired(tx, &r)?);
            r["person_wait"] = json!(true);
            tx.save(&mut r, "progress", json!({}))?;
            assert!(!expired(tx, &r)?);
            Ok(())
        })
    }
}
