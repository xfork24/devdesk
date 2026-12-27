//! A signed receipt is stored first and judged second. The target's signature decides what
//! happened; a renewed certificate, an expired reservation or a missing body does not.
//! A receipt this node cannot judge stays in the inbox with the reason, for a person to see.
use super::*;

/// A receipt whose signer and target are proven.
struct Receipt {
    proof: Value,
    key: String,
    target: String,
    envelope: String,
}

fn open(c: &Cluster, r: &Value, signed: &Value) -> Outcome<Receipt> {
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
    let route = &c.cfg["saga_targets"][target];
    same_target(meta, route)?;
    let proof = wire::receipt(route, signed)?;
    checked(
        proof["request"] == r["id"] && proof["target"] == target,
        "wrong_target",
    )?;
    Ok(Receipt {
        key: key.to_owned(),
        target: target.to_owned(),
        envelope: hash(signed),
        proof,
    })
}

pub(in crate::cluster) fn ingest(
    c: &Cluster,
    t: &mut Tx,
    id: &str,
    signed: &Value,
    operator: Option<&str>,
) -> Outcome<Value> {
    let r = t.get("request", id)?;
    checked(active(&r), "not_saga")?;
    let receipt = open(c, &r, signed)?;
    let ledger = t.get("meta", "transactions")?;
    if tx::saga::nothing_new(&ledger, id, &receipt.key, &receipt.proof["evidence"])
        .map_err(|e| e.code)?
    {
        return reached(t, r, &receipt.key).map(|()| json!({"stage":"sent","unchanged":true}));
    }
    let mut row = json!({"request":id,"key":receipt.key,"received_at":t.now,"proof":signed,"operator":operator});
    t.put("saga_inbox", &receipt.envelope, &row, None)?;
    match t.attempt(|t| judge(c, t, r, &receipt))? {
        Err(code) if !matches!(code.as_str(), "runtime_storage" | "authority_closed") => {
            row["error"] = json!(code);
            t.put("saga_inbox", &receipt.envelope, &row, None)?;
            Ok(json!({"stored":true,"proof":receipt.envelope,"error":code}))
        }
        judged => judged,
    }
}

/// The target answers again, even if it has nothing new to say.
fn reached(t: &mut Tx, mut r: Value, key: &str) -> Outcome<()> {
    if r["saga_ops"][key]["trouble"].is_null() {
        return Ok(());
    }
    r["saga_ops"][key]["trouble"] = Value::Null;
    if r["saga_next"]["key"] == key {
        r["saga_next"]["trouble"] = Value::Null;
    }
    let id = text(&r, "id")?.to_owned();
    t.put("request", &id, &r, None)
}

/// The facts of the receipt. Without its body the entry is still known, only its content waits.
fn evidence(proof: &Value) -> Outcome<Value> {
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
    Ok(evidence)
}

/// What the ledger is told about a receipt.
pub(super) fn received(target: &str, key: &str, proof: &Value) -> Outcome<Value> {
    Ok(json!({"kind":"receive","target":target,"key":key,
        "message_id":text(proof, "message_id")?,"evidence":evidence(proof)?}))
}

/// One entry of the target belongs to one operation, whichever deployment planned it.
fn claimed(c: &Cluster, t: &mut Tx, id: &str, receipt: &Receipt) -> Outcome<bool> {
    let Some(space) = c.cfg["arbitration"]["space"].as_str() else {
        return Ok(true);
    };
    if receipt.proof["evidence"]["verdict"] != "applied" {
        return Ok(true);
    }
    let number = text(&receipt.proof["evidence"], "receipt")?;
    let posting = hash(&("posting/v1", space, &receipt.target, number));
    match t.occupy(&posting, &hash(&(id, &receipt.key))) {
        Err(e) if e == "business_key_reserved" => Ok(false),
        other => other.map(|()| true),
    }
}

/// The target's entry already belongs to another operation. The ledger holds the operation until
/// somebody answers for it.
pub(in crate::cluster) fn dispute(
    ledger: &mut Value,
    id: &str,
    now: u64,
    key: &str,
    proof: &str,
) -> Outcome<()> {
    let auth = authority(id, now, tx::Permission::Observer, "");
    tx::saga::shared_dispute(ledger, &auth, key, proof.to_owned()).map_err(|e| e.code)
}

fn judge(c: &Cluster, t: &mut Tx, mut r: Value, receipt: &Receipt) -> Outcome<Value> {
    let id = text(&r, "id")?.to_owned();
    let (key, envelope) = (receipt.key.as_str(), &receipt.envelope);
    let cmd = received(&receipt.target, key, &receipt.proof)?;
    let mut ledger = t.get("meta", "transactions")?;
    let before = tx::planned(&ledger, &id, key).map_err(|e| e.code)?;
    let auth = tx::Authority {
        request_id: &id,
        principal: "saga.observer",
        permission: tx::Permission::Observer,
        lease: "",
        now_ms: t.now,
    };
    let mut result = tx::apply_late(&mut ledger, &auth, &hash(&cmd), &cmd).map_err(|e| e.code)?;
    if result["replay"] == true {
        return Ok(result);
    }
    if !claimed(c, t, &id, receipt)? {
        // Never carry over the amounts calculated from the disputed proof.
        ledger = t.get("meta", "transactions")?;
        dispute(&mut ledger, &id, t.now, key, envelope)?;
        result = json!({"stage":"conflict","proof":envelope});
    }
    let updated = tx::planned(&ledger, &id, key).map_err(|e| e.code)?;
    // A duplicate success with another message ID must not invalidate the
    // already resumed execution or write a new terminal lifecycle event.
    if before["stage"] == "applied"
        && updated["stage"] == "applied"
        && before["result_ready"] == updated["result_ready"]
    {
        t.put("meta", "transactions", &ledger, None)?;
        return Ok(result);
    }
    if updated["stage"] == "conflict" {
        r["tx_discrepancy"] = json!(true)
    }
    r["saga_ops"][key]["last_evidence"] = json!(envelope);
    r["saga_ops"][key]["trouble"] = Value::Null;
    if terminal(&r) {
        t.put("meta", "transactions", &ledger, None)?;
        t.put("request", &id, &r, None)?;
        return Ok(result);
    }
    if updated["stage"] == "applied" && before["stage"] != "applied" {
        settle_hold(&mut ledger, &mut r, key, &auth)?;
    }
    // Supplying evidence gives an observer no authority to clear an
    // administrative stop. A review or a new approval owns that transition.
    super::super::binding::next(&mut r, &ledger, t.now)?;
    driver::commit(c, t, &mut r, &ledger, "saga.observed")?;
    Ok(result)
}

/// A confirmed or renewed reservation follows the target's receipt, whatever the clock here says.
/// A request that is being undone gives the reservation back step by step instead.
fn settle_hold(
    ledger: &mut Value,
    r: &mut Value,
    key: &str,
    auth: &tx::Authority<'_>,
) -> Outcome<()> {
    let meta = &r["saga_ops"][key];
    let renewed = match text(meta, "action")? {
        "confirm" => None,
        "renew" => Some(
            meta["resource"]["until"]
                .as_u64()
                .ok_or("invalid_deadline")?,
        ),
        _ => return Ok(()),
    };
    if r["status"] == "cancelling" {
        return Ok(());
    }
    let row = tx::planned(ledger, auth.request_id, key).map_err(|e| e.code)?;
    if row["applied"] != row["spec"]["units"] {
        return Ok(());
    }
    let hold = tx::saga::follow_target(ledger, auth, key, renewed).map_err(|e| e.code)?;
    let resource = text(&hold, "key")?.to_owned();
    r["saga_holds"][&resource] = hold;
    Ok(())
}
