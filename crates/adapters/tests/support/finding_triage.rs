//! From an observed trouble to a judged finding: rules, the read-only diagnosis and the
//! operator. The deterministic reader answers in place of the model.
use super::*;

#[derive(Default)]
struct Judge(std::sync::Mutex<Vec<ports::ConversationObservation>>);
impl ports::Harness for Judge {
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        runtime::IdleHarness.open_session(r)
    }
    fn stop_session(&self, _: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        Ok(ports::WorkerStop {
            operation_id: e.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: false,
        })
    }
    fn inspect_worker_stop(
        &self,
        s: &Session,
        e: &RuntimeExecution,
    ) -> Result<Option<ports::WorkerStop>> {
        self.stop_session(s, e).map(Some)
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        use ports::ConversationObservation as O;
        let request = &r.configured_task.as_ref().unwrap().task["inputs"]["request"];
        let shown = request.to_string();
        assert!(!shown.contains("甲方"), "customer words reached the model");
        let fact = &request["evidence"][0]["facts"];
        let message = fact["error"]["message"].as_str().unwrap();
        let invented = message.contains("编造");
        let quote = if invented { "没有这句话" } else { message };
        let report = json!({"evidence_digest":request["evidence_digest"],
            "category":"platform","cause":"报错没有说清缺哪一项",
            "citations":[{"source":request["evidence"][0]["source"],"quote":quote}],
            "disposition":if message.contains("零星") {"none"} else {"repair"},
            "proposal":"一次报全所有缺项"});
        let body = json!({"status":"completed","summary":"判断完成","outputs":{"report":report}});
        let turn = r.turn.id.clone();
        self.0.lock().unwrap().extend([
            O::Admitted {
                turn: turn.clone(),
                message: None,
                external_turn: Some(id()),
            },
            O::Consumed {
                turn: turn.clone(),
                message: None,
            },
            O::Message {
                turn: turn.clone(),
                key: id(),
                item: id(),
                kind: ConversationEventKind::Assistant,
                mode: MessageMode::Full,
                content: body.to_string(),
            },
            O::Terminal {
                turn,
                outcome: ports::ProviderTerminal::Completed,
                reason: "read".into(),
                quiescent: true,
            },
        ]);
        Ok(())
    }
    fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
        Ok(std::mem::take(&mut *self.0.lock().unwrap()))
    }
}

fn setup(path: &std::path::Path) -> Engine {
    let mut e = engine(path);
    e.harness = Arc::new(Judge::default());
    policies(&e);
    e
}

/// A call an agent made and the platform refused, long enough ago to be settled.
fn refused(e: &Engine, code: &str, message: &str) {
    let name = format!("platform-call-{}", id());
    let project = e.store.project_id().unwrap();
    let mut row = devdesk_core::extension_runtime::record(
        "platform_call",
        name.clone(),
        Scope::project(&project),
        "call".into(),
        1,
        None,
        json!({"handler":"material.process","status":"failed","finished":1000,
            "error":{"code":code,"message":message},"request":{"arguments":{"title":"甲方 合同"}},
            "preflight":{"binding":{"session_id":"s"}}}),
        true,
    );
    row.id = name.clone();
    let resource = concurrency::ResourceKey::new("governance", &name);
    e.store
        .commit_changes(&concurrency::PreparedChangeSet {
            command_id: name.clone(),
            fingerprint: name,
            read_set: concurrency::ReadSet::new(vec![concurrency::ResourceVersion {
                resource: resource.clone(),
                revision: 0,
            }])
            .unwrap(),
            changes: vec![concurrency::ResourceChange {
                resource,
                value: row.to_storage(),
            }],
            result: json!({}),
            time: 1,
        })
        .unwrap();
}

/// Drives until the only finding of the given form leaves the open states.
fn settled(e: &Engine, form: &str) -> Value {
    for _ in 0..96 {
        drive_manager(e);
        for status in ["classified", "ignored", "undiagnosed"] {
            let page = load(e, json!({"view":"findings","status":status}));
            for item in page["items"].as_array().unwrap() {
                if item["data"]["form"].as_str().unwrap().contains(form) {
                    return item.clone();
                }
            }
        }
    }
    let requests: Vec<_> = requests(e)
        .iter()
        .map(|r| json!([r.data["status"], r.data["reason"]]))
        .collect();
    panic!("no judgement for {form}: {requests:?}");
}

fn decide(e: &Engine, finding: &Value, decision: Value) -> Result<Value> {
    e.execute(
        "workflow.improvement.experience",
        Command {
            command_id: id(),
            target: finding["id"].as_str().map(str::to_owned),
            expected_revision: finding["revision"].as_u64(),
            payload: json!({"finding":decision}),
        },
    )
}

#[test]
fn an_error_of_the_platform_itself_is_settled_without_a_model() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "storage_busy", "database is locked");
    refused(&e, "rate_limited", "额度已用完");
    let platform = settled(&e, "storage_busy");
    assert_eq!(platform["data"]["category"], "platform");
    assert_eq!(platform["data"]["judged"]["by"], "rule");
    assert_eq!(settled(&e, "rate_limited")["data"]["category"], "external");
    assert!(requests(&e).is_empty());
}

#[test]
fn a_finding_the_rules_cannot_settle_is_judged_once_by_a_read_only_diagnosis() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "invalid_params", "缺少必填项，见「甲方 合同」");
    let found = settled(&e, "invalid_params");
    let data = &found["data"];
    assert_eq!(data["category"], "platform", "{}", data["blocked"]);
    assert_eq!(data["status"], "classified");
    assert_eq!(data["judged"]["by"], "diagnosis");
    assert_eq!(data["proposal"], "一次报全所有缺项");
    let all = requests(&e);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].data["diagnosis"]["receipt"]["read_only"], true);
    assert_eq!(all[0].data["lifecycle"]["can_write"], false);
    // The same trouble again is one more occurrence, not another question to the model.
    refused(&e, "invalid_params", "缺少必填项，见「甲方 合同」");
    for _ in 0..6 {
        drive_manager(&e);
    }
    let again = load(&e, json!({"view":"finding","id":found["id"]}));
    assert_eq!(again["data"]["count"], 2);
    assert_eq!(again["data"]["status"], "classified");
    assert_eq!(requests(&e).len(), 1);
}

#[test]
fn nobody_can_put_another_grant_under_the_name_of_the_diagnosis() {
    let temp = tempfile::tempdir().unwrap();
    let mut e = engine(temp.path());
    e.harness = Arc::new(Judge::default());
    let mut policy = policies(&e).remove(0);
    policy["policy_id"] = json!("finding-diagnosis");
    assert!(
        save(&e, &policy, 0)
            .unwrap_err()
            .message
            .contains("问题诊断")
    );
}

#[test]
fn a_harmless_slip_is_put_aside_with_its_reason() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "invalid_params", "零星填错");
    let found = settled(&e, "invalid_params");
    assert_eq!(
        found["data"]["status"], "ignored",
        "{}",
        found["data"]["blocked"]
    );
    assert!(found["data"]["cause"].is_string());
}

#[test]
fn an_invented_quotation_is_refused_and_left_to_the_operator() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "invalid_params", "编造引用");
    let found = settled(&e, "invalid_params");
    assert_eq!(found["data"]["status"], "undiagnosed");
    let blocked = &found["data"]["blocked"];
    assert_eq!(blocked["code"], "invalid_evidence");
    assert!(
        blocked["reason"].as_str().unwrap().contains("原文不在"),
        "{blocked}"
    );
    assert!(found["data"]["category"].is_null());
    assert_eq!(requests(&e).len(), 2);
    let judged = json!({"action":"judge","category":"process","disposition":"repair","reason":"规则没有写明"});
    let stale = json!({"id":found["id"],"revision":1});
    assert_eq!(
        decide(&e, &stale, judged.clone()).unwrap_err().code,
        "revision_conflict"
    );
    let saved = decide(&e, &found, judged).unwrap();
    assert_eq!(saved["data"]["status"], "classified");
    assert_eq!(saved["data"]["judged"]["by"], "operator");
    let again = json!({"id":found["id"],"revision":saved["revision"]});
    decide(&e, &again, json!({"action":"diagnose"})).unwrap();
    assert_eq!(
        settled(&e, "invalid_params")["data"]["status"],
        "undiagnosed"
    );
}

#[test]
fn a_project_that_turned_the_diagnosis_off_only_observes() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    e.execute(
        "workflow.improvement.experience",
        Command {
            command_id: id(),
            target: e.store.project_id(),
            expected_revision: Some(1),
            payload: json!({"preferences":{"provide":true,"receive":true,"observe":true}}),
        },
    )
    .unwrap();
    refused(&e, "invalid_params", "缺少必填项");
    for _ in 0..12 {
        drive_manager(&e);
    }
    assert!(requests(&e).is_empty());
    let open = load(&e, json!({"view":"findings","status":"observing"}));
    assert_eq!(open["items"].as_array().unwrap().len(), 1);
}
