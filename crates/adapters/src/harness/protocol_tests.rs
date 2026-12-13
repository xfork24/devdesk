use super::*;
use std::time::Duration;
#[test]
fn codex_turn_wire_uses_frozen_effort_or_model_default() {
    for (effort, parameters, expected) in [
        (Some("ultra"), None, Some("ultra")),
        (None, None, None),
        (None, Some(json!({"reasoning_effort":"high"})), Some("high")),
        (None, Some(json!({})), None),
    ] {
        let mut binding = json!({
            "installation":{"id":"fixture","key":{"provider":"codex","version":runtime_preparation::default_version(HarnessProvider::Codex),"os":"linux","arch":"aarch64"},"artifact":{"kind":"docker_image","image_id":format!("sha256:{}","a".repeat(64))},"source":"fixture","license":"test"},
            "adapter_version":"fixture/v1","model":"catalog-model","model_parameters":effort.map(|effort| json!({"reasoning_effort":effort})).unwrap_or(json!({})),
            "tool_policy":"read_only","work_type":"discussion","configuration_digest":"a".repeat(64)
        });
        if let Some(parameters) = parameters {
            binding["agent_configuration"] = json!({
                "agent_instance_id":"fixture-instance","agent_revision_id":"fixture-agent","composition_hash":"a".repeat(64),
                "model_revision_id":"fixture-model","harness_revision_id":"fixture-harness","model_provider":"openai",
                "model_parameters":parameters,"tool_revisions":[]
            });
        }
        let request: TurnDispatch = serde_json::from_value(json!({
            "session":{"id":"session","owner_id":"project","agent":"fixture-agent","harness":"fixture","sandbox":"fixture","origin":"external","runtime_binding":binding},
            "turn":{"id":"turn","project_id":"project","session_id":"session","client_message_id":"client","input":"Frozen effort fixture","input_digest":"b".repeat(64),"status":"queued","consumed":false,"revision":1}
        })).unwrap();
        // Echo transport observes the actual emitted JSONL request without a model or network.
        let mut command = std::process::Command::new("/bin/cat");
        command.arg("-u");
        let mut worker = Worker {
            acp: None,
            workspace_dir: PathBuf::new(),
            permissions: None,
            wire: JsonlProcess::spawn(command).unwrap(),
            provider: HarnessProvider::Codex,
            session: "native-thread".into(),
            operation: id(),
            container: "fixture".into(),
            image: "fixture".into(),
            log: PathBuf::new(),
            activity: None,
            requests: HashMap::new(),
        };
        worker.dispatch(&request).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let frame = loop {
            if let Some(frame) = worker.wire.drain().unwrap().into_iter().next() {
                break frame;
            }
            assert!(std::time::Instant::now() < deadline, "missing turn request");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(frame["method"], "turn/start");
        assert_eq!(frame["params"]["threadId"], "native-thread");
        assert_eq!(frame["params"]["effort"].as_str(), expected);
        if expected.is_none() {
            assert!(frame["params"].get("effort").is_none());
        }
    }
}

#[test]
fn foreign_tool_requests_are_denied_without_revoking_the_parent_turn() {
    for provider in [HarnessProvider::Codex, HarnessProvider::Dsh] {
        let mut command = std::process::Command::new("/bin/cat");
        command.arg("-u");
        let mut worker = Worker {
            acp: None,
            workspace_dir: PathBuf::new(),
            permissions: None,
            wire: JsonlProcess::spawn(command).unwrap(),
            provider,
            session: "root-thread".into(),
            operation: id(),
            container: "fixture".into(),
            image: "fixture".into(),
            log: PathBuf::new(),
            activity: None,
            requests: HashMap::new(),
        };
        let mut activity = Activity {
            budget: Duration::from_secs(900),
            deadline: std::time::Instant::now() + Duration::from_secs(900),
            turn: "root-turn".into(),
            request: 99,
            external: Some("external-root-turn".into()),
            consumed: true,
            terminal: None,
            wait: None,
            done: false,
            buffered: vec![],
            serial: 0,
            assistant_item: 0,
        };
        let method = if provider == HarnessProvider::Codex {
            "item/tool/call"
        } else {
            "devdesk/tool/call"
        };
        let frame = |identity: u64, thread: &str| json!({"id":identity,"method":method,"params":{"threadId":thread,"sessionId":thread,"turnId":"external-root-turn","callId":format!("call-{identity}"),"tool":"devdesk_workflow_step_dispatch","arguments":{}}});
        if provider == HarnessProvider::Codex {
            let mut changed_input = frame(3, "root-thread");
            changed_input["params"]["turnId"] = json!("foreign-turn");
            assert!(
                worker
                    .project(&mut activity, vec![changed_input])
                    .unwrap()
                    .is_empty()
            );
            assert!(!worker.requests.contains_key("3"));
        }
        let observations = worker
            .project(
                &mut activity,
                vec![frame(1, "foreign-subthread"), frame(2, "root-thread")],
            )
            .unwrap();
        if provider == HarnessProvider::Codex {
            assert!(
                matches!(
                    observations.first(),
                    Some(Obs::Admitted { turn, external_turn: Some(external), message: None })
                        if turn == "root-turn" && external == "external-root-turn"
                ),
                "a native tool batch must carry its acknowledged original input"
            );
        }
        let tool_calls = observations
            .iter()
            .filter(|observation| matches!(observation, Obs::ToolCall { .. }))
            .collect::<Vec<_>>();
        assert_eq!(tool_calls.len(), 1);
        assert!(
            matches!(tool_calls[0], Obs::ToolCall{thread,request,..} if thread=="root-thread" && request==&json!(2))
        );
        assert!(!activity.done && activity.terminal.is_none());
        assert!(!worker.requests.contains_key("1"));
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let reply = loop {
            let frames = worker.wire.drain().unwrap();
            if let Some(reply) = frames.into_iter().find(|f| f["id"] == 1) {
                break reply;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(reply["result"]["success"], false);
    }
}

#[test]
fn codex_flushes_late_tool_and_usage_evidence_before_terminal() {
    let mut command = std::process::Command::new("/bin/cat");
    command.arg("-u");
    let mut worker = Worker {
        acp: None,
        workspace_dir: PathBuf::new(),
        permissions: None,
        wire: JsonlProcess::spawn(command).unwrap(),
        provider: HarnessProvider::Codex,
        session: "thread".into(),
        operation: id(),
        container: "fixture".into(),
        image: "fixture".into(),
        log: PathBuf::new(),
        activity: None,
        requests: HashMap::new(),
    };
    let mut activity = Activity {
        budget: Duration::from_secs(900),
        deadline: std::time::Instant::now() + Duration::from_secs(900),
        turn: "turn".into(),
        request: 1,
        external: Some("native-turn".into()),
        consumed: true,
        terminal: None,
        wait: None,
        done: false,
        buffered: vec![],
        serial: 0,
        assistant_item: 0,
    };
    let request = json!(2);
    let observed = worker.project(&mut activity, vec![json!({
        "id":request,"method":"item/tool/call","params":{"threadId":"thread","turnId":"native-turn",
        "callId":"experience-call","tool":"devdesk_agent_experience_read",
        "arguments":{"source_project_id":"origin","snapshot_id":"historical-snapshot"}}
    })]).unwrap();
    assert!(
        matches!(&observed[..], [Obs::Admitted { turn, external_turn: Some(external), message: None }, Obs::ToolCall { arguments, .. }]
            if turn == "turn" && external == "native-turn" && arguments["snapshot_id"] == "historical-snapshot")
    );
    let result = json!({"content_chunk":"verified historical work","next_offset":null});
    worker
        .answer_tool(
            &request,
            &ToolReceipt {
                invocation_id: "experience-call".into(),
                success: true,
                content: vec![json!({"type":"text","text":result.to_string()})],
                structured_content: Some(result.clone()),
                remote_effect: "not_applied".into(),
                error: None,
                origin: Origin::External,
            },
        )
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let reply = loop {
        if let Some(frame) = worker.wire.drain().unwrap().into_iter().next() {
            break frame;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "missing experience tool reply"
        );
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(reply["id"], request);
    assert_eq!(
        reply["result"],
        json!({"success":true,"contentItems":[{"type":"inputText","text":result.to_string()}]})
    );
    let live: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/protocols/codex-usage.json"
    ))
    .unwrap();
    let mut usage = json!({"method":"thread/tokenUsage/updated","params":live["usage"][0]});
    usage["params"]["threadId"] = json!("thread");
    usage["params"]["tokenUsage"]["unknown"] = json!("discard");
    let pricing: ModelPricing = serde_json::from_value(json!({
        "revision":"replay-only","currency":"USD","rule":"micros_per_million_half_up_v1",
        "tiers":[{"input":1_000_000,"cached_input":250_000,"output":2_000_000}]
    }))
    .unwrap();
    let mut foreign = usage.clone();
    foreign["params"]["turnId"] = json!("foreign");
    let observations = worker.project(&mut activity, vec![
        usage.clone(), foreign,
        json!({"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"native-turn","status":"completed"}}}),
        json!({"method":"item/completed","params":{"threadId":"thread","turnId":"native-turn","item":{"type":"dynamicToolCall","id":"experience-call","tool":"devdesk_agent_experience_read","status":"completed"}}}),
        json!({"method":"item/completed","params":{"threadId":"thread","turnId":"different-turn","item":{"type":"agentMessage","id":"foreign"}}}),
        usage,
        json!({"id":3,"method":"item/tool/call","params":{"threadId":"thread","turnId":"native-turn","callId":"late-request","tool":"devdesk_agent_experience_read","arguments":{}}}),
    ]).unwrap();
    assert_eq!(observations.len(), 4);
    let mut keys = vec![];
    for n in [0, 2] {
        let Obs::Message {
            key,
            kind: ConversationEventKind::Usage,
            content,
            ..
        } = &observations[n]
        else {
            panic!("missing usage")
        };
        keys.push(key);
        let sample: ModelUsage = serde_json::from_str(content).unwrap();
        assert!(sample.last.valid());
        assert_eq!(sample.total.as_ref(), Some(&sample.last));
        assert_eq!(json!(sample), live["usage"][0]["tokenUsage"]);
        // 2,213 uncached + 8,064 / 4 cache hits + 7 * 2 output.
        assert_eq!(pricing.cost_micros(&sample.last), Some(4_243));
        assert!(!content.contains("discard"));
    }
    assert_eq!(keys[0], keys[1]);
    assert!(
        matches!(&observations[1], Obs::Message { kind: ConversationEventKind::Tool, item, .. } if item == "experience-call")
    );
    assert!(matches!(
        &observations[3],
        Obs::Terminal {
            outcome: ProviderTerminal::Completed,
            quiescent: true,
            ..
        }
    ));
    assert_eq!(worker.requests.len(), 1);
}

#[test]
fn dsh_fast_completion_replays_pre_admission_consumption_before_output() {
    let answer = QuestionAnswer {
        id: "delivery".into(),
        selected: vec!["Tests".into()],
        custom: None,
    };
    assert!(
        serde_json::to_value(answer)
            .unwrap()
            .get("custom")
            .is_none(),
        "DSH SDK rejects null optional custom text"
    );
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/protocols/dsh-fast-completion.json"
    ))
    .unwrap();
    let frames: Vec<Value> = serde_json::from_value(fixture["frames"].clone()).unwrap();
    let session = frames[0]["params"]["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let mut command = std::process::Command::new("/bin/cat");
    command.arg("-u");
    let mut worker = Worker {
        acp: None,
        workspace_dir: PathBuf::new(),
        permissions: None,
        wire: JsonlProcess::spawn(command).unwrap(),
        provider: HarnessProvider::Dsh,
        session,
        operation: id(),
        container: "fixture".into(),
        image: "fixture".into(),
        log: PathBuf::new(),
        activity: None,
        requests: HashMap::new(),
    };
    let mut activity = Activity {
        budget: std::time::Duration::from_secs(900),
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(900),
        turn: id(),
        request: 2,
        external: None,
        consumed: false,
        terminal: None,
        wait: None,
        done: false,
        buffered: vec![],
        serial: 0,
        assistant_item: 0,
    };
    let observations = worker.project(&mut activity, frames).unwrap();
    assert!(
        observations
            .iter()
            .any(|v| matches!(v, Obs::Consumed { .. }))
    );
    assert!(observations.iter().any(|v| matches!(v,Obs::Message{kind:ConversationEventKind::Assistant,content,..} if content=="LIFECYCLE_OK")));
    assert!(
        activity.wait.is_some(),
        "turn/end must schedule real quiescence proof in the same drain"
    );
    let request = activity.wait.unwrap();
    let observations = worker
        .project(&mut activity, vec![json!({"id":request,"result":{}})])
        .unwrap();
    assert!(observations.iter().any(|v| matches!(
        v,
        Obs::Terminal {
            outcome: ProviderTerminal::Completed,
            quiescent: true,
            ..
        }
    )));
    activity.done = false;
    activity.deadline = std::time::Instant::now() - std::time::Duration::from_secs(1);
    worker.activity = Some(activity);
    assert_eq!(worker.poll().unwrap_err().code, "provider_timeout");
}
