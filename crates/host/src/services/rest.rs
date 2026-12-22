//! REST binding of the domain service API (`/v1/...`). A thin adapter: every route turns its
//! path, query, body and `Idempotency-Key` into the parameters of one `service.*` method and
//! calls the same `dispatch` as the JSON-RPC binding, so both bindings share authorization,
//! idempotency and results. Only bearer tokens are accepted; failures are RFC 9457 problems.
use super::*;
use crate::{
    Event, HeaderMap, HeaderValue, IntoResponse, Json, KeepAlive, Path, Query, Response, Sse,
    State, StatusCode, header, stream,
};
use axum::{body::Bytes, http::Uri};
use serde_json::Map;
use std::{collections::HashMap, convert::Infallible, time::Duration};

type ScopePath = Path<(String, String, String)>;
type Params = HashMap<String, String>;

/// Keys the route path fixes. A body that repeats one is refused instead of silently merged.
pub(super) const PATH_KEYS: [&str; 8] = [
    "project_id",
    "service",
    "version",
    "request_id",
    "interaction_id",
    "resource",
    "upload_id",
    "file_id",
];
const IDEMPOTENCY_KEY: &str = "idempotency-key";

/// What a route addresses: a service version of a project, or one request.
pub(super) enum Target {
    Scope(String, String, String),
    Request(String),
}
impl Target {
    fn scope((project, service, version): (String, String, String)) -> Self {
        Self::Scope(project, service, version)
    }
    /// Authenticates the token, then yields the scope parameters. A request is looked up
    /// only after the token is known to be live, so an unauthenticated caller cannot probe
    /// which request ids exist. Unknown and invisible requests are both `permission_denied`.
    pub(super) fn resolve(&self, app: &App, secret: &str) -> Result<Value> {
        let w = app.workspace()?;
        let db = Ledger::open(&w)?;
        let tx = db.read();
        Access::grant(&tx, secret)?;
        match self {
            Self::Scope(project, service, version) => Ok(json!({
                "project_id": project, "service": service,
                "version": version.parse::<u64>().map_err(|_| invalid())?,
            })),
            Self::Request(id) => {
                let r = tx.load(id)?;
                Ok(json!({"project_id":r["project_id"],"service":r["service"],
                    "version":r["version"],"request_id":id}))
            }
        }
    }
}

pub(super) fn bearer(h: &HeaderMap) -> Result<String> {
    credential(h).ok_or_else(unauthenticated)
}

/// A JSON object body; an empty body is an empty object.
pub(super) fn body(bytes: &[u8]) -> Result<Map<String, Value>> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice(bytes) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(err("invalid_params", "请求体须是 JSON 对象")),
    }
}

/// Method parameters from a body: path keys are refused and `Idempotency-Key` becomes `key`
/// (`request_key` or `command_id`). Host-only parameters are never added here; a body that
/// carries one is refused by `dispatch` exactly as on `/rpc`.
pub(super) fn params(
    mut body: Map<String, Value>,
    h: &HeaderMap,
    key: Option<&str>,
) -> Result<Value> {
    if let Some(k) = PATH_KEYS.iter().find(|k| body.contains_key(**k)) {
        return Err(err(
            "invalid_params",
            format!("参数 {k} 由路径给出，不能放在请求体"),
        ));
    }
    if let (Some(name), Some(value)) = (key, h.get(IDEMPOTENCY_KEY)) {
        let value = value
            .to_str()
            .ok()
            .filter(|v| !v.trim().is_empty() && v.len() <= 256)
            .ok_or_else(|| err("invalid_params", "Idempotency-Key 无效"))?;
        if body.get(name).is_some_and(|prior| prior != value) {
            return Err(err(
                "invalid_params",
                format!("Idempotency-Key 与请求体的 {name} 不一致"),
            ));
        }
        body.insert(name.to_owned(), json!(value));
    }
    Ok(Value::Object(body))
}

/// Unsigned integer query parameters (`limit`, `cursor`, `offset`, `revision`).
pub(super) fn numbers(q: &Params, keys: &[&str]) -> Result<Value> {
    let mut p = json!({});
    for k in keys {
        if let Some(v) = q.get(*k) {
            p[*k] = json!(v.parse::<u64>().map_err(|_| invalid())?);
        }
    }
    Ok(p)
}

fn with(mut p: Value, key: &str, value: impl Into<Value>) -> Value {
    p[key] = value.into();
    p
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|_| Err(err(problem::INTERNAL, "服务处理中断，请重试")))
}

/// Authenticates, resolves the target and runs `method` through the shared dispatcher.
async fn call(
    app: Arc<App>,
    h: HeaderMap,
    target: Target,
    method: &'static str,
    extra: Result<Value>,
    chunk: Option<Bytes>,
) -> Result<Value> {
    blocking(move || {
        let secret = bearer(&h)?;
        let mut p = target.resolve(&app, &secret)?;
        if let Some(extra) = extra?.as_object() {
            for (k, v) in extra {
                if p.get(k).is_none() {
                    p[k] = v.clone();
                }
            }
        }
        dispatch(
            &app,
            &Credential::Bearer(secret),
            method,
            &p,
            chunk.as_deref(),
        )
    })
    .await
}

fn reply(out: Result<Value>, status: StatusCode, uri: &Uri) -> Response {
    match out {
        Ok(v) => (status, Json(v)).into_response(),
        Err(e) => problem::response(e, uri.path()),
    }
}

pub(crate) async fn describe(
    State(app): State<Arc<App>>,
    Path(scope): ScopePath,
    uri: Uri,
    h: HeaderMap,
) -> Response {
    let out = call(
        app,
        h,
        Target::scope(scope),
        "service.describe",
        Ok(json!({})),
        None,
    );
    reply(out.await, StatusCode::OK, &uri)
}

pub(crate) async fn openapi(
    State(app): State<Arc<App>>,
    Path(scope): ScopePath,
    uri: Uri,
    h: HeaderMap,
) -> Response {
    let project = scope.0.clone();
    let out = call(
        app,
        h,
        Target::scope(scope),
        "service.describe",
        Ok(json!({})),
        None,
    )
    .await
    .and_then(|def| openapi::document(&def, &project));
    reply(out, StatusCode::OK, &uri)
}

pub(crate) async fn submit(
    State(app): State<Arc<App>>,
    Path(scope): ScopePath,
    uri: Uri,
    h: HeaderMap,
    bytes: Bytes,
) -> Response {
    let extra = body(&bytes).and_then(|b| params(b, &h, Some("request_key")));
    let out = call(app, h, Target::scope(scope), "service.submit", extra, None).await;
    let location = out
        .as_ref()
        .ok()
        .and_then(|r| r["request_id"].as_str())
        .and_then(|id| HeaderValue::from_str(&format!("/v1/requests/{id}")).ok());
    let mut response = reply(out, StatusCode::CREATED, &uri);
    if let Some(location) = location {
        response.headers_mut().insert(header::LOCATION, location);
    }
    response
}

pub(crate) async fn list_requests(
    State(app): State<Arc<App>>,
    Path(scope): ScopePath,
    Query(q): Query<Params>,
    uri: Uri,
    h: HeaderMap,
) -> Response {
    let extra = numbers(&q, &["limit", "cursor"]);
    let out = call(
        app,
        h,
        Target::scope(scope),
        "service.list_requests",
        extra,
        None,
    );
    reply(out.await, StatusCode::OK, &uri)
}

async fn resource(
    app: Arc<App>,
    (project, service, version, resource): (String, String, String, String),
    h: HeaderMap,
    bytes: Bytes,
    method: &'static str,
) -> Result<Value> {
    let key = (method == "service.command").then_some("command_id");
    let extra = body(&bytes)
        .and_then(|b| params(b, &h, key))
        .map(|p| with(p, "resource", resource));
    let target = Target::Scope(project, service, version);
    call(app, h, target, method, extra, None).await
}

pub(crate) async fn query(
    State(app): State<Arc<App>>,
    Path(path): Path<(String, String, String, String)>,
    uri: Uri,
    h: HeaderMap,
    bytes: Bytes,
) -> Response {
    let out = resource(app, path, h, bytes, "service.query").await;
    reply(out, StatusCode::OK, &uri)
}

pub(crate) async fn command(
    State(app): State<Arc<App>>,
    Path(path): Path<(String, String, String, String)>,
    uri: Uri,
    h: HeaderMap,
    bytes: Bytes,
) -> Response {
    let out = resource(app, path, h, bytes, "service.command").await;
    reply(out, StatusCode::OK, &uri)
}

pub(crate) async fn upload_begin(
    State(app): State<Arc<App>>,
    Path(scope): ScopePath,
    uri: Uri,
    h: HeaderMap,
    bytes: Bytes,
) -> Response {
    let extra = body(&bytes).and_then(|b| params(b, &h, Some("command_id")));
    let out = call(
        app,
        h,
        Target::scope(scope),
        "service.upload.begin",
        extra,
        None,
    );
    reply(out.await, StatusCode::CREATED, &uri)
}

pub(crate) async fn upload_chunk(
    State(app): State<Arc<App>>,
    Path((project, service, version, upload)): Path<(String, String, String, String)>,
    Query(q): Query<Params>,
    uri: Uri,
    h: HeaderMap,
    bytes: Bytes,
) -> Response {
    let extra = numbers(&q, &["offset"]).map(|p| {
        let p = with(p, "upload_id", upload);
        match q.get("sha256") {
            Some(digest) => with(p, "sha256", digest.as_str()),
            None => p,
        }
    });
    let target = Target::Scope(project, service, version);
    let out = call(app, h, target, "service.upload.begin", extra, Some(bytes));
    reply(out.await, StatusCode::OK, &uri)
}

async fn upload_finish(
    app: Arc<App>,
    (project, service, version, upload): (String, String, String, String),
    h: HeaderMap,
    bytes: Bytes,
    method: &'static str,
) -> Result<Value> {
    let extra = body(&bytes)
        .and_then(|b| params(b, &h, None))
        .map(|p| with(p, "upload_id", upload));
    let target = Target::Scope(project, service, version);
    call(app, h, target, method, extra, None).await
}

pub(crate) async fn upload_commit(
    State(app): State<Arc<App>>,
    Path(path): Path<(String, String, String, String)>,
    uri: Uri,
    h: HeaderMap,
    bytes: Bytes,
) -> Response {
    let out = upload_finish(app, path, h, bytes, "service.upload.commit").await;
    reply(out, StatusCode::OK, &uri)
}

pub(crate) async fn upload_cancel(
    State(app): State<Arc<App>>,
    Path(path): Path<(String, String, String, String)>,
    uri: Uri,
    h: HeaderMap,
    bytes: Bytes,
) -> Response {
    let out = upload_finish(app, path, h, bytes, "service.upload.cancel").await;
    reply(out, StatusCode::OK, &uri)
}

pub(crate) async fn get_request(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    uri: Uri,
    h: HeaderMap,
) -> Response {
    let out = call(
        app,
        h,
        Target::Request(id),
        "service.get",
        Ok(json!({})),
        None,
    );
    reply(out.await, StatusCode::OK, &uri)
}

pub(crate) async fn files(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    Query(q): Query<Params>,
    uri: Uri,
    h: HeaderMap,
) -> Response {
    let extra = numbers(&q, &["limit", "cursor"]);
    let out = call(app, h, Target::Request(id), "service.files", extra, None);
    reply(out.await, StatusCode::OK, &uri)
}

pub(crate) async fn interaction_link(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    uri: Uri,
    h: HeaderMap,
) -> Response {
    let method = "service.interaction_link";
    let out = call(app, h, Target::Request(id), method, Ok(json!({})), None);
    reply(out.await, StatusCode::OK, &uri)
}

pub(crate) async fn download(
    State(app): State<Arc<App>>,
    Path((id, file)): Path<(String, String)>,
    Query(q): Query<Params>,
    uri: Uri,
    h: HeaderMap,
) -> Response {
    let out = blocking(move || {
        let secret = bearer(&h)?;
        let mut p = Target::Request(id).resolve(&app, &secret)?;
        p["file_id"] = json!(file);
        p["revision"] = numbers(&q, &["revision"])?["revision"].clone();
        http::download(&app, &Credential::Bearer(secret), &p)
    })
    .await;
    out.unwrap_or_else(|e| problem::response(e, uri.path()))
}

// Acknowledgement is addressed by request alone. Its signed delivery
// identity belongs in the body, unlike the file download path.
pub(super) fn request_params(
    method: &str,
    mut body: Map<String, Value>,
    h: &HeaderMap,
) -> Result<Value> {
    let file = if method == "service.acknowledge" {
        body.remove("file_id")
    } else {
        None
    };
    let mut p = params(body, h, Some("command_id"))?;
    if let Some(file) = file {
        p["file_id"] = file;
    }
    Ok(p)
}

async fn request_command(
    app: Arc<App>,
    id: String,
    h: HeaderMap,
    bytes: Bytes,
    method: &'static str,
    interaction: Option<String>,
) -> Result<Value> {
    let extra = body(&bytes)
        .and_then(|b| request_params(method, b, &h))
        .map(|p| match interaction {
            Some(i) => with(p, "interaction_id", i),
            None => p,
        });
    call(app, h, Target::Request(id), method, extra, None).await
}

pub(crate) async fn cancel(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    uri: Uri,
    h: HeaderMap,
    bytes: Bytes,
) -> Response {
    let out = request_command(app, id, h, bytes, "service.cancel", None).await;
    reply(out, StatusCode::OK, &uri)
}

pub(crate) async fn acknowledge(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    uri: Uri,
    h: HeaderMap,
    bytes: Bytes,
) -> Response {
    let out = request_command(app, id, h, bytes, "service.acknowledge", None).await;
    reply(out, StatusCode::OK, &uri)
}

/// A report on this request (`service.feedback`); `Idempotency-Key` is its `command_id`.
pub(crate) async fn feedback(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    uri: Uri,
    h: HeaderMap,
    bytes: Bytes,
) -> Response {
    let out = request_command(app, id, h, bytes, "service.feedback", None).await;
    reply(out, StatusCode::CREATED, &uri)
}

pub(crate) async fn respond(
    State(app): State<Arc<App>>,
    Path((id, interaction)): Path<(String, String)>,
    uri: Uri,
    h: HeaderMap,
    bytes: Bytes,
) -> Response {
    let method = "service.respond";
    let out = request_command(app, id, h, bytes, method, Some(interaction)).await;
    reply(out, StatusCode::OK, &uri)
}

/// `Last-Event-ID` wins over `?cursor=`; both default to 0.
pub(super) fn resume(h: &HeaderMap, q: &Params) -> Result<u64> {
    h.get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .or_else(|| q.get("cursor").map(String::as_str))
        .unwrap_or("0")
        .trim()
        .parse::<u64>()
        .map_err(|_| err("invalid_params", "游标无效"))
}

pub(crate) async fn request_events(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    Query(q): Query<Params>,
    uri: Uri,
    h: HeaderMap,
) -> Response {
    let Ok(permit) = http::STREAMS.try_acquire() else {
        return problem::response(err("rate_limited", "订阅过多"), uri.path());
    };
    let cursor = match resume(&h, &q) {
        Ok(c) => c,
        Err(e) => return problem::response(e, uri.path()),
    };
    let first = {
        let app = app.clone();
        blocking(move || {
            let secret = bearer(&h)?;
            let p = Target::Request(id).resolve(&app, &secret)?;
            let auth = Credential::Bearer(secret);
            let batch = http::request_page(&app, &auth, &p, cursor)?;
            Ok((auth, p, batch))
        })
        .await
    };
    let (auth, p, batch) = match first {
        Ok(v) => v,
        Err(e) => return problem::response(e, uri.path()),
    };
    let poll = move |cursor| {
        let (app, auth, p) = (app.clone(), auth.clone(), p.clone());
        tokio::task::spawn_blocking(move || http::request_page(&app, &auth, &p, cursor))
    };
    http::request_stream(batch, cursor, permit, poll)
}

/// One page of the scope feed for a stream, re-authorized on every poll.
fn scope_page(
    app: &App,
    auth: &Credential,
    p: &Value,
    cursor: u64,
) -> Result<(Vec<(u64, Value)>, u64)> {
    if app.stopping.load(std::sync::atomic::Ordering::Acquire) {
        return Err(denied());
    }
    let w = app.workspace()?;
    let db = Ledger::open(&w)?;
    let tx = db.read();
    let a = Access::authorize(&tx, auth, p)?;
    super::feed::entries(&tx, &a, cursor)
}

/// Every event of the service version the caller may see, as SSE. The event id is the
/// global feed cursor, so `Last-Event-ID` resumes right after the last delivered event.
pub(crate) async fn scope_events(
    State(app): State<Arc<App>>,
    Path(scope): ScopePath,
    Query(q): Query<Params>,
    uri: Uri,
    h: HeaderMap,
) -> Response {
    let Ok(permit) = http::STREAMS.try_acquire() else {
        return problem::response(err("rate_limited", "订阅过多"), uri.path());
    };
    let cursor = match resume(&h, &q) {
        Ok(c) => c,
        Err(e) => return problem::response(e, uri.path()),
    };
    let first = {
        let app = app.clone();
        blocking(move || {
            let secret = bearer(&h)?;
            let p = Target::scope(scope).resolve(&app, &secret)?;
            let auth = Credential::Bearer(secret);
            let page = scope_page(&app, &auth, &p, cursor)?;
            Ok((auth, p, page))
        })
        .await
    };
    let (auth, p, (items, next)) = match first {
        Ok(v) => v,
        Err(e) => return problem::response(e, uri.path()),
    };
    let poll = move |cursor| {
        let (app, auth, p) = (app.clone(), auth.clone(), p.clone());
        tokio::task::spawn_blocking(move || scope_page(&app, &auth, &p, cursor))
    };
    let advanced = next > cursor;
    let events = stream::unfold(
        (items.into_iter(), next, advanced, permit),
        move |(mut items, mut cursor, mut advanced, permit)| {
            let poll = poll.clone();
            async move {
                loop {
                    if let Some((seq, e)) = items.next() {
                        let event = Event::default()
                            .id(seq.to_string())
                            .event(e["type"].as_str().unwrap_or("message"))
                            .data(e.to_string());
                        let state = (items, cursor, advanced, permit);
                        return Some((Ok::<_, Infallible>(event), state));
                    }
                    if !advanced {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                    let (page, next) = poll(cursor).await.ok()?.ok()?;
                    advanced = next > cursor;
                    cursor = next;
                    items = page.into_iter();
                }
            }
        },
    );
    Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response()
}
