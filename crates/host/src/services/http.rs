use super::*;
use crate::{
    Event, HeaderMap, IntoResponse, Json, KeepAlive, Query, Response, Sse, State, StatusCode,
    domain_sandbox, header, stream,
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
        Ok(Err(e)) => {
            Json(json!({"jsonrpc":"2.0","id":id,"error":crate::failure(e)})).into_response()
        }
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
fn response(out: std::result::Result<Result<Response>, tokio::task::JoinError>) -> Response {
    match out {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => (StatusCode::FORBIDDEN, Json(crate::failure(e))).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
pub(crate) async fn chunk(
    State(app): State<Arc<App>>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    bytes: axum::body::Bytes,
) -> Response {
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
    )
}
pub(crate) async fn file(
    State(app): State<Arc<App>>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    response(
        tokio::task::spawn_blocking(move || {
            let (auth, p) = args(&app, &h, q, "service.files")?;
            let w = app.workspace()?;
            let db = Ledger::open(&w)?;
            let tx = db.read();
            let a = Access::authorize(&tx, &auth, &p)?;
            let r = tx.load(text(&p, "request_id")?)?;
            a.check(&r)?;
            let f = requests::find(&r, &p["file_id"])?;
            if requests::signer(&a.role) && f["kind"] == "input" {
                return Err(denied());
            }
            if f["reference"]["revision"] != p["revision"] {
                return Err(denied());
            }
            let reference: MaterialRef =
                serde_json::from_value(f["reference"].clone()).map_err(|_| invalid())?;
            let bytes = w
                .project_engine(Some(text(&p, "project_id")?))?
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
        })
        .await,
    )
}
fn page(app: &App, h: &HeaderMap, q: HashMap<String, String>, cursor: u64) -> Result<Vec<Value>> {
    if app.stopping.load(std::sync::atomic::Ordering::Acquire) {
        return Err(denied());
    }
    let (auth, p) = args(app, h, q, "service.get")?;
    let w = app.workspace()?;
    let db = Ledger::open(&w)?;
    let tx = db.read();
    let a = Access::authorize(&tx, &auth, &p)?;
    let id = text(&p, "request_id")?;
    let r = tx.load(id)?;
    a.check(&r)?;
    require(
        cursor <= r["revision"].as_u64().unwrap_or_default(),
        "游标无效，请重新查询快照",
    )?;
    tx.events(id, cursor)
}
pub(crate) async fn events(
    State(app): State<Arc<App>>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(64);
    let Ok(permit) = LIMIT.try_acquire() else {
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
    let Ok(Ok(batch)) = poll(cursor).await else {
        return StatusCode::FORBIDDEN.into_response();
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
                    batch = poll(cursor).await.ok()?.ok()?.into_iter();
                }
            }
        },
    );
    Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response()
}
