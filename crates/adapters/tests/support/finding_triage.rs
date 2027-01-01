//! From an observed trouble to a judged finding: rules, the read-only diagnosis and the
//! operator. The deterministic reader answers in place of the model.
use super::*;

#[derive(Default)]
struct Judge {
    said: std::sync::Mutex<Vec<ports::ConversationObservation>>,
    /// Every turn first reads a file that is not there.
    misses: bool,
    /// How many of the next turns start and never answer.
    silent: std::sync::atomic::AtomicUsize,
    /// How many of the next turns never leave the Host, as when no container can be created.
    unsent: std::sync::atomic::AtomicUsize,
}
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
        let turn = r.turn.id.clone();
        use std::sync::atomic::Ordering::SeqCst;
        let one_less = |left: usize| left.checked_sub(1);
        if self.unsent.try_update(SeqCst, SeqCst, one_less).is_ok() {
            return Err(err("provider_failure", "容器未创建").technical_not_applied());
        }
        if self.misses {
            let missed = json!({"toolName":"read","isError":true,
                "result":{"content":[{"type":"text","text":"ENOENT: no such file"}]}});
            self.said.lock().unwrap().extend([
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
                    kind: ConversationEventKind::Tool,
                    mode: MessageMode::Full,
                    content: missed.to_string(),
                },
            ]);
        }
        if self.silent.try_update(SeqCst, SeqCst, one_less).is_ok() {
            self.said.lock().unwrap().extend([
                O::Admitted {
                    turn: turn.clone(),
                    message: None,
                    external_turn: Some(id()),
                },
                O::Consumed {
                    turn,
                    message: None,
                },
            ]);
            return Ok(());
        }
        let request = &r.configured_task.as_ref().unwrap().task["inputs"]["request"];
        if request["evidence"].is_null() {
            return Ok(());
        }
        let shown = request.to_string();
        assert!(!shown.contains("甲方"), "customer words reached the model");
        let fact = &request["evidence"][0]["facts"];
        let message = fact["error"]["message"].as_str().unwrap();
        let invented = message.contains("编造");
        let quote = if invented { "没有这句话" } else { message };
        let related = |cue: &str| {
            let all = request["others"].as_array().expect("other findings").iter();
            all.filter(|other| other["form"].as_str().unwrap().contains(cue))
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut links = vec![];
        let mut corrections = vec![];
        if message.contains("同源") {
            links.extend(related("同源").iter().map(|other| {
                json!({"finding":other["source"],"relation":"same_cause","reason":"同一处校验"})
            }));
        }
        if message.contains("误判") {
            for other in related("先判") {
                links.push(
                    json!({"finding":other["source"],"relation":"triggers","reason":"先出错的是这里"}),
                );
                corrections
                    .push(json!({"finding":other["source"],"reason":"它只是这处错误的后果"}));
            }
        }
        if message.contains("伪造") {
            links.push(json!({"finding":"other:99","relation":"triggers","reason":"没有这条"}));
        }
        let report = json!({"evidence_digest":request["evidence_digest"],
            "category":if message.contains("没照做") {"agent"} else {"platform"},"cause":"报错没有说清缺哪一项",
            "links":links,"corrections":corrections,
            "citations":[{"source":request["evidence"][0]["source"],"quote":quote}],
            "disposition":if message.contains("零星") {"none"} else {"repair"},
            "proposal":"一次报全所有缺项"});
        let mut body =
            json!({"status":"completed","summary":"判断完成","outputs":{"report":report}});
        // An attempt after one that was cut off has to say what became of that one.
        let contract = &r.configured_task.as_ref().unwrap().task["output_contract"];
        for earlier in contract["properties"]["failure_resolutions"]["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            body["failure_resolutions"][earlier] =
                json!({"change":"重新判断","verification":"核对证据","result":"已完成"});
        }
        if !self.misses {
            self.said.lock().unwrap().extend([
                O::Admitted {
                    turn: turn.clone(),
                    message: None,
                    external_turn: Some(id()),
                },
                O::Consumed {
                    turn: turn.clone(),
                    message: None,
                },
            ]);
        }
        self.said.lock().unwrap().extend([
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
        Ok(std::mem::take(&mut *self.said.lock().unwrap()))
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
    refused_at(e, code, message, 1000);
}

fn refused_at(e: &Engine, code: &str, message: &str, at: u64) {
    let name = format!("platform-call-{}", id());
    let project = e.store.project_id().unwrap();
    let mut row = devdesk_core::extension_runtime::record(
        "platform_call",
        name.clone(),
        Scope::project(&project),
        "call".into(),
        1,
        None,
        json!({"handler":"material.process","status":"failed","finished":at,
            "error":{"code":code,"message":message},"request":{"arguments":{"title":"甲方 合同"}},
            "preflight":{"binding":{"session_id":"s"}}}),
        true,
    );
    row.id = name.clone();
    store_row(e, name, row);
}

fn store_row(e: &Engine, name: String, row: ConfigurationRecord) {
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

/// What the runs behind the findings wait for.
fn waits(e: &Engine) -> Vec<Value> {
    let state = e.store.snapshot().unwrap();
    state
        .governance
        .iter()
        .filter_map(|row| match row.r#type.as_str() {
            "workflow_instance" => Some(json!([
                row.data["status"],
                row.data["steps"][0]["status"],
                row.data["steps"][0]["failure"],
                row.data["steps"][0]["reason"]
            ])),
            "workflow_driver" => Some(json!([row.data["mode"], row.data["reason"]])),
            "workflow_reconciliation" => Some(json!([row.data["status"], row.data["error"]])),
            _ => None,
        })
        .collect()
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
    let waits = waits(e);
    let open = load(e, json!({"view":"findings","status":"observing"}));
    panic!("no judgement for {form}: {requests:?}, {waits:?}, {open}");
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

/// Drives until a diagnosis is under way, then stops the Host in the middle of it.
fn stopped_during_the_diagnosis(e: &Engine) {
    let under_way = |e: &Engine| {
        let state = e.store.snapshot().unwrap();
        state
            .turns
            .iter()
            .any(|turn| turn.consumed && turn.status == TurnStatus::Running)
    };
    for _ in 0..96 {
        if under_way(e) {
            e.stop_owned_runtime().unwrap();
            return;
        }
        drive_manager(e);
    }
    panic!("no diagnosis started: {:?}", requests(e).len());
}

/// Nobody looks after a diagnosis, so the Host that cut it off also has to start it again.
#[test]
fn a_diagnosis_cut_off_by_a_restart_is_done_again() {
    let temp = tempfile::tempdir().unwrap();
    let mut e = setup(temp.path());
    e.harness = Arc::new(Judge {
        silent: 1.into(),
        ..Default::default()
    });
    refused(&e, "invalid_params", "缺少必填项，见「甲方 合同」");
    stopped_during_the_diagnosis(&e);
    let found = settled(&e, "invalid_params");
    let data = &found["data"];
    assert_eq!(data["status"], "classified", "{:?}", waits(&e));
    // The same request went on. A restart is not a failed attempt of the diagnosis.
    assert_eq!(data["attempts"], 1);
    assert_eq!(requests(&e).len(), 1);
}

/// A question that never reached the model judged nothing, so the platform asks again by itself,
/// but not without end.
#[test]
fn a_diagnosis_that_was_never_asked_is_asked_again() {
    for (unsent, status) in [(1, "classified"), (2, "undiagnosed")] {
        let temp = tempfile::tempdir().unwrap();
        let mut e = setup(temp.path());
        e.harness = Arc::new(Judge {
            unsent: unsent.into(),
            ..Default::default()
        });
        refused(&e, "invalid_params", "缺少必填项，见「甲方 合同」");
        let found = settled(&e, "invalid_params");
        assert_eq!(found["data"]["status"], status, "{:?}", waits(&e));
        assert_eq!(found["data"]["attempts"], 2);
        assert_eq!(requests(&e).len(), 2);
    }
}

/// Stopping the Host spends no attempt, however often it happens: the diagnosis still ends.
#[test]
fn a_diagnosis_cut_off_by_every_restart_still_ends() {
    let temp = tempfile::tempdir().unwrap();
    let mut e = setup(temp.path());
    e.harness = Arc::new(Judge {
        silent: 3.into(),
        ..Default::default()
    });
    refused(&e, "invalid_params", "缺少必填项，见「甲方 合同」");
    for _ in 0..3 {
        stopped_during_the_diagnosis(&e);
    }
    let found = settled(&e, "invalid_params");
    assert_eq!(found["data"]["status"], "classified", "{:?}", waits(&e));
    assert_eq!(found["data"]["attempts"], 1);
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

/// The Host drives a project only while its schedule names work. A finding is judged when
/// everything else has ended, so the idle pass has to carry it on.
#[test]
fn a_finding_is_judged_in_a_project_that_has_nothing_else_to_do() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "invalid_params", "缺少必填项");
    refused(&e, "storage_busy", "database is locked");
    let classified = || {
        let page = load(&e, json!({"view":"findings","status":"classified"}));
        page["items"].as_array().unwrap().len()
    };
    for _ in 0..96 {
        if e.scheduling_hints().unwrap().pending {
            drive_manager(&e);
        } else {
            e.improve_while_idle();
        }
        if classified() == 2 {
            return;
        }
    }
    panic!("only {} of 2 findings were judged", classified());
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
fn recurring_symptoms_cannot_starve_opted_in_diagnosis() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    let set = |revision, preferences: Value| {
        e.execute(
            "workflow.improvement.experience",
            Command {
                command_id: id(),
                target: e.store.project_id(),
                expected_revision: Some(revision),
                payload: json!({"preferences":preferences}),
            },
        )
        .unwrap();
    };
    set(
        1,
        json!({"provide":true,"receive":true,"background_diagnosis":false}),
    );
    refused(&e, "invalid_params", "缺少必填项");
    refused_at(&e, "invalid_params", "缺少必填项", now_ms());
    for _ in 0..6 {
        drive_manager(&e);
    }
    assert!(requests(&e).is_empty());
    let open = load(&e, json!({"view":"findings","status":"observing"}));
    assert_eq!(open["items"][0]["data"]["count"], 2);
    assert_eq!(
        open["items"][0]["diagnosis_wait"]["reason"],
        "同类问题仍在观察期"
    );
    assert_eq!(open["items"][0]["diagnosis_wait"]["background"], false);
    assert!(
        open["items"][0]["diagnosis_wait"]["observation_until"]
            .as_u64()
            .unwrap()
            > now_ms()
    );
    set(
        2,
        json!({"provide":true,"receive":true,"background_diagnosis":true}),
    );
    // An older client changes a different setting.
    set(3, json!({"provide":false,"receive":true}));
    let found = settled(&e, "缺少必填项");
    assert_eq!(found["data"]["judged"]["by"], "diagnosis");
    assert_eq!(requests(&e).len(), 1);
    assert_eq!(
        requests(&e)[0].data["diagnosis"]["receipt"]["read_only"],
        true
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
            payload: json!({"preferences":{"provide":true,"receive":true,"observe":true,"diagnose":false}}),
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

/// A later call of the same tool that the platform answered.
fn answered(e: &Engine, at: u64) {
    let name = format!("platform-call-{}", id());
    let project = e.store.project_id().unwrap();
    let mut row = devdesk_core::extension_runtime::record(
        "platform_call",
        name.clone(),
        Scope::project(&project),
        "call".into(),
        1,
        None,
        json!({"handler":"material.process","status":"completed","finished":at,"error":null,
            "preflight":{"binding":{"session_id":"s"}}}),
        true,
    );
    row.id = name.clone();
    store_row(e, name, row);
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[test]
fn a_handed_over_finding_is_watched_until_its_place_works_and_reopens_when_it_does_not() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "invalid_params", "缺少必填项，见「甲方 合同」");
    let found = settled(&e, "invalid_params");
    let read = || load(&e, json!({"view":"finding","id":found["id"]}));
    let view = read();
    let issue = &view["repair"]["issue"];
    assert_eq!(issue["category"], "platform");
    assert_eq!(issue["source"]["round"], 1);
    assert!(!issue.to_string().contains("甲方"), "{issue}");
    let step = |decision: Value| decide(&e, &read(), decision);
    let over = json!({"action":"hand_over","project_id":"platform-project",
        "request_id":"workflow_improvement_request:1","digest":view["repair"]["digest"]});
    step(over.clone()).unwrap();
    assert_eq!(read()["data"]["status"], "repairing");
    let waiting = || {
        let page = load(&e, json!({"view":"findings","status":"waiting"}));
        page["items"].as_array().unwrap().len()
    };
    assert_eq!(waiting(), 1, "a person says when the repair is in use");
    assert!(step(over.clone()).is_err(), "one repair at a time");
    assert!(step(json!({"action":"diagnose"})).is_err());
    step(json!({"action":"deployed","version":"abc123"})).unwrap();
    assert_eq!(waiting(), 0);
    // Calls after the repair is in use say whether it holds.
    let later = now_ms() + 10;
    for at in [later, later + 1] {
        answered(&e, at);
    }
    for _ in 0..4 {
        drive_manager(&e);
    }
    assert_eq!(read()["data"]["status"], "watching");
    assert_eq!(read()["data"]["repair"]["clean"], 2);
    answered(&e, later + 2);
    for _ in 0..4 {
        drive_manager(&e);
    }
    assert_eq!(read()["data"]["status"], "closed");
    // An old trouble that is only read now does not reopen it. A new one does.
    refused(&e, "invalid_params", "缺少必填项，见「甲方 合同」");
    for _ in 0..4 {
        drive_manager(&e);
    }
    assert_eq!(read()["data"]["status"], "closed");
    refused_at(
        &e,
        "invalid_params",
        "缺少必填项，见「甲方 合同」",
        later + 3,
    );
    for _ in 0..4 {
        drive_manager(&e);
    }
    let again = read();
    assert_eq!(again["data"]["status"], "classified");
    assert_eq!(again["data"]["repairs"][0]["version"], "abc123");
    assert_eq!(again["repair"]["issue"]["source"]["round"], 2);
    // Ended by a person and judged again: the next repair is a round of its own as well.
    step(over).unwrap();
    step(json!({"action":"close","reason":"改由配置解决"})).unwrap();
    step(json!({"action":"judge","category":"platform","disposition":"repair","reason":"仍要修"}))
        .unwrap();
    let judged = read();
    assert_eq!(judged["data"]["repairs"].as_array().unwrap().len(), 2);
    assert!(judged["data"]["repair"].is_null());
    assert_eq!(judged["repair"]["issue"]["source"]["round"], 3);
}

/// Most defects are corrected in the source by people, without a request to another project.
/// The finding then says which version corrects it, and is watched like any other repair.
#[test]
fn a_finding_corrected_outside_the_repair_flow_is_marked_with_its_version_and_watched() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "invalid_params", "直接修复 缺少编号");
    let id = settled(&e, "invalid_params")["id"].clone();
    let fixed = || {
        decide(
            &e,
            &view(&e, &id),
            json!({"action":"deployed","version":"c506cb223"}),
        )
    };
    assert!(
        decide(
            &e,
            &view(&e, &id),
            json!({"action":"deployed","version":" "})
        )
        .is_err(),
        "a repair names its version"
    );
    assert_eq!(waiting(&e), 1);
    fixed().unwrap();
    let data = view(&e, &id)["data"].clone();
    assert_eq!(data["status"], "watching");
    assert_eq!(data["repair"]["version"], "c506cb223");
    assert_eq!(data["repair"]["round"], 1);
    assert!(data["repair"]["request_id"].is_null());
    assert_eq!(waiting(&e), 0);
    assert!(fixed().is_err(), "it is in use already");
    // The mark is a claim. The next occurrence takes it back.
    refused_at(&e, "invalid_params", "直接修复 缺少编号", now_ms() + 10);
    for _ in 0..4 {
        drive_manager(&e);
    }
    let again = view(&e, &id)["data"].clone();
    assert_eq!(again["status"], "classified");
    assert_eq!(again["repairs"][0]["version"], "c506cb223");
    // What was set aside is not repaired by saying so.
    let judged =
        json!({"action":"judge","category":"platform","disposition":"none","reason":"误报"});
    decide(&e, &view(&e, &id), judged).unwrap();
    assert!(fixed().is_err());
}

fn view(e: &Engine, id: &Value) -> Value {
    load(e, json!({"view":"finding","id":id}))
}

/// Drives until the finding of the given form has reached the status.
fn settled_in(e: &Engine, form: &str, status: &str) -> Value {
    for _ in 0..96 {
        drive_manager(e);
        let page = load(e, json!({"view":"findings","status":status}));
        for item in page["items"].as_array().unwrap() {
            if item["data"]["form"].as_str().unwrap().contains(form) {
                return item["id"].clone();
            }
        }
    }
    panic!("{form} never became {status}");
}

fn waiting(e: &Engine) -> usize {
    let page = load(e, json!({"view":"findings","status":"waiting"}));
    page["items"].as_array().unwrap().len()
}

fn hand_over(e: &Engine, id: &Value) -> Result<Value> {
    let lead = view(e, id);
    let accepted = json!({"action":"hand_over","project_id":"platform-project",
        "request_id":"workflow_improvement_request:1","digest":lead["repair"]["digest"]});
    decide(e, &lead, accepted)
}

#[test]
fn findings_of_one_cause_are_judged_repaired_and_reopened_together() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "invalid_params", "同源 缺少编号，见「甲方 合同」");
    refused(&e, "blocked", "同源 结构不符，见「甲方 合同」");
    let first = settled(&e, "invalid_params")["id"].clone();
    let second = settled(&e, "blocked")["id"].clone();
    assert_eq!(requests(&e).len(), 1, "one cause is judged once");
    for (own, other) in [(&first, &second), (&second, &first)] {
        let shown = view(&e, own);
        assert_eq!(shown["data"]["same_cause"], json!([other]));
        assert_eq!(shown["linked"][0]["finding_id"], *other);
        assert_eq!(shown["linked"][0]["relation"], "same_cause");
        assert_eq!(shown["data"]["cause"], "报错没有说清缺哪一项");
    }
    let issue = view(&e, &first)["repair"]["issue"].clone();
    assert_eq!(issue["members"].as_array().unwrap().len(), 1);
    assert_eq!(issue["members"][0]["finding_id"], second);
    assert!(!issue.to_string().contains("甲方"), "{issue}");
    let status = |id: &Value| view(&e, id)["data"]["status"].clone();
    hand_over(&e, &first).unwrap();
    assert_eq!(
        [status(&first), status(&second)],
        ["repairing", "repairing"]
    );
    // Whichever of them the operator acts on, the step counts for the whole cause.
    let deployed = json!({"action":"deployed","version":"abc123"});
    decide(&e, &view(&e, &second), deployed).unwrap();
    assert_eq!([status(&first), status(&second)], ["watching", "watching"]);
    refused_at(
        &e,
        "blocked",
        "同源 结构不符，见「甲方 合同」",
        now_ms() + 10,
    );
    for _ in 0..4 {
        drive_manager(&e);
    }
    assert_eq!(
        [status(&first), status(&second)],
        ["classified", "classified"]
    );
    for id in [&first, &second] {
        assert_eq!(view(&e, id)["data"]["repairs"][0]["version"], "abc123");
    }
    hand_over(&e, &second).unwrap();
    let close = json!({"action":"close","reason":"改由配置解决"});
    decide(&e, &view(&e, &first), close).unwrap();
    assert_eq!([status(&first), status(&second)], ["closed", "closed"]);
}

#[test]
fn a_finding_under_repair_is_linked_and_keeps_its_state() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "invalid_params", "同源 缺少编号");
    let first = settled(&e, "invalid_params")["id"].clone();
    hand_over(&e, &first).unwrap();
    refused(&e, "blocked", "同源 结构不符");
    let second = settled_in(&e, "blocked", "repairing");
    let kept = view(&e, &first);
    assert_eq!(kept["data"]["status"], "repairing");
    assert_eq!(kept["data"]["same_cause"], json!([second]));
    // The new symptom goes along with the request that repairs its cause already.
    let joined = view(&e, &second);
    assert_eq!(joined["data"]["status"], "repairing");
    assert_eq!(
        joined["data"]["repair"]["request_id"],
        kept["data"]["repair"]["request_id"]
    );
    let close = json!({"action":"close","reason":"改由配置解决"});
    decide(&e, &kept, close).unwrap();
    // Judged anew, it leaves the cause until the diagnosis says so again.
    decide(&e, &view(&e, &second), json!({"action":"diagnose"})).unwrap();
    assert_eq!(view(&e, &first)["data"]["same_cause"], json!([]));
    assert_eq!(view(&e, &first)["linked"], json!([]));
}

#[test]
fn a_later_diagnosis_corrects_an_earlier_one_and_takes_it_off_the_list() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "invalid_params", "先判 缺少编号");
    let first = settled(&e, "invalid_params")["id"].clone();
    assert_eq!(waiting(&e), 1);
    refused(&e, "blocked", "误判 结构不符");
    let second = settled(&e, "blocked")["id"].clone();
    let old = view(&e, &first)["data"].clone();
    assert_eq!(old["status"], "ignored");
    assert_eq!(old["corrected"]["by"], second);
    assert_eq!(old["corrected"]["reason"], "它只是这处错误的后果");
    assert_eq!(old["category"], "platform", "the old conclusion is kept");
    assert_eq!(old["links"][0]["relation"], "triggered_by");
    let new = view(&e, &second);
    assert_eq!(new["linked"][0]["relation"], "triggers");
    assert_eq!(new["linked"][0]["corrected"], true);
    assert!(
        new["repair"]["issue"]["members"].is_null(),
        "repaired apart"
    );
    assert_eq!(waiting(&e), 1);
    // Once the real cause is repaired the symptom must stay away, or the correction was wrong.
    hand_over(&e, &second).unwrap();
    let deployed = json!({"action":"deployed","version":"abc123"});
    decide(&e, &view(&e, &second), deployed).unwrap();
    refused_at(&e, "invalid_params", "先判 缺少编号", now_ms() + 10);
    for _ in 0..4 {
        drive_manager(&e);
    }
    let back = view(&e, &first)["data"].clone();
    assert_eq!(back["status"], "classified");
    assert!(back["corrected"].is_null());
}

#[test]
fn a_correction_goes_with_the_conclusion_it_rests_on() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "invalid_params", "先判 缺少编号");
    let first = settled(&e, "invalid_params")["id"].clone();
    refused(&e, "blocked", "误判 结构不符");
    let second = settled(&e, "blocked")["id"].clone();
    assert_eq!(view(&e, &first)["data"]["status"], "ignored");
    // The operator says the second one is nothing to repair. Nobody carries the first now.
    let said =
        json!({"action":"judge","category":"external","disposition":"none","reason":"网络问题"});
    decide(&e, &view(&e, &second), said).unwrap();
    let back = view(&e, &first)["data"].clone();
    assert_eq!(back["status"], "classified");
    assert!(back["corrected"].is_null());
    assert_eq!(back["links"], json!([]));
}

#[test]
fn a_word_of_the_operator_is_not_corrected_by_a_diagnosis() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "invalid_params", "先判 缺少编号");
    let first = settled(&e, "invalid_params");
    let said = json!({"action":"judge","category":"process","disposition":"repair","reason":"规则没有写明"});
    decide(&e, &first, said).unwrap();
    refused(&e, "blocked", "误判 结构不符");
    let second = settled(&e, "blocked");
    assert_eq!(second["data"]["status"], "undiagnosed");
    assert_eq!(view(&e, &first["id"])["data"]["status"], "classified");
}

#[test]
fn a_link_to_a_finding_that_was_not_shown_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    refused(&e, "invalid_params", "伪造关联");
    let found = settled(&e, "invalid_params");
    assert_eq!(found["data"]["status"], "undiagnosed");
    let reason = found["data"]["blocked"]["reason"].as_str().unwrap();
    assert!(reason.contains("other:99"), "{reason}");
    assert!(found["data"]["links"].is_null());
}

#[test]
fn a_long_list_of_open_findings_hides_none_of_them() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    e.execute(
        "workflow.improvement.experience",
        Command {
            command_id: id(),
            target: e.store.project_id(),
            expected_revision: Some(1),
            payload: json!({"preferences":{"provide":true,"receive":true,"observe":true,"diagnose":false}}),
        },
    )
    .unwrap();
    for letter in 'a'..='z' {
        refused(&e, "invalid_params", &format!("缺少 {letter}"));
        refused(&e, &format!("rate_limited · {letter}"), "额度已用完");
    }
    let classified = || {
        let mut found = 0;
        let mut after = Value::Null;
        loop {
            let mut params = json!({"view":"findings","status":"classified"});
            if after.is_string() {
                params["after"] = after;
            }
            let page = load(&e, params);
            found += page["items"].as_array().unwrap().len();
            after = page["next_after"].clone();
            if after.is_null() {
                return found;
            }
        }
    };
    for _ in 0..24 {
        drive_manager(&e);
    }
    assert_eq!(classified(), 26);
    // What waits for a person comes as one list, the most frequent first.
    let waiting = load(&e, json!({"view":"findings","status":"waiting"}));
    let items = waiting["items"].as_array().unwrap();
    assert_eq!(items.len(), 26);
    assert!(waiting["next_after"].is_null());
    let counts: Vec<_> = items.iter().map(|i| i["data"]["count"].as_u64()).collect();
    assert!(counts.is_sorted_by(|a, b| a >= b), "{counts:?}");
}

/// The improvement must not start another one because its own agent could not find a file.
#[test]
fn a_failed_read_counts_in_business_work_and_not_in_a_run_of_the_improvement() {
    let temp = tempfile::tempdir().unwrap();
    let mut e = engine(temp.path());
    e.harness = Arc::new(Judge {
        misses: true,
        ..Judge::default()
    });
    let open = policies(&e).remove(0)["proposal_workflow_ref"].clone();
    refused(&e, "invalid_params", "缺少必填项");
    settled(&e, "invalid_params");
    let counting = || {
        for _ in 0..8 {
            drive_manager(&e);
        }
        let page = load(&e, json!({"view":"findings","status":"counting"}));
        page["items"].as_array().unwrap().clone()
    };
    assert_eq!(counting(), Vec::<Value>::new());
    let mut document = source(&e, open.as_str().unwrap());
    document["steps"][0]["harness_permission_ref"] =
        json!("builtin-permission-harness-read-only:2");
    document["steps"][0]["sandbox_permission_ref"] =
        json!("builtin-permission-sandbox-read-only:1");
    let run = cmd(
        &e,
        "workflow.start",
        e.store.project_id().as_deref(),
        json!({"workflow_ref":publish(&e, &document),"orchestration":{"mode":"rust"},
            "inputs":{"request":{"title":"日报"}}}),
    )
    .unwrap();
    let found = counting();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["data"]["place"], "tool:read");
    // What the tool answered is not frozen, so the step cannot be tried again on its own.
    let step = runtime(&e, run["id"].as_str().unwrap())["runtime"]["steps"][0].clone();
    let view = load(&e, json!({"view":"replay","id":step["id"]}));
    assert_eq!(view["replayable"], false);
    assert!(view["reason"].as_str().unwrap().contains("read"), "{view}");
}

/// The agent's experience and the offered lessons. Their SQL is tested in `lessons.rs`.
#[derive(Default)]
struct Offered(std::sync::Mutex<Vec<devdesk_domain::LessonUse>>);
impl ports::AgentContextReader for Offered {
    fn experience(&self, _: &str, _: Option<&str>, _: &Value) -> Result<Value> {
        unreachable!()
    }
    fn workflow_outputs(&self, _: &str, _: Option<&str>, _: &Value) -> Result<Value> {
        unreachable!()
    }
    fn experience_sources(&self, _: &str, work: &str) -> Result<Vec<ports::ExperienceSource>> {
        let known = work == "s";
        Ok(known
            .then(|| ports::ExperienceSource {
                agent_revision_id: AGENT.into(),
                agent_instance_id: "i".into(),
                evidence: devdesk_domain::LessonEvidence {
                    snapshot_id: "snap".into(),
                    session_id: Some("s".into()),
                    turn_id: None,
                    step_execution_id: None,
                },
            })
            .into_iter()
            .collect())
    }
    fn open_lesson_uses(&self, _: &str) -> Result<Vec<devdesk_domain::LessonUse>> {
        Ok(self.0.lock().unwrap().clone())
    }
}
const AGENT: &str = "builtin-devdesk-agent-finding-diagnosis-codex-gpt-6-3-astra:4";

/// With the operator's standing approval the diagnosed wording is the lesson, with no click. A
/// trouble that comes back after a lesson is a person's again.
#[test]
fn a_standing_approval_keeps_the_diagnosed_lesson_without_a_person() {
    let temp = tempfile::tempdir().unwrap();
    let mut e = setup(temp.path());
    e.context_reader = Some(Arc::new(Offered::default()));
    let project = e.store.project_id().unwrap();
    let approve = |auto: Option<bool>| {
        let now = load(&e, json!({"view":"experience"}));
        let mut preferences = json!({"provide":auto.is_some(),"receive":true,"observe":true,
            "diagnose":true,"background_diagnosis":true});
        if let Some(auto) = auto {
            preferences["auto_learn"] = json!(auto);
        }
        e.execute(
            "workflow.improvement.experience",
            Command {
                command_id: id(),
                target: e.store.project_id(),
                expected_revision: now["revision"].as_u64(),
                payload: json!({"preferences":preferences}),
            },
        )
        .unwrap();
        load(&e, json!({"view":"experience"}))["data"]["auto_learn"] == true
    };
    assert!(approve(Some(true)));
    assert!(approve(None), "a client that does not know it keeps it");
    refused(&e, "invalid_params", "没照做");
    let found = settled_in(&e, "invalid_params", "watching");
    let read = || load(&e, json!({"view":"finding","id":found}))["data"].clone();
    let lesson = read()["repair"]["lesson_id"].as_str().unwrap().to_owned();
    let (kept, _) = e.read_lesson(&project, &lesson).unwrap().unwrap();
    assert_eq!(kept.status, devdesk_domain::LessonStatus::Active);
    assert_eq!(kept.lesson, "一次报全所有缺项");
    assert_eq!(read()["repair"]["by"]["kind"], "project_preference");

    refused_at(&e, "invalid_params", "没照做", now_ms() + 10);
    settled_in(&e, "invalid_params", "classified");
    for _ in 0..6 {
        drive_manager(&e);
    }
    assert_eq!(read()["status"], "classified");
    assert!(
        read()["lesson_blocked"]
            .as_str()
            .unwrap()
            .contains("请人工判断")
    );
}

#[test]
fn a_lesson_is_kept_only_when_a_person_words_it_and_is_judged_by_its_uses() {
    let temp = tempfile::tempdir().unwrap();
    let mut e = setup(temp.path());
    let offered = Arc::new(Offered::default());
    e.context_reader = Some(offered.clone());
    let project = e.store.project_id().unwrap();
    refused(&e, "invalid_params", "没照做");
    let found = settled(&e, "invalid_params");
    let read = || load(&e, json!({"view":"finding","id":found["id"]}));
    let draft = read()["lesson"].clone();
    assert_eq!(draft["agent_ref"], AGENT, "{draft}");
    assert_eq!(draft["lesson"], "一次报全所有缺项");
    let learn = json!({"action":"learn","title":"先自检","lesson":"提交前逐项核对必填字段"});
    let saved = decide(&e, &read(), learn.clone()).unwrap();
    assert_eq!(read()["data"]["status"], "watching");
    assert!(decide(&e, &read(), learn).is_err(), "kept once");
    let id_of = saved["data"]["repair"]["lesson_id"].as_str().unwrap();
    let (kept, stored) = e.read_lesson(&project, id_of).unwrap().unwrap();
    assert_eq!(kept.status, devdesk_domain::LessonStatus::Active);
    assert_eq!(kept.lesson, "提交前逐项核对必填字段");
    assert_eq!(kept.evidence[0].snapshot_id, "snap");
    let set = |revision: u64, action: &str| {
        e.execute(
            "workflow.improvement.experience",
            Command {
                command_id: id(),
                target: Some(id_of.into()),
                expected_revision: Some(revision),
                payload: json!({"lesson":action}),
            },
        )
    };
    assert_eq!(set(9, "suspend").unwrap_err().code, "revision_conflict");
    assert_eq!(
        set(stored.revision, "suspend").unwrap()["status"],
        "suspended"
    );

    let used_in = |session: &str, execution: Option<&str>| {
        let fact = devdesk_domain::LessonUse {
            use_id: id(),
            lesson_id: id_of.into(),
            session_id: session.into(),
            turn_id: id(),
            step_execution_id: execution.map(str::to_owned),
        };
        let change = devdesk_core::lesson_records::use_change(&project, &fact);
        store_row(
            &e,
            change.resource.id.clone(),
            ConfigurationRecord::from_storage(change.value).unwrap(),
        );
        offered.0.lock().unwrap().push(fact.clone());
        fact.use_id
    };
    let used = |execution: &str| used_in("s", Some(execution));
    let verdict = |use_id: &str| {
        let key = devdesk_core::lesson_records::outcome_key(use_id);
        let row = e
            .store
            .read_resources(&[concurrency::ResourceKey::new("governance", key)])
            .unwrap()
            .remove(0);
        row.value.map(|value| value["data"]["verdict"].clone())
    };
    // A step that was sent back speaks against the lesson it was offered.
    let hurt = used("sent-back");
    let mut decision = devdesk_core::extension_runtime::record(
        "workflow_decision",
        id(),
        Scope::project(&project),
        "decision".into(),
        1,
        None,
        json!({"operation":"rework","reason":"R1 不达标","execution_id":"sent-back","actor":{"kind":"agent"}}),
        true,
    );
    decision.id = id();
    store_row(&e, decision.id.clone(), decision);
    // One in a run that completed speaks for it, once the whole run has.
    let mut document = source(&e, FLOW);
    document["steps"][0]["confirmation"] = json!("automatic");
    let run = cmd(
        &e,
        "workflow.start",
        Some(&project),
        json!({"workflow_ref":publish(&e, &document),"orchestration":{"mode":"rust"}}),
    )
    .unwrap();
    let run = run["id"].as_str().unwrap().to_owned();
    let step = runtime(&e, &run)["runtime"]["steps"][0]["id"].clone();
    let good = used(step.as_str().unwrap());
    let gone = used("removed-since");
    // A manager has no step of its own. The run it manages speaks for what it was offered.
    let link = |kind: &str, name: String, data: Value| {
        let scope = Scope::project(&project);
        let mut row = devdesk_core::extension_runtime::record(
            kind,
            name.clone(),
            scope,
            kind.into(),
            1,
            None,
            data,
            true,
        );
        row.id = name.clone();
        store_row(&e, name, row);
    };
    link(
        "workflow_controller",
        "manager".into(),
        json!({"root_instance_id":run}),
    );
    link(
        "controller_session",
        "formal-session-source:managing".into(),
        json!({"controller_id":"manager"}),
    );
    let managed = used_in("managing", None);
    let chat = used_in("unknown", None);
    for _ in 0..200 {
        drive_manager(&e);
        if verdict(&good).is_some() && verdict(&managed).is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(verdict(&hurt), Some(json!("harmful")));
    let status = runtime(&e, &run)["runtime"]["steps"].clone();
    assert_eq!(verdict(&good), Some(json!("helpful")), "{status}");
    assert_eq!(verdict(&gone), Some(json!("neutral")));
    assert_eq!(verdict(&managed), Some(json!("helpful")));
    assert_eq!(verdict(&chat), None);
}

fn publish(e: &Engine, document: &Value) -> Value {
    let draft = json!({"name":"Step","document":document});
    let draft = cmd(e, "workflow.create", None, draft).unwrap();
    cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap()["id"].clone()
}

/// The data of a stored configuration, to publish a variant of it.
fn source(e: &Engine, id: &str) -> Value {
    let state = e.store.snapshot().unwrap();
    state.configuration(id).unwrap().data.clone()
}

/// A step taken out of its run keeps its task and its frozen inputs, and is a workflow the
/// platform publishes and starts like any other.
#[test]
fn the_step_that_went_wrong_can_be_run_again_on_its_own() {
    let temp = tempfile::tempdir().unwrap();
    let mut e = engine(temp.path());
    e.harness = Arc::new(Judge::default());
    let open = policies(&e).remove(0)["proposal_workflow_ref"].clone();
    let mut document = source(&e, open.as_str().unwrap());
    document["steps"][0]["harness_permission_ref"] =
        json!("builtin-permission-harness-read-only:2");
    document["steps"][0]["sandbox_permission_ref"] =
        json!("builtin-permission-sandbox-read-only:1");
    let review = publish(&e, &document);
    let project = e.store.project_id().unwrap();
    let running = std::cell::RefCell::new(None::<String>);
    let start = |workflow: &Value, inputs: &Value| {
        // One project works on one root run at a time.
        if let Some(run) = running.take() {
            cmd(&e, "workflow.cancel", Some(&run), json!({})).unwrap();
            for _ in 0..4 {
                drive_manager(&e);
            }
        }
        let run = cmd(
            &e,
            "workflow.start",
            Some(&project),
            json!({"workflow_ref":workflow,"inputs":inputs,"orchestration":{"mode":"rust"}}),
        )
        .unwrap();
        for _ in 0..4 {
            drive_manager(&e);
        }
        let run = run["id"].as_str().unwrap().to_owned();
        let step = runtime(&e, &run)["runtime"]["steps"][0].clone();
        running.replace(Some(run));
        step
    };
    let given = json!({"request":{"title":"日报","rows":[1,2]}});
    let step = start(&review, &given);
    let view = load(&e, json!({"view":"replay","id":step["id"]}));
    assert_eq!(view["replayable"], true, "{view}");
    assert_eq!(view["case"]["inputs"], given);
    assert_eq!(view["still_needed"].as_array().unwrap().len(), 2);
    let single = publish(&e, &view["document"]);
    let again = start(&single, &view["case"]["inputs"]);
    assert_eq!(again["inputs"], step["inputs"]);
    assert_eq!(again["step"], step["step"]);
    // A step that could write may have depended on files nobody kept.
    let wrote = start(&open, &given);
    let view = load(&e, json!({"view":"replay","id":wrote["id"]}));
    assert!(view["reason"].as_str().unwrap().contains("工作区"));
    // A tool step has nothing to try again with a model.
    let tool = start(&json!(FLOW), &json!({}));
    let view = load(&e, json!({"view":"replay","id":tool["id"]}));
    assert_eq!(view["replayable"], false);
    assert!(view["reason"].is_string());
}

/// Refuses every session with one code, after noting which runtime it was asked for.
struct Missing(&'static str, std::sync::Mutex<Vec<String>>);
impl Missing {
    fn new(code: &'static str) -> Arc<Self> {
        Arc::new(Self(code, Default::default()))
    }
}
impl ports::DomainReader for Missing {
    fn read(&self, _: &str, _: &str, _: Value) -> Result<Value> {
        unreachable!()
    }
    fn check_background_session(
        &self,
        _: &ProjectState,
        agent: &AgentComposition,
        _: &VersionedPermissionLock,
    ) -> Result<()> {
        self.1.lock().unwrap().push(agent.model_ref.clone());
        Err(devdesk_domain::err(self.0, "test supply missing"))
    }
}

#[test]
fn the_diagnosis_keeps_its_own_runtime_and_waits_for_what_that_needs() {
    let temp = tempfile::tempdir().unwrap();
    let mut e = setup(temp.path());
    let view = load(&e, json!({"view":"experience"}));
    let diagnosis = &view["diagnosis"];
    // The project works with other runtimes, its manager included.
    let options = diagnosis["options"].as_array().unwrap();
    assert!(!options.is_empty());
    assert_eq!(diagnosis["read_only"], true);
    assert_eq!(diagnosis["agent_ref"], AGENT);
    assert_eq!(diagnosis["model_ref"], "builtin-model-gpt-6-3-astra-high:1");
    refused(&e, "invalid_params", "缺少材料编号");
    for (code, state) in [
        ("authentication_required", "waiting_credentials"),
        ("runtime_image_unavailable", "waiting_runtime"),
        ("rate_limited", "waiting_quota"),
        ("configuration_required", "waiting_configuration"),
    ] {
        let missing = Missing::new(code);
        e.domain_reader = Some(missing.clone());
        for _ in 0..4 {
            drive_manager(&e);
        }
        assert!(requests(&e).is_empty());
        let page = load(&e, json!({"view":"findings","status":"observing"}));
        assert_eq!(page["items"][0]["data"]["blocked"]["state"], state);
        let shown = load(&e, json!({"view":"experience"}))["diagnosis"]["wait"].clone();
        if state == "waiting_configuration" {
            assert!(shown.is_null(), "{shown}");
        } else {
            assert_eq!(shown["state"], state);
        }
        // Waiting never turns to another model.
        let asked = missing.1.lock().unwrap();
        assert!(!asked.is_empty());
        assert!(
            asked.iter().all(|model| model.contains("astra")),
            "{asked:?}"
        );
    }
    e.domain_reader = None;
    let result = settled(&e, "invalid_params");
    assert_eq!(result["data"]["judged"]["agent_ref"], AGENT);
    assert_eq!(requests(&e).len(), 1);
}

#[test]
fn a_project_whose_manager_plans_freely_is_diagnosed_without_a_workflow_of_its_own() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    let project = e.store.project_id().unwrap();
    let state = e.store.snapshot().unwrap();
    let mut chosen = state
        .governance
        .iter()
        .filter(|row| row.r#type == "project_configuration" && row.definition_id == project)
        .max_by_key(|row| row.revision)
        .unwrap()
        .data
        .clone();
    chosen["workflow_ref"] = Value::Null;
    chosen["orchestration"] = json!({"mode":"agent-auto"});
    chosen["orchestrator_role_ref"] = json!(ROLES[0]);
    chosen["role_agent_bindings"][ROLES[0]] = json!(crate::runtime::shipped(
        "software-development.agent-gpt-6-2-sol-team-manager"
    ));
    cmd(&e, "project.configuration.update", Some(&project), chosen).unwrap();
    refused(&e, "invalid_params", "缺少材料编号");
    let result = settled(&e, "invalid_params");
    assert_eq!(result["data"]["judged"]["agent_ref"], AGENT);
}

#[test]
fn a_runtime_an_operator_chose_earlier_still_holds() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    let view = load(&e, json!({"view":"experience"}));
    let pair = view["diagnosis"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|pair| pair["model_ref"] == "builtin-model-glm-5-3-flash:1")
        .unwrap();
    let save = |pair: &Value| {
        e.execute("workflow.improvement.experience",Command{
        command_id:id(),target:e.store.project_id(),expected_revision:Some(1),
        payload:json!({"preferences":{"provide":true,"receive":true,"observe":true,"diagnose":true,
            "diagnosis_runtime":pair}}),
    })
    };
    let mut other = pair.clone();
    other["model_ref"] = json!("unauthorized:1");
    assert!(save(&other).is_err());
    save(pair).unwrap();
    let chosen = load(&e, json!({"view":"experience"}))["diagnosis"].clone();
    assert_eq!(chosen["model_ref"], pair["model_ref"]);
    assert_eq!(chosen["harness_ref"], pair["harness_ref"]);
}

#[test]
fn independent_diagnosis_agent_is_frozen_and_can_return_to_the_default() {
    let temp = tempfile::tempdir().unwrap();
    let e = setup(temp.path());
    let read = || load(&e, json!({"view":"experience"}));
    let change = |revision: u64, preferences: Value| {
        e.execute(
            "workflow.improvement.experience",
            Command {
                command_id: id(),
                target: e.store.project_id(),
                expected_revision: Some(revision),
                payload: json!({"preferences":preferences}),
            },
        )
    };
    let before = read();
    let agent = "builtin-devdesk-agent-finding-diagnosis-codex-gpt-6-2-sol:4";
    assert_eq!(before["diagnosis"]["agent_ref"], AGENT);
    assert!(
        before["diagnosis"]["agents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == agent)
    );
    let mut prefs = before["data"].clone();
    let revision = before["revision"].as_u64().unwrap();
    prefs["diagnosis_agent_ref"] = json!("builtin-devdesk-agent-assistant-codex-gpt-6-3-astra:2");
    assert!(change(revision, prefs.clone()).is_err());
    prefs["diagnosis_agent_ref"] = json!(agent);
    prefs["diagnosis_runtime"] = json!({"model_ref":"unknown:1"});
    assert!(change(revision, prefs.clone()).is_err());
    prefs.as_object_mut().unwrap().remove("diagnosis_runtime");
    change(revision, prefs.clone()).unwrap();
    assert_eq!(read()["diagnosis"]["agent_ref"], agent);
    let mut old = before["data"].clone();
    old["receive"] = json!(!old["receive"].as_bool().unwrap());
    assert!(change(revision, old.clone()).is_err());
    change(revision + 1, old).unwrap();
    assert_eq!(read()["diagnosis"]["agent_ref"], agent);
    refused(&e, "invalid_params", "缺少必填项");
    let found = settled(&e, "invalid_params");
    assert_eq!(found["data"]["judged"]["agent_ref"], agent);
    let list = load(&e, json!({"view":"executions","finding_id":found["id"]}));
    assert_eq!(list["items"][0]["result_status"], "finished", "{list}");
    prefs["diagnosis_agent_ref"] = Value::Null;
    change(revision + 2, prefs).unwrap();
    assert_eq!(
        read()["diagnosis"]["agent_ref"],
        before["diagnosis"]["agent_ref"]
    );
    let detail = load(
        &e,
        json!({"view":"execution","root_instance_id":list["items"][0]["root_instance_id"]}),
    );
    assert_eq!(detail["steps"][0]["agent"], agent);
}
