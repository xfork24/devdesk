use super::*;

#[test]
fn delegation_source_recovery_waits_for_the_same_authorized_ticket() {
    use crate::domains::delegation::when_source_ready;
    use StepExecutionStatus::{Failed, NeedsReconciliation, Running};

    let basis = json!({"confirmation_id":"H1","authorization_digest":"grant","digest":"signed"});
    let mut ticket = json!({"source_basis":basis,"status":"running","deadline":now()+60000});
    for state in ["offered", "running", "waiting_input", "reported"] {
        ticket["status"] = json!(state);
        for (status, paused) in [
            (Failed, false),
            (Running, true),
            (NeedsReconciliation, false),
        ] {
            // Neither the background transport nor the child service may
            // dispatch, answer, adopt or cancel while the source is recovering.
            let suspended = check_ticket_authority(&ticket, &basis, &status, paused, false);
            assert_eq!(when_source_ready(suspended).unwrap(), None);
        }
        let recovered = check_ticket_authority(&ticket, &basis, &Running, false, false);
        assert_eq!(when_source_ready(recovered).unwrap(), Some(()));
    }
}

#[test]
fn delegation_source_recovery_never_hides_loss_of_authority_or_cancellation() {
    use crate::domains::delegation::when_source_ready;
    use StepExecutionStatus::{Cancelled, Failed};

    let basis = json!({"confirmation_id":"H1","authorization_digest":"grant","digest":"signed"});
    let mut ticket = json!({"source_basis":basis,"status":"running","deadline":now()+60000});
    for key in ["confirmation_id", "authorization_digest", "digest"] {
        let mut altered = basis.clone();
        altered[key] = json!("superseded");
        let invalid = check_ticket_authority(&ticket, &altered, &Failed, true, false);
        assert!(when_source_ready(invalid).is_err());
    }
    for (status, cancelling) in [(Cancelled, false), (Failed, true)] {
        let stopped = check_ticket_authority(&ticket, &basis, &status, true, cancelling);
        assert!(when_source_ready(stopped).is_err());
    }
    for code in ["blocked", "decision_withdrawn", "permission_denied"] {
        assert!(when_source_ready::<()>(Err(err(code, "revoked"))).is_err());
    }
    for status in ["cancelled", "cancelling", "rejected", "expired", "failed"] {
        ticket["status"] = json!(status);
        let stopped = check_ticket_authority(&ticket, &basis, &Failed, false, false);
        assert!(when_source_ready(stopped).is_err());
    }
    ticket["status"] = json!("running");
    ticket["deadline"] = json!(0);
    let expired = check_ticket_authority(&ticket, &basis, &Failed, false, false);
    assert!(when_source_ready(expired).is_err());
}

fn receipt() -> Value {
    json!({"release_id":"release","root":"flow","state":"handed_over","project":"pilot",
        "candidate":{"domain":"target","secret":"private"},"approvals":["private"],
        "first":{"root":"batch-run","entity":"result","sha256":"a".repeat(64),
        "received_at":16,"verified_at":18,"transfer_id":"private","recipient_digest":"private",
        "audit":{"input":"private"}}})
}

#[test]
fn controller_release_status_never_crosses_execution_or_discloses_candidate() {
    let job = receipt();
    assert!(controller_projection("other", "release", &job).is_err());
    assert!(controller_projection("flow", "other", &job).is_err());
    let status = controller_projection("flow", "release", &job).unwrap();
    assert_eq!(status["state"], "handed_over");
    assert_eq!(status["first"]["root"], "batch-run");
    assert_eq!(status["first"]["sha256"], job["first"]["sha256"]);
    assert!(!status.to_string().contains("private"));
    assert!(status["guidance"].as_str().unwrap().contains("完成流程"));
}

#[test]
fn controller_release_status_requires_real_handover_evidence() {
    let mut job = receipt();
    for state in [
        "approved",
        "activated",
        "awaiting_first",
        "blocked",
        "rolled_back",
    ] {
        job["state"] = json!(state);
        let status = controller_projection("flow", "release", &job).unwrap();
        assert_eq!(status["state"], state);
        assert!(status.get("first").is_none());
        assert!(!status["guidance"].as_str().unwrap().contains("完成流程"));
    }
    job["state"] = json!("handed_over");
    job["first"]["received_at"] = Value::Null;
    assert!(controller_projection("flow", "release", &job).is_err());
}

#[test]
fn controller_release_status_wakes_only_for_actionable_receipt_changes() {
    let mut row = ExtensionRecord {
        extension_id: NS.into(),
        key: "job:release".into(),
        value: receipt(),
        revision: 5,
        updated_at: 0,
    };
    let mut observed = json!({"state":"approved","release_id":"release","revision":1});
    assert!(!controller_attention("other", &observed, &row));
    for state in ["installed", "activating", "activated"] {
        row.value["state"] = json!(state);
        assert!(!controller_attention("flow", &observed, &row));
    }
    for state in ["awaiting_first", "blocked", "rolled_back", "handed_over"] {
        row.value["state"] = json!(state);
        assert!(controller_attention("flow", &observed, &row));
    }
    observed["revision"] = json!(5);
    assert!(!controller_attention("flow", &observed, &row));
    observed["revision"] = json!(4);
    observed["state"] = json!("handed_over");
    assert!(!controller_attention("flow", &observed, &row));
    observed["release_id"] = json!("unrelated");
    observed["state"] = json!("approved");
    assert!(!controller_attention("flow", &observed, &row));
}

#[test]
fn a_finished_release_job_skips_the_workflow_recovery_read() {
    // The scheduler reads a job's whole workflow only while it can still move.
    for state in ["handed_over", "rolled_back"] {
        assert!(finished(&json!({"state": state})));
    }
    for state in ["blocked", "activating", "rolling_back", "piloting"] {
        assert!(!finished(&json!({"state": state})));
    }
}

#[test]
fn service_handover_carries_only_bound_download_and_discovery_facts() {
    let mut job = receipt();
    job["installed_digest"] = json!("b".repeat(64));
    job["candidate"]["plan"] = json!({"kind":"service","service":"target.read","version":1,
        "first":{"input":{"day":"private"},"expected":{"rows":["private"],"sequence":1}}});
    job["first"] = json!({"request_id":"r","root":"r","entity":"r","service":"target.read","version":1,
    "received_at":16,"verified_at":18,"sha256":"a".repeat(64),"result_sha256":"a".repeat(64),
    "digest":"b".repeat(64),"downloads":[
        {"request_id":"r","sha256":"c".repeat(64),"at":17,"result":"a".repeat(64),"owner":"private"},
        {"request_id":"other","sha256":"d".repeat(64),"at":17,"result":"a".repeat(64)}
    ]});
    job["discovery"] = json!({"owner":"private","at":19,"digest":"b".repeat(64)});
    let status = controller_projection("flow", "release", &job).unwrap();
    assert_eq!(status["first"]["downloads"].as_array().unwrap().len(), 1);
    assert_eq!(
        status["first"]["matched_signed_fields"],
        json!(["rows", "sequence"])
    );
    assert_eq!(status["discovery"]["at"], 19);
    // What the platform compared is named, without the values.
    assert_eq!(
        status["first"]["checked"]["input_equal_to_signed"],
        json!(["day"])
    );
    assert!(status["first"]["checked"].get("answers").is_none());
    // Without a signed file the order lists none.
    assert!(status["first"].get("signed_files").is_none());
    assert!(!status.to_string().contains("private"));
    assert!(
        status["first"]["downloads"][0]
            .get("trial_verified_header_cells")
            .is_none()
    );
    job["candidate"]["archive"] = json!({"sha256":"b".repeat(64)});
    job["candidate"]["trial"] = json!({"archive_sha256":"b".repeat(64),"passed":true,
        "cases":[{"passed":true,"kind":"positive","service":"target.read","version":1,
            "digest":"b".repeat(64),"workbooks":[{"stage":"final","sha256":"c".repeat(64),
            "verified_header_cells":9,"rows":"private"}]}]});
    let view = controller_projection("flow", "release", &job).unwrap();
    assert_eq!(
        view["first"]["downloads"][0]["trial_verified_header_cells"],
        9
    );
    assert!(!view.to_string().contains("private"));
    // The digest H2 accepted travels next to the pick-up of the same file.
    let mut signed = job.clone();
    signed["candidate"]["trial"]["first_files"] = json!({"sheet":"c".repeat(64)});
    assert_eq!(
        controller_projection("flow", "release", &signed).unwrap()["first"]["signed_files"],
        json!([{"field":"sheet","sha256":"c".repeat(64)}])
    );
    for (pointer, bad) in [
        ("/archive_sha256", json!("e".repeat(64))),
        ("/passed", json!(false)),
        ("/cases/0/kind", json!("holdout")),
        ("/cases/0/passed", json!(false)),
        ("/cases/0/service", json!("other")),
        ("/cases/0/version", json!(2)),
        ("/cases/0/digest", json!("f".repeat(64))),
        ("/cases/0/workbooks/0/stage", json!("draft")),
        ("/cases/0/workbooks/0/sha256", json!("a".repeat(64))),
    ] {
        let mut mismatch = job.clone();
        *mismatch["candidate"]["trial"].pointer_mut(pointer).unwrap() = bad;
        let status = controller_projection("flow", "release", &mismatch).unwrap();
        assert!(
            status["first"]["downloads"][0]
                .get("trial_verified_header_cells")
                .is_none(),
            "{pointer}"
        );
    }
    job["discovery"]["digest"] = json!("old");
    assert!(
        controller_projection("flow", "release", &job)
            .unwrap()
            .get("discovery")
            .is_none()
    );
}

#[test]
fn signed_report_survives_handover_resume_without_exposing_private_checks() {
    let hash = "a".repeat(64);
    let job = json!({"release_id":"release","approvals":["h1","h2","h3"],"candidate":{
        "build_id":"build:one","archive":{"sha256":"b".repeat(64)},"sample":{"sha256":"c".repeat(64)}}});
    let report = json!({"passed":true,"build_id":"build:one","archive_sha256":"b".repeat(64),
        "sample_sha256":"c".repeat(64),"checks":[format!("private 0{hash}"),format!("private {hash}。")]});
    let initial = json!({"release_id":"release","first":{"downloads":[{"sha256":hash}]}});
    let mut view = initial.clone();
    let persisted: Value = serde_json::from_slice(&serde_json::to_vec(&job).unwrap()).unwrap();
    attach_signed_acceptance(&mut view, &persisted, "h2", &report).unwrap();
    assert_eq!(view["acceptance"]["check_count"], 2);
    assert_eq!(
        view["first"]["downloads"][0]["signed_check_numbers"],
        json!([2])
    );
    assert!(
        view["first"]["downloads"][0]
            .get("trial_verified_header_cells")
            .is_none()
    );
    assert!(!view.to_string().contains("private"));
    assert!(attach_signed_acceptance(&mut initial.clone(), &job, "other", &report).is_err());
    for (field, bad) in [
        ("build_id", json!("old")),
        ("archive_sha256", json!("e".repeat(64))),
        ("sample_sha256", json!("f".repeat(64))),
        ("passed", json!(false)),
        ("checks", json!([])),
    ] {
        let mut stale = report.clone();
        stale[field] = bad;
        let mut view = initial.clone();
        assert!(attach_signed_acceptance(&mut view, &job, "h2", &stale).is_err());
        assert!(view.get("acceptance").is_none());
    }
}
