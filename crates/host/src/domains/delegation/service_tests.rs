use super::*;

#[test]
fn exact_receipt_cannot_be_rebound_to_another_service_or_revision() {
    let entry = handoff::SERVICE_ENTRY;
    let name = "software-development.package-delivery";
    let t = json!({"request":{"destination":"engineering","entry":entry,"request_key":"demo","revision":2,"data":{"service":name}}});
    let input = json!({"request_key":"demo","request_revision":2});
    validate(&t, "engineering", entry, name, &input).unwrap();
    for changed in [
        json!({}),
        json!({"request_key":"demo","request_revision":3}),
        json!({"request_key":"demo","request_revision":2,"script":"ignored"}),
    ] {
        assert!(validate(&t, "engineering", entry, name, &changed).is_err());
    }
    assert!(
        validate(
            &t,
            "engineering",
            entry,
            "software-development.package-change",
            &input
        )
        .is_err()
    );
    assert!(validate(&t, "different", entry, name, &input).is_err());
    assert!(validate(&t, "engineering", handoff::ENTRY, name, &input).is_err());
}
#[test]
fn public_question_excludes_private_summary_and_matches_only_one_exact_fact() {
    let fact = json!({"question":"Time zone?","answer":"UTC+8","reference":"clause-2"});
    let mut t = json!({"request":{"entry":handoff::SERVICE_ENTRY},
        "source_basis":{"confirmation_id":"h1","contract":{"facts":[fact]}},
        "question":{"id":"question-one","text":"Time zone?"}});
    let manual = json!({"id":"question-one","text":"Time zone?","allow_supervisor":false});
    assert_eq!(service_question(&t), Some(manual.clone()));
    t["question"]["text"] = json!(r#"@question {"question":"Time zone?","reference":"other"}"#);
    assert_eq!(service_question(&t), Some(manual));
    t["question"]["text"] = json!(r#"@question {"question":"Time zone?","reference":"clause-2"}"#);
    assert_eq!(
        service_question(&t),
        Some(json!({"id":"question-one","text":"Time zone?",
        "reference":"clause-2","definition":"h1","allow_supervisor":true}))
    );
    t["source_basis"]["contract"]["facts"] = json!([fact, fact]);
    assert_eq!(service_question(&t).unwrap()["allow_supervisor"], false);
    t["question"]["text"] = json!(r#"@question {"question":"Which unit?"}"#);
    assert_eq!(
        service_question(&t).unwrap(),
        json!({"id":"question-one","text":"Which unit?","allow_supervisor":false})
    );
    for raw in [
        "Private decision_ref e4dfff0a. First ‘Time zone?’ then ‘Which unit?’",
        "Internal metadata plus a question?",
        r#"@question {"question":"Time zone?","answer":"UTC+8"}"#,
        r#"@question {"question":"Time zone? Which unit?"}"#,
        r#"@question {"question":"secret decision_ref e4dfff0a"}"#,
        r#"@question {"question":"Where is 10000000-0000-0000-0000-000000000001?"}"#,
        r#"@question {"question":"Check /tmp/dataset?"}"#,
        r#"@question {"question":"Use Bearer private?"}"#,
        r#"@question {"question":"Time zone?"} extra internal notes"#,
    ] {
        t["question"]["text"] = json!(raw);
        assert!(service_question(&t).is_none());
    }
}

const TICKET: &str = "c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3";
const SERVICE: &str = "software-development.package-delivery";

/// One offered ticket in a real project store, as the requester's service finds it.
fn offered(deadline: Value) -> (tempfile::TempDir, Arc<Workspace>, Arc<Engine>) {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let source = w
        .dispatch(
            "project.create",
            json!({"project_id":null,"command_id":devdesk_core::id(),"target":null,"payload":{"title":"source"}}),
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let engine = w.project_engine(Some(&source)).unwrap();
    let ticket = json!({"id":TICKET,"source":source,"root":"root","status":"offered","source_basis":null,
        "service_origin":null,"deadline":deadline,"events":[{"status":"offered","at":0}],
        "request":{"destination":"engineering","entry":handoff::SERVICE_ENTRY,"request_key":"demo",
            "revision":1,"data":{"service":SERVICE}}});
    let gate = json!({"latest_by_key":{"demo":{"id":TICKET,"revision":1}},"pending":[TICKET]});
    for (key, value) in [
        (format!("out:{TICKET}"), ticket),
        ("root:root".to_owned(), gate),
    ] {
        engine
            .store
            .extension_state_put(ledger::NAMESPACE, &key, Some(0), &value)
            .unwrap();
    }
    (root, w, engine)
}

fn check(engine: &Engine) -> Result<()> {
    check_service_ticket(
        engine,
        "root",
        TICKET,
        "engineering",
        handoff::SERVICE_ENTRY,
        SERVICE,
        &json!({"request_key":"demo","request_revision":1}),
    )
}

#[test]
fn a_ticket_without_a_stated_deadline_can_be_picked_up_by_its_service() {
    for (deadline, open) in [
        (Value::Null, true),
        (json!(now() + 60_000), true),
        (json!(now() - 1), false),
    ] {
        let (_root, _w, engine) = offered(deadline.clone());
        assert_eq!(check(&engine).is_ok(), open, "deadline {deadline}");
    }
}

#[test]
fn letting_another_project_in_does_not_stop_work_already_taken_on() {
    let entry = |sources: Value, revision: u64| ExtensionRecord {
        extension_id: "devdesk.delegation.v1".into(),
        key: "entry:e".into(),
        revision,
        value: json!({"sources":sources}),
        updated_at: 0,
    };
    let offered = json!({"source":"a","entry_version":1});
    let taken = json!({"source":"a","entry_version":1,"target_owner":"feature"});
    let again = entry(json!(["a", "b"]), 2);
    assert!(entry_admits(&taken, &again));
    assert!(!entry_admits(&offered, &again));
    assert!(entry_admits(&offered, &entry(json!(["a"]), 1)));
    // Taking the source out stops both.
    assert!(!entry_admits(&taken, &entry(json!(["b"]), 2)));
}

#[test]
fn a_failed_handover_is_noted_on_an_open_ticket_only() {
    let (_root, _w, engine) = offered(Value::Null);
    let item = || ledger::item(&engine, &format!("out:{TICKET}")).unwrap();
    let report = || {
        report_held_up(&engine, "root", TICKET, &err("blocked", "入口已更换")).unwrap();
        item()
    };
    let noted = report();
    assert_eq!(noted.value["status"], "offered");
    assert_eq!(
        noted.value["held_up"],
        json!({"code":"blocked","message":"入口已更换"})
    );
    let closed = ledger::update(&engine, &noted, "cancelled", json!({})).unwrap();
    assert_eq!(report().revision, closed.revision);
}

#[test]
fn a_question_on_a_ticket_without_a_stated_deadline_can_be_answered() {
    for (deadline, open) in [(Value::Null, true), (json!(now() - 1), false)] {
        let (_root, w, engine) = offered(deadline.clone());
        let row = ledger::item(&engine, &format!("out:{TICKET}")).unwrap();
        ledger::update(
            &engine,
            &row,
            "waiting_input",
            json!({"question":{"id":"question-one","text":"Time zone?"}}),
        )
        .unwrap();
        // No recipient takes part, so delivery goes no further than the recorded answer.
        let _ = service_answer(
            &w,
            &engine,
            "root",
            TICKET,
            "question-one",
            "requester",
            &json!({"input":"UTC+8"}),
        );
        let status = ledger::item(&engine, &format!("out:{TICKET}"))
            .unwrap()
            .value["status"]
            .clone();
        assert_eq!(status == "answer_pending", open, "deadline {deadline}");
    }
}
