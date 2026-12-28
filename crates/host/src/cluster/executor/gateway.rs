//! The only way from an agent to a model. It holds the credential, builds the address itself, lets
//! nothing but the configured model and method through, and tells from the transport whether a call
//! can have been paid for. It never writes down what was asked or answered.
use super::{answer::Said, *};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    time::Instant,
};

/// Everything a call may contain. A field that is not known may cost or reveal something.
const FIELDS: &[(Protocol, &[&str])] = &[
    (
        Protocol::OpenAi,
        &[
            "model",
            "messages",
            "stream",
            "stream_options",
            "max_tokens",
            "max_completion_tokens",
            "temperature",
            "top_p",
            "tools",
            "tool_choice",
            "parallel_tool_calls",
            "tool_stream",
            "reasoning_effort",
            "thinking",
            "enable_thinking",
            "stop",
        ],
    ),
    (
        Protocol::Anthropic,
        &[
            "model",
            "messages",
            "system",
            "stream",
            "max_tokens",
            "temperature",
            "top_p",
            "top_k",
            "tools",
            "tool_choice",
            "thinking",
            "stop_sequences",
        ],
    ),
];

/// What the agent may send, with the limit of the configuration in place, or why not.
pub(super) fn admit(model: &Model, method: &str, path: &str, body: &str) -> Result<Value, String> {
    let refuse = |why: String| Err(why);
    if method != "POST" || path != model.protocol.path() {
        return refuse(format!("网关只接受 POST {}", model.protocol.path()));
    }
    let Ok(Value::Object(mut sent)) = serde_json::from_str::<Value>(body) else {
        return refuse("请求不是 JSON 对象".into());
    };
    let known = FIELDS.iter().find(|(name, _)| *name == model.protocol);
    let known = known.map_or(&[][..], |(_, fields)| *fields);
    if let Some(field) = sent.keys().find(|key| !known.contains(&key.as_str())) {
        return refuse(format!("网关不放行字段 {field}"));
    }
    if sent.get("model") != Some(&json!(model.name)) {
        return refuse(format!("网关只放行模型 {}", model.name));
    }
    // Tools that the provider runs by itself reach out from there, and cost extra.
    let tools = sent.get("tools").and_then(Value::as_array);
    let foreign = |tool: &Value| match model.protocol {
        Protocol::OpenAi => tool["type"] != "function",
        Protocol::Anthropic => !matches!(tool["type"].as_str(), None | Some("custom")),
    };
    if tools.is_some_and(|tools| tools.iter().any(foreign)) {
        return refuse("网关只放行岗位自己的工具".into());
    }
    let mut limited = false;
    for name in ["max_tokens", "max_completion_tokens"] {
        if let Some(value) = sent.get_mut(name) {
            let asked = value.as_u64().unwrap_or(u64::MAX);
            *value = json!(asked.min(model.max_output_tokens));
            limited = true;
        }
    }
    if !limited {
        sent.insert("max_tokens".into(), json!(model.max_output_tokens));
    }
    Ok(Value::Object(sent))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Answered,
    Refused,
    Unsent,
    Unknown,
}
impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Self::Answered => "answered",
            Self::Refused => "refused",
            Self::Unsent => "unsent",
            Self::Unknown => "unknown",
        }
    }
}

pub(super) struct Reply {
    pub outcome: Outcome,
    pub status: u16,
    pub kind: String,
    pub body: String,
    /// What the model said, where it has answered.
    pub said: Option<Said>,
    pub retry_after_ms: u64,
}
impl Reply {
    fn without_answer(outcome: Outcome, status: u16) -> Self {
        Self {
            outcome,
            status,
            kind: "application/json".into(),
            body: String::new(),
            said: None,
            retry_after_ms: 0,
        }
    }
    /// Why the round has to wait, for a call that has cost nothing.
    pub fn setback(&self) -> &'static str {
        match (self.outcome, self.status) {
            (Outcome::Unsent, _) | (_, 503 | 529) => "model_unavailable",
            (_, 429) => "model_rate_limited",
            _ => "model_refused",
        }
    }
    pub fn shown(&self) -> String {
        match self.status {
            0 => "无法连接".into(),
            status => format!("HTTP {status}"),
        }
    }
}

/// The transport's own account of a call.
struct Transport {
    /// Whether a byte of the request has left.
    sent: bool,
    /// Whether the answer has arrived to its end.
    whole: bool,
    headers: String,
    body: String,
}

fn judge(model: &Model, seen: Transport) -> Reply {
    if !seen.sent {
        return Reply::without_answer(Outcome::Unsent, 0);
    }
    let status = seen
        .headers
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let header = |name: &str| {
        let mut lines = seen.headers.lines().filter_map(|line| line.split_once(':'));
        lines
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim().to_owned())
    };
    let mut reply = Reply::without_answer(Outcome::Unknown, status);
    match status {
        200 if seen.whole => {
            if let Some(said) = answer::read(model, &seen.body) {
                reply.outcome = Outcome::Answered;
                reply.kind = header("content-type").unwrap_or(reply.kind);
                reply.said = Some(said);
                reply.body = seen.body;
            }
        }
        // 408 is about a request that arrived in part, and what became of it is not said. A
        // provider that is overloaded answers 503 or 529 before it works. Any other 5xx can come
        // from the middle of the work.
        408 => (),
        300..=499 | 503 | 529 => {
            reply.outcome = Outcome::Refused;
            reply.retry_after_ms = header("retry-after")
                .and_then(|value| value.parse::<u64>().ok())
                .map_or(0, |seconds| seconds.saturating_mul(1000));
        }
        _ => (),
    }
    reply
}

fn header_file(model: &Model) -> std::io::Result<tempfile::NamedTempFile> {
    let mut file = tempfile::NamedTempFile::new()?;
    writeln!(file, "Content-Type: application/json")?;
    // curl would ask first whether a long body is welcome, and wait for the answer.
    writeln!(file, "Expect:")?;
    match (model.protocol, &model.credential) {
        (Protocol::OpenAi, Some(key)) => writeln!(file, "Authorization: Bearer {key}")?,
        (Protocol::Anthropic, Some(key)) => writeln!(file, "x-api-key: {key}")?,
        _ => (),
    }
    if model.protocol == Protocol::Anthropic {
        writeln!(file, "anthropic-version: 2023-06-01")?;
    }
    Ok(file)
}

/// Reads a pipe to its end without ever holding up the process that writes it.
fn drain(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut all = vec![];
        // What came before a break is still worth something: it proves that something was sent.
        let _ = pipe.read_to_end(&mut all);
        all
    })
}

/// Sends one call and waits for its end. `stopped` is asked while it waits: a turn that is no
/// longer ours has no use for the answer.
pub(super) fn exchange(
    model: &Model,
    body: &Value,
    patience: Duration,
    mut stopped: impl FnMut() -> bool,
) -> Reply {
    let nothing = || Reply::without_answer(Outcome::Unsent, 0);
    // curl treats zero as no deadline. Return an explicit unsent result so
    // Control releases the reservation even if admission used the whole grant.
    if patience < Duration::from_secs(1) {
        return nothing();
    }
    let Ok(headers) = header_file(model) else {
        return nothing();
    };
    let mut command = Command::new("curl");
    if let Some(authority) = &model.ca {
        command.arg("--cacert").arg(authority);
    }
    command
        .args(["-q", "--silent", "--include", "--no-buffer", "--http1.1"])
        .args(["--retry", "0", "--max-redirs", "0", "--noproxy", "*"])
        .args(["--connect-timeout", "10"])
        .args(["--max-time", &patience.as_secs_f64().to_string()])
        .args(["--write-out", "%{stderr}%{time_pretransfer}"])
        .arg("--header")
        .arg(format!("@{}", headers.path().display()))
        .args(["--data-binary", "@-", "--url", &model.url()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let Ok(mut child) = command.spawn() else {
        return nothing();
    };
    let (Some(mut input), Some(output), Some(notes)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return nothing();
    };
    let bytes = body.to_string().into_bytes();
    std::thread::spawn(move || input.write_all(&bytes));
    let (output, notes) = (drain(output), drain(notes));
    let mut asked = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Err(_) => break None,
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
        }
        if asked.elapsed() > Duration::from_millis(200) {
            asked = Instant::now();
            if stopped() {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let text = |handle: std::thread::JoinHandle<Vec<u8>>| {
        String::from_utf8_lossy(&handle.join().unwrap_or_default()).into_owned()
    };
    let (shown, notes) = (text(output), text(notes));
    let Some(status) = status else {
        return Reply::without_answer(Outcome::Unknown, 0);
    };
    let (headers, body) = shown.split_once("\r\n\r\n").unwrap_or((&shown, ""));
    judge(
        model,
        Transport {
            // curl notes when a connection is ready and the request is about to leave. Only a
            // plain zero says that it never came to that. (`size_request` is zero in curl 8.7
            // whatever was sent.)
            sent: notes.trim().parse::<f64>() != Ok(0.0),
            whole: status.success(),
            headers: headers.to_owned(),
            body: body.to_owned(),
        },
    )
}

#[cfg(test)]
mod tests;
