//! `wait` with `until: "workflow"`: the request sleeps until its workflow, that
//! workflow's manager, its release or a call it made moves on, or its `seconds`
//! pass. The handler reacts to what happened instead of counting how often it looked.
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
    if calls::edges(r).next().is_some() {
        seen.push(calls::observed(&Ledger::open(w)?.read(), r)?);
    }
    Ok(hash(&seen))
}

// Bind to the ticket the observer actually saw, not a later read at commit.
// Routine ledger revision bumps do not change the handler's decision.
pub(super) fn delegation(ticket: &Value) -> String {
    // During execution the internal report embeds the workflow revision, even
    // when no visible progress has changed. Only a delivered report is public.
    let report = if matches!(ticket["status"].as_str(), Some("reported" | "accepted")) {
        &ticket["report_digest"]
    } else {
        &Value::Null
    };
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
            report
        ))
    )
}

/// A new report, status or question can bring one waiting observer forward to
/// the next scheduler pass. Never forward the report itself, nor change the
/// request body, receipt or deadline. The periodic scan covers missed hints.
pub(crate) fn delegation_updated(w: &Workspace, ticket: &Value) -> Result<()> {
    if !std::path::Path::new(&w.global.root())
        .join("domain-services.sqlite3")
        .exists()
    {
        return Ok(());
    }
    let key = hash(&(&ticket["source"], &ticket["id"]));
    let mut db = Ledger::open(w)?;
    let Some(index) = db.read().get("ticket", &key)? else {
        return Ok(());
    };
    let Some(child) = index["child"].as_str() else {
        return Ok(());
    };
    db.write(|tx| {
        let r = tx.load(child)?;
        if r["status"] == "running"
            && r["call_id"] == index["call_id"]
            && r["ticket"]["source"] == ticket["source"]
            && r["ticket"]["workflow_id"] == ticket["root"]
            && r["ticket"]["delegation_id"] == ticket["id"]
            && r["watch"]
                .as_str()
                .is_some_and(|s| s.starts_with("delegation:"))
        {
            tx.defer(child, now())?;
        }
        Ok(())
    })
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
    fn only_a_matching_delegation_event_advances_the_service_scan() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut db = Ledger::open(&w)?;
        let mut event = json!({"source":"s","root":"other","id":"t"});
        let key = hash(&(&event["source"], &event["id"]));
        let mut r = json!({"id":"child","scope":"svc","owner":"owner","source":"s",
            "status":"running","revision":0,"project_id":"p","call_id":"c",
            "watch":"delegation:seen","wake_at":now()+300_000,
            "ticket":{"source":"s","workflow_id":"root","delegation_id":"t"}});
        db.write(|tx| {
            tx.put("ticket", &key, &json!({"child":"child","call_id":"c"}))?;
            tx.save(&mut r, "call.accepted", json!({}))?;
            tx.defer("child", now() + 300_000)
        })?;
        delegation_updated(&w, &event)?;
        assert!(db.read().runnable(1, "", |_| false)?.is_empty());
        event["root"] = json!("root");
        delegation_updated(&w, &event)?;
        assert_eq!(db.read().runnable(1, "", |_| false)?.len(), 1);
        assert_eq!(db.read().load("child")?, r);
        Ok(())
    }

    #[test]
    fn delegation_watch_ignores_bookkeeping_but_not_new_questions() {
        let mut ticket = json!({"delegation_id":"D","request_revision":1,"status":"running"});
        let first = delegation(&ticket);
        for revision in 1..=720 {
            ticket["revision"] = json!(revision);
            ticket["report_digest"] = json!(hash(&json!({"status":"running","revision":revision})));
            assert_eq!(delegation(&ticket), first);
        }
        ticket["progress"] = json!({"completed":1,"total":3});
        assert_ne!(delegation(&ticket), first);
        ticket["status"] = json!("waiting_input");
        let first = delegation(&ticket);
        ticket["question"] = json!({"id":"q1"});
        assert_ne!(delegation(&ticket), first);
        let second = delegation(&ticket);
        ticket["question"]["id"] = json!("q2");
        assert_ne!(delegation(&ticket), second);
        for status in ["reported", "accepted"] {
            ticket["status"] = json!(status);
            let prior = delegation(&ticket);
            ticket["report_digest"] = json!(hash(&status));
            assert_ne!(delegation(&ticket), prior);
        }
    }

    #[test]
    fn a_waiting_request_looks_often_but_never_past_its_own_time() {
        let soon = now() + 500;
        assert_eq!(next_look(&json!({"wake_at":soon})), soon);
        assert!(next_look(&json!({"wake_at":now() + 600_000})) <= now() + LOOK_MS);
    }

    #[test]
    fn a_waiting_request_is_woken_by_what_it_sees_of_its_calls() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let project = w.dispatch(
            "project.create",
            json!({"project_id":null,"command_id":uid(),"target":null,"payload":{"title":"p"}}),
        )?["id"]
            .clone();
        let mut db = Ledger::open(&w)?;
        let mut child = json!({"id":"b","scope":"svc","owner":"owner","status":"running",
            "revision":0,"organization":"one","root_request_id":"a","parent_request_id":"a",
            "call_id":"c","progress":{"stage":"build","completed":1},"files":[]});
        db.write(|tx| tx.save(&mut child, "request.started", json!({})))?;
        let edge = json!({"call_id":"c","child":"b","call_key":"delivery","call_revision":1});
        let mut r = json!({"id":"a","project_id":project,"organization":"one",
            "root_request_id":"a","workflows":[],"calls":[edge]});
        // The handler decided on this receipt.
        r["receipt"] = calls::told(&db.read(), &r, 0)?;
        r["watch"] = json!(state(&w, &r)?);
        r["receipt"] = Value::Null;
        assert!(!changed(&w, &r)?);

        // Bookkeeping of the child is not news. Its progress is, and so is its end.
        db.write(|tx| tx.save(&mut child, "message", json!({})))?;
        assert!(!changed(&w, &r)?);
        for (field, value) in [
            ("progress", json!({"stage":"build","completed":2})),
            ("status", json!("completed")),
        ] {
            child[field] = value;
            db.write(|tx| tx.save(&mut child, "progress", json!({})))?;
            assert!(changed(&w, &r)?, "{field}");
            r["watch"] = json!(state(&w, &r)?);
            assert!(!changed(&w, &r)?);
        }

        // An update between the receipt and the wait is not lost.
        r["receipt"] = calls::told(&db.read(), &r, 0)?;
        child["progress"]["completed"] = json!(3);
        db.write(|tx| tx.save(&mut child, "progress", json!({})))?;
        r["watch"] = json!(state(&w, &r)?);
        r["receipt"] = Value::Null;
        assert!(changed(&w, &r)?);

        // An adopted call has nothing more to say.
        r["calls"][0]["adopted"] = json!(true);
        r["watch"] = json!(state(&w, &r)?);
        child["progress"]["completed"] = json!(4);
        db.write(|tx| tx.save(&mut child, "progress", json!({})))?;
        assert!(!changed(&w, &r)?);
        Ok(())
    }

    #[test]
    fn a_request_without_a_workflow_waits_only_for_its_time() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        assert!(!changed(&w, &json!({"wake_at":1}))?);
        Ok(())
    }
}

#[cfg(test)]
mod observed {
    use super::*;
    use devdesk_core::workflow_delegation as ledger;
    use std::time::{Duration, Instant};

    // Two real SQLite projects with a ticket at an ordinary (non-Handoff) entry.
    // Exercise the same source authorization and observation as the service runner.
    fn measure(period: Duration) -> Result<()> {
        let root = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters())?;
        let project = |title: &str| -> Result<Value> {
            Ok(w.dispatch(
                "project.create",
                json!({"project_id":null,"command_id":uid(),
                "target":null,"payload":{"title":title}}),
            )?["id"]
                .clone())
        };
        let from = project("source")?;
        let to = project("target")?;
        let source = w.project_engine(from.as_str())?;
        let target = w.project_engine(to.as_str())?;
        let id = "d".repeat(64);
        let key = format!("out:{id}");
        let item = json!({"id":id,"source":from,"root":"root","status":"offered","events":[],
            "request":{"entry":"observe","destination":to,"request_key":"job","revision":1}});
        let gate = json!({"latest_by_key":{"job":{"id":id,"revision":1}}});
        for (k, v) in [(key.as_str(), item), ("root:root", gate)] {
            source
                .store
                .extension_state_put(ledger::NAMESPACE, k, Some(0), &v)?;
        }
        target.store.extension_state_put(
            ledger::NAMESPACE,
            "entry:observe",
            Some(0),
            &json!({"sources":[from]}),
        )?;
        let mut request = json!({"project_id":to,"service":"example.observe","input":{},
            "contract":{"delegation_entry":"observe"},
            "ticket":{"source":from,"workflow_id":"root","delegation_id":id}});
        let seen = calls::ticket(&w, &request)?.unwrap();
        request["watch"] = json!(delegation(&seen));
        eprintln!("initial_watch={}", request["watch"]);
        request["wake_at"] = json!(now() + 300_000);
        assert!(!changed(&w, &request)?);
        let start = Instant::now();
        let mut scans = 0;
        let mut deadlines = 0;
        let mut false_changes = 0;
        while start.elapsed() < period {
            std::thread::sleep(
                Duration::from_millis(next_look(&request).saturating_sub(now()))
                    .min(period.saturating_sub(start.elapsed())),
            );
            if now() >= request["wake_at"].as_u64().unwrap() {
                deadlines += 1;
                request["wake_at"] = json!(now() + 300_000);
                eprintln!(
                    "elapsed={:?} scans={scans} deadlines={deadlines} false_changes={false_changes}",
                    start.elapsed()
                );
            } else {
                scans += 1;
                false_changes += usize::from(changed(&w, &request)?);
            }
        }
        eprintln!(
            "finished={:?} scans={scans} deadlines={deadlines} false_changes={false_changes}",
            start.elapsed()
        );
        assert_eq!(false_changes, 0);
        let row = ledger::item(&source, &key)?;
        ledger::update(
            &source,
            &row,
            "waiting_input",
            json!({"question":{"id":"q1","text":"Which unit?"}}),
        )?;
        assert!(changed(&w, &request)?);
        target.store.extension_state_put(
            ledger::NAMESPACE,
            "entry:observe",
            Some(1),
            &json!({"sources":[]}),
        )?;
        assert!(changed(&w, &request).is_err());
        Ok(())
    }

    #[test]
    fn a_changed_or_revoked_ticket_wakes_a_waiting_observer() -> Result<()> {
        measure(Duration::ZERO)
    }

    #[test]
    #[ignore = "one-hour observation of two SQLite projects"]
    fn observe_one_hour_of_idle_delegation() -> Result<()> {
        measure(Duration::from_secs(3600))
    }
}
