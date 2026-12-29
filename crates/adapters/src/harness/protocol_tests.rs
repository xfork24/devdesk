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
            claude: None,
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
            claude: None,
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
            last_output: std::time::Instant::now(),
            dsh: Default::default(),
            limits: Default::default(),
            budget: Duration::from_secs(900),
            deadline: std::time::Instant::now() + Duration::from_secs(900),
            turn: "root-turn".into(),
            request: 99,
            external: Some("external-root-turn".into()),
            consumed: true,
            terminal: None,
            refused: None,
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
        claude: None,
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
        last_output: std::time::Instant::now(),
        dsh: Default::default(),
        limits: Default::default(),
        budget: Duration::from_secs(900),
        deadline: std::time::Instant::now() + Duration::from_secs(900),
        turn: "turn".into(),
        request: 1,
        external: Some("native-turn".into()),
        consumed: true,
        terminal: None,
        refused: None,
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

fn dsh_worker(session: String) -> Worker {
    let mut command = std::process::Command::new("/bin/cat");
    command.arg("-u");
    Worker {
        acp: None,
        claude: None,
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
    }
}

fn dsh_activity(request: u64) -> Activity {
    Activity {
        last_output: std::time::Instant::now(),
        dsh: Default::default(),
        limits: Default::default(),
        budget: std::time::Duration::from_secs(900),
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(900),
        turn: id(),
        request,
        external: None,
        consumed: false,
        terminal: None,
        refused: None,
        wait: None,
        done: false,
        buffered: vec![],
        serial: 0,
        assistant_item: 0,
    }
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
    let mut worker = dsh_worker(session);
    let mut activity = dsh_activity(2);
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

// DSH may splice the user input before session/prompt returns. Its internal
// retries belong to one Step; no extra DevDesk dispatch or usage is implied.
fn dsh_rejections() -> Vec<Value> {
    dsh_rejections_with_code("1302")
}

fn dsh_rejections_with_code(code: &str) -> Vec<Value> {
    let body = json!({"code":code,"message":"private provider detail"});
    let rejection = json!({"code":"RATE_LIMIT","message":format!("429: {body}")});
    let mut seq = 63;
    let mut event = |kind: &str, data: Value| {
        let frame = json!({"method":"session.event","params":{"sessionId":"s",
            "event":{"seq":seq,"type":kind,"data":data}}});
        seq += 1;
        frame
    };
    let user = json!({"role":"user","id":"message"});
    let step = json!({"turn":4,"step":1});
    let mut frames = vec![
        event(
            "agent/inbox/spliced",
            json!({"target":"next-turn","inserted":[user]}),
        ),
        json!({"method":"session.status","params":{"sessionId":"s","status":"running"}}),
        event("turn/start", json!({"turn":4})),
        event(
            "agent/inbox/spliced",
            json!({"target":"next-turn","inserted":[],"removedCount":1}),
        ),
        json!({"id":0,"result":{"messageId":"message"}}),
        event("step/start", step.clone()),
        event("system/message", step.clone()),
        event("user/message", user),
        event("request/header", json!({"startsSeries":true})),
    ];
    for attempt in 1..=6 {
        frames.push(event("assistant/attempt",json!({"turn":4,"step":1,"stream":[
            {"type":"chunk","chunk":{"type":"usage","usage":{"inputTokens":0,"outputTokens":0,"totalTokens":0}}},
            {"type":"chunk","chunk":{"type":"finish","reason":{"kind":"error","failure":rejection}}}
        ]})));
        if attempt < 6 {
            let retry = json!({"turn":4,"step":1,"retry":attempt,"retryId":attempt.to_string()});
            let mut scheduled = retry.clone();
            scheduled["failure"] = rejection.clone();
            frames.push(event("llm/retry", scheduled));
            frames.push(event("llm/retry-started", retry));
        }
    }
    frames.push(event("step/end", step));
    frames.push(event(
        "turn/end",
        json!({"turn":4,"reason":{"kind":"error",
        "error":{"code":"RATE_LIMIT","message":"private terminal detail"}}}),
    ));
    frames.push(json!({"method":"session.status","params":{"sessionId":"s","status":"idle"}}));
    frames
}

fn dsh_finish(worker: &mut Worker, frames: Vec<Value>) -> Vec<Obs> {
    // Reserve zero for the synthetic admission. The wire allocates wait IDs from 1.
    let mut activity = dsh_activity(0);
    let mut observed = vec![];
    for batch in frames.chunks(4) {
        observed.extend(worker.project(&mut activity, batch.to_vec()).unwrap());
    }
    assert!(matches!(
        observed.as_slice(),
        [Obs::Admitted { .. }, Obs::Consumed { .. }, ..]
    ));
    assert!(!observed.iter().any(|o| matches!(
        o,
        Obs::Terminal { .. }
            | Obs::Message {
                kind: ConversationEventKind::Status,
                ..
            }
    )));
    let wait = activity.wait.unwrap();
    observed.extend(
        worker
            .project(&mut activity, vec![json!({"id":wait,"result":{}})])
            .unwrap(),
    );
    assert!(activity.done);
    observed
}

fn dsh_failure(observed: &[Obs]) -> &str {
    let [
        ..,
        Obs::Message {
            kind: ConversationEventKind::Status,
            content,
            ..
        },
        Obs::Terminal {
            outcome: ProviderTerminal::Failed,
            reason,
            quiescent: true,
            ..
        },
    ] = observed
    else {
        panic!("missing DSH diagnostic or failed terminal")
    };
    assert_eq!(reason, "rate_limited");
    assert!(!content.contains("private"));
    content
}

#[test]
fn dsh_repeated_zero_usage_rejections_reach_the_workflow_only_after_wait() {
    let mut worker = dsh_worker("s".into());
    let observed = dsh_finish(&mut worker, dsh_rejections());
    assert_eq!(observed.len(), 4);
    let diagnostic = dsh_failure(&observed);
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(include_str!("../../../../sql/project/schema.sql"))
        .unwrap();
    conn.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO turns(id,project_id,session_id,client_message_id,input,input_digest,status,consumed,finished,revision,cancel_requested)
        VALUES('turn','project','session','message','','digest','failed',1,10,1,0);").unwrap();
    conn.execute("INSERT INTO conversation_events(id,session_id,turn_id,sequence,deduplication_key,kind,content,time)
        VALUES('failure','session','turn',1,'failure','status',?1,10),
              ('end','session','turn',2,'terminal','status','rate_limited',11)",[diagnostic]).unwrap();
    let projection = crate::workflow_observations::turn(&conn, "turn")
        .unwrap()
        .unwrap();
    let error: Error = serde_json::from_value(projection["failure"].clone()).unwrap();
    assert_eq!(error.code, "rate_limited");
    assert!(error.message.contains("HTTP 429") && error.message.contains("1302"));
    let failure = WorkflowFailure::from_error(&error, "turn".into(), ExecutionFailureKind::Unknown);
    assert_eq!(failure.kind, ExecutionFailureKind::Technical);
    assert_eq!(failure.effect, ExecutionFailureEffect::NotApplied);
}

#[test]
fn dsh_zero_usage_quota_rejections_with_context_snapshots_are_retryable() {
    let mut frames = dsh_rejections_with_code("1308");
    let event = |kind: &str, data: Value| {
        json!({"method":"session.event","params":{"sessionId":"s",
        "event":{"type":kind,"data":data}}})
    };
    frames.splice(
        8..9,
        [
            event(
                "user/message",
                json!({"role":"user","source":{"form":"snapshot","kind":"runtime-context"}}),
            ),
            event(
                "user/message",
                json!({"role":"user","source":{"form":"snapshot","kind":"time-context"}}),
            ),
            event(
                "request/header",
                json!({"reason":"initial","header":{"config":{},"tools":[]}}),
            ),
            event(
                "request/context",
                json!({"contextWindow":1024,"model":"model","provider":"provider"}),
            ),
            event(
                "session/title",
                json!({"source":{"kind":"fallback"},"messageSeqs":[8],"title":"title"}),
            ),
        ],
    );
    frames.splice(
        0..0,
        [
            event("permission/preset", json!({"preset":"devdesk"})),
            event("sandbox/mode", json!({"mode":"read-only"})),
            event("approval/policy", json!({"policy":"never"})),
        ],
    );
    for (seq, frame) in frames
        .iter_mut()
        .filter(|frame| frame["method"] == "session.event")
        .enumerate()
    {
        frame["params"]["event"]["seq"] = json!(seq);
    }
    let mut worker = dsh_worker("s".into());
    let observed = dsh_finish(&mut worker, frames.clone());
    let error: Error = serde_json::from_str(dsh_failure(&observed)).unwrap();
    assert!(error.message.contains("1308"));
    assert_eq!(
        error.execution_failure.unwrap().effect,
        ExecutionFailureEffect::NotApplied
    );
    frames[11]["params"]["event"]["data"]["source"]["kind"] = json!("other");
    let observed = dsh_finish(&mut worker, frames);
    let error: Error = serde_json::from_str(dsh_failure(&observed)).unwrap();
    assert_eq!(
        error.execution_failure.unwrap().effect,
        ExecutionFailureEffect::Unknown
    );
}

#[test]
fn dsh_reports_the_providers_reset_without_repeating_its_words() {
    let mut frames = dsh_rejections_with_code("1308");
    for frame in &mut frames {
        let message = "/params/event/data/stream/1/chunk/reason/failure/message";
        if let Some(message) = frame.pointer_mut(message) {
            *message = json!(
                r#"429: {"code":"1308","message":"private 您的限额将在 2099-12-21 19:35:26 重置。"}"#
            );
        }
    }
    let observed = dsh_finish(&mut dsh_worker("s".into()), frames);
    let error: Error = serde_json::from_str(dsh_failure(&observed)).unwrap();
    let limit = error.provider_limit.unwrap();
    assert_eq!(limit.kind, ProviderLimitKind::Quota);
    assert_eq!(limit.effect, ProviderLimitEffect::None);
    assert_eq!(limit.resets_at, Some(4_101_536_126_000));
}

#[test]
fn dsh_rate_limit_never_clears_an_earlier_effect_or_uncertain_attempt() {
    let mut worker = dsh_worker("s".into());
    let base = dsh_rejections();
    for (n, field, value) in [
        (5, "step", json!(2)),
        (7, "id", json!("other")),
        (9, "turn", json!(9)),
        (9, "responseId", json!("billed")),
        (9, "stream/0/chunk/usage/inputTokens", json!(1)),
        (9, "stream/0/chunk/usage/totalTokens", Value::Null),
        (9, "stream/0/chunk/usage/cacheReadTokens", json!(1)),
        (9, "stream/0/chunk/usage/cost", json!(0.01)),
        (
            9,
            "stream/1/chunk/reason/failure/message",
            json!(r#"500: {"code":"1302"}"#),
        ),
        (
            9,
            "stream/1/chunk/reason/failure/message",
            json!(r#"429: {"code":"other"}"#),
        ),
        (10, "failure/code", json!("TIMEOUT")),
        (11, "retryId", json!("wrong")),
    ] {
        let mut frames = base.clone();
        let (path, key) = field.rsplit_once('/').unwrap_or(("", field));
        let data = &mut frames[n]["params"]["event"]["data"];
        let parent = if path.is_empty() {
            data
        } else {
            data.pointer_mut(&format!("/{path}")).unwrap()
        };
        parent[key] = value;
        let observed = dsh_finish(&mut worker, frames);
        let error: Error = serde_json::from_str(dsh_failure(&observed)).unwrap();
        assert_eq!(
            error.execution_failure.unwrap().effect,
            ExecutionFailureEffect::Unknown,
            "{field}"
        );
    }
    for kind in [
        "tool/call",
        "tool/result",
        "assistant/message",
        "unexpected",
    ] {
        let mut frames = base.clone();
        frames[6]["params"]["event"]["type"] = json!(kind);
        let observed = dsh_finish(&mut worker, frames);
        let error: Error = serde_json::from_str(dsh_failure(&observed)).unwrap();
        assert_eq!(
            error.execution_failure.unwrap().effect,
            ExecutionFailureEffect::Unknown
        );
        if kind.starts_with("tool/") {
            assert!(observed.iter().any(|o| matches!(
                o,
                Obs::Message {
                    kind: ConversationEventKind::Tool,
                    ..
                }
            )));
        }
    }
    let mut frames = base.clone();
    frames.insert(
        10,
        json!({"id":17,"method":"devdesk/tool/call","params":{
        "sessionId":"s","callId":"call","tool":"test","arguments":{}}}),
    );
    let observed = dsh_finish(&mut worker, frames);
    assert!(observed.iter().any(|o| matches!(o, Obs::ToolCall { .. })));
    let error: Error = serde_json::from_str(dsh_failure(&observed)).unwrap();
    assert_eq!(
        error.execution_failure.unwrap().effect,
        ExecutionFailureEffect::Unknown
    );
}

#[test]
fn a_silent_model_stream_is_stalled_only_when_nobody_is_deciding_and_the_budget_is_longer() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let silent = now - super::STALL_LIMIT - Duration::from_secs(1);
    let hour = Duration::from_secs(3600);
    assert!(super::stalled(now, silent, hour, false));
    assert!(!super::stalled(
        now,
        now - Duration::from_secs(60),
        hour,
        false
    ));
    // A pending human decision is not a stall.
    assert!(!super::stalled(now, silent, hour, true));
    // A shorter budget ends the turn first; the timeout reports it.
    assert!(!super::stalled(
        now,
        silent,
        Duration::from_secs(900),
        false
    ));
}
