//! Durable one-effect-at-a-time scheduling. No client call drives a request.
use super::*;
use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub(super) fn command(r: &Value, kind: &str) -> Result<String> {
    let h = hash(&(&r["id"], &r["step"], kind));
    Uuid::parse_str(&h[..32])
        .map(|x| x.to_string())
        .map_err(|_| invalid())
}
pub(crate) async fn schedule(app: Arc<App>) {
    let mut active = HashMap::<String, (Arc<AtomicBool>, tokio::task::JoinHandle<()>)>::new();
    let mut hooks: Option<tokio::task::JoinHandle<()>> = None;
    let mut hooks_at = std::time::Instant::now();
    while !app.stopping.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        active.retain(|_, (_, handle)| !handle.is_finished());
        // Webhook deliveries run once a second, one pass at a time, apart from requests.
        if hooks.as_ref().is_none_or(|h| h.is_finished())
            && hooks_at.elapsed() >= Duration::from_secs(1)
        {
            hooks_at = std::time::Instant::now();
            let a = app.clone();
            hooks = Some(tokio::task::spawn_blocking(move || {
                if let Err(e) = webhooks::run(&a) {
                    eprintln!("webhook delivery: {} {}", e.code, e.message);
                }
            }));
        }
        let Ok(w) = app.workspace() else { continue };
        if !std::path::Path::new(&w.global.root())
            .join("domain-services.sqlite3")
            .exists()
        {
            continue;
        }
        let Ok(db) = Ledger::open(&w) else { continue };
        let tx = db.read();
        for (id, (stop, _)) in &active {
            if tx.load(id).is_ok_and(|r| r["status"] == "cancelling") {
                stop.store(true, Ordering::Release)
            }
        }
        for id in tx.runnable().unwrap_or_default() {
            if active.len() >= 4 {
                break;
            }
            if active.contains_key(&id) {
                continue;
            }
            let stop = Arc::new(AtomicBool::new(false));
            let (a, s, key) = (app.clone(), stop.clone(), id.clone());
            let handle = tokio::task::spawn_blocking(move || {
                if let Err(e) = run(&a, &key, s) {
                    eprintln!("service scheduler: {} {key}: {}", e.code, e.message);
                    retry_later(&a, &key, &e.code);
                }
            });
            active.insert(id, (stop, handle));
        }
    }
    for (_, (_, handle)) in active {
        let _ = handle.await;
    }
    if let Some(handle) = hooks {
        let _ = handle.await;
    }
}
/// How long a request whose last attempt failed stays out of the runnable set. Without
/// it the 100 ms scheduler tick retried the same refusal (for example a cancel the
/// platform rightly blocks until an unknown effect is reconciled) hundreds of
/// thousands of times, holding a database connection and a CPU the whole time.
fn retry_delay_ms(code: &str) -> u64 {
    match code {
        "storage_busy" | "revision_conflict" => 1_000,
        _ => 15_000,
    }
}

fn retry_later(app: &App, id: &str, code: &str) {
    let Ok(w) = app.workspace() else { return };
    let Ok(mut db) = Ledger::open(&w) else { return };
    let until = now() + retry_delay_ms(code);
    if let Err(e) = db.write(|tx| tx.defer(id, until)) {
        eprintln!("service scheduler: cannot back off {id}: {}", e.code);
    }
}

fn run(app: &App, id: &str, stop: Arc<AtomicBool>) -> Result<()> {
    let w = app.workspace()?;
    let mut db = Ledger::open(&w)?;
    for _ in 0..16 {
        if app.stopping.load(Ordering::Relaxed) {
            break;
        }
        let mut r = db.read().load(id)?;
        let project = text(&r, "project_id")?.to_owned();
        if !terminal(&r)
            && r["status"] != "cancelling"
            && r["deadline"].as_u64().is_some_and(|t| t <= now())
        {
            return db.write(|tx| {
                let mut r = tx.load(id)?;
                if terminal(&r) || r["status"] == "cancelling" {
                    return Ok(());
                }
                r["error"] = json!({"code":"deadline_exceeded","message":"请求期限已到"});
                calls::cancel(tx, &mut r, "host", &json!("deadline_exceeded"))
            });
        }
        if r["status"] == "waiting_interaction" {
            return db.write(|tx|{
                let mut r=tx.load(id)?;
                if r["status"]=="waiting_interaction" && r["route"].is_object(){return routing::refresh(tx,&mut r)}
                if r["status"]=="waiting_interaction" && r["interaction"]["data"]["binding"].is_string() {
                    if let Err(e)=workflow::validate_response(&w,&r,&r["interaction"]) && e.code=="interaction_closed"{
                        let old=r["interaction"].take();
                        r["receipt"]=json!({"closed":true});
                        r["status"]=json!("running");
                        return tx.save(&mut r,"interaction.closed",json!({"interaction_id":old["interaction_id"]}));
                    }
                    tx.defer(id,now()+5000)?;
                }
                if r["status"]=="waiting_interaction" && r["interaction"]["expires_at"].as_u64().is_some_and(|t|t<=now()){
                    let original=r["interaction"].take();
                    let mut replacement=original.clone();
                    replacement["interaction_id"]=json!(uid());
                    replacement["revision"]=json!(r["revision"].as_u64().unwrap_or(0)+1);
                    replacement["expires_at"]=json!(now()+original["ttl_seconds"].as_u64().unwrap_or(3600).clamp(1,2592000)*1000);
                    replacement.as_object_mut().unwrap().remove("remaining");
                    let detail=json!({"interaction_id":replacement["interaction_id"],"expired":original["interaction_id"]});
                    r["interaction"]=replacement;
                    tx.save(&mut r,"interaction.required",detail)?;
                }
                Ok(())
            });
        }
        if r["status"] == "cancelling" {
            let mut reconciled = None;
            if !r["intent"].is_null() && uncertain(&w, &r)? {
                let command = text(&r["intent"], "command_id")?;
                let engine = w.project_engine(Some(&project))?;
                let Some(usage) =
                    material_processor::ocr_policy::reconcile(&engine, &project, command)?
                else {
                    return db.write(|tx| {
                        if r["pending"] != "receipt_unknown" {
                            r["pending"] = json!("receipt_unknown");
                            tx.save(&mut r, "message", json!({"pending":"receipt_unknown"}))?;
                        }
                        tx.defer(id, now() + 1000)
                    });
                };
                reconciled =
                    Some(json!({"operation":"recognize","command_id":command,"usage":usage}));
            }
            if !calls::settled(&db.read(), &r, false)?
                || !calls::stop(&w, &r)?
                || !workflow::stop(app, &r)?
            {
                return db.write(|tx| tx.defer(id, now() + 300));
            }
            return db.write(|tx| {
                let mut r = tx.load(id)?;
                if let Some(effect) = reconciled {
                    r["effects"].as_array_mut().unwrap().push(effect)
                }
                calls::project(tx, &mut r)?;
                let failed = r["error"].is_object();
                r["status"] = if failed {
                    json!("failed")
                } else {
                    json!("cancelled")
                };
                r["pending"] = Value::Null;
                r["intent"] = Value::Null;
                tx.save(
                    &mut r,
                    if failed {
                        "request.failed"
                    } else {
                        "request.cancelled"
                    },
                    json!({}),
                )
            });
        }
        if r["status"] == "queued" {
            db.write(|tx| {
                r = tx.load(id)?;
                if r["status"] == "queued" {
                    r["status"] = json!("running");
                    tx.save(&mut r, "request.started", json!({}))?;
                }
                Ok(())
            })?;
        }
        if r["status"] != "running" || r["wake_at"].as_u64().is_some_and(|v| v > now()) {
            break;
        }
        let attempt = advance(app, &w, &mut db, &r, &project, stop.clone());
        if attempt.is_ok() && r["step_errors"].is_u64() {
            // The step went through again: the earlier errors are resolved.
            db.write(|tx| {
                let mut current = tx.load(id)?;
                if let Some(object) = current.as_object_mut() {
                    object.remove("step_errors");
                    object.remove("last_step_error");
                }
                tx.save(&mut current, "message", json!({"step_errors":"resolved"}))
            })?;
        }
        if let Err(e) = attempt {
            if matches!(e.code.as_str(), "storage_busy" | "domain_busy") {
                break;
            }
            eprintln!("service {id} step {}: {} {}", r["step"], e.code, e.message);
            return db.write(|tx| {
                let mut current = tx.load(id)?;
                if current["status"] != "running" {
                    return Ok(());
                }
                if e.code == "service_revision_unavailable" {
                    current["status"] = json!("blocked");
                    current["pending"] = json!("service_revision_unavailable");
                } else if uncertain(&w, &current)? {
                    current["status"] = json!("blocked");
                    current["pending"] = json!("receipt_unknown");
                } else {
                    current["status"] = json!("failed");
                }
                let message = if e.code == "domain_service_rejected" {
                    e.message
                } else {
                    "服务步骤未完成，请检查输入及执行记录".to_owned()
                };
                let detail = json!({"code":e.code,"message":message,"step":r["step"]});
                current["error"] = detail.clone();
                if current["status"] == "failed"
                    && (calls::edges(&current).next().is_some()
                        || current["ticket"].is_object()
                        || current["workflows"]
                            .as_array()
                            .is_some_and(|v| !v.is_empty()))
                {
                    current["status"] = json!("running");
                    // Work it started is still running elsewhere: first try to
                    // resolve this inside, by running the step again later. Only
                    // a step that keeps failing stops that work, and the stop
                    // carries this concrete reason to whoever delegated it.
                    let attempts = current["step_errors"].as_u64().unwrap_or(0) + 1;
                    current["step_errors"] = json!(attempts);
                    if let Some(delay) = step_retry_delay(attempts) {
                        current["error"] = Value::Null;
                        current["last_step_error"] = detail.clone();
                        let until = now() + delay;
                        current["wake_at"] = json!(until);
                        tx.save(&mut current, "message", detail)?;
                        return tx.defer(id, until);
                    }
                    return calls::cancel(tx, &mut current, "host", &detail);
                }
                let event = if terminal(&current) {
                    "request.failed"
                } else {
                    "message"
                };
                tx.save(&mut current, event, detail)
            });
        }
    }
    Ok(())
}
/// How long to wait before running a failed step again, while work it started
/// is still running; `None` once it has failed often enough to stop that work.
fn step_retry_delay(attempts: u64) -> Option<u64> {
    (attempts < 6).then(|| 30_000 * (1 << (attempts - 1)))
}

#[cfg(test)]
mod step_retry_tests {
    use super::step_retry_delay;

    #[test]
    fn a_failing_step_is_retried_with_growing_pauses_before_its_work_is_stopped() {
        let delays: Vec<_> = (1..=6).map(step_retry_delay).collect();
        assert_eq!(
            delays,
            vec![
                Some(30_000),
                Some(60_000),
                Some(120_000),
                Some(240_000),
                Some(480_000),
                None
            ]
        );
    }
}

fn uncertain(w: &Workspace, r: &Value) -> Result<bool> {
    let Some(cmd) = r["intent"]["command_id"].as_str() else {
        return Ok(false);
    };
    let project = text(r, "project_id")?;
    let e = w.project_engine(Some(project))?;
    let key = hash(&(project, cmd));
    Ok(e.store
        .extension_state_get("devdesk.ocr.intent.v1", &key)?
        .is_some()
        && e.store
            .extension_state_get("devdesk.material.process.v1", &key)?
            .is_none())
}
pub(super) fn exposed(f: &Value) -> Value {
    let mut reference = f["reference"].clone();
    reference["file_id"] = f["file_id"].clone();
    reference
}
fn advance(
    app: &App,
    w: &Workspace,
    db: &mut Ledger,
    r: &Value,
    project: &str,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let id = text(r, "id")?;
    let input_files = r["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "input")
        .map(exposed)
        .collect::<Vec<_>>();
    let next = if let Some(saved) = r["intent"].get("step_result") {
        saved.clone()
    } else {
        let Some(ticket) = db.write(|tx| {
            let current = tx.load(id)?;
            if current["status"] != "running" || current["step"] != r["step"] {
                return Ok(None);
            }
            calls::active(tx, w, r)?;
            calls::ticket(w, r)
        })?
        else {
            return db.write(|tx| tx.defer(id, now() + 500));
        };
        let input = json!({"delegation":ticket,"request_id":id,"mode":r["interaction_mode"],"input":r["input"],"files":input_files,"state":r["state"],"receipt":r["receipt"]});
        let next = w.domain_packages()?.service_step(
            project,
            text(r, "digest")?,
            text(&r["contract"], "handler")?,
            input,
        )?;
        let mut next = next;
        if ticket["target_root"].is_string() {
            next["report_digest"] = ticket["report_digest"].clone();
            next["target_root"] = ticket["target_root"].clone()
        }
        next
    };
    let effect = &next["effect"];
    let kind = text(effect, "kind")?;
    let step = r["step"].as_u64().ok_or_else(invalid)?;
    require(step < 20000, "服务步骤超出限额")?;
    let cmd = command(r, kind)?;
    let ready = db.write(|tx| {
        let mut current = tx.load(id)?;
        if current["status"] != "running" || current["step"] != step {
            return Ok(false);
        }
        calls::active(tx, w, &current)?;
        let mut intent = json!({"command_id":cmd,"digest":hash(effect),"kind":kind});
        if current["ticket"].is_object() {
            // New file intents keep only their digest. A retry recomputes
            // the deterministic output under the same input and verifies it.
            // Preserve an old pending receipt if recovery predates this rule.
            if kind != "file" || current["intent"]["step_result"].is_object() {
                intent["step_result"] = next.clone();
            }
            if next["target_root"].is_string() {
                current["target_root"] = next["target_root"].clone();
                current["report_digest"] = next["report_digest"].clone();
            }
        }
        if !current["intent"].is_null() {
            require(current["intent"] == intent, "重放操作不一致")?;
            return Ok(true);
        }
        current["intent"] = intent;
        if next["progress"].is_object() {
            current["progress"] = next["progress"].clone()
        }
        let detail = current["progress"].clone();
        tx.save(&mut current, "progress", detail)?;
        Ok(true)
    })?;
    if !ready {
        return Ok(());
    }
    let mut output = None;
    let mut receipt = Value::Null;
    if kind == "material" {
        let mut args = effect.clone();
        let op = text(effect, "operation")?;
        if !r["contract"]["materials"]
            .as_array()
            .is_some_and(|ops| ops.contains(&effect["operation"]))
        {
            return Err(denied());
        }
        let refs = effect["materials"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|id| requests::find(r, id).map(|f| f["reference"].clone()))
            .collect::<Result<Vec<_>>>()?;
        args["materials"] = json!(refs);
        args["command_id"] = json!(cmd);
        let engine = w.project_engine(Some(project))?;
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        receipt = material_processor::interruptible(&engine, project, &args, id, stop)?;
        receipt["command_id"] = json!(cmd);
        if receipt["output"].is_object() {
            let f = requests::file(receipt["output"].clone(), "intermediate")?;
            receipt["output"] = exposed(&f);
            output = Some(f);
        }
        if op == "recognize" && receipt["usage"].is_object() {
            db.write(|tx| {
                let mut current = tx.load(id)?;
                let detail = json!({"operation":op,"command_id":cmd,"usage":receipt["usage"]});
                if !current["effects"].as_array().unwrap().contains(&detail) {
                    current["effects"]
                        .as_array_mut()
                        .unwrap()
                        .push(detail.clone());
                    tx.save(&mut current, "message", detail)?;
                }
                Ok(())
            })?;
        }
    } else if kind == "file" {
        let content = &effect["content"];
        let bytes = content
            .as_str()
            .map(str::as_bytes)
            .map(Vec::from)
            .unwrap_or_else(|| content.to_string().into_bytes());
        let reference = w.project_engine(Some(project))?.seal_scoped_material(
            project,
            text(effect, "name")?,
            "result",
            id,
            &bytes,
        )?;
        let f = requests::file(json!(reference), "intermediate")?;
        receipt = exposed(&f);
        output = Some(f)
    }
    db.write(|tx|{
        let mut current=tx.load(id)?;
        if current["status"]!="running" || current["step"]!=step{return Ok(())}
        calls::active(tx,w,&current)?;
        let r=&mut current;
        calls::project(tx,r)?;
        r["intent"]=Value::Null;
        r["state"]=next["state"].clone();
        r["wake_at"]=Value::Null;
        match kind{
            "call"|"observe"|"adopt"|"cancel_call"|"answer"|"forward"=>receipt=calls::execute(tx,w,r,effect)?,
            "workflow"=>receipt=workflow::execute(app,r,effect)?,
            "business"=>{
                receipt=workbench::execute(app,project,r,effect)?;
                if receipt["execution_id"].is_string() && !r["workflows"].as_array().unwrap().contains(&receipt["execution_id"]){
                    r["workflows"].as_array_mut().unwrap().push(receipt["execution_id"].clone());
                }
            }
            "material"|"file"|"continue"=>(),
            "wait"=>{
                r["wake_at"]=json!(now()+effect["seconds"].as_u64().unwrap_or(1).clamp(1,600)*1000);
                receipt=r["receipt"].clone();
            }
            "interaction"=>interaction(tx,r,effect)?,
            "complete"=>{
                require(calls::settled(tx,r,true)?,"尚有未结束或未采纳的必要调用")?;
                finish(tx,r,effect)?
            },
            "fail"=>return Err(err("domain_service_rejected",effect["message"].as_str().unwrap_or("领域服务拒绝请求"))),
            _=>return Err(invalid())
        }
        if matches!(kind,"business"|"workflow") && let Some(root)=receipt["execution_id"].as_str()
            && r["workflows"].as_array().is_some_and(|ids|ids.contains(&receipt["execution_id"])) {
            tx.put("workflow_owner",&hash(&(project,root)),&r["id"])?;
        }
        r["receipt"]=receipt;
        r["step"]=json!(step+1);
        let (event,detail)=if let Some(f)=output{
            let meta=requests::metadata(&f);
            if requests::find(r,&f["file_id"]).is_err(){r["files"].as_array_mut().unwrap().push(f)}
            ("file.available",meta)
        }else if r["status"]=="waiting_interaction"{
            ("interaction.required",json!({"interaction_id":r["interaction"]["interaction_id"],"role":r["interaction"]["role"]}))
        }else if r["status"]=="completed"{
            ("request.completed",json!({"files":effect["files"]}))
        }else{("progress",r["progress"].clone())};
        tx.save(r,event,detail)?;
        if let Some(until)=r["wake_at"].as_u64(){tx.defer(id,until)?}
        Ok(())
    })
}
// Existing unscoped projects must keep their publication sequence. A service
// can also be bound in multiple organizations with identical business keys.
fn publication_key(r: &Value, key: &str) -> String {
    match r["organization"].as_str() {
        Some(org) => hash(&(&r["scope"], org, key)),
        None => hash(&(&r["scope"], key)),
    }
}
fn publication(tx: &Tx<'_>, r: &Value, key: &str) -> Result<Value> {
    Ok(tx
        .get("latest", &publication_key(r, key))?
        .unwrap_or(Value::Null))
}
fn interaction(tx: &Tx<'_>, r: &mut Value, effect: &Value) -> Result<()> {
    require(
        r["interaction_mode"] == "interactive"
            && matches!(
                effect["role"].as_str(),
                Some(
                    "requester"
                        | "reviewer"
                        | "approver"
                        | "developer_authorizer"
                        | "release_approver"
                )
            )
            && effect["actions"].is_array()
            && effect["schema"].is_object(),
        "交互未授权",
    )?;
    if requests::signer(text(effect, "role")?) {
        let f = requests::find(r, &effect["data"]["file_id"])?;
        require(
            f["kind"] == "intermediate" && f["reference"]["sha256"] == effect["data"]["sha256"],
            "送审稿不一致",
        )?;
    }
    if let Some(key) = effect["publish_key"].as_str() {
        r["base"] = publication(tx, r, key)?;
        r["review"] = json!({"effect":effect,"state":r["state"]});
    }
    r["status"] = json!("waiting_interaction");
    let mut prompt = effect.clone();
    if let Some(ttl) = effect["ttl_seconds"].as_u64() {
        prompt["expires_at"] = json!(now() + ttl.clamp(1, 2592000) * 1000);
    }
    if let Some(quorum) = effect.get("quorum") {
        require(
            effect["role"] == "approver" && quorum.as_u64().is_some_and(|q| (1..=25).contains(&q)),
            "会签人数无效",
        )?;
    }
    prompt["interaction_id"] = json!(uid());
    prompt["revision"] = json!(r["revision"].as_u64().unwrap_or(0) + 1);
    r["interaction"] = prompt;
    Ok(())
}
fn finish(tx: &Tx<'_>, r: &mut Value, effect: &Value) -> Result<()> {
    if let Some(schema) = r["contract"].get("output_schema") {
        DomainPackages::validate_service(schema, &effect["result"])?
    }
    let ids = effect["files"].as_array().ok_or_else(invalid)?;
    for id in ids {
        require(
            requests::find(r, id)?["kind"] == "intermediate",
            "交付文件必须来自当前请求",
        )?
    }
    if let Some(key) = effect["publish_key"].as_str() {
        let decision = r["decisions"]
            .as_array()
            .and_then(|ds| ds.last())
            .ok_or_else(denied)?;
        require(
            decision["role"] == "approver"
                && decision["action"] == "approve"
                && ids.contains(&decision["file_id"])
                && r["review"]["effect"]["publish_key"] == key
                && (r["workflows"].as_array().unwrap().is_empty()
                    || r["signed"] == decision["interaction_id"]),
            "缺少有效的签署",
        )?;
        let latest = publication(tx, r, key)?;
        if latest != r["base"] {
            let review = r["review"].clone();
            r["state"] = review["state"].clone();
            interaction(tx, r, &review["effect"])?;
            r["interaction"]["conflict"] = json!(true);
            return Ok(());
        }
        let revision = latest["revision"].as_u64().unwrap_or_default() + 1;
        tx.put(
            "latest",
            &publication_key(r, key),
            &json!({"revision":revision,"request_id":r["id"],"files":ids,"decision":decision}),
        )?;
        r["publication_revision"] = json!(revision);
    }
    for f in r["files"].as_array_mut().unwrap() {
        if ids.contains(&f["file_id"]) {
            f["kind"] = json!("final")
        }
    }
    r["status"] = json!("completed");
    r["result"] = effect["result"].clone();
    if r["publication_revision"].is_number() {
        r["result"]["publication_revision"] = r["publication_revision"].clone()
    }
    Ok(())
}

#[cfg(test)]
mod backoff_tests {
    use super::retry_delay_ms;

    #[test]
    fn a_refused_request_waits_longer_than_a_contended_one() {
        assert_eq!(retry_delay_ms("storage_busy"), 1_000);
        assert_eq!(retry_delay_ms("revision_conflict"), 1_000);
        assert_eq!(retry_delay_ms("blocked"), 15_000);
        assert!(
            retry_delay_ms("blocked") > 300,
            "must outlast the 100 ms scheduler tick"
        );
    }
}
