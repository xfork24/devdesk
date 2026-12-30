//! Pi's RPC frames and its transport for frozen DevDesk step tools.
use super::*;
use std::collections::{BTreeSet, VecDeque};

const POLICY_NOTIFICATION: &str = "devdesk.policy.loaded.v1";
const TOOL_PREFIX: &str = "devdesk.tool_call.v1 ";
const APPROVAL_PREFIX: &str = "devdesk.approval.v1 ";
/// How often Pi repeats a refused model call before it gives a turn up. Its own three attempts
/// are over after 14 seconds. An account over its rate limit is often refused for longer, and
/// the work of the whole turn is then lost and asked for again. Seven attempts wait 2, 4, 8,
/// 16, 32, 60 and 60 seconds.
const PROVIDER_RETRIES: u32 = 7;

/// Pi's settings for a turn of a workflow.
pub(super) fn settings() -> Value {
    json!({"defaultProjectTrust":"never","cacheWarming":"off",
        "retry":{"enabled":true,"maxRetries":PROVIDER_RETRIES}})
}

pub(super) fn command(session: &str, connection: &ModelConnection, model: &str) -> Vec<String> {
    [
        "pi",
        "--mode",
        "rpc",
        "-ne",
        "-e",
        "/run/devdesk/tool-policy.js",
        "--no-skills",
        "--no-prompt-templates",
        "--no-themes",
        "--no-context-files",
        "--no-approve",
        "--no-mcp",
        "--session-id",
        session,
        "--provider",
        &connection.route,
        "--model",
        model,
        "--append-system-prompt",
        "/run/devdesk/profile",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

fn initial_state(wire: &mut JsonlProcess) -> Result<Value> {
    // Pi sends the policy notification before get_state replies. Keep these
    // frames for validation, unlike ACP session/load's replay-only history.
    let state = wire.pi_initial_state()?;
    let loaded = wire.drain()?.iter().any(|frame| {
        frame["type"] == "extension_ui_request"
            && frame["method"] == "notify"
            && frame["message"] == POLICY_NOTIFICATION
    });
    if !loaded {
        return Err(err("policy_not_enforced", "pi 未确认已装载冻结权限"));
    }
    Ok(state)
}

pub(super) fn initialize(
    wire: &mut JsonlProcess,
    session: &str,
    connection: &ModelConnection,
    model: &str,
) -> Result<String> {
    let state = initial_state(wire)?;
    require(
        state["sessionId"] == session,
        "pi 恢复的会话身份与原绑定不符",
    )?;
    if state["model"]["provider"] != connection.route || state["model"]["id"] != model {
        wire.request(
            "set_model",
            json!({"provider":connection.route,"modelId":model}),
        )?;
        let checked = wire.request("get_state", json!({}))?;
        require(
            checked["model"]["provider"] == connection.route && checked["model"]["id"] == model,
            "pi 未使用冻结模型",
        )?;
    }
    Ok(session.to_owned())
}

pub(super) fn tool_definitions(binding: &RuntimeBinding) -> Result<Vec<Value>> {
    let integration = binding
        .agent_configuration
        .as_ref()
        .and_then(|configuration| configuration.integration_lock.as_ref());
    let unbound: BTreeSet<&str> = integration
        .into_iter()
        .flat_map(|lock| lock.unbound_tools.iter())
        .filter_map(|tool| tool.data["qualified_name"].as_str())
        .collect();
    let discussion_platform: BTreeSet<String> = if binding.work_type == WorkType::Discussion {
        integration
            .into_iter()
            .flat_map(|lock| lock.platform_tools.iter().chain(&lock.domain_tools))
            .filter(|tool| {
                !tool.decode::<ToolDefinition>().is_ok_and(|d| {
                    d.implementation == "platform"
                        && devdesk_core::discussion_handler(d.handler_id())
                })
            })
            .map(|tool| {
                tool.decode::<ToolDefinition>()
                    .map(|definition| definition.call_name())
            })
            .collect::<Result<_>>()?
    } else {
        BTreeSet::new()
    };
    let mut names = BTreeSet::new();
    let mut tools = Vec::new();
    for tool in dynamic_tools(binding)? {
        let Some(name) = tool["name"].as_str() else {
            continue;
        };
        if unbound.contains(name)
            || discussion_platform.contains(name)
            || tool_visibility::is_native(HarnessProvider::Pi, name)
        {
            continue;
        }
        require(
            names.insert(name.to_owned()),
            "pi 宿主工具名在冻结工具集中冲突",
        )?;
        tools.push(tool);
    }
    Ok(tools)
}

pub(super) fn project(
    worker: &mut Worker,
    activity: &mut Activity,
    frames: Vec<Value>,
) -> Result<Vec<Obs>> {
    let mut output = Vec::new();
    let mut pending: VecDeque<_> = activity.buffered.drain(..).chain(frames).collect();
    while let Some(frame) = pending.pop_front() {
        if activity.done {
            break;
        }
        activity.serial += 1;
        let event = frame["type"].as_str().unwrap_or_default();
        if event == "response" {
            if frame["id"] == activity.request
                && frame["command"] == "prompt"
                && activity.external.is_none()
            {
                if frame["success"] != true || frame["data"]["disposition"] != "started" {
                    let detail = frame["error"]
                        .as_str()
                        .or_else(|| frame["message"].as_str())
                        .or_else(|| frame["data"]["error"].as_str())
                        .or_else(|| frame["data"]["message"].as_str())
                        .or_else(|| frame["data"]["disposition"].as_str())
                        .map(str::trim)
                        .filter(|s| {
                            !s.is_empty()
                                && !s.contains("sk-")
                                && !s.to_ascii_lowercase().contains("bearer ")
                        })
                        .map(|s| s.chars().take(180).collect::<String>())
                        .unwrap_or_default();
                    if let Some(limit) =
                        activity
                            .limits
                            .limit(&frame["data"], &detail, ProviderLimitEffect::None)
                    {
                        let message = provider_limit::explain(&limit, &detail);
                        return Err(limit.error(message));
                    }
                    let msg = if detail.is_empty() {
                        "pi 拒绝开始此轮输入".into()
                    } else {
                        format!("pi 拒绝开始此轮输入（{detail}）")
                    };
                    return Err(err("provider_rejected", msg).technical_not_applied());
                }
                let external = activity.turn.clone();
                activity.external = Some(external.clone());
                output.push(Obs::Admitted {
                    turn: activity.turn.clone(),
                    message: None,
                    external_turn: Some(external),
                });
                for buffered in activity.buffered.drain(..).rev() {
                    pending.push_front(buffered);
                }
            }
            continue;
        }
        if activity.external.is_none() {
            require(activity.buffered.len() < 256, "pi 输入回执前事件过多")?;
            activity.buffered.push(frame);
            continue;
        }
        match event {
            "message_end" if frame["message"]["role"] == "user" && !activity.consumed => {
                activity.consumed = true;
                output.push(Obs::Consumed {
                    turn: activity.turn.clone(),
                    message: None,
                });
            }
            "message_update" if frame["assistantMessageEvent"]["type"] == "thinking_delta" => {
                if let Some(delta) = frame["assistantMessageEvent"]["delta"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                {
                    output.push(reasoning(activity, delta.to_owned(), MessageMode::Delta));
                }
            }
            "message_update" if frame["assistantMessageEvent"]["type"] == "text_delta" => {
                if let Some(delta) = frame["assistantMessageEvent"]["delta"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                {
                    output.push(assistant(activity, delta.to_owned(), MessageMode::Delta));
                }
            }
            "message_end" if frame["message"]["role"] == "assistant" => {
                let message = &frame["message"];
                if message["usage"].is_object() && !rejected_before_inference(message) {
                    // Pi reports separate read/write/input counters. Its catalog
                    // cost is not authoritative. Ignore it and retain the split.
                    let sample = pi_usage(message);
                    let item = format!("pi:usage:{}", configuration_hash(&message["responseId"]));
                    output.push(Obs::Message {
                        turn: activity.turn.clone(),
                        key: format!("{}:{item}", activity.turn),
                        content: serde_json::to_string(&sample).map_err(storage)?,
                        kind: ConversationEventKind::Usage,
                        mode: MessageMode::Full,
                        item,
                    });
                }
                let thinking: String = message["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| matches!(item["type"].as_str(), Some("thinking" | "reasoning")))
                    .filter_map(|item| item["thinking"].as_str().or_else(|| item["text"].as_str()))
                    .collect();
                if !thinking.is_empty() {
                    output.push(reasoning(activity, thinking, MessageMode::Full));
                }
                let text: String = message["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| item["type"] == "text")
                    .filter_map(|item| item["text"].as_str())
                    .collect();
                if !text.is_empty() {
                    output.push(assistant(activity, text, MessageMode::Full));
                }
                activity.assistant_item += 1;
                activity.limits.observe(&output);
                activity.refused = refusal_of(&activity.limits, message);
                activity.terminal = Some(terminal_of(message));
            }
            "tool_execution_start" | "tool_execution_end" => {
                let item = format!(
                    "{}:pi-tool:{}:{event}",
                    activity.turn,
                    string(&frame, "toolCallId")?
                );
                output.push(Obs::Message {
                    turn: activity.turn.clone(),
                    key: item.clone(),
                    content: serde_json::to_string(&frame).map_err(storage)?,
                    kind: ConversationEventKind::Tool,
                    mode: MessageMode::Full,
                    item,
                });
            }
            "extension_ui_request" => dialogue(worker, activity, &frame, &mut output)?,
            "agent_settled" => {
                require(activity.consumed, "pi 终态缺少输入消费证据")?;
                activity.done = true;
                let (outcome, reason) = if frame["aborted"] == true {
                    (ProviderTerminal::Cancelled, "aborted".into())
                } else {
                    activity
                        .terminal
                        .take()
                        .ok_or_else(|| err("needs_reconciliation", "pi 停止时缺少权威消息终稿"))?
                };
                if let Some(error) = activity.refused.take()
                    && outcome == ProviderTerminal::Failed
                {
                    output.push(provider_limit::refusal(&activity.turn, &error)?);
                }
                output.push(Obs::Terminal {
                    turn: activity.turn.clone(),
                    outcome,
                    reason,
                    quiescent: true,
                });
            }
            _ => {}
        }
    }
    Ok(output)
}

// Z.AI can reject the request before assigning a response id. Pi emits an
// empty assistant message with zero counters and retries within the same turn.
// Keep its failed terminal state until a later message actually succeeds. Only
// omit this exact rejection from the usage ledger, never an ambiguous call.
fn rate_limited_reason(message: &Value) -> String {
    provider_detail(message).map_or_else(
        || "rate_limited".into(),
        |detail| format!("rate_limited：模型服务拒绝了本轮请求（{detail}）"),
    )
}

/// The provider's own words, bounded and only when they carry no credential.
fn provider_detail(message: &Value) -> Option<String> {
    let detail = worker::redacted(message["errorMessage"].as_str().unwrap_or_default(), 300);
    (!detail.is_empty()).then_some(detail)
}

/// The typed refusal a failed provider call stands for. Pi retries inside one turn, so
/// only the last call decides, and earlier output or tools make its effect unknown.
fn refusal_of(watch: &provider_limit::ProviderWatch, message: &Value) -> Option<Error> {
    if message["stopReason"] != "error" {
        return None;
    }
    let effect = if unbilled(message) {
        watch.effect()
    } else {
        ProviderLimitEffect::Unknown
    };
    let said = message["errorMessage"].as_str().unwrap_or_default();
    let limit = watch.limit(&Value::Null, said, effect)?;
    let text = provider_limit::explain(&limit, &provider_detail(message).unwrap_or_default());
    Some(limit.error(text))
}

fn terminal_of(message: &Value) -> (ProviderTerminal, String) {
    match message["stopReason"].as_str() {
        // The provider refused before any inference (quota or rate limit):
        // name it and keep its own words, which usually say when it resets.
        Some("error") if rejected_before_inference(message) => {
            (ProviderTerminal::Failed, rate_limited_reason(message))
        }
        // Any other provider failure keeps its words too, so an operator can
        // tell an outage from a bad request without opening the protocol log.
        Some("error") => (
            ProviderTerminal::Failed,
            provider_detail(message).map_or_else(
                || "provider_error".into(),
                |detail| format!("provider_error：模型服务返回错误（{detail}）"),
            ),
        ),
        Some("length") => (ProviderTerminal::Failed, "max_tokens".into()),
        Some("aborted") => (ProviderTerminal::Cancelled, "aborted".into()),
        _ => (ProviderTerminal::Completed, "completed".into()),
    }
}

fn rejected_before_inference(message: &Value) -> bool {
    let Some(detail) = message["errorMessage"]
        .as_str()
        .and_then(|text| text.strip_prefix("429:"))
    else {
        return false;
    };
    unbilled(message)
        // Z.AI: 1302 rate limit, 1308 rolling usage cap, 1310 periodic usage cap.
        && serde_json::from_str::<Value>(detail)
            .is_ok_and(|error| matches!(error["code"].as_str(), Some("1302" | "1308" | "1310")))
}

/// The call failed before the provider answered or metered anything.
fn unbilled(message: &Value) -> bool {
    let usage = &message["usage"];
    message["stopReason"] == "error"
        && message["responseId"].is_null()
        && message["content"].as_array().is_some_and(Vec::is_empty)
        && ["input", "output", "cacheRead", "cacheWrite", "totalTokens"]
            .iter()
            .all(|k| usage[*k].as_u64() == Some(0))
        && usage.get("reasoning").is_none_or(|n| n.as_u64() == Some(0))
        && usage.get("cost").is_none_or(|cost| {
            cost.as_object()
                .is_some_and(|c| c.values().all(|n| n.as_f64() == Some(0.0)))
        })
}

fn pi_usage(message: &Value) -> Option<ModelUsage> {
    // Never invent a distinct call from a duplicate or an unidentifiable frame.
    message["responseId"].as_str().filter(|id| !id.is_empty())?;
    let raw = &message["usage"];
    let read = raw["cacheRead"].as_u64()?;
    let write = raw["cacheWrite"].as_u64()?;
    let last = TokenCounts {
        input_tokens: raw["input"]
            .as_u64()?
            .checked_add(read)?
            .checked_add(write)?,
        cached_input_tokens: read,
        cache_write_input_tokens: write,
        output_tokens: raw["output"].as_u64()?,
        reasoning_output_tokens: raw["reasoning"].as_u64(),
        total_tokens: raw["totalTokens"].as_u64()?,
    };
    Some(ModelUsage { last, total: None })
}

fn assistant(activity: &Activity, content: String, mode: MessageMode) -> Obs {
    let item = format!("{}:pi-assistant:{}", activity.turn, activity.assistant_item);
    Obs::Message {
        turn: activity.turn.clone(),
        key: format!("{item}:{}", activity.serial),
        content,
        kind: ConversationEventKind::Assistant,
        mode,
        item,
    }
}

fn reasoning(activity: &Activity, content: String, mode: MessageMode) -> Obs {
    let item = format!("{}:pi-assistant:{}", activity.turn, activity.assistant_item);
    Obs::Message {
        turn: activity.turn.clone(),
        key: format!("{item}:thinking:{}", activity.serial),
        content,
        kind: ConversationEventKind::Reasoning,
        mode,
        item,
    }
}

#[derive(serde::Deserialize)]
struct ToolDialog {
    tool: String,
    call: String,
    arguments: Value,
}

fn dialogue(
    worker: &mut Worker,
    activity: &Activity,
    frame: &Value,
    output: &mut Vec<Obs>,
) -> Result<()> {
    let method = frame["method"].as_str().unwrap_or_default();
    if !["select", "confirm", "input", "editor"].contains(&method) {
        return Ok(());
    }
    let id = string(frame, "id")?;
    let title = frame["title"].as_str().unwrap_or_default();
    if method == "input"
        && let Some(data) = title.strip_prefix(TOOL_PREFIX)
        && let Ok(dialog) = serde_json::from_str::<ToolDialog>(data)
        && !dialog.call.is_empty()
        && !dialog.tool.is_empty()
        && dialog.arguments.is_object()
    {
        if !register_dialog(worker, activity, &id, "pi-tool", frame)? {
            return Ok(());
        }
        output.push(Obs::ToolCall {
            turn: activity.turn.clone(),
            request: json!({"kind":"dialog","id":id}),
            thread: worker.session.clone(),
            external_turn: activity.external.clone().unwrap(),
            call: dialog.call,
            tool: dialog.tool,
            arguments: dialog.arguments,
            workspace_dir: worker.workspace_dir.to_string_lossy().into_owned(),
        });
        return Ok(());
    }
    if method == "select"
        && let Some(tool) = title.strip_prefix(APPROVAL_PREFIX)
        && worker
            .permissions
            .as_ref()
            .is_some_and(|p| p.approval == ApprovalPolicy::OnRequest)
        && ["bash", "edit", "write"].contains(&tool)
        && frame["options"] == json!(["Allow once", "Reject"])
    {
        if !register_dialog(worker, activity, &id, "pi-approval", frame)? {
            return Ok(());
        }
        output.push(Obs::Interaction {
            turn: activity.turn.clone(),
            request: id,
            kind: InteractionKind::ToolApproval,
            questions: vec![],
            tool: Some(tool.to_owned()),
            reason: "pi 请求执行受冻结权限约束的工具".into(),
        });
        return Ok(());
    }
    worker
        .wire
        .send(&json!({"type":"extension_ui_response","id":id,"cancelled":true}))
}

fn register_dialog(
    worker: &mut Worker,
    activity: &Activity,
    id: &str,
    method: &str,
    frame: &Value,
) -> Result<bool> {
    let digest = configuration_hash(&(&activity.turn, method, frame));
    if let Some(previous) = worker.requests.get(id) {
        require(
            previous.context_digest.as_ref() == Some(&digest),
            "pi 重复对话请求改变了原轮次或内容",
        )?;
        return Ok(false);
    }
    worker.requests.insert(
        id.to_owned(),
        Request {
            id: json!(id),
            method: method.to_owned(),
            context_digest: Some(digest),
            answered: false,
        },
    );
    Ok(true)
}

pub(super) fn answer_tool(
    worker: &mut Worker,
    request: &Value,
    receipt: &ToolReceipt,
) -> Result<()> {
    answer_value(worker, request, &json!(receipt))
}

pub(super) fn answer_value(worker: &mut Worker, request: &Value, receipt: &Value) -> Result<()> {
    require(request["kind"] == "dialog", "pi 工具回执缺少原始对话请求")?;
    reply(
        worker,
        &string(request, "id")?,
        "pi-tool",
        Some(receipt.to_string()),
    )
}

pub(super) fn answer(worker: &mut Worker, interaction: &PendingInteraction) -> Result<()> {
    let value = match &interaction.answer {
        Some(InteractionAnswer::ToolApproval {
            outcome: ApprovalDecision::AllowedOnce,
        }) => Some("Allow once".into()),
        Some(InteractionAnswer::ToolApproval {
            outcome: ApprovalDecision::Rejected,
        }) => Some("Reject".into()),
        Some(InteractionAnswer::ToolApproval {
            outcome: ApprovalDecision::Cancelled,
        }) => None,
        _ => return Err(err("invalid_params", "pi 交互只接受原始工具审批裁决")),
    };
    reply(worker, &interaction.external_request, "pi-approval", value)
}

fn reply(worker: &mut Worker, id: &str, method: &str, value: Option<String>) -> Result<()> {
    let request = worker
        .requests
        .get_mut(id)
        .ok_or_else(|| err("needs_reconciliation", "pi 原始对话已丢失，不能伪造回执"))?;
    require(request.method == method, "pi 对话回执类型与原请求不符")?;
    if request.answered {
        return Ok(());
    }
    let frame = if let Some(value) = value {
        json!({"type":"extension_ui_response","id":id,"value":value})
    } else {
        json!({"type":"extension_ui_response","id":id,"cancelled":true})
    };
    worker.wire.send(&frame)?;
    request.answered = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_refused_call_is_repeated_for_minutes_before_the_turn_is_lost() {
        let retry = &settings()["retry"];
        assert_eq!(retry["enabled"], true);
        let attempts = u32::try_from(retry["maxRetries"].as_u64().unwrap()).unwrap();
        // Pi doubles two seconds each time and stops at a minute.
        let waited: u64 = (1..=attempts).map(|n| (1 << n).min(60)).sum();
        assert_eq!(waited, 182);
    }

    #[test]
    fn normal_stop_is_independent_of_json_and_of_budget_or_transport_failures() {
        let cases: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/replay/silent-approval.json"
        ))
        .unwrap();
        for frame in cases["protocol"].as_array().unwrap() {
            let (outcome, reason) = terminal_of(frame);
            assert_eq!(reason, frame["events"][1]);
            assert_eq!(
                matches!(outcome, ProviderTerminal::Completed),
                frame["stopReason"] == "stop"
            );
        }
    }

    #[test]
    fn policy_notification_before_state_is_required_and_preserved() {
        for (notice, allowed) in [(POLICY_NOTIFICATION, true), ("unrelated", false)] {
            let file = tempfile::NamedTempFile::new().unwrap();
            let mut command = std::process::Command::new("node");
            command.args(["-e",r#"
                require("node:readline").createInterface({input:process.stdin}).on("line",line=>{
                    const request=JSON.parse(line);
                    console.log(JSON.stringify({type:"extension_ui_request",method:"notify",message:process.argv[1]}));
                    console.log(JSON.stringify({type:"response",id:request.id,success:true,data:{sessionId:"test"}}));
                });
            "#, notice]);
            let mut wire = JsonlProcess::managed(command, file.path(), vec![]).unwrap();
            let result = initial_state(&mut wire);
            if allowed {
                assert_eq!(result.unwrap()["sessionId"], "test");
            } else {
                assert_eq!(result.unwrap_err().code, "policy_not_enforced");
            }
        }
    }

    fn rate_limit_frame() -> Value {
        json!({"type":"message_end","message":{
            "role":"assistant","stopReason":"error","content":[],"responseId":null,
            "errorMessage":r#"429: {"code":"1302","message":"rate limit"}"#,
            "usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,
                "totalTokens":0,"cost":{"input":0,"output":0,"total":0}}
        }})
    }

    #[test]
    fn a_quota_refusal_is_named_with_the_providers_words() {
        let mut message = rate_limit_frame()["message"].clone();
        message["errorMessage"] = json!(
            r#"429: {"code":"1308","message":"已达到 5 小时的使用上限。您的限额将在 2026-12-20 21:33:09 重置。"}"#
        );
        let reason = rate_limited_reason(&message);
        assert!(reason.starts_with("rate_limited"), "{reason}");
        assert!(reason.contains("21:33:09"), "{reason}");
        message["errorMessage"] = json!("429: Bearer sk-secret");
        assert_eq!(rate_limited_reason(&message), "rate_limited");
    }

    #[test]
    fn a_usage_cap_refusal_ends_the_turn_as_rate_limited_with_its_reset_time() {
        let mut frame = rate_limit_frame();
        frame["message"]["errorMessage"] = json!(
            r#"429: {"code":"1308","message":"已达到 5 小时的使用上限。您的限额将在 2026-12-21 18:00:26 重置。"}"#
        );
        assert!(rejected_before_inference(&frame["message"]));
        let (outcome, reason) = terminal_of(&frame["message"]);
        assert_eq!(outcome, ProviderTerminal::Failed);
        assert!(
            reason.starts_with("rate_limited") && reason.contains("18:00:26"),
            "{reason}"
        );
    }

    #[test]
    fn any_other_provider_error_keeps_the_providers_redacted_words() {
        let mut message = rate_limit_frame()["message"].clone();
        message["errorMessage"] = json!(r#"500: {"code":"1234","message":"upstream overloaded"}"#);
        let (_, reason) = terminal_of(&message);
        assert!(
            reason.starts_with("provider_error") && reason.contains("upstream overloaded"),
            "{reason}"
        );
        message["errorMessage"] = json!("401: Bearer sk-secret");
        assert_eq!(terminal_of(&message).1, "provider_error");
        message["errorMessage"] = Value::Null;
        assert_eq!(terminal_of(&message).1, "provider_error");
    }

    #[test]
    fn pi_rate_limit_does_not_mask_unidentified_or_billable_calls() {
        let rejection = &rate_limit_frame()["message"];
        assert!(rejected_before_inference(rejection));
        for (key, value) in [
            ("/responseId", json!("some-response")),
            ("/stopReason", json!("stop")),
            ("/content", json!([{"type":"text","text":"fragment"}])),
            ("/errorMessage", json!("429: {}")),
            ("/errorMessage", json!(r#"500: {"code":"1302"}"#)),
            ("/usage/input", json!(1)),
            ("/usage/output", json!(1)),
            ("/usage/cacheRead", json!(1)),
            ("/usage/cacheWrite", json!(1)),
            ("/usage/totalTokens", Value::Null),
            ("/usage/cost/total", json!(0.01)),
        ] {
            let mut frame = rejection.clone();
            *frame.pointer_mut(key).unwrap() = value;
            assert!(!rejected_before_inference(&frame), "{key}");
        }
    }

    #[test]
    fn project_pi_turn_preserves_tool_identity_and_full_message() {
        let mut command = std::process::Command::new("/bin/cat");
        command.arg("-u");
        let mut worker = Worker {
            acp: None,
            claude: None,
            workspace_dir: PathBuf::new(),
            permissions: None,
            wire: JsonlProcess::spawn(command).unwrap(),
            provider: HarnessProvider::Pi,
            session: "fixture-session".into(),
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
            budget: Duration::from_secs(60),
            deadline: std::time::Instant::now() + Duration::from_secs(60),
            turn: "fixture-turn".into(),
            request: 2,
            external: None,
            consumed: false,
            terminal: None,
            refused: None,
            wait: None,
            done: false,
            buffered: vec![],
            serial: 0,
            assistant_item: 0,
        };
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/protocols/pi-turn.json"
        ))
        .unwrap();
        let mut frames = fixture["frames"].as_array().unwrap().clone();
        let admitted = frames
            .iter()
            .position(|f| f["type"] == "message_end" && f["message"]["role"] == "user")
            .unwrap();
        frames.insert(admitted + 1, rate_limit_frame());
        frames.insert(admitted + 1, rate_limit_frame());
        let tool = frames
            .iter()
            .find(|frame| frame["id"] == "fixture-dialog")
            .unwrap()
            .clone();
        let before_out = frames
            .iter()
            .position(|frame| frame["type"] == "tool_execution_end")
            .unwrap();
        frames.insert(before_out, tool);
        let reply = &mut frames
            .iter_mut()
            .find(|f| f["type"] == "message_end" && f["message"]["role"] == "assistant")
            .unwrap()["message"];
        reply["responseId"] = json!("response");
        reply["usage"] =
            json!({"input":20,"cacheRead":10,"cacheWrite":5,"output":2,"totalTokens":37});
        let facts = project(&mut worker, &mut activity, frames).unwrap();
        assert!(matches!(
            &facts[..2],
            [Obs::Admitted { .. }, Obs::Consumed { .. }]
        ));
        assert_eq!(
            facts
                .iter()
                .filter(|event| matches!(
                    event,
                    Obs::Message {
                        kind: ConversationEventKind::Usage,
                        ..
                    }
                ))
                .count(),
            1
        );
        let usage = facts
            .iter()
            .find_map(|o| match o {
                Obs::Message {
                    kind: ConversationEventKind::Usage,
                    content,
                    ..
                } => serde_json::from_str::<ModelUsage>(content).ok(),
                _ => None,
            })
            .unwrap();
        assert!(
            usage.total.is_none()
                && usage.last.valid()
                && usage.last.reasoning_output_tokens.is_none()
        );
        assert_eq!(usage.last.input_tokens, 35);
        let tool_calls: Vec<_> = facts
            .iter()
            .filter(|fact| matches!(fact, Obs::ToolCall { .. }))
            .collect();
        assert!(matches!(
            &tool_calls[..],
            [Obs::ToolCall { request, external_turn, call, .. }]
                if *request == json!({"kind":"dialog","id":"fixture-dialog"})
                && external_turn == "fixture-turn" && call == "fixture-call"
        ));
        assert_eq!(worker.requests.len(), 1);
        let messages: Vec<_> = facts
            .iter()
            .filter_map(|fact| match fact {
                Obs::Message {
                    kind: ConversationEventKind::Assistant,
                    key,
                    content,
                    mode,
                    item,
                    ..
                } => Some((key, content.as_str(), mode, item)),
                _ => None,
            })
            .collect();
        assert_eq!(
            messages
                .iter()
                .map(|(_, content, mode, _)| (*content, **mode))
                .collect::<Vec<_>>(),
            [
                ("PI_", MessageMode::Delta),
                ("OK", MessageMode::Delta),
                ("PI_OK", MessageMode::Full)
            ]
        );
        assert_eq!(
            messages
                .iter()
                .map(|(_, _, _, item)| item)
                .collect::<BTreeSet<_>>()
                .len(),
            1
        );
        assert_eq!(
            messages
                .iter()
                .map(|(key, _, _, _)| key)
                .collect::<BTreeSet<_>>()
                .len(),
            3
        );
        assert!(matches!(
            facts.last(),
            Some(Obs::Terminal {
                outcome: ProviderTerminal::Completed,
                quiescent: true,
                ..
            })
        ));

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut cancelled = BTreeSet::new();
        while cancelled.len() < 2 {
            for frame in worker.wire.drain().unwrap() {
                assert_eq!(frame["type"], "extension_ui_response");
                assert_eq!(frame["cancelled"], true);
                cancelled.insert(string(&frame, "id").unwrap());
            }
            assert!(
                std::time::Instant::now() < deadline,
                "unexpected dialogs were not cancelled"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            cancelled,
            BTreeSet::from(["fixture-unmanaged".into(), "fixture-approval".into()])
        );
    }

    #[test]
    fn project_pi_turn_streams_thinking_and_pairs_with_assistant_item() {
        let mut command = std::process::Command::new("/bin/cat");
        command.arg("-u");
        let mut worker = Worker {
            acp: None,
            claude: None,
            workspace_dir: PathBuf::new(),
            permissions: None,
            wire: JsonlProcess::spawn(command).unwrap(),
            provider: HarnessProvider::Pi,
            session: "pi-session".into(),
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
            budget: Duration::from_secs(60),
            deadline: std::time::Instant::now() + Duration::from_secs(60),
            turn: "pi-turn".into(),
            request: 9,
            external: None,
            consumed: false,
            terminal: None,
            refused: None,
            wait: None,
            done: false,
            buffered: vec![],
            serial: 0,
            assistant_item: 0,
        };
        let frames = vec![
            json!({"type":"response","id":9,"command":"prompt","success":true,"data":{"disposition":"started"}}),
            json!({"type":"message_end","message":{"role":"user","content":[{"type":"text","text":"hi"}]}}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"step 1; "}}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"step 2"}}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":1,"delta":"final "}}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":1,"delta":"answer"}}),
            json!({"type":"message_end","message":{"role":"assistant","stopReason":"stop","content":[
                {"type":"thinking","thinking":"step 1; step 2"},
                {"type":"text","text":"final answer"}
            ]}}),
            json!({"type":"agent_settled","aborted":false}),
        ];
        let facts = project(&mut worker, &mut activity, frames).unwrap();
        let reasoning: Vec<_> = facts
            .iter()
            .filter_map(|fact| match fact {
                Obs::Message {
                    kind: ConversationEventKind::Reasoning,
                    content,
                    mode,
                    item,
                    ..
                } => Some((content.as_str(), *mode, item.as_str())),
                _ => None,
            })
            .collect();
        let assistant: Vec<_> = facts
            .iter()
            .filter_map(|fact| match fact {
                Obs::Message {
                    kind: ConversationEventKind::Assistant,
                    content,
                    mode,
                    item,
                    ..
                } => Some((content.as_str(), *mode, item.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            reasoning,
            [
                ("step 1; ", MessageMode::Delta, "pi-turn:pi-assistant:0"),
                ("step 2", MessageMode::Delta, "pi-turn:pi-assistant:0"),
                (
                    "step 1; step 2",
                    MessageMode::Full,
                    "pi-turn:pi-assistant:0"
                ),
            ]
        );
        assert_eq!(
            assistant,
            [
                ("final ", MessageMode::Delta, "pi-turn:pi-assistant:0"),
                ("answer", MessageMode::Delta, "pi-turn:pi-assistant:0"),
                ("final answer", MessageMode::Full, "pi-turn:pi-assistant:0"),
            ]
        );
    }
}
