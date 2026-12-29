use super::*;

// DSH reports one delta per assistant message. The stream also contains the
// same usage chunk, which must never be counted as a second call.
fn dsh_usage(data: &Value) -> Option<ModelUsage> {
    data["message"]["id"].as_str().filter(|s| !s.is_empty())?;
    let usage = &data["usage"];
    let count = |name: &str| usage.get(name).map_or(Some(0), Value::as_u64);
    let read = count("cacheReadTokens")?;
    let write = count("cacheWriteTokens")?;
    let input = usage["inputTokens"].as_u64()?;
    let output = usage["outputTokens"].as_u64()?;
    let total = usage["totalTokens"].as_u64()?;
    let last = TokenCounts {
        input_tokens: input.checked_add(read)?.checked_add(write)?,
        cached_input_tokens: read,
        cache_write_input_tokens: write,
        output_tokens: output,
        reasoning_output_tokens: usage["reasoningTokens"].as_u64(),
        total_tokens: total,
    };
    (last.valid() && total > 0).then_some(ModelUsage { last, total: None })
}

/// Codex names the exhausted limit in the turn error and reports when its windows
/// reopen in a separate notification.
fn codex_refusal(a: &Activity, turn_error: &Value) -> Option<Error> {
    let error = if turn_error.is_object() {
        turn_error
    } else {
        &a.limits.error
    };
    let said = error["message"].as_str().unwrap_or_default();
    let more = error["additionalDetails"].as_str().unwrap_or_default();
    let mut details = error.clone();
    if details.is_object() {
        // Only a used-up window says when this refusal ends.
        details["window"] = ["primary", "secondary"]
            .iter()
            .map(|name| &a.limits.windows[*name])
            .filter(|window| {
                window["usedPercent"]
                    .as_f64()
                    .is_some_and(|used| used >= 100.0)
            })
            .max_by_key(|window| window["resetsAt"].as_u64())
            .cloned()
            .unwrap_or_default();
    }
    let limit = a
        .limits
        .limit(&details, &format!("{said} {more}"), a.limits.effect())?;
    let message = provider_limit::explain(&limit, &redacted(said, 180));
    Some(limit.error(message))
}

/// The provider's own words, bounded and only when they carry no credential.
pub(super) fn redacted(text: &str, limit: usize) -> String {
    let text = text.trim();
    if text.contains("sk-") || text.to_ascii_lowercase().contains("bearer ") {
        return String::new();
    }
    text.chars().take(limit).collect()
}

// DSH's dynamic tool transport expects code and message directly on
// error. Keep the durable receipt and its issuer intact for reconciliation.
fn dsh_tool_reply(receipt: &ToolReceipt) -> Value {
    let mut reply = json!(receipt);
    if !receipt.success && reply["error"]["issuer"] == "kernel_platform" {
        let detail = reply["error"]["error"].clone();
        for name in ["code", "message"] {
            if detail[name].is_string() {
                reply["error"][name] = detail[name].clone();
            }
        }
    }
    reply
}

impl Worker {
    pub(super) fn receipt(&self) -> SessionReceipt {
        SessionReceipt {
            external_session: self.session.clone(),
            container_id: self.container.clone(),
            image_digest: self.image.clone(),
            operation_id: self.operation.clone(),
        }
    }
    pub(super) fn dispatch(&mut self, r: &TurnDispatch) -> Result<()> {
        if let Some(a) = &self.activity {
            if a.turn == r.turn.id {
                return Ok(());
            }
            require(a.done, "原生 worker 尚未静止")?;
        }
        if self.provider.traits().tool_transport == ToolTransport::UiDialog {
            self.requests.clear();
        }
        // Install the activity before writing: any transport error remains ambiguous, never retry.
        let budget = std::time::Duration::from_secs(
            r.configured_task
                .as_ref()
                .and_then(|task| task.task["budget"]["timeout_seconds"].as_u64())
                .unwrap_or(900),
        );
        let limits = provider_limit::ProviderWatch::begin(r.session.runtime_binding.as_ref());
        self.activity = Some(Activity::begin(r.turn.id.clone(), budget, limits));
        if let Some(claude) = &mut self.claude {
            // A finished turn leaves no request that could still be answered.
            self.requests.clear();
            let input = claude.begin(&self.session, provider_turn_text(r)?);
            return self.wire.send(&input);
        }
        let (method, params) = match self.provider {
            HarnessProvider::Codex => ("turn/start", {
                let mut args = json!({"threadId":self.session,"input":[{"type":"text","text":provider_turn_text(r)?}]});
                if let Some(effort) = r.session.runtime_binding.as_ref().and_then(|binding| {
                    binding.effective_model_parameters().get("reasoning_effort")
                }) {
                    args["effort"] = json!(effort);
                }
                if let Some(p) = &self.permissions {
                    args["approvalPolicy"] = json!(if p.approval == ApprovalPolicy::Never {
                        "never"
                    } else {
                        "on-request"
                    });
                    if p.harness.policy.filesystem == FilesystemPermission::FullAccess
                        && p.harness.policy.network == NetworkPermission::Enabled
                    {
                        args["sandboxPolicy"] = permissions::codex_sandbox_policy(p);
                    }
                }
                args
            }),
            HarnessProvider::Dsh => (
                "session/prompt",
                json!({"sessionId":self.session,"contentBlocks":[{"type":"text","text":provider_turn_text(r)?}]}),
            ),
            HarnessProvider::Pi => ("prompt", json!({"message":provider_turn_text(r)?})),
            HarnessProvider::Opencode | HarnessProvider::Mcode | HarnessProvider::Zcode => (
                "session/prompt",
                json!({
                    "sessionId":self.session,"prompt":[{"type":"text","text":provider_turn_text(r)?}],
                }),
            ),
            HarnessProvider::ClaudeCode => {
                return Err(err("needs_reconciliation", "Claude Code 会话状态已丢失"));
            }
        };
        if let Some(acp) = &mut self.acp {
            acp.bridge.arm(&r.turn.id)?;
            if self.provider == HarnessProvider::Zcode {
                acp.journal = acp_usage::ZcodeJournal::checkpoint(&acp.state, &self.session);
            }
        }
        let request = self.wire.submit(method, params)?;
        self.activity.as_mut().unwrap().request = request;
        Ok(())
    }
    pub(super) fn poll(&mut self) -> Result<Vec<Obs>> {
        if let Some(a) = &mut self.activity {
            let waiting = self.requests.values().any(|r| !r.answered);
            if waiting {
                // Human decision time does not consume the model execution budget.
                a.deadline = std::time::Instant::now() + a.budget;
                a.last_output = std::time::Instant::now();
            } else if !a.done && std::time::Instant::now() >= a.deadline {
                return Err(err(
                    "provider_timeout",
                    "原生轮次超过配置的执行预算，停止所属 worker；不会重新派发输入",
                )
                .technical_unknown());
            } else if !a.done
                && stalled(std::time::Instant::now(), a.last_output, a.budget, waiting)
            {
                return Err(err(
                    "provider_stalled",
                    format!(
                        "模型流已 {} 分钟没有任何输出，判定为卡死并停止所属 worker；不会重新派发输入，可技术重试",
                        STALL_LIMIT.as_secs() / 60
                    ),
                )
                .technical_unknown());
            }
        }
        let frames = self.wire.drain()?;
        if !frames.is_empty()
            && let Some(a) = &mut self.activity
        {
            a.last_output = std::time::Instant::now();
        }
        let Some(mut a) = self.activity.take() else {
            if self.claude.is_some() {
                claude::idle(self, &frames)?;
            }
            return Ok(vec![]);
        };
        let result = if self.acp.is_some() {
            acp::project(self, &mut a, frames)
        } else if self.claude.is_some() {
            claude::project(self, &mut a, frames)
        } else if self.provider.traits().tool_transport == ToolTransport::UiDialog {
            pi::project(self, &mut a, frames)
        } else {
            self.project(&mut a, frames)
        };
        if let Ok(observed) = &result {
            a.limits.observe(observed);
        }
        self.activity = Some(a);
        result
    }
    pub(super) fn project(&mut self, a: &mut Activity, frames: Vec<Value>) -> Result<Vec<Obs>> {
        let mut out = vec![];
        if a.done {
            return Ok(out);
        }
        let mut incoming = Vec::new();
        incoming.append(&mut a.buffered);
        incoming.extend(frames);
        let mut incoming: std::collections::VecDeque<_> = incoming.into();
        let mut terminal = None;
        while let Some(f) = incoming.pop_front() {
            // Codex can flush the completed tool item after turn/completed.
            // Keep that evidence in this drain before the terminal boundary.
            if terminal.is_some()
                && !(self.provider == HarnessProvider::Codex
                    && f.get("id").is_none()
                    && (f["method"] == "item/completed"
                        || f["method"] == "thread/tokenUsage/updated")
                    && f["params"]["turnId"].as_str() == a.external.as_deref())
            {
                continue;
            }
            if f.get("method").is_none() && f["id"] == a.request {
                if let Some(error) = f.get("error") {
                    let mut parts = Vec::new();
                    if let Some(c) = error["code"].as_i64() {
                        parts.push(format!("code={c}"));
                    } else if let Some(c) = error["code"].as_str().filter(|s| !s.trim().is_empty())
                    {
                        parts.push(c.to_owned());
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
                        parts.push(msg.chars().take(180).collect());
                    }
                    let detail = parts.join(" · ");
                    let said = error["message"].as_str().unwrap_or_default();
                    if let Some(limit) = a.limits.limit(
                        error,
                        &format!("{detail} {said}"),
                        ProviderLimitEffect::None,
                    ) {
                        let message = provider_limit::explain(&limit, &detail);
                        return Err(limit.error(message));
                    }
                    let message = if detail.is_empty() {
                        "供应商明确拒绝输入，请检查冻结模型和认证配置；详见脱敏协议 Artifact".into()
                    } else {
                        format!("供应商明确拒绝输入（{detail}），请检查冻结模型和认证配置")
                    };
                    return Err(err("provider_rejected", message).technical_not_applied());
                }
                let external = match self.provider {
                    HarnessProvider::Codex => string(&f["result"]["turn"], "id")?,
                    HarnessProvider::Dsh => string(&f["result"], "messageId")?,
                    HarnessProvider::Pi
                    | HarnessProvider::Opencode
                    | HarnessProvider::Mcode
                    | HarnessProvider::Zcode
                    | HarnessProvider::ClaudeCode => {
                        unreachable!("separate event projector")
                    }
                };
                a.external = Some(external.clone());
                out.push(Obs::Admitted {
                    turn: a.turn.clone(),
                    message: if self.provider == HarnessProvider::Dsh {
                        Some(external.clone())
                    } else {
                        None
                    },
                    external_turn: if self.provider == HarnessProvider::Codex {
                        Some(external)
                    } else {
                        None
                    },
                });
                // Notifications can precede admission, and the whole completed turn may
                // arrive in this same drain. Replay them now, before later output;
                // waiting for another poll would discard output before consumption.
                for buffered in a.buffered.drain(..).rev() {
                    incoming.push_front(buffered);
                }
                continue;
            }
            if f.get("method").is_none() && a.wait.is_some_and(|id| f["id"] == id) {
                if f.get("error").is_some() {
                    return Err(a
                        .dsh
                        .failure(false, &a.limits)
                        .unwrap_or_else(|| err("blocked", "DSH 静止核对失败")));
                }
                if let Some((outcome, mut reason)) = a.terminal.take() {
                    a.limits.observe(&out);
                    if let Some(error) = a
                        .dsh
                        .failure(f["result"] == json!({}) && incoming.is_empty(), &a.limits)
                    {
                        // Keep all earlier receipts and the terminal in the original poll.
                        // Workflow observation reads typed failures from status events.
                        reason = error.code.clone();
                        out.push(provider_limit::refusal(&a.turn, &error)?);
                    }
                    a.done = true;
                    terminal = Some(Obs::Terminal {
                        turn: a.turn.clone(),
                        outcome,
                        reason,
                        quiescent: true,
                    });
                }
                continue;
            }
            let method = f["method"].as_str().unwrap_or("");
            let p = &f["params"];
            if self.provider == HarnessProvider::Dsh && f.get("id").is_some() {
                // Tool requests and interactions are not session.event notifications.
                a.dsh.invalidate();
            }
            if f.get("id").is_some() && !method.is_empty() {
                if a.external.is_none() {
                    require(a.buffered.len() < 256, "输入回执前交互过多")?;
                    a.buffered.push(f);
                    continue;
                }
                if (self.provider == HarnessProvider::Codex && method == "item/tool/call")
                    || (self.provider == HarnessProvider::Dsh && method == "devdesk/tool/call")
                {
                    let bound = (self.provider == HarnessProvider::Codex
                        && p["threadId"] == self.session
                        && p["turnId"].as_str() == a.external.as_deref())
                        || (self.provider == HarnessProvider::Dsh
                            && p["sessionId"] == self.session);
                    if !bound {
                        // Provider subthreads do not inherit the root manager's
                        // authority. Deny this request on its own connection;
                        // it must not stop the valid parent Turn or be admitted
                        // as a root business action.
                        let error = err(
                            "invalid_scope",
                            "动态工具仅授权原线程与轮次；请将所需平台操作交回原线程",
                        );
                        let result = if self.provider == HarnessProvider::Codex {
                            json!({"success":false,"contentItems":[{"type":"inputText","text":serde_json::to_string(&error).map_err(storage)?}]})
                        } else {
                            json!({"success":false,"error":error,"content":[]})
                        };
                        self.wire.send(&json!({"id":f["id"],"result":result}))?;
                        continue;
                    }
                    let key = serde_json::to_string(&f["id"]).map_err(storage)?;
                    self.requests.entry(key).or_insert(Request {
                        id: f["id"].clone(),
                        method: method.into(),
                        context_digest: None,
                        answered: false,
                    });
                    out.push(Obs::ToolCall {
                        turn: a.turn.clone(),
                        request: f["id"].clone(),
                        thread: self.session.clone(),
                        external_turn: a.external.clone().unwrap(),
                        call: p["callId"].as_str().unwrap_or("").into(),
                        tool: p["tool"].as_str().unwrap_or("").into(),
                        arguments: p["arguments"].clone(),
                        workspace_dir: self.workspace_dir.to_string_lossy().into_owned(),
                    });
                    continue;
                }
                self.interaction(a, &f, &mut out)?;
                continue;
            }
            let ours = match self.provider {
                HarnessProvider::Codex => p["threadId"] == self.session,
                HarnessProvider::Dsh => p["sessionId"] == self.session,
                HarnessProvider::Pi
                | HarnessProvider::Opencode
                | HarnessProvider::Mcode
                | HarnessProvider::Zcode
                | HarnessProvider::ClaudeCode => {
                    unreachable!("separate event projector")
                }
            };
            if self.provider == HarnessProvider::Codex && method == "account/rateLimits/updated" {
                a.limits.windows = p["rateLimits"].clone();
                continue;
            }
            if !ours {
                continue;
            }
            if a.external.is_none() {
                require(a.buffered.len() < 256, "原生输入回执前事件过多")?;
                a.buffered.push(f);
                continue;
            }
            a.serial += 1;
            match self.provider {
                HarnessProvider::Pi
                | HarnessProvider::Opencode
                | HarnessProvider::Mcode
                | HarnessProvider::Zcode
                | HarnessProvider::ClaudeCode => {
                    unreachable!("separate event projector")
                }
                HarnessProvider::Codex => {
                    if p["turnId"]
                        .as_str()
                        .is_some_and(|id| Some(id) != a.external.as_deref())
                    {
                        continue;
                    }
                    match method {
                        "thread/tokenUsage/updated"
                            if p["turnId"].as_str() == a.external.as_deref() =>
                        {
                            // No request ID in Codex usage notifications. Anchor each delta
                            // to its thread counter, never to poll/arrival order or token size.
                            // Invalid input is evidence of missing data, not a failed Turn.
                            let sample =
                                serde_json::from_value::<ModelUsage>(p["tokenUsage"].clone())
                                    .ok()
                                    .filter(|u| u.total.is_some());
                            let item = format!("codex:usage:{}", configuration_hash(&sample));
                            out.push(Obs::Message {
                                turn: a.turn.clone(),
                                key: format!("{}:{item}", a.turn),
                                content: serde_json::to_string(&sample).map_err(storage)?,
                                kind: ConversationEventKind::Usage,
                                mode: MessageMode::Full,
                                item,
                            });
                        }
                        "item/started" if p["item"]["type"] == "userMessage" => {
                            a.consumed = true;
                            out.push(Obs::Consumed {
                                turn: a.turn.clone(),
                                message: None,
                            });
                        }
                        "item/started"
                            if p["item"]["type"].as_str().is_some_and(|kind| {
                                !["agentMessage", "reasoning", "plan"].contains(&kind)
                            }) =>
                        {
                            let item = &p["item"];
                            let item_id = item["id"].as_str().unwrap_or("tool");
                            out.push(Obs::Message {
                                turn: a.turn.clone(),
                                key: format!("{}:{item_id}:started", a.turn),
                                content: serde_json::to_string(item).map_err(storage)?,
                                kind: ConversationEventKind::Tool,
                                mode: MessageMode::Full,
                                item: item_id.into(),
                            });
                        }
                        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                            let item = p["itemId"].as_str().unwrap_or("reasoning");
                            let delta = p["delta"].as_str().unwrap_or("");
                            if !delta.is_empty() {
                                out.push(Obs::Message {
                                    turn: a.turn.clone(),
                                    key: format!("{}:{item}:thinking:{}", a.turn, a.serial),
                                    content: delta.into(),
                                    kind: ConversationEventKind::Reasoning,
                                    mode: MessageMode::Delta,
                                    item: item.into(),
                                });
                            }
                        }
                        "item/agentMessage/delta" => {
                            let item = p["itemId"].as_str().unwrap_or("assistant");
                            out.push(Obs::Message {
                                turn: a.turn.clone(),
                                key: format!("{}:{item}:{}", a.turn, a.serial),
                                content: p["delta"].as_str().unwrap_or("").into(),
                                kind: ConversationEventKind::Assistant,
                                mode: MessageMode::Delta,
                                item: item.into(),
                            });
                        }
                        "item/completed" => {
                            let item = &p["item"];
                            if item["type"] == "userMessage" {
                                continue;
                            }
                            if item["type"] == "reasoning" {
                                let text = item["text"]
                                    .as_str()
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_owned)
                                    .or_else(|| {
                                        item["summary"].as_array().map(|parts| {
                                            parts
                                                .iter()
                                                .filter_map(|p| {
                                                    p.as_str().or_else(|| p["text"].as_str())
                                                })
                                                .collect::<Vec<_>>()
                                                .join("\n")
                                        })
                                    })
                                    .or_else(|| {
                                        item["content"].as_array().map(|parts| {
                                            parts
                                                .iter()
                                                .filter_map(|p| {
                                                    p.as_str().or_else(|| p["text"].as_str())
                                                })
                                                .collect::<Vec<_>>()
                                                .join("\n")
                                        })
                                    })
                                    .unwrap_or_default();
                                if !text.is_empty() {
                                    let item_id = item["id"].as_str().unwrap_or("reasoning");
                                    out.push(Obs::Message {
                                        turn: a.turn.clone(),
                                        key: format!("{}:{item_id}:thinking:complete", a.turn),
                                        content: text,
                                        kind: ConversationEventKind::Reasoning,
                                        mode: MessageMode::Full,
                                        item: item_id.into(),
                                    });
                                }
                                continue;
                            }
                            let kind = if item["type"] == "agentMessage" {
                                ConversationEventKind::Assistant
                            } else {
                                ConversationEventKind::Tool
                            };
                            let text = if kind == ConversationEventKind::Assistant {
                                item["text"].as_str().unwrap_or("").to_owned()
                            } else {
                                serde_json::to_string(item).map_err(storage)?
                            };
                            let item_id = item["id"].as_str().unwrap_or("item");
                            out.push(Obs::Message {
                                turn: a.turn.clone(),
                                key: format!("{}:{item_id}:complete", a.turn),
                                content: text,
                                kind,
                                mode: MessageMode::Full,
                                item: item_id.into(),
                            });
                        }
                        "error" => a.limits.error = p["error"].clone(),
                        "turn/completed" if p["turn"]["id"].as_str() == a.external.as_deref() => {
                            let status = p["turn"]["status"].as_str().unwrap_or("unknown");
                            let outcome = match status {
                                "completed" => ProviderTerminal::Completed,
                                "interrupted" => ProviderTerminal::Cancelled,
                                _ => ProviderTerminal::Failed,
                            };
                            // A completed native turn is itself a consumption proof for its acknowledged input.
                            if !a.consumed {
                                a.consumed = true;
                                out.push(Obs::Consumed {
                                    turn: a.turn.clone(),
                                    message: None,
                                });
                            }
                            a.done = true;
                            let mut reason = status.to_owned();
                            if outcome == ProviderTerminal::Failed {
                                a.limits.observe(&out);
                                if let Some(error) = codex_refusal(a, &p["turn"]["error"]) {
                                    reason = error.code.clone();
                                    out.push(provider_limit::refusal(&a.turn, &error)?);
                                }
                            }
                            terminal = Some(Obs::Terminal {
                                turn: a.turn.clone(),
                                outcome,
                                reason,
                                quiescent: true,
                            });
                        }
                        _ => {}
                    }
                }
                HarnessProvider::Dsh if method == "session.event" => {
                    let event = &p["event"];
                    let data = &event["data"];
                    a.dsh.observe(event, a.external.as_deref().unwrap());
                    match event["type"].as_str().unwrap_or("") {
                        "agent/inbox/spliced"
                            if data["inserted"].as_array().is_some_and(|items| {
                                items
                                    .iter()
                                    .any(|v| v["id"].as_str() == a.external.as_deref())
                            }) =>
                        {
                            a.consumed = true;
                            out.push(Obs::Consumed {
                                turn: a.turn.clone(),
                                message: a.external.clone(),
                            });
                        }
                        "assistant/message" if a.consumed => {
                            let usage = dsh_usage(data);
                            let item =
                                format!("dsh:usage:{}", configuration_hash(&data["message"]["id"]));
                            out.push(Obs::Message {
                                turn: a.turn.clone(),
                                key: format!("{}:{item}", a.turn),
                                content: serde_json::to_string(&usage).map_err(storage)?,
                                kind: ConversationEventKind::Usage,
                                mode: MessageMode::Full,
                                item,
                            });
                            let thinking = data["message"]["content"]
                                .as_array()
                                .map(|blocks| {
                                    blocks
                                        .iter()
                                        .filter(|b| {
                                            matches!(
                                                b["type"].as_str(),
                                                Some("reasoning" | "thinking")
                                            )
                                        })
                                        .filter_map(|b| {
                                            b["text"].as_str().or_else(|| b["thinking"].as_str())
                                        })
                                        .collect::<String>()
                                })
                                .unwrap_or_default();
                            let text = data["message"]["content"]
                                .as_array()
                                .map(|blocks| {
                                    blocks
                                        .iter()
                                        .filter(|b| b["type"] == "text")
                                        .filter_map(|b| b["text"].as_str())
                                        .collect::<String>()
                                })
                                .unwrap_or_default();
                            let item = data["message"]["id"]
                                .as_str()
                                .unwrap_or("assistant")
                                .to_owned();
                            if !thinking.is_empty() {
                                out.push(Obs::Message {
                                    turn: a.turn.clone(),
                                    key: format!("{}:{item}:thinking:{}", a.turn, a.serial),
                                    content: thinking,
                                    kind: ConversationEventKind::Reasoning,
                                    mode: MessageMode::Full,
                                    item: item.clone(),
                                });
                            }
                            out.push(Obs::Message {
                                turn: a.turn.clone(),
                                key: format!("{}:{item}:{}", a.turn, a.serial),
                                content: text,
                                kind: ConversationEventKind::Assistant,
                                mode: MessageMode::Full,
                                item,
                            });
                        }
                        "tool/call" | "tool/result" if a.consumed => {
                            let kind = event["type"].as_str().unwrap();
                            let call = data["callId"]
                                .as_str()
                                .or(data["message"]["callId"].as_str())
                                .unwrap_or("tool");
                            out.push(Obs::Message {
                                turn: a.turn.clone(),
                                key: format!("{}:{kind}:{call}:{}", a.turn, a.serial),
                                content: serde_json::to_string(data).map_err(storage)?,
                                kind: ConversationEventKind::Tool,
                                mode: MessageMode::Full,
                                item: format!("{kind}:{call}"),
                            });
                        }
                        "turn/end" if a.consumed => {
                            let reason = data["reason"]["kind"].as_str().unwrap_or("unknown");
                            a.terminal = Some((
                                if reason == "completed" {
                                    ProviderTerminal::Completed
                                } else {
                                    ProviderTerminal::Failed
                                },
                                reason.into(),
                            ));
                            if a.wait.is_none() {
                                a.wait =
                                    Some(self.wire.submit(
                                        "session/wait",
                                        json!({"sessionId":self.session}),
                                    )?);
                            }
                        }
                        _ => {}
                    }
                }
                HarnessProvider::Dsh => {
                    if method != "session.status"
                        || !matches!(p["status"].as_str(), Some("running" | "idle"))
                    {
                        a.dsh.invalidate();
                    }
                }
            }
        }
        if self.provider == HarnessProvider::Codex
            && out
                .iter()
                .any(|observation| matches!(observation, Obs::ToolCall { .. }))
            && !out
                .iter()
                .any(|observation| matches!(observation, Obs::Admitted { .. }))
        {
            // A later tool batch must carry the input acknowledged by this
            // original worker, even if its earlier admission is still absent
            // from the local projection. Core still rejects changed identities.
            out.insert(
                0,
                Obs::Admitted {
                    turn: a.turn.clone(),
                    message: None,
                    external_turn: a.external.clone(),
                },
            );
        }
        if terminal.is_some() && self.provider == HarnessProvider::Codex {
            out.extend(codex_history::unreported(self, a));
        }
        out.extend(terminal);
        Ok(out)
    }
    pub(super) fn interaction(
        &mut self,
        a: &Activity,
        f: &Value,
        out: &mut Vec<Obs>,
    ) -> Result<()> {
        let method = f["method"].as_str().unwrap_or("");
        let p = &f["params"];
        let is_question = matches!(method, "item/tool/requestUserInput" | "user-question/ask");
        let is_approval = matches!(
            method,
            "item/commandExecution/requestApproval"
                | "item/fileChange/requestApproval"
                | "approval/request"
        );
        if is_approval
            && self
                .permissions
                .as_ref()
                .is_some_and(|p| p.approval == ApprovalPolicy::Never)
        {
            let result = if self.provider == HarnessProvider::Codex {
                json!({"decision":"decline"})
            } else {
                json!({"outcome":"rejected"})
            };
            return self.wire.respond(&f["id"], result);
        }
        let scope = if self.provider == HarnessProvider::Codex {
            p["threadId"].as_str()
        } else {
            p["sessionId"].as_str()
        };
        if (!is_question && !is_approval)
            || scope.is_some_and(|s| s != self.session)
            || (self.provider == HarnessProvider::Codex
                && p["turnId"]
                    .as_str()
                    .is_some_and(|id| a.external.as_deref() != Some(id)))
            || !p["grantRoot"].is_null()
        {
            return self.wire.send(&json!({"id":f["id"],"error":{"code":-32601,"message":"Unsupported or foreign request"}}));
        }
        if p["questions"].as_array().is_some_and(|questions| {
            questions
                .iter()
                .any(|q| q["isSecret"] == true || q["intent"]["kind"] == "approval")
        }) {
            return self.wire.send(&json!({"id":f["id"],"error":{"code":-32602,"message":"Secret or persistent permission questions are outside this conversation policy; use the dedicated credential/settings flow"}}));
        }
        let key = serde_json::to_string(&f["id"]).map_err(storage)?;
        if self.requests.contains_key(&key) {
            return Ok(());
        }
        let questions = p["questions"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|q| InteractionQuestion {
                        id: q["id"].as_str().unwrap_or("").into(),
                        question: q["question"]
                            .as_str()
                            .or(q["header"].as_str())
                            .unwrap_or("")
                            .into(),
                        detail: q["detail"].as_str().map(str::to_string),
                        multi_select: q["multiSelect"].as_bool().unwrap_or(false),
                        intent: q.get("intent").cloned(),
                        option_descriptions: q["options"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|option| {
                                Some((
                                    option["label"].as_str()?.to_owned(),
                                    option["description"].as_str()?.to_owned(),
                                ))
                            })
                            .collect(),
                        options: q["options"]
                            .as_array()
                            .map(|o| {
                                o.iter()
                                    .filter_map(|v| v.as_str().or(v["label"].as_str()))
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.requests.insert(
            key.clone(),
            Request {
                id: f["id"].clone(),
                method: method.into(),
                context_digest: None,
                answered: false,
            },
        );
        out.push(Obs::Interaction {
            turn: a.turn.clone(),
            request: key,
            kind: if is_question {
                InteractionKind::AgentQuestion
            } else {
                InteractionKind::ToolApproval
            },
            questions,
            tool: p["command"]
                .as_str()
                .or(p["toolName"].as_str())
                .map(str::to_owned),
            reason: p["reason"]
                .as_str()
                .unwrap_or("Runtime requests a user decision")
                .into(),
        });
        Ok(())
    }
    pub(super) fn answer_tool(&mut self, request: &Value, receipt: &ToolReceipt) -> Result<()> {
        if let Some(acp) = &self.acp {
            require(
                request["kind"] == "bridge" && request["operation"] == self.operation,
                "MCP 回执 worker 不符",
            )?;
            return acp.bridge.answer(
                &string(request, "turn")?,
                &string(request, "call_id")?,
                receipt,
            );
        }
        if self.provider.traits().tool_transport == ToolTransport::UiDialog {
            return pi::answer_tool(self, request, receipt);
        }
        if self.claude.is_some() {
            return claude_tools::answer_tool(self, request, receipt);
        }
        let key = serde_json::to_string(request).map_err(storage)?;
        let entry = self
            .requests
            .get_mut(&key)
            .ok_or_else(|| err("needs_reconciliation", "工具请求连接已丢失"))?;
        require(
            ["item/tool/call", "devdesk/tool/call"].contains(&entry.method.as_str()),
            "请求类型不符",
        )?;
        if entry.answered {
            return Ok(());
        }
        if self.provider == HarnessProvider::Dsh {
            self.wire.respond(request, dsh_tool_reply(receipt))?;
            entry.answered = true;
            return Ok(());
        }
        let mut content:Vec<Value>=receipt.content.iter().map(|v|match v["type"].as_str(){Some("text")=>json!({"type":"inputText","text":v["text"]}),Some("image")=>json!({"type":"inputImage","imageUrl":format!("data:{};base64,{}",v["mimeType"].as_str().unwrap_or("image/png"),v["data"].as_str().unwrap_or(""))}),Some("audio")=>json!({"type":"inputAudio","audioUrl":format!("data:{};base64,{}",v["mimeType"].as_str().unwrap_or("audio/wav"),v["data"].as_str().unwrap_or(""))}),_=>json!({"type":"inputText","text":serde_json::to_string(v).unwrap()})}).collect();
        if let Some(value) = &receipt.structured_content {
            let serialized = serde_json::to_string(value).map_err(storage)?;
            if !content
                .iter()
                .any(|item| item["type"] == "inputText" && item["text"] == serialized)
            {
                content.push(json!({"type":"inputText","text":serialized}));
            }
        }
        self.wire.respond(
            request,
            json!({"success":receipt.success,"contentItems":content}),
        )?;
        entry.answered = true;
        Ok(())
    }
    pub(super) fn answer(&mut self, i: &PendingInteraction) -> Result<()> {
        if self.acp.is_some() {
            return acp::answer(self, i);
        }
        if matches!(i.answer, Some(InteractionAnswer::ToolApproval { .. }))
            && self
                .permissions
                .as_ref()
                .is_some_and(|p| p.approval == ApprovalPolicy::Never)
        {
            return Err(err("permission_denied", "冻结 Permission 禁止审批授权"));
        }
        if self.provider.traits().tool_transport == ToolTransport::UiDialog {
            return pi::answer(self, i);
        }
        if self.claude.is_some() {
            claude_tools::answer(self, i)?;
            if let Some(a) = &mut self.activity {
                a.deadline = std::time::Instant::now() + a.budget;
            }
            return Ok(());
        }
        let req = self
            .requests
            .get_mut(&i.external_request)
            .ok_or_else(|| err("needs_reconciliation", "原始交互连接已丢失，不能伪造应答"))?;
        if req.answered {
            return Ok(());
        }
        let answer = i
            .answer
            .as_ref()
            .ok_or_else(|| err("blocked", "回答意图尚未保存"))?;
        let value = match answer {
            InteractionAnswer::ToolApproval { outcome } => {
                let decision = match outcome {
                    ApprovalDecision::AllowedOnce => "accept",
                    ApprovalDecision::Rejected => "decline",
                    ApprovalDecision::Cancelled => "cancel",
                };
                if self.provider == HarnessProvider::Codex {
                    json!({"decision":decision})
                } else {
                    json!({"outcome":match outcome{ApprovalDecision::AllowedOnce=>"allowed-once",ApprovalDecision::Rejected=>"rejected",ApprovalDecision::Cancelled=>"cancelled"}})
                }
            }
            InteractionAnswer::UserQuestions { answers, cancelled } => {
                if self.provider == HarnessProvider::Dsh {
                    if *cancelled {
                        json!({"cancelled":true})
                    } else {
                        json!({"answers":answers})
                    }
                } else {
                    let mut map = serde_json::Map::new();
                    for a in answers {
                        let mut texts = a.selected.clone();
                        if let Some(custom) = &a.custom {
                            texts.push(custom.clone())
                        }
                        map.insert(a.id.clone(), json!({"answers":texts}));
                    }
                    json!({"answers":map})
                }
            }
        };
        let _ = &req.method;
        req.answered = true;
        if let Some(a) = &mut self.activity {
            a.deadline = std::time::Instant::now() + a.budget;
        }
        self.wire.send(&json!({"id":req.id,"result":value}))
    }
}

#[test]
fn dsh_metering_requires_exact_delta_and_cache_split() {
    let mut data = json!({"message":{"id":"example"},"usage":{"cacheReadTokens":128,"inputTokens":14411,"outputTokens":1550,"totalTokens":16089}});
    let sample = dsh_usage(&data).unwrap();
    assert_eq!(sample.last.input_tokens, 14539);
    assert_eq!(sample.last.cached_input_tokens, 128);
    assert_eq!(sample.last.total_tokens, 16089);
    assert!(sample.total.is_none());
    data["usage"]["totalTokens"] = json!(15961);
    assert!(dsh_usage(&data).is_none());
    data["usage"]["cacheReadTokens"] = json!(0);
    assert!(dsh_usage(&data).is_some());
    data["message"]["id"] = Value::Null;
    assert!(dsh_usage(&data).is_none());
}

#[cfg(test)]
mod dsh_diagnostics {
    use super::*;
    #[test]
    fn dsh_sees_missing_field_without_changing_the_recorded_failure() {
        let error = json!({"issuer":"kernel_platform","error":{"code":"domain_contract","message":"缺少必填字段 acceptance"}});
        let receipt = ToolReceipt {
            invocation_id: "validation".into(),
            success: false,
            content: vec![],
            structured_content: None,
            remote_effect: "not_applied".into(),
            error: Some(error.clone()),
            origin: Origin::External,
        };
        let result = dsh_tool_reply(&receipt);
        assert_eq!(result["error"]["message"], "缺少必填字段 acceptance");
        assert_eq!(result["error"]["code"], "domain_contract");
        assert_eq!(result["error"]["error"], error["error"]);
        assert_eq!(receipt.error, Some(error));
    }
}
