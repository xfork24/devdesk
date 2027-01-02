use super::*;

/// The criteria stored in the delegation contract, written out as the
/// delegating side stores them.
fn criteria(service_schema: Value) -> Value {
    let mut service = json!({"id":"demo.delivery","version":1,"handler":"string","internal":false,
        "modes":["none"],"input_schema":service_schema.get("input_schema").cloned().unwrap_or(Value::Null),
        "output_schema":service_schema.get("output_schema").cloned().unwrap_or(Value::Null)});
    for key in [
        "materials",
        "dependencies",
        "operations",
        "resources",
        "min_files",
        "max_files",
    ] {
        if let Some(value) = service_schema.get(key) {
            service[key] = value.clone();
        }
    }
    json!({"package_id":"demo","business":{"id":"x","entry":"none"},"service":service,
        "requires_rpc":[],"first_package":{"businesses":1,"has_ui":false}})
}

/// The entry as the Host publishes it: each service's kind comes from its package.
fn entry() -> Value {
    json!({"name":SERVICE_ENTRY,"service_kinds":{
        "software-development.package-delivery":"delivery",
        "software-development.package-change":"change",
        "software-development.package-repair":"repair"}})
}

fn ticket() -> Value {
    let mut ticket = ticket_without_criteria();
    ticket["source_basis"]["acceptance_criteria"] = criteria(json!({}));
    ticket
}

fn ticket_without_criteria() -> Value {
    json!({"request":{"entry":SERVICE_ENTRY,"request_key":"demo","destination":"engineering",
        "data":{"service":"software-development.package-delivery","title":"example","acceptance":"acceptance","materials":[]}},
        "source_basis":{"authorization_digest":"a".repeat(64),"digest":"b".repeat(64),"output_id":"result","confirmation_id":"h1",
        "contract":{"business_id":"x","service":"demo.delivery","version":1,"baseline_commit":"7".repeat(40),"delivery_modes":["none"],"frontend":"headless","inputs":"synthetic","outputs":"result","permissions":"none",
        "interactions":"none","exceptions":"fail","files":"none","cancellation":"stop","first_use":"synthetic"}}})
}

#[test]
fn v2_offer_requires_the_signed_scope_and_the_right_operation() {
    let original = ticket();
    validate(&original, &entry()).unwrap();
    let mut repair = original.clone();
    repair["request"]["data"]["service"] = json!("software-development.package-repair");
    let reason = validate(&repair, &entry()).unwrap_err().message;
    for field in ["data.repair_of", "delegation_id", "report_digest", "defect"] {
        assert!(reason.contains(field));
    }
    repair["request"]["data"]["repair_of"] = json!({"delegation_id":"a".repeat(64),"report_digest":"b".repeat(64),"defect":"missing field"});
    validate(&repair, &entry()).unwrap();
    let mut projected = repair["request"]["data"].clone();
    assert!(feature(&repair, &entry(), &mut projected).is_err());
    repair["service_baseline"] = json!("8".repeat(40));
    feature(&repair, &entry(), &mut projected).unwrap();
    let instructions = projected["implementation_context"]["instructions"]
        .as_str()
        .unwrap();
    assert!(instructions.contains("每个 Task 必须有独立可验证的产品增量"));
    assert!(instructions.contains("研发环境没有可另行调用的 Host"));
    assert!(instructions.contains("AGENTS.md") && instructions.contains("tests/package.test.mjs"));
    assert!(!instructions.contains("docs/design/reference/"));
    let facts: Value = serde_json::from_str(instructions.lines().last().unwrap()).unwrap();
    assert_eq!(facts["contract"]["baseline_commit"], "7".repeat(40));
    assert_eq!(facts["service_baseline"], "8".repeat(40));
    // A repair names evidence too, and its author sees what exists only after the merge.
    let later = facts["evidence_after_merge"].as_array().unwrap();
    for evidence in ["受管构建包", "办结历史", "首单", "停用"] {
        let row = later
            .iter()
            .find(|row| row["evidence"].as_str().unwrap().contains(evidence))
            .unwrap_or_else(|| panic!("{evidence}: {later:?}"));
        for key in ["step", "before_merge"] {
            assert!(!row[key].as_str().unwrap().is_empty(), "{row}");
        }
    }
    assert!(instructions.contains("不得把它们写成合入条件、缺项或暂缓理由"));
    assert_eq!(
        projected["repair_of"],
        repair["request"]["data"]["repair_of"]
    );
    let mut wrong_type = original.clone();
    wrong_type["request"]["data"]["acceptance"] = json!(["private-case"]);
    let diagnostic = validate(&wrong_type, &entry()).unwrap_err().message;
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
        assert!(validate(&changed, &entry()).is_err(), "{path}");
    }
    let mut changed = original.clone();
    changed["source_basis"]["extension"] = json!({"domain":"demo","business":"x","intent":"modify","package_path":".",
        "engineering":"engineering","digest":"d".repeat(64),"commit":"7".repeat(40)});
    assert!(validate(&changed, &entry()).is_err());
    changed["request"]["data"]["service"] = json!("software-development.package-change");
    validate(&changed, &entry()).unwrap();
    let mut missing_change_baseline = changed.clone();
    missing_change_baseline["source_basis"]["contract"]
        .as_object_mut()
        .unwrap()
        .remove("baseline_commit");
    assert!(validate(&missing_change_baseline, &entry()).is_err());
    let mut create_without_baseline = original.clone();
    create_without_baseline["source_basis"]["contract"]
        .as_object_mut()
        .unwrap()
        .remove("baseline_commit");
    validate(&create_without_baseline, &entry()).unwrap();
    let mut create_projected = create_without_baseline["request"]["data"].clone();
    feature(&create_without_baseline, &entry(), &mut create_projected).unwrap();
    changed["request"]["data"]["contract"] = json!({"version":2});
    assert!(validate(&changed, &entry()).is_err());
}

#[test]
fn service_candidate_cannot_substitute_an_experiment_or_another_business() {
    let t = ticket();
    let mut projected = t["request"]["data"].clone();
    feature(&t, &entry(), &mut projected).unwrap();
    assert!(
        projected["implementation_context"]["instructions"]
            .as_str()
            .unwrap()
            .contains("demo.delivery")
    );
    assert!(projected.get("service").is_none());
    let manifest = json!({"id":"demo","version":"1.2.3","has_ui":false,"requires":{"rpc":[]},
       "services":[{"id":"demo.delivery","version":1,"handler":"demo.work","modes":["none"]}],
       "businesses":[{"id":"x","entry":null,"services":[{"id":"demo.delivery","version":1}]}]});
    let mut proof = json!({"commit":"abc"});
    candidate(&t, &manifest, &mut proof, None).unwrap();
    assert_eq!(proof["candidate"]["confirmation_id"], "h1");
    for (path, bad) in [
        ("/services/0/version", json!(2)),
        ("/businesses/0/id", json!("unrelated")),
        ("/services/0/modes", json!(["interactive"])),
        ("/services/0/handler", Value::Null),
    ] {
        let mut changed = manifest.clone();
        *changed.pointer_mut(path).unwrap() = bad;
        assert!(candidate(&t, &changed, &mut proof, None).is_err());
    }
}

#[test]
fn the_contract_blueprint_reaches_the_developer_without_customer_evidence() {
    // The public blueprint as the delegating side writes it into the contract.
    let public = json!({"domain":"test","revision":1,"mode":"light","items":[
        {"id":"D01.a","title":"D01.a","method":"domain","owner":"业务负责人","evidence":"原签署定义","acceptance":"按已签服务契约验收","links":["D02.a"],"refs":["test.flow:2"]},
        {"id":"D04.b","title":"D04.b","method":"workflow","owner":"业务负责人","evidence":"原签署定义","acceptance":"按已签服务契约验收","links":[],"refs":["builtin-tool-material-process:4"]}
    ]});

    let mut t = ticket();
    t["source_basis"]["public_blueprint"] = public;
    let mut projected = t["request"]["data"].clone();
    feature(&t, &entry(), &mut projected).unwrap();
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

/// The failure of the fifth acceptance run: the signed contract lists the
/// materials and file counts of the service, the developer left them out, and
/// only the delegating side noticed.
#[test]
fn a_candidate_without_the_signed_materials_is_refused_before_delivery_and_the_developer_is_told() {
    let mut t = ticket_without_criteria();
    t["source_basis"]["contract"]["service_schema"] = json!({
        "input_schema":{"type":"object"},"output_schema":{"type":"object"},
        "materials":["image/png"],"min_files":1,"max_files":200});
    t["source_basis"]["acceptance_criteria"] =
        criteria(t["source_basis"]["contract"]["service_schema"].clone());

    let mut projected = t["request"]["data"].clone();
    feature(&t, &entry(), &mut projected).unwrap();
    let told = projected["implementation_context"]["instructions"]
        .as_str()
        .unwrap();
    for needed in ["acceptance_criteria", "image/png", "max_files", "200"] {
        assert!(told.contains(needed), "the developer is not told {needed}");
    }

    let service = json!({"id":"demo.delivery","version":1,"handler":"demo.work","modes":["none"],
        "input_schema":{"type":"object"},"output_schema":{"type":"object"}});
    let mut manifest = json!({"id":"demo","version":"1.2.3","has_ui":false,"requires":{"rpc":[]},
        "services":[service],"businesses":[{"id":"x","entry":null,"services":[{"id":"demo.delivery","version":1}]}]});
    let refused = candidate(&t, &manifest, &mut json!({"commit":"abc"}), None)
        .unwrap_err()
        .message;
    for field in [
        "service.materials",
        "service.min_files",
        "service.max_files",
    ] {
        assert!(refused.contains(field), "{refused}");
    }
    manifest["services"][0]["materials"] = json!(["image/png"]);
    manifest["services"][0]["min_files"] = json!(1);
    manifest["services"][0]["max_files"] = json!(200);
    candidate(&t, &manifest, &mut json!({"commit":"abc"}), None).unwrap();
}

#[test]
fn a_request_stored_without_criteria_cannot_be_accepted() {
    let t = ticket_without_criteria();
    assert!(
        validate(&t, &entry())
            .unwrap_err()
            .message
            .contains("验收标准")
    );
}

/// Each modification delegation carries its own acceptance criteria: a later
/// change of requirements is accepted against the later contract only.
#[test]
fn successive_modification_delegations_are_each_accepted_against_their_own_contract() {
    let mut first = ticket();
    first["request"]["data"]["service"] = json!("software-development.package-repair");
    first["request"]["data"]["repair_of"] = json!({"delegation_id":"a".repeat(64),"report_digest":"b".repeat(64),"defect":"service block lacks the file counts"});
    first["source_basis"]["acceptance_criteria"] = criteria(json!({"max_files":200}));
    let mut second = first.clone();
    second["request"]["data"]["repair_of"]["defect"] =
        json!("requirements changed: up to 300 images");
    second["source_basis"]["acceptance_criteria"] = criteria(json!({"max_files":300}));
    validate(&first, &entry()).unwrap();
    validate(&second, &entry()).unwrap();
    let mut manifest = json!({"id":"demo","version":"1.0.1","has_ui":false,"requires":{"rpc":[]},
        "services":[{"id":"demo.delivery","version":1,"handler":"demo.work","modes":["none"],"max_files":200}],
        "businesses":[{"id":"x","entry":null,"services":[{"id":"demo.delivery","version":1}]}]});
    candidate(&first, &manifest, &mut json!({"commit":"c1"}), None).unwrap();
    assert!(candidate(&second, &manifest, &mut json!({"commit":"c1"}), None).is_err());
    manifest["services"][0]["max_files"] = json!(300);
    candidate(&second, &manifest, &mut json!({"commit":"c2"}), None).unwrap();
}

/// The delegating side's analysis of why the last revision stopped reaches the
/// developer as a hint, apart from the signed requirements.
#[test]
fn a_reissued_request_tells_the_developer_why_the_last_attempt_stopped_and_how_to_fix_it() {
    let t = ticket();
    let mut data = t["request"]["data"].clone();
    data["previous_attempt"] = json!({"stopped_because":"候选缺少服务 title",
        "how_to_fix":"domain.json 服务块补上 title"});
    feature(&t, &entry(), &mut data).unwrap();
    let told = data["implementation_context"]["instructions"]
        .as_str()
        .unwrap();
    assert!(told.contains("候选缺少服务 title"));
    assert!(told.contains("domain.json 服务块补上 title"));
    assert!(told.contains("不是新增需求"));
}

#[test]
fn the_service_kind_comes_from_the_package_not_the_service_name() {
    let mut t = ticket();
    t["request"]["data"]["service"] = json!("software-development.fix-up");
    let undeclared = validate(&t, &entry()).unwrap_err().message;
    assert!(undeclared.contains("delegation_kind"), "{undeclared}");
    assert!(
        undeclared.contains("software-development.package-repair（repair）"),
        "{undeclared}"
    );
    // A service of another kind is refused with the ones that fit the signed intent.
    t["request"]["data"]["service"] = json!("software-development.package-change");
    let other = validate(&t, &entry()).unwrap_err().message;
    assert!(
        other.contains("可填：software-development.package-delivery（delivery）"),
        "{other}"
    );
    t["request"]["data"]["service"] = json!("software-development.fix-up");
    let mut named = entry();
    named["service_kinds"]["software-development.fix-up"] = json!("delivery");
    validate(&t, &named).unwrap();
    named["service_kinds"]["software-development.fix-up"] = json!("repair");
    // Declared as a repair, the same name now needs the repaired delivery.
    let wrong = validate(&t, &named).unwrap_err().message;
    assert!(wrong.contains("data.defect"), "{wrong}");
}

#[test]
fn delegated_review_material_stays_with_the_source() {
    for name in [
        "blueprint",
        "public_blueprint",
        "contract",
        "acceptance_criteria",
    ] {
        let mut t = ticket();
        t["request"]["data"][name] = json!({"private":"sealed-file.png"});
        let refusal = validate(&t, &entry()).unwrap_err().message;
        assert!(refusal.contains(&format!("data.{name}")));
        assert!(!refusal.contains("sealed-file"));
    }
    validate(&ticket(), &entry()).unwrap();
}

/// The analyst asked the delegating side for "the text of R1 to C4": the ids
/// travelled, and what they stand for was only in the reviewer's handbook.
#[test]
fn every_review_id_reaches_the_implementing_side_with_what_it_stands_for() {
    let mut t = ticket();
    t["source_basis"]["acceptance_criteria"]["review_ids"] =
        json!(["R1", "R9", "C1", "T1", "A1", "B1"]);
    t["source_basis"]["acceptance_criteria"]["verification"] = json!({"kind":"service","service":"demo.delivery","version":1,
        "business_id":"x","cases":[{"kind":"positive","input":{},"expected":{}}]});
    t["source_basis"]["acceptance_criteria"]["signed_acceptance"] =
        json!([{"id":"B1","text":"研发自动化记录单张耗时"}]);
    let mut projected = t["request"]["data"].clone();
    feature(&t, &entry(), &mut projected).unwrap();
    let instructions = projected["implementation_context"]["instructions"]
        .as_str()
        .unwrap();
    assert!(instructions.contains("研发自动化记录单张耗时"));
    let facts: Value = serde_json::from_str(instructions.lines().last().unwrap()).unwrap();
    let meanings = &facts["review_id_meanings"];
    for (id, part) in [
        ("R1", "包标识"),
        ("R9", "公开用例"),
        ("C1", "verification.cases 的第 1 条（positive）"),
        ("T1", "required_cases"),
        ("A1", "addenda"),
        ("B1", "signed_acceptance"),
    ] {
        assert!(
            meanings[id]
                .as_str()
                .is_some_and(|text| text.contains(part)),
            "{id}: {meanings}"
        );
    }
}
