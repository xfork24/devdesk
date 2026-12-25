//! HTTP assembly root: routing, auth and port wiring. No unsafe.
#![forbid(unsafe_code)]
mod assistant;
mod composition;
#[cfg(test)]
#[path = "../../../tests/support/defaults.rs"]
mod default_fixture;
#[path = "domains/sandbox.rs"]
mod domain_sandbox;
mod domains;
mod drain;
#[path = "transport/event_admission.rs"]
mod event_admission;
#[path = "transport/event_hub.rs"]
mod event_hub;
#[path = "lifecycle/authority.rs"]
mod lifecycle;
#[path = "transport/material_processor.rs"]
mod material_processor;
#[path = "transport/materials.rs"]
mod materials;
mod services;
#[path = "transport/sessions.rs"]
mod sessions;
mod startup;
#[cfg(test)]
#[path = "../../../tests/support/runtime.rs"]
mod test_runtime;
mod workspace;
use axum::{
    Extension, Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use devdesk_domain::{Error, HARNESS_PROVIDERS, err};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};
use workspace::Workspace;
struct App {
    lifecycle: lifecycle::Lifecycle,
    workspace: RwLock<Option<Arc<Workspace>>>,
    sessions: sessions::Sessions,
    authority: String,
    origin: String,
    web_root: Option<PathBuf>,
    require_startup_credentials: bool,
    domain_epoch: tokio::sync::watch::Sender<u64>,
    event_admission: event_admission::EventAdmission,
    sandboxes: domain_sandbox::DomainSandbox,
    /// Tells the service scheduler there is work, ahead of its next tick.
    service_wake: tokio::sync::Notify,
    stopping: AtomicBool,
    shutdown: tokio::sync::Notify,
}
impl App {
    fn workspace_state(
        &self,
    ) -> devdesk_domain::Result<std::sync::RwLockReadGuard<'_, Option<Arc<Workspace>>>> {
        self.workspace
            .read()
            .map_err(|_| workspace_publication_error())
    }
    fn workspace(&self) -> devdesk_domain::Result<Arc<Workspace>> {
        self.workspace_state()?
            .clone()
            .ok_or_else(|| err("setup_required", "请先初始化或打开数据集"))
    }
}
fn workspace_publication_error() -> Error {
    err("storage", "数据集发布状态已中断，请重启 Host 后重新打开")
}

fn purge_blocker(error: &Error) -> Option<&Value> {
    if error.code != "domain_entity_busy" {
        return None;
    }
    error
        .context
        .iter()
        .find(|context| context.operation == "domain.entity.purge")
        .map(|context| &context.details)
}
fn failure(e: Error) -> Value {
    let code = match e.code.as_str() {
        "method_not_found" => -32601,
        "invalid_params" => -32602,
        _ => -32000,
    };
    let mut data = json!({"code": e.code});
    // A caller acts on the code a domain handler refused with, so it travels with the error.
    for context in e.context.iter().filter(|c| c.operation == "domain handler") {
        if let Some(details) = context.details.as_object() {
            data.as_object_mut()
                .expect("error data object")
                .extend(details.clone());
        }
    }
    if let Some(blocker) = purge_blocker(&e) {
        data["blocker"] = blocker.clone();
    }
    json!({"code": code, "message": e.message, "data": data})
}
async fn guard(State(app): State<Arc<App>>, mut request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let sandbox_frame = path.starts_with("/domain-sandbox/");
    let sandbox_asset = path.starts_with("/sandbox-assets/");
    if (sandbox_frame || sandbox_asset) && request.method() != axum::http::Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let probe_frame = path == "/connection-probe.html";
    let discovery = path == "/connection" && request.method() == axum::http::Method::GET;
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if host != app.authority {
        return (StatusCode::FORBIDDEN, "Host rejected").into_response();
    }
    if let Some(origin) = request.headers().get(header::ORIGIN)
        && !discovery
        && origin.to_str().unwrap_or("") != app.origin
        && !(sandbox_asset && origin == "null")
    {
        return (StatusCode::FORBIDDEN, "Origin rejected").into_response();
    }
    // The REST binding of domain services takes bearer tokens only and needs no Host
    // session: it is neither `protected` nor a page, and it is never cached.
    let rest = path.starts_with("/v1/");
    let scoped = path == "/rpc" || path.starts_with("/service/");
    let external = scoped && services::credential(request.headers()).is_some();
    let protected = scoped
        || path == "/session/audit"
        || path == "/events"
        || path == "/domain-events"
        || path.starts_with("/domain-assets/")
        || path == "/setup"
        || path == "/shutdown"
        || path == "/drain"
        || path == "/capabilities"
        || path.starts_with("/materials/")
        || path.starts_with("/artifacts/");
    let _writer = if request.method() != axum::http::Method::GET
        && !matches!(path, "/drain" | "/session")
        && let Ok(w) = app.workspace()
    {
        let Some(permit) = w.enter_writer() else {
            return (StatusCode::SERVICE_UNAVAILABLE, "Host is draining").into_response();
        };
        Some(permit)
    } else {
        None
    };
    let is_page = !protected
        && !rest
        && !sandbox_asset
        && !sandbox_frame
        && path != "/connection"
        && path != "/session"
        && !path.contains('.');
    if protected && !external {
        let Some(lease) = app.sessions.lease(request.headers()) else {
            return (StatusCode::UNAUTHORIZED, "Host session required").into_response();
        };
        if (matches!(path, "/setup" | "/shutdown" | "/drain") && !lease.principal.operator)
            || (lease.principal.grant.is_some() && !matches!(path, "/rpc" | "/session/audit"))
        {
            return (StatusCode::FORBIDDEN, "Operator required").into_response();
        }
        request.extensions_mut().insert(lease);
    }
    let mut response = app.event_admission.dispatch(request, next).await;
    response.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    response
        .headers_mut()
        .insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    if probe_frame {
        response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
            "sandbox allow-scripts; default-src 'none'; script-src 'self'; connect-src http: https:; frame-ancestors 'self'; base-uri 'none'; form-action 'none'",
        ));
    } else if (sandbox_frame || sandbox_asset)
        && !response
            .headers()
            .contains_key(header::CONTENT_SECURITY_POLICY)
    {
        response.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("sandbox; default-src 'none'; frame-ancestors 'none'"),
        );
    } else if !sandbox_frame && !sandbox_asset {
        response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data: blob:; frame-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'"));
    }
    if sandbox_asset {
        response.headers_mut().insert(
            "cross-origin-resource-policy",
            HeaderValue::from_static("cross-origin"),
        );
    }
    if protected || rest || is_page || sandbox_asset || sandbox_frame || probe_frame {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}
// Discovery carries no dataset, account, session or project information. It is
// the only cross-origin endpoint; actual work stays on the selected origin.
async fn connection(State(app): State<Arc<App>>) -> Response {
    let status = if app.stopping.load(Ordering::Relaxed) {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::OK
    };
    (
        status,
        [
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Json(
            json!({"product":"devdesk","protocol_version":1,"authentication_required":true,
            "drain":cfg!(unix)}),
        ),
    )
        .into_response()
}
async fn session(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let exchanged = tokio::task::spawn_blocking(move || {
        app.sessions.exchange(
            body["access_token"].as_str().unwrap_or(""),
            peer.ip(),
            &headers,
        )
    })
    .await
    .unwrap_or(Err(sessions::ExchangeError::Full));
    let mut response = match exchanged {
        Ok(cookie) => ([(header::SET_COOKIE, cookie)], Json(json!({"ok":true}))).into_response(),
        Err(sessions::ExchangeError::Invalid) => (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"authentication_required"})),
        )
            .into_response(),
        Err(sessions::ExchangeError::Limited) => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "60")],
            Json(json!({"error":"authentication_rate_limited"})),
        )
            .into_response(),
        Err(sessions::ExchangeError::Full) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[derive(serde::Deserialize)]
struct AuditPage {
    #[serde(rename = "self")]
    own: Option<usize>,
    offset: Option<usize>,
    project_id: Option<String>,
}

async fn audit_page(
    State(app): State<Arc<App>>,
    Extension(lease): Extension<sessions::Lease>,
    Query(query): Query<AuditPage>,
) -> Response {
    match tokio::task::spawn_blocking(move || {
        if query.own == Some(1) {
            let mut value = app.sessions.self_access(&lease)?;
            let principal = &lease.principal;
            let project = if let Some(grant) = principal.grant.as_ref() {
                Some(grant.project_id.as_str())
            } else if principal.operator {
                query.project_id.as_deref()
            } else {
                None
            };
            if let Some(project) = project
                && let Some((id, epoch)) = app
                    .workspace()?
                    .domain_packages()?
                    .project_binding(project)?
            {
                value["domain_id"] = json!(id);
                value["domain_epoch"] = json!(epoch);
            }
            Ok(value)
        } else {
            app.sessions.audit_page(&lease, query.offset.unwrap_or(0))
        }
    })
    .await
    {
        Ok(Ok(page)) => ([(header::CACHE_CONTROL, "no-store")], Json(page)).into_response(),
        Ok(Err(e)) if e.code == "permission_denied" => StatusCode::FORBIDDEN.into_response(),
        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
async fn revoke_session(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let previous = app.sessions.lease(&headers);
    let cookie = app.sessions.revoke(&headers);
    if let Some(lease) = previous
        && app
            .sessions
            .audit(Some(&lease.principal), "identity.logout", "revoked", None)
            .is_err()
    {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::SET_COOKIE, cookie)],
        )
            .into_response();
    }
    (
        StatusCode::NO_CONTENT,
        [
            (header::SET_COOKIE, cookie),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
    )
        .into_response()
}

fn connection_origin(value: &str) -> devdesk_domain::Result<String> {
    let url = url::Url::parse(value).map_err(|_| {
        err(
            "invalid_params",
            "无效的 --public-url，需为 http(s)://主机:端口",
        )
    })?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port() == Some(0)
    {
        return Err(err(
            "invalid_params",
            "--public-url 仅包含 http(s)://主机:端口，不包含路径、账号或参数",
        ));
    }
    Ok(url.origin().ascii_serialization())
}

fn connection_key(
    listen: std::net::IpAddr,
    public_url: bool,
    value: Option<String>,
) -> devdesk_domain::Result<Option<String>> {
    if listen.is_unspecified() && !public_url {
        return Err(err(
            "invalid_params",
            "监听所有网卡时需用 --public-url 指定客户端连接地址",
        ));
    }
    if let Some(value) = value {
        if !(32..=512).contains(&value.len()) || !value.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(err(
                "invalid_params",
                "DEVDESK_ACCESS_TOKEN 需为 32–512 位非空白 ASCII 字符",
            ));
        }
        Ok(Some(value))
    } else if !listen.is_loopback() || public_url {
        Err(err(
            "authentication_required",
            "远程监听需先配置 DEVDESK_ACCESS_TOKEN（至少 32 位随机连接密钥）",
        ))
    } else {
        Ok(None)
    }
}
async fn static_file(State(app): State<Arc<App>>, request: Request) -> Response {
    let path = request.uri().path().trim_start_matches('/');
    let key = if path.is_empty() { "index.html" } else { path };
    if !devdesk_adapters::domain_packages::safe_path(key) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let key = if key.contains('.') { key } else { "index.html" };
    let file = match &app.web_root {
        Some(root) => tokio::fs::read(root.join(key)).await.ok(),
        None => None,
    };
    match file {
        Some(file) => (
            [(
                header::CONTENT_TYPE,
                mime_guess::from_path(key)
                    .first_or_octet_stream()
                    .to_string(),
            )],
            file,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "Not found").into_response(),
    }
}
thread_local! {
    static READ_CANCELLATION: std::cell::RefCell<Option<Arc<AtomicBool>>> = const { std::cell::RefCell::new(None) };
}
struct ReadCancellation;
impl ReadCancellation {
    fn enter(flag: Option<Arc<AtomicBool>>) -> Self {
        READ_CANCELLATION.with(|slot| *slot.borrow_mut() = flag);
        Self
    }
}
impl Drop for ReadCancellation {
    fn drop(&mut self) {
        READ_CANCELLATION.with(|slot| slot.borrow_mut().take());
    }
}
fn check_read_cancelled() -> devdesk_domain::Result<()> {
    if READ_CANCELLATION.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }) {
        devdesk_adapters::performance::record("rpc.cancelled", 0.0);
        return Err(devdesk_domain::err("cancelled", "读取已取消"));
    }
    Ok(())
}
#[test]
fn cancelled_read_scope_is_checked_before_compilation_and_cleared_afterwards() {
    let flag = Arc::new(AtomicBool::new(false));
    {
        let _scope = ReadCancellation::enter(Some(flag.clone()));
        assert!(check_read_cancelled().is_ok());
        flag.store(true, Ordering::Relaxed);
        assert_eq!(check_read_cancelled().unwrap_err().code, "cancelled");
    }
    assert!(check_read_cancelled().is_ok());
}

// HTTP cancellation can skip queued read work. Already-running synchronous compilers
// finish normally; mutating commands always retain their existing completion semantics.
struct ReadLifetime(Arc<AtomicBool>);
impl Drop for ReadLifetime {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}
async fn rpc(
    State(app): State<Arc<App>>,
    lease: Option<Extension<sessions::Lease>>,
    headers: HeaderMap,
    request: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let request =
        match request {
            Ok(Json(value)) => value,
            Err(_) => return Json(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            )
            .into_response(),
        };
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    if request["jsonrpc"] != "2.0" || !request["method"].is_string() || request.get("id").is_none()
    {
        return Json(
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32600,"message":"Invalid request"}}),
        )
        .into_response();
    }
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let measure = performance_logging();
    let request_id = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let trace_id = headers
        .get("x-devdesk-trace-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| uuid::Uuid::parse_str(value).ok())
        .map(|value| value.simple().to_string());
    let submitted = std::time::Instant::now();
    let method = request["method"].as_str().unwrap().to_string();
    let mut params = request.get("params").cloned().unwrap_or(json!({}));
    if let Some(secret) = services::credential(&headers) {
        return services::external_rpc(app, secret, id, method, params).await;
    }
    let Some(Extension(lease)) = lease else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let bridge_token = request.get("domain_bridge").cloned();
    let via_service = matches!(method.as_str(), "service.query" | "service.command")
        && params.get("resource").is_none()
        && !(method == "service.query" && params["operation"] == "targets");
    let method = if via_service {
        match services::workbench::resolve(&app, &method, &params, bridge_token.as_ref()) {
            Ok((target, input)) => {
                params = input;
                target
            }
            Err(e) => {
                return Json(json!({"jsonrpc":"2.0","id":id,"error":failure(e)})).into_response();
            }
        }
    } else {
        method
    };
    let operator_confirmed = request["operator_confirmed"] == true;
    let channel = client_channel(&headers);
    let cancelled = Arc::new(AtomicBool::new(false));
    let _lifetime = ReadLifetime(cancelled.clone());
    let read = method.starts_with("query.")
        || matches!(method.as_str(), "models.list" | "codex.auth.models");
    let fallback_id = id.clone();
    let result = tokio::task::spawn_blocking(move || {
        let trace = measure.then(devdesk_adapters::performance::Trace::start);
        let _read_scope=ReadCancellation::enter(read.then(||cancelled.clone()));
        let queue_ms = submitted.elapsed().as_secs_f64()*1000.0;
        devdesk_adapters::performance::record("worker.queue_wait", queue_ms);
        let dispatch_started = std::time::Instant::now();
        let command_id=params.get("command_id").cloned();
        let result = (|| {
            let _span = devdesk_adapters::performance::Span::new("rpc.dispatch");
            let admission = app.sessions.admit(&lease,&method,&params,bridge_token.is_some())?;
            let mut principal = admission.principal(&lease,&method,&params)?;
            principal.channel = Some(channel.clone());
            if matches!(method.as_str(),"workflow.decision.request" | "workflow.decision.resolve") &&
               ["operator","subject_id","actor","signer","grant"].iter().any(|k|request.get(*k).is_some() || params.get(*k).is_some()) {
                return Err(err("permission_denied","请求不能指定认证主体"));
            }
            let claims = bridge_token.as_ref()
                .map(|token| domain_sandbox::authorize_rpc(&app, token, &method, &mut params,via_service))
                .transpose()?;
            let invocation = if let Some(claims) = &claims {
                if !lease.principal.operator && !domain_sandbox::client_read(&method) {
                    return Err(err("permission_denied", "此会话仅支持读取"));
                }
                if devdesk_core::InvocationContext::requires_operator(&method) {
                    if !lease.principal.operator {
                        return Err(err("permission_denied", "此操作需要操作员授权"));
                    }
                    if !operator_confirmed {
                        return Err(err("operator_confirmation_required", "请在工作台确认此操作"));
                    }
                    workspace::RequestOrigin::Operator(&principal)
                } else {
                    workspace::RequestOrigin::DomainFrame(claims.domain_id())
                }
            } else if lease.principal.operator || lease.principal.grant.is_some() {
                workspace::RequestOrigin::Operator(&principal)
            } else if domain_sandbox::client_read(&method) {
                workspace::RequestOrigin::Client
            } else {
                return Err(err("permission_denied", "此操作需要操作员授权"));
            };
            let mut outcome = if read && cancelled.load(Ordering::Relaxed) {
                Err(devdesk_domain::err("cancelled", "读取已取消"))
            } else if method.starts_with("service.") {
                services::local(&app,&principal,claims.is_some(),&method,&params)
                    .map(|value| workspace::RpcOutcome { value, commit: None })
            } else if method.starts_with("material.") {
                materials::dispatch(&app, &lease, &method, &params, claims.is_some())
                    .map(|value| workspace::RpcOutcome { value, commit: None })
            } else if domains::method(&method) {
                domains::dispatch(&app, &method, params, invocation).map(|value| workspace::RpcOutcome { value, commit: None })
            } else {
                let idempotent = !read && command_id.is_some();
                retry_busy_write(idempotent, OPERATOR_BUSY_WAIT, || {
                    app.workspace().and_then(|w| w.dispatch_http_rpc(&method, params.clone(), invocation))
                })
            }?;
            if let Some(claims) = claims {
                claims.scope_response(&method, &mut outcome.value);
            }
            Ok::<_, Error>(outcome)
        })();
        if (!read || result.is_err()) && let Err(e)=app.sessions.audit(Some(&lease.principal),&method,
            result.as_ref().err().map_or("accepted", |e|e.code.as_str()),command_id.as_ref()) {
            eprintln!("{}",e.code);
        }
        let dispatch_ms = dispatch_started.elapsed().as_secs_f64()*1000.0;
        let success = result.is_ok();
        let error_code = result.as_ref().err().map(|error| error.code.clone());
        let purge_diagnostic = result.as_ref().err().and_then(|error| {
            purge_blocker(error).map(|blocker| (error.message.clone(), blocker.clone()))
        });
        let workflow_diagnostic = result.as_ref().err()
            .filter(|error| error.code == "workflow_revision_unavailable")
            .map(|error| (error.message.clone(), error.context.clone()));
        let body = {
            let _span = devdesk_adapters::performance::Span::new("rpc.serialize");
            let response = match result {
                Ok(outcome) => {
                    let mut response = json!({"jsonrpc":"2.0","id":id,"result":outcome.value});
                    if let Some(commit) = outcome.commit {response["meta"]=json!({"commit":commit});}
                    response
                },
                Err(e) => json!({"jsonrpc":"2.0","id":id,"error":failure(e)}),
            };
            if read && cancelled.load(Ordering::Relaxed) { Vec::new() } else { serde_json::to_vec(&response).expect("JSON RPC value") }
        };
        let milliseconds = submitted.elapsed().as_secs_f64()*1000.0;
        if let Some(trace) = trace {
            eprintln!("{}",json!({"type":"performance","request_id":request_id,"trace_id":trace_id,"method":method.chars().take(120).collect::<String>(),"success":success,"error_code":error_code,"response_bytes":body.len(),"request_ms":milliseconds,"measurement":trace.finish()}));
        }
        if (!measure || purge_diagnostic.is_some() || workflow_diagnostic.is_some())
            && should_log_rpc_diagnostic(error_code.as_deref(), milliseconds)
        {
            let mut diagnostic = json!({"type":"rpc_diagnostic","request_id":request_id,"trace_id":trace_id,"method":method.chars().take(120).collect::<String>(),"error_code":error_code,"request_ms":milliseconds,"queue_ms":queue_ms,"dispatch_ms":dispatch_ms,"response_bytes":body.len(),"client_disconnected":cancelled.load(Ordering::Relaxed)});
            if let Some((message, blocker)) = purge_diagnostic {
                diagnostic["error_message"] = json!(message);
                diagnostic["blocker"] = blocker;
            }
            if let Some((message, context)) = workflow_diagnostic {
                diagnostic["error_message"] = json!(message);
                diagnostic["context"] = json!(context);
            }
            eprintln!("{diagnostic}");
        }
        (body, milliseconds)
    }).await;
    match result {
        Ok((body, milliseconds)) => {
            let mut response = ([(header::CONTENT_TYPE,"application/json")],body).into_response();
            response.headers_mut().insert("server-timing",HeaderValue::from_str(&format!("rpc;dur={milliseconds:.3}")).expect("numeric timing"));
            response.headers_mut().insert("x-devdesk-request-id",HeaderValue::from_str(&request_id.to_string()).expect("numeric request id"));
            response
        }
        Err(e) => Json(json!({"jsonrpc":"2.0","id":fallback_id,"error":failure(err("internal",e.to_string()))})).into_response(),
    }
}
/// The client that sent a request, as it names itself (workbench, script). It
/// labels signatures for people reading them; it never grants anything.
fn client_channel(headers: &HeaderMap) -> String {
    headers
        .get("x-devdesk-client")
        .and_then(|value| value.to_str().ok())
        .filter(|value| {
            (1..=24).contains(&value.len())
                && value.starts_with(|c: char| c.is_ascii_lowercase())
                && value
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
        .unwrap_or("api")
        .to_owned()
}

/// How long an operator's write waits for the scheduler's short transactions.
const OPERATOR_BUSY_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
/// How long one attempt of an operator's write queues for the SQLite write lock.
const OPERATOR_LOCK_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// A write that lost a short storage race did not commit. When it carries a
/// command id a replay is idempotent, so it waits and tries again instead of
/// being refused while the scheduler is busy. A conflict, or a failure whose
/// effect may have happened, is returned as is.
fn retry_busy_write<T>(
    idempotent: bool,
    wait: std::time::Duration,
    mut attempt: impl FnMut() -> std::result::Result<T, Error>,
) -> std::result::Result<T, Error> {
    let deadline = std::time::Instant::now() + wait;
    let mut pause = std::time::Duration::from_millis(50);
    loop {
        // Queue for the write lock instead of giving up after the scheduler's
        // few milliseconds; the scheduler's own writes keep the short limit.
        let outcome = if idempotent {
            devdesk_adapters::with_busy_limit(OPERATOR_LOCK_WAIT, &mut attempt)
        } else {
            attempt()
        };
        match outcome {
            Err(error)
                if idempotent
                    && error.code == "storage_busy"
                    && error.execution_failure.as_ref().is_none_or(|failure| {
                        failure.effect == devdesk_domain::ExecutionFailureEffect::NotApplied
                    })
                    && std::time::Instant::now() + pause < deadline =>
            {
                std::thread::sleep(pause);
                pause = (pause * 2).min(std::time::Duration::from_secs(1));
            }
            result => return result,
        }
    }
}

fn should_log_rpc_diagnostic(error_code: Option<&str>, milliseconds: f64) -> bool {
    match error_code {
        Some(
            "storage" | "storage_busy" | "domain_entity_busy" | "workflow_revision_unavailable",
        ) => true,
        Some(_) => milliseconds >= 1500.0,
        None => false,
    }
}
fn lifecycle_error(app: &App, error: Error) -> Response {
    let status = if [
        "revision_conflict",
        "operation_in_progress",
        "invalid_state",
    ]
    .contains(&error.code.as_str())
    {
        StatusCode::CONFLICT
    } else {
        StatusCode::BAD_REQUEST
    };
    (
        status,
        Json(json!({"error":error.message,"code":error.code,"lifecycle":app.lifecycle.snapshot()})),
    )
        .into_response()
}
async fn setup(State(app): State<Arc<App>>, Json(p): Json<Value>) -> Response {
    let Some(path) = p["path"]
        .as_str()
        .filter(|path| !path.trim().is_empty() && path.len() <= 4096)
    else {
        return lifecycle_error(&app, err("invalid_params", "请输入有效的数据目录"));
    };
    let ticket = match app.lifecycle.begin(true, &p) {
        Ok(lifecycle::Admission::Replay(result)) => return Json(result).into_response(),
        Ok(lifecycle::Admission::New(ticket)) => ticket,
        Err(error) => return lifecycle_error(&app, error),
    };
    let path = PathBuf::from(path);
    // This task owns completion even if the requesting connection disappears.
    let operation = tokio::spawn(open_dataset(app.clone(), ticket, path));
    match operation.await {
        Ok(Ok(result)) => Json(result).into_response(),
        Ok(Err(error)) => lifecycle_error(&app, error),
        Err(error) => lifecycle_error(&app, err("internal", error.to_string())),
    }
}
async fn open_dataset(
    app: Arc<App>,
    ticket: lifecycle::Ticket,
    path: PathBuf,
) -> devdesk_domain::Result<Value> {
    let require_credentials = app.require_startup_credentials;
    let opened = tokio::task::spawn_blocking(move || startup_workspace(&path, require_credentials))
        .await
        .unwrap_or_else(|error| Err(err("internal", error.to_string())));
    let result = match opened {
        Ok(workspace) => publish_workspace(&app, &ticket, workspace),
        Err(error) => {
            let _ = app.lifecycle.finish_setup(&ticket, false);
            Err(error)
        }
    };
    let result = result.unwrap_or_else(|error| json!({"error":error.message,"code":error.code}));
    app.lifecycle.record(ticket, result)
}

fn publish_workspace(
    app: &Arc<App>,
    ticket: &lifecycle::Ticket,
    workspace: Arc<Workspace>,
) -> devdesk_domain::Result<Value> {
    let receipt = json!({"root":workspace.data_parent});
    {
        let mut current = app.workspace.write().map_err(|_| {
            let _ = app.lifecycle.finish_setup(ticket, false);
            workspace_publication_error()
        })?;
        app.lifecycle.finish_setup(ticket, true)?;
        workspace.bind_peer_assignments(app);
        *current = Some(workspace);
    }
    app.domain_epoch.send_modify(|_| {});
    Ok(receipt)
}

fn startup_workspace(
    path: &std::path::Path,
    require_credentials: bool,
) -> devdesk_domain::Result<Arc<Workspace>> {
    let workspace = Workspace::open(path)?;
    startup::packages(&workspace)?;
    if require_credentials || !cfg!(debug_assertions) {
        workspace.prepare_saved_credentials(require_credentials)?;
    }
    let saved = devdesk_core::settings::read(workspace.global.as_ref())?.host_tuning;
    devdesk_adapters::host_tuning::activate(saved)?;
    Ok(workspace)
}
async fn integration_oauth_callback(
    State(app): State<Arc<App>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let result = if params.contains_key("error") {
        Err(err(
            "oauth_denied",
            "授权服务未完成授权，请回到接入页面重新授权",
        ))
    } else if let (Some(state), Some(code)) = (params.get("state"), params.get("code")) {
        let app = app.clone();
        let (state, code) = (state.clone(), code.clone());
        tokio::task::spawn_blocking(move || {
            app.workspace()?.integration_oauth_callback(&state, &code)
        })
        .await
        .unwrap_or_else(|_| Err(err("oauth_failed", "授权交换未完成")))
    } else {
        Err(err("oauth_state", "缺少授权状态或授权码"))
    };
    match result {
        Ok(_) => (
            StatusCode::OK,
            "授权已完成。请关闭此页，回到 DevDesk 接入页面保存新的绑定修订。".to_owned(),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            format!(
                "授权未完成（{}）。请回到 DevDesk 接入页面重新授权。",
                e.code
            ),
        )
            .into_response(),
    }
}
async fn capabilities(
    State(app): State<Arc<App>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let (workspace, lifecycle) = {
        let current = match app.workspace_state() {
            Ok(current) => current,
            Err(error) => return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error":error.message,"code":error.code,"lifecycle":app.lifecycle.snapshot()})),
            ).into_response(),
        };
        (current.clone(), app.lifecycle.snapshot())
    };
    let providers: Vec<&str> = HARNESS_PROVIDERS.iter().map(|p| p.as_str()).collect();
    use devdesk_core::domain_protocol::Capabilities;
    let detailed = query.get("detail").is_some_and(|detail| detail == "1");
    let (domain, discovery) = if detailed {
        let (catalog, discovery) = Capabilities::current_with_discovery();
        (catalog, Some(discovery))
    } else {
        (Capabilities::current(), None)
    };
    let mut body = json!({"version":env!("CARGO_PKG_VERSION"),"protocol_version":1,"setup_required":workspace.is_none(),"lifecycle":lifecycle,"domain_protocol":domain.domain_protocol,"package_format":domain.package_format,"platform_handlers":domain.platform_handlers,"core_inputs":domain.core_inputs,"extensions":domain.extensions,"rpc":domain.rpc,"worker":devdesk_adapters::domain_packages::worker_limits(),"project_selection":"frontend","storage_layout":"global-and-project-databases","execution_mode":"live","live":"requires_registered_runtime_and_credentials","conversations":{"providers":providers,"managed_linux_workers":true,"engineering_run_contract":true},"platform":{"linux":"runtime_verified_by_reports","macos":"runtime_verified_by_reports"},"runtime":{"os":std::env::consts::OS,"arch":std::env::consts::ARCH},"harness":{"providers":providers,"capabilities":["structured-output","cancel","poll"]},"sandbox":{"provider":"docker","capabilities":["managed-container","resource-cleanup"]}});
    if let Some(discovery) = discovery {
        body["discovery"] = json!(discovery);
    }
    if detailed {
        body["assistant_protocol"] = json!(1);
    }
    Json(body).into_response()
}
async fn artifact(
    State(app): State<Arc<App>>,
    Extension(lease): Extension<sessions::Lease>,
    Path(id): Path<String>,
    Query(p): Query<HashMap<String, String>>,
) -> Response {
    let result = (|| {
        let workspace = app.workspace()?;
        let project = p.get("project_id").map(String::as_str);
        let epoch = p.get("domain_epoch").and_then(|value| value.parse().ok());
        workspace.with_public_project(project, epoch, |_| {
            let e = workspace.project_engine(project)?;
            let params = json!({"id":id});
            let _cache = devdesk_adapters::feature_read_scope(
                std::path::Path::new(&e.store.root()),
                "query.artifact",
                &params,
            );
            if !lease.principal.operator {
                e.store
                    .project_records("project.record.read", &json!({"kind":"artifacts","id":id}))?;
            }
            let v = e.query("query.artifact", &params, 4)?;
            let a: devdesk_domain::Artifact =
                serde_json::from_value(v).map_err(|e| err("internal", e.to_string()))?;
            e.artifacts.read(&a)
        })
    })();
    match result {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
                (header::CONTENT_DISPOSITION, "inline"),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => (StatusCode::NOT_FOUND, Json(failure(e))).into_response(),
    }
}
async fn authorize_event_bridge(
    State(app): State<Arc<App>>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let token = headers
        .get("x-devdesk-domain-bridge")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let project = query.get("project_id").map(String::as_str);
    let epoch = query
        .get("domain_epoch")
        .and_then(|value| value.parse().ok());
    match domain_sandbox::authorize_events(&app, token, project, epoch).and_then(|_| {
        app.workspace()?
            .with_public_project(project, epoch, |_| Ok(()))
    }) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => (StatusCode::FORBIDDEN, Json(failure(error))).into_response(),
    }
}
async fn events(
    State(app): State<Arc<App>>,
    Query(p): Query<HashMap<String, String>>,
    headers: axum::http::HeaderMap,
) -> Response {
    let workspace = match app.workspace() {
        Ok(workspace) => workspace,
        Err(e) => return (StatusCode::CONFLICT, Json(failure(e))).into_response(),
    };
    let project = p.get("project_id").map(String::as_str);
    let epoch = p.get("domain_epoch").and_then(|value| value.parse().ok());
    let bridge = p.get("domain_bridge");
    let sandbox = match bridge
        .map(|token| domain_sandbox::authorize_events(&app, token, project, epoch))
        .transpose()
    {
        Ok(claims) => claims,
        Err(error) => return (StatusCode::FORBIDDEN, Json(failure(error))).into_response(),
    };
    let pinned = workspace.with_public_project(project, epoch, |epoch| {
        let epoch = if project.is_none() {
            epoch
                .map(|epoch| workspace.domain_packages()?.pin_domain_epoch(None, epoch))
                .transpose()?
        } else {
            epoch
        };
        let (scope, engine) = workspace.event_engine(project)?;
        Ok((scope, engine, epoch))
    });
    let (scope, engine, epoch) = match pinned {
        Ok(pinned) => pinned,
        Err(e) => return (StatusCode::CONFLICT, Json(failure(e))).into_response(),
    };
    let changed = domains::until_epoch_changes(&app, workspace.clone(), epoch);
    let watch_app = app.clone();
    let changed = async move {
        if let Some(bridge) = sandbox {
            domain_sandbox::until_bridge_closes(watch_app, bridge).await;
        } else {
            changed.await;
        }
    };
    let resume = event_hub::resume_cursor(&headers, &p, &scope);
    let configuration_events =
        bridge.is_none() && p.get("configuration").is_some_and(|value| value == "true");
    let streams = workspace.event_hub(&scope, engine).and_then(|hub| {
        let clock = configuration_events
            .then(|| workspace.event_configuration_clock(epoch))
            .transpose()?;
        Ok((hub, clock))
    });
    match streams {
        Ok((hub, clock)) if p.get("tail").is_some_and(|value| value == "true") => {
            event_hub::events(app, hub, resume, clock, changed, false)
        }
        Ok((hub, clock)) => event_hub::replay(app, hub, resume.unwrap_or(0), clock, changed),
        Err(e) => (StatusCode::CONFLICT, Json(failure(e))).into_response(),
    }
}
async fn shutdown(State(app): State<Arc<App>>, Json(p): Json<Value>) -> Response {
    let ticket = match app.lifecycle.begin(false, &p) {
        Ok(lifecycle::Admission::Replay(result)) => return Json(result).into_response(),
        Ok(lifecycle::Admission::New(ticket)) => ticket,
        Err(error) => return lifecycle_error(&app, error),
    };
    let result = match app.lifecycle.record(ticket, json!({"ok":true})) {
        Ok(result) => result,
        Err(error) => return lifecycle_error(&app, error),
    };
    app.stopping.store(true, Ordering::Relaxed);
    app.shutdown.notify_waiters();
    Json(result).into_response()
}

fn termination_signal() -> std::io::Result<impl std::future::Future<Output = &'static str>> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        let mut hup = signal(SignalKind::hangup())?;
        Ok(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => "SIGINT",
                _ = term.recv() => "SIGTERM",
                _ = hup.recv() => "SIGHUP",
            }
        })
    }
    #[cfg(not(unix))]
    Ok(async {
        let _ = tokio::signal::ctrl_c().await;
        "SIGINT"
    })
}
async fn scheduler_loop(scheduler: Arc<App>) {
    loop {
        let workspace = scheduler.workspace().ok();
        let delay = workspace
            .as_ref()
            .map(|w| w.scheduler_delay())
            .unwrap_or(std::time::Duration::from_millis(75));
        let wakeup = workspace.as_ref().map(|w| w.scheduler_notify());
        let trigger = tokio::select! {
            _ = tokio::time::sleep(delay) => "fallback",
            _ = scheduler.shutdown.notified() => "shutdown",
            _ = async {
                if let Some(wakeup) = wakeup { wakeup.notified().await; }
                else { std::future::pending::<()>().await; }
            } => "notification",
        };
        let observed_at = performance_logging().then(std::time::Instant::now);
        let wake_delay = (observed_at.is_some() && trigger == "notification")
            .then(|| workspace.as_ref().and_then(|w| w.scheduler_wake_ms()))
            .flatten();
        // Coalesce bursts without accumulating missed periodic ticks. This
        // bounds scheduling work while keeping native handoffs responsive.
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        if scheduler.stopping.load(Ordering::Relaxed) {
            break;
        }
        let a = scheduler.clone();
        let result = tokio::task::spawn_blocking(move || {
                if a.stopping.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let trace = performance_logging().then(devdesk_adapters::performance::Trace::start);
                let started_at_ms = trace.as_ref().map(|_| wall_time_ms());
                if let Some(observed_at) = observed_at {
                    devdesk_adapters::performance::record(
                        "scheduler.trigger_to_tick",
                        observed_at.elapsed().as_secs_f64() * 1000.0,
                    );
                }
                let result = if let Ok(w) = a.workspace() {
                    w.tick_on_host(Some(a.clone()),|| a.stopping.load(Ordering::Relaxed))
                } else { Ok(()) };
                if let Some(trace) = trace {
                    eprintln!("{}", json!({"type":"performance","context":"workflow_tick","trigger":trigger,"wake_delay_ms":wake_delay,"started_at_ms":started_at_ms,"success":result.is_ok(),"measurement":trace.finish()}));
                }
                result
            })
            .await;
        let failure = match result {
            Ok(Err(error)) => Some(error),
            Err(error) => {
                let description = error.to_string();
                let panic_message = if error.is_panic() {
                    let payload = error.into_panic();
                    payload
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).into()))
                } else {
                    None
                };
                Some(err("scheduler_panic", description).with_context("scheduler_loop", json!({"panic_message":panic_message,"boundary_backtrace":std::backtrace::Backtrace::force_capture().to_string()})))
            }
            _ => None,
        };
        if let Some(error) = failure
            && let Some(event) = scheduler_error_event(&error)
        {
            eprintln!("{event}");
        }
    }
}
fn wall_time_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn scheduler_error_event(error: &Error) -> Option<Value> {
    if error.retryable_conflict() {
        return None;
    }
    Some(
        json!({"type":"scheduler_error","level":"error","timestamp_unix_ms":wall_time_ms(),"error":error,"scheduler_backtrace":std::backtrace::Backtrace::force_capture().to_string()}),
    )
}

#[tokio::main]
async fn main() {
    composition::register_builtin_extensions();
    if let Err(e) = run().await {
        eprintln!("DevDesk: {e}");
        std::process::exit(1);
    }
}
async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("devdesk-host {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.iter().any(|a| a == "--help") {
        println!(
            "DevDesk {}\nUsage: devdesk-host [--data PATH | --setup] [--host IP] [--port 4317] [--public-url http(s)://HOST:PORT] [--web-dir DIR] [--bootstrap-file PATH] [--prepare-credentials]\n                    [--builtin-packages DIR [--enable-builtin-packages]] [--trial-web-root DIR --trial-browser FILE]\n       devdesk-host --data PATH --authorize-credential REFERENCE\n       devdesk-host sandbox-policy --print|--check|--install\n       devdesk-host storage plan|migrate|upgrade-global|rollback --data PATH\nDefault data parent: ./data. Use --setup to choose a data parent in the Web setup page.\nDefault host: 127.0.0.1. Remote listening requires DEVDESK_ACCESS_TOKEN (32+ characters).\nWithout --web-dir the Host serves the client protocol only.\n--prepare-credentials requires startup credential checks to succeed before opening the workspace.\n--builtin-packages compares the enabled packages with the ZIPs in DIR and reports differences. With --enable-builtin-packages newer versions are installed and enabled at start.\n--trial-web-root and --trial-browser select the page check of service trials (same as DEVDESK_TRIAL_WEB_ROOT and DEVDESK_TRIAL_BROWSER_BIN).",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }
    // The capability catalog without a dataset: what a domain package's build may rely on.
    if let [command, options @ ..] = args.as_slice()
        && command == "capabilities"
    {
        match options {
            [action] if action == "--print" => {
                devdesk_adapters::register_core_extensions();
                let mut catalog =
                    serde_json::to_value(devdesk_core::domain_protocol::Capabilities::current())?;
                catalog["host_version"] = json!(env!("CARGO_PKG_VERSION"));
                println!("{}", serde_json::to_string_pretty(&catalog)?);
            }
            [action] if action == "--describe" => {
                devdesk_adapters::register_core_extensions();
                let (capabilities, discovery) =
                    devdesk_core::domain_protocol::Capabilities::current_with_discovery();
                let mut catalog = serde_json::to_value(capabilities)?;
                catalog["discovery"] = serde_json::to_value(discovery)?;
                println!("{}", serde_json::to_string_pretty(&catalog)?);
            }
            _ => return Err("Usage: devdesk-host capabilities --print|--describe".into()),
        }
        return Ok(());
    }
    if let [command, options @ ..] = args.as_slice()
        && command == "sandbox-policy"
    {
        use devdesk_adapters::permissions::LINUX_APPARMOR_POLICY;
        match options {
            [action] if action == "--print" => {
                use std::io::Write;
                std::io::stdout()
                    .lock()
                    .write_all(LINUX_APPARMOR_POLICY.as_bytes())?;
            }
            [action] if matches!(action.as_str(), "--check" | "--install") => {
                let status = std::process::Command::new("/bin/bash")
                    .arg("-c")
                    .arg(include_str!(
                        "../../../scripts/platform/linux/install-linux-sandbox-policy.sh"
                    ))
                    .arg("devdesk-host sandbox-policy")
                    .arg(action)
                    .arg(LINUX_APPARMOR_POLICY)
                    .status()?;
                if !status.success() {
                    return Err(format!("AppArmor policy command failed ({status})").into());
                }
            }
            _ => return Err("Usage: devdesk-host sandbox-policy --print|--check|--install".into()),
        }
        return Ok(());
    }
    if args.first().is_some_and(|command| command == "storage") {
        use devdesk_adapters::schema_migration::{Action, online, run};
        if let [_, operation, data, path, option, value] = args.as_slice()
            && data == "--data"
            && !path.is_empty()
            && !value.is_empty()
        {
            let path = std::path::Path::new(path);
            let result = match (operation.as_str(),option.as_str()) {
                ("backup","--out") => online::backup(path,std::path::Path::new(value)),
                ("restore","--from") => online::restore(std::path::Path::new(value),path),
                ("admit","--reconciliation") => online::admit(path,std::path::Path::new(value)),
                _ => return Err("Usage: storage backup|restore|admit --data PATH --out|--from|--reconciliation PATH".into()),
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&result.map_err(|e| e.to_string())?)?
            );
            return Ok(());
        }
        let usage = "Usage: devdesk-host storage plan|migrate|upgrade-global|rollback --data PATH";
        let [_, operation, option, path] = args.as_slice() else {
            return Err(usage.into());
        };
        if option != "--data" || path.is_empty() {
            return Err(usage.into());
        }
        let action = match operation.as_str() {
            "plan" => Action::Plan,
            "migrate" => Action::Upgrade,
            "upgrade-global" => Action::UpgradeGlobal,
            "rollback" => Action::Rollback,
            _ => return Err(usage.into()),
        };
        println!(
            "{}",
            serde_json::to_string_pretty(&run(std::path::Path::new(path), action).map_err(
                |error| {
                    format!(
                        "{} ({})",
                        error,
                        serde_json::to_string(&error.context).unwrap_or_default()
                    )
                }
            )?)?
        );
        return Ok(());
    }
    let option = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    if args.iter().any(|a| a == "--authorize-credential") {
        let reference = option("--authorize-credential")
            .ok_or("credential authorization requires a reference")?;
        let dataset =
            option("--data").ok_or("credential authorization requires an existing dataset")?;
        let core = devdesk_adapters::core_data_root(&PathBuf::from(dataset))?;
        if !devdesk_core::authorize_extension_credential(&core, &reference)? {
            devdesk_adapters::credentials::CredentialVault::authorize_for_dataset(
                &core, &reference,
            )?;
        }
        println!("credential_authorized");
        return Ok(());
    }
    startup::name_build();
    startup::apply_trial_options(&args)?;
    startup::configure(&args)?;
    let port = option("--port")
        .unwrap_or_else(|| "4317".into())
        .parse::<u16>()?;
    let listen = option("--host")
        .unwrap_or_else(|| "127.0.0.1".into())
        .parse::<std::net::IpAddr>()?;
    let public_url = option("--public-url")
        .map(|value| connection_origin(&value))
        .transpose()?;
    let token = match std::env::var("DEVDESK_ACCESS_TOKEN") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(err("invalid_params", "DEVDESK_ACCESS_TOKEN 必须使用 ASCII 字符").into());
        }
    };
    let access_token = connection_key(listen, public_url.is_some(), token)?;
    if (!listen.is_loopback() || public_url.is_some())
        && std::env::var_os("DEVDESK_GITHUB_LOCAL_AUTH").is_some_and(|value| !value.is_empty())
    {
        return Err("DEVDESK_GITHUB_LOCAL_AUTH 仅可用于本机回环监听".into());
    }
    let startup = performance_logging().then(devdesk_adapters::performance::Trace::start);
    let base = option("--data");
    let require_startup_credentials = args.iter().any(|arg| arg == "--prepare-credentials");
    let workspace = if args.iter().any(|arg| arg == "--setup") {
        if base.is_some() {
            return Err(err("invalid_params", "--setup 和 --data 只能指定一个").into());
        }
        Ok(None)
    } else {
        startup_workspace(
            std::path::Path::new(&base.unwrap_or_else(|| "data".into())),
            require_startup_credentials,
        )
        .map(Some)
    };
    if let Some(trace) = startup {
        eprintln!(
            "{}",
            json!({"type":"performance","context":"startup","success":workspace.is_ok(),"measurement":trace.finish()})
        );
    }
    let workspace = workspace?;
    let listener = tokio::net::TcpListener::bind((listen, port)).await?;
    let origin = match public_url {
        Some(origin) => origin,
        None => connection_origin(&format!("http://{}", listener.local_addr()?))?,
    };
    let authority = origin
        .split_once("://")
        .expect("validated origin")
        .1
        .to_owned();
    let session_port = url::Url::parse(&origin)?
        .port_or_known_default()
        .expect("HTTP origin has a port");
    let web_root = option("--web-dir").map(std::fs::canonicalize).transpose()?;
    let (operator_key, source) = if let Some(token) = access_token {
        (token, "configured_token")
    } else {
        let path = option("--bootstrap-file")
            .map(PathBuf::from)
            .map_or_else(|| sessions::bootstrap_path(session_port), Ok)?;
        let key = sessions::local_key(&path)?;
        let line = format!("本机连接密钥文件 · {}", path.display());
        // An operator at a terminal needs it beside the address. Whoever captures the
        // output finds it among the diagnostics.
        if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
            println!("{line}");
        } else {
            eprintln!("{line}");
        }
        (key, "local_bootstrap")
    };
    let lease_store = workspace.as_ref().map(|w| {
        PathBuf::from(devdesk_core::ResourceCommitStore::root(w.global.as_ref()))
            .join(format!("sessions-{session_port}.json"))
    });
    let sessions = sessions::Sessions::new(
        session_port,
        origin.starts_with("https://"),
        operator_key,
        std::env::var("DEVDESK_OPERATOR_ID").unwrap_or_else(|_| {
            if source == "local_bootstrap" {
                "local-owner"
            } else {
                "configured-operator"
            }
            .into()
        }),
        source,
        std::env::var("DEVDESK_CLIENT_ACCESS_TOKEN").ok(),
    )?
    .with_principals(std::env::var_os("DEVDESK_PRINCIPALS_FILE").map(PathBuf::from))?
    .with_lease_store(lease_store)?;
    let app = Arc::new(App {
        lifecycle: lifecycle::Lifecycle::new(workspace.is_some()),
        workspace: RwLock::new(workspace),
        sessions,
        authority: authority.clone(),
        origin: origin.clone(),
        web_root,
        require_startup_credentials,
        domain_epoch: tokio::sync::watch::channel(0).0,
        event_admission: Default::default(),
        sandboxes: Default::default(),
        service_wake: Default::default(),
        stopping: AtomicBool::new(false),
        shutdown: tokio::sync::Notify::new(),
    });
    if let Some(workspace) = app.workspace_state()?.as_ref() {
        workspace.bind_peer_assignments(&app);
    }
    devdesk_adapters::harness::register_control_plane(
        listener.local_addr()?,
        url::Url::parse(&origin)?,
    )?;
    let router = router(app.clone());
    let service_task = services::start_scheduler(app.clone())?;
    let task = tokio::spawn(scheduler_loop(app.clone()));
    let signal = termination_signal()?;
    drain::watch_signal(app.clone())?;
    println!(
        "DevDesk · engineering kernel\n{origin}\nRuntime: {} / {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let exit = app.clone();
    axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move {
            let reason = tokio::select! {
                reason=signal=>reason,
                _=async {
                    // SSE subscribers share the notification. Check the durable process
                    // predicate as well, including when notification preceded this wait.
                    while !exit.stopping.load(Ordering::Relaxed) {
                        tokio::select! {
                            _=exit.shutdown.notified()=>{},
                            _=tokio::time::sleep(std::time::Duration::from_secs(1))=>{},
                        }
                    }
                }=>"http",
            };
            eprintln!("{}",json!({"type":"host_lifecycle","event":"shutdown_requested","reason":reason,"pid":std::process::id()}));
            exit.lifecycle.stop_from_signal();
            exit.stopping.store(true, Ordering::Relaxed);
            exit.shutdown.notify_waiters();
        })
        .await?;
    app.stopping.store(true, Ordering::Relaxed);
    let _ = task.await;
    app.service_wake.notify_one();
    if tokio::task::spawn_blocking(move || service_task.join())
        .await?
        .is_err()
    {
        eprintln!("service scheduler stopped unexpectedly");
    }
    if let Ok(workspace) = app.workspace() {
        tokio::task::spawn_blocking(move || {
            let stopped = workspace.stop_owned_runtime();
            devdesk_adapters::domain_packages::worker::shutdown_pool();
            devdesk_adapters::external_extensions::shutdown_external_extensions();
            stopped
        })
        .await??;
    }
    eprintln!(
        "{}",
        json!({"type":"host_lifecycle","event":"runtime_stopped","pid":std::process::id()})
    );
    Ok(())
}

#[cfg(test)]
mod connection_tests {
    use super::*;

    #[tokio::test]
    async fn incomplete_workspace_publication_is_fenced() {
        let directory = tempfile::tempdir().unwrap();
        let candidate = Workspace::open(directory.path()).unwrap();
        let app = Arc::new(App {
            lifecycle: lifecycle::Lifecycle::new(false),
            workspace: RwLock::new(None),
            sessions: sessions::Sessions::new(
                4321,
                false,
                "fixture-token".repeat(3),
                "fixture".into(),
                "test",
                None,
            )
            .unwrap(),
            authority: "127.0.0.1:4321".into(),
            origin: "http://127.0.0.1:4321".into(),
            web_root: None,
            require_startup_credentials: false,
            domain_epoch: tokio::sync::watch::channel(0).0,
            event_admission: Default::default(),
            sandboxes: Default::default(),
            service_wake: Default::default(),
            stopping: AtomicBool::new(false),
            shutdown: tokio::sync::Notify::new(),
        });
        let before = app.lifecycle.snapshot();
        let params = json!({
            "command_id": "faulted-workspace",
            "instance_id": before["instance_id"],
            "expected_revision": before["revision"],
            "path": directory.path()
        });
        let lifecycle::Admission::New(ticket) = app.lifecycle.begin(true, &params).unwrap() else {
            panic!("the setup ticket must be admitted");
        };
        let interruption = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut current = app.workspace.write().unwrap();
            *current = Some(candidate.clone());
            panic!("interrupted before completing publication");
        }));
        assert!(interruption.is_err());
        assert!(matches!(app.workspace(), Err(error) if error.code == "storage"));
        let result = publish_workspace(&app, &ticket, candidate).unwrap_err();
        let receipt = app
            .lifecycle
            .record(ticket, json!({"code": result.code}))
            .unwrap();
        assert_eq!(receipt["lifecycle"]["status"], "uninitialized");
        assert_eq!(receipt["lifecycle"]["revision"], 2);
        assert!(matches!(
            app.lifecycle.begin(true, &params),
            Ok(lifecycle::Admission::Replay(replayed)) if replayed == receipt
        ));
        assert_eq!(
            capabilities(State(app), Query(HashMap::new()))
                .await
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    fn capabilities_test_app() -> Arc<App> {
        Arc::new(App {
            lifecycle: lifecycle::Lifecycle::new(false),
            workspace: RwLock::new(None),
            sessions: sessions::Sessions::new(
                4321,
                false,
                "fixture-token".repeat(3),
                "fixture".into(),
                "test",
                None,
            )
            .unwrap(),
            authority: "127.0.0.1:4321".into(),
            origin: "http://127.0.0.1:4321".into(),
            web_root: None,
            require_startup_credentials: false,
            domain_epoch: tokio::sync::watch::channel(0).0,
            event_admission: Default::default(),
            sandboxes: Default::default(),
            service_wake: Default::default(),
            stopping: AtomicBool::new(false),
            shutdown: tokio::sync::Notify::new(),
        })
    }

    async fn capabilities_body(query: HashMap<String, String>) -> Value {
        let app = capabilities_test_app();
        let response = capabilities(State(app), Query(query)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn capabilities_detail_1_exposes_integer_assistant_protocol() {
        let body = capabilities_body(HashMap::from([("detail".to_string(), "1".to_string())])).await;
        let protocol = body.get("assistant_protocol").expect("顶层键必须存在");
        assert!(protocol.is_i64());
        assert_eq!(protocol, &json!(1));
    }

    #[tokio::test]
    async fn capabilities_without_detail_omits_assistant_protocol() {
        let body = capabilities_body(HashMap::new()).await;
        assert!(body.get("assistant_protocol").is_none());
        assert!(body.get("version").is_some());
    }

    #[tokio::test]
    async fn capabilities_detail_0_omits_assistant_protocol() {
        let body = capabilities_body(HashMap::from([("detail".to_string(), "0".to_string())])).await;
        assert!(body.get("assistant_protocol").is_none());
    }

    #[tokio::test]
    async fn capabilities_detail_1_keeps_all_existing_top_level_keys() {
        let plain = capabilities_body(HashMap::new()).await;
        let detailed =
            capabilities_body(HashMap::from([("detail".to_string(), "1".to_string())])).await;
        for key in plain.as_object().unwrap().keys() {
            assert!(
                detailed.get(key).is_some(),
                "既有顶层键 {key} 不得缺失"
            );
            assert_eq!(plain[key].is_string(), detailed[key].is_string());
        }
        assert!(plain.get("assistant_protocol").is_none());
        assert!(detailed.get("assistant_protocol").is_some());
        assert!(detailed.get("discovery").is_some());
    }

    #[test]
    fn remote_listeners_require_a_key_and_wildcards_require_an_address() {
        assert_eq!(
            connection_key("127.0.0.1".parse().unwrap(), false, None).unwrap(),
            None
        );
        assert!(connection_key("192.0.2.10".parse().unwrap(), false, None).is_err());
        assert!(connection_key("127.0.0.1".parse().unwrap(), true, None).is_err());
        assert!(connection_key("0.0.0.0".parse().unwrap(), false, Some("x".repeat(32))).is_err());
        assert!(connection_key("0.0.0.0".parse().unwrap(), true, Some("x".repeat(32))).is_ok());
        assert!(connection_key("::1".parse().unwrap(), false, Some("short".into())).is_err());
    }

    #[test]
    fn an_error_keeps_its_code_and_a_handler_refusal_its_own() {
        assert_eq!(
            failure(err("invalid_params", "缺少 x")),
            json!({"code": -32602, "message": "缺少 x", "data": {"code": "invalid_params"}})
        );
        let refusal = err("domain_handler_rejected", "订单结构不合法").with_context(
            "domain handler",
            json!({"handler": "shop.order.validate", "handler_code": "order_invalid"}),
        );
        assert_eq!(
            failure(refusal),
            json!({"code": -32000, "message": "订单结构不合法", "data": {
                "code": "domain_handler_rejected", "handler": "shop.order.validate",
                "handler_code": "order_invalid"}})
        );
    }

    #[test]
    fn public_addresses_are_canonical_origins_without_embedded_credentials() {
        assert_eq!(
            connection_origin("https://KERNEL.example:443/").unwrap(),
            "https://kernel.example"
        );
        assert_eq!(
            connection_origin("http://[::1]:4317/").unwrap(),
            "http://[::1]:4317"
        );
        for invalid in [
            "file:///tmp",
            "http://user:secret@localhost:4317",
            "http://localhost:4317/path",
            "http://localhost/?token=secret",
            "http://localhost/#secret",
            "http://localhost:0",
        ] {
            assert!(connection_origin(invalid).is_err(), "{invalid}");
        }
    }
}

fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/connection", get(connection))
        .route("/session/audit", get(audit_page))
        .route(
            "/session",
            post(session)
                .delete(revoke_session)
                .layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/rpc",
            post(rpc).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
        .route(
            "/oauth/integrations/callback",
            get(integration_oauth_callback),
        )
        .route("/setup", post(setup))
        .route("/shutdown", post(shutdown))
        .route("/drain", post(drain::start).get(drain::status))
        .route("/capabilities", get(capabilities))
        .route("/events", get(events).head(authorize_event_bridge))
        .route("/domain-events", get(domains::events))
        .route(
            "/domain-assets/{domain_id}/{epoch}/{digest}/{*path}",
            get(domains::asset),
        )
        .route(
            "/domain-sandbox/{domain_id}/{epoch}/{digest}/{contribution}",
            get(domain_sandbox::frame),
        )
        .route(
            "/sandbox-assets/{asset_token}/{*path}",
            get(domain_sandbox::asset),
        )
        .route("/service/chunk", post(services::chunk))
        .route("/service/file", get(services::file))
        .route("/service/events", get(services::events))
        .route("/service/feed", get(services::feed))
        .route(
            "/v1/projects/{project}/services/{service}/versions/{version}",
            get(services::rest::describe),
        )
        .route(
            "/v1/projects/{project}/services/{service}/versions/{version}/openapi",
            get(services::rest::openapi),
        )
        .route(
            "/v1/projects/{project}/services/{service}/versions/{version}/requests",
            post(services::rest::submit)
                .get(services::rest::list_requests)
                .layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
        .route(
            "/v1/projects/{project}/services/{service}/versions/{version}/events",
            get(services::rest::scope_events),
        )
        .route(
            "/v1/projects/{project}/services/{service}/versions/{version}/queries/{resource}",
            post(services::rest::query),
        )
        .route(
            "/v1/projects/{project}/services/{service}/versions/{version}/commands/{resource}",
            post(services::rest::command).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
        .route(
            "/v1/projects/{project}/services/{service}/versions/{version}/uploads",
            post(services::rest::upload_begin),
        )
        .route(
            "/v1/projects/{project}/services/{service}/versions/{version}/uploads/{upload}/chunks",
            post(services::rest::upload_chunk),
        )
        .route(
            "/v1/projects/{project}/services/{service}/versions/{version}/uploads/{upload}/commit",
            post(services::rest::upload_commit),
        )
        .route(
            "/v1/projects/{project}/services/{service}/versions/{version}/uploads/{upload}/cancel",
            post(services::rest::upload_cancel),
        )
        .route("/v1/requests/{request}", get(services::rest::get_request))
        .route("/v1/requests/{request}/files", get(services::rest::files))
        .route(
            "/v1/requests/{request}/files/{file}",
            get(services::rest::download),
        )
        .route(
            "/v1/requests/{request}/events",
            get(services::rest::request_events),
        )
        .route(
            "/v1/requests/{request}/interaction-link",
            get(services::rest::interaction_link),
        )
        .route(
            "/v1/requests/{request}/cancel",
            post(services::rest::cancel),
        )
        .route(
            "/v1/requests/{request}/acknowledge",
            post(services::rest::acknowledge),
        )
        .route(
            "/v1/requests/{request}/feedback",
            post(services::rest::feedback),
        )
        .route(
            "/v1/requests/{request}/interactions/{interaction}/respond",
            post(services::rest::respond),
        )
        .route("/materials/chunk", post(materials::chunk))
        .route("/materials/content", post(materials::content))
        .route("/artifacts/{id}", get(artifact))
        .fallback(static_file)
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app.clone())
}

#[cfg(all(test, feature = "builtin-engineering"))]
#[path = "diagnostics/active_frontend_performance.rs"]
mod active_frontend_performance;
#[cfg(test)]
#[path = "diagnostics/loading_performance.rs"]
mod loading_performance;
#[cfg(all(test, feature = "builtin-engineering"))]
#[path = "diagnostics/workflow_snapshot.rs"]
mod workflow_snapshot;

fn performance_logging() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("DEVDESK_PERF_LOG").is_ok_and(|value| value == "1"))
}

#[test]
fn an_idempotent_write_that_lost_a_storage_race_waits_instead_of_failing() {
    let wait = std::time::Duration::from_millis(400);
    let mut calls = 0;
    let busy = || err("storage_busy", "short transaction");
    let result = retry_busy_write(true, wait, || {
        calls += 1;
        if calls < 3 { Err(busy()) } else { Ok(calls) }
    });
    assert_eq!(result.unwrap(), 3);
    // Without a command id the write is not known to be idempotent.
    calls = 0;
    assert!(
        retry_busy_write(false, wait, || {
            calls += 1;
            Err::<(), _>(busy())
        })
        .is_err()
    );
    assert_eq!(calls, 1);
    // A conflict or an effect that may have happened is returned at once.
    calls = 0;
    assert!(
        retry_busy_write(true, wait, || {
            calls += 1;
            Err::<(), _>(err("revision_conflict", "stale"))
        })
        .is_err()
    );
    assert_eq!(calls, 1);
    calls = 0;
    assert!(
        retry_busy_write(true, wait, || {
            calls += 1;
            Err::<(), _>(busy().technical_unknown())
        })
        .is_err()
    );
    assert_eq!(calls, 1);
    // It gives up when the wait is spent.
    let started = std::time::Instant::now();
    assert_eq!(
        retry_busy_write(true, wait, || Err::<(), _>(busy()))
            .unwrap_err()
            .code,
        "storage_busy"
    );
    assert!(started.elapsed() < wait * 3);
}

#[test]
fn a_request_names_its_client_or_counts_as_api() {
    let with = |value: &str| {
        let mut headers = HeaderMap::new();
        headers.insert("x-devdesk-client", HeaderValue::from_str(value).unwrap());
        client_channel(&headers)
    };
    assert_eq!(client_channel(&HeaderMap::new()), "api");
    assert_eq!(with("workbench"), "workbench");
    assert_eq!(with("script"), "script");
    for odd in ["Workbench", "a b", "-x", "x".repeat(25).as_str()] {
        assert_eq!(with(odd), "api", "{odd}");
    }
}

#[test]
fn rpc_diagnostics_keep_storage_errors_purge_blockers_and_slow_failures() {
    assert!(!should_log_rpc_diagnostic(None, 4039.0));
    assert!(!should_log_rpc_diagnostic(Some("invalid_params"), 20.0));
    assert!(should_log_rpc_diagnostic(Some("provider_io"), 4039.0));
    assert!(should_log_rpc_diagnostic(Some("storage"), 5.0));
    assert!(should_log_rpc_diagnostic(Some("storage_busy"), 5.0));
    assert!(should_log_rpc_diagnostic(Some("domain_entity_busy"), 5.0));
    assert!(should_log_rpc_diagnostic(
        Some("workflow_revision_unavailable"),
        5.0
    ));
}

#[cfg(test)]
mod scheduler_diagnostic_tests {
    use super::*;
    #[test]
    fn normal_conflicts_do_not_log_as_errors_and_real_faults_keep_full_context() {
        assert!(scheduler_error_event(&err("revision_conflict", "stale step")).is_none());
        assert!(scheduler_error_event(&err("storage_busy", "short transaction")).is_none());
        assert!(
            scheduler_error_event(&err("revision_conflict", "unknown effect").technical_unknown())
                .is_some()
        );
        let error = err("storage", "SQL read failed").with_context("scheduler worker", json!({"project_id":"project","stage":"workflows","workflow_instance_id":"workflow","execution_id":"step","boundary_backtrace":"stack trace"}));
        let event = scheduler_error_event(&error).unwrap();
        assert_eq!(event["type"], "scheduler_error");
        assert_eq!(event["error"]["message"], "SQL read failed");
        assert!(event["error"]["location"].is_object());
        assert_eq!(
            event["error"]["context"][0]["details"]["execution_id"],
            "step"
        );
        assert_eq!(
            event["error"]["context"][0]["details"]["boundary_backtrace"],
            "stack trace"
        );
        assert!(serde_json::from_str::<Value>(&event.to_string()).is_ok());
    }
}
