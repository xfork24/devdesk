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
        "source_basis":{"contract":{"facts":[fact]}},
        "question":{"id":"question-one","text":"Time zone?"}});
    let signed = json!({"id":"question-one","text":"Time zone?","allow_supervisor":true});
    assert_eq!(service_question(&t), Some(signed.clone()));
    t["question"]["text"] = json!(r#"@question {"question":"Time zone?"}"#);
    assert_eq!(service_question(&t), Some(signed));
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
