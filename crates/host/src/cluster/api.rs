use super::*;
#[path = "transport.rs"]
pub(super) mod transport;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};

pub(super) async fn serve(c: Arc<Cluster>, port: u16) -> Outcome<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|_| "bind_failed")?;
    let app = tokio::task::spawn_blocking(move || catalog(c))
        .await
        .map_err(|_| "catalog_init")??;
    axum::serve(listener, app)
        .await
        .map_err(|_| "serve_failed".into())
}
fn cluster_routes(c: Arc<Cluster>) -> Router {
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

fn catalog(primary: Arc<Cluster>) -> Outcome<Router> {
    let mut app = cluster_routes(primary.clone());
    let mut identities = std::collections::BTreeSet::new();
    let mut scopes = std::collections::BTreeSet::new();
    let mut members = vec![(String::new(), primary.clone())];
    if let Some(map) = primary.cfg.get("catalog") {
        let map = map
            .as_object()
            .filter(|m| m.len() <= 63)
            .ok_or("invalid_catalog")?;
        for (alias, path) in map {
            checked(
                !alias.is_empty()
                    && alias.len() <= 64
                    && alias
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
                "bad_alias",
            )?;
            let path = path
                .as_str()
                .filter(|p| std::path::Path::new(p).is_absolute())
                .ok_or("bad_config")?;
            let peer = Arc::new(Cluster::open_path(true, path)?);
            checked(peer.cfg.get("catalog").is_none(), "recursive_catalog")?;
            members.push((format!("/services/{alias}"), peer));
        }
    }
    for (_, c) in &members {
        let cfg = &c.cfg;
        checked(
            scopes.insert(hash(&(&cfg["tenant"], &cfg["namespace"])))
                && identities.insert(hash(&(
                    &cfg["tenant"],
                    &cfg["project_id"],
                    &cfg["service"],
                    &cfg["version"],
                ))),
            "duplicate_service",
        )?;
    }
    for (prefix, c) in &members {
        super::start_background(c.clone())?;
        if !prefix.is_empty() {
            app = app.nest(prefix, cluster_routes(c.clone()));
        }
    }
    let directory = Router::new()
        .route("/catalog", get(discover))
        .with_state(Arc::new(members));
    Ok(app.merge(directory))
}
type Directory = Arc<Vec<(String, Arc<Cluster>)>>;
async fn discover(State(members): State<Directory>, h: HeaderMap) -> Response {
    respond(tokio::task::spawn_blocking(move||{
        let mut found=vec![];
        for (prefix,c) in members.iter() {
            let Ok(actor)=auth(c,&h) else {continue};
            if !matches!(actor["role"].as_str(),Some("admin"|"requester")){continue}
            let entry=c.authorized(actor,|t|{
                let cfg=&c.cfg;
                let state=t.get("meta","release")?;
                let release=&state["active"];
                let digest=release.as_str().map(|id|&state["manifests"][id]["package_digest"]).unwrap_or(&cfg["digest"]);
                Ok(json!({"tenant":cfg["tenant"],"project_id":cfg["project_id"],"service":cfg["service"],"version":cfg["version"],
                   "base":prefix,"digest":digest,"release_id":release,"paused":cfg["paused"]==true || t.get("meta","admission")?["paused"]==true}))
            });
            if let Ok(record)=entry {found.push(record)}
        }
        checked(!found.is_empty(),"denied")?;
        Ok(json!({"services":found}))
    }).await.unwrap_or_else(|_|Err("directory_failed".into())))
}
async fn health(State(c): State<Arc<Cluster>>) -> StatusCode {
    static PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);
    let Ok(permit) = PROBES.try_acquire() else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        c.db.ready()
    });
    if matches!(
        tokio::time::timeout(Duration::from_millis(1400), job).await,
        Ok(Ok(Ok(())))
    ) {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}
type Response = (StatusCode, Json<Value>);
fn respond(result: Outcome<Value>) -> Response {
    match result {
        Ok(x) => (StatusCode::OK, Json(x)),
        Err(e) => {
            let status = match e.as_str() {
                "denied" => StatusCode::FORBIDDEN,
                "idempotency_conflict" | "stale" => StatusCode::CONFLICT,
                "durability_unconfirmed"
                | "durability_unavailable"
                | "runtime_storage"
                | "authority_closed"
                | "object_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::BAD_REQUEST,
            };
            (status, Json(json!({"error":{"data":{"code":e}}})))
        }
    }
}
fn auth<'a>(c: &'a Cluster, h: &HeaderMap) -> Outcome<&'a Value> {
    let token = h
        .get("authorization")
        .and_then(|x| x.to_str().ok())
        .and_then(|x| x.strip_prefix("Bearer "))
        .filter(|t| t.len() >= 32)
        .ok_or("denied")?;
    c.cfg["tokens"].get(token).ok_or_else(|| "denied".into())
}
async fn handle(
    State(c): State<Arc<Cluster>>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    h: HeaderMap,
    Json(req): Json<Value>,
) -> Response {
    respond(
        tokio::task::spawn_blocking(move || {
            let a = auth(&c, &h)?;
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
        .await
        .unwrap_or_else(|_| Err("request_failed".into())),
    )
}
async fn manage(State(c): State<Arc<Cluster>>, h: HeaderMap, Json(cmd): Json<Value>) -> Response {
    respond(tokio::task::spawn_blocking(move||{
        let a=auth(&c,&h)?;
        checked(c.cfg["managed_release"]==true && c.cfg["recovery_only"]!=true,"denied")?;
        if a["role"]=="evidence_reader" {
            return c.authorized(a,|t|release::position_page(&t.get("meta","release")?, &cmd, a, &c.cfg));
        }
        checked(a["role"]=="admin","denied")?;
        c.authorized(a,|_|Ok(()))?;
        if cmd["op"]=="distribute"{return release::distribution::publish(&c,a,&cmd)}
        if cmd["op"]=="stage"{
            release::distribution::ensure(&c,text(&cmd["manifest"],"package_digest")?)?;
            checked(c.matches_manifest(&cmd["manifest"]),"release_scope_mismatch")?}
        let cmd=release::distribution::prepare(&c,a,&cmd)?;
        c.authorized(a,|t|{
            let mut state=t.get("meta","release")?;
            if matches!(cmd["op"].as_str(), Some("promote"|"rollback"|"migrate")) {
                let candidate=&state["manifests"][text(&cmd,"release_id")?];
                if let Some(digest)=candidate["package_digest"].as_str(){
                    let b=c.bundle(digest).ok_or("missing_package")?;
                    admission::validate(&c.cfg,&b,t.now)?;
                }
            }
            release::distribution::legacy_bindings(&c,&mut state,&cmd)?;
            let result=if cmd["op"]=="authorize_improvement" {
                release::improvement::authorize(&c,a,&mut state,&cmd,t.now)?
            }else if cmd["op"]=="migrate" {
                release::migration::apply(&c,t,&mut state,&cmd)?
            } else {
                release::improvement::check(&c,&state,&cmd)?;
                release::manage(&mut state,&cmd,t.now)?
            };
            if cmd["op"]!="status" && cmd["op"]!="evidence"{
                t.put("meta","release",&state,None)?;
                t.put("release_audit",&id(),&json!({"at":t.now,"principal":a["principal"],"command":cmd,"receipt":result}),None)?;
            }
            Ok(result)
        })
    }).await.unwrap_or_else(|_|Err("release_error".into())))
}
async fn transaction_schema(State(c): State<Arc<Cluster>>, h: HeaderMap) -> Response {
    respond(
        tokio::task::spawn_blocking(move || {
            let actor = auth(&c, &h)?;
            checked(
                c.cfg["transaction_only"] == true || c.cfg["transaction_targets"].is_object(),
                "denied",
            )?;
            c.authorized(actor, |_| transactions::openapi())
        })
        .await
        .unwrap_or_else(|_| Err("schema_error".into())),
    )
}
async fn transaction(
    State(c): State<Arc<Cluster>>,
    axum::extract::Path(key): axum::extract::Path<String>,
    h: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let result = tokio::task::spawn_blocking(move || apply_transaction(&c, &h, &key, &body)).await;
    respond(result.unwrap_or_else(|_| Err("request_failed".into())))
}

fn apply_transaction(c: &Cluster, h: &HeaderMap, key: &str, body: &Value) -> Outcome<Value> {
    let actor = auth(c, h)?;
    checked(
        c.cfg["transaction_only"] == true || c.cfg["transaction_targets"].is_object(),
        "denied",
    )?;
    let lease = h.get("x-lease").and_then(|h| h.to_str().ok()).unwrap_or("");
    c.db.transaction(key,actor,body, |t| {
            authorize(t,actor)?;
            let mut request = t.get("request", key)?;
            checked(!request.is_null(), "denied")?;
            if c.cfg["recovery_only"]==true ||
                (c.cfg["transaction_only"]!=true && admission::recheck(c,&request,t.now).is_err()) {
                admission::recovery_command(&request,actor,body)?;
            }
            if body["op"]=="saga_review"{
                return saga::review(c,t,&mut request,actor,body);
            }
            if body["op"]=="submit_evidence"{
                checked(actor["role"]=="observer","denied")?;
                return saga::ingest(c,t,key,&body["envelope"],Some(text(actor,"principal")?));
            }
            checked(request["posting_conflict"].is_null(),"posting_disputed")?;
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
                checked(actor["principal"] != request["owner"],"denied")?;
                if kind == Some("approve") && let Some(expiry) = actor["expires_at"].as_u64() {
                    checked(cmd["until"].as_u64().is_some_and(|v|v<=expiry),"approval_expires")?;
                }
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
                    frozen["posting_conflict"]=json!(entry);
                    t.put("posting_dispute",&hash(&(key,op)),&json!({"at":t.now,
                       "actor":actor["principal"],"command":body,"subject":entry}),None)?;
                    if !terminal(&frozen){frozen["status"]=json!("blocked");}
                    c.save(t,&mut frozen,"transaction.disputed",None)?;
                    return Ok(json!({"stage":"conflict","pending":true}));
                }
            }
            if kind == Some("approve") && result["replay"]!=true {
                request["approvers"][&subject]=credential(actor);
                if saga::active(&request)&&request["saga_blocker"]=="approval_revoked" {
                    request["saga_blocker"]=Value::Null;
                }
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
                    if body["op"]=="claim" && request["status"]=="running" {
                        request["status"]=json!("blocked");
                    }
                    binding::next(&mut request,&shared,t.now)?;
                }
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
fn view(r: &Value) -> Value {
    let mut result = json!({"request_id":r["id"],"cursor":r["revision"],"files":r["files"].as_array().into_iter().flatten().map(metadata).collect::<Vec<_>>()});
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
        "digest",
        "progress",
        "tx_discrepancy",
        "saga_next",
        "release_id",
        "release_revision",
        "created_at",
    ] {
        result[k] = r[k].clone()
    }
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
                        | "service.health"
                        | "service.agent.review_rollback"
                        | "service.agent.rollback"
                        | "service.access.revoke"
                ),
                "recovery_only",
            )?;
        }
        if method == "service.access.revoke" {
            checked(role == "admin", "denied")?;
            let principal = text(p, "principal")?;
            let target = text(p, "role")?;
            checked(principal != owner, "denied")?;
            let key = hash(&(principal, target));
            return self.authorized(a,|t|{
                let old=t.get("access",&key)?;
                let epoch=old["epoch"].as_u64().unwrap_or(1);
                let command=hash(&(owner,text(p,"command_id")?));
                if old["command"]==command{
                    checked(old["signature"]==hash(p),"idempotency_conflict")?;
                    return Ok(old)
                }
                checked(p["expected_epoch"]==epoch,"stale")?;
                let next=epoch.checked_add(1).ok_or("epoch_limit")?;
                let receipt=json!({"epoch":next,"at":t.now,"revoked_by":owner,"command":command,"signature":hash(p)});
                t.put("access",&key,&receipt,None)?;
                Ok(receipt)
            });
        }
        if matches!(method, "service.providers" | "service.providers.update") {
            checked(role == "admin", "denied")?;
            return self.authorized(a, |t| material::admin(t, method, p));
        }
        if method == "service.providers.reconcile" {
            return material::reconcile(self, a, p);
        }
        if method == "service.admission" {
            checked(role == "admin", "denied")?;
            return self.authorized(a,|t|{
                let old=t.get("meta","admission")?;
                let revision=old["revision"].as_u64().unwrap_or(0);
                let key=hash(&(owner,text(p,"command_id")?));
                let prior=t.get("admission_audit",&key)?;
                if !prior.is_null() {
                    checked(prior["signature"]==hash(p),"idempotency_conflict")?;
                    return Ok(prior);
                }
                checked(p["expected_revision"]==revision && p["paused"].is_boolean(),"stale")?;
                let receipt=json!({"revision":revision+1,"paused":p["paused"],"actor":owner,"at":t.now,"signature":hash(p)});
                t.put("admission_audit",&key,&receipt,None)?;
                t.put("meta","admission",&receipt,None)?;
                Ok(receipt)
            });
        }
        if method == "service.diagnostics" {
            checked(role == "admin", "denied")?;
            return self.authorized(a, |t| t.diagnostics(text(p, "request_id")?));
        }
        if method == "service.health" {
            checked(role == "admin", "denied")?;
            return self.authorized(a, |t| coordination::progress(self, t));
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
            self.authorized(a, |_| Ok(()))?;
            checked(role == "requester", "denied")?;
            let name = text(p, "name")?;
            checked(
                !name.contains(['/', '\\']) && !name.chars().any(char::is_control),
                "invalid_filename",
            )?;
            let data = STANDARD
                .decode(p["content_base64"].as_str().ok_or("invalid_file")?)
                .map_err(|_| "invalid_file")?;
            let stage = self.stage(&data)?;
            let digest = &stage.digest;
            let file = hash(&(owner, name, &digest, &p["media_type"]));
            let reference = json!({"name":name,"filename":name,"media_type":p["media_type"],"sha256":digest,"size":data.len(),"revision":1});
            self.authorized(a, |t| {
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
        let mut out=self.authorized(a,|t|{
            if method=="service.submit"{
                checked(role=="requester","denied")?;
                return self.submit(t,owner,p)
            }
            let id=text(p,"request_id")?;
            let mut r=t.get("request",id)?;
            let owned=r["owner"]==owner && role=="requester";
            let reviewer=matches!(role,"reviewer"|"approver") && r["interaction"]["role"]==role;
            checked(!r.is_null() && (owned || role=="admin" || reviewer || (matches!(role,"reviewer"|"approver") && method=="service.respond")),"denied")?;
            match method {
                "service.get"=>{
                    if r["status"]=="waiting_interaction" && r["interaction"]["expires_at"].as_u64().is_some_and(|until|until<=t.now) {
                        let revision=r["revision"].as_u64().and_then(|v|v.checked_add(1)).ok_or("revision_exhausted")?;
                        r["interaction"]["interaction_id"]=json!(super::id());
                        r["interaction"]["revision"]=json!(revision);
                        kernel::stamp_question(&mut r["interaction"],t.now);
                        if r["relay"].is_object(){
                            r["relay"]["public_question"]=r["interaction"]["interaction_id"].clone();
                            kernel::stamp_question(&mut r["child"]["interaction"],t.now);
                        }
                        self.save(t,&mut r,"interaction.required",None)?;
                    }
                    let mut snapshot=view(&r);
                    if (r["has_transactions"]==true || self.cfg["transaction_only"]==true)
                        && devdesk_core::service_transactions::disputed(&t.get("meta","transactions")?,id).map_err(|e|e.code)? {
                        snapshot["tx_discrepancy"]=json!(true);
                    }
                    return Ok(snapshot)
                },
                "service.events"=>{
                    let mut page=t.history(id,p["cursor"].as_i64().unwrap_or(0),false)?;
                    if role!="admin"{
                        for event in &mut page {
                            if let Some(item)=event.as_object_mut(){for field in ["node","epoch","step"]{item.remove(field);}}
                        }
                    }
                    return Ok(json!(page))
                },
                "service.archive" if role=="admin"=>{
                    let entry=t.get("archive",id)?;
                    return Ok(if !entry["sha256"].is_string(){json!({"pending":true})}else{entry})
                },
                "service.download" if owned =>{
                    let file=r["files"].as_array().into_iter().flatten().find(|f|f["kind"]=="final"&&f["file_id"]==p["file_id"]).ok_or("denied")?;
                    return Ok(metadata(file))
                }
                "service.cancel"|"service.respond"=>(),
                _=>return Err("denied".into()),
            }
            let key=hash(&(id,owner,role,text(p,"command_id")?));
            let sig=hash(&(method,p));
            let old=t.get("command",&key)?;
            if !old.is_null(){checked(old["signature"]==sig,"idempotency_conflict")?;return Ok(old["result"].clone())}
            if method=="service.cancel" {
                checked(owned,"denied")?;
                checked(!material::uncertain(t,&r)?,"ocr_needs_reconciliation")?;
                if !terminal(&r) && (self.cfg["transaction_only"]==true || r["has_transactions"]==true){
                    let mut shared=t.get("meta","transactions")?;
                    transactions::cancel(&mut shared,&mut r)?;
                    t.put("meta","transactions",&shared,None)?;
                    self.save(t,&mut r,"request.cancelling",None)?;
                } else if !terminal(&r) && r["status"]!="cancelling"{
                    kernel::begin_cancel(&mut r,owner).map_err(|e|e.code)?;
                    r["status"]=json!("cancelled");
                    nested::cancel(&mut r);
                    r["interaction"]=Value::Null;
                    self.save(t,&mut r,"request.cancelled",None)?;
                }
            } else {
                let q=&r["interaction"];
                checked(r["status"]=="waiting_interaction" && q["role"]==role && q["expires_at"].as_u64().is_none_or(|until|until>t.now) && q["interaction_id"]==p["interaction_id"] && q["revision"]==p["revision"] &&
                    q["actions"].as_array().is_some_and(|actions|actions.contains(&p["action"])),"stale")?;
                binding::forward(t,&r)?;
                DomainPackages::validate_service(&q["schema"],&p["answer"]).map_err(|e|e.code)?;
                admission::recheck(self,&r,t.now)?;
                if q["quorum"].is_number(){
                    checked(role=="approver" && r["owner"]!=owner,"denied")?;
                    let prior=r["decisions"].as_array().map(Vec::as_slice).unwrap_or_default();
                    let remaining=kernel::decision::remaining(q,prior,owner).map_err(|e|e.code)?;
                    for d in prior.iter().filter(|d|d["interaction_id"]==q["interaction_id"]){
                        authorize(t,&d["actor"]).map_err(|_|"approval_revoked")?;
                    }
                    let mut decisions=prior.to_vec();
                    decisions.push(json!({"interaction_id":q["interaction_id"],"subject":owner,"actor":credential(a),"action":p["action"],"answer_digest":hash(&p["answer"]),"at":t.now}));
                    r["decisions"]=json!(decisions);
                    if remaining>0 && p["action"]=="approve"{
                        r["interaction"]["remaining"]=json!(remaining);
                        self.save(t,&mut r,"interaction.vote",None)?;
                        let result=view(&r);
                        t.put("command",&key,&json!({"signature":sig,"result":result}),None)?;
                        return Ok(result)
                    }
                }
                r["receipt"]=json!({"action":p["action"],"answer":p["answer"],"role":role,"interaction_id":p["interaction_id"]});
                nested::respond(&mut r)?;
                r["interaction"]=Value::Null;
                r["status"]=json!("queued");
                self.save(t,&mut r,"interaction.resolved",Some(t.now))?;
            }
            let result=view(&r);
            t.put("command",&key,&json!({"signature":sig,"result":result}),None)?;
            Ok(result)
        })?;
        if matches!(method, "service.download" | "service.archive")
            && out["sha256"].is_string()
            && p["metadata_only"] != true
        {
            out["content_base64"] =
                json!(STANDARD.encode(self.read_object(text(&out, "sha256")?)?));
        }
        Ok(out)
    }
    pub(super) fn submit(&self, t: &mut Tx, owner: &str, p: &Value) -> Outcome<Value> {
        self.admit(t, owner, p, None)
    }
    pub(super) fn admit(
        &self,
        t: &mut Tx,
        owner: &str,
        p: &Value,
        delegated: Option<&Value>,
    ) -> Outcome<Value> {
        let key = hash(&(owner, text(p, "request_key")?));
        let mode = p.get("interaction_mode").cloned().unwrap_or(json!("none"));
        let ids = p.get("files").cloned().unwrap_or(json!([]));
        let sig = hash(&(&p["input"], &mode, &ids));
        let old = t.get("submission", &key)?;
        if !old.is_null() {
            checked(old["signature"] == sig, "idempotency_conflict")?;
            return Ok(old["receipt"].clone());
        }
        checked(
            t.active_requests()? < scheduling::policy(t)?.queue_limit,
            "queue_full",
        )?;
        coordination::capacity(t, &self.cfg, "queue", 1)?;
        checked(
            self.cfg["paused"] != true && t.get("meta", "admission")?["paused"] != true,
            "service_paused",
        )?;
        let request = id();
        let manifest = if self.cfg["managed_release"] == true {
            let mut state = t.get("meta", "release")?;
            let routing = release::distribution::routing(self, p, &key)?;
            let manifest = release::freeze(&mut state, &request, &routing)?;
            checked(self.matches_manifest(&manifest), "missing_package")?;
            t.put("meta", "release", &state, None)?;
            manifest
        } else {
            Value::Null
        };
        let transactional = self.cfg["transaction_only"] == true;
        let digest = if manifest.is_object() {
            text(&manifest, "package_digest")?
        } else if transactional {
            "transaction/v1"
        } else {
            text(&self.cfg, "digest")?
        };
        let contract = if transactional {
            json!({"modes":["none"],"input_schema":{"type":"object"}})
        } else {
            self.bundle(digest)
                .ok_or("missing_package")?
                .contract()
                .clone()
        };
        let policies = binding::preflight(&contract, &self.cfg)?;
        DomainPackages::validate_service(&contract["input_schema"], &p["input"])
            .map_err(|e| e.code)?;
        checked(
            contract["modes"]
                .as_array()
                .is_some_and(|m| m.contains(&mode)),
            "invalid_mode",
        )?;
        let ids = ids.as_array().ok_or("invalid_files")?;
        checked(
            (ids.len() as u64) >= contract["min_files"].as_u64().unwrap_or(0)
                && (ids.len() as u64) <= contract["max_files"].as_u64().unwrap_or(0),
            "invalid_files",
        )?;
        let mut files = vec![];
        for file in ids {
            let f = t.get(
                "upload",
                &hash(&(owner, file.as_str().ok_or("invalid_file")?)),
            )?;
            checked(!f.is_null(), "denied")?;
            files.push(f)
        }
        let mut r = json!({"manifest":manifest,"release_id":manifest["release_id"],"release_revision":manifest["release_revision"],"id":request,"owner":owner,"status":"queued","service":p["service"],"version":p["version"],"project_id":p["project_id"],"digest":digest,"contract":contract,"input":p["input"],"files":files,"created_at":t.now,"interaction_mode":mode,"step":0,"epoch":0});
        if !transactional {
            let bundle = self.bundle(digest).ok_or("missing_package")?;
            let inventory = admission::validate(&self.cfg, &bundle, t.now)?;
            r["dependencies_digest"] = json!(hash(&inventory));
        }
        if let Some(job) = delegated {
            r["delegated"] = job["key"].clone();
            r["parent_request_id"] = job["parent"].clone();
        }
        if self.cfg["dependencies"].is_object() {
            r["dependency_digest"] = json!(hash(&self.cfg["dependencies"]));
            r["dependencies"] = self.cfg["dependencies"].clone();
        }
        if contract["transactions"].is_object() {
            r["transaction_policies"] = policies;
        }
        if let Some(url) = self.cfg["webhook"]["url"].as_str() {
            r["webhook"] = json!(hash(&url));
        }
        self.save(
            t,
            &mut r,
            "request.accepted",
            (!transactional).then_some(t.now),
        )?;
        let receipt = json!({"events":transport::events_url(p,&request),"release_id":manifest["release_id"],"request_id":request,"status":"queued","interaction_mode":mode,"digest":digest,"version":p["version"],"revision":1,"cursor":1});
        t.put(
            "submission",
            &key,
            &json!({"signature":sig,"receipt":receipt}),
            None,
        )?;
        Ok(receipt)
    }
}
