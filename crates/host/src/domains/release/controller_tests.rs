use super::*;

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
