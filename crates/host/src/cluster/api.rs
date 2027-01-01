use super::*;
use caller::Caller;
use members::{Members, Slot};
#[path = "transport.rs"]
pub(super) mod transport;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, State},
    http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};

pub(super) async fn serve(all: Members, port: u16) -> Outcome<()> {
    let cfg = all[0].cfg.clone();
    let listener = startup::bind(&cfg, port).await?;
    let app = router(&all);
    members::ready(&all);
    // Load balancers first see that this Control is no longer ready, then it takes no more
    // connections and finishes the requests it has.
    let limit = |key: &str, default| Duration::from_millis(cfg[key].as_u64().unwrap_or(default));
    let (drain, grace) = (
        limit("stop_drain_ms", 5_000),
        limit("stop_grace_ms", 30_000),
    );
    let drained = async move {
        lease::left().await;
        tokio::time::sleep(drain).await;
    };
    let served = axum::serve(listener, app).with_graceful_shutdown(drained);
    tokio::select! {
        ended = served => ended.map_err(|_| "serve_failed".into()),
        () = async { lease::left().await; tokio::time::sleep(drain + grace).await } => Ok(()),
    }
}
/// The service behind a route. While it cannot be used every call gets the same answer, and
/// nothing has happened.
pub(super) struct Open(pub Arc<Cluster>);
/// What an administrator may ask a Control that takes no work because its file differs.
const STILL: [&str; 2] = ["service.health", "service.policy"];
impl FromRequestParts<Arc<Slot>> for Open {
    type Rejection = Response;
    async fn from_request_parts(_: &mut Parts, slot: &Arc<Slot>) -> Result<Self, Response> {
        usable(slot).map(Self).map_err(|code| respond(Err(code)))
    }
}
pub(super) fn usable(slot: &Slot) -> Outcome<Arc<Cluster>> {
    match slot.reason() {
        Some(why) if why.refused => Err("service_misconfigured".into()),
        _ => slot.cluster().ok_or_else(|| "service_unavailable".into()),
    }
}
fn cluster_routes(c: Arc<Slot>) -> Router {
    Router::new()
        .merge(transport::routes())
        .route("/health", get(health))
        .route("/live", get(|| async { StatusCode::OK }))
        .route("/cluster.html", get(web::index))
        .route("/assets/{file}", get(web::asset))
        .route("/rpc", post(handle))
        .route("/release", post(manage))
        .route("/transactions/openapi.json", get(transaction_schema))
        .route("/transactions/{request}", post(transaction))
        .layer(DefaultBodyLimit::max(24 * 1024 * 1024))
        .with_state(c)
}

fn router(all: &Members) -> Router {
    let mut app = cluster_routes(all[0].clone());
    for slot in &all[1..] {
        app = app.nest(
            &format!("/services/{}", slot.name),
            cluster_routes(slot.clone()),
        );
    }
    let directory = Router::new()
        .route("/catalog", get(discover))
        .route("/ready", get(ready))
        .with_state(Arc::new(all.clone()));
    app.merge(directory)
}
type Directory = Arc<Members>;
/// What a caller with this token finds under one member. A member that cannot be used now stays
/// in the list, so that nobody takes it for removed.
fn entry(slot: &Slot, h: &HeaderMap) -> Outcome<Value> {
    let cfg = &slot.cfg;
    let actor = match slot.opened() {
        Some(c) => auth(&c, h)?,
        None => cfg["tokens"].get(bearer(h)?).ok_or("denied")?.clone(),
    };
    checked(
        matches!(actor["role"].as_str(), Some("admin" | "requester")),
        "denied",
    )?;
    let base = match slot.name.as_str() {
        "" => String::new(),
        alias => format!("/services/{alias}"),
    };
    let mut entry = json!({"tenant":cfg["tenant"],"project_id":cfg["project_id"],
        "service":cfg["service"],"version":cfg["version"],"base":base});
    let found = match (slot.cluster(), slot.reason()) {
        (Some(c), _) => c.viewed(&actor, |t| {
            let (release, offered) = release::offered(t)?;
            let digest = if release.is_string() {
                &offered
            } else {
                &cfg["digest"]
            };
            let paused = cfg["paused"] == true || t.get("meta", "admission")?["paused"] == true;
            Ok(json!({"digest":digest,"release_id":release,"paused":paused}))
        }),
        (None, why) => Err(why.map_or_else(String::new, |why| why.short().to_owned())),
    };
    match found {
        Ok(more) => {
            for key in ["digest", "release_id", "paused"] {
                entry[key] = more[key].clone();
            }
        }
        Err(code) if code == "denied" => return Err(code),
        Err(code) => entry["unavailable"] = json!(code),
    }
    Ok(entry)
}
async fn discover(State(members): State<Directory>, h: HeaderMap) -> Response {
    respond(
        tokio::task::spawn_blocking(move || {
            let found: Vec<_> = members.iter().filter_map(|s| entry(s, &h).ok()).collect();
            checked(!found.is_empty(), "denied")?;
            Ok(json!({"services":found}))
        })
        .await
        .unwrap_or_else(|_| Err("directory_failed".into())),
    )
}
/// Whether this process can serve any of its services. `/health` speaks of one of them.
async fn ready(State(all): State<Directory>) -> Response {
    let found = tokio::task::spawn_blocking(move || members::look(&all)).await;
    let Ok(found) = found else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let usable = found.iter().filter(|(_, why)| why.is_none()).count();
    let status = if usable > 0 && !lease::leaving() {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let mut body = json!({"services":found.len(),"available":usable});
    let differing = members::differing(&found);
    if !differing.is_empty() {
        body["differs"] = json!(differing);
    }
    (status, Json(body)).into_response()
}
async fn health(State(slot): State<Arc<Slot>>) -> Response {
    let away = |why: Value| (StatusCode::SERVICE_UNAVAILABLE, Json(why)).into_response();
    if lease::leaving() {
        return away(json!({"status":"stopping"}));
    }
    let Some(c) = slot.cluster() else {
        return away(slot.reason().map_or(Value::Null, |why| why.shown()));
    };
    if slot.probes.available_permits() == 0 {
        return away(json!({"status":"waiting","reason":"probe_busy"}));
    }
    let job = tokio::task::spawn_blocking(move || {
        let _permit = slot.probes.try_acquire().map_err(|_| "probe_busy")?;
        c.db.ready()
    });
    let why = match tokio::time::timeout(Duration::from_millis(1400), job).await {
        Ok(Ok(Ok(()))) => return StatusCode::OK.into_response(),
        Ok(Ok(Err(code))) => code,
        _ => "no_answer".into(),
    };
    away(json!({"status":"waiting","reason":why}))
}
/// Every answer that did not succeed. A caller has to know whether the same call may be repeated
/// and whether it may already have worked.
pub(super) fn respond(result: Outcome<Value>) -> Response {
    let code = match result {
        Ok(value) => return (StatusCode::OK, Json(value)).into_response(),
        Err(code) => code,
    };
    // `code: what the caller has to change`
    let (code, reason) = match code.split_once(": ") {
        Some((name, reason)) if name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') => {
            (name.to_owned(), Some(reason.to_owned()))
        }
        _ => (code, None),
    };
    let status = match code.as_str() {
        "denied" => StatusCode::FORBIDDEN,
        "request_archived" => StatusCode::GONE,
        "idempotency_conflict" | "stale" => StatusCode::CONFLICT,
        "request_failed" | "release_error" | "schema_error" => StatusCode::INTERNAL_SERVER_ERROR,
        "service_misconfigured" => StatusCode::SERVICE_UNAVAILABLE,
        code => crate::services::repeat_status(code).unwrap_or(StatusCode::BAD_REQUEST),
    };
    let mut data = json!({"code":code});
    let mut error = json!({});
    if let Some(reason) = reason {
        error["message"] = json!(reason);
    }
    if let Some(repeat) = kernel::failure::repeat(&code) {
        data["retryable"] = json!(true);
        data["outcome"] = json!(repeat.outcome());
        error["message"] = json!(repeat.advice());
    }
    if code == "resync_required" {
        // What lies between the position and now is not complete any more.
        error["message"] =
            json!("该位置之后的部分事件已经清理。请重新列出请求，再从列表给出的 feed_cursor 继续");
    }
    error["data"] = data;
    let mut response = (status, Json(json!({"error":error}))).into_response();
    if kernel::failure::repeat(&code).is_some() {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    }
    response
}
pub(super) fn bearer(h: &HeaderMap) -> Outcome<&str> {
    h.get("authorization")
        .and_then(|x| x.to_str().ok())
        .and_then(|x| x.strip_prefix("Bearer "))
        .filter(|t| t.len() >= 32)
        .ok_or_else(|| "denied".into())
}
fn auth(c: &Cluster, h: &HeaderMap) -> Outcome<Value> {
    c.caller(bearer(h)?)
}
async fn handle(
    State(slot): State<Arc<Slot>>,
    who: Caller,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    h: HeaderMap,
    Json(req): Json<Value>,
) -> Response {
    let still = req["method"].as_str().is_some_and(|m| STILL.contains(&m));
    let c = match who.asks(still) {
        Ok(c) => c,
        Err(code) => return respond(Err(code)),
    };
    respond(
        tokio::task::spawn_blocking(move || {
            let named = req["method"].as_str().unwrap_or_default();
            let request = req["params"]["request_id"].as_str();
            refusals::call(&c, &h, named, request, || {
                let a = &auth(&c, &h)?;
                let method = text(&req, "method")?;
                if method == "service.transaction" {
                    let params = &req["params"];
                    checked(
                        req["jsonrpc"] == "2.0"
                            && req.get("id").is_some()
                            && params.as_object().is_some_and(|p| p.len() == 2)
                            && params["action"].is_object(),
                        "invalid_params",
                    )?;
                    let value =
                        apply_transaction(&c, &h, text(params, "request_id")?, &params["action"])?;
                    return Ok(json!({"jsonrpc":"2.0","id":req["id"],"result":value}));
                }
                let first = c.rpc(a, method, &req["params"]);
                let mut v = if method == "service.submit"
                    && first.as_ref().is_err_and(|e| e == "missing_package")
                    && c.cfg["managed_release"] == true
                {
                    c.warm()?;
                    c.rpc(a, method, &req["params"])?
                } else {
                    first?
                };
                if method == "service.health" {
                    members::away(&c, slot.others(), &mut v);
                }
                if method == "service.submit"
                    && let Some(path) = v["events"].as_str()
                    && let Some(base) = uri
                        .path()
                        .strip_suffix("/rpc")
                        .filter(|p| p.starts_with("/services/"))
                {
                    v["events"] = json!(format!("{base}{path}"));
                }
                Ok(json!({"jsonrpc":"2.0","id":req["id"],"result":v}))
            })
        })
        .await
        .unwrap_or_else(|_| Err("request_failed".into())),
    )
}
async fn manage(who: Caller, h: HeaderMap, Json(cmd): Json<Value>) -> Response {
    let c = match who.service() {
        Ok(c) => c,
        Err(code) => return respond(Err(code)),
    };
    let done = tokio::task::spawn_blocking(move || {
        refusals::call(&c, &h, "release", None, || {
            release::command(&c, &auth(&c, &h)?, &cmd)
        })
    });
    respond(done.await.unwrap_or_else(|_| Err("release_error".into())))
}
async fn transaction_schema(Open(c): Open, h: HeaderMap) -> Response {
    respond(
        tokio::task::spawn_blocking(move || {
            refusals::call(&c, &h, "transactions.schema", None, || {
                let actor = &auth(&c, &h)?;
                checked(
                    c.cfg["transaction_only"] == true || c.cfg["transaction_targets"].is_object(),
                    "denied",
                )?;
                c.viewed(actor, |_| transactions::openapi())
            })
        })
        .await
        .unwrap_or_else(|_| Err("schema_error".into())),
    )
}
async fn transaction(
    who: Caller,
    axum::extract::Path(key): axum::extract::Path<String>,
    h: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let c = match who.service() {
        Ok(c) => c,
        Err(code) => return respond(Err(code)),
    };
    let result = tokio::task::spawn_blocking(move || {
        refusals::call(&c, &h, "transaction", Some(&key), || {
            apply_transaction(&c, &h, &key, &body)
        })
    });
    respond(
        result
            .await
            .unwrap_or_else(|_| Err("request_failed".into())),
    )
}

fn apply_transaction(c: &Cluster, h: &HeaderMap, key: &str, body: &Value) -> Outcome<Value> {
    let actor = &auth(c, h)?;
    checked(
        c.cfg["transaction_only"] == true || c.cfg["transaction_targets"].is_object(),
        "denied",
    )?;
    let lease = h.get("x-lease").and_then(|h| h.to_str().ok()).unwrap_or("");
    c.db.transaction(key,actor,body, |t| {
            authorize(t,actor)?;
            let mut request = t.get("request", key)?;
            checked(!request.is_null(), "denied")?;
            decision::commanded(c,&request,actor,body,t.now)?;
            if body["op"]=="submit_evidence"{
                checked(actor["role"]=="observer","denied")?;
                return saga::ingest(c,t,key,&body["envelope"],Some(text(actor,"principal")?));
            }
            decision::undisputed(&request)?;
            let mut shared = t.get("meta", "transactions")?;
            if actor["role"]=="approver" && (body.get("op").is_none() || body["op"]=="command")
                && body.as_object().is_some_and(|o|o.keys().all(|k|matches!(k.as_str(),"op"|"command"|"command_id")))
                && matches!(body["command"]["kind"].as_str(),Some("approve"|"reject"|"revoke"))
                && let Some(receipt)=devdesk_core::service_transactions::approval_receipt(
                    &shared,key,text(actor,"principal")?,text(body,"command_id")?,&body["command"]
                ).map_err(|e|e.code)? {
                return Ok(receipt);
            }
            binding::guard(c,&request,body,&actor["role"],&shared,t.now)?;
            let before = hash(&(&shared,&request));
            let previous=request.clone();
            let cmd = &body["command"];
            let observation=binding::observation_revision(&shared,&request,cmd);
            let subject = hash(&cmd["key"]);
            let kind = cmd["kind"].as_str();
            if matches!(kind, Some("approve" | "reject")) {
                decision::decidable(&request,actor,cmd)?;
                saga::lost(t,&mut shared,&request,text(cmd,"key")?)?;
            }
            // Recheck the approving identity under the same lock as egress.
            // A replay must never renew that authority or authorize a new send.
            if matches!(kind,Some("dispatch"|"permit")) {
                let approval=&request["approvers"][&subject];
                if !approval.is_null() {
                    authorize(t,approval).map_err(|_|"approval_revoked")?;
                }
            }
            let generation=text(&c.cfg,"generation")?;
            let result=transactions::execute(&mut shared,&mut request,actor,body,lease,t.now,generation)?;
            if matches!(kind, Some("observe"|"receive")) && cmd["evidence"]["verdict"]=="applied"
                && let Some(space)=c.cfg["arbitration"]["space"].as_str() {
                let op=text(cmd,"key")?;
                let item=devdesk_core::service_transactions::planned(&shared,key,op).map_err(|e|e.code)?;
                let target=text(&item["spec"],"target")?;
                let receipt=text(&cmd["evidence"],"receipt")?;
                let entry=hash(&("posting/v1",space,target,receipt));
                if let Err(error)=t.occupy(&entry,&hash(&(key,op))) {
                    checked(error=="business_key_reserved",&error)?;
                    let mut frozen=previous;
                    let verdict=kernel::transition::disputed(&mut frozen,&entry);
                    // The amounts of the disputed receipt are not taken over.
                    let mut ledger=t.get("meta","transactions")?;
                    saga::dispute(&mut ledger,key,t.now,op,&hash(body))?;
                    t.put("meta","transactions",&ledger,None)?;
                    t.put("posting_dispute",&hash(&(key,op)),&json!({"at":t.now,
                       "actor":actor["principal"],"command":body,"subject":entry}),None)?;
                    c.save(t,&mut frozen,&verdict.event,None)?;
                    return Ok(json!({"stage":"conflict","pending":true}));
                }
            }
            if kind == Some("approve") && result["replay"]!=true {
                request["approvers"][&subject]=credential(actor);
            }
            if hash(&(&shared,&request))!=before {
                t.put("meta","transactions",&shared,None)?;
                if observation.is_some() && request==previous && (observation==binding::observation_revision(&shared,&request,cmd)
                    || (request["status"]!="blocked" && result["stage"]=="applied" && result["pending"]!=true)) {
                    return Ok(result);
                }
                let operation=body.get("op").unwrap_or(&cmd["kind"]);
                request["transaction"]=json!({
                    "actor":actor["principal"],"role":actor["role"],"command_id":body["command_id"],
                    "operation":operation,"stage":result["stage"],"digest":hash(&body),"target_key":cmd["key"]
                });
                let mounted=request["has_transactions"]==true;
                if mounted {
                    binding::next(&mut request,&shared,t.now)?;
                }
                audit::transaction(t,actor,key,body,&result)?;
                let due=if mounted && previous["status"]==request["status"] {
                    request["scheduled_for"].as_u64().or_else(||match request["status"].as_str(){
                        Some("queued")=>request["wake_at"].as_u64().or(Some(t.now)),
                        Some("running")=>request["until"].as_u64(),_=>None})
                } else if mounted && request["status"]=="queued" {Some(t.now)} else {None};
                c.save(t,&mut request,"transaction.changed",due)?;
            }
            Ok(result)
        })
}
fn metadata(f: &Value) -> Value {
    let mut result = kernel::exposed(f);
    result["kind"] = f["kind"].clone();
    result
}
// An approver sees only the explicit question and routing information. Apply the
// same projection to command receipts (including older cached responses).
pub(super) fn visible(mut snapshot: Value, role: &str) -> Value {
    if role == "approver"
        && let Some(fields) = snapshot.as_object_mut()
    {
        fields.retain(|k, _| {
            matches!(
                k.as_str(),
                "request_id"
                    | "cursor"
                    | "status"
                    | "revision"
                    | "project_id"
                    | "interaction_mode"
                    | "interaction"
                    | "service"
                    | "version"
                    | "digest"
                    | "release_id"
                    | "release_revision"
                    | "created_at"
            )
        });
        snapshot["input"] = Value::Null;
        snapshot["files"] = json!([]);
    }
    snapshot
}

pub(crate) fn view(r: &Value) -> Value {
    let mut result = json!({"request_id":r["id"],"cursor":r["revision"],"files":r["files"].as_array().into_iter().flatten().filter(|f|kernel::offered(r,f)).map(metadata).collect::<Vec<_>>()});
    for k in [
        "status",
        "revision",
        "project_id",
        "input",
        "interaction_mode",
        "interaction",
        "service",
        "version",
        "result",
        "error",
        "last_step_error",
        "pending",
        "digest",
        "tx_discrepancy",
        "saga_next",
        "settlement",
        "release_id",
        "release_revision",
        "created_at",
    ] {
        result[k] = r[k].clone()
    }
    result["progress"] = kernel::progress(r);
    result["handling"] = kernel::handling::shown(r, false);
    if let Some(items) = r["pending_transactions"].as_array() {
        result["pending_transactions"] = Value::Array(
            items
                .iter()
                .map(|v| json!({"key":v["key"],"operation":v["operation"],"digest":v["digest"]}))
                .collect(),
        );
    }
    result
}
impl Cluster {
    fn rpc(&self, a: &Value, method: &str, p: &Value) -> Outcome<Value> {
        let owner = text(a, "principal")?;
        let role = text(a, "role")?;
        checked(role != "evidence_reader", "denied")?;
        checked(
            ["project_id", "service", "version"]
                .iter()
                .all(|k| p[*k] == self.cfg[*k]),
            "denied",
        )?;
        if self.cfg["recovery_only"] == true {
            checked(
                matches!(
                    method,
                    "service.get"
                        | "service.events"
                        | "service.archive"
                        | "service.diagnostics"
                        | "service.download"
                        | "service.cancel"
                        | "service.resolve"
                        | "service.health"
                        | "service.approvals"
                        | "service.requests"
                        | "service.review"
                        | "service.agent.review_rollback"
                        | "service.agent.rollback"
                        | "service.access.revoke"
                        | "service.audit"
                        | "service.deliveries"
                        | "service.policy"
                        | "service.policy.update"
                ),
                "recovery_only",
            )?;
        }
        if method == "service.access.revoke" {
            return access::revoke(self, a, p);
        }
        if method == "service.admission" {
            return access::admission(self, a, p);
        }
        if matches!(method, "service.providers" | "service.providers.update") {
            checked(role == "admin", "denied")?;
            return self.authorized(a, |t| material::admin(t, a, method, p));
        }
        if method == "service.providers.reconcile" {
            return material::reconcile(self, a, p);
        }
        if method == "service.diagnostics" {
            checked(role == "admin", "denied")?;
            return self.viewed(a, |t| t.diagnostics(text(p, "request_id")?));
        }
        if method == "service.health" {
            checked(role == "admin", "denied")?;
            return self.viewed(a, |t| scrape::standing(self, t));
        }
        if policy::METHODS.contains(&method) {
            return policy::handle(self, a, method, p);
        }
        if method == audit::METHOD {
            return audit::handle(self, a, p);
        }
        if deliveries::METHODS.contains(&method) {
            return deliveries::handle(self, a, method, p);
        }
        if desk::METHODS.contains(&method) {
            return desk::handle(self, a, method, p);
        }
        if method == "service.signal" {
            return scheduling::signal(self, a, p);
        }
        if method.starts_with("service.agent.") {
            return agent::handle(self, a, method, p);
        }
        if matches!(method, "service.upload.begin" | "service.upload.commit") {
            return transport::upload(self, a, method, p);
        }
        if method == "service.upload" {
            self.viewed(a, |_| Ok(()))?;
            checked(role == "requester", "denied")?;
            let name = text(p, "name")?;
            checked(
                !name.contains(['/', '\\']) && !name.chars().any(char::is_control),
                "invalid_filename",
            )?;
            let data = STANDARD
                .decode(p["content_base64"].as_str().ok_or("invalid_file")?)
                .map_err(|_| "invalid_file")?;
            let media = transport::media_type(name, &data)?;
            let stage = self.stage(&data)?;
            let digest = &stage.digest;
            let file = hash(&(owner, name, &digest, media));
            let reference = json!({"name":name,"filename":name,"media_type":media,"sha256":digest,"size":data.len(),"revision":1});
            self.together(a, |t| {
                stage.pin(t)?;
                t.put(
                    "upload",
                    &hash(&(owner, &file)),
                    &json!({"file_id":file,"kind":"input","reference":reference}),
                    None,
                )
            })?;
            return Ok(json!({"file_id":file,"sha256":digest}));
        }
        let act = |t: &mut Tx| {
            if method == "service.submit" {
                checked(role == "requester", "denied")?;
                return self.submit(t, owner, p);
            }
            let id = text(p, "request_id")?;
            let mut r = t.get("request", id)?;
            if let Some(entry) = archive::instead(t, &r, id, a, method, p)? {
                return Ok(entry);
            }
            let owned = r["owner"] == owner && role == "requester";
            let reviewer = matches!(role, "reviewer" | "approver")
                && r["interaction"]["role"] == role
                && (role != "approver" || r["owner"] != owner);
            checked(
                !r.is_null()
                    && (owned
                        || role == "admin"
                        || reviewer
                        || (matches!(role, "reviewer" | "approver")
                            && method == "service.respond")),
                "denied",
            )?;
            match method {
                "service.get" => {
                    if r["status"] == "waiting_interaction"
                        && r["interaction"]["expires_at"]
                            .as_u64()
                            .is_some_and(|until| until <= t.now)
                    {
                        let revision = r["revision"]
                            .as_u64()
                            .and_then(|v| v.checked_add(1))
                            .ok_or("revision_exhausted")?;
                        r["interaction"]["interaction_id"] = json!(super::id());
                        r["interaction"]["revision"] = json!(revision);
                        kernel::stamp_question(&mut r["interaction"], t.now);
                        if r["relay"].is_object() {
                            r["relay"]["public_question"] =
                                r["interaction"]["interaction_id"].clone();
                            if let Some(child) = nested::asking(&mut r) {
                                kernel::stamp_question(&mut child["interaction"], t.now);
                            }
                        }
                        self.save(t, &mut r, "interaction.required", None)?;
                    }
                    let mut snapshot = view(&r);
                    if (r["has_transactions"] == true || self.cfg["transaction_only"] == true)
                        && devdesk_core::service_transactions::disputed(
                            &t.get("meta", "transactions")?,
                            id,
                        )
                        .map_err(|e| e.code)?
                    {
                        snapshot["tx_discrepancy"] = json!(true);
                    }
                    return Ok(visible(snapshot, role));
                }
                "service.events" => {
                    let mut page = t.history(id, p["cursor"].as_i64().unwrap_or(0), false)?;
                    if role != "admin" {
                        for event in &mut page {
                            if let Some(item) = event.as_object_mut() {
                                for field in ["node", "epoch", "step"] {
                                    item.remove(field);
                                }
                            }
                        }
                    }
                    return Ok(json!(page));
                }
                "service.archive" if role == "admin" => {
                    let entry = t.get("archive", id)?;
                    return Ok(if !entry["sha256"].is_string() {
                        json!({"pending":true,"errors":entry["errors"],"code":entry["last_error"]})
                    } else {
                        entry
                    });
                }
                "service.download" if owned => {
                    let file = r["files"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|f| f["kind"] == "final" && f["file_id"] == p["file_id"])
                        .ok_or("denied")?;
                    return Ok(metadata(file));
                }
                "service.resolve" if role == "admin" => (),
                "service.cancel" | "service.respond" => (),
                _ => return Err("denied".into()),
            }
            let key = hash(&(id, owner, role, text(p, "command_id")?));
            let sig = hash(&(method, p));
            let old = t.get("command", &key)?;
            if !old.is_null() {
                checked(old["signature"] == sig, "idempotency_conflict")?;
                return Ok(visible(old["result"].clone(), role));
            }
            if method == "service.resolve"
                && let Some(result) = resolve::attempt(self, t, &r, owner, p)?
            {
                t.put(
                    "command",
                    &key,
                    &json!({"signature":sig,"result":result}),
                    None,
                )?;
                return Ok(result);
            }
            if method == "service.resolve" {
                resolve::apply(self, t, &mut r, owner, p)?;
            } else if method == "service.cancel" {
                checked(owned, "denied")?;
                resolve::cancel(self, t, &mut r, owner)?;
            } else {
                let q = &r["interaction"];
                checked(
                    r["status"] == "waiting_interaction"
                        && q["role"] == role
                        && (role != "approver" || r["owner"] != owner)
                        && q["expires_at"].as_u64().is_none_or(|until| until > t.now)
                        && q["interaction_id"] == p["interaction_id"]
                        && q["revision"] == p["revision"]
                        && q["actions"]
                            .as_array()
                            .is_some_and(|actions| actions.contains(&p["action"])),
                    "stale",
                )?;
                binding::forward(t, &r)?;
                DomainPackages::validate_service(&q["schema"], &p["answer"]).map_err(|e| e.code)?;
                admission::recheck(self, &r, t.now)?;
                audit::answer(t, a, &r, p)?;
                if q["quorum"].is_number() {
                    checked(role == "approver" && r["owner"] != owner, "denied")?;
                    let prior = r["decisions"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default();
                    let remaining =
                        kernel::decision::remaining(q, prior, owner).map_err(|e| e.code)?;
                    for d in prior
                        .iter()
                        .filter(|d| d["interaction_id"] == q["interaction_id"])
                    {
                        authorize(t, &d["actor"]).map_err(|_| "approval_revoked")?;
                    }
                    let mut decisions = prior.to_vec();
                    decisions.push(json!({"interaction_id":q["interaction_id"],"subject":owner,"actor":credential(a),"action":p["action"],"answer_digest":hash(&p["answer"]),"at":t.now}));
                    r["decisions"] = json!(decisions);
                    if remaining > 0 && p["action"] == "approve" {
                        r["interaction"]["remaining"] = json!(remaining);
                        self.save(t, &mut r, "interaction.vote", None)?;
                        let result = visible(view(&r), role);
                        t.put(
                            "command",
                            &key,
                            &json!({"signature":sig,"result":result}),
                            None,
                        )?;
                        return Ok(result);
                    }
                }
                r["receipt"] = json!({"action":p["action"],"answer":p["answer"],"role":role,"interaction_id":p["interaction_id"]});
                nested::respond(&mut r).map_err(|e| e.code)?;
                r["interaction"] = Value::Null;
                r["status"] = json!("queued");
                self.save(t, &mut r, "interaction.resolved", Some(t.now))?;
            }
            let result = visible(view(&r), role);
            t.put(
                "command",
                &key,
                &json!({"signature":sig,"result":result}),
                None,
            )?;
            Ok(result)
        };
        let mut out = match method {
            "service.submit" => self.db.submission(|t| {
                authorize(t, a)?;
                act(t)
            }),
            "service.get" | "service.events" | "service.archive" | "service.download" => {
                self.viewed(a, act)
            }
            _ => self.together(a, act),
        }?;
        if method == "service.archive" {
            return archive::read(self, out, p);
        }
        if method == "service.download" && p["metadata_only"] != true {
            out["content_base64"] =
                json!(STANDARD.encode(self.read_object(text(&out, "sha256")?)?));
        }
        Ok(out)
    }
}
