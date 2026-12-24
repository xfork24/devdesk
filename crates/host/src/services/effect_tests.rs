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
        advance(
            &self.app,
            &self.w,
            &mut db,
            r,
            &self.project,
            Arc::default(),
        )?;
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
