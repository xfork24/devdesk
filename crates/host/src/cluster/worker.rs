//! A worker never opens a project's SQLite store or runs dataset recovery.
use super::*;
use std::{sync::mpsc, thread};

fn claim(c: &Cluster) -> Outcome<Option<Value>> {
    c.db.write(|t| {
        for mut r in t.ready("request")? {
            if terminal(&r)
                || !r["digest"]
                    .as_str()
                    .is_some_and(|s| c.bundles.contains_key(s))
            {
                continue;
            }
            r["node"] = json!(c.node);
            r["epoch"] = json!(r["epoch"].as_u64().unwrap_or(0) + 1);
            r["until"] = json!(t.now + c.ttl);
            r["status"] = json!("running");
            c.save(t, &mut r, "request.started", Some(t.now + c.ttl))?;
            return Ok(Some(r));
        }
        Ok(None)
    })
}
fn current(t: &mut Tx, original: &Value) -> Outcome<Value> {
    let r = t.get("request", text(original, "id")?)?;
    checked(
        r["status"] == "running"
            && r["epoch"] == original["epoch"]
            && r["node"] == original["node"]
            && r["revision"] == original["revision"]
            && r["until"].as_u64().is_some_and(|n| n > t.now),
        "stale",
    )?;
    Ok(r)
}
fn advance(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    next: &Value,
) -> Outcome<(&'static str, Option<u64>)> {
    let effect = &next["effect"];
    let step = r["step"].as_u64().ok_or("invalid_step")?;
    checked(step < 20000, "step_limit")?;
    kernel::settle(r, next);
    r["step"] = json!(step + 1);
    r["progress"] = next["progress"].clone();
    let kind = text(effect, "kind")?;
    match kind {
        "continue" => {
            r["receipt"] = Value::Null;
        }
        "wait" => {
            r["status"] = json!("queued");
            return Ok((
                "request.progress",
                Some(t.now + effect["seconds"].as_u64().unwrap_or(1).clamp(1, 600) * 1000),
            ));
        }
        "interaction" => {
            let mut prompt = kernel::question(&r["contract"], &r["interaction_mode"], effect)
                .map_err(|e| e.code)?;
            checked(
                matches!(prompt["role"].as_str(), Some("requester" | "reviewer"))
                    && prompt.get("publish_key").is_none()
                    && prompt.get("quorum").is_none(),
                "unsupported_gate",
            )?;
            prompt["interaction_id"] = json!(id());
            prompt["revision"] = json!(r["revision"].as_u64().unwrap_or(0) + 1);
            r["status"] = json!("waiting_interaction");
            r["interaction"] = prompt;
            return Ok(("interaction.required", None));
        }
        "complete" => {
            checked(effect.get("publish_key").is_none(), "unsupported_gate")?;
            if let Some(schema) = r["contract"].get("output_schema") {
                DomainPackages::validate_service(schema, &effect["result"]).map_err(|e| e.code)?;
            }
            let ids = kernel::outputs(r, effect).map_err(|e| e.code)?;
            for f in r["files"].as_array_mut().ok_or("invalid_files")? {
                if ids.contains(&f["file_id"]) {
                    f["kind"] = json!("final")
                }
            }
            r["result"] = effect["result"].clone();
            r["status"] = json!("completed");
            return Ok(("request.completed", None));
        }
        _ => return Err("unsupported_effect".into()),
    }
    r["until"] = json!(t.now + c.ttl);
    Ok(("request.progress", Some(t.now + c.ttl)))
}
fn drive(c: &Cluster, mut r: Value) -> Outcome<()> {
    let bundle = c
        .bundles
        .get(text(&r, "digest")?)
        .ok_or("missing_package")?;
    loop {
        let next = bundle.advance(&r).map_err(|e| e.code);
        r = c.db.write(|t| {
            let mut active = current(t, &r)?;
            let outcome = next
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|v| advance(c, t, &mut active, v));
            let (event, due) = match outcome {
                Ok(x) => x,
                Err(code) => {
                    if code == "runtime_storage" {
                        return Err(code);
                    }
                    active = r.clone();
                    active["status"] = json!("failed");
                    active["error"] = json!({"code":code});
                    ("request.failed", None)
                }
            };
            c.save(t, &mut active, event, due)?;
            Ok(active)
        })?;
        if r["status"] != "running" {
            return Ok(());
        }
    }
}
fn execute(c: Arc<Cluster>, r: Value) -> Outcome<()> {
    let (end, rx) = mpsc::channel::<()>();
    let key = text(&r, "id")?.to_owned();
    let epoch = r["epoch"].clone();
    let heartbeat = c.clone();
    let handle = thread::spawn(move || {
        while let Err(mpsc::RecvTimeoutError::Timeout) =
            rx.recv_timeout(Duration::from_millis(heartbeat.ttl / 3))
        {
            if heartbeat
                .db
                .write(|t| {
                    let mut latest = t.get("request", &key)?;
                    checked(
                        latest["node"] == heartbeat.node
                            && latest["epoch"] == epoch
                            && latest["status"] == "running"
                            && latest["until"].as_u64().is_some_and(|v| v > t.now),
                        "stale",
                    )?;
                    latest["until"] = json!(t.now + heartbeat.ttl);
                    t.put("request", &key, &latest, Some(t.now + heartbeat.ttl))
                })
                .is_err()
            {
                break;
            }
        }
    });
    let result = drive(&c, r);
    drop(end);
    let _ = handle.join();
    result
}
pub(super) fn run(c: Arc<Cluster>) {
    loop {
        match claim(&c) {
            Ok(Some(r)) => {
                if let Err(e) = execute(c.clone(), r) {
                    eprintln!("request interrupted: {e}")
                }
            }
            Ok(None) => thread::sleep(Duration::from_millis(150)),
            Err(e) => {
                eprintln!("claim: {e}");
                thread::sleep(Duration::from_secs(1))
            }
        }
    }
}
