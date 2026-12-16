//! Bounded JSONL transport. Managed workers journal sanitized frames before exposing receipts.
use super::*;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

const FRAME_LIMIT: usize = 1024 * 1024;
const LARGE_FRAME_LIMIT: usize = 16 * FRAME_LIMIT;

// Inspect the envelope before allocating a large JSON tree. Only a pending
// resume or a managed Codex command's output string can exceed FRAME_LIMIT.
#[derive(serde::Deserialize)]
struct LargeFrame<'a> {
    id: Option<u64>,
    method: Option<&'a str>,
    #[serde(borrow)]
    params: Option<CommandParams<'a>>,
}
#[derive(serde::Deserialize)]
struct CommandParams<'a> {
    #[serde(borrow)]
    item: CommandItem<'a>,
}
#[derive(serde::Deserialize)]
struct CommandItem<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(rename = "aggregatedOutput", borrow)]
    output: &'a serde_json::value::RawValue,
}

fn decode_frame(
    bytes: &[u8],
    resumes: &Mutex<HashSet<u64>>,
    managed_codex: bool,
) -> Option<(Value, bool)> {
    let pending = |id| resumes.lock().is_ok_and(|ids| ids.contains(&id));
    if bytes.len() > LARGE_FRAME_LIMIT {
        return None;
    }
    if bytes.len() > FRAME_LIMIT {
        let header: LargeFrame = serde_json::from_slice(bytes).ok()?;
        match (header.method, header.id) {
            (None, Some(id)) if pending(id) => (),
            (Some("item/completed"), None) if managed_codex => {
                let item = header.params?.item;
                if item.kind != "commandExecution"
                    || !item.output.get().starts_with('"')
                    || bytes.len() - item.output.get().len() > FRAME_LIMIT - 256
                {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let frame: Value = serde_json::from_slice(bytes).ok()?;
    let resume = frame.get("method").is_none() && frame["id"].as_u64().is_some_and(pending);
    if bytes.len() > FRAME_LIMIT && !resume {
        let p = &frame["params"];
        if !managed_codex
            // Never let another driver's stream handling intercept the command
            // before its output has been recorded.
            || frame.as_object()?.keys().any(|k| !matches!(k.as_str(), "method" | "params" | "jsonrpc"))
            || frame.get("jsonrpc").is_some_and(|v| v!="2.0")
            || p.get("delta").is_some()
            || frame["method"] != "item/completed"
            || p["item"]["type"] != "commandExecution"
            || !p["item"]["aggregatedOutput"].is_string()
            || [&p["threadId"], &p["turnId"], &p["item"]["id"]]
                .iter()
                .any(|id| id.as_str().is_none_or(|s| s.trim().is_empty()))
        {
            return None;
        }
    }
    Some((frame, resume))
}

struct Journal {
    file: Mutex<File>,
    timing: Option<performance::NativeProtocolTiming>,
    secrets: Vec<String>,
    private_requests: Mutex<HashSet<u64>>,
    stream_tails: Mutex<HashMap<String, String>>,
    command_outputs: Option<crate::native_command_output::CommandOutputs>,
}
impl Journal {
    fn sanitize(&self, value: &Value, parent: &str) -> Value {
        if parent.eq_ignore_ascii_case("headers") {
            return self.sanitize_headers(value);
        }
        self.sanitize_value(value, parent)
    }

    fn sanitize_headers(&self, value: &Value) -> Value {
        fn sensitive(name: &str) -> bool {
            let name = name.to_ascii_lowercase();
            [
                "authorization",
                "token",
                "api-key",
                "api_key",
                "apikey",
                "secret",
            ]
            .iter()
            .any(|part| name.contains(part))
        }

        match value {
            Value::Object(headers) => Value::Object(
                headers
                    .iter()
                    .map(|(name, value)| {
                        let value = if sensitive(name) {
                            json!("[redacted]")
                        } else {
                            self.sanitize_value(value, name)
                        };
                        (name.clone(), value)
                    })
                    .collect(),
            ),
            Value::Array(headers) => Value::Array(
                headers
                    .iter()
                    .map(|header| {
                        let mut sanitized = self.sanitize_value(header, "header");
                        if header["name"].as_str().is_some_and(sensitive)
                            && let Some(value) = sanitized.get_mut("value")
                        {
                            *value = json!("[redacted]");
                        }
                        sanitized
                    })
                    .collect(),
            ),
            _ => self.sanitize_value(value, "header"),
        }
    }

    fn sanitize_value(&self, value: &Value, parent: &str) -> Value {
        match value {
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, value)| {
                        let lower = key.to_ascii_lowercase();
                        let sensitive = [
                            "apikey",
                            "api_key",
                            "access_token",
                            "refresh_token",
                            "id_token",
                            "authorization",
                            "accesstoken",
                            "refreshtoken",
                            "idtoken",
                            "password",
                            "secret",
                            "token",
                            "authurl",
                            "verificationurl",
                        ]
                        .contains(&lower.as_str())
                            || (parent == "error" && lower == "message");
                        (
                            key.clone(),
                            if sensitive {
                                json!("[redacted]")
                            } else {
                                self.sanitize(value, key)
                            },
                        )
                    })
                    .collect(),
            ),
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| self.sanitize(v, parent)).collect())
            }
            Value::String(text) => {
                let mut text = text.clone();
                for secret in &self.secrets {
                    if !secret.is_empty() {
                        text = text.replace(secret, "[redacted]");
                    }
                }
                Value::String(text)
            }
            other => other.clone(),
        }
    }
    fn redact_delta(&self, key: String, delta: &str) -> Result<Option<Value>> {
        let mut tails = self.stream_tails.lock().map_err(storage)?;
        require(
            tails.len() < 64 || tails.contains_key(&key),
            "流式项目超过限制",
        )?;
        let raw = tails.entry(key).or_default();
        raw.push_str(delta);
        let retain = self
            .secrets
            .iter()
            .map(|secret| secret.len())
            .max()
            .unwrap_or(0);
        let mut cut = raw.len().saturating_sub(retain);
        while !raw.is_char_boundary(cut) {
            cut -= 1;
        }
        for secret in self.secrets.iter().filter(|secret| !secret.is_empty()) {
            for (start, _) in raw.match_indices(secret) {
                if start < cut && start + secret.len() > cut {
                    cut = start;
                }
            }
        }
        if cut == 0 {
            return Ok(None);
        }
        let text = raw[..cut].to_owned();
        raw.drain(..cut);
        Ok(Some(self.sanitize(&json!(text), "delta")))
    }
    fn inbound(&self, frame: Value) -> Result<Option<Value>> {
        let method = frame["method"].as_str().unwrap_or("");
        let codex_delta = matches!(
            method,
            "item/agentMessage/delta"
                | "item/reasoning/summaryTextDelta"
                | "item/reasoning/textDelta"
        );
        let pi_delta = frame["type"] == "message_update"
            && matches!(
                frame["assistantMessageEvent"]["type"].as_str(),
                Some("text_delta" | "thinking_delta")
            );
        if codex_delta || pi_delta {
            let params = if pi_delta {
                &frame["assistantMessageEvent"]
            } else {
                &frame["params"]
            };
            let key = if pi_delta {
                if frame["assistantMessageEvent"]["type"] == "thinking_delta" {
                    "pi-thinking".into()
                } else {
                    "pi-assistant".into()
                }
            } else {
                serde_json::to_string(&json!([
                    method,
                    params["threadId"],
                    params["turnId"],
                    params["itemId"]
                ]))
                .map_err(storage)?
            };
            let Some(text) = self.redact_delta(key, params["delta"].as_str().unwrap_or(""))? else {
                return Ok(None);
            };
            let mut clean = self.sanitize(&frame, "");
            clean[if pi_delta {
                "assistantMessageEvent"
            } else {
                "params"
            }]["delta"] = text;
            return Ok(Some(clean));
        }
        if method == "session/update"
            && matches!(
                frame["params"]["update"]["sessionUpdate"].as_str(),
                Some("agent_message_chunk" | "agent_thought_chunk")
            )
            && let Some(raw_text) = frame["params"]["update"]["content"]["text"].as_str()
        {
            let update_kind = frame["params"]["update"]["sessionUpdate"]
                .as_str()
                .unwrap_or("");
            let key = format!(
                "acp:{}:{update_kind}",
                frame["params"]["sessionId"].as_str().unwrap_or("")
            );
            let Some(text) = self.redact_delta(key, raw_text)? else {
                return Ok(None);
            };
            let mut clean = self.sanitize(&frame, "");
            clean["params"]["update"]["content"]["text"] = text;
            return Ok(Some(clean));
        }
        if frame["type"] == "message_end" && frame["message"]["role"] == "assistant" {
            let mut tails = self.stream_tails.lock().map_err(storage)?;
            tails.remove("pi-assistant");
            tails.remove("pi-thinking");
        }
        if method == "item/completed" {
            let p = &frame["params"];
            let mut tails = self.stream_tails.lock().map_err(storage)?;
            for delta_method in [
                "item/agentMessage/delta",
                "item/reasoning/summaryTextDelta",
                "item/reasoning/textDelta",
            ] {
                let key = serde_json::to_string(&json!([
                    delta_method,
                    p["threadId"],
                    p["turnId"],
                    p["item"]["id"]
                ]))
                .map_err(storage)?;
                tails.remove(&key);
            }
        }
        if frame.get("method").is_none()
            || (method == "session/update"
                && matches!(
                    frame["params"]["update"]["sessionUpdate"].as_str(),
                    Some("tool_call" | "tool_call_update")
                ))
        {
            self.stream_tails
                .lock()
                .map_err(storage)?
                .retain(|k, _| !k.starts_with("acp:"));
        }
        let mut clean = self.sanitize(&frame, "");
        if let Some(outputs) = &self.command_outputs {
            outputs.record(&clean)?;
        }
        if clean["params"]["delta"].is_string() {
            clean["params"]["delta"] =
                json!("[tool stream delta omitted; sanitized final item retained]");
        }
        Ok(Some(clean))
    }
    fn append(&self, direction: &str, frame: &Value) -> Result<()> {
        let private_method = frame["method"]
            .as_str()
            .is_some_and(|m| m.starts_with("account/") || m.starts_with("auth/"));
        if direction == "out" && private_method {
            if let Some(id) = frame["id"].as_u64() {
                self.private_requests.lock().map_err(storage)?.insert(id);
            }
            return Ok(());
        }
        if private_method {
            return Ok(());
        }
        if direction == "in"
            && frame["method"].is_null()
            && frame["id"].as_u64().is_some_and(|id| {
                self.private_requests
                    .lock()
                    .is_ok_and(|mut set| set.remove(&id))
            })
        {
            return Ok(());
        }
        let mut frame = frame.clone();
        if frame["type"] == "message_update" && frame["assistantMessageEvent"].is_object() {
            frame["assistantMessageEvent"] = json!({"type":frame["assistantMessageEvent"]["type"],"content":"[stream delta omitted]"});
            if let Some(object) = frame.as_object_mut() {
                object.remove("message");
            }
        }
        if frame["type"] == "extension_ui_request"
            && frame["title"]
                .as_str()
                .is_some_and(|title| title.starts_with("devdesk.tool_call.v1 "))
        {
            frame["title"] = json!("devdesk.tool_call.v1 [arguments omitted]");
        }
        if frame["method"] == "session/update"
            && let Some(update) = frame
                .get_mut("params")
                .and_then(|params| params.get_mut("update"))
        {
            match update["sessionUpdate"].as_str() {
                Some("tool_call" | "tool_call_update") => {
                    // ACP echoes MCP arguments and results here. Core retains the
                    // authoritative tool receipt through the bridge.
                    *update = json!({
                        "sessionUpdate": update["sessionUpdate"],
                        "toolCallId": update["toolCallId"],
                        "kind": update["kind"],
                        "status": update["status"],
                    });
                }
                Some("agent_message_chunk" | "agent_thought_chunk" | "user_message_chunk") => {
                    update["content"] = json!({"omitted":"stream delta"});
                }
                _ => {}
            }
        } else if frame["method"] == "session/request_permission"
            && let Some(call) = frame
                .get_mut("params")
                .and_then(|params| params.get_mut("toolCall"))
        {
            *call = json!({"toolCallId": call["toolCallId"], "kind": call["kind"]});
        }
        // Raw deltas can split a secret across frames. Retain their boundaries, not reconstructable text.
        if frame["params"]["delta"].is_string() {
            frame["params"]["delta"] =
                json!("[stream delta omitted; sanitized final item retained]");
        }
        if frame["params"]["event"]["type"]
            .as_str()
            .is_some_and(|t| t.ends_with("/delta"))
        {
            frame["params"]["event"]["data"] = json!({"omitted":"stream delta"});
        }
        let frame = self.sanitize(&frame, "");
        let mut bytes =
            serde_json::to_vec(&json!({"direction":direction,"frame":frame})).map_err(storage)?;
        bytes.push(b'\n');
        let mut file = self.file.lock().map_err(storage)?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_data())
            .map_err(storage)
    }
}

type WriteRequest = (Vec<u8>, SyncSender<bool>);

const STREAM_BATCH_FLUSH_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Default)]
struct AgentMessageBatch {
    pending: Option<Value>,
    started: Option<Instant>,
}
impl AgentMessageBatch {
    fn delta_text(frame: &Value) -> Option<&str> {
        let method = frame["method"].as_str().unwrap_or("");
        if matches!(
            method,
            "item/agentMessage/delta"
                | "item/reasoning/summaryTextDelta"
                | "item/reasoning/textDelta"
        ) {
            return frame["params"]["delta"].as_str();
        }
        if frame["type"] == "message_update"
            && matches!(
                frame["assistantMessageEvent"]["type"].as_str(),
                Some("text_delta" | "thinking_delta")
            )
        {
            return frame["assistantMessageEvent"]["delta"].as_str();
        }
        if method == "session/update"
            && matches!(
                frame["params"]["update"]["sessionUpdate"].as_str(),
                Some("agent_message_chunk" | "agent_thought_chunk")
            )
        {
            return frame["params"]["update"]["content"]["text"].as_str();
        }
        None
    }
    fn delta_text_mut(frame: &mut Value) -> Option<&mut String> {
        let method = frame["method"].as_str().unwrap_or("");
        if matches!(
            method,
            "item/agentMessage/delta"
                | "item/reasoning/summaryTextDelta"
                | "item/reasoning/textDelta"
        ) {
            return match &mut frame["params"]["delta"] {
                Value::String(text) => Some(text),
                _ => None,
            };
        }
        if frame["type"] == "message_update"
            && matches!(
                frame["assistantMessageEvent"]["type"].as_str(),
                Some("text_delta" | "thinking_delta")
            )
        {
            return match &mut frame["assistantMessageEvent"]["delta"] {
                Value::String(text) => Some(text),
                _ => None,
            };
        }
        if method == "session/update"
            && matches!(
                frame["params"]["update"]["sessionUpdate"].as_str(),
                Some("agent_message_chunk" | "agent_thought_chunk")
            )
        {
            return match &mut frame["params"]["update"]["content"]["text"] {
                Value::String(text) => Some(text),
                _ => None,
            };
        }
        None
    }
    fn same_stream(pending: &Value, frame: &Value) -> bool {
        if pending["method"] != frame["method"] || pending["type"] != frame["type"] {
            return false;
        }
        if pending["type"] == "message_update" {
            return pending["assistantMessageEvent"]["type"]
                == frame["assistantMessageEvent"]["type"]
                && pending["assistantMessageEvent"]["contentIndex"]
                    == frame["assistantMessageEvent"]["contentIndex"];
        }
        if pending["method"] == "session/update" {
            return pending["params"]["sessionId"] == frame["params"]["sessionId"]
                && pending["params"]["update"]["sessionUpdate"]
                    == frame["params"]["update"]["sessionUpdate"];
        }
        ["threadId", "turnId", "itemId"]
            .iter()
            .all(|key| pending["params"][key] == frame["params"][key])
    }
    fn push(&mut self, frame: Value) -> Vec<Value> {
        let delta = Self::delta_text(&frame);
        let expired = self
            .started
            .is_some_and(|started| started.elapsed() >= STREAM_BATCH_FLUSH_INTERVAL);
        if let (Some(pending), Some(delta)) = (self.pending.as_mut(), delta)
            && !expired
            && Self::same_stream(pending, &frame)
            && let Some(text) = Self::delta_text_mut(pending)
            && text.len() + delta.len() <= 4096
        {
            text.push_str(delta);
            return vec![];
        }
        let mut ready: Vec<_> = self.pending.take().into_iter().collect();
        self.started = None;
        if delta.is_some() {
            self.pending = Some(frame);
            self.started = Some(Instant::now());
        } else {
            ready.push(frame);
        }
        ready
    }
    fn finish(&mut self) -> Option<Value> {
        self.started = None;
        self.pending.take()
    }
}

pub(crate) struct JsonlProcess {
    child: Child,
    input: Option<SyncSender<WriteRequest>>,
    reader: Option<std::thread::JoinHandle<()>>,
    writer: Option<std::thread::JoinHandle<()>>,
    frames: Receiver<(Value, usize)>,
    queued: Arc<AtomicUsize>,
    resume_replies: Arc<Mutex<HashSet<u64>>>,
    failed: Arc<AtomicBool>,
    next: u64,
    journal: Option<Arc<Journal>>,
    capture: bool,
    pending: VecDeque<Value>,
    rpc2: bool,
    pi_rpc: bool,
    pub login_completed: Option<(String, bool)>,
}
impl JsonlProcess {
    pub fn spawn(command: Command) -> Result<Self> {
        Self::spawn_inner(command, None, vec![], None, false)
    }
    #[cfg(test)]
    pub fn managed(command: Command, journal: &Path, secrets: Vec<String>) -> Result<Self> {
        Self::spawn_inner(command, Some(journal), secrets, None, true)
    }
    pub fn managed_with_wakeup(
        command: Command,
        journal: &Path,
        secrets: Vec<String>,
        wakeup: Arc<dyn Fn() + Send + Sync>,
        codex: bool,
    ) -> Result<Self> {
        Self::spawn_inner(command, Some(journal), secrets, Some(wakeup), codex)
    }
    fn spawn_inner(
        mut command: Command,
        path: Option<&Path>,
        secrets: Vec<String>,
        wakeup: Option<Arc<dyn Fn() + Send + Sync>>,
        codex: bool,
    ) -> Result<Self> {
        let journal = if let Some(path) = path {
            reject_symlink(path)?;
            let mut options = OpenOptions::new();
            options.append(true).create(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            Some(Arc::new(Journal {
                file: Mutex::new(options.open(path).map_err(storage)?),
                command_outputs: Some(crate::native_command_output::CommandOutputs::open(path)?),
                timing: performance::NativeProtocolTiming::new(path),
                secrets,
                private_requests: Mutex::new(HashSet::new()),
                stream_tails: Mutex::new(HashMap::new()),
            }))
        } else {
            None
        };
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_remove("OPENAI_API_KEY")
            .env_remove("DEEPSEEK_API_KEY")
            .env_remove("ZAI_CODING_CN_API_KEY")
            .env_remove("MINIMAX_CN_API_KEY")
            .env_remove("ZAI_API_KEY")
            .env_remove("MINIMAX_API_KEY")
            .env_remove("OLLAMA_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("ANTHROPIC_AUTH_TOKEN")
            .spawn()
            .map_err(|e| err("provider_unavailable", format!("无法启动协议 worker: {e}")))?;
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let failed = Arc::new(AtomicBool::new(false));
        let (input, writes) = mpsc::sync_channel::<WriteRequest>(8);
        let signal = failed.clone();
        let writer = std::thread::spawn(move || {
            while let Ok((bytes, receipt)) = writes.recv() {
                let ok = stdin.write_all(&bytes).and_then(|_| stdin.flush()).is_ok();
                let _ = receipt.send(ok);
                if !ok {
                    signal.store(true, Ordering::Release);
                    break;
                }
            }
        });
        let (tx, frames) = mpsc::sync_channel(4096);
        let queued = Arc::new(AtomicUsize::new(0));
        let resume_replies = Arc::new(Mutex::new(HashSet::<u64>::new()));
        let expected_resumes = resume_replies.clone();
        let budget = queued.clone();
        let signal = failed.clone();
        let log = journal.clone();
        let reader = std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut batch = AgentMessageBatch::default();
            let enqueue = |frame: Value| {
                let cost = serde_json::to_vec(&frame)
                    .map(|bytes| bytes.len().saturating_mul(4))
                    .unwrap_or(8 * 1024 * 1024);
                if budget
                    .fetch_add(cost, Ordering::AcqRel)
                    .saturating_add(cost)
                    > 8 * 1024 * 1024
                {
                    budget.fetch_sub(cost, Ordering::AcqRel);
                    signal.store(true, Ordering::Release);
                    return false;
                }
                if tx.try_send((frame, cost)).is_err() {
                    budget.fetch_sub(cost, Ordering::AcqRel);
                    signal.store(true, Ordering::Release);
                    return false;
                }
                if let Some(wakeup) = &wakeup {
                    wakeup();
                }
                true
            };
            loop {
                let mut bytes = Vec::new();
                let read = reader
                    .by_ref()
                    .take(LARGE_FRAME_LIMIT as u64 + 1)
                    .read_until(b'\n', &mut bytes);
                if !matches!(read, Ok(1..)) {
                    break;
                }
                let observed = log
                    .as_ref()
                    .and_then(|log| log.timing.as_ref())
                    .map(|_| performance::NativeProtocolTiming::observed());
                let Some((frame, resume_reply)) =
                    decode_frame(&bytes, &expected_resumes, codex && log.is_some())
                else {
                    signal.store(true, Ordering::Release);
                    break;
                };
                if let Some(timing) = log.as_ref().and_then(|log| log.timing.as_ref()) {
                    timing.request(&frame, observed.unwrap());
                }
                if log
                    .as_ref()
                    .is_some_and(|log| log.append("in", &frame).is_err())
                {
                    signal.store(true, Ordering::Release);
                    break;
                }
                let mut frame = if let Some(log) = &log {
                    match log.inbound(frame) {
                        Ok(Some(frame)) => frame,
                        Ok(None) => continue,
                        Err(_) => {
                            signal.store(true, Ordering::Release);
                            break;
                        }
                    }
                } else {
                    frame
                };
                if resume_reply {
                    if let Some(id) = frame["id"].as_u64()
                        && let Ok(mut ids) = expected_resumes.lock()
                    {
                        ids.remove(&id);
                    }
                    // The provider restores its history itself. Our caller needs
                    // thread metadata, not another queued copy of every old turn.
                    // The complete sanitized response was journaled above.
                    if let Some(thread) = frame
                        .pointer_mut("/result/thread")
                        .and_then(Value::as_object_mut)
                    {
                        thread.remove("turns");
                    }
                }
                if bytes.len() > FRAME_LIMIT && !resume_reply {
                    // Both the journal and the immutable command file are durable
                    // and sanitized at this point. Never queue another large copy.
                    let key = crate::native_command_output::output_key(&frame);
                    let item = &mut frame["params"]["item"];
                    let size = item["aggregatedOutput"].as_str().unwrap().len();
                    item["aggregatedOutput"] =
                        json!(format!("[{size} sanitized bytes in {key}.json]"));
                }
                // Keep bounded memory while avoiding a frame-count overflow when a
                // valid evidence delivery arrives as thousands of tiny text deltas.
                // Journal/sanitize first, and flush before every other frame so
                // terminal receipts and interleaved items keep their exact order.
                for frame in batch.push(frame) {
                    if !enqueue(frame) {
                        return;
                    }
                }
            }
            if !signal.load(Ordering::Acquire)
                && let Some(frame) = batch.finish()
            {
                enqueue(frame);
            }
        });
        Ok(Self {
            child,
            input: Some(input),
            reader: Some(reader),
            writer: Some(writer),
            frames,
            queued,
            resume_replies,
            failed,
            next: 1,
            capture: journal.is_some(),
            journal,
            pending: VecDeque::new(),
            rpc2: false,
            pi_rpc: false,
            login_completed: None,
        })
    }
    pub fn rpc2(&mut self) {
        self.rpc2 = true;
    }
    pub fn pi_initial_state(&mut self) -> Result<Value> {
        // Installation verification and real sessions both cold-start Pi.
        // Wait for the first reply without issuing another RPC on timeout.
        self.pi_rpc = true;
        self.request_for("get_state", json!({}), Duration::from_secs(90))
    }
    pub fn send(&mut self, value: &Value) -> Result<()> {
        require(!self.failed.load(Ordering::Acquire), "协议连接已失效")?;
        let mut value = value.clone();
        if self.rpc2 {
            value["jsonrpc"] = json!("2.0");
        }
        if let Some(log) = &self.journal {
            log.append("out", &value)?;
        }
        let mut bytes = serde_json::to_vec(&value).map_err(storage)?;
        require(bytes.len() <= 1024 * 1024, "协议输入超出限制")?;
        bytes.push(b'\n');
        let (tx, receipt) = mpsc::sync_channel(1);
        self.input
            .as_ref()
            .ok_or_else(|| err("needs_reconciliation", "协议已关闭"))?
            .try_send((bytes, tx))
            .map_err(|_| err("needs_reconciliation", "协议发送队列不可用；禁止重发输入"))?;
        match receipt.recv_timeout(Duration::from_secs(5)) {
            Ok(true) => {
                if let Some(timing) = self.journal.as_ref().and_then(|log| log.timing.as_ref()) {
                    timing.reply(&value);
                }
                Ok(())
            }
            _ => Err(err(
                "needs_reconciliation",
                "协议写入结果未知；禁止重发输入",
            )),
        }
    }

    pub fn respond(&mut self, id: &Value, result: Value) -> Result<()> {
        self.send(&json!({"id":id,"result":result}))
    }

    pub fn respond_error(&mut self, id: &Value, code: i32, message: &str) -> Result<()> {
        self.send(&json!({"id":id,"error":{"code":code,"message":message}}))
    }

    pub fn submit(&mut self, method: &str, params: Value) -> Result<u64> {
        let id = self.next;
        self.next += 1;
        if method == "thread/resume" {
            self.resume_replies.lock().map_err(storage)?.insert(id);
        }
        let frame = if self.pi_rpc {
            let mut command = params
                .as_object()
                .cloned()
                .ok_or_else(|| err("provider_protocol", "pi RPC 参数必须是对象"))?;
            command.insert("id".into(), json!(id));
            command.insert("type".into(), json!(method));
            Value::Object(command)
        } else {
            json!({"id":id,"method":method,"params":params})
        };
        if let Err(error) = self.send(&frame) {
            self.resume_replies.lock().map_err(storage)?.remove(&id);
            return Err(error);
        }
        Ok(id)
    }
    pub fn initialize_codex(&mut self) -> Result<()> {
        // Cold boots under concurrent project dispatch can exceed the normal
        // command timeout. No Turn is submitted until this handshake succeeds.
        self.request_at_startup(
            "initialize",
            json!({"clientInfo":{"name":"devdesk","title":"DevDesk","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}),
            Duration::from_secs(120),
        )?;
        self.send(&json!({"method":"initialized","params":{}}))
    }
    pub fn resume_codex(&mut self, mut params: Value) -> Result<Value> {
        // Codex restores its retained conversation itself. Re-transmitting all
        // historical turns grows with every manager wakeup and can exceed the
        // bounded transport even though the caller only needs the thread ID.
        params["excludeTurns"] = json!(true);
        self.request_for("thread/resume", params, Duration::from_secs(60))
    }
    pub fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.request_for(method, params, Duration::from_secs(20))
    }
    pub fn request_for(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.request_with(method, params, timeout, false)
    }

    /// No Turn can be dispatched until initialization completes. In particular ACP
    /// session/load may replay an arbitrary history before sending its response.
    pub fn request_at_startup(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        self.request_with(method, params, timeout, true)
    }

    fn request_with(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        startup: bool,
    ) -> Result<Value> {
        let id = self.submit(method, params)?;
        let deadline = Instant::now() + timeout;
        loop {
            require(
                !self.failed.load(Ordering::Acquire),
                "协议帧无效、落盘失败或事件缓冲溢出",
            )?;
            let (frame, cost) = self
                .frames
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| {
                    err(
                        "needs_reconciliation",
                        format!("协议调用 {method} 超时或协议通道关闭；禁止重复派发"),
                    )
                })?;
            self.queued.fetch_sub(cost, Ordering::AcqRel);
            if frame["method"] == "account/login/completed"
                && let (Some(login), Some(success)) = (
                    frame["params"]["loginId"].as_str(),
                    frame["params"]["success"].as_bool(),
                )
            {
                self.login_completed = Some((login.into(), success));
            }
            if self.pi_rpc && frame["id"] == id && frame["type"] == "response" {
                if frame["success"] != true {
                    return Err(err("provider_failure", "pi 拒绝请求，请核对协议与模型配置"));
                }
                return Ok(frame.get("data").cloned().unwrap_or(Value::Null));
            }
            if !self.pi_rpc && frame["id"] == id && frame.get("method").is_none() {
                if frame["error"]["data"]["errorName"] == "CatalogNotReady" {
                    return Err(err("provider_catalog_not_ready", "运行时模型目录尚未就绪"));
                }
                if frame.get("error").is_some() {
                    return Err(err("provider_failure", "运行时拒绝请求，请核对协议与认证"));
                }
                return frame
                    .get("result")
                    .cloned()
                    .ok_or_else(|| err("provider_io", "协议响应缺少结果"));
            }
            if self.capture && !startup {
                require(self.pending.len() < 256, "初始化事件超出限制")?;
                self.pending.push_back(frame);
            } else if frame.get("method").is_some() && frame.get("id").is_some() {
                self.respond_error(&frame["id"], -32601, "Worker has no active turn")?;
            }
            require(Instant::now() < deadline, "协议调用超时")?;
        }
    }
    pub fn drain(&mut self) -> Result<Vec<Value>> {
        require(
            !self.failed.load(Ordering::Acquire),
            "协议失败或帧日志不能落盘",
        )?;
        let mut frames: Vec<_> = self.pending.drain(..).collect();
        for _ in 0..256 {
            match self.frames.try_recv() {
                Ok((frame, cost)) => {
                    self.queued.fetch_sub(cost, Ordering::AcqRel);
                    frames.push(frame)
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if frames.is_empty() {
                        return Err(err("needs_reconciliation", "协议 worker 已退出"));
                    }
                    break;
                }
            }
        }
        Ok(frames)
    }
}
impl Drop for JsonlProcess {
    fn drop(&mut self) {
        // After the coordinator stops the container, allow its attach process to drain stdout.
        let deadline = Instant::now() + Duration::from_secs(1);
        while self.child.try_wait().is_ok_and(|s| s.is_none()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        crate::process::kill_group(&mut self.child);
        let _ = self.child.wait();
        self.input.take();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codex_resume_does_not_retransmit_retained_history() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut command = Command::new("node");
        command.args(["-e", "require('node:readline').createInterface({input:process.stdin}).on('line',line=>{const q=JSON.parse(line);if(q.method==='thread/resume'){const thread={id:q.params.threadId};if(q.params.excludeTurns!==true)thread.turns=[{text:'x'.repeat(20000000)}];console.log(JSON.stringify({id:q.id,result:{thread}}));}else console.log(JSON.stringify({id:q.id,result:{ok:true}}));});"]);
        let mut wire = JsonlProcess::managed(command, file.path(), vec![]).unwrap();
        let result = wire
            .resume_codex(json!({"threadId":"retained-thread"}))
            .unwrap();
        assert_eq!(result["thread"]["id"], "retained-thread");
        assert!(result["thread"].get("turns").is_none());
        assert_eq!(wire.request("ping", json!({})).unwrap()["ok"], true);
        assert!(!wire.failed.load(Ordering::Acquire));
        let text = fs::read_to_string(file.path()).unwrap();
        assert!(text.len() < 1024);
        let request: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(request["frame"]["params"]["excludeTurns"], true);
    }
    #[test]
    fn resume_restores_large_history_without_requeueing_it_or_losing_the_journal() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let secret = "HARMLESS_RESUME_SECRET";
        let mut command = Command::new("node");
        command.args(["-e", "require('node:readline').createInterface({input:process.stdin}).on('line',line=>{const q=JSON.parse(line);if(q.method==='thread/resume'){console.log(JSON.stringify({id:q.id,result:{thread:{id:'retained-thread',turns:[{id:'old',text:'x'.repeat(1200000),token:'HARMLESS_RESUME_SECRET'}]}}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{id:'last',status:'completed'}}}));}else{console.log(JSON.stringify({id:q.id,result:{ok:true}}));}});"]);
        let mut wire = JsonlProcess::managed(command, file.path(), vec![secret.into()]).unwrap();
        let result = wire
            .request("thread/resume", json!({"threadId":"retained-thread"}))
            .unwrap();
        assert_eq!(result["thread"]["id"], "retained-thread");
        assert!(result["thread"].get("turns").is_none());
        assert!(wire.resume_replies.lock().unwrap().is_empty());
        assert_eq!(wire.request("ping", json!({})).unwrap()["ok"], true);
        assert!(
            wire.drain()
                .unwrap()
                .iter()
                .any(|frame| frame["method"] == "turn/completed")
        );
        let text = fs::read_to_string(file.path()).unwrap();
        assert!(!text.contains(secret));
        let response: Value = text
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|entry| entry["frame"]["result"]["thread"]["id"] == "retained-thread")
            .unwrap();
        assert_eq!(
            response["frame"]["result"]["thread"]["turns"][0]["text"]
                .as_str()
                .unwrap()
                .len(),
            1200000
        );
        assert!(!wire.failed.load(Ordering::Acquire));
    }

    #[test]
    fn only_the_registered_resume_reply_can_exceed_the_normal_frame_limit() {
        for mode in ["ordinary", "notification", "too_large"] {
            let mut command = Command::new("node");
            command.args(["-e", "const mode=process.argv[1];require('node:readline').createInterface({input:process.stdin}).on('line',line=>{const q=JSON.parse(line),text='x'.repeat(mode==='too_large'?17000000:1200000);console.log(JSON.stringify(mode==='notification'?{id:q.id,method:'unexpected',params:{text}}:{id:q.id,result:{thread:{id:'t',turns:[{text}]}}}));});", mode]);
            let mut wire = JsonlProcess::spawn(command).unwrap();
            let method = if mode == "ordinary" {
                "models/list"
            } else {
                "thread/resume"
            };
            assert!(wire.request(method, json!({})).is_err(), "{mode}");
            assert!(wire.failed.load(Ordering::Acquire), "{mode}");
        }
    }

    #[test]
    fn evidence_text_bursts_preserve_full_content_and_terminal_receipts() {
        let mut command = Command::new("node");
        command.args(["-e", "for(let i=0;i<9000;i++) console.log(JSON.stringify({method:'item/agentMessage/delta',params:{threadId:'t',turnId:'u',itemId:'i',delta:'x'}})); console.log(JSON.stringify({method:'item/completed',params:{item:{id:'i',type:'agentMessage',text:'x'.repeat(9000)}}})); console.log(JSON.stringify({method:'turn/completed',params:{turn:{id:'u',status:'completed'}}}));"]);
        let mut wire = JsonlProcess::spawn(command).unwrap();
        // Deliberately let the provider finish before consuming any frames.
        let deadline = Instant::now() + Duration::from_secs(10);
        while wire.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "provider did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        wire.reader.take().unwrap().join().unwrap();
        assert!(!wire.failed.load(Ordering::Acquire));
        let frames = wire.drain().unwrap();
        let text: String = frames
            .iter()
            .filter(|frame| frame["method"] == "item/agentMessage/delta")
            .map(|frame| frame["params"]["delta"].as_str().unwrap())
            .collect();
        assert_eq!(text, "x".repeat(9000));
        assert_eq!(frames[frames.len() - 2]["params"]["item"]["text"], text);
        assert_eq!(frames.last().unwrap()["method"], "turn/completed");
        assert_eq!(wire.queued.load(Ordering::Acquire), 0);
    }

    #[test]
    fn managed_frames_wake_the_scheduler_after_the_frame_is_available() {
        let directory = tempfile::tempdir().unwrap();
        let mut command = Command::new("node");
        command.args(["-e", "console.log(JSON.stringify({method:'turn/completed',params:{turn:{id:'wake',status:'completed'}}}));setTimeout(()=>{},1000);"]);
        let (sender, receiver) = std::sync::mpsc::channel();
        let wakeup = Arc::new(move || {
            let _ = sender.send(());
        });
        let mut wire = JsonlProcess::managed_with_wakeup(
            command,
            &directory.path().join("wire.jsonl"),
            vec![],
            wakeup,
            false,
        )
        .unwrap();
        receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        let frames = wire.drain().unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["method"], "turn/completed");
    }

    #[test]
    fn text_batches_never_cross_other_events_or_message_identities() {
        let delta = |item: &str, text: &str| json!({"method":"item/agentMessage/delta","params":{"threadId":"t","turnId":"u","itemId":item,"delta":text}});
        let mut batch = AgentMessageBatch::default();
        assert!(batch.push(delta("first", "a")).is_empty());
        assert!(batch.push(delta("first", "b")).is_empty());
        let event = json!({"method":"item/started","params":{"item":{"id":"second"}}});
        assert_eq!(batch.push(event.clone()), vec![delta("first", "ab"), event]);
        assert!(batch.push(delta("second", "x")).is_empty());
        assert_eq!(batch.push(delta("first", "y")), vec![delta("second", "x")]);
        assert_eq!(batch.finish(), Some(delta("first", "y")));
        assert_eq!(batch.finish(), None);

        let pi_think = |text: &str| json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":text}});
        let pi_text = |text: &str| json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":1,"delta":text}});
        assert!(batch.push(pi_think("a")).is_empty());
        assert!(batch.push(pi_think("b")).is_empty());
        assert_eq!(batch.push(pi_text("c")), vec![pi_think("ab")]);
        assert!(batch.push(pi_text("d")).is_empty());
        assert_eq!(batch.finish(), Some(pi_text("cd")));
    }

    #[test]
    fn large_output_exception_requires_an_exact_managed_command() {
        let resumes = Mutex::new(HashSet::from([9]));
        let frame = json!({"method":"item/completed","params":{"threadId":"t","turnId":"u","item":{
            "id":"i","type":"commandExecution","aggregatedOutput":"x".repeat(FRAME_LIMIT)
        }}});
        let accepts = |value: &Value, codex| {
            decode_frame(&serde_json::to_vec(value).unwrap(), &resumes, codex).is_some()
        };
        assert!(accepts(&frame, true));
        assert!(!accepts(&frame, false));
        for (key, value) in [
            ("id", json!(9)),
            ("id", Value::Null),
            ("result", json!({})),
            ("error", json!({})),
            ("method", json!("item/started")),
            ("assistantMessageEvent", json!({"type":"text_delta"})),
            ("type", json!("message_update")),
            ("jsonrpc", json!("1.0")),
        ] {
            let mut invalid = frame.clone();
            invalid[key] = value;
            assert!(!accepts(&invalid, true), "{key}");
        }
        for (key, value) in [
            ("/params/threadId", json!("")),
            ("/params/turnId", Value::Null),
            ("/params/item/id", json!(1)),
            ("/params/item/type", json!("agentMessage")),
            (
                "/params/item/aggregatedOutput",
                json!(["x".repeat(FRAME_LIMIT)]),
            ),
        ] {
            let mut invalid = frame.clone();
            *invalid.pointer_mut(key).unwrap() = value;
            assert!(!accepts(&invalid, true), "{key}");
        }
        let mut invalid = frame;
        invalid["params"]["item"]["command"] = json!("x".repeat(FRAME_LIMIT));
        assert!(!accepts(&invalid, true));
        invalid["params"]["item"]["aggregatedOutput"] = json!("x".repeat(LARGE_FRAME_LIMIT));
        assert!(!accepts(&invalid, true));
    }

    #[test]
    fn managed_command_journals_large_escaped_output_before_ordered_completion() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("commands.jsonl");
        let mut command = Command::new("node");
        command.args(["-e", r#"
            const send = o => console.log(JSON.stringify(o));
            for(const [id,output] of [['quoted','"\n'.repeat(510000)],['large','x'.repeat(2400000)]]) {
                const item = {id,type:'commandExecution',command:'rg',status:'completed',
                              exitCode:0,aggregatedOutput:output+'private-canary'};
                send({method:'item/completed',params:{threadId:'t',turnId:'u',item}});
            }
            send({method:'turn/completed',params:{turn:{id:'u',status:'completed'}}});
        "#]);
        let mut wire =
            JsonlProcess::managed(command, &path, vec!["private-canary".into()]).unwrap();
        wire.reader.take().unwrap().join().unwrap();
        let frames = wire.drain().unwrap();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[2]["method"], "turn/completed");
        let journal = fs::read_to_string(&path).unwrap();
        assert!(!journal.contains("private-canary"));
        let files = crate::native_command_output::directory(&path).unwrap();
        for (i, (id, text)) in [
            ("quoted", "\"\n".repeat(510000)),
            ("large", "x".repeat(2400000)),
        ]
        .into_iter()
        .enumerate()
        {
            let item = &frames[i]["params"]["item"];
            assert_eq!(item["id"], id);
            assert_eq!(item["exitCode"], 0);
            assert_eq!(item["status"], "completed");
            assert!(item.to_string().len() < 512);
            let key = configuration_hash(&json!(["t", "u", id]));
            assert!(item["aggregatedOutput"].as_str().unwrap().contains(&key));
            let bytes = fs::read(files.join(format!("{key}.json"))).unwrap();
            let saved: Value = serde_json::from_slice(&bytes).unwrap();
            let raw: Value = serde_json::from_str(journal.lines().nth(i).unwrap()).unwrap();
            assert_eq!(saved["item"], raw["frame"]["params"]["item"]);
            assert_eq!(saved["item"]["aggregatedOutput"], text + "[redacted]");
        }
    }

    #[test]
    fn command_output_export_retains_full_sanitized_results_without_changing_the_event() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("operation.jsonl");
        let journal = Journal {
            file: Mutex::new(File::create(&path).unwrap()),
            timing: None,
            secrets: vec!["private-canary".into()],
            private_requests: Mutex::new(HashSet::new()),
            stream_tails: Mutex::new(HashMap::new()),
            command_outputs: Some(
                crate::native_command_output::CommandOutputs::open(&path).unwrap(),
            ),
        };
        let text = format!("{}private-canary", "complete-output ".repeat(5000));
        let event=journal.inbound(json!({"method":"item/completed","params":{"threadId":"t","turnId":"u","item":{"id":"shell-item","type":"commandExecution","command":"node --test","aggregatedOutput":text,"exitCode":0}}})).unwrap().unwrap();
        let directory = crate::native_command_output::directory(&path).unwrap();
        let file = fs::read_dir(&directory)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let bytes = fs::read(file).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("private-canary"));
        let saved: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved["item"], event["params"]["item"]);
        assert_eq!(
            saved["item"]["aggregatedOutput"].as_str().unwrap().len(),
            text.len() - "private-canary".len() + "[redacted]".len()
        );
    }

    #[test]
    fn rpc_headers_are_redacted_in_both_wire_shapes() {
        let file = tempfile::tempfile().unwrap();
        let journal = Journal {
            file: Mutex::new(file),
            timing: None,
            secrets: vec![],
            private_requests: Default::default(),
            stream_tails: Default::default(),
            command_outputs: None,
        };
        let frame = json!({"params": {"mcpServers": [{"headers": [
            {"name": "Authorization", "value": "bearer-canary"},
            {"name": "X-API-Key", "value": "api-key-canary"},
            {"name": "Content-Type", "value": "application/json"}
        ]}], "mcp": {"servers": {"fixture": {"headers": {
            "X-Session-Token": "token-canary", "X-Client-Secret": "secret-canary", "Accept": "application/json"
        }}}}}});
        let redacted = journal.sanitize(&frame, "");
        let array = &redacted["params"]["mcpServers"][0]["headers"];
        assert_eq!(array[0]["value"], "[redacted]");
        assert_eq!(array[1]["value"], "[redacted]");
        assert_eq!(array[2]["value"], "application/json");
        let object = &redacted["params"]["mcp"]["servers"]["fixture"]["headers"];
        assert_eq!(object["X-Session-Token"], "[redacted]");
        assert_eq!(object["X-Client-Secret"], "[redacted]");
        assert_eq!(object["Accept"], "application/json");
    }

    #[test]
    fn acp_journal_omits_tool_payloads_and_stream_text() {
        let path = tempfile::NamedTempFile::new().unwrap();
        let journal = Journal {
            file: Mutex::new(path.reopen().unwrap()),
            timing: None,
            secrets: vec!["fixture-credential".into()],
            private_requests: Default::default(),
            stream_tails: Default::default(),
            command_outputs: None,
        };
        for update in [
            json!({"sessionUpdate":"tool_call","toolCallId":"call-id","title":"input-canary",
                   "rawInput":{"value":"input-canary"}}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"call-id","status":"completed",
                   "rawOutput":"output-canary","content":[{"text":"output-canary"}]}),
        ] {
            let frame = json!({
                "method":"session/update","params":{"sessionId":"session","update":update}
            });
            assert_eq!(journal.inbound(frame.clone()).unwrap(), Some(frame.clone()));
            journal.append("in", &frame).unwrap();
        }
        let short_chunk = json!({
            "method":"session/update",
            "params":{"sessionId":"session","update":{"sessionUpdate":"agent_message_chunk","content":{"text":"delta-canary"}}}
        });
        // Shorter than the secret redaction window (`fixture-credential`), so held back until more bytes arrive.
        assert_eq!(journal.inbound(short_chunk.clone()).unwrap(), None);
        journal.append("in", &short_chunk).unwrap();
        let trailing_chunk = json!({
            "method":"session/update",
            "params":{"sessionId":"session","update":{"sessionUpdate":"agent_message_chunk","content":{"text":" safe trailing text beyond window"}}}
        });
        let flushed = journal.inbound(trailing_chunk.clone()).unwrap().unwrap();
        assert!(
            flushed["params"]["update"]["content"]["text"]
                .as_str()
                .unwrap()
                .contains("delta-canary")
        );
        journal.append("in", &trailing_chunk).unwrap();
        let tool = json!({"method":"session/update","params":{"sessionId":"session","update":{
            "sessionUpdate":"tool_call_update","toolCallId":"bash-id","status":"completed",
            "rawInput":{"command":"printf fixture-credential"},"rawOutput":"output fixture-credential"
        }}});
        let event = journal.inbound(tool.clone()).unwrap().unwrap();
        let update = &event["params"]["update"];
        assert_eq!(update["rawInput"]["command"], "printf [redacted]");
        assert_eq!(update["rawOutput"], "output [redacted]");
        journal.append("in", &tool).unwrap();
        journal
            .append(
                "in",
                &json!({"method":"session/request_permission","params":{
                    "toolCall":{"toolCallId":"call-id","rawInput":{"value":"approval-canary"}}}
                }),
            )
            .unwrap();
        let log = std::fs::read_to_string(path.path()).unwrap();
        assert!(!log.contains("canary"), "{log}");
        assert!(!log.contains("fixture-credential"), "{log}");
        assert!(log.contains("call-id"));
        assert!(log.contains("completed"));
    }

    #[test]
    fn split_secret_deltas_never_become_reconstructable_logs_or_ui_events() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        let secret = "HARMLESS_SECRET_CANARY";
        let journal = Journal {
            file: Mutex::new(temp.reopen().unwrap()),
            command_outputs: None,
            timing: None,
            secrets: vec![secret.into()],
            private_requests: Mutex::new(HashSet::new()),
            stream_tails: Mutex::new(HashMap::new()),
        };
        let mut text = String::new();
        for chunk in [
            "safe prelude ",
            "HARMLESS_SE",
            "CRET_CANARY",
            " safe epilogue repeated repeated repeated",
        ] {
            let frame = json!({"method":"item/agentMessage/delta","params":{"threadId":"t","turnId":"u","itemId":"i","delta":chunk}});
            journal.append("in", &frame).unwrap();
            if let Some(clean) = journal.inbound(frame).unwrap() {
                text.push_str(clean["params"]["delta"].as_str().unwrap());
            }
        }
        let final_frame = json!({"method":"item/completed","params":{"threadId":"t","turnId":"u","item":{"id":"i","type":"agentMessage","text":format!("safe prelude {secret} safe epilogue repeated repeated repeated")}}});
        journal.append("in", &final_frame).unwrap();
        let clean = journal.inbound(final_frame).unwrap().unwrap();
        assert!(
            clean["params"]["item"]["text"]
                .as_str()
                .unwrap()
                .contains("[redacted]")
        );
        assert!(!text.contains(secret));
        let log = fs::read_to_string(temp.path()).unwrap();
        assert!(!log.contains(secret));
        assert!(!log.contains("HARMLESS_SE"));
        assert!(!log.contains("CRET_CANARY"));
        assert!(journal.stream_tails.lock().unwrap().is_empty());
    }
}
