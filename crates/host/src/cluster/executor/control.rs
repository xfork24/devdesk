//! The public interface of Control, as an executor uses it. Every command has its own identity, so
//! that a lost answer can be asked for again, at another Control as well.
use super::*;
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};

#[derive(Debug, Clone)]
pub(super) struct Refusal {
    pub code: String,
    pub message: String,
}
/// No Control has answered.
pub(super) const UNREACHED: &str = "control_unreachable";

impl Refusal {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
    /// Whether the turn is no longer ours. Nothing may follow it.
    pub fn over(&self) -> bool {
        matches!(self.code.as_str(), "denied" | "stale")
    }
}
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.code, self.message)
    }
}
pub(super) type Reply = Result<Value, Refusal>;

pub(super) struct Control {
    cfg: Arc<Config>,
    /// The one that answered last.
    preferred: AtomicUsize,
    /// Arguments of a command are visible to the whole machine, so the token is in a file.
    header: tempfile::NamedTempFile,
}

impl Control {
    pub fn new(cfg: Arc<Config>) -> Outcome<Self> {
        let mut header = tempfile::NamedTempFile::new().map_err(|_| "header_io")?;
        writeln!(header, "Authorization: Bearer {}", cfg.token).map_err(|_| "header_io")?;
        Ok(Self {
            cfg,
            preferred: AtomicUsize::new(0),
            header,
        })
    }

    fn curl(&self, patience: Duration) -> Command {
        let mut command = Command::new("curl");
        command
            .args(["-q", "--silent", "--max-redirs", "0", "--noproxy", "*"])
            .args(["--connect-timeout", "3"])
            .args(["--max-time", &patience.as_secs_f64().max(0.1).to_string()])
            .args(["--write-out", "\n%{http_code}"])
            .arg("--header")
            .arg(format!("@{}", self.header.path().display()));
        if let Some(authority) = &self.cfg.control_ca {
            command.arg("--cacert").arg(authority);
        }
        command
    }

    /// One attempt. `None`: nobody can say whether the request has arrived.
    fn ask(&self, mut command: Command, body: Option<&str>) -> Option<Reply> {
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.stderr(Stdio::null()).spawn().ok()?;
        let mut input = child.stdin.take()?;
        let _ = input.write_all(body.unwrap_or_default().as_bytes());
        drop(input);
        let done = child.wait_with_output().ok()?;
        let shown = String::from_utf8(done.stdout).ok()?;
        let (text, status) = shown.rsplit_once('\n')?;
        if !done.status.success() || status == "000" {
            return None;
        }
        let value: Value = serde_json::from_str(text).ok()?;
        if status == "200" {
            return Some(Ok(value));
        }
        let error = &value["error"];
        // A Control that lost its database says so, and another one may be better off.
        if error["data"]["retryable"] == true {
            return None;
        }
        let code = error["data"]["code"].as_str()?;
        Some(Err(Refusal::new(
            code,
            error["message"].as_str().unwrap_or_default(),
        )))
    }

    /// Asks one Control after the other until one answers or `until` has come.
    fn insist(&self, until: Instant, attempt: impl Fn(&str, Duration) -> Option<Reply>) -> Reply {
        let mut tried = 0;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Refusal::new(UNREACHED, "没有一个 Control 应答"));
            }
            let place = self.preferred.load(Ordering::Relaxed) % self.cfg.controls.len();
            let base = self.cfg.controls[place].trim_end_matches('/');
            if let Some(reply) = attempt(base, left.min(Duration::from_secs(10))) {
                return reply;
            }
            tried += 1;
            self.preferred.store(place + 1, Ordering::Relaxed);
            if tried % self.cfg.controls.len() == 0 {
                std::thread::sleep(Duration::from_millis(500).min(left));
            }
        }
    }

    pub fn call(&self, method: &str, params: &Value, until: Instant) -> Reply {
        let mut params = params.clone();
        params["project_id"] = json!(self.cfg.project_id);
        params["service"] = json!(self.cfg.service);
        params["version"] = json!(self.cfg.version);
        let body = json!({"jsonrpc":"2.0","id":1,"method":format!("service.agent.{method}"),
            "params":params})
        .to_string();
        self.insist(until, |base, patience| {
            let mut command = self.curl(patience);
            command
                .args(["--header", "Content-Type: application/json"])
                .args(["--data-binary", "@-"])
                .args(["--url", &format!("{base}/rpc")]);
            self.ask(command, Some(&body))
        })
        .map(|answer| answer["result"].clone())
    }

    /// Waits until something has changed in the service. It says nothing about what it was.
    pub fn ring(&self, cursor: i64, wait: u64) -> Result<i64, Refusal> {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("project_id", &self.cfg.project_id)
            .append_pair("service", &self.cfg.service)
            .append_pair("version", &self.cfg.version.to_string())
            .append_pair("cursor", &cursor.to_string())
            .append_pair("wait", &wait.to_string())
            .finish();
        let patience = Duration::from_secs(wait + 10);
        let answer = self.insist(Instant::now() + patience, |base, _| {
            let mut command = self.curl(patience);
            command.args(["--url", &format!("{base}/service/feed?{query}")]);
            self.ask(command, None)
        })?;
        answer["next_cursor"]
            .as_i64()
            .ok_or_else(|| Refusal::new("invalid_feed", ""))
    }
}
