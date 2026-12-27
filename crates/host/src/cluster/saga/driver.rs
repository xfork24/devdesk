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
pub(super) fn commit(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    ledger: &Value,
    event: &str,
) -> Outcome<()> {
    t.put("meta", "transactions", ledger, None)?;
    let due = match r["status"].as_str() {
        Some("queued") => r["scheduled_for"].as_u64().or(Some(t.now)),
        Some("running") => r["until"].as_u64(),
        _ => None,
    };
    c.save(t, r, event, due)
}
pub(super) fn stop(r: &mut Value, ledger: &mut Value, reason: &str) -> Outcome<()> {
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
    unchanged(&m["policy"], &policy(&c.cfg, &rule, &cap, t.now)?)?;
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
    // A later refund has its own number, but the target knows the sale by the original one.
    let subject = m.get("original_subject").unwrap_or(&m["subject"]);
    json!({"version":2,"op":if args.is_null(){"query"}else{"execute"},"target":m["target"],"action":m["action"],
        "request":r["id"],"attempt":row["attempt"],"key":key,"digest":row["digest"],"args":args,
        "subject":subject,"original":m["original"],"resource":m["resource"],"expires_at":row["spec"]["expires_at"]})
}

pub(super) fn inverse(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    state: &mut Value,
    key: &str,
    row: &Value,
    asked: Option<u64>,
) -> Outcome<Value> {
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
        asked,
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
    let planned = json!({"key":new_key,"original":key,"units":cmd["spec"]["units"]});
    apply(
        state,
        text(r, "id")?,
        t.now,
        tx::Permission::Compensator,
        &c.node,
        &hash(&("inverse", &new_key)),
        cmd,
    )?;
    remember(r, &new_key, m)?;
    Ok(planned)
}

/// A second, then twice as long each time, up to a minute.
fn recheck_after(tries: u64) -> u64 {
    (1_000 << tries.min(6)).min(60_000)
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
    // An obstacle is tried again on every turn. Most of them go away elsewhere.
    let obstacle = r["saga_blocker"].take();
    let decision = tx::saga::decision(&state, &r, t.now).map_err(|e| e.code)?;
    let key = decision["key"].as_str().unwrap_or("");
    let op = text(&decision, "op")?;
    let lease = id();
    let mut ticket = None;
    let prior = (r.clone(), state.clone());
    let mut quiet = decision["escalated"] == true && r["saga_next"]["escalated"] == true;
    let mut act = || -> Outcome<()> {
        match op {
            "abort" => stop(&mut r, &mut state, text(&decision, "reason")?),
            "settle" => settle::settle(t, &mut r, &mut state),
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
                    return inverse(c, t, &mut r, &mut state, key, &row, None).map(drop);
                }
                if op == "probe" {
                    // Asking sends no money. It needs the same target, not a valid certificate.
                    let m = &r["saga_ops"][key];
                    same_target(m, &c.cfg["saga_targets"][text(m, "target")?])?;
                    let revision = row["revision"].as_u64().ok_or("invalid_revision")?;
                    let observer = authority(request_id, t.now, tx::Permission::Observer, &lease);
                    tx::saga::probe(&mut state, &observer, key, revision).map_err(|e| e.code)?;
                    ticket = Some(Ticket::Wire(request(&r, key, &row, Value::Null)));
                    return Ok(());
                }
                let cmd = match op {
                    "permit" => {
                        check(c, t, &r, key, true)?;
                        json!({"kind":"permit","key":key})
                    }
                    "close_permit" => {
                        json!({"kind":"close_permit","key":key,"attempt":row["attempt"]})
                    }
                    "close_unsent" => {
                        json!({"kind":"close_unsent","key":key,"revision":row["revision"],"reason":"expired"})
                    }
                    _ => return Err("invalid_next_action".into()),
                };
                apply(
                    &mut state,
                    request_id,
                    t.now,
                    permission(&row),
                    &lease,
                    &hash(&(key, op, &row["revision"])),
                    cmd,
                )?;
                if op == "permit" {
                    ticket = Some(Ticket::Permit {
                        request: request_id.into(),
                        lease: lease.clone(),
                    });
                }
                Ok(())
            }
        }
    };
    let mut event = format!("saga.{op}");
    if let Err(code) = act() {
        (r, state) = prior;
        ticket = None;
        if matches!(code.as_str(), "runtime_storage" | "authority_closed") {
            return Err(code);
        }
        let gone = matches!(
            code.as_str(),
            "expired" | "hold_unavailable" | "deadline_exceeded"
        );
        if gone && r["status"] != "cancelling" {
            stop(&mut r, &mut state, &code)?;
        } else if matches!(code.as_str(), "approval_revoked" | "approval_required")
            && approval::void(&mut state, request_id, t.now, key, &code)?
        {
            event = "saga.approval_void".into();
        } else {
            quiet = obstacle == code.as_str();
            let tries = if quiet {
                r["saga_recheck"]["tries"].as_u64().unwrap_or(0)
            } else {
                0
            };
            r["saga_recheck"] = json!({"tries":tries + 1,"at":t.now + recheck_after(tries)});
            r["saga_blocker"] = json!(code);
        }
    }
    if r["saga_blocker"].is_null() {
        r["saga_recheck"] = Value::Null;
    }
    r["saga_actor"] = json!({"node":c.node,"principal":c.cfg["adapter_identity"]["principal"],"op":op,"key":key,"at":t.now});
    if quiet {
        // The timeline says once that nothing goes on, not at every new attempt.
        t.put("meta", "transactions", &state, None)?;
        schedule(t, &mut r)?;
        t.put("request", request_id, &r, None)?;
        return Ok(ticket);
    }
    commit(c, t, &mut r, &state, &event)?;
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
        let cert = wire::certificate(&c.cfg["saga_targets"][&rule.target])?;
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
    let target = text(&r["saga_ops"][key], "target")?;
    let schedule = wire::probes(&wire::certificate(&c.cfg["saga_targets"][target])?)?;
    let sender = authority(request_id, t.now, permission(&row), lease);
    tx::saga::declare_probes(
        &mut state,
        &sender,
        key,
        schedule.after_ms,
        &schedule.pauses_ms,
        schedule.idle_ms,
    )
    .map_err(|e| e.code)?;
    commit(c, t, &mut r, &state, "saga.dispatched")?;
    let query_at = t.now.saturating_add(schedule.after_ms);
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
