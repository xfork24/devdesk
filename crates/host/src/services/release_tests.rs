use super::*;

/// Submit through the workbench ledger. Only the worker's file effect is
/// represented by an already sealed file in this synthetic transport fixture.
pub(crate) fn complete_workbench_workbook(
    workspace: &Workspace,
    archive: &MaterialRef,
    input: &MaterialRef,
    output: &MaterialRef,
) -> Result<Value> {
    let params = json!({"project_id":input.project_id,"service":"demo.record","version":1,
        "request_key":uid(),"input":{"name":"trial"},"files":[input]});
    let contract = json!({"id":"demo.record","version":1,"handler":"stock",
        "modes":["none"],"min_files":1,"max_files":1,
        "input_schema":{"type":"object"},"output_schema":{"type":"object"}});
    Ledger::open(workspace)?.write(|tx| {
        let access = Access::authorize(tx, &Credential::Local("tester".into(), true), &params)?;
        let receipt =
            requests::submit(tx, workspace, &access, &params, &archive.sha256, &contract)?;
        let mut row = tx.load(text(&receipt, "request_id")?)?;
        row["files"]
            .as_array_mut()
            .unwrap()
            .push(requests::file(json!(output), "intermediate")?);
        runner::finish(
            tx,
            &mut row,
            &json!({"kind":"complete","files":[output.material_id],
            "result":{"detail":output.material_id}}),
        )?;
        tx.save(&mut row, "request.completed", json!({}))?;
        Ok(receipt["request_id"].clone())
    })
}

fn fixture() -> Value {
    json!({"release_id":"release","installed_digest":"candidate","epoch":3,"opened_at":now(),"project":"pilot",
    "candidate":{"domain":"demo","plan":{"kind":"service","service":"demo.record","version":1,
        "pilot":{"source":"client","organization":"org","subject":"pilot"},
        "first":{"input":{"name":"trial"},"expected":{"name":"trial","detail":{"$sha256":"content"}}}},
        "baseline":{"pilot":"pilot","impacts":[{"project":"pilot","services":[
            {"scope":"retained","service":"demo.record","version":1,"visible":true,"published":"previous","audiences":[]},
            {"scope":"disabled","service":"demo.lookup","version":1,"visible":false,"published":null,"audiences":[]}
        ]}]}}})
}

#[test]
fn managed_service_rejects_ambiguous_scope_and_unsettled_work() -> Result<()> {
    let job = fixture();
    let plan = &job["candidate"]["plan"];
    let baseline = &job["candidate"]["baseline"];
    let idle = BTreeMap::new();
    let none = json!([]);
    preflight(baseline, plan, &idle, &none)?;
    for (path, value) in [
        ("/impacts/0/project", json!("other")),
        ("/impacts/0/services/0/audiences", json!(["other-customer"])),
    ] {
        let mut changed = baseline.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert!(preflight(&changed, plan, &idle, &none).is_err(), "{path}");
    }
    // Running requests block a switch only for the services it replaces.
    let busy = BTreeMap::from([("retained".to_owned(), 2)]);
    let error = preflight(baseline, plan, &busy, &none).unwrap_err();
    assert!(error.message.contains("demo.record:1"), "{}", error.message);
    preflight(baseline, plan, &busy, &json!(["demo.record:1"]))?;
    assert!(preflight(baseline, plan, &busy, &json!(["demo.lookup:1"])).is_err());
    Ok(())
}

#[test]
fn managed_service_pilot_tracks_the_exact_download_and_public_listing() -> Result<()> {
    check_pilot_delivery(None)
}

#[test]
fn managed_service_pilot_checks_the_reviewed_dynamic_file() -> Result<()> {
    check_pilot_delivery(Some(WorkbookSource::Trial))
}

#[test]
fn managed_service_pilot_checks_the_signed_generated_file_after_h2() -> Result<()> {
    check_pilot_delivery(Some(WorkbookSource::Generated))
}

enum WorkbookSource {
    Trial,
    Generated,
}

#[test]
fn inactive_pilot_requires_drained_calls_and_no_prior_access() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let job = fixture();
    let candidate = &job["candidate"];
    let check = || require_inactive_pilot(&w, &candidate["baseline"], &candidate["plan"]);
    let (key, _) = pilot_spec(&job)?;
    let mut db = Ledger::open(&w)?;
    check()?;
    for kind in ["pilot", "pending_discovery", "published"] {
        db.write(|tx| tx.put(kind, &key, &json!("old")))?;
        assert!(check().is_err());
        db.write(|tx| tx.put(kind, &key, &Value::Null))?;
    }
    db.write(|tx| {
        tx.put(
            "grant",
            "old",
            &json!({"scope":key,"expires_at":now()+60000}),
        )
    })?;
    assert!(check().is_err());
    db.write(|tx| tx.put("grant", "old", &Value::Null))?;
    check()?;
    let mut request = json!({"id":"old","scope":key,"owner":"pilot","status":"running"});
    db.write(|tx| tx.save(&mut request, "request.started", json!({})))?;
    assert!(check().is_err());
    request["status"] = json!("cancelled");
    db.write(|tx| tx.save(&mut request, "request.cancelled", json!({})))?;
    check()
}

fn local_job() -> Value {
    let mut job = fixture();
    job["candidate"]["plan"]["pilot"] =
        json!({"source":"host","subject":"keeper","ttl_seconds":60});
    // Two days ago: the signed `ttl_seconds` ran out long since.
    job["opened_at"] = json!(now() - 2 * 86_400_000);
    job
}

#[test]
fn a_local_pilot_counts_like_an_external_one_and_is_never_hurried() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut job = local_job();
    job["candidate"]["plan"]["first"]["responses"] =
        json!([{"role":"requester","action":"confirm","answer":{"ok":true}}]);
    let (key, channel) = pilot_spec(&job)?;
    let file = json!({"file_id":"file","kind":"final","reference":{"sha256":"content"}});
    let request = |owner: &str| {
        json!({"id":"first","project_id":"pilot","scope":key,"digest":"candidate","owner":owner,
            "source":"host","service":"demo.record","version":1,"input":{"name":"trial"},
            "result":{"name":"trial","detail":"file"},"files":[file],"status":"completed",
            "decisions":[{"role":"requester","action":"confirm","answer_digest":hash(&json!({"ok":false}))}],
            "created_at":now()})
    };
    let spec = json!({"project_id":"pilot","service":"demo.record","version":1});
    let mut db = Ledger::open(&w)?;
    let who = |tx: &Tx<'_>, name: &str| {
        Access::authorize(tx, &Credential::Local(name.into(), true), &spec)
    };
    let pilot = db.write(|tx| {
        tx.put("published", "retained", &json!("previous"))?;
        tx.put("pilot", &key, &channel)?;
        // Another operator of the same Host is another person.
        let other = who(tx, "visitor")?;
        let refused = bind_request(tx, &other, &mut request(&other.owner)).unwrap_err();
        assert!(
            refused.message.contains("keeper") && refused.message.contains("visitor"),
            "{}",
            refused.message
        );
        who(tx, "keeper")
    })?;
    db.write(|tx| {
        let mut placed = request(&pilot.owner);
        bind_request(tx, &pilot, &mut placed)?;
        assert_eq!(placed["pilot_release"], "release");
        tx.save(&mut placed, "request.completed", json!({}))?;
        assert!(needs_readback(tx, &pilot, &placed)?);
        let other = who(tx, "visitor")?;
        download(tx, &other, &placed, &file)
    })?;
    let mut params = spec.clone();
    params["request_id"] = json!("first");
    let pilot_auth = Credential::Local("keeper".into(), true);
    request_operation(&mut db, &w, &pilot_auth, "service.get", &params)?;
    assert!(!needs_readback(
        &db.read(),
        &pilot,
        &db.read().load("first")?
    )?);
    let mut writer = Ledger::open(&w)?;
    writer.write(|_| {
        request_operation(&mut db, &w, &pilot_auth, "service.get", &params)?;
        Ok(())
    })?;
    assert!(
        first(&w, &job)?.is_none(),
        "only the pilot's own download counts"
    );
    db.write(|tx| {
        let placed = tx.load("first")?;
        download(tx, &pilot, &placed, &file)
    })?;
    let evidence = first(&w, &job)?.expect("the local pilot finished the first order");
    assert_eq!(evidence["downloads"].as_array().unwrap().len(), 1);
    assert!(evidence.get("executor").is_none(), "a person placed it");
    // The order reached the signed result with another answer: it is recorded.
    assert_eq!(
        evidence["answers"],
        json!([{"role":"requester","action":"confirm","equal_to_signed":false}])
    );
    job["first"] = evidence;
    discover(&db.read(), &who(&db.read(), "visitor")?, "candidate")?;
    assert!(discovered(&w, &job)?.is_none());
    discover(&db.read(), &pilot, "candidate")?;
    assert!(discovered(&w, &job)?.is_some());
    // The channel closed with the first order.
    assert_eq!(db.read().get("pilot", &key)?, Some(Value::Null));
    Ok(())
}

#[test]
fn a_channel_opened_by_an_earlier_host_stays_the_same_channel() -> Result<()> {
    let (_, channel) = pilot_spec(&fixture())?;
    let mut stored = channel.clone();
    stored["expires_at"] = json!(1);
    stored.as_object_mut().unwrap().remove("subject");
    assert!(same_channel(&stored, &channel));
    stored["owner"] = json!("someone else");
    assert!(!same_channel(&stored, &channel));
    Ok(())
}

#[test]
fn a_pilot_nobody_can_be_is_refused_before_h1() {
    let local = json!({"source":"host","subject":"keeper"});
    let site = json!({"source":"site","organization":"org","subject":"buyer"});
    let named = |pilot: Value| pilot_mismatch(&local, &pilot);
    assert!(named(json!({"source":"host","subject":"keeper"})).is_none());
    let told = named(json!({"source":"host","subject":"张三"})).unwrap();
    assert!(told.contains("subject=\"keeper\""), "{told}");
    assert!(named(json!({"source":"host","subject":"keeper","organization":"o"})).is_some());
    // An operator may name an external pilot; an external client only its own.
    assert!(named(json!({"source":"site","subject":"buyer"})).is_none());
    let outside = |pilot: Value| pilot_mismatch(&site, &pilot);
    assert!(outside(json!({"source":"site","organization":"org","subject":"x"})).is_none());
    assert!(outside(json!({"source":"site","organization":"other","subject":"x"})).is_some());
    assert!(outside(json!({"source":"other","organization":"org","subject":"x"})).is_some());
}

fn check_pilot_delivery(source: Option<WorkbookSource>) -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut job = fixture();
    let (key, channel) = pilot_spec(&job)?;
    let mut grant = job["candidate"]["plan"]["pilot"].clone();
    grant["scope"] = json!(key);
    grant["role"] = json!("requester");
    grant["expires_at"] = json!(now() + 300_000);
    let workbook = source
        .as_ref()
        .map(|source| {
            use crate::domains::release::lifecycle::{
                synthetic_generated_binding, synthetic_trial_binding,
            };
            let plan = job["candidate"]["plan"].clone();
            match source {
                WorkbookSource::Trial => synthetic_trial_binding(plan),
                WorkbookSource::Generated => synthetic_generated_binding(plan),
            }
        })
        .transpose()?;
    let digest = workbook
        .as_ref()
        .map_or("content", |(plan, trial)| {
            plan["first"]["expected"]["detail"]["$sha256"]
                .as_str()
                .or_else(|| trial["first_files"]["detail"].as_str())
                .unwrap()
        })
        .to_owned();
    let file = json!({"file_id":"file","kind":"final","reference":{"sha256":digest,"revision":1}});
    let mut request = json!({"id":"first","project_id":"pilot","scope":key,
        "digest":"candidate","owner":channel["owner"],"organization":"org","source":"client",
        "service":"demo.record","version":1,"input":{"name":"trial"},"result":{"name":"trial","detail":"file"},
        "files":[file],"status":"completed","created_at":now()});
    if let Some((plan, _)) = &workbook {
        job["candidate"]["plan"]["first"]["files"] = plan["first"]["files"].clone();
        job["candidate"]["plan"]["first"]["expected"]["detail"]["$sha256"] = json!(digest);
        request["files"].as_array_mut().unwrap().push(
            json!({"file_id":"input","kind":"input","reference":{"sha256":plan["first"]["files"][0]["sha256"]}}),
        );
    }
    let mut db = Ledger::open(&workspace)?;
    let a = db.write(|tx| {
        tx.put("published", "retained", &json!("previous"))?;
        tx.put("pilot", &key, &channel)?;
        tx.put("grant", "test", &grant)?;
        let a = Access::authorize(tx, &Credential::Bearer("test".into()), &request)?;
        bind_request(tx, &a, &mut request)?;
        tx.save(&mut request, "request.completed", json!({}))?;
        Ok(a)
    })?;
    assert!(matching(&channel, &a, "candidate"));
    assert!(bound_pilot(&db.read(), &request, 3, "candidate")?);
    assert!(!bound_pilot(&db.read(), &request, 4, "candidate")?);
    assert!(!bound_pilot(&db.read(), &request, 3, "other")?);
    for key in [
        "id",
        "scope",
        "pilot_release",
        "owner",
        "project_id",
        "service",
        "version",
        "digest",
    ] {
        let mut changed = request.clone();
        changed[key] = json!("other");
        assert!(!bound_pilot(&db.read(), &changed, 3, "candidate")?, "{key}");
    }
    let mut second = request.clone();
    second["id"] = json!("second");
    assert!(db.write(|tx| bind_request(tx, &a, &mut second)).is_err());
    assert!(!matching(&channel, &a, "other"));
    let other = db.write(|tx| {
        let mut different = grant.clone();
        different["organization"] = json!("other");
        tx.put("grant", "wrong", &different)?;
        Access::authorize(tx, &Credential::Bearer("wrong".into()), &request)
    })?;
    assert!(!matching(&channel, &other, "candidate"));
    db.write(|tx| tx.put("grant", "wrong", &Value::Null))?;
    readback(&db.read(), &a, &request)?;
    let mut dynamic = job.clone();
    dynamic["candidate"]["plan"]["first"]["expected"] = json!({"name":"trial"});
    // A plan that signs only result fields: the file is not refused for
    // lacking a sealed digest, the first order waits until it is collected.
    assert!(first(&workspace, &dynamic)?.is_none());
    dynamic["candidate"]["trial"] =
        json!({"archive_sha256":"candidate","first_files":{"detail":"content"}});
    if let Some((plan, trial)) = workbook {
        dynamic["candidate"]["plan"] = plan;
        dynamic["candidate"]["trial"] = trial;
    }
    assert!(first(&workspace, &dynamic)?.is_none());
    discover(&db.read(), &a, "candidate")?;
    download(&db.read(), &other, &request, &file)?;
    assert!(first(&workspace, &job)?.is_none());
    download(&db.read(), &a, &request, &file)?;
    db.write(|tx| tx.put("grant", "test", &Value::Null))?;
    assert!(first(&workspace, &job).is_err());
    assert!(db.read().get("published", &key)?.is_none());
    db.write(|tx| tx.put("grant", "replacement", &grant))?;
    for (pointer, bad) in [
        ("/candidate/trial/archive_sha256", json!("previous")),
        ("/candidate/trial/first_files/detail", json!("other")),
        ("/candidate/trial/first_files", json!({"unbound":"content"})),
        ("/candidate/trial/first_files", json!({"name":"content"})),
    ] {
        let mut changed = dynamic.clone();
        if let Some(slot) = changed.pointer_mut(pointer) {
            *slot = bad;
            assert!(first(&workspace, &changed).is_err(), "{pointer}");
        }
    }
    assert!(db.read().get("published", &key)?.is_none());
    if source.is_some() {
        job = dynamic;
    }
    if matches!(source, Some(WorkbookSource::Generated)) {
        let mut changed = request.clone();
        changed["files"][0]["reference"]["sha256"] = json!("e".repeat(64));
        db.write(|tx| tx.replace(&changed))?;
        assert!(
            first(&workspace, &job)
                .unwrap_err()
                .message
                .contains("detail")
        );
        db.write(|tx| tx.replace(&request))?;
    }
    let evidence = first(&workspace, &job)?.unwrap();
    assert_eq!(evidence["request_id"], "first");
    assert_eq!(evidence["sha256"], digest);
    assert_eq!(first(&workspace, &job)?.unwrap(), evidence);
    assert_eq!(
        db.read().get("published", "retained")?.unwrap(),
        "candidate"
    );
    assert!(db.read().get("published", "disabled")?.is_none());
    job["first"] = evidence;
    assert!(discovered(&workspace, &job)?.is_none());
    discover(&db.read(), &other, "candidate")?;
    assert!(discovered(&workspace, &job)?.is_none());
    discover(&db.read(), &a, "candidate")?;
    assert!(discovered(&workspace, &job)?.is_some());
    db.write(|tx| tx.put("grant", "replacement", &Value::Null))?;
    restore(&workspace, &job)?;
    restore(&workspace, &job)?;
    assert_eq!(db.read().get("published", "retained")?.unwrap(), "previous");
    assert_eq!(db.read().get("published", &key)?, Some(Value::Null));
    assert_eq!(db.read().get("grant", "replacement")?, Some(Value::Null));
    Ok(())
}

#[test]
fn the_signed_first_order_upload_is_read_from_its_case_files() {
    // Round 7: the signed first order names its originals as case `files`.
    let first = json!({"input":{},"files":[{"material_id":"m","name":"a.png","sha256":"aa"},
        {"material_id":"n","name":"b.png","sha256":"bb"}]});
    assert_eq!(super::signed_upload(&first), json!(["aa", "bb"]));
    // Older definitions still list the digests directly, or upload nothing.
    assert_eq!(
        super::signed_upload(&json!({"file_sha256":["cc"]})),
        json!(["cc"])
    );
    assert_eq!(super::signed_upload(&json!({"input":{}})), json!([]));
}

#[test]
fn each_answer_of_the_first_order_is_compared_with_the_signed_one() {
    let signed = json!({"responses":[{"role":"requester","action":"confirm","answer":{"ok":true}},
        {"role":"approver","action":"approve","answer":{"level":2}}]});
    let given = |role: &str, action: &str, answer: Value| json!({"role":role,"action":action,"answer_digest":hash(&answer)});
    let same = |decisions: Value| -> Vec<bool> {
        super::answers(&signed, &decisions)
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["equal_to_signed"] == true)
            .collect()
    };
    let confirm = given("requester", "confirm", json!({"ok":true}));
    let approve = given("approver", "approve", json!({"level":2}));
    assert_eq!(same(json!([confirm, approve])), [true, true]);
    let other = given("approver", "approve", json!({"level":3}));
    assert_eq!(same(json!([confirm, other])), [true, false]);
    // Another role, another action or another order is not the signed answer.
    let role = given("requester", "approve", json!({"level":2}));
    assert_eq!(same(json!([confirm, role])), [true, false]);
    assert_eq!(same(json!([approve, confirm])), [false, false]);
    // An answer nobody signed, and a signed one nobody gave.
    assert_eq!(
        same(json!([confirm, approve, approve])),
        [true, true, false]
    );
    let skipped = super::answers(&signed, &json!([confirm]));
    assert_eq!(
        skipped[1],
        json!({"role":"approver","action":"approve","equal_to_signed":false,"given":false})
    );
    assert!(!skipped.to_string().contains("level"), "no values");
    assert_eq!(super::answers(&json!({}), &Value::Null), json!([]));
}

#[test]
fn formal_pilot_must_be_independent_within_the_authorized_scope() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut app = json!({"id":"req","status":"running","scope":"test","owner":"owner",
        "source":"client","organization":"org","subject":"applicant"});
    Ledger::open(&w)?.write(|tx| tx.save(&mut app, "request.started", json!({})))?;
    let refusal = |subject: &str, org: &str| {
        pilot_refusal(
            &w,
            "req",
            &json!({
        "verification":{"pilot":{"source":"client","organization":org,"subject":subject}}}),
        )
    };
    assert!(refusal("applicant", "org")?.unwrap().contains("独立"));
    assert!(refusal("pilot", "other")?.is_some());
    assert!(refusal("pilot", "org")?.is_none());
    Ok(())
}
