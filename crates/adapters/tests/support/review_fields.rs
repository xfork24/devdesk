//! A review report carries the kernel's check results plus whatever its delivery declares.
use super::*;
use ports::ConversationObservation as O;
use std::sync::Mutex;

struct Reviewer {
    report: Value,
    pending: Mutex<BTreeMap<Id, Vec<O>>>,
}
impl ports::Harness for Reviewer {
    fn identity(&self) -> String {
        "fixture:review-fields:v1".into()
    }
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        runtime::IdleHarness.open_session(r)
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        let turn = r.turn.id.clone();
        let reply =
            json!({"status":"completed","summary":"核对完成","outputs":{"report":self.report}});
        self.pending.lock().unwrap().insert(
            r.session.id.clone(),
            vec![
                O::Admitted {
                    turn: turn.clone(),
                    message: Some(id()),
                    external_turn: Some(id()),
                },
                O::Consumed {
                    turn: turn.clone(),
                    message: None,
                },
                O::Message {
                    turn: turn.clone(),
                    key: id(),
                    kind: ConversationEventKind::Assistant,
                    mode: MessageMode::Full,
                    item: id(),
                    content: reply.to_string(),
                },
                O::Terminal {
                    turn,
                    outcome: ports::ProviderTerminal::Completed,
                    reason: "fixture".into(),
                    quiescent: true,
                },
            ],
        );
        Ok(())
    }
    fn poll_session(&self, session: &Session) -> Result<Vec<O>> {
        Ok(self
            .pending
            .lock()
            .unwrap()
            .remove(&session.id)
            .unwrap_or_default())
    }
    fn stop_session(&self, _: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        Ok(ports::WorkerStop {
            operation_id: e.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: false,
        })
    }
    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
}

/// The reviewer's step after its one reply was judged.
fn reviewed(report: Value) -> Value {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(Reviewer {
        report,
        pending: Default::default(),
    });
    // Creates the project; the review runs as its second workflow.
    start(&e, document());
    let spec = cmd(
        &e,
        "spec.create",
        None,
        json!({"name":"条目规范","data":{"schema_version":3,"body":"核对每个条目","checks":[{"key":"evidence","name":"原始证据","instructions":"核对实际记录"}]}}),
    )
    .unwrap();
    let delivery = cmd(
        &e,
        "delivery_type.create",
        None,
        json!({"name":"条目评审","spec_refs":[spec["id"]],"data":{"format":"json","content_schema":{
            "type":"object","additionalProperties":false,"required":["approve","summary","checks","verdicts"],
            "properties":{"approve":{"type":"boolean"},"summary":{"type":"string"},"checks":{"type":"array"},
                "verdicts":{"type":"array","minItems":1,"items":{"type":"string"}}}}}}),
    )
    .unwrap();
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Review"}],"steps":[
            {"stage":"work","key":"review","name":"Review","executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},
             "task_instructions":"Review every item.","spec_refs":[spec["id"]],
             "outputs":{"report":{"delivery_ref":delivery["id"],"content_checks":true}}}]}),
    );
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"review"}),
    )
    .unwrap();
    for _ in 0..20 {
        drive_manager(&e);
        let step = runtime(&e, &root)["runtime"]["steps"][0].clone();
        if step["status"] != "running" {
            return step;
        }
    }
    panic!("the review was not judged: {}", runtime(&e, &root));
}

#[test]
fn the_delivery_schema_decides_which_fields_a_review_adds() {
    let report = json!({"approve":true,"summary":"依据齐备","verdicts":["met"],
        "checks":[{"key":"evidence","passed":true,"evidence":"逐项核对原始记录"}]});
    let accepted = reviewed(report.clone());
    assert_eq!(accepted["status"], "awaiting_acceptance", "{accepted}");

    // The delivery refuses a field it does not declare.
    let mut undeclared = report.clone();
    undeclared["remark"] = json!("extra");
    // The kernel's own rules about the check results are unchanged.
    let mut contradicts = report.clone();
    contradicts["approve"] = json!(false);
    let mut check_field = report;
    check_field["checks"][0]["remark"] = json!("extra");
    for (refused, code, why) in [
        (undeclared, "blocked", "additionalProperties"),
        (contradicts, "output_invalid", "模型决定与检查项结论不一致"),
        (check_field, "output_invalid", "remark"),
    ] {
        let step = reviewed(refused);
        assert_eq!(step["status"], "failed", "{step}");
        assert_eq!(step["failure"]["code"], code, "{step}");
        assert!(step["reason"].as_str().unwrap().contains(why), "{step}");
    }
}
