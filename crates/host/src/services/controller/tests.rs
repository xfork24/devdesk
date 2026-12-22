//! Neutral packages exercise the project reader, service writer and original
//! delegation outbox. The provider's model turns are replaced with receipts.
use super::*;
use crate::{domains::multi_domain_tests::test_archive, workspace::RequestOrigin};
use devdesk_core::Command;

fn install(w: &Workspace, name: &str, dependency: Option<Value>) -> Result<(String, u64)> {
    let mut service = json!({"id":format!("{name}.check"),"version":1,"title":"Check",
        "handler":format!("{name}.check"),"internal":true,"input_schema":{"type":"object"},
        "modes":["interactive"]});
    if let Some(dep) = dependency {
        service["dependencies"] = json!([dep]);
    }
    let packages = w.domain_packages()?;
    let archive = test_archive(name, "1.0.0", Some(service));
    let installed = packages.install(&archive)?;
    let epoch = packages.activate(
        text(&installed, "digest")?,
        packages.epoch()?,
        |_| Ok(()),
        |_| Ok(()),
    )?;
    packages.with_workflow(
        Some(name),
        epoch,
        (&format!("{name}.flow:1"), Some("rust"), None),
        |pkg| {
            let row = w.create_project(
                RequestOrigin::Fixture,
                Command {
                    command_id: uid(),
                    target: None,
                    expected_revision: None,
                    payload: json!({"title":name}),
                },
                |id| packages.bind_project(id, pkg.digest),
            )?;
            let id = text(&row, "id")?.to_owned();
            w.project_engine(Some(&id))?
                .adopt_domain_sources(pkg.sources)?;
            Ok((id, epoch))
        },
    )
}

#[test]
fn neutral_controller_call_recovers_question_result_and_stop() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let (target, _) = install(&w, "beta", None)?;
    let dep = json!({"service":"beta.check","version":1,"workflows":["alpha.flow:1"]});
    assert!(!permitted(&dep, "alpha.flow:2", None));
    assert!(permitted(&dep, "variant", Some("alpha.flow:1")));
    let (project, epoch) = install(&w, "alpha", Some(dep))?;
    let started=w.dispatch_with_receipt("workflow.start",json!({
        "project_id":project,"command_id":uid(),"target":project,
        "expected_revision":devdesk_core::project_creation::INITIAL_PROJECT_REVISION,
        "payload":{"workflow_ref":"alpha.flow:1","orchestration":{"mode":"rust"},"inputs":{}}
    }),Some(epoch))?.value;
    let source = w.project_engine(Some(&project))?;
    let root = text(&started, "id")?;
    let header = WorkflowHeaderFacts::read(&source, root)?;
    let args = json!({"action":"call","service":"beta.check","version":1,"input":{"question":"precision"}});
    assert!(catalog(&w, &header, &args).is_err());
    let spec = json!({"service":"alpha.check","version":1,"project_id":project,"enabled":true,"source":"workflow",
        "target_project_id":target,"target_service":"beta.check","target_version":1});
    Ledger::open(&w)?.write(|tx| {
        let op = Access::authorize(tx, &Credential::Local("op".into(), true), &spec)?;
        registry::admin(tx, &w, &op, "service.bind", &spec)?;
        Ok(())
    })?;
    let selected = catalog(&w, &header, &args)?;
    assert_eq!(selected["destination"], target);
    assert_eq!(
        catalog(&w, &header, &json!({"action":"catalog"}))?["items"][0]["id"],
        "beta.check"
    );
    let mut illegal = args.clone();
    illegal["files"] = json!(["unrelated"]);
    assert!(catalog(&w, &header, &illegal).is_err());

    for cancel in [false, true] {
        let id = hash(&(root, cancel));
        let out = format!("out:{id}");
        let ticket = json!({"id":id,"digest":hash(&args),"root":root,"member":root,"source":project,
            "service_origin":selected["origin"],"request":{"destination":target,"data":{"input":args["input"]}},
            "execution":header.instance.steps[0].id,"plan_revision":header.instance.active_plan_revision_id,
            "remaining":0,"chain":[project],"deadline":now()+60000,"created_at":now(),"status":"offered","events":[]});
        let put = |key: &str, value: &Value| {
            source
                .store
                .extension_state_put(ledger::NAMESPACE, key, None, value)
        };
        put(&format!("root:{root}"), &json!({"pending":[id]}))?;
        put(&format!("job:{id}"), &json!(id))?;
        let row = put(&out, &ticket)?;
        // Simulate losing the original acknowledgement after the service
        // ledger commits but before the source records the target.
        let child = Ledger::open(&w)?
            .write(|tx| Ok(anchor(tx, &w, &ticket)?["calls"][0]["child"].clone()))?;
        let child = child.as_str().unwrap();
        drive(&w, &source, &row)?;
        let running = ledger::item(&source, &out)?;
        assert_eq!(running.value["target_root"], child);
        assert!(ledger::require_settled(&source, root).is_err());
        drive(&w, &source, &running)?;
        assert_eq!(ledger::item(&source, &out)?.revision, running.revision);
        if cancel {
            let stop = ledger::update(&source, &running, "cancelling", json!({"reason":"abort"}))?;
            drive(&w, &source, &stop)?;
            assert!(ledger::require_settled(&source, root).is_err());
            Ledger::open(&w)?.write(|tx| {
                let mut c = tx.load(child)?;
                assert_eq!(c["status"], "cancelling");
                c["status"] = json!("cancelled");
                tx.save(&mut c, "request.cancelled", json!({}))
            })?;
            drive(&w, &source, &ledger::item(&source, &out)?)?;
            assert_eq!(
                ledger::item(&source, &out)?.value["stop_receipt"]["request_id"],
                child
            );
        } else {
            let interaction = json!({
                "interaction_id":"q","role":"requester","relay":true,"revision":2,
                "actions":["answer"],"data":{"question":"Round?"},
                "schema":{"type":"object","properties":{"input":{"type":"string"}}}
            });
            let mut approval = interaction.clone();
            approval["role"] = json!("approver");
            assert!(prompt(&approval).is_err());
            Ledger::open(&w)?.write(|tx| {
                let mut c = tx.load(child)?;
                c["status"] = json!("waiting_interaction");
                c["interaction"] = interaction;
                tx.save(
                    &mut c,
                    "progress",
                    json!({"stage":"checking","secret":"hidden"}),
                )?;
                tx.save(&mut c, "interaction.required", json!({}))
            })?;
            drive(&w, &source, &running)?;
            let q = ledger::item(&source, &out)?;
            assert_eq!(q.value["question"]["text"], "Round?");
            assert_eq!(q.value["progress"], json!({"stage":"checking"}));
            let a = ledger::update(
                &source,
                &q,
                "answer_pending",
                json!({"answer":{"question_id":"q",
                "input":"yes","subject":"user","materials":[]}}),
            )?;
            Ledger::open(&w)?.write(|tx| project_ticket(tx, &w, &source, &a, false))?;
            drive(&w, &source, &a)?;
            Ledger::open(&w)?.write(|tx| {
                let mut c = tx.load(child)?;
                assert_eq!(c["receipt"]["answer"]["input"], "yes");
                assert_eq!(c["decisions"].as_array().unwrap().len(), 1);
                c["status"] = json!("completed");
                c["result"] = json!({"rounded":true});
                tx.save(&mut c, "request.completed", json!({}))
            })?;
            drive(&w, &source, &ledger::item(&source, &out)?)?;
            let receipt = ledger::item(&source, &out)?;
            assert_eq!(receipt.value["report"]["result"]["rounded"], true);
            assert!(ledger::review(&source, &id, receipt.revision, "manager", "forged").is_err());
            ledger::review(
                &source,
                &id,
                receipt.revision,
                "manager",
                text(&receipt.value, "report_digest")?,
            )?;
        }
        ledger::require_settled(&source, root)?;
        drive(&w, &source, &ledger::item(&source, &out)?)?;
        assert!(ledger::get(&source, &format!("job:{id}"))?.is_none());
    }
    Ledger::open(&w)?.write(|tx| {
        tx.put(
            "workflow_owner",
            &hash(&(&project, root)),
            &json!("existing"),
        )
    })?;
    assert!(catalog(&w, &header, &args).is_err());
    assert_eq!(
        catalog(&w, &header, &json!({"action":"catalog"}))?["route"],
        "parent"
    );
    Ok(())
}

/// Reinstalling the provider's package leaves the approved binding naming the
/// old package. Its status says so, and re-authorizing it by its id restores it.
#[test]
fn a_binding_goes_stale_when_the_provider_is_reinstalled_and_is_authorized_again_by_its_id()
-> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let (target, _) = install(&w, "beta", None)?;
    let dep = json!({"service":"beta.check","version":1});
    let (project, _) = install(&w, "alpha", Some(dep))?;
    let status = |w: &Workspace| -> Result<Value> {
        Ok(binding_status(w, &project, "alpha.check", 1)?[0].clone())
    };
    assert_eq!(status(&w)?["status"], "missing");
    let spec = json!({"service":"alpha.check","version":1,"project_id":project,"enabled":true,
        "target_project_id":target,"target_service":"beta.check","target_version":1});
    let bind = |w: &Workspace, spec: &Value| -> Result<Value> {
        Ledger::open(w)?.write(|tx| {
            let op = Access::authorize(tx, &Credential::Local("op".into(), true), spec)?;
            registry::admin(tx, w, &op, "service.bind", spec)
        })
    };
    let first = bind(&w, &spec)?;
    assert_eq!(status(&w)?["status"], "bound");

    // The provider's package is reinstalled with other content.
    let packages = w.domain_packages()?;
    let service = json!({"id":"beta.check","version":1,"title":"Check v2","handler":"beta.check",
        "internal":true,"input_schema":{"type":"object"},"modes":["interactive"]});
    let installed = packages.install(&test_archive("beta", "1.0.1", Some(service)))?;
    packages.activate(
        text(&installed, "digest")?,
        packages.epoch()?,
        |_| Ok(()),
        |_| Ok(()),
    )?;

    let stale = status(&w)?;
    assert_eq!(stale["status"], "stale", "{stale}");
    assert_eq!(stale["binding_id"], first["binding_id"]);
    // Binding again without naming the approved binding is refused, as before.
    assert!(bind(&w, &spec).is_err());
    let mut again = spec.clone();
    again["expected_binding_id"] = first["binding_id"].clone();
    bind(&w, &again)?;
    assert_eq!(status(&w)?["status"], "bound");
    Ok(())
}

/// Enabling a new package version must not end the requests that run. A request
/// that needs an internal service waits while its binding is not renewed, and goes
/// on with the renewed one although it began on the earlier package.
#[test]
fn a_running_request_waits_for_the_renewed_binding_when_its_own_package_changes() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let (target, _) = install(&w, "beta", None)?;
    let dep = json!({"service":"beta.check","version":1});
    let (project, _) = install(&w, "alpha", Some(dep.clone()))?;
    let spec = json!({"service":"alpha.check","version":1,"project_id":project,"enabled":true,
        "target_project_id":target,"target_service":"beta.check","target_version":1});
    let bind = |w: &Workspace, spec: &Value| -> Result<Value> {
        Ledger::open(w)?.write(|tx| {
            let op = Access::authorize(tx, &Credential::Local("op".into(), true), spec)?;
            registry::admin(tx, w, &op, "service.bind", spec)
        })
    };
    let first = bind(&w, &spec)?;
    let (digest, contract) = definition(&w, &spec)?;
    let running = json!({"project_id":project,"service":"alpha.check","version":1,"digest":digest,
        "contract":contract,"scope":scope(&spec)?,"source":"site","organization":null});
    let find = |w: &Workspace| registry::binding(&Ledger::open(w)?.read(), w, &running, &dep);
    assert_eq!(find(&w)?.0["binding_id"], first["binding_id"]);

    let service = json!({"id":"alpha.check","version":1,"title":"Check v2","handler":"alpha.check",
        "internal":true,"input_schema":{"type":"object"},"modes":["interactive"],"dependencies":[dep]});
    let packages = w.domain_packages()?;
    let installed = packages.install(&test_archive("alpha", "1.1.0", Some(service)))?;
    packages.activate(
        text(&installed, "digest")?,
        packages.epoch()?,
        |_| Ok(()),
        |_| Ok(()),
    )?;
    assert_ne!(definition(&w, &spec)?.0, digest);
    assert_eq!(find(&w).unwrap_err().code, registry::BINDING_STALE);

    let mut again = spec.clone();
    again["expected_binding_id"] = first["binding_id"].clone();
    let renewed = bind(&w, &again)?;
    assert_eq!(find(&w)?.0["binding_id"], renewed["binding_id"]);
    // Taking the authorization away still refuses it.
    let mut off = spec.clone();
    off["enabled"] = json!(false);
    bind(&w, &off)?;
    assert_eq!(find(&w).unwrap_err().code, "permission_denied");
    Ok(())
}

#[test]
fn an_offered_call_goes_on_after_its_own_package_was_upgraded() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let (target, _) = install(&w, "beta", None)?;
    let dep = json!({"service":"beta.check","version":1,"workflows":["alpha.flow:1"]});
    let (project, _) = install(&w, "alpha", Some(dep.clone()))?;
    let spec = json!({"service":"alpha.check","version":1,"project_id":project,"enabled":true,"source":"workflow",
        "target_project_id":target,"target_service":"beta.check","target_version":1});
    let bind = |spec: &Value| -> Result<Value> {
        Ledger::open(&w)?.write(|tx| {
            let op = Access::authorize(tx, &Credential::Local("op".into(), true), spec)?;
            registry::admin(tx, &w, &op, "service.bind", spec)
        })
    };
    let first = bind(&spec)?;
    let (offered_under, _) = definition(&w, &spec)?;
    let id = hash(&"offered before the upgrade");
    // No deadline is stated, so none ends the work.
    let ticket = json!({"id":id,"digest":"signed","root":"root","source":project,"remaining":0,
        "chain":[project],"deadline":null,"created_at":now(),"status":"offered",
        "service_origin":{"consumer":"alpha.check","consumer_version":1,"service":"beta.check","version":1,
            "digest":offered_under,"mode":"interactive","binding_id":first["binding_id"]},
        "request":{"destination":target,"data":{"input":{"question":"precision"}}}});

    let service = json!({"id":"alpha.check","version":1,"title":"Check v2","handler":"alpha.check",
        "internal":true,"input_schema":{"type":"object"},"modes":["interactive"],"dependencies":[dep]});
    let packages = w.domain_packages()?;
    let installed = packages.install(&test_archive("alpha", "1.1.0", Some(service)))?;
    let digest = text(&installed, "digest")?;
    packages.activate(digest, packages.epoch()?, |_| Ok(()), |_| Ok(()))?;
    let accept = || Ledger::open(&w)?.write(|tx| anchor(tx, &w, &ticket));
    // Until the binding is renewed the call waits; it is not refused for good.
    assert_eq!(accept().unwrap_err().code, registry::BINDING_STALE);
    let mut again = spec.clone();
    again["expected_binding_id"] = first["binding_id"].clone();
    bind(&again)?;
    let accepted = accept()?;
    assert_eq!(accepted["digest"], definition(&w, &spec)?.0);
    assert_ne!(accepted["digest"], offered_under);
    assert_eq!(
        accepted["controller_ticket"], ticket["digest"],
        "the same signed request"
    );
    // Work the called service starts finds the calling run, whose grant covers it.
    let child = text(&accepted["calls"][0], "child")?.to_owned();
    let caller = crate::services::approval::caller(&w, &child)?.unwrap();
    assert_eq!(caller.project_id, project);
    assert_eq!(caller.root_instance_id, "root");
    assert!(crate::services::approval::caller(&w, "nobody")?.is_none());
    Ok(())
}
