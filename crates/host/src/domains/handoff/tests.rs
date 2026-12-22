use super::*;
#[test]
fn a_changed_request_requires_a_stopped_receiver_and_fresh_signature_and_delivery() {
    let prior = json!({"status":"cancelled","source_basis":{"confirmation_id":"signed","output_id":"original","digest":"old"},
        "request":{"request_key":"build","revision":1,"destination":"project"}});
    let request = json!({"request_key":"build","revision":2,"destination":"project"});
    let basis = json!({"confirmation_id":"resigned","output_id":"updated","digest":"new"});
    check_replacement(&prior, &request, &basis).unwrap();
    for (key, v) in [
        ("revision", json!(1)),
        ("destination", json!("unrelated")),
        ("request_key", json!("other")),
    ] {
        let mut invalid = request.clone();
        invalid[key] = v;
        assert!(check_replacement(&prior, &invalid, &basis).is_err());
    }
    for key in ["confirmation_id", "output_id", "digest"] {
        let mut stale = basis.clone();
        stale[key] = prior["source_basis"][key].clone();
        assert!(check_replacement(&prior, &request, &stale).is_err());
    }
    let mut pending = prior.clone();
    pending["status"] = json!("cancelling");
    assert!(check_replacement(&pending, &request, &basis).is_err());
}

#[test]
fn an_older_package_cannot_be_used_after_a_new_revision() {
    let latest = json!({"report":{"id":"new","revision":2,"entry":ENTRY}});
    assert!(
        validate_current(&latest, &json!({"route":"delegated","delegation_id":"old"})).is_err()
    );
    assert!(validate_current(&latest, &json!({"route":"direct","delegation_id":""})).is_err());
    validate_current(&latest, &json!({"route":"delegated","delegation_id":"new"})).unwrap();
}
#[test]
fn only_a_proven_stopped_planning_repair_can_be_skipped() {
    let mut old = json!({"id":"original","source":"a","root":"r","source_basis":{"confirmation_id":"h1"},
      "status":"accepted","report":{"package":{"commit":"main"}},
      "request":{"entry":SERVICE_ENTRY,"destination":"b","request_key":"k","revision":2}});
    old["report_digest"] = json!(configuration_hash(&old["report"]));
    let mut next = old.clone();
    next["request"]["revision"] = json!(4);
    next["request"]["data"] = json!({"service":"software-development.package-repair","repair_of":{
        "delegation_id":"original","report_digest":old["report_digest"],"defect":"missing code"}});
    let mut skipped = json!({"source":"a","root":"r","request":next["request"],"source_basis":old["source_basis"],
        "id":ledger::ticket_id("a","r","k",3),"status":"cancelled","delivery":"planning_cancelled",
        "service_baseline":"main","service_stop":true});
    skipped["request"]["revision"] = json!(3);
    validate_repair(&next, &old, |id| {
        assert_eq!(id, skipped["id"]);
        Ok(skipped.clone())
    })
    .unwrap();
    for field in [
        "status",
        "service_stop",
        "source_basis",
        "delivery",
        "report",
        "service_baseline",
        "id",
    ] {
        let mut invalid = skipped.clone();
        invalid[field] = json!("different");
        assert!(
            validate_repair(&next, &old, |_| Ok(invalid.clone())).is_err(),
            "{field}"
        );
    }
    next["request"]["revision"] = json!(5);
    assert!(validate_repair(&next, &old, |_| Ok(skipped.clone())).is_err());
}
#[test]
fn a_repair_may_add_acceptance_cases_but_not_change_what_was_signed() {
    let mut old = json!({"id":"original","source":"a","root":"r","status":"accepted",
        "source_basis":{"confirmation_id":"h1","output_id":"o","digest":"d","authorization":{"step":"implement"},
            "contract":{"goal":"g"},"acceptance_criteria":{"verification":{"cases":[{"kind":"positive"}]}}},
        "report":{"package":{"commit":"main"}},
        "request":{"entry":SERVICE_ENTRY,"destination":"b","request_key":"k","revision":1}});
    old["report_digest"] = json!(configuration_hash(&old["report"]));
    let mut repair = old.clone();
    repair["request"]["revision"] = json!(3);
    repair["request"]["data"] = json!({"service":"repair","repair_of":{
        "delegation_id":"original","report_digest":old["report_digest"],"defect":"empty input"}});
    repair["source_basis"]["acceptance_criteria"]["verification"]["cases"] =
        json!([{"kind":"positive"},{"kind":"negative","reason":"nothing to process"}]);
    // The cancelled planning attempt between them was asked with one more case, too.
    let mut skipped = json!({"source":"a","root":"r","request":repair["request"],
        "source_basis":old["source_basis"],"id":ledger::ticket_id("a","r","k",2),
        "status":"cancelled","delivery":"planning_cancelled","service_baseline":"main","service_stop":true});
    skipped["request"]["revision"] = json!(2);
    validate_repair(&repair, &old, |_| Ok(skipped.clone())).unwrap();
    check_repair_basis(&repair, &old).unwrap();
    for key in [
        "confirmation_id",
        "output_id",
        "digest",
        "authorization",
        "contract",
    ] {
        let mut other = repair.clone();
        other["source_basis"][key] = json!("replaced");
        assert!(check_repair_basis(&other, &old).is_err(), "{key}");
        assert!(
            validate_repair(&other, &old, |_| Ok(skipped.clone())).is_err(),
            "{key}"
        );
    }
    old["report"]["package"] = json!({});
    assert!(check_repair_basis(&repair, &old).is_err());
}
#[test]
fn repair_pins_previous_response_and_revision() {
    let mut old = json!({"id":"first","source":"a","root":"root","status":"reported","report":{"revision":1},
        "request":{"entry":ENTRY,"destination":"b","request_key":"task","revision":1}});
    old["report_digest"] = json!(configuration_hash(&old["report"]));
    let mut new = old.clone();
    new["request"]["revision"] = json!(2);
    new["request"]["data"] = json!({"repair_of":{"delegation_id":"first","report_digest":old["report_digest"],"defect":"wrong total"}});
    validate_repair(&new, &old, |_| unreachable!()).unwrap();
    old["report"]["revision"] = json!(2);
    assert!(validate_repair(&new, &old, |_| unreachable!()).is_err());
    for bad in [
        "../other",
        "private/../outside",
        "/etc",
        ".git/config",
        "pkg/*",
    ] {
        assert!(path(&json!({"implementation_context":{"package_path":bad}})).is_err());
    }
}
