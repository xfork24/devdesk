//! Durable one-effect-at-a-time scheduling. No client call drives a request.
use super::*;
use devdesk_adapters::domain_packages::worker::service_concurrency;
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
/// Waits for the next scheduler pass: the period, or a wake, including one sent while
/// the previous pass was still running.
async fn next_tick(wake: &tokio::sync::Notify, period: Duration) {
    tokio::select! {
        () = tokio::time::sleep(period) => {}
        () = wake.notified() => {}
    }
}

/// Frees this request's slot, and wakes the scheduler if the request is finished. A request
/// that is still running or waiting would be picked again at once, so it keeps to the tick.
fn release(app: &App, id: &str, freed: &AtomicBool) {
    let finished = app
        .workspace()
        .and_then(|w| Ledger::open(&w))
        .and_then(|db| db.read().status(id))
        .is_ok_and(|status| terminal_status(&status));
    // Before the wake: the scheduler may act on it before this thread returns.
    freed.store(true, Ordering::Release);
    if finished {
        app.service_wake.notify_one();
    }
}

/// One request being run.
struct Running {
    stop: Arc<AtomicBool>,
    freed: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl Running {
    /// A task that released its slot may not have returned yet; one that panicked
    /// returns without releasing it.
    fn occupied(&self) -> bool {
        !(self.freed.load(Ordering::Acquire) || self.task.is_finished())
    }
}

// Keep ledger I/O and potentially long Docker calls off the HTTP runtime.
// The runtime is created before --setup can select a dataset. Workers are
// lazy. The active profile bounds requests, with one separate webhook task.
fn service_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .thread_name("devdesk-service")
        .max_blocking_threads(devdesk_core::settings::HostTuning::MAX_SERVICE_SLOTS + 1)
        .build()
}

pub(crate) fn start_scheduler(app: Arc<App>) -> std::io::Result<std::thread::JoinHandle<()>> {
    let runtime = service_runtime()?;
    std::thread::Builder::new()
        .name("devdesk-service-scheduler".into())
        .spawn(move || runtime.block_on(schedule(app)))
}

async fn schedule(app: Arc<App>) {
    let mut active = HashMap::<String, Running>::new();
    let mut last_package = String::new();
    let mut hooks: Option<tokio::task::JoinHandle<()>> = None;
    let mut hooks_at = std::time::Instant::now();
    while !app.stopping.load(Ordering::Relaxed) {
        next_tick(
            &app.service_wake,
            Duration::from_millis(devdesk_adapters::host_tuning::active().service_tick_ms as u64),
        )
        .await;
        let Ok(w) = app.workspace() else { continue };
        if w.draining() {
            continue;
        }
        let slots = service_concurrency();
        active.retain(|_, running| running.occupied());
        // Webhook deliveries run once a second, one pass at a time, apart from requests.
        if hooks.as_ref().is_none_or(|h| h.is_finished())
            && hooks_at.elapsed() >= Duration::from_secs(1)
        {
            let Some(permit) = w.enter_writer() else {
                continue;
            };
            hooks_at = std::time::Instant::now();
            let a = app.clone();
            hooks = Some(tokio::task::spawn_blocking(move || {
                let _permit = permit;
                if let Err(e) = webhooks::run(&a) {
                    eprintln!("webhook delivery: {} {}", e.code, e.message);
                }
            }));
        }
        if !std::path::Path::new(&w.global.root())
            .join("domain-services.sqlite3")
            .exists()
        {
            continue;
        }
        let Ok(db) = Ledger::open(&w) else { continue };
        let tx = db.read();
        if !active.is_empty() {
            match tx.cancelling() {
                Ok(ids) => {
                    for id in ids {
                        if let Some(running) = active.get(&id) {
                            running.stop.store(true, Ordering::Release);
                        }
                    }
                }
                Err(error) => eprintln!("service cancellations: {} {}", error.code, error.message),
            }
        }
        if active.len() >= slots {
            continue;
        }
        let ready = match tx.runnable(slots, &last_package, |id| active.contains_key(id)) {
            Ok(ready) => ready,
            Err(error) => {
                eprintln!("service queue: {} {}", error.code, error.message);
                continue;
            }
        };
        for (digest, id) in ready.into_iter().take(slots - active.len()) {
            let Some(permit) = w.enter_writer() else {
                break;
            };
            last_package = digest;
            let stop = Arc::new(AtomicBool::new(false));
            let freed = Arc::new(AtomicBool::new(false));
            let (a, s, f, key) = (app.clone(), stop.clone(), freed.clone(), id.clone());
            let task = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                if let Err(e) = run(&a, &key, s) {
                    eprintln!("service scheduler: {} {key}: {}", e.code, e.message);
                    note_fault(&a, &key, &e);
                    retry_later(&a, &key, &e.code);
                }
                release(&a, &key, &f);
            });
            active.insert(id, Running { stop, freed, task });
        }
    }
    for (_, running) in active {
        let _ = running.task.await;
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
        "storage_busy" | "revision_conflict" | material_processor::ocr_policy::BUSY => 1_000,
        _ => 15_000,
    }
}

/// A lock the platform waited for in vain is its own fault, and only the Host log would know.
fn note_fault(app: &App, id: &str, error: &Error) {
    if !matches!(error.code.as_str(), "storage_busy" | "storage") {
        return;
    }
    let noted = (|| {
        let w = app.workspace()?;
        let request = Ledger::open(&w)?.read().load(id)?;
        w.project_engine(Some(text(&request, "project_id")?))?
            .note_platform_fault("service scheduler", error)
    })();
    if let Err(e) = noted {
        eprintln!("service scheduler: cannot note a fault of {id}: {}", e.code);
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

/// Refused for lack of room before anything was sent: the step waits and runs again.
fn contended(code: &str) -> bool {
    matches!(
        code,
        "storage_busy" | "domain_busy" | material_processor::ocr_policy::BUSY
    )
}

/// Something outside the platform did not answer: an OCR engine, a document tool, Docker.
/// Neither the input nor the service is at fault, and nothing was changed.
fn external_failure(error: &Error) -> bool {
    matches!(
        error.code.as_str(),
        material_processor::DEPENDENCY_UNAVAILABLE
            | "domain_worker_unavailable"
            | devdesk_adapters::docker::DAEMON_UNAVAILABLE
    )
}

/// What a request keeps about the step that stopped it.
/// `trial`: a disposable trial Host tells the developer the cause it hides from callers.
fn step_failure(error: &Error, step: &Value, trial: bool) -> Value {
    let public = public_step_error(error);
    let message = if trial && public != error.message && !external_failure(error) {
        format!("{public}：{}", error.message)
    } else {
        public
    };
    let mut detail = json!({"code":error.code,"message":message,"step":step});
    if external_failure(error) {
        detail["kind"] = json!("technical");
        detail["retryable"] = json!(true);
    }
    detail
}

/// The fields and types of the receipt a refusing handler was given, without a
/// single value. A developer whose own tests used an invented receipt sees here
/// what the platform really returns.
fn receipt_outline(receipt: &Value, depth: usize) -> Value {
    match receipt {
        Value::Object(_) | Value::Array(_) if depth == 0 => json!("…"),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| (key.clone(), receipt_outline(value, depth - 1)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Value::Array(items) => match items.first() {
            Some(first) if items.iter().all(Value::is_number) => {
                json!(vec![receipt_outline(first, 0); items.len().min(4)])
            }
            Some(first) => json!([receipt_outline(first, depth - 1)]),
            None => json!([]),
        },
        Value::String(_) => json!("text"),
        Value::Number(_) => json!("number"),
        Value::Bool(_) => json!("boolean"),
        Value::Null => Value::Null,
    }
}

/// The service itself said no, or cannot say yes: running the step again changes nothing.
/// Every other error is the platform's or its environment's.
fn refused(error: &Error) -> bool {
    matches!(
        error.code.as_str(),
        "domain_service_rejected" | PROTOCOL_CODE
    ) || (error.code == "domain_handler_rejected"
        && error.context.iter().any(|item| {
            item.operation == "domain handler"
                && item.details["handler_code"]
                    .as_str()
                    .is_some_and(|code| !code.is_empty() && code != "handler_failed")
        }))
}

fn public_step_error(error: &Error) -> String {
    if refused(error) || error.code == material_processor::DEPENDENCY_UNAVAILABLE {
        return error.message.clone();
    }
    if external_failure(error) {
        return "服务的运行环境不可用，本步骤未产生结果。请启动 Docker 后重新提交".to_owned();
    }
    "服务步骤未完成，请检查输入及执行记录".to_owned()
}

#[test]
fn expose_explicit_handler_refusals_but_not_runtime_errors() {
    let refusal = |code: &str| {
        err("domain_handler_rejected", "请求被拒绝")
            .with_context("domain handler", json!({"handler_code":code}))
    };
    assert_eq!(public_step_error(&refusal("invalid_batch")), "请求被拒绝");
    assert_ne!(public_step_error(&refusal("handler_failed")), "请求被拒绝");
    let internal = err("domain_worker_failed", "internal detail");
    assert!(!public_step_error(&internal).contains("internal detail"));
}

#[test]
fn a_refused_receipt_is_told_by_its_fields_and_never_by_its_values() {
    let receipt = json!({"size":[1200,1600],"format":"png","materials":[
        {"regions":[{"key":"k","text":"SECRET","confidence":null}]},{"regions":[]}]});
    let outline = receipt_outline(&receipt, 5);
    assert_eq!(
        outline,
        json!({"size":["number","number"],"format":"text","materials":[
            {"regions":[{"key":"text","text":"text","confidence":null}]}]})
    );
    assert!(!outline.to_string().contains("SECRET"));
    assert_eq!(receipt_outline(&receipt, 1)["materials"], json!("…"));
}

#[test]
fn an_external_dependency_that_is_down_is_a_technical_failure_with_its_recovery() {
    let down = err(
        material_processor::DEPENDENCY_UNAVAILABLE,
        "识别引擎没有返回结果：连接被拒绝。请启动后重试",
    );
    let detail = step_failure(&down, &json!(3), false);
    assert_eq!(detail["code"], "dependency_unavailable");
    assert_eq!(
        (&detail["kind"], &detail["retryable"]),
        (&json!("technical"), &json!(true))
    );
    assert!(detail["message"].as_str().unwrap().contains("连接被拒绝"));
    let worker = step_failure(
        &err("domain_worker_unavailable", "socket /private/x"),
        &json!(0),
        true,
    );
    assert_eq!(worker["kind"], "technical");
    assert!(!worker["message"].as_str().unwrap().contains("/private/x"));
    let refused = err("domain_service_rejected", "日期无效");
    assert!(
        step_failure(&refused, &json!(1), false)
            .get("kind")
            .is_none()
    );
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
        if !terminal(&r) && r["status"] != "cancelling" && deadline::expired(&db.read(), &r)? {
            return db.write(|tx| {
                let mut r = tx.load(id)?;
                if terminal(&r) || r["status"] == "cancelling" || !deadline::expired(tx, &r)? {
                    return Ok(());
                }
                r["error"] = json!({"code":"deadline_exceeded","message":"请求期限已到"});
                calls::cancel(tx, &mut r, "host", &json!("deadline_exceeded"))
            });
        }
        if r["status"] == "waiting_interaction" {
            // Reading the workflow takes seconds: compare before taking the lock, and close
            // only the interaction that was compared.
            let asked = &r["interaction"];
            let outdated = (r["route"].is_null() && asked["data"]["binding"].is_string())
                .then(|| workflow::validate_response(&w, &r, asked).err())
                .flatten()
                .is_some_and(|e| e.code == "interaction_closed")
                .then(|| asked["interaction_id"].clone());
            return db.write(|tx|{
                let mut r=tx.load(id)?;
                if r["status"]=="waiting_interaction" && r["route"].is_object(){return routing::refresh(tx,&mut r)}
                if r["status"]=="waiting_interaction" && r["interaction"]["data"]["binding"].is_string() {
                    if outdated.as_ref()==Some(&r["interaction"]["interaction_id"]){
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
        if r["status"] != "running" {
            break;
        }
        if r["wake_at"].as_u64().is_some_and(|v| v > now()) {
            if !watching::changed(&w, &r)? {
                if r["watch"].is_string() {
                    db.write(|tx| tx.defer(id, watching::next_look(&r)))?;
                }
                break;
            }
            r["wake_at"] = Value::Null;
        }
        let attempt = advance(app, &w, &mut db, &r, &project, stop.clone());
        if attempt.is_ok() && (r["step_errors"].is_u64() || r["pending"] == "binding_stale") {
            // The step went through again: the earlier errors are resolved.
            db.write(|tx| {
                let mut current = tx.load(id)?;
                if let Some(object) = current.as_object_mut() {
                    object.remove("step_errors");
                    object.remove("last_step_error");
                }
                if current["pending"] == "binding_stale" {
                    current["pending"] = Value::Null;
                }
                tx.save(&mut current, "message", json!({"step_errors":"resolved"}))
            })?;
        }
        if let Err(e) = attempt {
            if contended(&e.code) {
                // Leave the persisted effect intact but avoid a retry on every tick.
                return db.write(|tx| tx.defer(id, now() + retry_delay_ms(&e.code)));
            }
            eprintln!("service {id} step {}: {} {}", r["step"], e.code, e.message);
            calls::report_handover(&w, &r, &e);
            return db.write(|tx| {
                let mut current = tx.load(id)?;
                if current["status"] != "running" {
                    return Ok(());
                }
                if e.code == registry::BINDING_STALE {
                    // Waiting for re-authorization is not a failing step: it
                    // never counts towards stopping the work it started.
                    let until = now() + 30_000;
                    current["pending"] = json!("binding_stale");
                    current["wake_at"] = json!(until);
                    tx.save(
                        &mut current,
                        "message",
                        json!({"pending":"binding_stale","message":e.message}),
                    )?;
                    return tx.defer(id, until);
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
                // Only the disposable trial Host tells it, as with trial_materials.
                let trial = std::env::var_os("DEVDESK_ISOLATED_TRIAL").is_some();
                let mut detail = step_failure(&e, &r["step"], trial);
                if trial && r["receipt"].is_object() && e.code == "domain_handler_rejected" {
                    detail["receipt_outline"] = receipt_outline(&r["receipt"], 6);
                }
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
                    // a step the service keeps refusing stops that work, and the
                    // stop carries this concrete reason to whoever delegated it.
                    // What the platform gets wrong costs time, never the work.
                    let attempts = current["step_errors"].as_u64().unwrap_or(0) + 1;
                    current["step_errors"] = json!(attempts);
                    if let Some(delay) = step_retry_delay(attempts, refused(&e)) {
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
/// How long to wait before running a failed step again, while work it started is still
/// running. `None` once the service has refused it often enough to stop that work.
fn step_retry_delay(attempts: u64, refused: bool) -> Option<u64> {
    (!refused || attempts < 6).then(|| 30_000 * (1 << (attempts - 1).min(4)))
}

#[cfg(test)]
mod step_retry_tests {
    use super::*;

    #[test]
    fn a_refused_step_is_retried_with_growing_pauses_before_its_work_is_stopped() {
        let delays: Vec<_> = (1..=6).map(|n| step_retry_delay(n, true)).collect();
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

    #[test]
    fn a_platform_error_never_cancels_the_request() {
        let handler = |code: &str| {
            err("domain_handler_rejected", "请求被拒绝")
                .with_context("domain handler", json!({"handler_code":code}))
        };
        for error in [
            err("storage", "disk"),
            err("domain_worker_failed", "worker"),
            err("blocked", "平台规则有误"),
            handler("handler_failed"),
        ] {
            assert!(!refused(&error), "{error:?}");
        }
        for error in [
            err("domain_service_rejected", "日期无效"),
            protocol("缺少 effect".into()),
            handler("invalid_batch"),
        ] {
            assert!(refused(&error), "{error:?}");
        }
        assert_eq!(step_retry_delay(6, false), Some(480_000));
        assert_eq!(step_retry_delay(500, false), Some(480_000));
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
/// A handler broke the step protocol. The message names what it must return
/// instead, so it is shown to the caller (unlike internal errors).
const PROTOCOL_CODE: &str = "domain_service_protocol";
pub(super) fn protocol(message: String) -> Error {
    err(PROTOCOL_CODE, message)
}
/// A rule only the handler can keep: breaking it is its refusal, never a platform fault.
pub(super) fn allowed(kept: bool, message: &str) -> Result<()> {
    if kept {
        Ok(())
    } else {
        Err(protocol(message.to_owned()))
    }
}

/// The bytes of a `file` effect. A worker has no file system: binary output
/// (a spreadsheet, an image) arrives as `content_base64`, text as `content`.
fn file_bytes(effect: &Value) -> Result<Vec<u8>> {
    if let Some(encoded) = effect["content_base64"].as_str() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        return STANDARD
            .decode(encoded)
            .map_err(|_| protocol("file 效果的 content_base64 不是合法的 base64".into()));
    }
    let content = &effect["content"];
    Ok(content
        .as_str()
        .map(str::as_bytes)
        .map(Vec::from)
        .unwrap_or_else(|| content.to_string().into_bytes()))
}

pub(super) fn exposed(f: &Value) -> Value {
    let mut reference = f["reference"].clone();
    reference["file_id"] = f["file_id"].clone();
    reference
}
/// The signed contract, not the handler, says which engines read: those it lists
/// in `ocr`, or the Host's default. Only a contract that grants `ocr_options` and
/// lists no engines leaves the choice of an authorized profile to the handler.
fn choose_engines(contract: &Value, args: &mut Value) -> Result<()> {
    if let Some(selector) = args.get("ocr") {
        let delegated = contract["ocr"].is_null()
            && contract["materials"]
                .as_array()
                .is_some_and(|granted| granted.iter().any(|op| op == "ocr_options"));
        return require(
            delegated && selector.get("engines").is_none(),
            "识别引擎由服务契约的 ocr 决定，处理器不能另选",
        );
    }
    args["ocr"] = json!({"engines": devdesk_adapters::local_ocr::chosen_engines(contract)});
    Ok(())
}

// Only the disposable trial Host requests this projection. Do not expose
// OCR text, credentials, prompts or billable effects on the service API.
fn trial_material(effect: &Value, receipt: &Value) -> Option<Value> {
    match effect["operation"].as_str()? {
        "recognize" => {
            let mut engines = Vec::new();
            for page in receipt["materials"].as_array()? {
                for region in page["regions"].as_array().into_iter().flatten() {
                    let Some(chosen) = region["candidates"].as_array().and_then(|items| {
                        items.iter().find(|c| {
                            c["request_id"].is_string() && c["request_id"] == region["request_id"]
                        })
                    }) else {
                        continue;
                    };
                    let mut source = json!({"engine":chosen["engine"],"model":chosen["model"],"revision":chosen["revision"]});
                    if chosen["extension"].is_string() {
                        source["extension"] = chosen["extension"].clone();
                    }
                    if !engines.contains(&source) {
                        engines.push(source);
                    }
                }
            }
            Some(
                json!({"operation":"recognize","command_id":receipt["command_id"],"engines":engines}),
            )
        }
        "sheet_write" => {
            let mut headers = Vec::new();
            for sheet in effect["document"]["sheets"].as_array()? {
                for area in sheet["ranges"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(std::slice::from_ref(sheet))
                {
                    if let Some(columns) = area["columns"].as_array() {
                        headers.push(json!({"sheet":sheet["name"],"start":area["start"].as_str().unwrap_or("A1"),
                            "width":columns.len(),"sha256":hash(columns)}));
                    }
                }
            }
            if headers.is_empty() {
                return None;
            }
            Some(
                json!({"operation":"sheet_write","sha256":receipt["output"]["sha256"],"headers":headers}),
            )
        }
        _ => None,
    }
}

#[cfg(test)]
#[test]
fn the_contract_chooses_the_ocr_engines_and_the_handler_cannot() {
    let chosen = |contract: Value, mut args: Value| {
        choose_engines(&contract, &mut args).map(|()| args["ocr"].take())
    };
    let glm = json!({"engines":["ocr.local/1"]});
    assert_eq!(chosen(json!({}), json!({})).unwrap(), glm);
    let picked = json!({"ocr":["ocr.lighton/1","apple_vision"]});
    assert_eq!(
        chosen(picked.clone(), json!({})).unwrap(),
        json!({"engines":["ocr.lighton/1","apple_vision"]})
    );
    let profile = json!({"ocr":{"profile":"p","policy_revision":"r"}});
    let delegated = json!({"materials":["recognize","ocr_options"]});
    assert_eq!(
        chosen(delegated.clone(), profile.clone()).unwrap(),
        profile["ocr"]
    );
    // Without that grant the default is as binding as a written choice.
    assert!(chosen(json!({"materials":["recognize"]}), profile.clone()).is_err());
    assert!(chosen(picked, profile).is_err());
    assert!(chosen(delegated, json!({"ocr":{"engines":["tesseract"]}})).is_err());
}

#[cfg(test)]
#[test]
fn trial_material_uses_selected_engine_and_header_digest_only() {
    let fact = trial_material(&json!({"operation":"recognize"}), &json!({"command_id":"op","materials":[{"regions":[
        {"request_id":"y","candidates":[{"model":"unused","request_id":"x"},{"request_id":"y","model":"actual","text":"private"}]}
    ]}]})).unwrap();
    assert_eq!(fact["engines"][0]["model"], "actual");
    assert!(!fact.to_string().contains("private"));
    let sheet=trial_material(&json!({"operation":"sheet_write","document":{"sheets":[{"name":"sheet","columns":["private"]}]}}),&json!({"output":{"sha256":"file"}})).unwrap();
    assert_eq!(sheet["headers"][0]["sha256"], hash(&json!(["private"])));
    assert!(!sheet.to_string().contains("private"));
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
        // The ticket is read from the store of the project that delegated, which may be busy
        // for seconds. Recording the step below checks the request again under the lock.
        let waiting = {
            let tx = db.read();
            let current = tx.load(id)?;
            let running = current["status"] == "running" && current["step"] == r["step"];
            if running {
                calls::active(&tx, w, r)?;
            }
            running
        };
        let ticket = if waiting { calls::ticket(w, r)? } else { None };
        let Some(ticket) = ticket else {
            return db.write(|tx| tx.defer(id, now() + 500));
        };
        let mut input = json!({"delegation":ticket,"request_id":id,"mode":r["interaction_mode"],"input":r["input"],"files":input_files,"state":r["state"],"receipt":r["receipt"]});
        if let Some(context) = r.get("worker_context") {
            input["requester_id"] = context["requester_id"].clone();
            input["created_at"] = context["created_at"].clone();
        }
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
    // Fuel against a handler that loops. Waiting is not looping: someone may
    // take a month to answer.
    let idle = r["idle_steps"].as_u64().unwrap_or(0);
    require(step.saturating_sub(idle) < 20000, "服务步骤超出限额")?;
    let cmd = command(r, kind)?;
    let ready = db.write(|tx| {
        let mut current = tx.load(id)?;
        if current["status"] != "running" || current["step"] != step {
            return Ok(None);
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
            return Ok(Some(current));
        }
        current["intent"] = intent;
        if next["progress"].is_object() {
            current["progress"] = next["progress"].clone()
        }
        let detail = current["progress"].clone();
        tx.save(&mut current, "progress", detail)?;
        Ok(Some(current))
    })?;
    let Some(mut started) = ready else {
        return Ok(());
    };
    let mut output = None;
    let mut receipt = Value::Null;
    let mut business = None;
    let mut watch = None;
    let mut changed = serde_json::Map::new();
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
        if op == "recognize" {
            choose_engines(&r["contract"], &mut args)?;
        }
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
    } else if kind == "business" {
        // A business effect writes the project store. Run it between the intent
        // and the receipt, outside the service ledger's write lock, which other
        // requests and webhook delivery share. Its command id makes a replay
        // after a crash return the same result.
        business = Some(workbench::execute(app, project, r, effect)?);
    } else if kind == "workflow" {
        // The same for the request's own workflow, which takes seconds to read.
        settle(&mut started, &next);
        let before = started.clone();
        receipt = workflow::execute(app, &mut started, effect)?;
        changed = differences(&before, started);
    } else if kind == "wait" && effect["until"] == "workflow" {
        // What changes after this look differs from it, so the next look sees it.
        watch = Some(watching::state(w, &started)?);
    } else if kind == "file" {
        let bytes = file_bytes(effect)?;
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
    let record = |tx: &Tx<'_>| {
        let mut current = tx.load(id)?;
        if current["step"] != step {
            return Ok(());
        }
        if current["status"] != "running" {
            return keep_started(tx, &mut current, project, &changed, &receipt);
        }
        // The workflow has already changed under the authority checked before. A caller that
        // stopped since then ends the next step, not the record of this one.
        if kind != "workflow" {
            calls::active(tx, w, &current)?;
        }
        let r = &mut current;
        let mut receipt = receipt.clone();
        calls::project(tx, r)?;
        settle(r, &next);
        match kind {
            "call" | "observe" | "adopt" | "cancel_call" | "answer" | "forward" => {
                receipt = calls::execute(tx, w, r, effect)?
            }
            "workflow" => merge(r, &changed),
            "business" => {
                receipt = business.clone().ok_or_else(invalid)?;
                // Persist only confirmed state writes, including keys the handler
                // later drops from its continuation state.
                if let (Some(name), Some(key)) =
                    (effect["operation"].as_str(), receipt["key"].as_str())
                    && receipt["revision"].is_u64()
                    && r["contract"]["operations"][name]["effect"] == "state_put"
                {
                    r["state_writes"][name][key] = receipt["revision"].clone();
                }
                if receipt["execution_id"].is_string()
                    && !r["workflows"]
                        .as_array()
                        .unwrap()
                        .contains(&receipt["execution_id"])
                {
                    r["workflows"]
                        .as_array_mut()
                        .unwrap()
                        .push(receipt["execution_id"].clone());
                }
            }
            "material" | "file" | "continue" => (),
            "wait" => {
                r["person_wait"] = json!(effect["person"] == true);
                // The wait and the look it ends with.
                r["idle_steps"] = json!(r["idle_steps"].as_u64().unwrap_or(0) + 2);
                if let Some(seen) = &watch {
                    r["watch"] = json!(seen)
                }
                r["wake_at"] =
                    json!(now() + effect["seconds"].as_u64().unwrap_or(1).clamp(1, 600) * 1000);
                receipt = r["receipt"].clone();
            }
            "interaction" => interaction(tx, r, effect)?,
            "complete" => {
                require(calls::settled(tx, r, true)?, "尚有未结束或未采纳的必要调用")?;
                finish(tx, r, effect)?
            }
            "fail" => {
                return Err(err(
                    "domain_service_rejected",
                    effect["message"].as_str().unwrap_or("领域服务拒绝请求"),
                ));
            }
            _ => return Err(invalid()),
        }
        if matches!(kind, "business" | "workflow") {
            own(tx, r, project, &receipt)?;
        }
        if kind == "material"
            && std::env::var_os("DEVDESK_ISOLATED_TRIAL").is_some()
            && let Some(fact) = trial_material(effect, &receipt)
        {
            if r["trial_materials"].is_null() {
                r["trial_materials"] = json!([]);
            }
            r["trial_materials"].as_array_mut().unwrap().push(fact);
        }
        r["receipt"] = receipt;
        r["step"] = json!(step + 1);
        let (event, detail) = if let Some(f) = output.clone() {
            let meta = requests::metadata(&f);
            if requests::find(r, &f["file_id"]).is_err() {
                r["files"].as_array_mut().unwrap().push(f)
            }
            ("file.available", meta)
        } else if r["status"] == "waiting_interaction" {
            (
                "interaction.required",
                json!({"interaction_id":r["interaction"]["interaction_id"],"role":r["interaction"]["role"]}),
            )
        } else if r["status"] == "completed" {
            ("request.completed", json!({"files":effect["files"]}))
        } else {
            ("progress", r["progress"].clone())
        };
        tx.save(r, event, detail)?;
        if let Some(until) = r["wake_at"].as_u64() {
            tx.defer(
                id,
                if r["watch"].is_string() {
                    watching::next_look(r)
                } else {
                    until
                },
            )?
        }
        Ok(())
    };
    loop {
        match db.write(record) {
            // Decided once, a workflow refuses the same decision again. Its receipt has to be
            // recorded, not the step repeated.
            Err(e)
                if kind == "workflow"
                    && e.code == "storage_busy"
                    && !app.stopping.load(Ordering::Relaxed) => {}
            recorded => return recorded,
        }
    }
}

/// Takes the answer of the handler: its state, and no trace of the last wait.
fn settle(r: &mut Value, next: &Value) {
    r["state"] = next["state"].clone();
    for key in ["intent", "wake_at", "person_wait", "watch"] {
        r[key] = Value::Null;
    }
}

/// The fields a workflow effect changed on its own copy of the request.
fn differences(before: &Value, after: Value) -> serde_json::Map<String, Value> {
    let Value::Object(after) = after else {
        return Default::default();
    };
    after
        .into_iter()
        .filter(|(key, value)| before.get(key) != Some(value))
        .collect()
}

fn merge(r: &mut Value, changed: &serde_json::Map<String, Value>) {
    for (key, value) in changed {
        r[key] = value.clone();
    }
}

/// Names the request that owns the workflow it started.
fn own(tx: &Tx<'_>, r: &Value, project: &str, receipt: &Value) -> Result<()> {
    if let Some(root) = receipt["execution_id"].as_str()
        && r["workflows"]
            .as_array()
            .is_some_and(|ids| ids.contains(&receipt["execution_id"]))
    {
        tx.put("workflow_owner", &hash(&(project, root)), &r["id"])?;
    }
    Ok(())
}

/// The request was cancelled while its effect ran. What the effect started belongs to it all
/// the same: stopping the request stops the workflows it lists.
fn keep_started(
    tx: &Tx<'_>,
    r: &mut Value,
    project: &str,
    changed: &serde_json::Map<String, Value>,
    receipt: &Value,
) -> Result<()> {
    if r["status"] != "cancelling" || changed.is_empty() {
        return Ok(());
    }
    merge(r, changed);
    own(tx, r, project, receipt)?;
    tx.save(r, "message", json!({"recorded":"workflow"}))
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
/// The question of a handler, completed from the contract. A handler that leaves out the
/// answer's schema means the one its service declared for that role.
fn question(contract: &Value, mode: &Value, effect: &Value) -> Result<Value> {
    const ROLES: [&str; 5] = [
        "requester",
        "reviewer",
        "approver",
        "developer_authorizer",
        "release_approver",
    ];
    if mode != "interactive" {
        return Err(protocol(
            "本次请求的 mode 是 none，处理器不能返回 interaction 效果".into(),
        ));
    }
    let Some(role) = effect["role"].as_str().filter(|role| ROLES.contains(role)) else {
        return Err(protocol(format!(
            "interaction 效果的 role 只能是 {}，收到 {}",
            ROLES.join("、"),
            effect["role"]
        )));
    };
    if !effect["actions"].is_array() {
        return Err(protocol("interaction 效果必须带 actions 数组".into()));
    }
    let mut effect = effect.clone();
    if effect["schema"].is_null() {
        let declared = contract["interactions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["role"] == role && item["answer_schema"].is_object());
        effect["schema"] = declared.map_or(Value::Null, |item| item["answer_schema"].clone());
    }
    if !effect["schema"].is_object() {
        return Err(protocol(format!(
            "interaction 效果必须带 schema（答复的 JSON Schema 对象）。契约的 interactions 没有为角色 {role} 声明 answer_schema，无法代为补上"
        )));
    }
    Ok(effect)
}

pub(super) fn interaction(tx: &Tx<'_>, r: &mut Value, effect: &Value) -> Result<()> {
    let effect = &question(&r["contract"], &r["interaction_mode"], effect)?;
    if requests::signer(text(effect, "role")?) {
        let f = requests::find(r, &effect["data"]["file_id"])?;
        require(
            f["kind"] == "intermediate" && f["reference"]["sha256"] == effect["data"]["sha256"],
            "送审稿不一致",
        )?;
    }
    page_data::check_prompt(&r["contract"], &effect["data"])?;
    if let Some(key) = effect["publish_key"].as_str() {
        r["base"] = publication(tx, r, key)?;
        r["review"] = json!({"effect":effect,"state":r["state"]});
    }
    r["status"] = json!("waiting_interaction");
    let mut prompt = effect.clone();
    // A signature waits as long as the person needs.
    if let Some(ttl) = effect["ttl_seconds"].as_u64()
        && !requests::signer(text(effect, "role")?)
    {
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
pub(super) fn finish(tx: &Tx<'_>, r: &mut Value, effect: &Value) -> Result<()> {
    page_data::check_result(&r["contract"], &effect["result"])?;
    let ids = effect["files"]
        .as_array()
        .ok_or_else(|| protocol("complete 效果必须带 files 数组（没有交付文件时写 []）".into()))?;
    for id in ids {
        let produced = r["files"].as_array().is_some_and(|files| {
            files
                .iter()
                .any(|f| f["file_id"] == *id && f["kind"] == "intermediate")
        });
        if !produced {
            let got: String = id.to_string().chars().take(120).collect();
            return Err(protocol(format!(
                "complete.files 只能列本请求生成的 file_id。材料操作直接用 receipt.output.file_id。自产文件先返回 \
                 {{kind:\"file\",name,content_base64}}（文本可用 content），\
                 下一步从 receipt.file_id 取得 id 再 complete；收到 {got}"
            )));
        }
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
#[path = "effect_tests.rs"]
mod effect_tests;

#[cfg(test)]
mod backoff_tests {
    use super::{contended, material_processor::ocr_policy, retry_delay_ms};
    use serde_json::json;

    /// More requests run at once than a project's OCR limit allows. The one refused a
    /// place has sent nothing, so it waits its turn.
    #[test]
    fn a_refused_ocr_place_is_waited_for_not_failed() {
        let context = json!({"concurrency":1});
        let _held = ocr_policy::acquire("ocr-place", &context).unwrap();
        let refused = ocr_policy::acquire("ocr-place", &context).err().unwrap();
        assert!(contended(&refused.code), "{}", refused.code);
        assert_eq!(retry_delay_ms(&refused.code), 1_000);
    }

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

#[cfg(test)]
mod file_protocol_tests {
    use super::*;

    #[test]
    fn a_question_without_its_schema_takes_the_declared_one_or_says_what_is_missing() {
        let answer = json!({"type":"object","required":["values"]});
        let contract = json!({"interactions":[{"role":"requester","answer_schema":answer}]});
        let live = json!("interactive");
        let ask = |role: &str| json!({"kind":"interaction","role":role,"actions":["confirm"]});
        let asked = question(&contract, &live, &ask("requester")).unwrap();
        assert_eq!(asked["schema"], answer);
        let own = json!({"type":"object"});
        let mut stated = ask("requester");
        stated["schema"] = own.clone();
        assert_eq!(question(&contract, &live, &stated).unwrap()["schema"], own);
        let mut silent = ask("requester");
        silent["actions"] = Value::Null;
        for (mode, effect, named) in [
            (&live, ask("reviewer"), "schema"),
            (&live, ask("somebody"), "role"),
            (&live, silent, "actions"),
            (&json!("none"), ask("requester"), "mode"),
        ] {
            let refused = question(&contract, mode, &effect).unwrap_err();
            assert_eq!(refused.code, PROTOCOL_CODE);
            assert!(refused.message.contains(named), "{}", refused.message);
        }
    }

    #[test]
    fn a_trial_tells_the_cause_a_caller_is_not_told() {
        let hidden = err("blocked", "重放操作不一致");
        let told = |trial| step_failure(&hidden, &json!(1), trial)["message"].to_string();
        assert!(told(true).contains("重放操作不一致"));
        assert!(!told(false).contains("重放操作不一致"));
    }

    #[test]
    fn a_file_effect_carries_binary_as_base64_and_text_as_content() -> Result<()> {
        let xlsx = [0x50u8, 0x4b, 0x03, 0x04, 0xff, 0x00];
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let effect = json!({"kind":"file","name":"r.xlsx","content_base64":STANDARD.encode(xlsx)});
        assert_eq!(file_bytes(&effect)?, xlsx);
        assert_eq!(
            file_bytes(&json!({"kind":"file","content":"箱"}))?,
            "箱".as_bytes()
        );
        let bad = file_bytes(&json!({"kind":"file","content_base64":"not base64!"})).unwrap_err();
        assert_eq!(bad.code, PROTOCOL_CODE);
        Ok(())
    }

    #[test]
    fn complete_names_only_files_its_own_steps_produced() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut db = Ledger::open(&w)?;
        let r = json!({"id":"r","files":[{"file_id":"f1","kind":"intermediate"}],
            "decisions":[],"workflows":[]});
        // Round 7: the handler put the file itself into `complete.files`.
        let inline = json!({"kind":"complete","result":{},
            "files":[{"name":"report.xlsx","content":"UEsDBA=="}]});
        let refused = db
            .write(|tx| finish(tx, &mut r.clone(), &inline))
            .unwrap_err();
        assert_eq!(refused.code, PROTOCOL_CODE);
        assert!(
            refused.message.contains("receipt.file_id"),
            "{}",
            refused.message
        );
        let mut done = r.clone();
        db.write(|tx| {
            finish(
                tx,
                &mut done,
                &json!({"kind":"complete","result":{},"files":["f1"]}),
            )
        })?;
        assert_eq!(done["files"][0]["kind"], "final");
        assert_eq!(done["status"], "completed");
        Ok(())
    }
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn a_wake_sent_before_the_wait_is_not_lost() {
    let wake = tokio::sync::Notify::new();
    wake.notify_one();
    let began = tokio::time::Instant::now();
    next_tick(&wake, Duration::from_secs(60)).await;
    assert_eq!(began.elapsed(), Duration::ZERO);
}

#[cfg(test)]
#[test]
fn only_a_finished_request_wakes_the_scheduler() -> Result<()> {
    use futures_util::FutureExt;
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    let cases = [
        ("running", false),
        ("waiting_interaction", false),
        ("completed", true),
        ("failed", true),
        ("cancelled", true),
    ];
    for (status, _) in cases {
        let mut r = json!({"id":status,"source":"web","scope":"svc","organization":null,
            "status":status,"revision":0,"subject":"user","owner":"o","decisions":[],
            "files":[],"calls":[],"workflows":[]});
        db.write(|tx| tx.save(&mut r, "request.started", json!({})))?;
    }
    let app = super::rest_tests::app(w, "127.0.0.1:4321".parse().unwrap());
    for (status, wakes) in cases {
        let freed = AtomicBool::new(false);
        release(&app, status, &freed);
        let woken = app.service_wake.notified().now_or_never().is_some();
        assert_eq!(woken, wakes, "{status}");
        assert!(freed.load(Ordering::Acquire), "{status}");
    }
    Ok(())
}

/// The wake is sent from inside the task, so the slot cannot wait for the task to return:
/// the scheduler would still count it as taken and spend the wake.
#[cfg(test)]
#[tokio::test]
async fn a_released_slot_is_free_before_its_task_returns() {
    let freed = Arc::new(AtomicBool::new(false));
    let running = Running {
        stop: Arc::default(),
        freed: freed.clone(),
        task: tokio::spawn(std::future::pending()),
    };
    assert!(running.occupied());
    freed.store(true, Ordering::Release);
    assert!(!running.task.is_finished() && !running.occupied());
    running.task.abort();
}

#[cfg(test)]
#[test]
fn a_blocked_service_does_not_take_the_http_worker() {
    let http = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    let services = service_runtime().unwrap();
    let (started, wait) = std::sync::mpsc::channel();
    let (release, hold) = std::sync::mpsc::channel();
    let task = services.spawn_blocking(move || {
        started
            .send(tokio::runtime::Handle::current().id())
            .unwrap();
        let _ = hold.recv();
    });
    let service_id = wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let (done, ready) = std::sync::mpsc::channel();
    let request = http.spawn_blocking(move || {
        done.send(tokio::runtime::Handle::current().id()).unwrap();
    });
    let http_id = ready.recv_timeout(Duration::from_secs(5));
    release.send(()).unwrap();
    services.block_on(task).unwrap();
    http.block_on(request).unwrap();
    assert_ne!(service_id, http_id.unwrap());
}
