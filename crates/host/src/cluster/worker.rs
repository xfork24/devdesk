//! A worker never opens a project's SQLite store or runs dataset recovery.
use super::*;
use std::{sync::mpsc, thread};

fn claim(c: &Cluster) -> Outcome<Option<Value>> {
    c.db.write(|t| {
        let registry = if c.cfg["managed_release"] == true {
            t.get("meta", "release")?
        } else {
            Value::Null
        };
        let prepared = registry["nodes"][&c.node]["prepared"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|i| i.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            });
        let Some(mut r) = t.claimable(prepared.as_deref())? else {
            return Ok(None);
        };
        checked(
            !terminal(&r) && c.bundle(text(&r, "digest")?).is_some(),
            "missing_package",
        )?;
        if c.cfg["managed_release"] == true
            && !release::eligible(&registry, &c.node, text(&r, "id")?, t.now)
        {
            return Ok(None);
        }
        r["node"] = json!(c.node);
        r["epoch"] = json!(r["epoch"].as_u64().unwrap_or(0) + 1);
        r["until"] = json!(t.now + c.ttl);
        r["status"] = json!("running");
        c.save(t, &mut r, "request.started", Some(t.now + c.ttl))?;
        Ok(Some(r))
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
// Entity revision, service continuation and receipt share a commit.
fn entity(t: &mut Tx, r: &Value, e: &Value) -> Outcome<Value> {
    let rule = &r["contract"]["operations"][text(e, "operation")?];
    let key = text(e, "key")?;
    let ty = text(&rule["fixed"], "type_ref")?;
    let scope = hash(&(&r["service"], ty, key));
    let old = t.get("entity", &scope)?;
    let revision = old["revision"].as_u64().unwrap_or(0);
    match text(rule, "effect")? {
        "state_get" => Ok(json!({"key":key,"revision":revision,"data":old["data"]})),
        "state_put" => {
            if e["expected_revision"] != revision {
                checked(e["on_conflict"] == "receipt", "revision_conflict")?;
                return Ok(json!({"key":key,"conflict":true}));
            }
            checked(e["data"].is_object(), "invalid_data")?;
            let revision = revision.checked_add(1).ok_or("revision_exhausted")?;
            t.put(
                "entity",
                &scope,
                &json!({"revision":revision,"data":e["data"]}),
                None,
            )?;
            Ok(json!({"key":key,"revision":revision}))
        }
        _ => Err("unsupported_operation".into()),
    }
}
fn advance(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    next: &Value,
    receipt: &Value,
) -> Outcome<(&'static str, Option<u64>)> {
    if nested::active(r) {
        return nested::settle(c, t, r, next);
    }
    let effect = &next["effect"];
    let plan = kernel::prepare(r, effect).map_err(|e| e.code)?;
    let step = plan.identity.ordinal;
    kernel::settle(r, next);
    let wake = if matches!(plan.wait, Some(devdesk_domain::ServiceWait::Timer { .. })) {
        Some(kernel::schedule(r, &plan, t.now).map_err(|e| e.code)?)
    } else {
        None
    };
    if matches!(
        plan.operation,
        devdesk_domain::ServiceOperation::Material | devdesk_domain::ServiceOperation::File
    ) {
        checked(receipt.is_object(), "missing_receipt")?;
        if let Some(output) = receipt.get("output") {
            let file =
                json!({"file_id":text(output,"file_id")?,"kind":"intermediate","reference":output});
            kernel::attach(
                r,
                devdesk_domain::ServiceFileReceipt {
                    identity: plan.identity.clone(),
                    reference: file,
                },
            )
            .map_err(|e| e.code)?;
        }
    }
    r["step"] = json!(step + 1);
    r["progress"] = next["progress"].clone();
    let kind = text(effect, "kind")?;
    match kind {
        "call" | "observe" | "forward" | "adopt" => return nested::apply(c, t, r, effect),
        "workflow" => {
            agent::prepare(c, r, effect)?;
            return Ok(("agent.required", None));
        }
        "business" => r["receipt"] = entity(t, r, effect)?,
        "material" | "file" => r["receipt"] = receipt.clone(),
        "continue" => {
            r["receipt"] = Value::Null;
        }
        "wait" => {
            r["status"] = json!("queued");
            return Ok(("request.progress", wake));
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
            nested::finish(r)?;
            checked(effect.get("publish_key").is_none(), "unsupported_gate")?;
            if let Some(schema) = r["contract"].get("output_schema") {
                DomainPackages::validate_service(schema, &effect["result"]).map_err(|e| e.code)?;
            }
            kernel::complete(r, effect).map_err(|e| e.code)?;
            return Ok(("request.completed", None));
        }
        _ => return Err("unsupported_effect".into()),
    }
    r["until"] = json!(t.now + c.ttl);
    let event = if receipt["output"].is_object() && matches!(kind, "file" | "material") {
        "file.available"
    } else {
        "request.progress"
    };
    Ok((event, Some(t.now + c.ttl)))
}
fn file(c: &Cluster, r: &Value, e: &Value) -> Outcome<Value> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let name = text(e, "name")?;
    checked(
        !name.contains(['/', '\\']) && !name.chars().any(char::is_control),
        "invalid_filename",
    )?;
    let bytes = if let Some(raw) = e["content"].as_str() {
        raw.as_bytes().to_vec()
    } else {
        STANDARD
            .decode(e["content_base64"].as_str().ok_or("invalid_file")?)
            .map_err(|_| "invalid_file")?
    };
    checked(bytes.len() <= 16 * 1024 * 1024, "file_limit")?;
    let digest = c.objects.put(&bytes)?;
    let id = hash(&(&r["id"], &r["step"], &digest));
    Ok(
        json!({"file_id":id,"output":{"name":name,"filename":name,"file_id":id,"size":bytes.len(),"sha256":digest,"media_type":e["media_type"],"revision":1}}),
    )
}
fn drive(c: &Cluster, mut r: Value) -> Outcome<()> {
    let bundle = c.bundle(text(&r, "digest")?).ok_or("missing_package")?;
    loop {
        let mut next = if nested::active(&r) {
            nested::dispatch(c, &bundle, &r)
        } else if r["intent"].is_object() {
            Ok(r["intent"].clone())
        } else {
            bundle.advance(&r).map_err(|e| e.code)
        };
        if !nested::active(&r) {
            next = next.and_then(|v| {
                kernel::prepare(&r, &v["effect"]).map_err(|e| e.code)?;
                Ok(v)
            });
        }
        // Freeze the exact intent before external work. Only the authenticated
        // material adapter can issue a receipt. Never trust a handler field.
        let mut receipt = Value::Null;
        if let Ok(v) = &next {
            let e = &v["effect"];
            if !nested::active(&r) && matches!(e["kind"].as_str(), Some("material" | "file")) {
                if r["intent"].is_null() {
                    r = c.db.write(|t| {
                        let mut active = current(t, &r)?;
                        active["intent"] = v.clone();
                        let due = active["until"].as_u64();
                        c.save(t, &mut active, "effect.prepared", due)?;
                        Ok(active)
                    })?;
                }
                let result = if e["kind"] == "material" {
                    material::perform(c, &r, e)
                } else {
                    file(c, &r, e)
                };
                match result {
                    Ok(value) => receipt = value,
                    Err(code) => next = Err(code),
                }
            }
        }
        r = c.db.write(|t| {
            let mut active = current(t, &r)?;
            let outcome = next
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|v| advance(c, t, &mut active, v, &receipt));
            let (event, due) = match outcome {
                Ok(x) => x,
                Err(code) => {
                    if matches!(code.as_str(), "runtime_storage" | "stale") {
                        return Err(code);
                    }
                    if matches!(code.as_str(), "ocr_busy" | "object_unavailable") {
                        active["status"] = json!("queued");
                        c.save(t, &mut active, "effect.deferred", Some(t.now + 1500))?;
                        return Ok(active);
                    }
                    active = r.clone();
                    nested::cancel(&mut active);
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
