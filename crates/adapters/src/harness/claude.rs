//! Claude Code's stream-json conversation: launch, handshake and the projection of its frames.
use super::*;
use claude_tools::Roster;
use std::{
    collections::{BTreeSet, HashMap},
    time::Duration,
};

/// Written by the SessionStart hook, so its presence proves the frozen policy is loaded.
const POLICY_LOADED: &[u8] = b"devdesk.claude.policy.v1";
const POLICY_MARKER: &str = "policy-loaded";
/// Messages the CLI writes itself, such as login and API errors, carry this model name.
const SYNTHETIC: &str = "<synthetic>";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(120);

pub(super) struct Launch<'a> {
    pub model: &'a str,
    pub effort: Option<&'a str>,
    pub session: &'a str,
    pub resume: bool,
}

/// Hooks travel on the command line: nothing in the workspace or the state can edit them.
fn settings() -> Result<String> {
    let script = std::str::from_utf8(permissions::CLAUDE_HOOK)
        .map_err(storage)?
        .replace('\'', r#"'"'"'"#);
    let hook = json!({"type":"command",
        "command":format!("node --input-type=module -e '{script}' /state/{POLICY_MARKER}")});
    Ok(json!({"hooks":{
        "SessionStart":[{"hooks":[hook]}],
        "PreToolUse":[{"matcher":"*","hooks":[hook]}]}})
    .to_string())
}

pub(super) fn command(launch: &Launch, tools: &[&str]) -> Result<Vec<String>> {
    let mut args: Vec<String> = [
        "claude",
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--replay-user-messages",
        "--permission-prompt-tool",
        "stdio",
        "--permission-mode",
        "default",
        // Neither the user's nor the workspace's own settings, servers and commands.
        "--setting-sources",
        "",
        "--strict-mcp-config",
        "--disable-slash-commands",
        // A resumed session must follow the instructions of this launch.
        "--system-prompt-snapshot",
        "off",
        "--append-system-prompt-file",
        "/run/devdesk/profile",
        "--model",
        launch.model,
        "--tools",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    args.push(tools.join(","));
    args.extend(["--settings".into(), settings()?]);
    if let Some(effort) = launch.effort {
        args.extend(["--effort".into(), effort.into()]);
    }
    args.extend([
        if launch.resume {
            "--resume"
        } else {
            "--session-id"
        }
        .into(),
        launch.session.into(),
    ]);
    Ok(args)
}

/// Claude Code writes the history when it takes the first message. Without one there is
/// nothing to resume, and the same identity can still be opened.
pub(super) fn has_history(state: &Path, session: &str) -> bool {
    state
        .join("claude/projects/-work")
        .join(format!("{session}.jsonl"))
        .is_file()
}

/// Only this launch may prove its policy.
pub(super) fn forget_policy(state: &Path) -> Result<()> {
    let marker = state.join(POLICY_MARKER);
    reject_symlink(&marker)?;
    match fs::remove_file(marker) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(storage(error)),
        _ => Ok(()),
    }
}

fn require_policy(state: &Path) -> Result<()> {
    let marker = state.join(POLICY_MARKER);
    reject_symlink(&marker)?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if fs::read(&marker).is_ok_and(|found| found == POLICY_LOADED) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err(err(
        "policy_not_enforced",
        "Claude Code 未确认已装载冻结权限",
    ))
}

pub(super) fn handshake(wire: &mut JsonlProcess, roster: &Roster) -> Result<Value> {
    wire.control(
        json!({"subtype":"initialize","sdkMcpServers":[claude_tools::SERVER]}),
        STARTUP_TIMEOUT,
        &mut |wire, frame| claude_tools::serve(wire, roster, frame, false),
    )
}

/// The protocol without a login, a model or a workspace: what the installed version offers.
pub(crate) fn catalog(wire: &mut JsonlProcess) -> Result<Value> {
    let found = handshake(wire, &Roster::new(vec![])?)?;
    require(
        found["models"].as_array().is_some_and(|m| !m.is_empty()),
        "Claude Code 安装未返回模型目录",
    )?;
    Ok(found)
}

/// What the driver keeps for one Claude Code process.
pub(super) struct Claude {
    roster: Roster,
    native: BTreeSet<String>,
    model: String,
    /// The `uuid` of the turn's input; its echo is the receipt.
    input: String,
    open: Option<Call>,
    /// Tool uses without a result, by identity.
    tools: HashMap<String, String>,
    /// The words of the CLI's own error message.
    said: String,
}

impl Claude {
    pub(super) fn new(definitions: Vec<Value>, native: &[&str], model: &str) -> Result<Self> {
        Ok(Self {
            roster: Roster::new(definitions)?,
            native: native.iter().map(|name| (*name).to_owned()).collect(),
            model: model.to_owned(),
            input: String::new(),
            open: None,
            tools: HashMap::new(),
            said: String::new(),
        })
    }

    pub(super) fn initialize(&self, wire: &mut JsonlProcess, state: &Path) -> Result<()> {
        handshake(wire, &self.roster)?;
        require_policy(state)
    }

    pub(super) fn begin(&mut self, session: &str, text: String) -> Value {
        self.input = uuid::Uuid::new_v4().to_string();
        self.open = None;
        self.tools.clear();
        self.said.clear();
        json!({"type":"user","message":{"role":"user","content":[{"type":"text","text":text}]},
            "parent_tool_use_id":null,"session_id":session,"uuid":self.input})
    }

    /// The model and the tool list Claude Code starts the turn with, before it asks the model.
    fn verify(&self, frame: &Value) -> Result<()> {
        require_model(&self.model, &frame["model"]).map_err(Error::technical_not_applied)?;
        let expected: BTreeSet<String> = self
            .native
            .iter()
            .cloned()
            .chain(self.roster.qualified())
            .collect();
        let listed: BTreeSet<String> = frame["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect();
        // A native tool the CLI withholds is no breach, a platform tool it lost is.
        let differs: Vec<_> = listed
            .difference(&expected)
            .cloned()
            .chain(
                self.roster
                    .qualified()
                    .filter(|name| !listed.contains(name)),
            )
            .collect();
        if !differs.is_empty() {
            return Err(err(
                "policy_not_enforced",
                format!(
                    "Claude Code 的工具表与冻结权限不一致：{}",
                    differs.join("、")
                ),
            )
            .technical_not_applied());
        }
        Ok(())
    }
}

fn require_model(frozen: &str, answered: &Value) -> Result<()> {
    if answered == frozen {
        return Ok(());
    }
    Err(err(
        "model_mismatch",
        format!(
            "Claude Code 使用了 {}，与冻结模型 {frozen} 不一致",
            answered.as_str().unwrap_or("未知模型")
        ),
    ))
}

/// One model call. The CLI repeats `assistant` for each finished block with a placeholder
/// usage, so text, thinking and usage are settled once, when the call ends.
struct Call {
    id: String,
    streamed: bool,
    finished: bool,
    text: String,
    thinking: String,
    usage: Value,
}

impl Call {
    fn begin(message: &Value, streamed: bool) -> Result<Self> {
        Ok(Self {
            id: string(message, "id")?,
            streamed,
            finished: !streamed,
            text: String::new(),
            thinking: String::new(),
            usage: message["usage"].clone(),
        })
    }

    /// `message_delta` reports the final counters and leaves out those that did not change.
    fn settle_usage(&mut self, usage: &Value) {
        if let (Some(known), Some(update)) = (self.usage.as_object_mut(), usage.as_object()) {
            known.extend(
                update
                    .iter()
                    .filter(|(_, value)| !value.is_null())
                    .map(|(key, value)| (key.clone(), value.clone())),
            );
        }
        self.finished = true;
    }

    fn sample(&self) -> Option<ModelUsage> {
        // A call that broke off reports only what it had started with.
        self.finished.then_some(())?;
        let count = |name: &str| self.usage.get(name).map_or(Some(0), Value::as_u64);
        let read = count("cache_read_input_tokens")?;
        let write = count("cache_creation_input_tokens")?;
        let input = self.usage["input_tokens"]
            .as_u64()?
            .checked_add(read)?
            .checked_add(write)?;
        let output = self.usage["output_tokens"].as_u64()?;
        let last = TokenCounts {
            input_tokens: input,
            cached_input_tokens: read,
            cache_write_input_tokens: write,
            output_tokens: output,
            reasoning_output_tokens: self.usage["output_tokens_details"]["thinking_tokens"]
                .as_u64(),
            total_tokens: input.checked_add(output)?,
        };
        (last.valid() && last.total_tokens > 0).then_some(ModelUsage { last, total: None })
    }
}

pub(super) fn project(
    worker: &mut Worker,
    activity: &mut Activity,
    frames: Vec<Value>,
) -> Result<Vec<Obs>> {
    let mut claude = take(worker)?;
    let result = observe(worker, &mut claude, activity, frames);
    worker.claude = Some(claude);
    result
}

/// Between turns only the handshake of the Host's own MCP server needs an answer.
pub(super) fn idle(worker: &mut Worker, frames: &[Value]) -> Result<()> {
    let claude = take(worker)?;
    let result = frames.iter().try_for_each(|frame| {
        claude_tools::serve(&mut worker.wire, &claude.roster, frame, false).map(|_| ())
    });
    worker.claude = Some(claude);
    result
}

fn take(worker: &mut Worker) -> Result<Claude> {
    worker
        .claude
        .take()
        .ok_or_else(|| err("needs_reconciliation", "Claude Code 会话状态已丢失"))
}

fn observe(
    worker: &mut Worker,
    claude: &mut Claude,
    activity: &mut Activity,
    frames: Vec<Value>,
) -> Result<Vec<Obs>> {
    let mut output = Vec::new();
    for frame in frames {
        if claude_tools::serve(&mut worker.wire, &claude.roster, &frame, !activity.done)?
            || activity.done
        {
            continue;
        }
        activity.serial += 1;
        match frame["type"].as_str().unwrap_or_default() {
            "control_request" => {
                claude_tools::request(worker, &claude.roster, activity, &frame, &mut output)?;
            }
            "control_cancel_request" => claude_tools::cancelled(worker, &frame),
            "system" if frame["subtype"] == "init" => claude.verify(&frame)?,
            "user" => user(claude, activity, &frame, &mut output)?,
            "stream_event" if frame["parent_tool_use_id"].is_null() => {
                stream(claude, activity, &frame["event"], &mut output)?;
            }
            "assistant" => assistant(claude, activity, &frame, &mut output)?,
            "rate_limit_event" => {
                activity.limits.windows = frame["rate_limit_info"].clone();
            }
            "result" => finish(claude, activity, &frame, &mut output)?,
            _ => {}
        }
    }
    Ok(output)
}

fn user(
    claude: &mut Claude,
    activity: &mut Activity,
    frame: &Value,
    output: &mut Vec<Obs>,
) -> Result<()> {
    if frame["isReplay"] == true && frame["uuid"] == claude.input.as_str() {
        if activity.external.is_none() {
            // The echo is written when the input enters the conversation.
            activity.external = Some(activity.turn.clone());
            activity.consumed = true;
            output.push(Obs::Admitted {
                turn: activity.turn.clone(),
                message: None,
                external_turn: Some(activity.turn.clone()),
            });
            output.push(Obs::Consumed {
                turn: activity.turn.clone(),
                message: None,
            });
        }
        return Ok(());
    }
    for block in blocks(&frame["message"]) {
        if block["type"] == "tool_result"
            && let Some(call) = block["tool_use_id"].as_str()
            && let Some(name) = claude.tools.remove(call)
        {
            let content = if block["content"].is_string() {
                json!([{"type":"text","text":block["content"]}])
            } else {
                block["content"].clone()
            };
            let end = json!({"type":"tool_execution_end","toolCallId":call,"toolName":name,
                "result":{"content":content},"isError":block["is_error"] == true});
            output.push(tool(activity, call, &end)?);
        }
    }
    Ok(())
}

fn blocks(message: &Value) -> impl Iterator<Item = &Value> {
    message["content"].as_array().into_iter().flatten()
}

fn tool(activity: &Activity, call: &str, event: &Value) -> Result<Obs> {
    let kind = event["type"].as_str().unwrap_or_default();
    let item = format!("{}:claude-tool:{call}:{kind}", activity.turn);
    Ok(Obs::Message {
        turn: activity.turn.clone(),
        key: item.clone(),
        content: serde_json::to_string(event).map_err(storage)?,
        kind: ConversationEventKind::Tool,
        mode: MessageMode::Full,
        item,
    })
}

fn stream(
    claude: &mut Claude,
    activity: &Activity,
    event: &Value,
    output: &mut Vec<Obs>,
) -> Result<()> {
    match event["type"].as_str().unwrap_or_default() {
        "message_start" => {
            // The CLI asks again after a broken stream; the first call still happened.
            settle(claude, activity, output)?;
            require_model(&claude.model, &event["message"]["model"])
                .map_err(Error::technical_unknown)?;
            claude.open = Some(Call::begin(&event["message"], true)?);
        }
        "content_block_delta" => {
            let Some(call) = &claude.open else {
                return Ok(());
            };
            let delta = &event["delta"];
            let (kind, text) = match delta["type"].as_str() {
                Some("text_delta") => (ConversationEventKind::Assistant, &delta["text"]),
                Some("thinking_delta") => (ConversationEventKind::Reasoning, &delta["thinking"]),
                _ => return Ok(()),
            };
            if let Some(text) = text.as_str().filter(|text| !text.is_empty()) {
                output.push(message(
                    activity,
                    &call.id,
                    kind,
                    MessageMode::Delta,
                    text.to_owned(),
                ));
            }
        }
        "message_delta" => {
            if let Some(call) = &mut claude.open {
                call.settle_usage(&event["usage"]);
            }
        }
        "message_stop" => settle(claude, activity, output)?,
        _ => {}
    }
    Ok(())
}

fn assistant(
    claude: &mut Claude,
    activity: &Activity,
    frame: &Value,
    output: &mut Vec<Obs>,
) -> Result<()> {
    let answer = &frame["message"];
    if answer["model"] == SYNTHETIC {
        if !frame["error"].is_null() || frame["is_api_error_message"] == true {
            let words: String = blocks(answer).filter_map(|b| b["text"].as_str()).collect();
            claude.said = format!("{} {words}", frame["error"].as_str().unwrap_or_default());
        }
        return Ok(());
    }
    require_model(&claude.model, &answer["model"]).map_err(Error::technical_unknown)?;
    if claude
        .open
        .as_ref()
        .is_none_or(|call| answer["id"] != call.id)
    {
        // Without partial frames the message itself is the whole record of the call.
        settle(claude, activity, output)?;
        claude.open = Some(Call::begin(answer, false)?);
    }
    for block in blocks(answer) {
        match block["type"].as_str() {
            Some("tool_use") => {
                let id = string(block, "id")?;
                let listed = block["name"].as_str().unwrap_or_default();
                let name = claude.roster.frozen(listed).to_owned();
                let start = json!({"type":"tool_execution_start","toolCallId":id,
                    "toolName":name,"args":block["input"]});
                output.push(tool(activity, &id, &start)?);
                claude.tools.insert(id, name);
            }
            kind => {
                if let Some(call) = &mut claude.open {
                    match kind {
                        Some("text") => call.text.push_str(block["text"].as_str().unwrap_or("")),
                        Some("thinking") => call
                            .thinking
                            .push_str(block["thinking"].as_str().unwrap_or("")),
                        _ => {}
                    }
                    if !call.streamed {
                        call.settle_usage(&answer["usage"]);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Emits the final text, thinking and usage of the call that just ended.
fn settle(claude: &mut Claude, activity: &Activity, output: &mut Vec<Obs>) -> Result<()> {
    let Some(call) = claude.open.take() else {
        return Ok(());
    };
    for (kind, text) in [
        (ConversationEventKind::Reasoning, &call.thinking),
        (ConversationEventKind::Assistant, &call.text),
    ] {
        if !text.is_empty() {
            output.push(message(
                activity,
                &call.id,
                kind,
                MessageMode::Full,
                text.clone(),
            ));
        }
    }
    let item = format!("claude:usage:{}", configuration_hash(&call.id));
    output.push(Obs::Message {
        turn: activity.turn.clone(),
        key: format!("{}:{item}", activity.turn),
        content: serde_json::to_string(&call.sample()).map_err(storage)?,
        kind: ConversationEventKind::Usage,
        mode: MessageMode::Full,
        item,
    });
    Ok(())
}

fn message(
    activity: &Activity,
    call: &str,
    kind: ConversationEventKind,
    mode: MessageMode,
    content: String,
) -> Obs {
    let item = format!("{}:claude:{call}", activity.turn);
    let channel = if kind == ConversationEventKind::Reasoning {
        "thinking"
    } else {
        "text"
    };
    let part = if mode == MessageMode::Full {
        "complete".to_owned()
    } else {
        activity.serial.to_string()
    };
    Obs::Message {
        turn: activity.turn.clone(),
        key: format!("{item}:{channel}:{part}"),
        content,
        kind,
        mode,
        item,
    }
}

fn finish(
    claude: &mut Claude,
    activity: &mut Activity,
    frame: &Value,
    output: &mut Vec<Obs>,
) -> Result<()> {
    settle(claude, activity, output)?;
    activity.limits.observe(output);
    let (outcome, reason) = terminal(frame);
    if outcome != ProviderTerminal::Failed {
        require(activity.consumed, "Claude Code 终态缺少输入消费证据")?;
        return end(activity, output, outcome, reason);
    }
    let said = words(claude, frame);
    if let Some(error) = refusal(activity, frame, &said) {
        if !activity.consumed {
            return Err(error);
        }
        output.push(provider_limit::refusal(&activity.turn, &error)?);
        return end(activity, output, outcome, error.code);
    }
    let detail = worker::redacted(&said, 300);
    let reason = if detail.is_empty() {
        reason
    } else {
        format!("{reason}：Claude Code 返回错误（{detail}）")
    };
    if !activity.consumed {
        return Err(err("provider_rejected", reason).technical_not_applied());
    }
    end(activity, output, outcome, reason)
}

fn end(
    activity: &mut Activity,
    output: &mut Vec<Obs>,
    outcome: ProviderTerminal,
    reason: String,
) -> Result<()> {
    activity.done = true;
    output.push(Obs::Terminal {
        turn: activity.turn.clone(),
        outcome,
        reason,
        quiescent: true,
    });
    Ok(())
}

/// `subtype` says `success` for a turn that ended in an API error, so it never decides alone.
fn terminal(frame: &Value) -> (ProviderTerminal, String) {
    let reason = frame["terminal_reason"].as_str().unwrap_or("unknown");
    if reason.starts_with("aborted") {
        return (ProviderTerminal::Cancelled, "aborted".into());
    }
    if frame["is_error"] != false || frame["subtype"] != "success" {
        return (ProviderTerminal::Failed, "provider_error".into());
    }
    match frame["stop_reason"].as_str() {
        Some(stop @ ("max_tokens" | "refusal")) => (ProviderTerminal::Failed, stop.into()),
        _ if reason == "completed" => (ProviderTerminal::Completed, "completed".into()),
        _ => (ProviderTerminal::Failed, reason.into()),
    }
}

fn words(claude: &Claude, frame: &Value) -> String {
    if !claude.said.is_empty() {
        return claude.said.trim().to_owned();
    }
    frame["result"].as_str().map_or_else(
        || {
            frame["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("；")
        },
        str::to_owned,
    )
}

fn refusal(activity: &Activity, frame: &Value, said: &str) -> Option<Error> {
    let windows = &activity.limits.windows;
    // The CLI words an exhausted subscription window for people; the event names it.
    let exhausted = windows["status"] == "rejected";
    let details = json!({"status":frame["api_error_status"],
        "type":if exhausted { "usage_limit" } else { "" },
        "window":if exhausted { windows.clone() } else { Value::Null }});
    let limit = activity
        .limits
        .limit(&details, said, activity.limits.effect())?;
    let message = provider_limit::explain(&limit, &worker::redacted(said, 180));
    Some(limit.error(message))
}

#[cfg(test)]
#[path = "claude_tests.rs"]
mod tests;
