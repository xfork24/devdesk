//! Browser/SDK transport for Control. Session manifests live in the same
//! generation-fenced store as requests. Never hold that lock over object I/O.
use super::*;
use crate::cluster::{caller::Caller, places};
use axum::{
    body::Bytes,
    extract::Query,
    http::header,
    response::{IntoResponse, Response},
};
use devdesk_domain::MaterialRef;
use serde::Deserialize;

const CHUNK: usize = 1024 * 1024;
use crate::materials::{Assembly, MAX_FILE};
const SESSION_MS: u64 = 3_600_000;
const SESSION: &str = "upload_session";

pub(super) fn routes() -> Router<Arc<Slot>> {
    Router::new()
        .route(
            "/service/chunk",
            post(chunk).layer(DefaultBodyLimit::max(CHUNK)),
        )
        .route("/service/file", get(file))
        .route("/service/events", get(events))
        .route("/service/feed", get(feed))
}

pub(in crate::cluster) fn events_url(p: &Value, request: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("project_id", p["project_id"].as_str().unwrap_or_default())
        .append_pair("service", p["service"].as_str().unwrap_or_default())
        .append_pair("version", &p["version"].to_string())
        .append_pair("request_id", request)
        .finish();
    format!("/service/events?{query}")
}

#[derive(Deserialize)]
struct Args {
    project_id: String,
    service: String,
    version: u64,
    request_id: Option<String>,
    file_id: Option<String>,
    revision: Option<u64>,
    upload_id: Option<String>,
    sha256: Option<String>,
    offset: Option<u64>,
    #[serde(default)]
    cursor: i64,
    #[serde(default)]
    wait: u64,
}
impl Args {
    fn actor(&self, c: &Cluster, h: &HeaderMap) -> Outcome<Value> {
        let actor = auth(c, h)?;
        checked(
            c.cfg["project_id"] == self.project_id
                && c.cfg["service"] == self.service
                && c.cfg["version"] == self.version,
            "denied",
        )?;
        Ok(actor)
    }
    fn params(&self) -> Value {
        json!({"project_id":self.project_id,"service":self.service,"version":self.version,"request_id":self.request_id,"file_id":self.file_id,"metadata_only":true})
    }
}

fn session(t: &mut Tx, key: &str, owner: &str) -> Outcome<Value> {
    let s = t.get(SESSION, key)?;
    checked(s["owner"] == owner, "denied")?;
    checked(
        !s["file_id"].is_null() || s["expires_at"].as_u64().is_some_and(|until| until > t.now),
        "upload_expired",
    )?;
    Ok(s)
}

/// The type the content shows. What the caller declares is not evidence of it.
pub(super) fn media_type(name: &str, data: &[u8]) -> Outcome<&'static str> {
    devdesk_adapters::identify_material(name, data).map_err(|_| "invalid_material".into())
}

pub(super) fn upload(c: &Cluster, a: &Value, method: &str, p: &Value) -> Outcome<Value> {
    checked(a["role"] == "requester", "denied")?;
    let owner = text(a, "principal")?;
    if method == "service.upload.begin" {
        let name = text(p, "name")?;
        checked(p["purpose"] == "input", "invalid_purpose")?;
        MaterialRef::validate_name(name, "input").map_err(|_| "invalid_filename")?;
        let size = p["size"]
            .as_u64()
            .filter(|s| *s <= MAX_FILE)
            .ok_or("invalid_size")?;
        let digest = text(p, "sha256")?;
        checked(
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "invalid_sha256",
        )?;
        let key = hash(&(owner, text(p, "command_id")?));
        let signature = hash(&(name, size, digest, &p["media_type"]));
        return c.together(a,|t|{
            let mut s=t.get(SESSION,&key)?;
            if s.is_null(){
                s=json!({"owner":owner,"signature":signature,"name":name,"size":size,"sha256":digest,
                    "expires_at":t.now+SESSION_MS,"offset":0,"parts":[]});
                t.put(SESSION,&key,&s,None)?;
            }else{
                checked(s["signature"]==signature,"idempotency_conflict")?;
                session(t,&key,owner)?;
            }
            Ok(json!({"upload_id":key,"offset":s["offset"],"expires_at":s["expires_at"],"chunk_size":CHUNK}))
        });
    }
    checked(method == "service.upload.commit", "unsupported")?;
    let key = text(p, "upload_id")?;
    let snapshot = c.viewed(a, |t| session(t, key, owner))?;
    if let Some(file) = snapshot["file_id"].as_str() {
        return Ok(json!({"file_id":file}));
    }
    checked(snapshot["offset"] == snapshot["size"], "upload_incomplete")?;
    let size = snapshot["size"]
        .as_u64()
        .filter(|n| *n <= MAX_FILE)
        .ok_or("invalid_size")?;
    let _reservation = Assembly::reserve(size).ok_or("storage_busy")?;
    let mut data = Vec::with_capacity(size as usize);
    for part in snapshot["parts"].as_array().ok_or("invalid_parts")? {
        let bytes = c.read_object(text(part, "sha256")?)?;
        checked(
            part["offset"] == data.len()
                && part["size"] == bytes.len()
                && bytes.len() <= CHUNK
                && data.len() + bytes.len() <= size as usize,
            "invalid_parts",
        )?;
        data.extend(bytes);
    }
    checked(
        snapshot["size"] == data.len() && snapshot["sha256"] == MaterialRef::digest(&data),
        "digest_mismatch",
    )?;
    let media = media_type(text(&snapshot, "name")?, &data)?;
    let stage = c.stage(&data)?;
    let digest = &stage.digest;
    let file = hash(&(owner, &snapshot["name"], &digest, media));
    let reference = json!({"name":snapshot["name"],"filename":snapshot["name"],"media_type":media,"sha256":digest,"size":data.len(),"revision":1});
    c.together(a, |t| {
        let mut s = session(t, key, owner)?;
        if s["file_id"] != file {
            checked(s == snapshot, "stale")?;
            stage.pin(t)?;
            t.put(
                "upload",
                &hash(&(owner, &file)),
                &json!({"file_id":file,"kind":"input","reference":reference}),
                None,
            )?;
            s["file_id"] = json!(file);
            t.put(SESSION, key, &s, None)?;
        }
        Ok(json!({"file_id":file}))
    })
}

fn replay(s: &Value, part: &Value) -> Outcome<bool> {
    if part["offset"] == s["offset"] {
        checked(s["file_id"].is_null(), "upload_closed")?;
        return Ok(false);
    }
    checked(
        s["parts"]
            .as_array()
            .is_some_and(|parts| parts.contains(part)),
        "chunk_mismatch",
    )?;
    Ok(true)
}

async fn chunk(who: Caller, h: HeaderMap, Query(q): Query<Args>, data: Bytes) -> Response {
    let c = match who.service() {
        Ok(c) => c,
        Err(code) => return respond(Err(code)),
    };
    let result = tokio::task::spawn_blocking(move || {
        refusals::call(&c, &h, "upload.chunk", None, || {
            put_chunk(&c, &h, &q, &data)
        })
    })
    .await
    .unwrap_or_else(|_| Err("request_failed".into()));
    respond(result).into_response()
}

fn put_chunk(c: &Cluster, h: &HeaderMap, q: &Args, data: &Bytes) -> Outcome<Value> {
    let actor = &q.actor(c, h)?;
    checked(c.cfg["recovery_only"] != true, "recovery_only")?;
    checked(actor["role"] == "requester", "denied")?;
    let owner = text(actor, "principal")?;
    let key = q.upload_id.as_deref().ok_or("invalid_upload")?;
    let offset = q.offset.ok_or("invalid_offset")?;
    let digest = MaterialRef::digest(data);
    checked(q.sha256.as_ref() == Some(&digest), "digest_mismatch")?;
    let part = json!({"offset":offset,"sha256":digest,"size":data.len()});
    let before = c.viewed(actor, |t| session(t, key, owner))?;
    if replay(&before, &part)? {
        return Ok(json!({"offset":before["offset"]}));
    }
    let remaining = before["size"]
        .as_u64()
        .and_then(|n| n.checked_sub(offset))
        .ok_or("invalid_offset")?;
    checked(
        !data.is_empty() && data.len() as u64 == remaining.min(CHUNK as u64),
        "invalid_chunk_size",
    )?;
    let stage = c.stage(data)?;
    c.together(actor, |t| {
        let mut s = session(t, key, owner)?;
        if !replay(&s, &part)? {
            stage.pin(t)?;
            s["parts"].as_array_mut().ok_or("invalid_parts")?.push(part);
            s["offset"] = json!(offset + data.len() as u64);
            t.put(SESSION, key, &s, None)?;
        }
        Ok(json!({"offset":s["offset"]}))
    })
}

async fn file(Open(c): Open, h: HeaderMap, Query(q): Query<Args>) -> Response {
    let result = tokio::task::spawn_blocking(move || {
        refusals::call(&c, &h, "file", q.request_id.as_deref(), || {
            let actor = &q.actor(&c, &h)?;
            let meta = c.rpc(actor, "service.download", &q.params())?;
            checked(
                q.revision.is_some() && q.revision == meta["revision"].as_u64(),
                "stale",
            )?;
            c.read_object(text(&meta, "sha256")?)
        })
    })
    .await
    .unwrap_or_else(|_| Err("request_failed".into()));
    match result {
        Ok(data) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CONTENT_DISPOSITION, "attachment"),
                (header::CACHE_CONTROL, "private, no-store"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            data,
        )
            .into_response(),
        Err(e) => respond(Err(e)).into_response(),
    }
}

// The published SDK has a closed event vocabulary. Private steps, node ids,
// checkpoints and the global cursor stay on the administrative API.
pub(in crate::cluster) fn exposed(event: &Value) -> Value {
    let kind = devdesk_core::service_runtime::events::exposed(
        event["status"].as_str(),
        event["type"].as_str(),
    );
    json!({"request_id":event["request_id"],"seq":event["seq"],"type":kind,"status":event["status"],
        "time_ms":event["time_ms"],"revision":event["revision"],"detail":{"code":event["code"]}})
}

fn page(c: &Cluster, h: &HeaderMap, q: &Args, cursor: u64) -> Outcome<Vec<Value>> {
    let actor = &q.actor(c, h)?;
    let mut params = q.params();
    params["cursor"] = json!(cursor);
    let result = c.rpc(actor, "service.events", &params)?;
    Ok(result
        .as_array()
        .ok_or("invalid_page")?
        .iter()
        .map(exposed)
        .collect())
}

async fn events(who: Caller, h: HeaderMap, Query(q): Query<Args>) -> Response {
    let (c, permit) = match who.follows(places::Follow::Request) {
        Ok(both) => both,
        Err(code) => return respond(Err(code)),
    };
    let cursor = match h.get("last-event-id") {
        Some(v) => v.to_str().ok().and_then(|s| s.parse::<i64>().ok()),
        None => Some(q.cursor),
    };
    let Some(cursor) = cursor.filter(|value| *value >= 0).map(|v| v as u64) else {
        return respond(Err("invalid_cursor".into())).into_response();
    };
    let q = Arc::new(q);
    let initial = {
        let (c, h, q) = (c.clone(), h.clone(), q.clone());
        tokio::task::spawn_blocking(move || {
            refusals::call(&c, &h, "events", q.request_id.as_deref(), || {
                let snapshot = c.rpc(&q.actor(&c, &h)?, "service.get", &q.params())?;
                checked(
                    snapshot["revision"].as_u64().is_some_and(|v| cursor <= v),
                    "invalid_cursor",
                )?;
                if terminal(&snapshot) && snapshot["revision"] == cursor {
                    return Ok(None);
                }
                page(&c, &h, &q, cursor).map(Some)
            })
        })
        .await
        .unwrap_or_else(|_| Err("request_failed".into()))
    };
    let batch = match initial {
        Ok(v) => v,
        Err(e) => return respond(Err(e)).into_response(),
    };
    let reader = Arc::new(background::Reader::new(&c));
    crate::services::request_stream(batch, cursor, permit, move |position| {
        let (c, h, q, reader) = (c.clone(), h.clone(), q.clone(), reader.clone());
        tokio::task::spawn_blocking(move || {
            // The client resumes from its position on another Control.
            checked(!lease::leaving(), "stopping").map_err(coded)?;
            checked(c.differs().is_none(), "service_unavailable").map_err(coded)?;
            if !reader.rang() {
                return Ok(Some(vec![]));
            }
            let found = page(&c, &h, &q, position)
                .map_err(|e| devdesk_domain::err(&e, "无法继续读取事件"))?;
            if !found.is_empty() {
                reader.more();
            }
            Ok(Some(found))
        })
    })
}

async fn feed(who: Caller, h: HeaderMap, Query(q): Query<Args>) -> Response {
    let (c, _permit) = match who.follows(places::Follow::Feed) {
        Ok(both) => both,
        Err(code) => return respond(Err(code)),
    };
    if q.cursor < 0 || q.wait > 30 {
        return respond(Err("invalid_cursor".into())).into_response();
    }
    let until = tokio::time::Instant::now() + Duration::from_secs(q.wait);
    let q = Arc::new(q);
    let reader = background::Reader::new(&c);
    loop {
        if c.differs().is_some() {
            return respond(Err("service_unavailable".into())).into_response();
        }
        let last = tokio::time::Instant::now() >= until || lease::leaving();
        if !last && !reader.rang() {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }
        let (shared, headers, args) = (c.clone(), h.clone(), q.clone());
        let result = tokio::task::spawn_blocking(move || {
            refusals::call(&shared, &headers, "feed", None, || {
                let a = &args.actor(&shared, &headers)?;
                let owner = match text(a, "role")? {
                    "requester" => Some(text(a, "principal")?),
                    "admin" => None,
                    // They only learn that something changed, and then ask what they may see.
                    "approver" | "reviewer" | "agent" => Some(""),
                    _ => return Err("denied".into()),
                };
                shared.viewed(a, |t| {
                    // Whoever begins learns that something from before is no longer listed.
                    let through = if args.cursor == 0 {
                        t.compacted_through()?
                    } else {
                        0
                    };
                    Ok((t.feed(args.cursor, owner)?, through))
                })
            })
        })
        .await
        .unwrap_or_else(|_| Err("request_failed".into()));
        match result {
            Err(e) => return respond(Err(e)).into_response(),
            Ok(((next, item), through)) if next != q.cursor || last => {
                let mut page = json!({"items":item.as_ref().map(exposed).into_iter().collect::<Vec<_>>(),"next_cursor":next});
                if through > 0 {
                    page["compacted_through"] = json!(through)
                }
                return ([(header::CACHE_CONTROL, "private, no-store")], Json(page))
                    .into_response();
            }
            _ => (),
        }
    }
}
