//! ACP v1 client. A native process and its bridge serve exactly one DevDesk Turn.
use super::*;
use std::time::{Duration, Instant};

const STARTUP: Duration = Duration::from_secs(90);

pub(super) struct Acp {
    pub bridge: bridge::Bridge,
    pub config: PathBuf,
    pub state: PathBuf,
    pub journal: Option<acp_usage::ZcodeJournal>,
    assistant: String,
    reasoning: String,
    last_message_id: Option<String>,
    allow_once: HashMap<String, String>,
}

impl Acp {
    pub(super) fn new(bridge: bridge::Bridge, config: PathBuf, state: PathBuf) -> Self {
        Self {
            bridge,
            config,
            state,
            journal: None,
            assistant: String::new(),
            reasoning: String::new(),
            last_message_id: None,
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
        acp.last_message_id = None;
        activity.assistant_item += 1;
    }
}

/// OpenCode ACP can emit the `end_turn` RPC response without delivering the final
/// `agent_message_chunk`, even though the complete assistant text is already
/// committed in `state/opencode-data/opencode/opencode.db`. Reconcile only the
/// exact missing suffix for the active turn's assistant message.
fn reconcile_opencode_assistant(
    state: &Path,
    session_id: &str,
    message_id: Option<&str>,
    current: &str,
) -> Option<String> {
    use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
    if message_id.is_none() && current.is_empty() {
        return None;
    }
    let db_path = state.join("opencode-data/opencode/opencode.db");
    if !db_path.is_file() {
        return None;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(&db_path, flags).ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(200));
    let target_message_id = match message_id {
        Some(id) => id.to_owned(),
        None => conn
            .query_row(
                "SELECT id FROM session_message WHERE session_id = ?1 AND type = 'assistant' ORDER BY seq DESC, time_updated DESC LIMIT 1",
                params![session_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()??,
    };
    let mut stmt = conn
        .prepare(
            "SELECT data FROM session_part WHERE message_id = ?1 AND session_id = ?2 AND type = 'text' ORDER BY ordinal ASC",
        )
        .ok()?;
    let rows = stmt
        .query_map(params![target_message_id, session_id], |row| {
            row.get::<_, String>(0)
        })
        .ok()?;
    let mut full = String::new();
    for row in rows {
        let raw = row.ok()?;
        let value: Value = serde_json::from_str(&raw).ok()?;
        if let Some(text) = value["text"].as_str() {
            full.push_str(text);
        }
    }
    if full.len() > current.len() && full.starts_with(current) {
        Some(full[current.len()..].to_owned())
    } else {
        None
    }
}

/// ZCode ACP drops the tail of the final `agent_message_chunk` the same way, while its own
/// model I/O log (`state/zcode/.zcode/cli/rollout/model-io-*.jsonl`) holds the complete final
/// text of the last model request. Reconcile only the exact missing suffix, and only when the last
/// request ended without tool calls.
fn reconcile_zcode_assistant(state: &Path, current: &str) -> Option<String> {
    let dir = state.join("zcode/.zcode/cli/rollout");
    let newest = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("model-io-") && name.ends_with(".jsonl")
        })
        .max_by_key(|entry| entry.metadata().and_then(|m| m.modified()).ok())?;
    let raw = std::fs::read_to_string(newest.path()).ok()?;
    let last = raw.lines().rev().find(|line| !line.trim().is_empty())?;
    let value: Value = serde_json::from_str(last).ok()?;
    let response = &value["response"];
    if !response["toolCalls"]
        .as_array()
        .is_none_or(|calls| calls.is_empty())
    {
        return None;
    }
    let full = response["text"].as_str()?;
    if full.len() > current.len() && full.starts_with(current) {
        Some(full[current.len()..].to_owned())
    } else {
        None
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
                        if let Some(id) = update["messageId"].as_str().filter(|s| !s.is_empty()) {
                            acp.last_message_id = Some(id.to_owned());
                        }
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
                let once = params["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|option| option["kind"] == "allow_once")
                    .and_then(|option| option["optionId"].as_str());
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
                    worker.wire.respond(request_id, cancelled())?;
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
        if worker.provider == HarnessProvider::Opencode
            && outcome == ProviderTerminal::Completed
            && let Some(tail) = reconcile_opencode_assistant(
                &acp.state,
                &worker.session,
                acp.last_message_id.as_deref(),
                &acp.assistant,
            )
        {
            acp.assistant.push_str(&tail);
            activity.serial += 1;
            output.push(assistant(activity, MessageMode::Delta, tail));
        }
        if worker.provider == HarnessProvider::Zcode
            && outcome == ProviderTerminal::Completed
            && let Some(tail) = reconcile_zcode_assistant(&acp.state, &acp.assistant)
        {
            acp.assistant.push_str(&tail);
            activity.serial += 1;
            output.push(assistant(activity, MessageMode::Delta, tail));
        }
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

#[test]
fn reconcile_opencode_assistant_recovers_dropped_tail() {
    let dir = tempfile::tempdir().unwrap();
    let db_dir = dir.path().join("opencode-data/opencode");
    fs::create_dir_all(&db_dir).unwrap();
    let db_path = db_dir.join("opencode.db");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute_batch(
        "CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, seq INTEGER, time_created INTEGER, time_updated INTEGER, data TEXT);
         CREATE TABLE session_part (message_id TEXT, session_id TEXT, ordinal INTEGER, type TEXT, call_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT);",
    )
    .unwrap();
    let full_json = r#"{"status":"completed","summary":"verified","outputs":{"result":"ok"}}"#;
    let truncated = &full_json[..full_json.len() - 19];
    conn.execute(
        "INSERT INTO session_message VALUES ('msg_1', 'ses_1', 'assistant', 2, 100, 200, '{}')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_part VALUES ('msg_1', 'ses_1', 0, 'text', NULL, 100, 200, ?1)",
        rusqlite::params![json!({"type": "text", "text": full_json}).to_string()],
    )
    .unwrap();

    let tail = reconcile_opencode_assistant(dir.path(), "ses_1", Some("msg_1"), truncated).unwrap();
    assert_eq!(format!("{truncated}{tail}"), full_json);
    assert_eq!(
        reconcile_opencode_assistant(dir.path(), "ses_1", Some("msg_1"), full_json),
        None
    );
    assert_eq!(
        reconcile_opencode_assistant(dir.path(), "ses_1", None, ""),
        None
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
        }) => {
            json!({"outcome":{"outcome":"selected","optionId":once}})
        }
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

#[cfg(test)]
mod zcode_tail_tests {
    use super::*;

    fn write_log(state: &Path, text: &str, tool_calls: Value) {
        let dir = state.join("zcode/.zcode/cli/rollout");
        std::fs::create_dir_all(&dir).unwrap();
        let line = serde_json::json!({"response": {"text": text, "toolCalls": tool_calls}});
        std::fs::write(
            dir.join("model-io-sess_1.jsonl"),
            format!("{{\"response\":{{\"text\":\"older\",\"toolCalls\":[]}}}}\n{line}\n"),
        )
        .unwrap();
    }

    #[test]
    fn zcode_dropped_tail_is_recovered_from_the_model_io_log_only_when_it_extends_the_stream() {
        let dir = tempfile::tempdir().unwrap();
        let full = r#"{"status":"completed","summary":"验收完成"}"#;
        write_log(dir.path(), full, serde_json::json!([]));
        // The stream stopped inside the summary string.
        let cut_at = full.char_indices().nth(full.chars().count() - 5).unwrap().0;
        let cut = &full[..cut_at];
        assert_eq!(
            reconcile_zcode_assistant(dir.path(), cut).as_deref(),
            Some(&full[cut.len()..])
        );
        // Nothing to add when the stream is complete or disagrees with the log.
        assert_eq!(reconcile_zcode_assistant(dir.path(), full), None);
        assert_eq!(reconcile_zcode_assistant(dir.path(), "other"), None);
        // A last request that called tools is not a final message.
        write_log(dir.path(), full, serde_json::json!([{"name": "x"}]));
        assert_eq!(reconcile_zcode_assistant(dir.path(), cut), None);
    }
}
