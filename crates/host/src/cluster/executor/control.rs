//! The public interface of Control, as an executor uses it. Every command has its own identity, so
//! that a lost answer can be asked for again, at another Control as well.
use super::*;
use axum::{
    body::{Body, to_bytes},
    http::{HeaderValue, Method, Request, Uri, header},
};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::{TokioExecutor, TokioTimer},
};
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

const REPLY_LIMIT: usize = 64 << 20;

struct Local {
    runtime: tokio::runtime::Handle,
    client: Client<HttpConnector, Body>,
}

impl Local {
    fn open() -> Option<Self> {
        let runtime = tokio::runtime::Handle::try_current().ok()?;
        let mut connector = HttpConnector::new();
        connector.set_connect_timeout(Some(Duration::from_secs(3)));
        let client = Client::builder(TokioExecutor::new())
            .pool_timer(TokioTimer::new())
            .pool_idle_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(8)
            // Only insist() may retry, with the original command identity.
            .retry_canceled_requests(false)
            .build(connector);
        Some(Self { runtime, client })
    }

    fn exchange(
        &self,
        uri: Uri,
        token: &str,
        body: Option<&str>,
        patience: Duration,
    ) -> Option<Reply> {
        let mut auth = HeaderValue::from_str(&format!("Bearer {token}")).ok()?;
        auth.set_sensitive(true);
        let mut req = Request::builder()
            .uri(uri)
            .header(header::AUTHORIZATION, auth);
        if body.is_some() {
            req = req
                .method(Method::POST)
                .header(header::CONTENT_TYPE, "application/json");
        }
        let req = req
            .body(Body::from(body.unwrap_or_default().to_owned()))
            .ok()?;
        // Called only from the blocking executor and its OS threads. There
        // is no redirect handler, proxy, or second transport after sending.
        self.runtime.block_on(async {
            tokio::time::timeout(patience, async {
                let reply = self.client.request(req).await.ok()?;
                let status = reply.status().as_u16();
                let bytes = to_bytes(Body::new(reply.into_body()), REPLY_LIMIT)
                    .await
                    .ok()?;
                Control::reply(status, &bytes)
            })
            .await
            .ok()
            .flatten()
        })
    }
}

pub(super) struct Control {
    local: Option<Local>,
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
            local: Local::open(),
            header,
        })
    }

    fn ask(&self, url: &str, patience: Duration, body: Option<&str>) -> Option<Reply> {
        if let Some(local) = &self.local
            && let Ok(uri) = url.parse::<Uri>()
            && uri.scheme_str() == Some("http")
            && matches!(uri.host(), Some("127.0.0.1" | "[::1]"))
        {
            return local.exchange(uri, &self.cfg.token, body, patience);
        }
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
        if body.is_some() {
            command.args([
                "--header",
                "Content-Type: application/json",
                "--data-binary",
                "@-",
            ]);
        }
        command.args(["--max-filesize", &REPLY_LIMIT.to_string(), "--url", url]);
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
        Self::reply(status.parse().ok()?, text.as_bytes())
    }

    fn reply(status: u16, text: &[u8]) -> Option<Reply> {
        let value: Value = serde_json::from_slice(text).ok()?;
        if status == 200 {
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
            self.ask(&format!("{base}/rpc"), patience, Some(&body))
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
            self.ask(&format!("{base}/service/feed?{query}"), patience, None)
        })?;
        answer["next_cursor"]
            .as_i64()
            .ok_or_else(|| Refusal::new("invalid_feed", ""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::ConnectInfo, http::HeaderMap, routing::post};
    use std::net::SocketAddr;

    #[tokio::test(flavor = "current_thread")]
    async fn local_control_reuses_the_socket_and_does_not_follow_redirects() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = Router::new()
            .route(
                "/rpc",
                post(
                    |ConnectInfo(peer): ConnectInfo<SocketAddr>,
                     headers: HeaderMap,
                     Json(p): Json<Value>| async move {
                        assert_eq!(headers[header::AUTHORIZATION], "Bearer isolated");
                        assert_eq!(p["method"], "service.agent.waiting");
                        Json(json!({"result":peer.port()}))
                    },
                ),
            )
            .route(
                "/moved",
                post(|| async { axum::response::Redirect::temporary("/rpc") }),
            )
            .route(
                "/slow",
                post(|| async {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    Json(json!({"result":true}))
                }),
            );
        let task = tokio::spawn(async move {
            axum::serve(
                listener,
                server.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let cfg=serde_json::from_value(json!({"controls":[base],"token":"isolated","project_id":"p","service":"s","version":1,"image":"i","models":{}})).unwrap();
        let mut control = Control::new(Arc::new(cfg)).unwrap();
        tokio::task::spawn_blocking(move || {
            let mut pool = control.local.take();
            assert!(pool.is_some());
            for pooled in [false, true] {
                if pooled {
                    control.local = pool.take();
                }
                let mut peers = BTreeSet::new();
                let mut samples = vec![];
                for _ in 0..8 {
                    let start = Instant::now();
                    let result = control
                        .call("waiting", &json!({}), start + Duration::from_secs(5))
                        .unwrap();
                    peers.insert(result.as_u64().unwrap());
                    samples.push(start.elapsed());
                    if let Some(local) = &control.local {
                        // Hyper can return the body before its HTTP/1 driver has
                        // put the socket back in the pool. Give that driver a
                        // turn on the single reactor before sampling idle reuse.
                        // Yielding only on this blocking caller would not do so.
                        let turn = local.runtime.spawn(tokio::task::yield_now());
                        local.runtime.block_on(turn).unwrap();
                    }
                }
                eprintln!(
                    "pooled={pooled} connections={} times={samples:?}",
                    peers.len()
                );
                assert_eq!(peers.len(), if pooled { 1 } else { 8 });
            }
            let body = Some(r#"{"method":"service.agent.waiting"}"#);
            assert!(
                control
                    .ask(&format!("{base}/moved"), Duration::from_secs(2), body)
                    .is_none()
            );
            for _ in 0..3 {
                assert!(
                    control
                        .ask(&format!("{base}/slow"), Duration::from_millis(50), body)
                        .is_none()
                );
            }
            assert!(
                control
                    .call(
                        "waiting",
                        &json!({}),
                        Instant::now() + Duration::from_secs(5)
                    )
                    .is_ok()
            );
        })
        .await
        .unwrap();
        task.abort();
    }
}
