//! ACP v1 client. A native process and its bridge serve exactly one DevDesk Turn.
use super::*;
use std::time::{Duration, Instant};

const STARTUP: Duration = Duration::from_secs(90);

pub(super) struct Acp {
    pub bridge: bridge::Bridge,
    pub config: PathBuf,
    pub state: PathBuf,
    assistant: String,
    reasoning: String,
    pub journal: Option<acp_usage::ZcodeJournal>,
    allow_once: HashMap<String, String>,
}

impl Acp {
    pub(super) fn new(bridge: bridge::Bridge, config: PathBuf, state: PathBuf) -> Self {
        Self {
            bridge,
            config,
            state,
            assistant: String::new(),
            reasoning: String::new(),
            journal: None,
            allow_once: HashMap::new(),
        }
    }
}

impl Drop for Acp {
    fn drop(&mut self) {
        self.bridge.revoke();
        let _ = fs::remove_dir_all(&self.config);
    }
}

pub(crate) fn handshake(wire: &mut JsonlProcess) -> Result<Value> {
    wire.rpc2();
    let response = wire.request_at_startup(
        "initialize",
        json!({"protocolVersion":1,"clientCapabilities":{},
            "clientInfo":{"name":"devdesk","version":env!("CARGO_PKG_VERSION")}}),
        STARTUP,
    )?;
    require(response["protocolVersion"] == 1, "ACP 版本不兼容")?;
    Ok(response["agentCapabilities"].clone())
}

pub(super) fn attach(
    wire: &mut JsonlProcess,
    external: Option<&str>,
    servers: Vec<Value>,
    model: &str,
) -> Result<String> {
    let capabilities = handshake(wire)?;
    require(
        servers.is_empty() || capabilities["mcpCapabilities"]["http"] == true,
        "ACP 未声明 HTTP MCP 支持",
    )?;
    let mut params = json!({"cwd":"/work","mcpServers":servers});
    let method = if let Some(session) = external {
        params["sessionId"] = json!(session);
        if capabilities["sessionCapabilities"].get("resume").is_some() {
            "session/resume"
        } else if capabilities["loadSession"] == true {
            "session/load"
        } else {
            return Err(err("provider_protocol", "ACP 不支持恢复已登记会话"));
        }
    } else {
        "session/new"
    };
    // CatalogNotReady acknowledges that OpenCode has not applied the
    // session request. A bounded retry is safe before admitting any Turn.
    let deadline = Instant::now() + STARTUP;
    let mut delay = Duration::from_millis(250);
    let mut retries = 0;
    let response = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match wire.request_at_startup(method, params.clone(), remaining) {
            Err(error) if error.code == "provider_catalog_not_ready" => {
                if retries == 8 || deadline.saturating_duration_since(Instant::now()) <= delay {
                    return Err(error.technical_not_applied());
                }
                std::thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_secs(3));
                retries += 1;
            }
            outcome => break outcome?,
        }
    };
    let session = match external {
        Some(expected) => {
            require(
                response
                    .get("sessionId")
                    .is_none_or(|reported| reported == expected),
                "ACP 恢复返回了其他会话",
            )?;
            expected.to_owned()
        }
        None => string(&response, "sessionId")?,
    };
    let current = response["configOptions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|option| option["category"] == "model" || option["id"] == "model")
        .and_then(|option| option["currentValue"].as_str())
        .or_else(|| response["models"]["currentModelId"].as_str());
    require(current == Some(model), "ACP 会话未使用冻结模型")?;
    Ok(session)
}

fn observe_admission(activity: &mut Activity, output: &mut Vec<Obs>) {
    if activity.external.is_none() {
        activity.external = Some(activity.turn.clone());
        activity.consumed = true;
        output.push(Obs::Admitted {
            turn: activity.turn.clone(),
            message: None,
            external_turn: activity.external.clone(),
        });
        output.push(Obs::Consumed {
            turn: activity.turn.clone(),
            message: None,
        });
    }
}

fn assistant(activity: &Activity, mode: MessageMode, text: String) -> Obs {
    let item = format!(
        "{}:acp-assistant:{}",
        activity.turn, activity.assistant_item
    );
    Obs::Message {
        turn: activity.turn.clone(),
        key: format!("{item}:{}:{mode:?}", activity.serial),
        content: text,
        kind: ConversationEventKind::Assistant,
        mode,
        item,
    }
}

fn reasoning(activity: &Activity, mode: MessageMode, text: String) -> Obs {
    let item = format!(
        "{}:acp-assistant:{}",
        activity.turn, activity.assistant_item
    );
    Obs::Message {
        turn: activity.turn.clone(),
        key: format!("{item}:thinking:{}:{mode:?}", activity.serial),
        content: text,
        kind: ConversationEventKind::Reasoning,
        mode,
        item,
    }
}

fn flush(acp: &mut Acp, activity: &mut Activity, output: &mut Vec<Obs>) {
    let had_reasoning = !acp.reasoning.is_empty();
    let had_assistant = !acp.assistant.is_empty();
    if had_reasoning {
        output.push(reasoning(
            activity,
            MessageMode::Full,
            std::mem::take(&mut acp.reasoning),
        ));
    }
    if had_assistant {
        output.push(assistant(
            activity,
            MessageMode::Full,
            std::mem::take(&mut acp.assistant),
        ));
    }
    if had_reasoning || had_assistant {
        activity.assistant_item += 1;
    }
}

pub(super) fn project(
    worker: &mut Worker,
    activity: &mut Activity,
    frames: Vec<Value>,
) -> Result<Vec<Obs>> {
    let mut output = Vec::new();
    if activity.done {
        return Ok(output);
    }
    let acp = worker.acp.as_mut().expect("ACP worker");
    let mut terminal = None;
    let mut refused = None;
    let mut samples = vec![];
    for frame in frames {
        activity.serial += 1;
        if frame["jsonrpc"] != "2.0" {
            return Err(err("provider_protocol", "ACP 帧缺少 JSON-RPC 版本"));
        }
        if frame.get("method").is_none() {
            if terminal.is_none() && frame["id"] == activity.request {
                let reason = frame["result"]["stopReason"].as_str();
                if let Some(error) = frame.get("error")
                    && activity.external.is_none()
                {
                    acp.bridge.revoke();
                    return Err(prompt_rejection(error, &worker.log, &activity.limits));
                }
                let (outcome, reason) = stop_reason(reason, frame.get("error"), &worker.log)?;
                samples = match worker.provider {
                    HarnessProvider::Opencode => acp_usage::opencode(&frame["result"]["usage"])
                        .map(|sample| {
                            // The ACP prompt response meters the whole turn. The JSON-RPC
                            // id is local to one worker, so a replay must key on the turn.
                            let item =
                                format!("opencode:usage:{}", configuration_hash(&activity.turn));
                            (item, sample)
                        })
                        .into_iter()
                        .collect(),
                    HarnessProvider::Zcode => acp
                        .journal
                        .take()
                        .and_then(|j| j.samples(&worker.session))
                        .unwrap_or_default(),
                    _ => vec![],
                };
                refused = frame.get("error").cloned();
                terminal = Some((outcome, reason));
            }
            continue;
        }
        let params = &frame["params"];
        let session_matches = params["sessionId"] == worker.session;
        match frame["method"].as_str().unwrap_or_default() {
            "session/update" if session_matches => {
                let update = &params["update"];
                match update["sessionUpdate"].as_str() {
                    Some("agent_thought_chunk") => {
                        let Some(text) =
                            update["content"]["text"].as_str().filter(|s| !s.is_empty())
                        else {
                            continue;
                        };
                        observe_admission(activity, &mut output);
                        acp.reasoning.push_str(text);
                        output.push(reasoning(activity, MessageMode::Delta, text.into()));
                    }
                    Some("agent_message_chunk") => {
                        let Some(text) = update["content"]["text"].as_str() else {
                            continue;
                        };
                        observe_admission(activity, &mut output);
                        acp.assistant.push_str(text);
                        output.push(assistant(activity, MessageMode::Delta, text.into()));
                    }
                    Some("tool_call" | "tool_call_update") => {
                        let call = string(update, "toolCallId")?;
                        observe_admission(activity, &mut output);
                        flush(acp, activity, &mut output);
                        output.push(Obs::Message {
                            turn: activity.turn.clone(),
                            key: format!("{}:acp-tool:{}", activity.turn, activity.serial),
                            item: call,
                            content: update.to_string(),
                            mode: MessageMode::Full,
                            kind: ConversationEventKind::Tool,
                        });
                    }
                    _ => {}
                }
            }
            "session/request_permission" if session_matches => {
                let request_id = &frame["id"];
                if !request_id.is_string() && !request_id.is_i64() {
                    continue;
                }
                observe_admission(activity, &mut output);
                let once = allow_once(params);
                if let Some(once) = once
                    && worker
                        .permissions
                        .as_ref()
                        .is_some_and(|p| p.approval == ApprovalPolicy::OnRequest)
                {
                    let key = format!("acp:{request_id}");
                    if worker.requests.contains_key(&key) {
                        continue;
                    }
                    require(worker.requests.len() < 256, "ACP 权限请求超出观察预算")?;
                    worker.requests.insert(
                        key.clone(),
                        Request {
                            id: request_id.clone(),
                            method: "session/request_permission".into(),
                            context_digest: None,
                            answered: false,
                        },
                    );
                    acp.allow_once.insert(key.clone(), once.into());
                    output.push(Obs::Interaction {
                        turn: activity.turn.clone(),
                        request: key,
                        kind: InteractionKind::ToolApproval,
                        questions: vec![],
                        tool: params["toolCall"]["title"].as_str().map(str::to_owned),
                        reason: "ACP runtime requests a one-time tool approval".into(),
                    });
                } else {
                    let answer = worker
                        .permissions
                        .as_ref()
                        .and_then(|p| frozen_grant(worker.provider, p, params))
                        .map_or_else(cancelled, selected);
                    worker.wire.respond(request_id, answer)?;
                }
            }
            "elicitation/create" if frame.get("id").is_some() => {
                worker
                    .wire
                    .respond(&frame["id"], json!({"action":"cancel"}))?;
            }
            _ if frame.get("id").is_some() => {
                worker.wire.respond_error(
                    &frame["id"],
                    -32601,
                    "Unsupported or out-of-scope ACP client request",
                )?;
            }
            _ => {}
        }
    }
    if let Some((outcome, reason)) = terminal {
        acp.bridge.revoke();
        observe_admission(activity, &mut output);
        flush(acp, activity, &mut output);
        for (item, sample) in samples {
            output.push(Obs::Message {
                turn: activity.turn.clone(),
                key: format!("{}:{item}", activity.turn),
                content: serde_json::to_string(&sample).map_err(storage)?,
                kind: ConversationEventKind::Usage,
                mode: MessageMode::Full,
                item,
            });
        }
        activity.done = true;
        activity.limits.observe(&output);
        if let Some(error) = &refused
            && let Some(limit) = acp_limit(
                error,
                &worker.log,
                &activity.limits,
                activity.limits.effect(),
            )
        {
            let message = provider_limit::explain(&limit, &combined_acp_detail(error, &worker.log));
            output.push(provider_limit::refusal(
                &activity.turn,
                &limit.error(message),
            )?);
        }
        output.push(Obs::Terminal {
            turn: activity.turn.clone(),
            outcome,
            reason,
            quiescent: true,
        });
        return Ok(output);
    }
    for call in acp.bridge.drain(&activity.turn)? {
        observe_admission(activity, &mut output);
        flush(acp, activity, &mut output);
        output.push(Obs::ToolCall {
            turn:call.turn, request:json!({"kind":"bridge","operation":worker.operation,"turn":activity.turn,"call_id":call.id}),
            thread:worker.session.clone(), external_turn:activity.turn.clone(), call:call.id,
            tool:call.tool, arguments:call.arguments, workspace_dir:worker.workspace_dir.to_string_lossy().into_owned(),
        });
    }
    Ok(output)
}

fn acp_error_detail(error: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(name) = error["data"]["errorName"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    {
        parts.push(name.to_owned());
    }
    if let Some(kind) = error["data"]["kind"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    {
        parts.push(format!("kind={kind}"));
    }
    if let Some(code) = error["data"]["code"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    {
        parts.push(code.to_owned());
    }
    if let Some(codes) = error["data"]["codes"].as_array() {
        for item in codes.iter().filter_map(Value::as_str).take(4) {
            if !item.trim().is_empty() && !parts.iter().any(|p| p == item) {
                parts.push(item.to_owned());
            }
        }
    }
    if let Some(status) = error["data"]["status"]
        .as_u64()
        .or_else(|| error["data"]["response_status"].as_u64())
        .or_else(|| error["data"]["statusCode"].as_u64())
    {
        parts.push(format!("HTTP {status}"));
    }
    if let Some(code) = error["code"].as_i64()
        && parts.is_empty()
    {
        parts.push(format!("code={code}"));
    }
    if let Some(msg) = error["message"]
        .as_str()
        .or_else(|| error["data"]["message"].as_str())
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && *s != "[redacted]"
                && !s.contains("sk-")
                && !s.to_ascii_lowercase().contains("bearer ")
        })
    {
        let short: String = msg.chars().take(180).collect();
        parts.push(short);
    }
    parts.join(" · ")
}

/// The limit behind an ACP error. The wire may carry only a generic failure while the
/// harness's own log holds the upstream status, so both are evidence.
fn acp_limit(
    error: &Value,
    worker_log: &Path,
    watch: &provider_limit::ProviderWatch,
    effect: ProviderLimitEffect,
) -> Option<ProviderLimit> {
    let said = error["message"]
        .as_str()
        .or_else(|| error["data"]["message"].as_str())
        .unwrap_or_default();
    let logged = mcode_observability_failure_detail(worker_log).unwrap_or_default();
    let text = format!("{} {said} {logged}", acp_error_detail(error));
    watch.limit(&json!({"data":error["data"]}), &text, effect)
}

fn mcode_observability_failure_detail(worker_log: &Path) -> Option<String> {
    let session_dir = worker_log.parent()?.parent()?;
    let log_dir = session_dir.join("state/mcode/v2/observability/logs");
    let mut files: Vec<_> = fs::read_dir(&log_dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name.starts_with("runtime-") && name.ends_with(".log"))
        })
        .collect();
    files.sort();
    let latest = files.last()?;
    let content = fs::read_to_string(latest).ok()?;
    for line in content.lines().rev() {
        let Some((_, rest)) = line.split_once("llm_request_failed ") else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(rest.trim()) else {
            continue;
        };
        let mut parts = Vec::new();
        if let Some(model) = value["model"].as_str().filter(|s| !s.trim().is_empty()) {
            parts.push(model.to_owned());
        }
        if let Some(status) = value["response_status"]
            .as_u64()
            .or_else(|| value["status"].as_u64())
        {
            parts.push(format!("HTTP {status}"));
        }
        if let Some(kind) = value["error"]["kind"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
        {
            parts.push(format!("kind={kind}"));
        }
        if let Some(codes) = value["error"]["codes"].as_array() {
            for item in codes.iter().filter_map(Value::as_str).take(4) {
                if !item.trim().is_empty() && !parts.iter().any(|p| p == item) {
                    parts.push(item.to_owned());
                }
            }
        }
        if !parts.is_empty() {
            return Some(parts.join(" · "));
        }
    }
    None
}

fn worker_stderr_tail(worker_log: &Path) -> Option<String> {
    if worker_log.as_os_str().is_empty() {
        return None;
    }
    let content = fs::read_to_string(worker_log).ok()?;
    let line = content.lines().rev().map(str::trim).find(|s| {
        !s.is_empty()
            && !s.contains("sk-")
            && !s.to_ascii_lowercase().contains("bearer ")
            && !s.contains("API_KEY=")
            && !s.contains("TOKEN=")
    })?;
    Some(line.chars().take(180).collect())
}

fn combined_acp_detail(error: &Value, worker_log: &Path) -> String {
    let mut parts = Vec::new();
    let wire = acp_error_detail(error);
    if !wire.is_empty() {
        parts.push(wire);
    }
    if let Some(obs) = mcode_observability_failure_detail(worker_log)
        && !parts.iter().any(|p| p.contains(&obs))
    {
        parts.push(obs);
    }
    if parts.is_empty()
        && let Some(stderr) = worker_stderr_tail(worker_log)
    {
        parts.push(stderr);
    }
    parts.join(" | ")
}

fn prompt_rejection(
    error: &Value,
    worker_log: &Path,
    watch: &provider_limit::ProviderWatch,
) -> Error {
    let detail = combined_acp_detail(error, worker_log);
    if let Some(limit) = acp_limit(error, worker_log, watch, ProviderLimitEffect::None) {
        let message = provider_limit::explain(&limit, &detail);
        return limit.error(message);
    }
    let message = if detail.is_empty() {
        "ACP 拒绝原轮输入".into()
    } else {
        format!("ACP 拒绝原轮输入（{detail}）")
    };
    err("provider_rejected", message).technical_not_applied()
}

#[test]
fn prompt_rejection_preserves_the_provider_rate_limit() {
    let empty_log = Path::new("");
    let error = prompt_rejection(
        &json!({
            "code": -32603,
            "message": "[redacted]",
            "data": {"errorName":"provider.rate-limit","service":"session"}
        }),
        empty_log,
        &Default::default(),
    );
    assert_eq!(error.code, "rate_limited");
    assert_eq!(
        error.execution_failure.unwrap().effect,
        ExecutionFailureEffect::NotApplied
    );
    let usage_limit = prompt_rejection(
        &json!({
            "code": -32603,
            "message": "USAGE_LIMIT_EXCEEDED: plan quota reached",
            "data": {"kind":"usage_limit","status":429,"codes":["USAGE_LIMIT_EXCEEDED"]}
        }),
        empty_log,
        &Default::default(),
    );
    assert_eq!(usage_limit.code, "rate_limited");
    assert!(usage_limit.message.contains("USAGE_LIMIT_EXCEEDED"));
    let rejected = prompt_rejection(
        &json!({"code":-32603,"message":"invalid tool schema"}),
        empty_log,
        &Default::default(),
    );
    assert_eq!(rejected.code, "provider_rejected");
    assert!(rejected.message.contains("invalid tool schema"));

    // Even when ACP wire only carries a generic error, mcode observability log supplies the real upstream cause.
    let dir = tempfile::tempdir().unwrap();
    let coord = dir.path().join("coordinator");
    let logs = dir.path().join("state/mcode/v2/observability/logs");
    fs::create_dir_all(&coord).unwrap();
    fs::create_dir_all(&logs).unwrap();
    fs::write(
        logs.join("runtime-2026120404.log"),
        r#"[04:27:51.219] WARN: [] llm_request_failed {"model":"MiniMax-M3","response_status":429,"error":{"kind":"usage_limit","codes":["USAGE_LIMIT_EXCEEDED","byok_upstream"]}}"#,
    )
    .unwrap();
    let from_obs = prompt_rejection(
        &json!({"code":-32603,"message":"Internal error"}),
        &coord.join("op.stderr.log"),
        &Default::default(),
    );
    assert_eq!(from_obs.code, "rate_limited");
    assert!(
        from_obs.message.contains("MiniMax-M3")
            && from_obs.message.contains("HTTP 429")
            && from_obs.message.contains("USAGE_LIMIT_EXCEEDED"),
        "{}",
        from_obs.message
    );
}

fn stop_reason(
    reason: Option<&str>,
    error: Option<&Value>,
    worker_log: &Path,
) -> Result<(ProviderTerminal, String)> {
    match reason {
        Some("end_turn") => Ok((ProviderTerminal::Completed, "acp_end_turn".into())),
        Some("cancelled") => Ok((ProviderTerminal::Cancelled, "acp_cancelled".into())),
        Some("max_tokens") => Ok((ProviderTerminal::Failed, "acp_max_tokens".into())),
        Some("max_turn_requests") => Ok((ProviderTerminal::Failed, "acp_max_turn_requests".into())),
        Some("refusal") => Ok((ProviderTerminal::Failed, "acp_refusal".into())),
        None if error.is_some() => {
            let detail = combined_acp_detail(error.unwrap(), worker_log);
            let reason = if detail.is_empty() {
                "acp_provider_failure".into()
            } else {
                format!("acp_provider_failure: {detail}")
            };
            Ok((ProviderTerminal::Failed, reason))
        }
        _ => Err(err(
            "needs_reconciliation",
            "ACP 终态不属于已核验的 stopReason",
        )),
    }
}

fn cancelled() -> Value {
    json!({"outcome":{"outcome":"cancelled"}})
}

fn selected(option: &str) -> Value {
    json!({"outcome":{"outcome":"selected","optionId":option}})
}

/// MCode asks about commands it does not know, whatever DevDesk froze. With nobody to
/// ask, the frozen permission is the answer: a session that may use the shell may run
/// them. One time only, so the CLI keeps no rule of its own.
pub(super) fn frozen_grant<'a>(
    provider: HarnessProvider,
    permissions: &ExecutionPermissions,
    params: &'a Value,
) -> Option<&'a str> {
    (permissions.approval == ApprovalPolicy::Never
        && params["toolCall"]["kind"] == "execute"
        && tool_visibility::derive(provider, permissions).allows_shell())
    .then(|| allow_once(params))
    .flatten()
}

fn allow_once(params: &Value) -> Option<&str> {
    params["options"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|option| option["kind"] == "allow_once")
        .and_then(|option| option["optionId"].as_str())
}

pub(super) fn answer(worker: &mut Worker, interaction: &PendingInteraction) -> Result<()> {
    let request = worker
        .requests
        .get_mut(&interaction.external_request)
        .ok_or_else(|| err("needs_reconciliation", "ACP 交互请求已经失效"))?;
    if request.answered {
        return Ok(());
    }
    let once = worker
        .acp
        .as_ref()
        .and_then(|acp| acp.allow_once.get(&interaction.external_request))
        .ok_or_else(|| err("permission_denied", "ACP 原请求缺少一次性选项"))?;
    let answer = match interaction.answer.as_ref() {
        Some(InteractionAnswer::ToolApproval {
            outcome: ApprovalDecision::AllowedOnce,
        }) => selected(once),
        Some(InteractionAnswer::ToolApproval { .. }) => cancelled(),
        _ => return Err(err("invalid_params", "ACP 等待确切的权限决定")),
    };
    worker.wire.respond(&request.id, answer)?;
    request.answered = true;
    if let Some(activity) = &mut worker.activity {
        activity.deadline = std::time::Instant::now() + activity.budget;
    }
    Ok(())
}
