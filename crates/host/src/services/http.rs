use super::*;
use crate::{
    Event, HeaderMap, HeaderValue, IntoResponse, Json, KeepAlive, Query, Response, Sse, State,
    StatusCode, domain_sandbox, header, stream,
};
use std::{collections::HashMap, convert::Infallible, time::Duration};

pub(crate) fn credential(headers: &HeaderMap) -> Option<String> {
    let token = headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")?;
    token.starts_with("ds_").then(|| hash(&token))
}
pub(crate) async fn external_rpc(
    app: Arc<App>,
    secret: String,
    id: Value,
    method: String,
    p: Value,
) -> Response {
    let out = tokio::task::spawn_blocking(move || {
        dispatch(&app, &Credential::Bearer(secret), &method, &p, None)
    })
    .await;
    match out {
        Ok(Ok(v)) => Json(json!({"jsonrpc":"2.0","id":id,"result":v})).into_response(),
        Ok(Err(e)) => Json(json!({"jsonrpc":"2.0","id":id,"error":failure(e)})).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
fn args(
    app: &App,
    h: &HeaderMap,
    q: HashMap<String, String>,
    method: &str,
) -> Result<(Credential, Value)> {
    let mut p = json!(q);
    for k in ["version", "revision", "offset", "cursor"] {
        if let Some(v) = q.get(k) {
            p[k] = json!(v.parse::<u64>().map_err(|_| invalid())?)
        }
    }
    if let Some(key) = credential(h) {
        return Ok((Credential::Bearer(key), p));
    }
    let lease = app
        .sessions
        .lease(h)
        .filter(|l| l.principal.operator)
        .ok_or_else(denied)?;
    if let Some(v) = h.get("x-devdesk-domain-bridge") {
        domain_sandbox::authorize_rpc(
            app,
            &json!(v.to_str().map_err(|_| denied())?),
            method,
            &mut p,
            true,
        )?;
    }
    Ok((Credential::Local(lease.principal.subject, false), p))
}
/// Clients that send `X-DevDesk-Error-Version: 2` get a distinct HTTP status per failure.
/// Everyone else keeps the historical single 403 so existing integrations do not change.
fn error_version_two(h: &HeaderMap) -> bool {
    h.get("x-devdesk-error-version")
        .and_then(|v| v.to_str().ok())
        == Some("2")
}
/// Maps a service error code to its HTTP status. Unknown codes stay 403.
pub(super) fn error_status(code: &str) -> StatusCode {
    match code {
        "unauthenticated" | "grant_expired" => StatusCode::UNAUTHORIZED,
        "invalid_params" => StatusCode::BAD_REQUEST,
        "not_found" => StatusCode::NOT_FOUND,
        "idempotency_conflict" | "revision_conflict" | "interaction_closed" => StatusCode::CONFLICT,
        "interaction_expired" => StatusCode::GONE,
        _ => repeat_status(code).unwrap_or(StatusCode::FORBIDDEN),
    }
}
/// The status of an error that a caller may answer with the same call. Both hosts use it.
pub(crate) fn repeat_status(code: &str) -> Option<StatusCode> {
    use devdesk_core::service_runtime::failure::{Repeat, repeat};
    Some(match repeat(code)? {
        Repeat::Full => StatusCode::TOO_MANY_REQUESTS,
        Repeat::Undone | Repeat::Unknown => StatusCode::SERVICE_UNAVAILABLE,
    })
}
/// The window of the ingress limit is a minute; other resources free themselves sooner.
pub(super) fn repeat_after(code: &str) -> HeaderValue {
    HeaderValue::from_static(if code == "rate_limited" { "60" } else { "1" })
}
/// The error body, with what a caller may do about it.
fn failure(e: Error) -> Value {
    let repeat = devdesk_core::service_runtime::failure::repeat(&e.code);
    let mut body = crate::failure(e);
    if let Some(repeat) = repeat {
        body["data"]["retryable"] = json!(true);
        body["data"]["outcome"] = json!(repeat.outcome());
    }
    body
}
fn failure_response(e: Error, v2: bool) -> Response {
    let pause = repeat_after(&e.code);
    let status = if v2 {
        error_status(&e.code)
    } else {
        StatusCode::FORBIDDEN
    };
    let mut response = (status, Json(failure(e))).into_response();
    if status == StatusCode::SERVICE_UNAVAILABLE || status == StatusCode::TOO_MANY_REQUESTS {
        response.headers_mut().insert(header::RETRY_AFTER, pause);
    }
    response
}
fn response(
    out: std::result::Result<Result<Response>, tokio::task::JoinError>,
    v2: bool,
) -> Response {
    match out {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => failure_response(e, v2),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
pub(crate) async fn chunk(
    State(app): State<Arc<App>>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    bytes: axum::body::Bytes,
) -> Response {
    let v2 = error_version_two(&h);
    response(
        tokio::task::spawn_blocking(move || {
            let (auth, p) = args(&app, &h, q, "service.upload.begin")?;
            Ok(Json(dispatch(
                &app,
                &auth,
                "service.upload.begin",
                &p,
                Some(&bytes),
            )?)
            .into_response())
        })
        .await,
        v2,
    )
}
pub(crate) async fn file(
    State(app): State<Arc<App>>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let v2 = error_version_two(&h);
    response(
        tokio::task::spawn_blocking(move || {
            let (auth, p) = args(&app, &h, q, "service.files")?;
            download(&app, &auth, &p)
        })
        .await,
        v2,
    )
}
/// One file of a request, checked against its recorded digest. `p` carries the scope,
/// `request_id`, `file_id` and the file's `revision`.
pub(super) fn download(app: &App, auth: &Credential, p: &Value) -> Result<Response> {
    let w = app.workspace()?;
    let db = Ledger::open(&w)?;
    let tx = db.read();
    let a = Access::authorize(&tx, auth, p)?;
    let r = tx.load(text(p, "request_id")?)?;
    a.check(&r)?;
    let f = requests::find(&r, &p["file_id"])?;
    if (requests::signer(&a.role) && f["kind"] == "input")
        || !devdesk_core::service_runtime::offered(&r, f)
    {
        return Err(denied());
    }
    if f["reference"]["revision"] != p["revision"] {
        return Err(denied());
    }
    let reference: MaterialRef =
        serde_json::from_value(f["reference"].clone()).map_err(|_| invalid())?;
    let bytes = w
        .project_engine(Some(text(p, "project_id")?))?
        .read_material(&reference)?;
    require(
        MaterialRef::digest(&bytes) == reference.sha256,
        "文件校验失败",
    )?;
    release::download(&tx, &a, &r, f)?;
    Ok((
        [
            (header::ETAG, format!("\"{}\"", reference.sha256)),
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_DISPOSITION, "attachment".to_owned()),
            (header::CACHE_CONTROL, "private, no-store".to_owned()),
        ],
        bytes,
    )
        .into_response())
}
/// Subscriptions (per-request and per-scope streams) one Host serves at once.
pub(crate) static STREAMS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(64);
fn page(
    app: &App,
    h: &HeaderMap,
    q: HashMap<String, String>,
    cursor: u64,
) -> Result<Option<Vec<Value>>> {
    if app.stopping.load(std::sync::atomic::Ordering::Acquire) {
        return Err(denied());
    }
    let (auth, p) = args(app, h, q, "service.get")?;
    request_page(app, &auth, &p, cursor)
}
/// Events of one request after `cursor`, re-authorized on every call so a revoked or
/// expired token ends the stream.
pub(super) fn request_page(
    app: &App,
    auth: &Credential,
    p: &Value,
    cursor: u64,
) -> Result<Option<Vec<Value>>> {
    if app.stopping.load(std::sync::atomic::Ordering::Acquire) {
        return Err(denied());
    }
    let w = app.workspace()?;
    let db = Ledger::open(&w)?;
    let tx = db.read();
    let a = Access::authorize(&tx, auth, p)?;
    let id = text(p, "request_id")?;
    let r = tx.load(id)?;
    a.check(&r)?;
    require(
        cursor <= r["revision"].as_u64().unwrap_or_default(),
        "游标无效，请重新查询快照",
    )?;
    if terminal(&r) && r["revision"] == cursor {
        return Ok(None);
    }
    tx.events(id, cursor).map(Some)
}
/// `GET /service/feed?project_id&service&version&cursor=N&wait=S`: every visible event of the
/// scope after one global cursor. With `wait`, the call holds until there is news or the wait
/// (at most 30 s) ends, and then answers with an empty page and the same cursor.
pub(crate) async fn feed(
    State(app): State<Arc<App>>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(64);
    let v2 = error_version_two(&h);
    let positions = h.get("x-devdesk-feed-version").is_some_and(|v| v == "2");
    let wait = match super::feed::wait_seconds(&q) {
        Ok(w) => w,
        Err(e) => return failure_response(e, v2),
    };
    let cursor = q.get("cursor").map_or(Ok(0), |c| c.parse::<u64>());
    let Ok(mut cursor) = cursor else {
        return failure_response(invalid(), v2);
    };
    let _permit = match wait {
        0 => None,
        _ => match LIMIT.try_acquire() {
            Ok(p) => Some(p),
            Err(_) => return failure_response(err("rate_limited", "等待中的订阅过多"), v2),
        },
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(wait);
    loop {
        let (app, h, q) = (app.clone(), h.clone(), q.clone());
        let out = tokio::task::spawn_blocking(move || -> Result<super::feed::Page> {
            if app.stopping.load(std::sync::atomic::Ordering::Acquire) {
                return Err(denied());
            }
            let (auth, p) = args(&app, &h, q, "service.get")?;
            let w = app.workspace()?;
            let db = Ledger::open(&w)?;
            let tx = db.read();
            let a = Access::authorize(&tx, &auth, &p)?;
            super::feed::page(&tx, &a, cursor)
        })
        .await;
        let page = match out {
            Ok(Ok(page)) => page,
            Ok(Err(e)) => return failure_response(e, v2),
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        };
        let more = page.next_cursor > cursor;
        cursor = page.next_cursor;
        if !page.items.is_empty() || tokio::time::Instant::now() >= deadline {
            let mut body = json!({"items":page.items,"next_cursor":cursor});
            if positions {
                body["item_cursors"] = json!(page.item_cursors);
            }
            return Json(body).into_response();
        }
        if !more {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}
pub(crate) async fn events(
    State(app): State<Arc<App>>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let v2 = error_version_two(&h);
    let Ok(permit) = STREAMS.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let cursor = h
        .get("last-event-id")
        .and_then(|x| x.to_str().ok())
        .or_else(|| q.get("cursor").map(String::as_str))
        .unwrap_or("0");
    let Ok(cursor) = cursor.parse::<u64>() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let poll = move |cursor| {
        let (app, h, q) = (app.clone(), h.clone(), q.clone());
        tokio::task::spawn_blocking(move || page(&app, &h, q, cursor))
    };
    let batch = match poll(cursor).await {
        Ok(Ok(batch)) => batch,
        Ok(Err(e)) if v2 => return failure_response(e, true),
        Ok(Err(_)) => return StatusCode::FORBIDDEN.into_response(),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    request_stream(batch, cursor, permit, poll)
}
/// An SSE stream of one request's events from a first `batch`. It polls for more until a
/// terminal event, an error (revoked token, Host stopping) or the client leaves.
pub(crate) fn request_stream<P, F>(
    batch: Option<Vec<Value>>,
    cursor: u64,
    permit: impl Send + 'static,
    poll: P,
) -> Response
where
    P: Fn(u64) -> F + Clone + Send + 'static,
    F: std::future::Future<
            Output = std::result::Result<Result<Option<Vec<Value>>>, tokio::task::JoinError>,
        > + Send
        + 'static,
{
    let Some(batch) = batch else {
        return StatusCode::NO_CONTENT.into_response();
    };
    let events = stream::unfold(
        (batch.into_iter(), cursor, permit, false),
        move |(mut batch, mut cursor, permit, done)| {
            let poll = poll.clone();
            async move {
                if done {
                    return None;
                }
                loop {
                    if let Some(e) = batch.next() {
                        cursor = e["seq"].as_u64()?;
                        let done = terminal(&e);
                        let event = Event::default()
                            .id(cursor.to_string())
                            .event(e["type"].as_str()?)
                            .data(e.to_string());
                        return Some((Ok::<_, Infallible>(event), (batch, cursor, permit, done)));
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    batch = poll(cursor).await.ok()?.ok()??.into_iter();
                }
            }
        },
    );
    Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_map_to_distinct_statuses_and_unknown_codes_stay_forbidden() {
        for (code, status) in [
            ("unauthenticated", StatusCode::UNAUTHORIZED),
            ("grant_expired", StatusCode::UNAUTHORIZED),
            ("invalid_params", StatusCode::BAD_REQUEST),
            ("not_found", StatusCode::NOT_FOUND),
            ("idempotency_conflict", StatusCode::CONFLICT),
            ("revision_conflict", StatusCode::CONFLICT),
            ("interaction_closed", StatusCode::CONFLICT),
            ("interaction_expired", StatusCode::GONE),
            ("storage_busy", StatusCode::SERVICE_UNAVAILABLE),
            ("rate_limited", StatusCode::TOO_MANY_REQUESTS),
            ("queue_full", StatusCode::TOO_MANY_REQUESTS),
            ("commit_unknown", StatusCode::SERVICE_UNAVAILABLE),
            ("writer_unavailable", StatusCode::SERVICE_UNAVAILABLE),
            ("transaction_rolled_back", StatusCode::SERVICE_UNAVAILABLE),
            ("permission_denied", StatusCode::FORBIDDEN),
            ("anything_else", StatusCode::FORBIDDEN),
        ] {
            assert_eq!(error_status(code), status, "{code}");
        }
    }

    #[test]
    fn only_an_explicit_header_opts_into_the_distinct_statuses() {
        let mut headers = HeaderMap::new();
        assert!(!error_version_two(&headers));
        headers.insert("x-devdesk-error-version", "1".parse().unwrap());
        assert!(!error_version_two(&headers));
        headers.insert("x-devdesk-error-version", "2".parse().unwrap());
        assert!(error_version_two(&headers));
    }

    fn schema() -> Value {
        serde_json::from_str(include_str!("../../../../schemas/service-api.schema.json"))
            .expect("service-api.schema.json is valid JSON")
    }

    #[test]
    fn the_published_event_types_match_what_the_ledgers_may_record() {
        use devdesk_core::service_runtime::events;
        let schema = schema();
        for (name, recorded) in [
            ("ServiceEventType", events::PUBLIC),
            ("ServiceTimelineEventType", events::TIMELINE),
        ] {
            let mut published: Vec<&str> = schema["$defs"][name]["enum"]
                .as_array()
                .expect("event type enum")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            let mut recorded = recorded.to_vec();
            published.sort_unstable();
            recorded.sort_unstable();
            assert_eq!(published, recorded, "{name}");
        }
    }

    #[test]
    fn the_published_error_statuses_match_the_mapping() {
        let schema = schema();
        let table = schema["$defs"]["ServiceHttpErrorStatus"]["properties"]
            .as_object()
            .expect("status table");
        let codes = schema["$defs"]["ServiceErrorCode"]["enum"]
            .as_array()
            .expect("error codes");
        for (code, status) in table {
            assert!(
                codes.iter().any(|c| c == code.as_str()),
                "{code} is not a listed error code"
            );
            assert_eq!(
                u64::from(error_status(code).as_u16()),
                status["const"].as_u64().expect("numeric status"),
                "{code}"
            );
        }
    }

    #[test]
    fn the_legacy_response_is_always_forbidden() {
        let legacy = failure_response(err("invalid_params", "x"), false);
        assert_eq!(legacy.status(), StatusCode::FORBIDDEN);
        let versioned = failure_response(err("storage_busy", "x"), true);
        assert_eq!(versioned.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(versioned.headers().contains_key(header::RETRY_AFTER));
    }
}
