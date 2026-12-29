use super::*;
use std::time::Instant;

const MODEL: &str = "claude-opus-5-6";

fn recorded(turn: &str) -> Vec<Value> {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/protocols/claude-turns.json"
    ))
    .unwrap();
    fixture[turn].as_array().unwrap().clone()
}

fn permissions(approval: ApprovalPolicy) -> ExecutionPermissions {
    let policy = || ResolvedPermission {
        reference: PermissionRef {
            revision_id: "fixture".into(),
        },
        policy: PermissionPolicy {
            filesystem: FilesystemPermission::FullAccess,
            network: NetworkPermission::Enabled,
            tools: ToolPermission::AllAvailable,
        },
        sources: vec![],
    };
    factory_bundle::initialize().unwrap();
    permissions::compile_resolved_permissions(
        HarnessProvider::ClaudeCode,
        ExecutionScope {
            work_type: WorkType::Workflow,
            writable_paths: vec![".".into()],
            read_only_paths: vec![],
        },
        policy(),
        policy(),
        approval,
    )
    .unwrap()
}

/// A worker whose transport echoes what the Host writes, with the recorded turn's input armed.
fn worker(frames: &[Value], native: &[&str]) -> (Worker, Activity) {
    let tool = json!({"name":"lookup.code","description":"Returns the code of a key",
        "inputSchema":{"type":"object"}});
    let definitions = if native.contains(&"Bash") {
        vec![tool]
    } else {
        vec![]
    };
    let mut claude = Claude::new(definitions, native, MODEL).unwrap();
    claude.begin("session", "input".into());
    claude.input = frames
        .iter()
        .find(|frame| frame["isReplay"] == true)
        .and_then(|frame| frame["uuid"].as_str())
        .unwrap()
        .to_owned();
    let mut command = std::process::Command::new("/bin/cat");
    command.arg("-u");
    let worker = Worker {
        acp: None,
        claude: Some(claude),
        workspace_dir: PathBuf::from("/work"),
        permissions: Some(permissions(ApprovalPolicy::OnRequest)),
        wire: JsonlProcess::spawn(command).unwrap(),
        provider: HarnessProvider::ClaudeCode,
        session: "session".into(),
        operation: id(),
        container: "fixture".into(),
        image: "fixture".into(),
        log: PathBuf::new(),
        activity: None,
        requests: HashMap::new(),
    };
    let limits = provider_limit::ProviderWatch::default();
    (
        worker,
        Activity::begin("turn".into(), Duration::from_secs(900), limits),
    )
}

const ALL: &[&str] = &["Read", "Glob", "Grep", "Edit", "Write", "Bash", "WebSearch"];

/// The recorded server name of the platform tool is `lookup_code`; the frozen one has a dot.
fn tools_turn() -> (Worker, Activity, Vec<Obs>) {
    let frames = recorded("tools");
    let (mut worker, mut activity) = worker(&frames, ALL);
    let output = project(&mut worker, &mut activity, frames).unwrap();
    (worker, activity, output)
}

/// What the Host has written, after the transport echoed `count` frames.
fn written(worker: &mut Worker, count: usize) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut found = Vec::new();
    while found.len() < count {
        assert!(Instant::now() < deadline, "only {found:?}");
        found.extend(worker.wire.drain().unwrap());
        std::thread::sleep(Duration::from_millis(5));
    }
    found
}

fn messages(output: &[Obs], wanted: ConversationEventKind) -> Vec<(&str, &MessageMode, &str)> {
    output
        .iter()
        .filter_map(|observation| match observation {
            Obs::Message {
                kind,
                mode,
                item,
                content,
                ..
            } if *kind == wanted => Some((item.as_str(), mode, content.as_str())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_recorded_turn_keeps_its_order_text_tools_and_usage() {
    let (_, activity, output) = tools_turn();
    assert!(matches!(output[0], Obs::Admitted { .. }));
    assert!(matches!(output[1], Obs::Consumed { .. }));
    assert!(matches!(
        output.last(),
        Some(Obs::Terminal {
            outcome: ProviderTerminal::Completed,
            quiescent: true,
            ..
        })
    ));
    assert!(activity.done);

    let text = messages(&output, ConversationEventKind::Assistant);
    let (item, _, last) = text.last().unwrap();
    assert!(
        last.contains("CODE-7731") && last.contains("ORCHID"),
        "{last}"
    );
    let streamed: String = text
        .iter()
        .filter(|(of, mode, _)| of == item && **mode == MessageMode::Delta)
        .map(|(_, _, content)| *content)
        .collect();
    assert_eq!(
        &streamed, last,
        "the deltas and the final text are one message"
    );
    let thinking = messages(&output, ConversationEventKind::Reasoning);
    assert!(
        thinking
            .iter()
            .any(|(_, mode, _)| **mode == MessageMode::Full)
    );
    assert!(
        text.iter()
            .all(|(_, _, content)| !content.contains("Step 3: write code"))
    );

    // Five calls, each counted once, although `assistant` repeats per block with zeros.
    let usage: Vec<ModelUsage> = messages(&output, ConversationEventKind::Usage)
        .iter()
        .map(|(item, _, content)| {
            assert!(item.starts_with("claude:usage:"));
            serde_json::from_str::<Option<ModelUsage>>(content)
                .unwrap()
                .unwrap()
        })
        .collect();
    assert_eq!(usage.len(), 5);
    let result = recorded("tools").pop().unwrap();
    let sum = |of: fn(&TokenCounts) -> u64| usage.iter().map(|u| of(&u.last)).sum::<u64>();
    assert_eq!(
        sum(|t| t.input_tokens - t.cached_input_tokens),
        result["usage"]["input_tokens"]
    );
    assert_eq!(
        sum(|t| t.cached_input_tokens),
        result["usage"]["cache_read_input_tokens"]
    );
    assert_eq!(sum(|t| t.output_tokens), result["usage"]["output_tokens"]);

    let events: Vec<Value> = messages(&output, ConversationEventKind::Tool)
        .iter()
        .map(|(_, _, content)| serde_json::from_str(content).unwrap())
        .collect();
    let named = |kind: &str| -> Vec<&str> {
        events
            .iter()
            .filter(|event| event["type"] == kind)
            .map(|event| event["toolName"].as_str().unwrap())
            .collect()
    };
    assert_eq!(
        named("tool_execution_start"),
        ["lookup.code", "Read", "Write", "Bash"]
    );
    assert_eq!(named("tool_execution_end"), named("tool_execution_start"));
}

#[test]
fn a_platform_call_is_answered_on_its_own_request() {
    let (mut worker, _, output) = tools_turn();
    // The handshake of the Host's MCP server is served by the driver.
    let handshake = written(&mut worker, 3);
    assert_eq!(
        handshake[2]["response"]["response"]["mcp_response"]["result"]["tools"][0]["name"],
        "lookup_code"
    );
    let calls: Vec<_> = output
        .iter()
        .filter_map(|observation| match observation {
            Obs::ToolCall {
                request,
                tool,
                call,
                arguments,
                ..
            } => Some((request, tool, call, arguments)),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 1);
    let (request, tool, call, arguments) = calls[0];
    assert_eq!(
        (tool.as_str(), arguments),
        ("lookup.code", &json!({"key":"k1"}))
    );
    assert!(call.starts_with("call_"));
    let receipt = ToolReceipt {
        invocation_id: "i".into(),
        success: true,
        content: vec![json!({"type":"text","text":"CODE-7731"})],
        structured_content: None,
        remote_effect: "not_applied".into(),
        error: None,
        origin: Origin::External,
    };
    for _ in 0..2 {
        // The second answer is a replay and must not reach the CLI again.
        claude_tools::answer_tool(&mut worker, request, &receipt).unwrap();
    }
    worker.wire.send(&json!({"type":"end"})).unwrap();
    let frames = written(&mut worker, 2);
    assert_eq!(frames.len(), 2);
    let response = &frames[0]["response"];
    assert_eq!(response["request_id"], request["id"]);
    assert_eq!(response["response"]["mcp_response"]["id"], 2);
    assert_eq!(
        response["response"]["mcp_response"]["result"]["content"][0]["text"],
        "CODE-7731"
    );
}

#[test]
fn approvals_reach_a_person_only_when_the_permission_asks() {
    let (mut worker, _, output) = tools_turn();
    written(&mut worker, 3);
    let asked: Vec<_> = output
        .iter()
        .filter_map(|observation| match observation {
            Obs::Interaction { request, tool, .. } => Some((request, tool.as_deref().unwrap())),
            _ => None,
        })
        .collect();
    assert_eq!(
        asked.iter().map(|(_, tool)| *tool).collect::<Vec<_>>(),
        ["Write", "Bash"]
    );
    for ((request, _), outcome) in asked
        .iter()
        .zip([ApprovalDecision::AllowedOnce, ApprovalDecision::Rejected])
    {
        let interaction: PendingInteraction = serde_json::from_value(json!({
            "id":"i","project_id":"p","session_id":"session","turn_id":"turn","kind":"tool_approval",
            "external_request":request,"questions":[],"reason":"r","status":"answered","revision":1,
            "answer":{"kind":"tool_approval","outcome":outcome}
        }))
        .unwrap();
        claude_tools::answer(&mut worker, &interaction).unwrap();
    }
    let frames = written(&mut worker, 2);
    let reply = |index: usize| &frames[index]["response"]["response"];
    assert_eq!(reply(0)["behavior"], "allow");
    assert_eq!(reply(0)["updatedInput"]["file_path"], "/work/code.txt");
    assert_eq!(reply(1)["behavior"], "deny");

    let frames = recorded("tools");
    let (mut never, mut activity) = self::worker(&frames, ALL);
    never.permissions = Some(permissions(ApprovalPolicy::Never));
    let output = project(&mut never, &mut activity, frames).unwrap();
    assert!(!output.iter().any(|o| matches!(o, Obs::Interaction { .. })));
    let denied = written(&mut never, 5);
    assert_eq!(denied[3]["response"]["response"]["behavior"], "deny");
}

#[test]
fn an_interrupted_turn_is_cancelled_and_its_broken_call_is_unmetered() {
    let frames = recorded("interrupted");
    let (mut worker, mut activity) = worker(&frames, ALL);
    let output = project(&mut worker, &mut activity, frames).unwrap();
    assert!(matches!(
        output.last(),
        Some(Obs::Terminal {
            outcome: ProviderTerminal::Cancelled,
            ..
        })
    ));
    assert_eq!(messages(&output, ConversationEventKind::Usage).len(), 1);
}

#[test]
fn a_missing_login_is_a_typed_refusal_although_the_result_says_success() {
    let frames = recorded("unauthenticated");
    let (mut worker, mut activity) = worker(&frames, &["Read", "Glob", "Grep", "WebSearch"]);
    // The recording had a platform tool the roster of this worker does not know.
    let frames = frames
        .into_iter()
        .map(|mut frame| {
            if let Some(tools) = frame["tools"].as_array_mut() {
                tools.retain(|tool| !tool.as_str().unwrap().starts_with("mcp__"));
            }
            frame
        })
        .collect();
    let output = project(&mut worker, &mut activity, frames).unwrap();
    let status = messages(&output, ConversationEventKind::Status);
    let error: Value = serde_json::from_str(status[0].2).unwrap();
    assert!(
        error["message"].as_str().unwrap().contains("重新登录"),
        "{error}"
    );
    assert!(messages(&output, ConversationEventKind::Assistant).is_empty());
    assert!(matches!(
        output.last(),
        Some(Obs::Terminal {
            outcome: ProviderTerminal::Failed,
            ..
        })
    ));
}

#[test]
fn an_exhausted_window_is_a_quota_with_its_reset_time() {
    let mut frames = recorded("unauthenticated");
    let (mut worker, mut activity) = worker(&frames, &["Read", "Glob", "Grep", "WebSearch"]);
    frames.retain(|frame| frame["subtype"] != "init");
    let resets = 4_101_536_126_u64;
    for frame in &mut frames {
        match frame["type"].as_str() {
            Some("assistant") => {
                frame["error"] = json!("rate_limit");
                frame["message"]["content"][0]["text"] =
                    json!("You've hit your limit · resets 3pm");
            }
            Some("result") => {
                frame["api_error_status"] = json!(429);
                frame["result"] = json!("You've hit your limit · resets 3pm");
            }
            _ => {}
        }
    }
    let position = frames
        .iter()
        .position(|f| f["type"] == "assistant")
        .unwrap();
    frames.insert(
        position,
        json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected",
            "resetsAt":resets,"rateLimitType":"five_hour"}}),
    );
    let output = project(&mut worker, &mut activity, frames).unwrap();
    let status = messages(&output, ConversationEventKind::Status);
    let error: Error = serde_json::from_str(status[0].2).unwrap();
    let limit = error.provider_limit.clone().unwrap();
    assert_eq!(limit.kind, ProviderLimitKind::Quota);
    assert_eq!(limit.resets_at, Some(resets * 1000));
    assert_eq!(limit.effect, ProviderLimitEffect::None);
}

#[test]
fn another_model_or_an_unexpected_tool_stops_the_turn() {
    let run = |change: &dyn Fn(&mut Value)| {
        let mut frames = recorded("tools");
        let (mut worker, mut activity) = worker(&frames, ALL);
        frames.iter_mut().for_each(change);
        project(&mut worker, &mut activity, frames)
            .unwrap_err()
            .code
    };
    assert_eq!(
        run(&|f| if f["subtype"] == "init" {
            f["model"] = json!("claude-other")
        }),
        "model_mismatch"
    );
    assert_eq!(
        run(&|f| if f["event"]["type"] == "message_start" {
            f["event"]["message"]["model"] = json!("claude-other")
        }),
        "model_mismatch"
    );
    assert_eq!(
        run(&|f| if f["subtype"] == "init" {
            f["tools"].as_array_mut().unwrap().push(json!("Agent"))
        }),
        "policy_not_enforced"
    );
    assert_eq!(
        run(&|f| if f["subtype"] == "init" {
            f["tools"]
                .as_array_mut()
                .unwrap()
                .retain(|t| t != "mcp__devdesk__lookup_code")
        }),
        "policy_not_enforced"
    );
}

#[test]
fn a_call_after_the_turn_is_refused_without_an_effect() {
    let (mut worker, mut activity, _) = tools_turn();
    written(&mut worker, 3);
    let call = recorded("tools")
        .into_iter()
        .find(|frame| frame["request"]["message"]["method"] == "tools/call")
        .unwrap();
    assert!(
        project(&mut worker, &mut activity, vec![call.clone()])
            .unwrap()
            .is_empty()
    );
    idle(&mut worker, &[call]).unwrap();
    for frame in written(&mut worker, 2) {
        let result = &frame["response"]["response"]["mcp_response"]["result"];
        assert_eq!(result["isError"], true);
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("tool_not_authorized")
        );
    }
}

#[test]
fn the_launch_offers_only_the_granted_tools_and_no_local_settings() {
    let launch = |resume| Launch {
        model: MODEL,
        effort: Some("high"),
        session: "s",
        resume,
    };
    let args = command(&launch(false), &["Read", "Glob"]).unwrap();
    let value = |name: &str| {
        let at = args.iter().position(|arg| arg == name).unwrap();
        args[at + 1].as_str()
    };
    assert_eq!(value("--tools"), "Read,Glob");
    assert_eq!(value("--model"), MODEL);
    assert_eq!(value("--effort"), "high");
    assert_eq!(value("--setting-sources"), "");
    assert_eq!(value("--session-id"), "s");
    assert!(args.contains(&"--strict-mcp-config".to_owned()));
    let settings: Value = serde_json::from_str(value("--settings")).unwrap();
    assert_eq!(settings["hooks"]["PreToolUse"][0]["matcher"], "*");
    assert!(
        args.len() <= 128,
        "the container accepts at most 128 arguments"
    );
    assert!(
        command(&launch(true), &[])
            .unwrap()
            .contains(&"--resume".to_owned())
    );
}
