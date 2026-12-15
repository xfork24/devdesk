use super::*;

pub(super) fn file(reference: Value, kind: &str) -> Result<Value> {
    Ok(json!({"file_id":text(&reference,"material_id")?,"kind":kind,"reference":reference}))
}
pub(super) fn metadata(f: &Value) -> Value {
    let r = &f["reference"];
    json!({"file_id":f["file_id"],"kind":f["kind"],"revision":r["revision"],"name":r["name"],"media_type":r["media_type"],"size":r["size"],"sha256":r["sha256"]})
}
pub(super) fn find<'a>(r: &'a Value, id: &Value) -> Result<&'a Value> {
    r["files"]
        .as_array()
        .and_then(|files| files.iter().find(|f| f["file_id"] == *id))
        .ok_or_else(denied)
}
fn snapshot(r: &Value, a: &Access) -> Value {
    let mut value = json!({"request_id":r["id"],"cursor":r["revision"],"files":r["files"].as_array().unwrap().iter().map(metadata).collect::<Vec<_>>()});
    for k in [
        "input",
        "project_id",
        "service",
        "version",
        "status",
        "interaction_mode",
        "progress",
        "revision",
        "interaction",
        "result",
        "error",
        "acknowledged",
        "digest",
        "created_at",
        "decisions",
        "pending",
        "effects",
    ] {
        value[k] = r[k].clone();
    }
    if a.role == "approver" {
        value["files"]
            .as_array_mut()
            .unwrap()
            .retain(|f| f["kind"] != "input")
    }
    value
}
pub(super) fn submit(
    tx: &Tx<'_>,
    w: &Workspace,
    a: &Access,
    p: &Value,
    digest: &str,
    def: &Value,
) -> Result<Value> {
    let key = hash(&(&a.owner, text(p, "request_key")?));
    let mode = p
        .get("interaction_mode")
        .cloned()
        .unwrap_or_else(|| json!("none"));
    let ids = p.get("files").cloned().unwrap_or_else(|| json!([]));
    let signature = hash(&(&p["input"], &mode, &ids));
    if let Some(saved) = tx.get("submission", &key)? {
        if saved["signature"] != signature {
            return Err(err("idempotency_conflict", "请求键已用于不同输入"));
        }
        return Ok(saved["receipt"].clone());
    }
    require(
        def["handler"].is_string() && def["modes"].as_array().is_some_and(|v| v.contains(&mode)),
        "服务不支持该交付模式",
    )?;
    DomainPackages::validate_service(&def["input_schema"], &p["input"])?;
    let project = text(p, "project_id")?;
    let ids = ids.as_array().ok_or_else(invalid)?;
    require(
        (def["min_files"].as_u64().unwrap_or(0)..=def["max_files"].as_u64().unwrap_or(0))
            .contains(&(ids.len() as u64)),
        "文件数量超出范围",
    )?;
    let mut files = vec![];
    for id in ids {
        let f = if id.is_object() && a.local {
            let reference: MaterialRef =
                serde_json::from_value(id.clone()).map_err(|_| invalid())?;
            if reference.project_id != project
                || reference.purpose.starts_with("holdout:")
                || reference.purpose.starts_with("discussion:")
            {
                return Err(denied());
            }
            w.project_engine(Some(project))?
                .validate_material(&reference)?;
            file(json!(reference), "input")?
        } else {
            tx.get("upload", &hash(&(&a.owner, id)))?
                .ok_or_else(denied)?
        };
        files.push(f)
    }
    let id = uid();
    let mut r = json!({"id":id,"project_id":project,"service":p["service"],"version":p["version"],"contract":def,"digest":digest,
        "scope":a.scope,"source":a.source,"owner":a.owner,"subject":a.subject,"status":"queued","created_at":now(),
        "revision":0,"step":0,"interaction_mode":mode,"input":p["input"],"files":files,"decisions":[],"effects":[],"jobs":[],"workflows":[]});
    tx.save(&mut r, "request.accepted", json!({"interaction_mode":mode}))?;
    let receipt = json!({"request_id":id,"status":"queued","interaction_mode":mode,"version":def["version"],"digest":digest,"cursor":1,"revision":1,
        "events":format!("/service/events?project_id={project}&service={}&version={}&request_id={id}",text(def,"id")?,def["version"])});
    tx.put(
        "submission",
        &key,
        &json!({"signature":signature,"receipt":receipt}),
    )?;
    Ok(receipt)
}

pub(super) fn dispatch(tx: &Tx<'_>, a: &Access, method: &str, p: &Value) -> Result<Value> {
    let limit = p["limit"].as_u64().unwrap_or(50).clamp(1, 256) as usize;
    if method == "service.list_requests" {
        let mut items = vec![];
        let mut before = p["cursor"].as_i64().unwrap_or(i64::MAX);
        let owner = (a.role == "requester").then_some(a.owner.as_str());
        loop {
            let rows = tx.list(&a.scope, owner, before, limit as i64)?;
            if rows.is_empty() {
                return Ok(json!({"items":items,"next_cursor":null}));
            }
            for (cursor, r) in rows {
                before = cursor;
                if a.check(&r).is_ok() {
                    items.push(snapshot(&r, a))
                }
                if items.len() == limit {
                    return Ok(json!({"items":items,"next_cursor":cursor}));
                }
            }
        }
    }
    let id = text(p, "request_id")?;
    let mut r = tx.load(id)?;
    a.check(&r)?;
    match method {
        "service.get" => return Ok(snapshot(&r, a)),
        "service.files" => {
            let start = p["cursor"].as_u64().unwrap_or_default() as usize;
            let files = r["files"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|f| a.role != "approver" || f["kind"] != "input")
                .cloned()
                .collect::<Vec<_>>();
            let end = start.saturating_add(limit).min(files.len());
            return Ok(
                json!({"items":files.iter().skip(start).take(limit).map(metadata).collect::<Vec<_>>(),"next_cursor":(end<files.len()).then_some(end)}),
            );
        }
        "service.cancel" | "service.respond" | "service.acknowledge" => (),
        _ => return Err(err("method_not_found", "未知服务操作")),
    }
    let key = hash(&(id, &a.owner, &a.role, text(p, "command_id")?));
    let signature = hash(&(method, p));
    if let Some(saved) = tx.get("command", &key)? {
        if saved["signature"] != signature {
            return Err(err("idempotency_conflict", "命令键已使用"));
        }
        return Ok(saved["receipt"].clone());
    }
    match method {
        "service.cancel" => {
            a.requester()?;
            if !terminal(&r) && r["status"] != "cancelling" {
                let pending = r["interaction"].take();
                r["status"] = json!("cancelling");
                r["pending"] = json!("stopping");
                r["cancelled_by"] = json!(a.subject);
                tx.save(
                    &mut r,
                    "request.cancelling",
                    json!({"interaction_id":pending["interaction_id"],"reason":p["reason"]}),
                )?;
            }
        }
        "service.respond" => {
            let i = &r["interaction"].clone();
            if r["status"] != "waiting_interaction"
                || i["interaction_id"] != p["interaction_id"]
                || i["revision"] != p["revision"]
            {
                return Err(err("interaction_closed", "交互已关闭或版本已变化"));
            }
            if i["expires_at"].as_u64().is_some_and(|t| t <= now()) {
                return Err(err("interaction_expired", "待办已过期，不能继续签署"));
            }
            if !a.local
                && (i["role"] != a.role
                    || a.subject == r["subject"]
                    || (a.role == "approver"
                        && r["decisions"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|d| d["role"] == "reviewer" && d["subject"] == a.subject)))
            {
                return Err(denied());
            }
            require(
                i["actions"]
                    .as_array()
                    .is_some_and(|v| v.contains(&p["action"])),
                "不支持该动作",
            )?;
            if i["role"] == "approver" {
                require(i["data"]["sha256"] == p["sha256"], "送审稿摘要不匹配")?
            }
            DomainPackages::validate_service(&i["schema"], &p["answer"])?;
            let mut decision = json!({"interaction_id":i["interaction_id"],"revision":i["revision"],"action":p["action"],"subject":a.subject,"role":i["role"],
                "sha256":i["data"]["sha256"],"file_id":i["data"]["file_id"],"at":now(),"prompt_digest":hash(i),"answer_digest":hash(&p["answer"])});
            let prior = r["decisions"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| d["interaction_id"] == i["interaction_id"])
                .collect::<Vec<_>>();
            if prior.iter().any(|d| d["subject"] == a.subject) {
                return Err(err("interaction_closed", "已提交此决定"));
            }
            let remaining = i["quorum"]
                .as_u64()
                .unwrap_or(1)
                .saturating_sub(prior.len() as u64 + 1);
            r["decisions"]
                .as_array_mut()
                .unwrap()
                .push(decision.clone());
            tx.put(
                "response",
                &hash(&(&decision["interaction_id"], &a.subject)),
                &json!({"decision":decision,"answer":p["answer"],"prompt":i}),
            )?;
            if remaining > 0 && p["action"] == "approve" {
                r["interaction"]["remaining"] = json!(remaining);
                tx.save(
                    &mut r,
                    "message",
                    json!({"interaction_id":decision["interaction_id"],"remaining":remaining}),
                )?;
                let receipt = snapshot(&r, a);
                tx.put(
                    "command",
                    &key,
                    &json!({"signature":signature,"receipt":receipt}),
                )?;
                return Ok(receipt);
            }
            r["status"] = json!("running");
            r["interaction"] = Value::Null;
            decision["answer"] = p["answer"].clone();
            r["receipt"] = decision.clone();
            tx.save(
                &mut r,
                "interaction.resolved",
                json!({"interaction_id":decision["interaction_id"],"action":p["action"]}),
            )?;
        }
        _ => {
            a.requester()?;
            require(
                r["status"] == "completed"
                    && r["files"].as_array().unwrap().iter().any(|f| {
                        f["kind"] == "final"
                            && f["file_id"] == p["file_id"]
                            && f["reference"]["sha256"] == p["sha256"]
                            && f["reference"]["revision"] == p["revision"]
                    }),
                "交付版本或摘要不匹配",
            )?;
            if !r["acknowledged"].is_object() {
                r["acknowledged"] = json!({})
            }
            let file = text(p, "file_id")?;
            if r["acknowledged"][file].is_null() {
                r["acknowledged"][file] =
                    json!({"subject":a.subject,"sha256":p["sha256"],"at":now()});
                tx.save(&mut r, "delivery.acknowledged", json!({"file_id":file}))?;
            }
        }
    }
    let receipt = snapshot(&r, a);
    tx.put(
        "command",
        &key,
        &json!({"signature":signature,"receipt":receipt}),
    )?;
    Ok(receipt)
}

/// Short, owner-scoped resources (e.g. drafts). No RPC target is supplied by the caller.
pub(super) fn resource(
    tx: &Tx<'_>,
    a: &Access,
    method: &str,
    p: &Value,
    def: &Value,
) -> Result<Value> {
    let name = text(p, "resource")?;
    let schema = def["resources"].get(name).ok_or_else(denied)?;
    let key = hash(&(&a.owner, name, text(p, "target")?));
    let current = tx
        .get("resource", &key)?
        .unwrap_or_else(|| json!({"revision":0,"value":null}));
    if method == "service.query" {
        return Ok(current);
    }
    let command = hash(&(&a.owner, text(p, "command_id")?));
    if let Some(prior) = tx.get("resource_command", &command)? {
        if prior["digest"] != hash(p) {
            return Err(err("idempotency_conflict", "命令键已使用"));
        }
        return Ok(prior["receipt"].clone());
    }
    if p["expected_revision"] != current["revision"] {
        return Err(err("revision_conflict", "资源版本已变化"));
    }
    DomainPackages::validate_service(schema, &p["input"])?;
    let result = json!({"revision":current["revision"].as_u64().unwrap()+1,"value":p["input"]});
    tx.put("resource", &key, &result)?;
    tx.put(
        "resource_command",
        &command,
        &json!({"digest":hash(p),"receipt":result}),
    )?;
    Ok(result)
}
