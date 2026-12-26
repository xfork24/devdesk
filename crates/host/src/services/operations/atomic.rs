//! Trusted local inventory. One project CAS includes the entire group,
//! stable business key, actor, reverse plan and actual receipt. The service
//! database has already committed its intent when an operator sees it.
use super::*;
const STORE: &str = "devdesk.local.transactions.v1";

pub(super) fn stage(r: &mut Value, plan: &Value, cmd: &str) -> Result<Value> {
    require(
        r["local_group"].is_null(),
        "每次本地调用只允许一个同库原子组",
    )?;
    let spec = &plan["spec"];
    let changes = spec["payload"]["changes"].as_array().ok_or_else(invalid)?;
    require(
        !changes.is_empty()
            && changes.len() <= 256
            && spec["expires_at"].as_u64().is_some_and(|v| v > now()),
        "原子组无效或已到期",
    )?;
    let digest = hash(&(&r["id"], &r["digest"], cmd, plan));
    r["local_group"] = json!({"digest":digest,"command":cmd,"spec":spec});
    r["status"] = json!("blocked");
    r["pending"] = json!("atomic_approval_required");
    Ok(json!({"digest":digest,"pending":true}))
}

fn record(w: &Workspace, r: &Value) -> Result<(Value, u64)> {
    let engine = w.project_engine(Some(text(r, "project_id")?))?;
    let row = engine.store.extension_state_get(STORE, &namespace(r))?;
    Ok(row
        .map(|saved| (saved.value, saved.revision))
        .unwrap_or_else(|| (json!({}), 0)))
}

pub(in crate::services) fn cancellable(w: &Workspace, r: &Value) -> Result<bool> {
    let Some(key) = r["local_group"]["spec"]["key"].as_str() else {
        return Ok(true);
    };
    let (row, _) = record(w, r)?;
    let applied = &row["groups"][key];
    Ok(applied.is_null()
        || applied["digest"] != r["local_group"]["digest"]
        || applied["rollback"].is_object())
}

pub(in crate::services) fn dispatch(
    w: &Workspace,
    tx: &Tx<'_>,
    a: &Access,
    p: &Value,
) -> Result<Value> {
    require(a.local, "仅限本地操作员")?;
    let mut r = tx.load(text(p, "request_id")?)?;
    a.check(&r)?;
    let group = r["local_group"].clone();
    let digest = text(&group, "digest")?;
    let spec = &group["spec"];
    let key = text(spec, "key")?;
    let id = text(&r, "id")?;
    let (mut row, revision) = record(w, &r)?;
    let old = &row["groups"][key];
    if !old.is_null() && old["digest"] != digest {
        return Err(err("idempotency_conflict", "业务键已被使用"));
    }
    let already = !old.is_null();
    let method = text(p, "action")?;
    if method == "review" {
        return Ok(json!({"plan":group,"receipt":old["receipt"],"rollback":old["rollback"]}));
    }
    require(p["digest"] == digest, "审批摘要不匹配")?;
    let auth = business::Authority {
        request_id: id,
        principal: &a.subject,
        lease: "",
        now_ms: now(),
        permission: business::Permission::Admin,
    };
    let pending = r["status"] == "blocked" && r["pending"] == "atomic_approval_required";
    let result = match method {
        "define" if pending && old.is_null() => {
            let resource = text(p, "resource")?;
            require(
                spec["payload"]["changes"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|c| c["resource"] == resource)),
                "资源未声明",
            )?;
            business::apply(
                &mut row["state"],
                &auth,
                &hash(&("define", digest, resource)),
                &json!({"kind":"define","resource":resource,"capacity":p["capacity"]}),
            )?
        }
        "approve" if !old.is_null() && old["rollback"].is_null() => {
            let saved = old["receipt"].clone();
            if !pending {
                return Ok(saved);
            }
            saved
        }
        "approve" if pending && old.is_null() => {
            require(
                !deadline::expired(tx, &r)?
                    && spec["expires_at"].as_u64().is_some_and(|v| v > auth.now_ms),
                "原子组已过期",
            )?;
            calls::active(tx, w, &r)?;
            let changes = &spec["payload"]["changes"];
            let receipt = business::apply(
                &mut row["state"],
                &auth,
                digest,
                &json!({"kind":"atomic","changes":changes}),
            )?;
            let mut inverse = vec![];
            for item in changes.as_array().ok_or_else(invalid)? {
                let resource = text(item, "resource")?;
                let delta = item["delta"]
                    .as_i64()
                    .and_then(i64::checked_neg)
                    .ok_or_else(invalid)?;
                inverse.push(json!({"resource":resource,"expected":receipt["changes"][resource]["revision"],"delta":delta}));
            }
            row["groups"][key] = json!({"digest":digest,"receipt":receipt,"actor":a.subject,"inverse":inverse,"at":auth.now_ms});
            receipt
        }
        "rollback" if !old.is_null() && old["rollback"].is_object() => {
            return Ok(old["rollback"].clone());
        }
        "rollback" if !old.is_null() && r["status"] == "cancelling" => {
            let inverse = old["inverse"].clone();
            let result = business::apply(
                &mut row["state"],
                &auth,
                &hash(&("rollback", digest)),
                &json!({"kind":"atomic","changes":inverse}),
            )?;
            row["groups"][key]["rollback"] = result.clone();
            row["groups"][key]["compensated_by"] = json!(a.subject);
            result
        }
        _ => return Err(denied()),
    };
    // A failed service commit can be retried with the original digest. Never
    // issue another write for a previously recorded business key.
    if method != "approve" || !already {
        w.project_engine(Some(text(&r, "project_id")?))?
            .store
            .extension_state_put(STORE, &namespace(&r), Some(revision), &row)?;
    }
    if method == "approve" {
        r["local_group"]["settled"] = json!(true);
        r["receipt"] = result.clone();
        r["pending"] = Value::Null;
        r["transaction_expires"] = Value::Null;
        r["status"] = json!("queued");
        receipt(tx, &r, text(&group, "command")?, &result)?;
    }
    tx.save(
        &mut r,
        "message",
        json!({"action":method,"actor":a.subject,"digest":digest,"receipt_digest":hash(&result)}),
    )?;
    Ok(result)
}
