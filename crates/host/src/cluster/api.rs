use super::*;
#[path = "transport.rs"]
mod transport;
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
    let app = Router::new()
        .merge(transport::routes())
        .route("/health", get(health))
        .route("/cluster.html", get(web::index))
        .route("/assets/{file}", get(web::asset))
        .route("/rpc", post(handle))
        .route("/release", post(manage))
        .route("/transactions/openapi.json", get(transaction_schema))
        .route("/transactions/{request}", post(transaction))
        .layer(DefaultBodyLimit::max(24 * 1024 * 1024))
        .with_state(c);
    axum::serve(listener, app)
        .await
        .map_err(|_| "serve_failed".into())
}
async fn health(State(c): State<Arc<Cluster>>) -> StatusCode {
    if matches!(
        tokio::task::spawn_blocking(move || c.db.write(|_| Ok(()))).await,
        Ok(Ok(()))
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
                "runtime_storage" | "authority_closed" | "object_unavailable" => {
                    StatusCode::SERVICE_UNAVAILABLE
                }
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
async fn handle(State(c): State<Arc<Cluster>>, h: HeaderMap, Json(req): Json<Value>) -> Response {
    respond(
        tokio::task::spawn_blocking(move || {
            let a = auth(&c, &h)?;
            let method = text(&req, "method")?;
            let first = c.rpc(a, method, &req["params"]);
            let v = if method == "service.submit"
                && first.as_ref().is_err_and(|e| e == "missing_package")
                && c.cfg["managed_release"] == true
            {
                c.warm()?;
                c.rpc(a, method, &req["params"])?
            } else {
                first?
            };
            Ok(json!({"jsonrpc":"2.0","id":req["id"],"result":v}))
        })
        .await
        .unwrap_or_else(|_| Err("request_failed".into())),
    )
}
async fn manage(State(c): State<Arc<Cluster>>, h: HeaderMap, Json(cmd): Json<Value>) -> Response {
    respond(tokio::task::spawn_blocking(move||{
        let a=auth(&c,&h)?;
        checked(c.cfg["managed_release"]==true && a["role"]=="admin","denied")?;
        if cmd["op"]=="distribute"{return release::distribution::publish(&c,&cmd)}
        if cmd["op"]=="stage"{
            release::distribution::ensure(&c,text(&cmd["manifest"],"package_digest")?)?;
            checked(c.matches_manifest(&cmd["manifest"]),"release_scope_mismatch")?}
        c.db.write(|t|{
            let mut state=t.get("meta","release")?;
            let result=release::manage(&mut state,&cmd,t.now)?;
            if cmd["op"]!="status" && cmd["op"]!="evidence"{
                t.put("meta","release",&state,None)?;
                t.put("release_audit",&id(),&json!({"at":t.now,"principal":a["principal"],"command":cmd,"receipt":result}),None)?;
            }
            Ok(result)
        })
    }).await.unwrap_or_else(|_|Err("release_error".into())))
}
async fn transaction_schema(State(c): State<Arc<Cluster>>, h: HeaderMap) -> Response {
    respond(auth(&c, &h).and_then(|_| {
        checked(c.cfg["transaction_only"] == true, "denied")?;
        transactions::openapi()
    }))
}
async fn transaction(
    State(c): State<Arc<Cluster>>,
    axum::extract::Path(key): axum::extract::Path<String>,
    h: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    respond(tokio::task::spawn_blocking(move||{
        let a=auth(&c,&h)?;
        checked(c.cfg["transaction_only"]==true,"denied")?;
        let lease=h.get("x-lease").and_then(|h|h.to_str().ok()).unwrap_or("");
        c.db.write(|t|{
            let mut r=t.get("request",&key)?;
            checked(!r.is_null(),"denied")?;
            let mut shared=t.get("meta","transactions")?;
            let before=hash(&(&shared,&r));
            let result=transactions::execute(&mut shared,&mut r,a,&body,lease,t.now,text(&c.cfg,"generation")?)?;
            if hash(&(&shared,&r))!=before {
                t.put("meta","transactions",&shared,None)?;
                r["transaction"]=json!({"actor":a["principal"],"role":a["role"],"command_id":body["command_id"],
                    "operation":body.get("op").unwrap_or(&body["command"]["kind"]),"stage":result["stage"],
                    "digest":hash(&body),"target_key":body["command"]["key"]});
                c.save(t,&mut r,"transaction.changed",None)?;
            }
            Ok(result)
        })
    }).await.unwrap_or_else(|_|Err("request_failed".into())))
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
        "release_id",
        "release_revision",
        "created_at",
    ] {
        result[k] = r[k].clone()
    }
    result
}
impl Cluster {
    fn rpc(&self, a: &Value, method: &str, p: &Value) -> Outcome<Value> {
        let owner = text(a, "principal")?;
        let role = text(a, "role")?;
        checked(
            ["project_id", "service", "version"]
                .iter()
                .all(|k| p[*k] == self.cfg[*k]),
            "denied",
        )?;
        if matches!(method, "service.providers" | "service.providers.update") {
            checked(role == "admin", "denied")?;
            return self.db.write(|t| material::admin(t, method, p));
        }
        if method.starts_with("service.agent.") {
            return agent::handle(self, a, method, p);
        }
        if matches!(method, "service.upload.begin" | "service.upload.commit") {
            return transport::upload(self, a, method, p);
        }
        if method == "service.upload" {
            checked(role == "requester", "denied")?;
            let name = text(p, "name")?;
            checked(
                !name.contains(['/', '\\']) && !name.chars().any(char::is_control),
                "invalid_filename",
            )?;
            let data = STANDARD
                .decode(p["content_base64"].as_str().ok_or("invalid_file")?)
                .map_err(|_| "invalid_file")?;
            let digest = self.objects.put(&data)?;
            let file = hash(&(owner, name, &digest, &p["media_type"]));
            let reference = json!({"name":name,"filename":name,"media_type":p["media_type"],"sha256":digest,"size":data.len(),"revision":1});
            self.db.write(|t| {
                t.put(
                    "upload",
                    &hash(&(owner, &file)),
                    &json!({"file_id":file,"kind":"input","reference":reference}),
                    None,
                )
            })?;
            return Ok(json!({"file_id":file,"sha256":digest}));
        }
        let mut out=self.db.write(|t|{
            if method=="service.submit"{
                checked(role=="requester","denied")?;
                return self.submit(t,owner,p)
            }
            let id=text(p,"request_id")?;
            let mut r=t.get("request",id)?;
            let owned=r["owner"]==owner && role=="requester";
            let reviewer=role=="reviewer" && r["interaction"]["role"]==role;
            checked(!r.is_null() && (owned || role=="admin" || reviewer || (role=="reviewer" && method=="service.respond")),"denied")?;
            match method {
                "service.get"=>return Ok(view(&r)),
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
                    return Ok(if entry.is_null(){json!({"pending":true})}else{entry})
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
                if !terminal(&r) && self.cfg["transaction_only"]==true{
                    let mut shared=t.get("meta","transactions")?;
                    transactions::cancel(&mut shared,&mut r)?;
                    t.put("meta","transactions",&shared,None)?;
                    self.save(t,&mut r,"request.cancelling",None)?;
                } else if !terminal(&r){
                    r["status"]=json!("cancelled");
                    nested::cancel(&mut r);
                    r["interaction"]=Value::Null;
                    self.save(t,&mut r,"request.cancelled",None)?;
                }
            } else {
                let q=&r["interaction"];
                checked(r["status"]=="waiting_interaction" && q["role"]==role && q["interaction_id"]==p["interaction_id"] && q["revision"]==p["revision"] &&
                    q["actions"].as_array().is_some_and(|actions|actions.contains(&p["action"])),"stale")?;
                DomainPackages::validate_service(&q["schema"],&p["answer"]).map_err(|e|e.code)?;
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
                json!(STANDARD.encode(self.objects.get(text(&out, "sha256")?)?));
        }
        Ok(out)
    }
    fn submit(&self, t: &mut Tx, owner: &str, p: &Value) -> Outcome<Value> {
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
            t.count("request")? < self.cfg["queue_limit"].as_i64().unwrap_or(1000),
            "queue_full",
        )?;
        let request = id();
        let manifest = if self.cfg["managed_release"] == true {
            let mut state = t.get("meta", "release")?;
            let manifest = release::freeze(&mut state, &request, &key)?;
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
