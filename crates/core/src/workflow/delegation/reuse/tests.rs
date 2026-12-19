use super::*;

const COMMIT: &str = "2c748e9a2c748e9a2c748e9a2c748e9a2c748e9a";

fn spec() -> Offer {
    serde_json::from_value(
        json!({"destination":"engineering","entry":"sdk.domain-package.v2",
        "request_key":"pile-daily-report","revision":2,"data":{"materials":[],"reuse_of":{
            "delegation_id":"a".repeat(64),"report_digest":"b".repeat(64)}}}),
    )
    .unwrap()
}

fn report() -> Value {
    json!({"status":"completed","root":"child-root","outputs":{},
        "package":{"commit":COMMIT,"archive_sha256":"c".repeat(64),
            "archive":{"sha256":"c".repeat(64)},"request_revision":2}})
}

fn basis(confirmation: &str) -> Value {
    json!({"confirmation_id":confirmation,"output_id":format!("out-{confirmation}"),"digest":"d".repeat(64),
        "authorization_digest":format!("{confirmation:0>64}"),
        "contract":{"service":"pile.report","business_id":"daily","baseline_commit":format!("{confirmation:0>40}"),
            "facts":[confirmation],"inputs":"两份记录"},
        "public_blueprint":{"domain":"pile-daily-report","revision":1,"items":[]}})
}

fn old_ticket() -> Value {
    let report = report();
    json!({"id":"a".repeat(64),"source":"project","root":"old-root","status":"accepted",
        "request":{"destination":"engineering","entry":"sdk.domain-package.v2","request_key":"pile-daily-report","revision":2,"data":{}},
        "report_digest":configuration_hash(&report),"report":report,"target_root":"child-root",
        "source_basis":basis("old")})
}

struct Case {
    old: Value,
    index: Value,
    basis: Value,
    spec: Offer,
    asked: Asked,
    old_root_live: bool,
    claimant_live: Option<bool>,
    evidence: Option<Value>,
}

impl Case {
    fn good() -> Self {
        let old = old_ticket();
        let asked = Asked {
            id: "a".repeat(64),
            report_digest: old["report_digest"].as_str().unwrap().to_owned(),
        };
        Case {
            index: json!({"latest_by_key":{"pile-daily-report":{"id":"a".repeat(64),"revision":2}}}),
            basis: basis("new"),
            spec: spec(),
            asked,
            old,
            old_root_live: false,
            claimant_live: None,
            evidence: Some(json!({"commit":COMMIT,"archive_sha256":"c".repeat(64),
                "published":{"contains":true,"relation":"identical"}})),
        }
    }
    fn check(&self) -> Result<()> {
        check_reusable(&Facts {
            project: "project",
            new_root: "new-root",
            spec: &self.spec,
            asked: &self.asked,
            old: &self.old,
            old_index: &self.index,
            old_root_live: self.old_root_live,
            claimant_live: self.claimant_live,
            basis: &self.basis,
            evidence: self.evidence.as_ref(),
        })
    }
    fn refused(&self, needle: &str) {
        let error = self.check().expect_err(needle);
        assert_eq!(error.code, "reuse_refused", "{}", error.message);
        assert!(error.message.contains(needle), "{}", error.message);
    }
    fn resign_report(&mut self) {
        self.old["report_digest"] = json!(configuration_hash(&self.old["report"]));
        self.asked.report_digest = self.old["report_digest"].as_str().unwrap().into();
    }
}

#[test]
fn a_finished_matching_delivery_in_a_terminated_root_is_reusable() {
    Case::good().check().unwrap();
    // Reported but never signed off is also reusable: the new root signs it off itself.
    let mut reported = Case::good();
    reported.old["status"] = json!("reported");
    reported.check().unwrap();
}

#[test]
fn signatures_that_belong_to_a_root_and_a_moved_baseline_do_not_block_reuse() {
    let case = Case::good();
    assert_ne!(
        case.basis["confirmation_id"],
        case.old["source_basis"]["confirmation_id"]
    );
    assert_ne!(
        case.basis["contract"]["baseline_commit"],
        case.old["source_basis"]["contract"]["baseline_commit"]
    );
    case.check().unwrap();
}

#[test]
fn a_different_signed_contract_is_refused() {
    let edits: [fn(&mut Value); 4] = [
        |b| b["contract"]["inputs"] = json!("三份记录"),
        |b| b["contract"]["service"] = json!("other.report"),
        |b| b["public_blueprint"]["domain"] = json!("other"),
        |b| b["extension"] = json!({"intent":"modify"}),
    ];
    for edit in edits {
        let mut case = Case::good();
        edit(&mut case.basis);
        case.refused("已签的契约");
    }
    // A ticket without a recorded basis cannot be proven equal.
    let mut missing = Case::good();
    missing.old["source_basis"] = Value::Null;
    missing.refused("已签的契约");
}

#[test]
fn the_older_entry_compares_the_whole_signed_definition() {
    let mut case = Case::good();
    case.old["source_basis"] = json!({"digest":"1".repeat(64)});
    case.basis = json!({"digest":"1".repeat(64),"confirmation_id":"new"});
    case.check().unwrap();
    case.basis["digest"] = json!("2".repeat(64));
    case.refused("已签的契约");
}

#[test]
fn only_a_completed_reported_or_accepted_ticket_is_reusable() {
    for status in [
        "offered",
        "running",
        "failed",
        "cancelled",
        "rejected",
        "expired",
        "cancelling",
    ] {
        let mut case = Case::good();
        case.old["status"] = json!(status);
        case.refused("旧委托状态");
    }
    let mut unfinished = Case::good();
    unfinished.old["report"]["status"] = json!("failed");
    unfinished.resign_report();
    unfinished.refused("旧委托状态");
}

#[test]
fn the_report_digest_must_match_what_was_asked_and_what_the_report_hashes_to() {
    let mut asked = Case::good();
    asked.asked.report_digest = "e".repeat(64);
    asked.refused("回报摘要");
    let mut tampered = Case::good();
    tampered.old["report"]["package"]["commit"] = json!("f".repeat(40));
    tampered.refused("回报摘要");
}

#[test]
fn project_root_and_chain_of_reuse_must_be_sound() {
    let mut other = Case::good();
    other.old["source"] = json!("another-project");
    other.refused("不属于本项目");
    let mut same_root = Case::good();
    same_root.old["root"] = json!("new-root");
    same_root.refused("本根自己的委托");
    let mut chained = Case::good();
    chained.old["reuse"] = json!({"of":"x"});
    chained.refused("复用得来的票");
}

#[test]
fn the_request_must_name_the_same_business() {
    let edits: [fn(&mut Offer); 4] = [
        |s| s.destination = "other".into(),
        |s| s.entry = "sdk.domain-package.v1".into(),
        |s| s.request_key = "other".into(),
        |s| s.revision = 3,
    ];
    for edit in edits {
        let mut case = Case::good();
        edit(&mut case.spec);
        case.refused("不是同一项业务");
    }
}

#[test]
fn a_superseded_or_repaired_delivery_is_refused() {
    let mut newer = Case::good();
    newer.index["latest_by_key"]["pile-daily-report"]["id"] = json!("9".repeat(64));
    newer.refused("取代");
    let mut absent = Case::good();
    absent.index = json!({});
    absent.refused("取代");
}

#[test]
fn one_live_root_holds_a_delivery() {
    let mut running = Case::good();
    running.old_root_live = true;
    running.refused("原发件根仍在进行或暂停");
    let mut claimed = Case::good();
    claimed.claimant_live = Some(true);
    claimed.refused("另一个存活的根占用");
    // A claimant that has since terminated releases the claim.
    let mut released = Case::good();
    released.claimant_live = Some(false);
    released.check().unwrap();
}

#[test]
fn the_report_must_carry_a_full_merge_and_archive_receipt() {
    let edits: [fn(&mut Value); 6] = [
        |p| p["commit"] = json!("2c748e9a"),
        |p| p["archive_sha256"] = json!("not-a-digest"),
        |p| p["archive"]["sha256"] = json!("0".repeat(64)),
        |p| p["request_revision"] = json!(1),
        |p| p["commit"] = Value::Null,
        |p| p["archive"] = Value::Null,
    ];
    for edit in edits {
        let mut case = Case::good();
        edit(&mut case.old["report"]["package"]);
        case.resign_report();
        case.refused("缺少完整的合入提交");
    }
    let mut no_receipt = Case::good();
    no_receipt.old["target_root"] = Value::Null;
    no_receipt.refused("缺少完整的合入提交");
}

#[test]
fn external_evidence_must_describe_exactly_the_reported_commit_and_archive() {
    let edits: [fn(&mut Value); 2] = [
        |e| e["commit"] = json!("0".repeat(40)),
        |e| e["archive_sha256"] = json!("0".repeat(64)),
    ];
    for edit in edits {
        let mut case = Case::good();
        edit(case.evidence.as_mut().unwrap());
        case.refused("提交或制品摘要与旧回报不符");
    }
    let mut missing = Case::good();
    missing.evidence.as_mut().unwrap()["published"]["contains"] = json!(false);
    missing.refused("远端主干上找不到");
    // The preview without evidence checks everything else and stays usable for listing.
    let mut preview = Case::good();
    preview.evidence = None;
    preview.check().unwrap();
}

#[test]
fn a_malformed_reuse_request_is_refused_not_treated_as_a_plain_offer() {
    let mut plain = spec();
    plain.data = json!({"materials":[]});
    assert_eq!(asked(&plain).unwrap(), None);
    assert_eq!(asked(&spec()).unwrap().unwrap().id, "a".repeat(64));
    for bad in [
        json!({"delegation_id":"short","report_digest":"b".repeat(64)}),
        json!({"delegation_id":"a".repeat(64)}),
        json!({"delegation_id":"a".repeat(64),"report_digest":"b".repeat(64),"extra":1}),
        json!("a"),
    ] {
        let mut request = spec();
        request.data = json!({"reuse_of":bad});
        assert_eq!(asked(&request).unwrap_err().code, "reuse_refused");
    }
}

#[test]
fn the_new_ticket_keeps_the_report_but_signs_on_the_new_basis_and_the_old_ticket_only_gains_a_claim()
 {
    let case = Case::good();
    let prior = Prior {
        row: ExtensionRecord {
            extension_id: NAMESPACE.into(),
            key: format!("out:{}", "a".repeat(64)),
            value: case.old.clone(),
            revision: 7,
            updated_at: 0,
        },
        old: case.old.clone(),
        index: case.index.clone(),
        old_root_live: false,
        claimant_live: None,
        guards: vec![],
    };
    let evidence = case.evidence.clone().unwrap();
    let ticket = reused_ticket(
        json!({"id":"n","root":"new-root","source":"project"}),
        &prior,
        &case.basis,
        &evidence,
        5,
    );
    assert_eq!(ticket["status"], "reported");
    assert_eq!(ticket["report_digest"], case.old["report_digest"]);
    assert_eq!(
        ticket["report_digest"],
        configuration_hash(&ticket["report"])
    );
    assert_eq!(ticket["request"], case.old["request"]);
    assert_eq!(ticket["source_basis"], case.basis);
    assert_eq!(ticket["reuse"]["original_basis"], case.old["source_basis"]);
    assert_eq!(ticket["reuse"]["of_revision"], 7);

    // The existing sign-off still accepts the new ticket once the report names its outputs.
    let mut adoptable = ticket.clone();
    adoptable["report"]["outputs"] =
        json!({"result":{"execution_id":"e","output_id":"o","input_digest":"i"}});
    adoptable["report_digest"] = json!(configuration_hash(&adoptable["report"]));
    validate_adoption(&adoptable, "new-root", "project").unwrap();

    let first = claimed(&case.old, "n", "new-root", 5);
    assert_eq!(first["reuse_claim"]["root"], "new-root");
    for field in [
        "request",
        "report",
        "report_digest",
        "source_basis",
        "status",
    ] {
        assert_eq!(first[field], case.old[field], "{field}");
    }
    let second = claimed(&first, "m", "third-root", 9);
    assert_eq!(second["reuse_claim"]["root"], "third-root");
    assert_eq!(second["reuse_history"][0]["root"], "new-root");
}
