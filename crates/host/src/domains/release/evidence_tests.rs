use super::*;

const ARCHIVE: &str = "7832540489cc89b60bb4a5f2db7dac0ea7e2e061adca471cc4c4be9ad7d59484";

fn replay(name: &str) -> Value {
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/replay/arch-utilities"
    );
    let text = std::fs::read_to_string(format!("{root}/{name}.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// The recorded design and candidate, completed with the bindings the recorder
/// left out (archive reference, plan, stored criteria).
fn recorded(name: &str) -> (Value, Value) {
    let definition = replay("onboarding/outline-r2")["value"].clone();
    let mut candidate = replay(&format!("acceptance/{name}"))["value"].clone();
    candidate["archive"] = json!({"sha256":ARCHIVE});
    candidate["plan"] = definition["verification"].clone();
    candidate["acceptance_criteria"] = json!({"verification":public(&definition["verification"])});
    candidate["trial"]["definition_sha256"] = json!(configuration_hash(&definition));
    (definition, candidate)
}

fn public(plan: &Value) -> Value {
    let mut plan = plan.clone();
    plan["cases"]
        .as_array_mut()
        .unwrap()
        .retain(|c| c["kind"] != "holdout");
    plan
}

fn judge(definition: &Value, candidate: &Value) -> Vec<&'static str> {
    let plan = &candidate["acceptance_criteria"]["verification"];
    acceptance(definition, candidate, plan)
        .gaps
        .iter()
        .map(|gap| gap.id)
        .collect()
}

/// The same candidate as today's build records it.
fn complete(definition: &Value, mut candidate: Value) -> Value {
    let rules: Vec<Value> = crate::domains::handoff::acceptance::RULES
        .iter()
        .map(|rule| json!({"rule":rule,"result":"passed","source":"receipt"}))
        .collect();
    candidate["trial"]["acceptance"] = json!({"mode":"adopted","rules":rules});
    for row in candidate["trial"]["cases"].as_array_mut().unwrap() {
        if row["kind"] != "negative" {
            row["recognition"] = json!([{"operation":"recognize","engines":[{"engine":"local_model","extension":"ocr.local/1","model":"m"}]}]);
        }
    }
    candidate["trial"]["cases"][0]["restart_verified"] = json!(true);
    candidate["trial"]["page"] = json!({"status":"verified","passed":true,"cases":2});
    candidate["trial"]["scenarios"] = sound_scenarios();
    let holdouts = definition["verification"]["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["kind"] == "holdout")
        .count();
    candidate["holdout_cases"] = json!({"passed":true,"cases":holdouts,
        "receipts":(0..holdouts).map(|n| json!({"request_id":format!("h{n}"),
            "input_sha256":["f".repeat(64)],"passed":true})).collect::<Vec<_>>()});
    candidate
}

/// Acceptance R1 ran twice on a candidate whose hold-out had failed, and R2
/// twice on one without an engine, page, restart or hold-out receipt.
#[test]
fn the_recorded_candidates_are_stopped_before_dispatch_with_every_gap_named_once() {
    let (definition, first) = recorded("candidate-r1");
    let found = judge(&definition, &first);
    for id in [
        "acceptance.delivery_rules",
        "acceptance.holdout",
        "acceptance.recognition",
        "acceptance.restart",
        "acceptance.page",
    ] {
        assert!(found.contains(&id), "{id}: {found:?}");
    }
    let (definition, second) = recorded("candidate-r2");
    let found = judge(&definition, &second);
    for id in [
        "acceptance.holdout",
        "acceptance.recognition",
        "acceptance.restart",
        "acceptance.page",
    ] {
        assert!(found.contains(&id), "{id}: {found:?}");
    }
    // The public cases themselves were sound and are not asked for again.
    assert!(!found.contains(&"acceptance.public_cases"));
    let plan = &second["acceptance_criteria"]["verification"];
    let text = refusal(&acceptance(&definition, &second, plan).gaps);
    assert!(text.contains("来源：") && text.contains("解除："), "{text}");
    for id in &found {
        assert_eq!(text.matches(id).count(), 1, "{id}");
    }
}

#[test]
fn the_recorded_candidate_with_todays_receipts_passes_the_first_dispatch() {
    let (definition, candidate) = recorded("candidate-r2");
    let candidate = complete(&definition, candidate);
    assert_eq!(judge(&definition, &candidate), Vec::<&str>::new());
    let plan = &candidate["acceptance_criteria"]["verification"];
    let open = open_items(&definition, plan);
    assert_eq!(
        open.len(),
        definition["acceptance"].as_array().unwrap().len()
    );
    assert_eq!(open[0]["id"], "B1");
}

#[test]
fn another_build_a_partial_receipt_or_an_untrusted_signature_never_counts() {
    let (definition, candidate) = recorded("candidate-r2");
    let sound = complete(&definition, candidate);
    for (pointer, bad, gap) in [
        (
            "/trial/archive_sha256",
            json!("0".repeat(64)),
            "acceptance.build",
        ),
        (
            "/trial/definition_sha256",
            json!("0".repeat(64)),
            "acceptance.build",
        ),
        ("/plan/version", json!(9), "acceptance.build"),
        ("/signature", json!("self_signed"), "acceptance.trust"),
        (
            "/trial/acceptance/rules/3/result",
            json!("unknown"),
            "acceptance.delivery_rules",
        ),
        (
            "/trial/acceptance/rules",
            json!([]),
            "acceptance.delivery_rules",
        ),
        (
            "/trial/cases/0/digest",
            json!("0".repeat(64)),
            "acceptance.public_cases",
        ),
        (
            "/trial/cases/1/passed",
            json!(false),
            "acceptance.public_cases",
        ),
        // One request cannot stand for two cases.
        (
            "/trial/cases/2/request_id",
            sound["trial"]["cases"][0]["request_id"].clone(),
            "acceptance.public_cases",
        ),
        (
            "/trial/cases/0/operations",
            json!(["service.submit"]),
            "acceptance.answers",
        ),
        ("/holdout_cases/passed", json!(false), "acceptance.holdout"),
        ("/holdout_cases/cases", json!(0), "acceptance.holdout"),
        (
            "/holdout_cases/receipts/0/request_id",
            json!(""),
            "acceptance.holdout",
        ),
        (
            "/holdout_cases/receipts/0/input_sha256",
            json!([]),
            "acceptance.holdout",
        ),
        (
            "/trial/cases/0/restart_verified",
            json!(false),
            "acceptance.restart",
        ),
        ("/trial/page/passed", json!(false), "acceptance.page"),
        (
            "/trial/scenarios/2/status",
            json!("failed"),
            "acceptance.scenarios",
        ),
        ("/trial/scenarios", json!([]), "acceptance.scenarios"),
    ] {
        let mut changed = sound.clone();
        *changed.pointer_mut(pointer).unwrap() = bad;
        assert!(judge(&definition, &changed).contains(&gap), "{pointer}");
    }
}

/// The first order already accepts a service that found nothing to ask about.
#[test]
fn a_service_that_did_not_need_to_ask_is_recorded_not_refused() {
    let (definition, candidate) = recorded("candidate-r2");
    let mut candidate = complete(&definition, candidate);
    candidate["trial"]["cases"][0]["operations"] = json!(["service.submit"]);
    candidate["trial"]["cases"][0]["unasked"] = json!(1);
    let plan = &candidate["acceptance_criteria"]["verification"];
    let found = acceptance(&definition, &candidate, plan);
    let answers = found
        .receipts
        .iter()
        .find(|r| r["id"] == "acceptance.answers")
        .unwrap();
    assert_eq!(
        answers["reference"]["finished_without_asking"],
        json!([candidate["trial"]["cases"][0]["request_id"]]),
        "{answers}"
    );
}

#[test]
fn an_unverified_page_states_the_runners_reason() {
    let (definition, candidate) = recorded("candidate-r2");
    let mut candidate = complete(&definition, candidate);
    candidate["trial"]["page"] =
        json!({"status":"not_verified","passed":false,"reason":"Host 没有配置浏览器"});
    let plan = &candidate["acceptance_criteria"]["verification"];
    let found = acceptance(&definition, &candidate, plan);
    let error = require_complete(&found.gaps).unwrap_err();
    // The operator can fix it, so the build is retried; nobody reworks a delivery.
    assert_eq!(error.code, "configuration_required");
    assert!(error.message.starts_with("[E8]") && error.message.contains("没有配置浏览器"));
}

#[test]
fn a_restart_the_trial_skipped_is_not_the_deliverys_defect() {
    let (definition, candidate) = recorded("candidate-r2");
    let mut candidate = complete(&definition, candidate);
    candidate["trial"]["cases"][0]["restart_verified"] = json!(false);
    let plan = &candidate["acceptance_criteria"]["verification"];
    let error = require_complete(&acceptance(&definition, &candidate, plan).gaps).unwrap_err();
    assert_eq!(error.code, "trial_unavailable");
    assert!(error.message.contains("acceptance.restart"));
}

#[test]
fn an_unsigned_archive_is_refused_before_the_trial_as_a_configuration_gap() {
    require_trusted(&json!("trusted")).unwrap();
    for status in [json!("unsigned"), json!("self_signed"), Value::Null] {
        let error = require_trusted(&status).unwrap_err();
        assert_eq!(error.code, "configuration_required");
        assert!(error.message.contains("受信发布签名"));
    }
}

fn plain(service: Value) -> (Value, Value) {
    let definition = json!({"contract":{"frontend":"headless","service_schema":service},
        "acceptance":["金额按签署口径合计"],
        "verification":{"kind":"service","service":"demo.sum","version":1,
            "cases":[{"kind":"negative","input":{},"expected":{}},
                {"kind":"positive","input":{"n":1},"expected":{"n":1}}]}});
    let row = |kind: &str, id: &str| {
        json!({"kind":kind,"passed":true,"digest":ARCHIVE,"request_id":id,
        "operations":["service.submit","service.get"]})
    };
    let candidate = json!({"build_id":"build:a:b","archive":{"sha256":ARCHIVE},"signature":"trusted",
        "sample":{"sha256":"b".repeat(64)},"plan":definition["verification"],
        "trial":{"archive_sha256":ARCHIVE,"definition_sha256":configuration_hash(&definition),
            "cases":[row("negative","1"),row("positive","2")],"scenarios":sound_scenarios()}});
    (definition, candidate)
}

/// Only what the contract signs is asked for.
#[test]
fn a_service_without_page_state_recognition_or_files_needs_none_of_that_evidence() {
    let (definition, candidate) = plain(json!({}));
    let plan = &definition["verification"];
    let found = acceptance(&definition, &candidate, plan);
    assert!(found.gaps.is_empty(), "{:?}", found.gaps);
    let named: Vec<&str> = found
        .receipts
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert_eq!(
        named,
        [
            "acceptance.build",
            "acceptance.trust",
            "acceptance.public_cases",
            "acceptance.scenarios"
        ]
    );

    // A state write no signed case can show again is left to the examiner.
    let (definition, candidate) = plain(json!({"operations":{"keep":{"effect":"state_put"}}}));
    let plan = &definition["verification"];
    assert!(acceptance(&definition, &candidate, plan).gaps.is_empty());
    assert_eq!(
        open_items(&definition, plan)[1]["id"],
        "state_after_restart"
    );
}

#[test]
fn a_signed_file_needs_its_download_and_a_workbook_its_cells() {
    let (mut definition, _) = plain(json!({}));
    let sha = "d".repeat(64);
    definition["verification"]["cases"][1]["expected"] =
        json!({"list":{"$workbook":{"sheets":[]}},"copy":{"$sha256":sha}});
    let mut candidate = plain(json!({})).1;
    candidate["plan"] = definition["verification"].clone();
    candidate["trial"]["definition_sha256"] = json!(configuration_hash(&definition));
    let plan = &definition["verification"];
    let gaps = |candidate: &Value| acceptance(&definition, candidate, plan).gaps;
    assert_eq!(gaps(&candidate)[0].id, "acceptance.files");
    let row = &mut candidate["trial"]["cases"][1];
    row["operations"] = json!(["service.submit", "service.file"]);
    row["actual"] = json!({"copy":{"sha256":sha}});
    row["workbooks"] = json!([{"stage":"final","basis":"signed","field":"list","sha256":sha}]);
    assert!(gaps(&candidate).is_empty());
    // A header check the writer declared itself is not the signed comparison.
    candidate["trial"]["cases"][1]["workbooks"][0]["basis"] = json!("declared");
    assert!(gaps(&candidate)[0].detail.contains("list"));
}

fn view(state: &str) -> Value {
    let record = replay(&format!("handover/release-{state}"));
    let mut view = json!({"release_id":record["release_id"],"state":record["state"],
        "service":{"digest":record["installed_digest"]}});
    if record["first"].is_object() {
        view["first"] = record["first"].clone();
        view["first"]["signed_files"] =
            json!([{"field":"report_file","sha256":record["first"]["downloads"][0]["sha256"]}]);
    }
    if record["discovery"].is_object() {
        view["discovery"] = record["discovery"].clone();
    }
    view
}

fn hand(view: Value) -> Vec<&'static str> {
    let release = replay("handover/release-handed_over")["release_id"].clone();
    handover(&Handover {
        release_id: &release,
        service: true,
        signed_files: true,
        status: Ok(view),
    })
    .gaps
    .iter()
    .map(|gap| gap.id)
    .collect()
}

/// Handover R1 failed three times for the pick-up, the discovery and the H2
/// digest. Each recorded state now holds the step; the last one passes once the
/// signed H2 travels with it.
#[test]
fn the_recorded_releases_hold_the_hand_over_until_everything_is_attached() {
    let waiting = hand(view("awaiting_first"));
    assert_eq!(waiting.len(), 5, "{waiting:?}");
    let discovering = hand(view("awaiting_discovery"));
    assert_eq!(
        discovering,
        [
            "handover.released",
            "handover.discovery",
            "handover.acceptance"
        ]
    );
    let mut done = view("handed_over");
    assert_eq!(hand(done.clone()), ["handover.acceptance"]);
    done["acceptance"] = json!({"passed":true,"build_id":"build:a:b","report_sha256":"a".repeat(64),
        "archive_sha256":ARCHIVE});
    assert_eq!(hand(done.clone()), Vec::<&str>::new());

    for (pointer, bad, gap) in [
        // Another release, another package, another batch's file.
        ("/release_id", json!("0".repeat(64)), "handover.released"),
        (
            "/acceptance/archive_sha256",
            json!("0".repeat(64)),
            "handover.acceptance",
        ),
        (
            "/discovery/digest",
            json!("0".repeat(64)),
            "handover.discovery",
        ),
        (
            "/first/downloads/0/sha256",
            json!("0".repeat(64)),
            "handover.downloads",
        ),
        ("/first/downloads/0/at", Value::Null, "handover.downloads"),
        ("/first/verified_at", Value::Null, "handover.first_order"),
    ] {
        let mut changed = done.clone();
        *changed.pointer_mut(pointer).unwrap() = bad;
        assert_eq!(hand(changed), [gap], "{pointer}");
    }
}

#[test]
fn a_release_the_host_cannot_vouch_for_says_why() {
    let found = handover(&Handover {
        release_id: &Value::Null,
        service: true,
        signed_files: false,
        status: Err("签署已撤回".into()),
    });
    let text = refusal(&found.gaps);
    assert!(text.contains("签署已撤回") && text.contains("handover.acceptance"));
    assert!(found.missing("handover.downloads").is_none());
}

#[test]
fn the_examiner_cites_every_receipt_and_answers_only_what_is_open() {
    let candidate = json!({"evidence":{"receipts":[{"id":"acceptance.build"},{"id":"acceptance.page"}],
        "open":[{"id":"B1"},{"id":"B2"}]}});
    let opinion =
        |id: &str| json!({"id":id,"verdict":"passed","evidence":"条款一，见 acceptance.page"});
    let report = json!({"receipts":["acceptance.build","acceptance.page"],
        "opinions":[opinion("B1"),opinion("B2")]});
    check_opinions(&report, &candidate).unwrap();
    for (pointer, bad, says) in [
        ("/receipts", json!(["acceptance.build"]), "acceptance.page"),
        (
            "/receipts/1",
            json!("acceptance.invented"),
            "acceptance.invented",
        ),
        ("/opinions", json!([opinion("B1")]), "B2"),
        ("/opinions/1/id", json!("acceptance.page"), "多余"),
        ("/opinions/1/evidence", json!(" "), "evidence"),
        ("/opinions/1/verdict", json!("failed"), "needs_manager"),
    ] {
        let mut wrong = report.clone();
        *wrong.pointer_mut(pointer).unwrap() = bad;
        let error = check_opinions(&wrong, &candidate).unwrap_err();
        assert!(
            error.message.starts_with("[E10]") && error.message.contains(says),
            "{pointer}: {}",
            error.message
        );
    }
    // What nothing recorded shows is said, not hidden and not a refusal.
    let mut partly = report.clone();
    let defer = json!({"reason":"条款写明由申请人确认","first_order_check":"核对申请人的确认时间"});
    partly["opinions"][1]["verdict"] = json!("not_reviewed");
    partly["opinions"][1]["defer"] = defer.clone();
    check_opinions(&partly, &candidate).unwrap();
    // What waits for the first order says why and what is checked then.
    for bad in [
        Value::Null,
        json!("等首单"),
        json!({"reason":" ","first_order_check":"核对确认"}),
        json!({"reason":"条款写明由申请人确认"}),
    ] {
        let mut wrong = partly.clone();
        wrong["opinions"][1]["defer"] = bad;
        let error = check_opinions(&wrong, &candidate).unwrap_err();
        assert!(
            error.message.starts_with("[E10]")
                && error.message.contains("B2")
                && error.message.contains("defer"),
            "{}",
            error.message
        );
    }
    let mut both = report.clone();
    both["opinions"][1]["defer"] = defer.clone();
    let error = check_opinions(&both, &candidate).unwrap_err();
    assert!(error.message.starts_with("[E10]") && error.message.contains("B2"));
    partly["opinions"][0]["verdict"] = json!("not_reviewed");
    partly["opinions"][0]["defer"] = defer;
    let error = check_opinions(&partly, &candidate).unwrap_err();
    assert!(error.message.contains("没有一项得到确认"));
    // A candidate from before the list existed keeps the earlier report.
    check_opinions(&json!({}), &json!({})).unwrap();
}

/// A package signed for GLM-OCR was once served by Apple Vision, which reports
/// full confidence for every reading, wrong ones included.
#[test]
fn only_the_engines_the_contract_chose_are_evidence_of_recognition() {
    let glm = json!({"engine":"local_model","extension":"ocr.local/1","model":"m"});
    let vision = json!({"engine":"apple_vision","model":"Vision"});
    let states_none = json!({"materials":["recognize"]});
    assert!(signed_engine(&states_none, &glm));
    assert!(!signed_engine(&states_none, &vision));
    let both = json!({"materials":["recognize"],"ocr":["ocr.lighton/1","apple_vision"]});
    assert!(signed_engine(&both, &vision));
    assert!(!signed_engine(&both, &glm));
    // A project profile the service looked up is the project's authorization.
    let looks_up = json!({"materials":["ocr_options","recognize"]});
    assert!(signed_engine(
        &looks_up,
        &json!({"engine":"vision_llm","model":"m"})
    ));
}

/// S30: a skipped restart beside an unconfigured page was once judged a defect
/// of the delivery, and the developer was sent to rework sound code.
#[test]
fn a_platform_gap_beside_another_never_blames_the_delivery() {
    let (definition, candidate) = recorded("candidate-r2");
    let mut candidate = complete(&definition, candidate);
    candidate["trial"]["cases"][0]["restart_verified"] = json!(false);
    candidate["trial"]["page"] = json!({"status":"not_verified","passed":false});
    let plan = candidate["acceptance_criteria"]["verification"].clone();
    let gaps = |candidate: &Value| acceptance(&definition, candidate, &plan).gaps;
    let error = require_complete(&gaps(&candidate)).unwrap_err();
    assert_eq!(error.code, "configuration_required");
    assert!(
        error.execution_failure.is_some(),
        "the build is retried as it is"
    );
    for id in ["acceptance.restart", "acceptance.page"] {
        assert!(error.message.contains(id), "{id}: {}", error.message);
    }
    // One item the service itself never did sends the delivery back, and the
    // platform's items stay the platform's.
    for row in candidate["trial"]["cases"].as_array_mut().unwrap() {
        row["recognition"] = json!([]);
    }
    let gaps = gaps(&candidate);
    let error = require_complete(&gaps).unwrap_err();
    assert_eq!(error.code, devdesk_core::UPSTREAM_DEFECT_CODE);
    let owner = |id: &str| gaps.iter().find(|gap| gap.id == id).unwrap().owner;
    assert_eq!(owner("acceptance.recognition"), Owner::Delivery);
    assert_eq!(owner("acceptance.restart"), Owner::Platform);
    assert_eq!(owner("acceptance.page"), Owner::Platform);
    assert_eq!(error.message.matches("责任方：平台").count(), 2);
    assert_eq!(error.message.matches("责任方：研发交付").count(), 1);
}

#[test]
fn public_cases_without_a_readable_file_leave_recognition_to_the_delegating_side() {
    let (mut definition, mut candidate) = plain(json!({"materials":["recognize"]}));
    let judge = |definition: &Value, candidate: &Value| {
        trial_gaps(definition, &definition["verification"], &candidate["trial"])
    };
    let gaps = judge(&definition, &candidate);
    assert_eq!(
        (gaps[0].id, gaps[0].owner),
        ("acceptance.recognition", Owner::Delegating)
    );
    let error = require_complete(&gaps).unwrap_err();
    assert_eq!(error.code, "signed_cases_insufficient");
    let asked = require_checkpoint(&gaps).unwrap_err();
    assert!(asked.message.starts_with("[E11]") && asked.message.contains("needs_input"));
    assert!(asked.execution_failure.is_none(), "a finding, not a retry");
    definition["verification"]["cases"][1]["files"] = json!([{"name":"a.png"}]);
    candidate["trial"]["definition_sha256"] = json!(configuration_hash(&definition));
    assert_eq!(judge(&definition, &candidate)[0].owner, Owner::Delivery);
}

/// D-08: what no public case can state was tried by an operator and pasted in.
/// The runner tries it, and its record says who answers for a failure.
#[test]
fn a_failed_scenario_stops_both_sides_and_names_who_answers_for_it() {
    let (definition, sound) = plain(json!({}));
    let plan = &definition["verification"];
    let fail = |candidate: &mut Value, index: usize, owner: &str| {
        let row = &mut candidate["trial"]["scenarios"][index];
        row["status"] = json!("failed");
        row["owner"] = json!(owner);
        row["reason"] = json!("实际：可以下载");
    };
    let gaps = |candidate: &Value| trial_gaps(&definition, plan, &candidate["trial"]);
    assert!(gaps(&sound).is_empty());

    let mut platform = sound.clone();
    fail(&mut platform, 1, "platform");
    let found = gaps(&platform);
    assert_eq!(
        (found[0].id, found[0].owner),
        ("acceptance.scenarios", Owner::Platform)
    );
    let retried = require_checkpoint(&found).unwrap_err();
    assert_eq!(retried.code, "trial_unavailable");
    assert!(retried.execution_failure.is_some(), "nobody reworks it");

    let mut both = platform.clone();
    fail(&mut both, 4, "delivery");
    let found = gaps(&both);
    let refused = require_checkpoint(&found).unwrap_err();
    assert_eq!(refused.code, "invalid_params");
    assert!(refused.execution_failure.is_none(), "{}", refused.message);
    for text in [
        "[E11]",
        "cancel_before_write",
        "file_not_stored",
        "可以下载",
    ] {
        assert!(
            refused.message.contains(text),
            "{text}: {}",
            refused.message
        );
    }
    let defect = require_complete(&found).unwrap_err();
    assert_eq!(defect.code, devdesk_core::UPSTREAM_DEFECT_CODE);

    // A scenario nobody recorded is the platform's to run, and one without a use is settled.
    let mut partial = sound.clone();
    partial["trial"]["scenarios"].as_array_mut().unwrap().pop();
    let found = gaps(&partial);
    assert_eq!(found[0].owner, Owner::Platform);
    assert!(found[0].detail.contains("unaccepted_type"));
    let mut spared = sound;
    spared["trial"]["scenarios"][3]["status"] = json!("not_applicable");
    let found = acceptance(&definition, &spared, plan);
    assert!(found.gaps.is_empty(), "{:?}", found.gaps);
    let reference = &found.receipts.last().unwrap()["reference"];
    assert_eq!(reference["not_applicable"], json!(["cancel_while_waiting"]));
}
