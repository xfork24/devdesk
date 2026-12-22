//! The executor on a real package project and ledger. The worker's turns are
//! written into the request directly; everything the pilot does goes through
//! the public service interface.
use super::*;
use crate::{domains::multi_domain_tests::test_archive, workspace::RequestOrigin};
use devdesk_core::Command;

struct Scene {
    _dir: tempfile::TempDir,
    app: Arc<App>,
    w: Arc<Workspace>,
    job: Value,
    plan: Value,
}

fn grantor() -> Value {
    json!({"subject_id":"keeper","source":"domain_service"})
}

fn scene() -> Result<Scene> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let service = json!({"id":"gamma.report","version":1,"title":"Report","handler":"gamma.report",
        "input_schema":{"type":"object"},"modes":["none","interactive"],"max_files":2});
    let packages = w.domain_packages()?;
    let installed = packages.install(&test_archive("gamma", "1.0.0", Some(service)))?;
    let digest = text(&installed, "digest")?.to_owned();
    let epoch = packages.activate(&digest, packages.epoch()?, |_| Ok(()), |_| Ok(()))?;
    let project = packages.with_workflow(
        Some("gamma"),
        epoch,
        ("gamma.flow:1", Some("rust"), None),
        |pkg| {
            let row = w.create_project(
                RequestOrigin::Fixture,
                Command {
                    command_id: uid(),
                    target: None,
                    expected_revision: None,
                    payload: json!({"title":"gamma"}),
                },
                |id| packages.bind_project(id, pkg.digest),
            )?;
            Ok(text(&row, "id")?.to_owned())
        },
    )?;
    packages.release_gate("gamma", "release", Some(&project))?;
    let original = b"signed original";
    let plan = json!({"kind":"service","service":"gamma.report","version":1,
        "pilot":{"source":"site","organization":"org","subject":"buyer"},
        "first":{"input":{"name":"x"},"expected":{"total":3},
            "files":[{"name":"in.txt","sha256":MaterialRef::digest(original),
                "content_base64":STANDARD.encode(original)}],
            "responses":[{"role":"requester","action":"confirm","answer":{"ok":true}},
                {"role":"reviewer","action":"approve","answer":{}}]}});
    let mut signed = plan.clone();
    signed["first"]["files"][0]
        .as_object_mut()
        .unwrap()
        .remove("content_base64");
    let job = json!({"release_id":"release","installed_digest":digest,"epoch":epoch,"project":project,
        "opened_at":now() - 1,"state":"awaiting_first",
        "candidate":{"domain":"gamma","plan":signed,"baseline":{"impacts":[]}}});
    release::open(&w, &job)?;
    let app = rest_tests::app(w.clone(), "127.0.0.1:1".parse().unwrap());
    Ok(Scene {
        _dir: dir,
        app,
        w,
        job,
        plan,
    })
}

impl Scene {
    fn pass(&self) -> Result<()> {
        drive(&self.app, &self.job, &self.plan, &grantor())
    }

    fn request(&self) -> Result<Value> {
        let db = Ledger::open(&self.w)?;
        let tx = db.read();
        let id = of(&tx, "release")?.unwrap()["request_id"].clone();
        tx.load(id.as_str().unwrap())
    }

    /// One turn of the service's own worker.
    fn worker(&self, change: impl FnOnce(&mut Value)) -> Result<()> {
        let mut r = self.request()?;
        change(&mut r);
        Ledger::open(&self.w)?.write(|tx| tx.save(&mut r, "progress", json!({})))
    }

    fn asks(&self, role: &str, action: &str) -> Result<()> {
        self.worker(|r| {
            r["status"] = json!("waiting_interaction");
            r["interaction"] = json!({"interaction_id":uid(),"revision":9,"role":role,
                "actions":[action],"data":{"question":"可以吗"},"schema":{"type":"object"}});
        })
    }
}

#[test]
fn the_platform_places_the_signed_first_order_and_says_so() -> Result<()> {
    let mut scene = scene()?;
    scene.pass()?;
    let placed = scene.request()?;
    assert_eq!(placed["input"], json!({"name":"x"}));
    assert_eq!(placed["pilot_release"], "release");
    assert_eq!(
        (
            &placed["source"],
            &placed["subject"],
            &placed["organization"]
        ),
        (&json!("site"), &json!("buyer"), &json!("org"))
    );
    assert_eq!(placed["interaction_mode"], "interactive");
    assert_eq!(placed["files"].as_array().unwrap().len(), 1);
    scene.pass()?;
    assert_eq!(
        scene.request()?["id"],
        placed["id"],
        "one order, however often it looks"
    );

    scene.asks("requester", "confirm")?;
    scene.pass()?;
    scene.asks("reviewer", "approve")?;
    scene.pass()?;
    let answered = scene.request()?;
    assert_eq!(answered["decisions"].as_array().unwrap().len(), 2);
    assert_eq!(answered["receipt"]["action"], "approve");

    let project = text(&scene.job, "project")?.to_owned();
    let sealed = scene.w.project_engine(Some(&project))?.seal_material(
        &project,
        "out.txt",
        "result",
        b"delivered",
    )?;
    scene.worker(|r| {
        r["status"] = json!("completed");
        r["result"] = json!({"total":3});
        r["files"]
            .as_array_mut()
            .unwrap()
            .push(json!({"file_id":sealed.material_id,"kind":"final","reference":sealed}));
    })?;
    assert!(
        release::first(&scene.w, &scene.job)?.is_none(),
        "nothing was taken yet"
    );
    scene.pass()?;
    let first = release::first(&scene.w, &scene.job)?.expect("taken and compared");
    assert_eq!(first["executor"]["kind"], "platform");
    assert_eq!(first["executor"]["on_behalf_of"]["subject_id"], "keeper");
    assert_eq!(first["downloads"].as_array().unwrap().len(), 1);
    scene.job["first"] = first;
    scene.job["state"] = json!("awaiting_discovery");
    assert!(release::discovered(&scene.w, &scene.job)?.is_none());
    scene.pass()?;
    assert!(release::discovered(&scene.w, &scene.job)?.is_some());
    close(&scene.w, "release")?;
    let scope = scope(&json!({"project_id":project,"service":"gamma.report","version":1}))?;
    assert!(
        Ledger::open(&scene.w)?
            .read()
            .live_grants(&scope)?
            .is_empty()
    );
    Ok(())
}

#[test]
fn an_unsigned_question_a_signature_or_a_missing_original_stops_the_run() -> Result<()> {
    let mut scene = scene()?;
    let refused = |scene: &Scene| scene.pass().unwrap_err();
    let files = scene.plan["first"]["files"].take();
    scene.plan["first"]["file_sha256"] = json!(["a".repeat(64)]);
    assert_eq!(refused(&scene).code, "first_order_needs_a_person");
    scene.plan["first"]["files"] = files;
    scene.plan["first"]
        .as_object_mut()
        .unwrap()
        .remove("file_sha256");
    scene.pass()?;
    // The service asks for a confirmation in a role nobody signed an answer for.
    scene.asks("reviewer", "approve")?;
    let wrong = refused(&scene);
    assert!(wrong.message.contains("可以吗"), "{}", wrong.message);
    scene.asks("approver", "approve")?;
    assert!(refused(&scene).message.contains("不能代签"));
    scene.asks("requester", "confirm")?;
    scene.pass()?;
    scene.asks("requester", "confirm")?;
    assert_eq!(refused(&scene).code, "first_order_needs_a_person");
    assert_eq!(scene.request()?["decisions"].as_array().unwrap().len(), 1);
    Ok(())
}

#[test]
fn a_restart_between_submission_and_its_record_keeps_the_same_order() -> Result<()> {
    let scene = scene()?;
    scene.pass()?;
    let placed = scene.request()?["id"].clone();
    Ledger::open(&scene.w)?.write(|tx| tx.put(RUN, "release", &Value::Null))?;
    scene.pass()?;
    assert_eq!(scene.request()?["id"], placed);
    Ok(())
}
