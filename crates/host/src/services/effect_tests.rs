//! What the runner holds while a workflow effect reads or writes the project's own store.
use super::*;
use std::{cell::Cell, rc::Rc};

const NOTE: &str = "6f1c1f0e-3f0a-4c55-9d43-0f5a2f1f7a01";

struct Scene {
    _dir: tempfile::TempDir,
    w: Arc<Workspace>,
    app: Arc<App>,
    project: String,
    /// How often the project's store was at work, and how often another writer got in then.
    seen: Rc<Cell<(u32, u32)>>,
}

fn scene() -> Result<Scene> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let project = crate::services::rest_tests::install(&w, "alpha")?;
    let app = crate::services::rest_tests::app(w.clone(), "127.0.0.1:4321".parse().unwrap());
    let seen = Rc::new(Cell::new((0, 0)));
    let (other, count) = (w.clone(), seen.clone());
    workflow::probe::set(move || {
        let mut db = Ledger::open(&other).unwrap();
        db.read().0.busy_timeout(Duration::ZERO).unwrap();
        let free = db.write(|tx| tx.put("probe", "p", &json!(1))).is_ok();
        let (at_work, entered) = count.get();
        count.set((at_work + 1, entered + u32::from(free)));
    });
    Ok(Scene {
        _dir: dir,
        w,
        app,
        project,
        seen,
    })
}

fn note() -> Value {
    json!({"kind":"workflow","operation":"note",
        "input":{"entity_id":NOTE,"expected_revision":0,"type_ref":"alpha.note:1","data":{}}})
}

impl Scene {
    /// A running request whose handler has already answered with `effect`.
    fn request(&self, effect: Value) -> Result<Value> {
        let mut r = json!({"id":"r","source":"web","scope":"svc","organization":null,"service":"alpha.report",
            "status":"running","revision":0,"step":3,"subject":"user","owner":"o","project_id":self.project,
            "decisions":[],"files":[],"calls":[],"workflows":[],"jobs":[],"effects":[],"offers":{},
            "ticket":{},"state":{},"receipt":null,"progress":null,"interaction_mode":"none","input":{},
            "contract":{"operations":{"note":{"target":"domain.entity.put","effect":"workflow"}}}});
        let step = json!({"effect":effect,"state":{"asked":true}});
        r["intent"] = json!({"command_id":command(&r, text(&effect, "kind")?)?,"digest":hash(&effect),
            "kind":effect["kind"],"step_result":step});
        self.save(&mut r)?;
        Ok(r)
    }
    fn save(&self, r: &mut Value) -> Result<()> {
        Ledger::open(&self.w)?.write(|tx| tx.save(r, "request.started", json!({})))
    }
    fn load(&self) -> Result<Value> {
        Ledger::open(&self.w)?.read().load("r")
    }
    fn advance(&self, r: &Value) -> Result<Value> {
        let mut db = Ledger::open(&self.w)?;
        let port = Local::bind(&self.app, &self.w, r, Arc::default())?;
        advance(&port, &mut db, r)?;
        self.load()
    }
}

/// Reading a workflow takes seconds. Every other request, webhook and answer needs the
/// ledger meanwhile and gives up after its busy timeout.
#[test]
fn others_write_the_ledger_while_a_workflow_effect_runs() -> Result<()> {
    for effect in [
        note(),
        json!({"kind":"wait","until":"workflow","seconds":5}),
    ] {
        let scene = scene()?;
        let r = scene.request(effect.clone())?;
        let done = scene.advance(&r)?;
        assert_eq!(scene.seen.get(), (1, 1), "{effect}");
        assert_eq!(done["step"], 4, "{done}");
        assert_eq!(done["state"], json!({"asked":true}));
        assert!(done["intent"].is_null());
        let started = effect["kind"] == "workflow";
        assert_eq!(done["jobs"] == json!([NOTE]), started, "{done}");
    }
    Ok(())
}

/// A pending decision is compared with its workflow every five seconds.
#[test]
fn others_write_the_ledger_while_a_pending_decision_is_checked() -> Result<()> {
    let scene = scene()?;
    let mut r = scene.request(json!({"kind":"continue"}))?;
    r["status"] = json!("waiting_interaction");
    r["intent"] = Value::Null;
    r["interaction"] =
        json!({"interaction_id":"q","revision":1,"role":"approver","data":{"binding":"none"}});
    scene.save(&mut r)?;
    run(&scene.app, "r", Arc::default())?;
    assert_eq!(scene.seen.get(), (1, 1));
    assert_eq!(scene.load()?["interaction"]["interaction_id"], "q");
    Ok(())
}

/// The project that delegated keeps its ticket in a store of its own, and answers late when
/// it is busy.
#[test]
fn others_write_the_ledger_while_the_ticket_of_a_delegation_is_read() -> Result<()> {
    let scene = scene()?;
    let mut r = scene.request(json!({"kind":"continue"}))?;
    r["intent"] = Value::Null;
    r["ticket"] = json!({"source":"gone","workflow_id":"root","delegation_id":"d"});
    scene.save(&mut r)?;
    scene.advance(&r).unwrap_err();
    assert_eq!(scene.seen.get(), (1, 1));
    Ok(())
}

/// A cancellation no longer waits for the effect. What the effect started meanwhile still
/// belongs to the request, so that stopping the request stops it too.
#[test]
fn what_an_effect_started_while_its_request_is_cancelled_is_still_listed() -> Result<()> {
    let scene = scene()?;
    let r = scene.request(note())?;
    let w = scene.w.clone();
    workflow::probe::set(move || {
        let cancelled = Ledger::open(&w).unwrap().write(|tx| {
            let mut r = tx.load("r")?;
            calls::cancel(tx, &mut r, "user", &Value::Null)
        });
        cancelled.unwrap();
    });
    let cancelled = scene.advance(&r)?;
    assert_eq!(cancelled["status"], "cancelling");
    assert_eq!(cancelled["step"], 3, "a cancelled request does not go on");
    assert_eq!(cancelled["jobs"], json!([NOTE]));

    // A started workflow also names its owner.
    let mut db = Ledger::open(&scene.w)?;
    db.write(|tx| {
        let mut started = r.clone();
        started["workflows"] = json!(["root"]);
        let changed = differences(&r, started);
        let receipt = json!({"execution_id":"root"});
        keep_started(tx, &mut tx.load("r")?, &scene.project, &changed, &receipt)
    })?;
    assert_eq!(scene.load()?["workflows"], json!(["root"]));
    let owner = hash(&(&scene.project, "root"));
    assert_eq!(db.read().get("workflow_owner", &owner)?, Some(json!("r")));
    Ok(())
}

/// The last refusal of a step stops what the request started, and says why.
#[test]
fn a_step_refused_for_the_last_time_ends_the_request_with_its_reason() -> Result<()> {
    for (earlier, expected) in [(4, "running"), (5, "cancelling")] {
        let scene = scene()?;
        let mut r = scene.request(json!({"kind":"fail","message":"日期无效"}))?;
        r["step_errors"] = json!(earlier);
        scene.save(&mut r)?;
        run(&scene.app, "r", Arc::default())?;
        let after = scene.load()?;
        assert_eq!(after["status"], expected, "{after}");
        let told = if expected == "running" {
            assert!(after["wake_at"].as_u64().is_some_and(|at| at > now()));
            &after["last_step_error"]
        } else {
            assert_eq!(after["cancelled_by"], "host");
            &after["error"]
        };
        assert_eq!(told["message"], "日期无效", "{after}");
    }
    Ok(())
}

fn transaction(scene: &Scene, mode: &str, changes: Value) -> Result<Value> {
    let mut r=scene.request(json!({"kind":"transaction","key":"order-1","operation":"sell","units":1,"expires_at":now()+120_000,"payload":{"changes":changes}}))?;
    r["contract"]["transactions"]["sell"] = json!({"target":"local.inventory","currency":"piece","mode":mode,"max_attempts":3,"key_namespace":"warehouse","payload_schema":{"type":"object"}});
    r["version"] = json!(1);
    r["scope"] = json!(scope(&r)?);
    scene.save(&mut r)?;
    scene.advance(&r)
}

#[test]
fn local_independent_batch_reserves_each_key_and_waits_for_authority() -> Result<()> {
    let scene = scene()?;
    let expires = now() + 120_000;
    let mut r = scene.request(json!({"kind":"transaction","operation":"reserve","items":[
        {"key":"a","units":1,"expires_at":expires,"payload":{"item":"a"}},
        {"key":"b","units":2,"expires_at":expires+1,"payload":{"item":"b"}}
    ]}))?;
    r["contract"]["transactions"]["reserve"] = json!({"target":"remote","currency":"piece","mode":"compensatable","batch":"independent","max_attempts":2,"key_namespace":"warehouse","payload_schema":{"type":"object"}});
    r["version"] = json!(1);
    r["scope"] = json!(scope(&r)?);
    scene.save(&mut r)?;
    let after = scene.advance(&r)?;
    assert_eq!(after["status"], "blocked");
    assert_eq!(after["transaction_expires"], expires);
    let receipts = after["receipt"]["items"].as_array().unwrap();
    assert_eq!(receipts.len(), 2);
    assert_ne!(receipts[0]["digest"], receipts[1]["digest"]);
    assert!(receipts.iter().all(|v| v["stage"] == "pending"));
    Ok(())
}

#[test]
fn local_unbound_operation_stays_blocked_and_cancellation_closes_it() -> Result<()> {
    let scene = scene()?;
    let mut r = transaction(&scene, "compensatable", json!([]))?;
    assert_eq!(r["pending"], "transaction_authorization_required");
    let mut db = Ledger::open(&scene.w)?;
    r["status"] = json!("completed");
    assert!(
        db.write(|tx| tx.save(&mut r, "request.completed", json!({})))
            .is_err()
    );
    db.write(|tx| {
        let mut r = tx.load("r")?;
        calls::cancel(tx, &mut r, "user", &json!("stop"))?;
        r["status"] = json!("cancelled");
        tx.save(&mut r, "request.cancelled", json!({}))
    })?;
    Ok(())
}

#[test]
fn local_atomic_same_project_receipt_retry_rollback_and_second_write_failure() -> Result<()> {
    for expected in [99, 1] {
        let scene = scene()?;
        let r = transaction(
            &scene,
            "atomic",
            json!([{"resource":"a","expected":1,"delta":-1},{"resource":"b","expected":expected,"delta":1}]),
        )?;
        let op = |action: &str, resource: &str, actor: bool| {
            super::super::perform(
                &scene.app,
                &Credential::Local("admin".into(), actor),
                "service.transaction.local",
                &json!({"request_id":"r","version":1,"service":r["service"],"project_id":r["project_id"],"digest":r["local_group"]["digest"],"action":action,"resource":resource,"capacity":1}),
                None,
            )
        };
        assert!(op("review", "", false).is_err());
        op("define", "a", true)?;
        op("define", "b", true)?;
        if expected == 1 {
            // Abort the service transaction after committing the project group.
            let params = json!({"project_id":r["project_id"],"service":r["service"],"version":1,
                "request_id":"r","action":"approve","digest":r["local_group"]["digest"]});
            let failed = Ledger::open(&scene.w)?.write(|tx| {
                let actor =
                    Access::authorize(tx, &Credential::Local("admin".into(), true), &params)?;
                operations::atomic::dispatch(&scene.w, tx, &actor, &params)?;
                Err::<(), _>(err("simulated_fault", "service commit aborted"))
            });
            assert_eq!(failed.unwrap_err().code, "simulated_fault");
            assert_eq!(scene.load()?["status"], "blocked");
            assert_eq!(
                op("review", "", true)?["receipt"]["changes"]["a"]["revision"],
                2
            );
        }
        let result = op("approve", "", true);
        if expected == 99 {
            assert_eq!(result.unwrap_err().code, "revision_conflict");
            assert!(op("review", "", true)?["receipt"].is_null());
            assert!(operations::atomic::cancellable(&scene.w, &r)?);
            continue;
        }
        let receipt = result?;
        assert_eq!(receipt["changes"]["a"]["available"], 0);
        assert_eq!(receipt, op("approve", "", true)?);
        assert!(!operations::atomic::cancellable(&scene.w, &r)?);
        Ledger::open(&scene.w)?
            .write(|tx| calls::cancel(tx, &mut tx.load("r")?, "user", &json!("stop")))?;
        let undo = op("rollback", "", true)?;
        assert_eq!(undo["changes"]["a"]["available"], 1);
        assert_eq!(undo, op("rollback", "", true)?);
        assert!(operations::atomic::cancellable(&scene.w, &r)?);
    }
    Ok(())
}
#[test]
fn one_driver_per_request_releases_only_its_own_scope() -> Result<()> {
    let scene = scene()?;
    let first = local::Claim::acquire(&scene.w, "r").unwrap();
    assert!(local::Claim::acquire(&scene.w, "r").is_none());
    let _other = local::Claim::acquire(&scene.w, "other").unwrap();
    drop(first);
    assert!(local::Claim::acquire(&scene.w, "r").is_some());
    assert!(local::Claim::acquire(&scene.w, "other").is_none());
    Ok(())
}

#[test]
fn cold_request_restores_only_persisted_wait_in_another_directory() -> Result<()> {
    let original = scene()?;
    let snapshot =
        serde_json::to_vec(&original.request(json!({"kind":"wait","seconds":3}))?).unwrap();
    let previous = original.w.global.root().to_string();
    drop(original);
    let fresh = scene()?;
    assert_ne!(fresh.w.global.root().to_string(), previous);
    let mut restored: Value = serde_json::from_slice(&snapshot).unwrap();
    fresh.save(&mut restored)?;
    let after = fresh.advance(&restored)?;
    assert_eq!(after["step"], 4);
    assert!(after["wake_at"].as_u64().is_some_and(|at| at > now()));
    assert!(after["intent"].is_null());
    Ok(())
}

#[test]
fn expired_approval_only_schedules_cancellation() -> Result<()> {
    let scene = scene()?;
    let mut r = transaction(
        &scene,
        "atomic",
        json!([{"resource":"a","expected":1,"delta":-1}]),
    )?;
    r["transaction_expires"] = json!(now() - 1);
    scene.save(&mut r)?;
    let db = Ledger::open(&scene.w)?;
    let ready = db.read().runnable(1, "", |_| false)?;
    assert_eq!(ready[0].1, "r");
    run(&scene.app, "r", Arc::default())?;
    assert_eq!(scene.load()?["status"], "cancelling");
    Ok(())
}

/// The owner of a step changed between the external work and its commit. The result answers the
/// step of the next owner when it was made from the same facts; otherwise nobody uses it.
#[test]
fn a_result_of_a_former_owner_is_checked_again_under_its_identity() -> Result<()> {
    let scene = scene()?;
    let mut r = scene.request(note())?;
    let plan = kernel::prepare(&r, &note())?;
    let cmd = text(&r["intent"], "command_id")?.to_owned();
    let mut fact = json!({"request":"r","effect":hash(&note()),"receipt":{"entity_id":NOTE},
        "business":null,"output":null,"changed":{},"stale":true,
        "basis":kernel::decision::basis(&r, &plan, &note()),"at":now()});
    let put =
        |fact: &Value| Ledger::open(&scene.w)?.write(|tx| tx.put("external_fact.v1", &cmd, fact));
    r["state"] = json!({"moved":true});
    scene.save(&mut r)?;
    put(&fact)?;
    assert_eq!(scene.advance(&r).unwrap_err().code, "external_fact_stale");
    r["state"] = json!({});
    scene.save(&mut r)?;
    fact["basis"] = json!(kernel::decision::basis(&r, &plan, &note()));
    put(&fact)?;
    let done = scene.advance(&r)?;
    assert_eq!(
        (&done["step"], scene.seen.get()),
        (&json!(4), (0, 0)),
        "{done}"
    );
    Ok(())
}

#[test]
fn the_operator_resumes_or_ends_a_stopped_request_and_nobody_else_does() -> Result<()> {
    let scene = scene()?;
    let mut target = json!({"project_id":scene.project,"service":"alpha.report","version":1});
    let mut r = scene.request(note())?;
    r["scope"] = json!(scope(&target)?);
    r["status"] = json!("blocked");
    r["error"] = json!({"code":"execution_denied","message":"未授权"});
    scene.save(&mut r)?;
    for (key, value) in [("request_id", json!("r")), ("command_id", json!("one"))] {
        target[key] = value;
    }
    let run = |operator: bool, action: &str, reason: &str, revision: &Value, command: &str| {
        let mut p = target.clone();
        p["action"] = json!(action);
        p["reason"] = json!(reason);
        p["revision"] = revision.clone();
        p["command_id"] = json!(command);
        let who = Credential::Local("ops".into(), operator);
        dispatch(&scene.app, &who, "service.resolve", &p, None)
    };
    let first = scene.load()?["revision"].clone();
    assert!(run(false, "resume", "授权已恢复", &first, "a").is_err());
    let refused = |result: Result<Value>| result.unwrap_err().code;
    assert_eq!(
        refused(run(true, "resume", "", &first, "b")),
        "invalid_params"
    );
    assert_eq!(
        refused(run(true, "resume", "x", &json!(0), "c")),
        "revision_conflict"
    );
    let seen = run(true, "resume", "授权已恢复", &first, "d")?;
    assert_eq!(
        (&seen["status"], &seen["handling"]),
        (&json!("queued"), &Value::Null)
    );
    let row = scene.load()?;
    assert_eq!(row["resolutions"][0]["by"], "ops");
    let again = run(true, "resume", "x", &row["revision"], "e");
    assert_eq!(refused(again), "not_resumable");
    let ended = run(true, "cancel", "客户撤回", &row["revision"], "f")?;
    assert_eq!(ended["status"], "cancelling", "{ended}");
    assert_eq!(scene.load()?["resolutions"][1]["reason"], "客户撤回");
    Ok(())
}

#[test]
#[ignore = "waits for a real service ledger busy timeout"]
fn a_workflow_fact_outlives_a_busy_service_ledger() -> Result<()> {
    use std::sync::mpsc;
    let scene = scene()?;
    let r = scene.request(note())?;
    let command = text(&r["intent"], "command_id")?;
    let mut other = Ledger::open(&scene.w)?;
    let (begin, wait) = mpsc::channel();
    let (locked, entered) = mpsc::channel();
    let blocker = std::thread::spawn(move || -> Result<()> {
        if wait.recv_timeout(Duration::from_secs(15)).is_err() {
            return Ok(());
        }
        other.write(|tx| {
            locked.send(()).unwrap();
            std::thread::sleep(Duration::from_secs(7));
            tx.put("probe", "b", &json!(true))
        })
    });
    let hits = Rc::new(Cell::new(0));
    let calls = hits.clone();
    workflow::probe::set(move || {
        calls.set(calls.get() + 1);
        begin.send(()).unwrap();
        entered.recv_timeout(Duration::from_secs(15)).unwrap();
    });
    let trace = devdesk_adapters::performance::Trace::start();
    let result = scene.advance(&r);
    let measurements = trace.finish();
    blocker.join().unwrap()?;
    let done = result?;
    let timing = &measurements["spans"]["service.workflow_receipt"];
    eprintln!("workflow receipt {timing}");
    assert_eq!(timing["calls"], 1);
    assert!(timing["total_ms"].as_f64().unwrap() >= 5000.0);
    assert_eq!(hits.get(), 1);
    assert_eq!(done["step"], 4);
    assert_eq!(done["jobs"], json!([NOTE]));
    assert!(done["intent"].is_null());
    let db = Ledger::open(&scene.w)?;
    assert!(db.read().get("external_fact.v1", command)?.is_some());
    assert_eq!(db.read().get("probe", "b")?, Some(json!(true)));
    Ok(())
}
