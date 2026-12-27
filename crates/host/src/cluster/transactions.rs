//! Invocation adapter for a dedicated transactional service. The control
//! handler locks the conflict domain *and* the request for this entire call.
//! Roll back both values on error. Never return a dispatch before commit.
use devdesk_core::service_transactions::{self as tx, Authority, Permission};
use devdesk_domain::configuration_hash as hash;
use serde_json::{Value, json};
use uuid::Uuid;

const TTL_MS: u64 = 30_000;

/// Separate from the single-Host REST surface. Advertise only when the
/// operator explicitly enabled the dedicated transaction endpoint.
pub(super) fn openapi() -> Result<Value, String> {
    let source = include_str!("../../../../schemas/service-transactions.schema.json");
    let mut schema: Value =
        serde_json::from_str(source).map_err(|_| "invalid_transaction_contract")?;
    fn relocate(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                if let Some(Value::String(reference)) = fields.get_mut("$ref")
                    && let Some(name) = reference.strip_prefix("#/$defs/")
                {
                    *reference = format!("#/components/schemas/{name}");
                }
                fields.values_mut().for_each(relocate);
            }
            Value::Array(items) => items.iter_mut().for_each(relocate),
            _ => {}
        }
    }
    let mut components = schema["$defs"].take();
    relocate(&mut components);
    let content = |name: &str| json!({"application/json":{"schema":{"$ref":format!("#/components/schemas/{name}")}}});
    Ok(json!({
        "openapi":"3.1.0",
        "info":{"title":"DevDesk service transactions","version":"1.0.0"},
        "components":{"schemas":components,"securitySchemes":{"bearer":{"type":"http","scheme":"bearer"}}},
        "security":[{"bearer":[]}],
        "paths":{"/transactions/{request_id}":{"post":{
            "operationId":"serviceTransaction",
            "summary":"Apply one transaction action without transparent retries",
            "parameters":[
                {"name":"request_id","in":"path","required":true,"schema":{"$ref":"#/components/schemas/TxIdentifier"}},
                {"name":"X-Lease","in":"header","required":false,"schema":{"type":"string"},
                    "description":"Required for worker and compensator requests after claim."}
            ],
            "requestBody":{"required":true,"content":content("TransactionRequest")},
            "responses":{
                "200":{"description":"Committed response","content":content("TransactionResponse")},
                "default":{"description":"Rejected action","content":content("TransactionError")}
            }
        }}}
    }))
}

fn field<'a>(data: &'a Value, name: &str) -> Result<&'a str, String> {
    data[name]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or_else(|| format!("invalid_{name}"))
}

fn terminal(r: &Value) -> bool {
    matches!(
        r["status"].as_str(),
        Some("completed" | "cancelled" | "failed")
    )
}

fn revoke(r: &mut Value) {
    if let Some(row) = r.as_object_mut() {
        row.remove("tx_lease");
    }
}

/// Also used by service.cancel/timeout. Cancellation does not mean the
/// external effects were reversed. Only a successful finish can attest that.
pub(super) fn cancel(shared: &mut Value, r: &mut Value) -> Result<(), String> {
    if !terminal(r) && r["status"] != "cancelling" {
        tx::cancel(shared, field(r, "id")?).map_err(|e| e.code)?;
        revoke(r);
        r["saga_blocker"] = Value::Null;
        r["status"] = json!("cancelling");
    }
    Ok(())
}

/// How a stopped request ends. Only one that left nothing behind counts as cancelled.
pub(super) fn undone_as(ledger: &Value, r: &Value) -> Result<&'static str, String> {
    let left = tx::residuals(ledger, field(r, "id")?).map_err(|e| e.code)?;
    Ok(if r["tx_abort"] == true || !left.is_empty() {
        "failed"
    } else {
        "cancelled"
    })
}

/// The end of a request names every amount that a person decided to leave with its target.
pub(super) fn close_with_residual(r: &mut Value, left: Vec<Value>) {
    if left.is_empty() {
        return;
    }
    let cause = r["error"]["code"].take();
    r["error"] = json!({"code":"closed_with_residual","cause":cause,
        "message":"请求已结案，部分数量留在目标方，责任人与数量见 settlement"});
    r["settlement"] = json!({"outcome":"residual","items":left});
}

fn active(r: &Value, now: u64, generation: &str) -> bool {
    let current = &r["tx_lease"];
    current["generation"] == generation
        && current["until"]
            .as_u64()
            .is_some_and(|deadline| now < deadline)
}

fn claim(r: &mut Value, actor: &Value, now: u64, generation: &str) -> Result<Value, String> {
    if terminal(r) || active(r, now, generation) {
        return Err("lease_unavailable".into());
    }
    let counter = r["tx_epoch"]
        .as_u64()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or("epoch_exhausted")?;
    let lease = Uuid::new_v4().to_string();
    let until = now.checked_add(TTL_MS).ok_or("invalid_time")?;
    r["tx_epoch"] = json!(counter);
    r["tx_lease"] = json!({"generation":generation,"epoch":counter,"authority":super::credential(actor),"principal":actor["principal"],
        "role":actor["role"],"until":until,"digest":hash(&lease)});
    if r["status"] != "cancelling" {
        r["status"] = json!("running");
    }
    Ok(json!({"lease":lease,"epoch":counter,"until":until}))
}

pub(super) fn execute(
    shared: &mut Value,
    r: &mut Value,
    actor: &Value,
    body: &Value,
    lease: &str,
    now: u64,
    generation: &str,
) -> Result<Value, String> {
    let principal = field(actor, "principal")?;
    let role = field(actor, "role")?;
    let inherited_stop = !terminal(r)
        && r["status"] != "cancelling"
        && tx::is_stopped(shared, field(r, "id")?).map_err(|e| e.code)?;
    if inherited_stop {
        cancel(shared, r)?;
    }
    let permission = match role {
        "admin" => Permission::Admin,
        "approver" => Permission::Approver,
        "requester" if r["owner"] == principal => Permission::Requester,
        "observer" => Permission::Observer,
        "worker" if r["status"] != "cancelling" => Permission::Worker,
        "compensator" if r["status"] == "cancelling" => Permission::Compensator,
        _ => return Err("denied".into()),
    };
    let operator = matches!(permission, Permission::Worker | Permission::Compensator);
    let op = body
        .get("op")
        .map(|_| field(body, "op"))
        .transpose()?
        .unwrap_or("command");
    let allowed: &[&str] = match op {
        "command" => &["op", "command_id", "command"],
        "finish" => &["op", "status"],
        _ => &["op"],
    };
    if !body
        .as_object()
        .is_some_and(|row| row.keys().all(|key| allowed.contains(&key.as_str())))
    {
        return Err("invalid_params".into());
    }
    if generation.is_empty() {
        return Err("missing_generation".into());
    }
    if op != "command" && !operator {
        return Err("denied".into());
    }
    if op == "claim" {
        return claim(r, actor, now, generation);
    }
    if operator {
        let current = &r["tx_lease"];
        if lease.is_empty()
            || !active(r, now, generation)
            || current["authority"] != super::credential(actor)
            || current["principal"] != principal
            || current["role"] != role
            || current["epoch"] != r["tx_epoch"]
            || current["digest"] != hash(&lease)
        {
            return Err("stale_lease".into());
        }
    }
    let id = field(r, "id")?;
    match op {
        "renew" => {
            let until = now.checked_add(TTL_MS).ok_or("invalid_time")?;
            r["tx_lease"]["until"] = json!(until);
            Ok(json!({"until":until}))
        }
        "yield" => {
            revoke(r);
            Ok(json!({"released":true}))
        }
        "finish" => {
            let status = field(body, "status")?;
            let left = tx::residuals(shared, id).map_err(|e| e.code)?;
            let undo_terminal = undone_as(shared, r)?;
            if !(matches!(
                (permission, status),
                (Permission::Worker, "completed" | "failed")
            ) || (permission == Permission::Compensator && status == undo_terminal))
            {
                return Err("denied".into());
            }
            if !tx::can_finish(shared, id, status).map_err(|e| e.code)? {
                return Err("needs_reconciliation".into());
            }
            tx::seal_child(shared, id, status).map_err(|e| e.code)?;
            close_with_residual(r, left);
            revoke(r);
            r["status"] = json!(status);
            Ok(json!({"status":status}))
        }
        "command" => {
            let command = &body["command"];
            let kind = field(command, "kind")?;
            if terminal(r)
                && !matches!(
                    kind,
                    "inspect"
                        | "hold"
                        | "observe"
                        | "assessment"
                        | "audit"
                        | "correction"
                        | "receive"
                        | "probe"
                        | "extend_probes"
                        | "reconcile"
                        | "delegations"
                )
            {
                return Err("terminal".into());
            }
            let authority = Authority {
                request_id: id,
                principal,
                permission,
                lease,
                now_ms: now,
            };
            let delivered = r["has_transactions"] == true
                && r["status"] != "cancelling"
                && r["transaction_bindings"]
                    .get(command["key"].as_str().unwrap_or(""))
                    .is_some()
                && !r["pending_transactions"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item["key"] == command["key"]));
            let apply = if kind == "receive" && (terminal(r) || delivered) {
                tx::apply_late
            } else {
                tx::apply
            };
            let answer = apply(shared, &authority, field(body, "command_id")?, command)
                .map_err(|e| e.code)?;
            if answer["replay"] == true {
                return Ok(answer);
            }
            // A refused item of a batch may leave the request running.
            if matches!(kind, "cancel" | "reject" | "abort")
                && tx::is_stopped(shared, id).map_err(|e| e.code)?
            {
                if kind == "abort" {
                    r["tx_abort"] = json!(true);
                }
                cancel(shared, r)?;
            }
            if terminal(r)
                && matches!(kind, "observe" | "receive" | "reconcile")
                && answer["stage"] == "conflict"
            {
                r["tx_discrepancy"] = json!(true);
            }
            Ok(answer)
        }
        _ => Err("unsupported".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openapi_transaction_references_are_self_contained() {
        let document = openapi().unwrap();
        fn check(value: &Value, document: &Value) {
            match value {
                Value::Object(map) => {
                    if let Some(path) = map.get("$ref") {
                        let target = path.as_str().unwrap().strip_prefix('#').unwrap();
                        assert!(target.starts_with("/components/schemas/"));
                        assert!(document.pointer(target).is_some(), "{target}");
                    }
                    for v in map.values() {
                        check(v, document)
                    }
                }
                Value::Array(items) => {
                    for v in items {
                        check(v, document)
                    }
                }
                _ => {}
            }
        }
        check(&document, &document);
        assert!(document["paths"]["/transactions/{request_id}"]["post"].is_object());
    }

    #[test]
    fn lease_rejects_other_principals_expired_renewal_and_old_generations() {
        let mut ledger = Value::Null;
        let mut request = json!({"id":"one","owner":"user","status":"queued"});
        let mut run =
            |principal: &str, role: &str, body: Value, lease: &str, time: u64, generation: &str| {
                execute(
                    &mut ledger,
                    &mut request,
                    &json!({"principal":principal,"role":role}),
                    &body,
                    lease,
                    time,
                    generation,
                )
            };
        let first = run("alice", "worker", json!({"op":"claim"}), "", 1, "one").unwrap();
        let lease = first["lease"].as_str().unwrap();
        let renew = json!({"op":"renew"});
        assert!(run("bob", "worker", renew.clone(), lease, 2, "one").is_err());
        assert!(run("alice", "worker", renew.clone(), lease, 2, "two").is_err());
        assert!(run("alice", "worker", renew, lease, 1 + TTL_MS, "one").is_err());
        let second = run(
            "alice",
            "worker",
            json!({"op":"claim"}),
            "",
            1 + TTL_MS,
            "one",
        )
        .unwrap();
        assert_ne!(second["lease"], first["lease"]);
        let stop = json!({"command_id":"stop","command":{"kind":"cancel"}});
        assert!(run("other", "requester", stop.clone(), "", TTL_MS + 2, "one").is_err());
        run("user", "requester", stop, "", TTL_MS + 2, "one").unwrap();
        assert!(
            run(
                "alice",
                "worker",
                json!({"op":"claim"}),
                "",
                TTL_MS + 3,
                "one"
            )
            .is_err()
        );
        let back = run(
            "bob",
            "compensator",
            json!({"op":"claim"}),
            "",
            TTL_MS + 3,
            "one",
        )
        .unwrap();
        run(
            "bob",
            "compensator",
            json!({"op":"finish","status":"cancelled"}),
            back["lease"].as_str().unwrap(),
            TTL_MS + 4,
            "one",
        )
        .unwrap();
        assert_eq!(request["status"], "cancelled");
    }
}
