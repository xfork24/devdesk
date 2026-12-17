use super::*;

fn ticket() -> Value {
    json!({"request":{"entry":SERVICE_ENTRY,"request_key":"demo","destination":"engineering",
        "data":{"service":"software-development.package-delivery","title":"example","acceptance":"acceptance","materials":[]}},
        "source_basis":{"authorization_digest":"a".repeat(64),"digest":"b".repeat(64),"output_id":"result","confirmation_id":"h1",
        "contract":{"business_id":"x","service":"demo.delivery","version":1,"baseline_commit":"7".repeat(40),"delivery_modes":["none"],"frontend":"headless","inputs":"synthetic","outputs":"result","permissions":"none",
        "interactions":"none","exceptions":"fail","files":"none","cancellation":"stop","first_use":"synthetic"}}})
}

#[test]
fn v2_offer_requires_the_signed_scope_and_the_right_operation() {
    let original = ticket();
    validate(&original).unwrap();
    let mut repair = original.clone();
    repair["request"]["data"]["service"] = json!("software-development.package-repair");
    let reason = validate(&repair).unwrap_err().message;
    for field in ["data.repair_of", "delegation_id", "report_digest", "defect"] {
        assert!(reason.contains(field));
    }
    repair["request"]["data"]["repair_of"] = json!({"delegation_id":"a".repeat(64),"report_digest":"b".repeat(64),"defect":"missing field"});
    validate(&repair).unwrap();
    let mut projected = repair["request"]["data"].clone();
    assert!(feature(&repair, &mut projected).is_err());
    repair["service_baseline"] = json!("8".repeat(40));
    feature(&repair, &mut projected).unwrap();
    let instructions = projected["implementation_context"]["instructions"]
        .as_str()
        .unwrap();
    assert!(instructions.contains("每个 Task 必须有独立可验证的产品增量"));
    let facts: Value = serde_json::from_str(instructions.lines().last().unwrap()).unwrap();
    assert_eq!(facts["contract"]["baseline_commit"], "7".repeat(40));
    assert_eq!(facts["service_baseline"], "8".repeat(40));
    assert_eq!(
        projected["repair_of"],
        repair["request"]["data"]["repair_of"]
    );
    let mut wrong_type = original.clone();
    wrong_type["request"]["data"]["acceptance"] = json!(["private-case"]);
    let diagnostic = validate(&wrong_type).unwrap_err().message;
    assert!(diagnostic.contains("data.acceptance") && !diagnostic.contains("private-case"));
    for (path, bad) in [
        ("/source_basis/authorization_digest", Value::Null),
        ("/source_basis/contract/baseline_commit", json!("branch")),
        (
            "/request/data/materials",
            json!([{"purpose":"holdout:original"}]),
        ),
        (
            "/request/data/service",
            json!("software-development.prototype"),
        ),
        (
            "/request/data/service",
            json!("software-development.package-repair"),
        ),
        (
            "/request/data/service",
            json!("software-development.package-change"),
        ),
    ] {
        let mut changed = original.clone();
        *changed.pointer_mut(path).unwrap() = bad;
        assert!(validate(&changed).is_err(), "{path}");
    }
    let mut changed = original.clone();
    changed["source_basis"]["extension"] = json!({"domain":"demo","business":"x","intent":"modify","package_path":".",
        "engineering":"engineering","digest":"d".repeat(64),"commit":"7".repeat(40)});
    assert!(validate(&changed).is_err());
    changed["request"]["data"]["service"] = json!("software-development.package-change");
    validate(&changed).unwrap();
    let mut missing_change_baseline = changed.clone();
    missing_change_baseline["source_basis"]["contract"]
        .as_object_mut()
        .unwrap()
        .remove("baseline_commit");
    assert!(validate(&missing_change_baseline).is_err());
    let mut create_without_baseline = original.clone();
    create_without_baseline["source_basis"]["contract"]
        .as_object_mut()
        .unwrap()
        .remove("baseline_commit");
    validate(&create_without_baseline).unwrap();
    let mut create_projected = create_without_baseline["request"]["data"].clone();
    feature(&create_without_baseline, &mut create_projected).unwrap();
    changed["request"]["data"]["contract"] = json!({"version":2});
    assert!(validate(&changed).is_err());
}

#[test]
fn service_candidate_cannot_substitute_an_experiment_or_another_business() {
    let t = ticket();
    let mut projected = t["request"]["data"].clone();
    feature(&t, &mut projected).unwrap();
    assert!(
        projected["implementation_context"]["instructions"]
            .as_str()
            .unwrap()
            .contains("demo.delivery")
    );
    assert!(projected.get("service").is_none());
    let manifest = json!({"id":"demo","version":"1.2.3","services":[{"id":"demo.delivery","version":1,"handler":"demo.work","modes":["none"]}],
       "businesses":[{"id":"x","services":[{"id":"demo.delivery","version":1}]}]});
    let mut proof = json!({"commit":"abc"});
    candidate(&t, &manifest, &mut proof).unwrap();
    assert_eq!(proof["candidate"]["confirmation_id"], "h1");
    for (path, bad) in [
        ("/services/0/version", json!(2)),
        ("/businesses/0/id", json!("unrelated")),
        ("/services/0/modes", json!(["interactive"])),
        ("/services/0/handler", Value::Null),
    ] {
        let mut changed = manifest.clone();
        *changed.pointer_mut(path).unwrap() = bad;
        assert!(candidate(&t, &changed, &mut proof).is_err());
    }
}

#[test]
fn extension_metadata_does_not_copy_customer_evidence() {
    let source = json!({"domain":"test","revision":1,"mode":"light","items":[
        {"id":"D01.a","method":"domain","title":"private title","owner":"private person","evidence":"private source","acceptance":"private case","links":["D02.a"],"refs":["test.flow:2","/private/document.pdf"]},
        {"id":"D04.b","method":"workflow","title":"private flow","owner":"private person","evidence":"private source","acceptance":"private case","links":[],"refs":["builtin-tool-material-process:4"]}
    ]});
    let public = public_blueprint(&source);
    assert_eq!(public["items"][0]["refs"], json!(["test.flow:2"]));
    assert!(!public.to_string().contains("private"));

    let mut t = ticket();
    t["source_basis"]["public_blueprint"] = public;
    let mut projected = t["request"]["data"].clone();
    feature(&t, &mut projected).unwrap();
    let instructions = projected["implementation_context"]["instructions"]
        .as_str()
        .unwrap();
    assert!(instructions.contains("新开发的业务领域包必须充分复用 platform 中的 L0 概念"));
    assert!(!instructions.contains("private"));
    let facts: Value = serde_json::from_str(instructions.lines().last().unwrap()).unwrap();
    assert!(facts["platform"]["domain_protocol"].is_u64());
    assert!(
        facts["platform"]["l0"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    );
    assert!(facts["platform"]["handlers"].is_array());
    assert_eq!(facts["blueprint_scope"]["domain"], json!(["D01.a"]));
    assert_eq!(
        facts["blueprint_scope"]["reused"],
        json!(["D04.b(builtin-tool-material-process:4)"])
    );
}
