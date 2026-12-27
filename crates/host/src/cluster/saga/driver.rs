use super::*;

enum Ticket {
    Permit { request: String, lease: String },
    Wire(Value),
}
fn permission(row: &Value) -> tx::Permission {
    if row["spec"]["reverse"].is_string() {
        tx::Permission::Compensator
    } else {
        tx::Permission::Worker
    }
}
fn commit(c: &Cluster, t: &mut Tx, r: &mut Value, ledger: &Value, event: &str) -> Outcome<()> {
    t.put("meta", "transactions", ledger, None)?;
    let due = match r["status"].as_str() {
        Some("queued") => r["scheduled_for"].as_u64().or(Some(t.now)),
        Some("running") => r["until"].as_u64(),
        _ => None,
    };
    c.save(t, r, event, due)
}
fn stop(r: &mut Value, ledger: &mut Value, reason: &str) -> Outcome<()> {
    transactions::cancel(ledger, r)?;
    r["tx_abort"] = json!(true);
    r["error"] = json!({"code":reason});
    Ok(())
}
fn check(
    c: &Cluster,
    t: &mut Tx,
    r: &Value,
    key: &str,
    grant: bool,
) -> Outcome<binding::TransactionDeclaration> {
    let m = &r["saga_ops"][key];
    let name = text(m, "name")?;
    let rule = binding::declaration(&r["contract"], name).map_err(|e| e.code)?;
    let cap = binding::authorize(&r["contract"], &c.cfg["transaction_targets"], name)
        .map_err(|e| e.code)?;
    checked(
        m["policy"] == policy(&c.cfg, &rule, &cap, t.now)?,
        "binding_changed",
    )?;
    if grant {
        if m["reverse"].is_null() {
            checked(c.cfg["recovery_only"] != true, "recovery_only")?;
            admission::recheck(c, r, t.now)?;
        }
        let actor = &r["approvers"][hash(&key)];
        checked(
            actor["role"] == "approver"
                && actor["principal"] != c.cfg["adapter_identity"]["principal"],
            "approval_required",
        )?;
        authorize(t, actor).map_err(|_| "approval_revoked")?;
    }
    Ok(rule)
}
fn request(r: &Value, key: &str, row: &Value, args: Value) -> Value {
    let m = &r["saga_ops"][key];
    json!({"version":2,"op":if args.is_null(){"query"}else{"execute"},"target":m["target"],"action":m["action"],
        "request":r["id"],"attempt":row["attempt"],"key":key,"digest":row["digest"],"args":args,
        "subject":m["subject"],"original":m["original"],"resource":m["resource"],"expires_at":row["spec"]["expires_at"]})
}

fn inverse(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    state: &mut Value,
    key: &str,
    row: &Value,
) -> Outcome<()> {
    let rule = check(c, t, r, key, false)?;
    let mut m = r["saga_ops"][key].clone();
    let count = r["saga_ops"]
        .as_object()
        .ok_or("missing_operations")?
        .values()
        .filter(|i| i["reverse"] == key)
        .count();
    let cap = &c.cfg["transaction_targets"][text(&m, "name")?];
    let deadline = m["reversible_until"]
        .as_u64()
        .ok_or("invalid_deadline")?
        .min(
            t.now.saturating_add(
                cap["idempotency_window_ms"]
                    .as_u64()
                    .ok_or("invalid_retention")?,
            ),
        );
    let mut cmd = binding::saga::inverse(
        row,
        &rule,
        count,
        row["remaining"].as_u64().ok_or("unknown_balance")?,
        deadline,
    )
    .map_err(|e| e.code)?;
    let original = &row["receipt"];
    m["action"] = cmd["spec"]["payload"]["action"].clone();
    m["original"] = original.clone();
    m["reverse"] = json!(key);
    if let Some(reservation) = m["resource"]["key"].as_str() {
        m["resource"] = r["saga_holds"][reservation].clone();
    }
    cmd["spec"]["binding_digest"] = json!(hash(&(&m["policy"], original, &m["resource"])));
    let undo = rule.compensation.as_ref().ok_or("missing_compensation")?;
    DomainPackages::validate_service(&undo.payload_schema, &cmd["spec"]["payload"])
        .map_err(|_| "invalid_compensation")?;
    let new_key = text(&cmd["spec"], "key")?.to_owned();
    apply(
        state,
        text(r, "id")?,
        t.now,
        tx::Permission::Compensator,
        &c.node,
        &hash(&("inverse", &new_key)),
        cmd,
    )?;
    remember(r, &new_key, m)
}

fn settle(t: &mut Tx, r: &mut Value, state: &mut Value) -> Outcome<()> {
    let request = text(r, "id")?.to_owned();
    for (key, hold) in r["saga_holds"].as_object().cloned().unwrap_or_default() {
        let cmd = if hold["state"] == "confirmed" {
            json!({"kind":"reverse_hold","key":key,"revision":hold["revision"]})
        } else {
            json!({"kind":"release","key":key})
        };
        let receipt = apply(
            state,
            &request,
            t.now,
            tx::Permission::Compensator,
            "settle",
            &hash(&("undo-hold", &key)),
            cmd,
        )?;
        r["saga_holds"][&key] = receipt;
    }
    let status = if r["tx_abort"] == true {
        "failed"
    } else {
        "cancelled"
    };
    checked(
        tx::can_finish(state, &request, status).map_err(|e| e.code)?,
        "unsettled_children",
    )?;
    tx::seal_child(state, &request, status).map_err(|e| e.code)?;
    r["status"] = json!(status);
    r["pending_transactions"] = Value::Null;
    r["result"] = Value::Null;
    Ok(())
}

fn take(c: &Cluster, t: &mut Tx) -> Outcome<Option<Ticket>> {
    let Some(job) = t.ready("saga_outbox")?.into_iter().next() else {
        return Ok(None);
    };
    let request_id = text(&job, "id")?;
    let mut r = t.get("request", request_id)?;
    let mut state = t.get("meta", "transactions")?;
    if terminal(&r) || !active(&r) {
        t.put("saga_outbox", request_id, &job, None)?;
        return Ok(None);
    }
    let decision = tx::saga::decision(&state, &r, t.now).map_err(|e| e.code)?;
    let key = decision["key"].as_str().unwrap_or("");
    let op = text(&decision, "op")?;
    let lease = id();
    let mut ticket = None;
    let prior = (r.clone(), state.clone());
    let mut act = || -> Outcome<()> {
        match op {
            "abort" => stop(&mut r, &mut state, text(&decision, "reason")?),
            "settle" => settle(t, &mut r, &mut state),
            "resume" => {
                super::super::binding::next(&mut r, &state, t.now)?;
                if r["status"] == "blocked" {
                    stop(&mut r, &mut state, "reservation_expired")?
                }
                Ok(())
            }
            "approve" | "review" => Ok(()),
            _ => {
                let row = tx::planned(&state, request_id, key).map_err(|e| e.code)?;
                if op == "inverse" {
                    return inverse(c, t, &mut r, &mut state, key, &row);
                }
                let role = permission(&row);
                let cmd = match op {
                    "permit" => {
                        check(c, t, &r, key, true)?;
                        json!({"kind":"permit","key":key})
                    }
                    "close_permit" => {
                        json!({"kind":"close_permit","key":key,"attempt":row["attempt"]})
                    }
                    "probe" => {
                        check(c, t, &r, key, false)?;
                        json!({"kind":"probe","key":key,"revision":row["revision"]})
                    }
                    _ => return Err("invalid_next_action".into()),
                };
                let receipt = apply(
                    &mut state,
                    request_id,
                    t.now,
                    if op == "probe" {
                        tx::Permission::Observer
                    } else {
                        role
                    },
                    &lease,
                    &hash(&(key, op, &row["revision"])),
                    cmd,
                )?;
                if op == "permit" {
                    ticket = Some(Ticket::Permit {
                        request: request_id.into(),
                        lease: lease.clone(),
                    });
                } else if op == "probe" && receipt["probe"].is_object() {
                    ticket = Some(Ticket::Wire(request(&r, key, &row, Value::Null)));
                }
                Ok(())
            }
        }
    };
    if let Err(code) = act() {
        (r, state) = prior;
        ticket = None;
        if matches!(code.as_str(), "runtime_storage" | "authority_closed") {
            return Err(code);
        }
        if matches!(code.as_str(), "expired" | "hold_unavailable") && r["status"] != "cancelling" {
            stop(&mut r, &mut state, &code)?;
        } else {
            r["saga_blocker"] = json!(code);
        }
    }
    r["saga_actor"] = json!({"node":c.node,"principal":c.cfg["adapter_identity"]["principal"],"op":op,"key":key,"at":t.now});
    commit(c, t, &mut r, &state, &format!("saga.{op}"))?;
    if let Some(Ticket::Permit { .. }) = ticket {
        let until = t.now + 2500;
        let permit = json!({"id":request_id,"key":key,"lease":hash(&lease),"node":c.node,"generation":c.cfg["generation"],
            "revision":r["revision"],"until":until,"due":until});
        t.put("saga_outbox", request_id, &permit, Some(until))?;
    }
    Ok(ticket)
}

struct Dispatch {
    body: Value,
    revision: Value,
    until: u64,
}

impl Dispatch {
    fn recheck(&self, c: &Cluster, t: &mut Tx) -> Outcome<u64> {
        let request_id = text(&self.body, "request")?;
        let key = text(&self.body, "key")?;
        let r = t.get("request", request_id)?;
        checked(
            !terminal(&r)
                && r["revision"] == self.revision
                && t.now < self.until
                && r["saga_blocker"].is_null(),
            "stale_lease",
        )?;
        let rule = check(c, t, &r, key, true)?;
        let cert = wire::verify(
            &c.cfg["saga_targets"][&rule.target],
            &c.cfg["saga_targets"][&rule.target],
        )?;
        let expires = cert["valid_until"].as_u64().ok_or("unproven_target")?.min(
            c.cfg["adapter_identity"]["expires_at"]
                .as_u64()
                .unwrap_or(u64::MAX),
        );
        let ledger = t.get("meta", "transactions")?;
        let reverse = r["saga_ops"][key]["reverse"].is_string();
        let actor = tx::Authority {
            request_id,
            now_ms: t.now,
            lease: "",
            principal: if reverse {
                "saga.reverse"
            } else {
                "saga.worker"
            },
            permission: if reverse {
                tx::Permission::Compensator
            } else {
                tx::Permission::Worker
            },
        };
        let until = tx::saga::egress_deadline(
            &ledger,
            &actor,
            key,
            self.body["attempt"].as_u64().ok_or("invalid_attempt")?,
        )
        .map_err(|e| e.code)?;
        Ok(self.until.min(until).min(expires).min(if reverse {
            u64::MAX
        } else {
            r["deadline"].as_u64().unwrap_or(u64::MAX).min(
                c.cfg["capability_snapshot"]["expires_at"]
                    .as_u64()
                    .unwrap_or(u64::MAX),
            )
        }))
    }
}

fn discharge(c: &Cluster, t: &mut Tx, request_id: &str, lease: &str) -> Outcome<Dispatch> {
    let job = t.get("saga_outbox", request_id)?;
    let mut r = t.get("request", request_id)?;
    checked(
        job["lease"] == hash(&lease)
            && job["revision"] == r["revision"]
            && job["generation"] == c.cfg["generation"]
            && job["node"] == c.node
            && job["until"].as_u64().is_some_and(|v| v > t.now),
        "stale_lease",
    )?;
    let key = text(&job, "key")?;
    check(c, t, &r, key, true)?;
    let mut state = t.get("meta", "transactions")?;
    let row = tx::planned(&state, request_id, key).map_err(|e| e.code)?;
    let result = apply(
        &mut state,
        request_id,
        t.now,
        permission(&row),
        lease,
        &hash(&("dispatch", key, &row["attempt"])),
        json!({"kind":"dispatch","key":key,"attempt":row["attempt"]}),
    )?;
    checked(result["dispatch"].is_object(), "dispatch_consumed")?;
    commit(c, t, &mut r, &state, "saga.dispatched")?;
    let mut queued = t.get("saga_outbox", request_id)?;
    checked(queued["action"] == "probe", "missing_probe")?;
    let query_at = t.now
        + if c.cfg["saga_fixture"] == true {
            600
        } else {
            5500
        };
    queued["due"] = json!(query_at);
    t.put("saga_outbox", request_id, &queued, Some(query_at))?;
    Ok(Dispatch {
        body: request(&r, key, &row, result["dispatch"].clone()),
        revision: r["revision"].clone(),
        until: job["until"].as_u64().ok_or("stale_lease")?.min(query_at),
    })
}

pub(in crate::cluster) fn run(c: Arc<Cluster>) -> Outcome<()> {
    let actor = &c.cfg["adapter_identity"];
    checked(
        actor["role"] == "adapter"
            && c.cfg["adapter_keys"].is_object()
            && c.cfg.get("tokens").is_none(),
        "invalid_adapter_role",
    )?;
    // A dispatch and its receipt finish before the process ends.
    while !lease::leaving() {
        let drive = || -> Outcome<()> {
            let Some(ticket) = c.authorized(actor, |t| take(&c, t))? else {
                return Ok(());
            };
            let body = match ticket {
                Ticket::Wire(body) => body,
                Ticket::Permit { request, lease } => {
                    barrier(&c, "permit");
                    let mut sent = c.authorized(actor, |t| discharge(&c, t, &request, &lease))?;
                    barrier(&c, "dispatch");
                    // Losing this race leaves Sent + probe intact. Never reissue the payload.
                    let deadline = c.authorized(actor, |t| sent.recheck(&c, t))?;
                    // The synchronous commit wait itself can outlive the lease.
                    checked(admission::clock() < deadline, "stale_lease")?;
                    sent.body["expires_at"] = json!(deadline);
                    sent.body
                }
            };
            let response = wire::exchange(&c, &body)?;
            barrier(&c, "receipt");
            c.authorized(actor, |t| {
                ingest(&c, t, text(&body, "request")?, &response, None)
            })?;
            Ok(())
        };
        if let Err(error) = drive() {
            eprintln!("saga adapter: {error}")
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn barrier(c: &Cluster, phase: &str) {
    if c.cfg["saga_fixture"] != true {
        return;
    }
    let path = std::path::Path::new(phase);
    if path.exists() {
        let _ = std::fs::write(format!("{phase}.ready"), "");
        while path.exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn project(ledger: &mut Value, r: &mut Value, key: &str, now: u64) -> Outcome<()> {
    let meta = &r["saga_ops"][key];
    let action = text(meta, "action")?;
    if !matches!(action, "confirm" | "renew") || r["status"] == "cancelling" || terminal(r) {
        return Ok(());
    }
    let hold = &meta["resource"];
    let resource = text(hold, "key")?.to_owned();
    let mut command = json!({"kind":action,"key":resource,"revision":hold["revision"]});
    if action == "renew" {
        command["until"] = hold["until"].clone();
    }
    let mut receipt = apply(
        ledger,
        text(r, "id")?,
        now,
        tx::Permission::Worker,
        "project",
        &hash(&("hold", key)),
        command,
    )?;
    receipt["key"] = json!(resource);
    r["saga_holds"][&resource] = receipt;
    Ok(())
}

pub(in crate::cluster) fn ingest(
    c: &Cluster,
    t: &mut Tx,
    id: &str,
    signed: &Value,
    operator: Option<&str>,
) -> Outcome<Value> {
    let mut r = t.get("request", id)?;
    checked(active(&r), "not_saga")?;
    let bytes = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        signed["proof"].as_str().unwrap_or(""),
    )
    .map_err(|_| "invalid_envelope")?;
    checked(bytes.len() <= 131072, "invalid_envelope")?;
    let hint: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_envelope")?;
    let key = text(&hint, "key")?;
    let meta = &r["saga_ops"][key];
    let target = text(meta, "target")?;
    let proof = wire::verify(&c.cfg["saga_targets"][target], signed)?;
    checked(
        proof["request"] == id && proof["target"] == target,
        "wrong_target",
    )?;
    let name = text(meta, "name")?;
    let cap = binding::authorize(&r["contract"], &c.cfg["transaction_targets"], name)
        .map_err(|e| e.code)?;
    checked(
        meta["policy"] == hash(&(&cap, &c.cfg["saga_targets"][target])),
        "binding_changed",
    )?;
    let mut evidence = proof["evidence"].clone();
    if let Some(digest) = evidence.get("result_digest") {
        if let Some(body) = proof["body"].as_str() {
            checked(
                devdesk_domain::MaterialRef::digest(body.as_bytes()) == *digest,
                "body_mismatch",
            )?;
        } else if let Some(fields) = evidence.as_object_mut() {
            fields.remove("result_digest");
        }
    }
    let cmd = json!({"kind":"receive","target":target,"key":key,"message_id":text(&proof,"message_id")?,"evidence":evidence});
    let mut ledger = t.get("meta", "transactions")?;
    let before = tx::planned(&ledger, id, key).map_err(|e| e.code)?;
    let auth = tx::Authority {
        request_id: id,
        principal: "saga.observer",
        permission: tx::Permission::Observer,
        lease: "",
        now_ms: t.now,
    };
    let mut result = tx::apply_late(&mut ledger, &auth, &hash(&cmd), &cmd).map_err(|e| e.code)?;
    if result["replay"] == true {
        return Ok(result);
    }
    let envelope = hash(signed);
    if let Some(space) = c.cfg["arbitration"]["space"].as_str()
        && proof["evidence"]["verdict"] == "applied"
    {
        let receipt = text(&proof["evidence"], "receipt")?;
        if let Err(e) = t.occupy(
            &hash(&("posting/v1", space, target, receipt)),
            &hash(&(id, key)),
        ) {
            if e != "business_key_reserved" {
                return Err(e);
            }
            // Never carry over the amounts calculated from the disputed proof.
            ledger = t.get("meta", "transactions")?;
            tx::saga::shared_dispute(&mut ledger, &auth, key, envelope.clone())
                .map_err(|e| e.code)?;
            result = json!({"stage":"conflict","proof":envelope});
        }
    }
    let updated = tx::planned(&ledger, id, key).map_err(|e| e.code)?;
    t.put(
        "saga_inbox",
        &envelope,
        &json!({"request":id,"key":key,"received_at":t.now,"proof":signed,"operator":operator}),
        None,
    )?;
    t.put("meta", "transactions", &ledger, None)?;
    // A duplicate success with another message ID must not invalidate the
    // already resumed execution or write a new terminal lifecycle event.
    if before["stage"] == "applied"
        && updated["stage"] == "applied"
        && before["result_ready"] == updated["result_ready"]
    {
        return Ok(result);
    }
    if updated["stage"] == "conflict" {
        r["tx_discrepancy"] = json!(true)
    }
    r["saga_ops"][key]["last_evidence"] = json!(envelope);
    if terminal(&r) {
        t.put("request", id, &r, None)?;
        return Ok(result);
    }
    if updated["stage"] == "applied"
        && before["stage"] != "applied"
        && let Err(code) = project(&mut ledger, &mut r, key, t.now)
    {
        stop(&mut r, &mut ledger, &code)?;
    }
    // Supplying evidence gives an observer no authority to clear an
    // administrative stop. A review or a new approval owns that transition.
    super::super::binding::next(&mut r, &ledger, t.now)?;
    commit(c, t, &mut r, &ledger, "saga.observed")?;
    Ok(result)
}
