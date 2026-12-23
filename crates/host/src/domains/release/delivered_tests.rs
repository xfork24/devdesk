//! Which rules a receipt settles and which run again, with the two halves of
//! the local check replaced by counters. The receipts are real ones: they pass
//! the same binding checks as in a build.
use super::*;
use crate::domains::handoff;
use std::cell::Cell;

const CANDIDATE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TREE: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

fn toolchain() -> Value {
    json!({"rules_version":"1.0.0","runner_sha256":TREE})
}

fn criteria() -> Value {
    json!({"package_id":"demo","first_package":{"businesses":1,"has_ui":false},
        "verification":{"kind":"service","cases":[{"kind":"positive"}]}})
}

fn ticket() -> Value {
    json!({"id":"f".repeat(64),"request":{"revision":1},"source_basis":{"confirmation_id":"signed",
        "digest":"d","contract":{"goal":"g"},"acceptance_criteria":criteria()}})
}

fn archive() -> Vec<u8> {
    handoff::content::package(&[
        (
            handoff::content::MANIFEST,
            r#"{"id":"demo","requires":{"rpc":[]},"source":{"commit":"merged"}}"#,
        ),
        ("services/demo/handler.mjs", "export {}"),
    ])
}

fn package() -> Value {
    let delivered = MaterialRef::digest(&archive());
    let rules: Vec<Value> = RULES
        .iter()
        .map(|rule| json!({"rule":rule,"result":if applies(rule, &criteria()) { "passed" } else { "not_applicable" }}))
        .collect();
    json!({"archive_sha256":delivered,"source_manifest_digest":TREE,
        "acceptance_receipt":{"status":"issued","version":2,"basis":handoff::receipt::basis(&ticket()),
            "criteria_sha256":configuration_hash(&criteria()),"source_manifest_digest":TREE,
            "content_sha256":handoff::content::digest(&archive()).unwrap(),"rules":rules,
            "toolchain":toolchain(),"candidate_archive_sha256":CANDIDATE,"delivered_archive_sha256":delivered,
            "result":{"archive_sha256":CANDIDATE,"domain":{"id":"demo","version":"1.0.0"},
                "trial":{"kind":"service","archive_sha256":CANDIDATE,"digest":CANDIDATE,"passed":true,
                    "cases":[{"digest":CANDIDATE,"kind":"positive","passed":true,"status":"completed"}]}},
            "products":{}}})
}

struct Outcome {
    settled: Result<(Value, Value)>,
    compared: u32,
    ran: u32,
}

fn settled(package: &Value, gaps: Vec<Gap>, run: impl Fn() -> Result<Value>) -> Outcome {
    let (compared, ran) = (Cell::new(0), Cell::new(0));
    let (criteria, ticket) = (criteria(), ticket());
    let result = settle(
        &Delivery {
            package,
            ticket: &ticket,
            criteria: &criteria,
            trust: Trust::Internal,
        },
        &archive(),
        &toolchain(),
        &Local {
            compare: &|| {
                compared.set(compared.get() + 1);
                Ok(())
            },
            run: &|| {
                ran.set(ran.get() + 1);
                run()
            },
            gaps: &|_| gaps.clone(),
            materialize: &|_| Ok(()),
        },
    );
    Outcome {
        settled: result,
        compared: compared.get(),
        ran: ran.get(),
    }
}

fn local() -> Result<Value> {
    Ok(json!({"trial":{"local":true}}))
}

fn sources(record: &Value) -> Vec<(&str, &str)> {
    record["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["rule"].as_str().unwrap(), r["source"].as_str().unwrap()))
        .collect()
}

#[test]
fn a_bound_receipt_settles_every_delivery_rule_and_nothing_runs_again() {
    let outcome = settled(&package(), vec![], local);
    let (build, record) = outcome.settled.unwrap();
    assert_eq!((outcome.compared, outcome.ran), (0, 0));
    assert_eq!(
        build["archive_sha256"],
        json!(MaterialRef::digest(&archive()))
    );
    assert_eq!(record["mode"], "adopted");
    assert!(record.get("reason").is_none() && record["receipt"].is_string());
    assert_eq!(sources(&record).len(), 11);
    assert!(
        sources(&record)
            .iter()
            .all(|(_, source)| *source == "receipt")
    );
    assert_eq!(record["rules"][9]["result"], "not_applicable");
}

#[test]
fn a_receipt_without_evidence_the_contract_needs_reruns_the_cases_only() {
    let gap = Gap::stated("acceptance", "acceptance.page", "统一页面未经验证".into()).unwrap();
    let outcome = settled(&package(), vec![gap], local);
    let (build, record) = outcome.settled.unwrap();
    assert_eq!((outcome.compared, outcome.ran), (0, 1));
    assert_eq!(build["trial"]["local"], true);
    assert_eq!(record["mode"], "partial");
    for (rule, source) in sources(&record) {
        assert_eq!(
            source,
            if rule == "R9" { "rerun" } else { "receipt" },
            "{rule}"
        );
    }
    let reason = record["rules"][8]["reason"].as_str().unwrap();
    assert!(reason.starts_with("[E1]") && reason.contains("统一页面未经验证"));
}

#[test]
fn an_older_receipt_answers_the_cases_and_the_contract_is_compared_here() {
    let mut old = package();
    let receipt = old["acceptance_receipt"].as_object_mut().unwrap();
    for key in ["basis", "content_sha256", "rules"] {
        receipt.remove(key);
    }
    receipt.insert("version".into(), json!(1));
    receipt.insert(
        "toolchain".into(),
        json!({"sdk_version":"1","catalog_sha256":TREE,"runner_sha256":"r","host_sha256":TREE}),
    );
    let outcome = settled(&old, vec![], local);
    let (_, record) = outcome.settled.unwrap();
    assert_eq!((outcome.compared, outcome.ran), (1, 0));
    assert_eq!(record["mode"], "partial");
    assert_eq!(record["rules"][8]["source"], "receipt");
    assert_eq!(record["rules"][0]["source"], "rerun");
}

/// Another ticket, another package, a changed content, a stripped rule: nothing
/// of such a receipt is used.
#[test]
fn a_forged_partial_or_foreign_receipt_settles_nothing() {
    for (pointer, bad) in [
        (
            "/acceptance_receipt/basis",
            handoff::receipt::basis(&json!({"id":"0".repeat(64),
            "request":{"revision":1},"source_basis":{"confirmation_id":"other","digest":"d","contract":{"goal":"g"}}})),
        ),
        (
            "/acceptance_receipt/delivered_archive_sha256",
            json!("0".repeat(64)),
        ),
        ("/acceptance_receipt/content_sha256", json!("0".repeat(64))),
        ("/acceptance_receipt/rules", json!([])),
        (
            "/acceptance_receipt/rules/7/result",
            json!("not_applicable"),
        ),
        (
            "/acceptance_receipt/toolchain/runner_sha256",
            json!("0".repeat(64)),
        ),
        (
            "/acceptance_receipt/result/trial/cases/0/passed",
            json!(false),
        ),
        (
            "/acceptance_receipt",
            json!({"status":"absent","reason":"没有回执"}),
        ),
    ] {
        let mut forged = package();
        *forged.pointer_mut(pointer).unwrap() = bad;
        let outcome = settled(&forged, vec![], local);
        let (_, record) = outcome.settled.unwrap();
        assert_eq!((outcome.compared, outcome.ran), (1, 1), "{pointer}");
        assert_eq!(record["mode"], "rerun");
        assert!(record.get("receipt").is_none());
        assert!(record["reason"].as_str().unwrap().starts_with("[E1]"));
    }
}

#[test]
fn a_failed_rerun_is_the_deliverys_defect_and_an_unfinished_one_is_not() {
    let absent = json!({"acceptance_receipt":{"status":"absent","reason":"没有回执"}});
    let refused = settled(&absent, vec![], || {
        Err(err("invalid_params", "用例不符").with_context("trial", json!({"location":"rows"})))
    });
    let error = refused.settled.unwrap_err();
    assert_eq!(error.code, devdesk_core::UPSTREAM_DEFECT_CODE);
    assert!(error.message.starts_with("[R9]"));
    let down = settled(&absent, vec![], || {
        Err(err("dependency_unavailable", "引擎没有应答"))
    });
    assert_eq!(down.settled.unwrap_err().code, "dependency_unavailable");
}
