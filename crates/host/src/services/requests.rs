use super::*;
use devdesk_core::service_runtime as kernel;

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
fn offered(r: &Value) -> impl Iterator<Item = &Value> {
    let files = r["files"].as_array().into_iter().flatten();
    files.filter(|f| kernel::offered(r, f))
}
pub(super) fn signer(role: &str) -> bool {
    matches!(
        role,
        "approver" | "developer_authorizer" | "release_approver"
    )
}
fn snapshot(r: &Value, a: &Access) -> Value {
    let mut value = json!({"request_id":r["id"],"cursor":r["revision"],"files":offered(r).map(metadata).collect::<Vec<_>>()});
    for k in [
        "input",
        "project_id",
        "service",
        "version",
        "status",
        "interaction_mode",
        "branches",
        "revision",
        "interaction",
        "result",
        "error",
        "last_step_error",
        "acknowledged",
        "digest",
        "created_at",
        "decisions",
        "pending",
        "effects",
    ] {
        value[k] = r[k].clone();
    }
    value["progress"] = kernel::progress(r);
    value["handling"] = kernel::handling::shown(r, true);
    if a.role == "requester"
        && r["trial_materials"].is_array()
        && std::env::var_os("DEVDESK_ISOLATED_TRIAL").is_some()
    {
        value["trial_materials"] = r["trial_materials"].clone();
    }
    if signer(&a.role) {
        value["input"] = Value::Null;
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
    if tx.get("retired_submission", &key)?.is_some() {
        return Err(err(
            "idempotency_conflict",
            "已归档的业务请求键不可重复使用",
        ));
    }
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
    approval::admit(a, &p["input"])?;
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
        "organization":a.organization,"root_request_id":id,"chain":[project],"calls":[],"remaining_budget":64,
        "deadline":now()+7*86400*1000,"revision":0,"step":0,"interaction_mode":mode,"input":p["input"],"files":files,"decisions":[],"effects":[],"jobs":[],"workflows":[]});
    // Freeze the context on admission. Replaying an older request must not
    // change its worker input (including a pending effect's digest).
    if let Some(context) = kernel::requester_context(&r, text(&r, "scope")?) {
        r["worker_context"] = context;
    }
    if !devdesk_core::service_runtime::capability::declaration(def).is_null() {
        let (current, _, all) = w.domain_packages()?.service_catalog(project)?;
        require(current == digest, "受理时领域包已改变")?;
        r["dependencies_digest"] = operations::admit(&r, &all)?;
    }
    release::bind_request(tx, a, &mut r)?;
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

#[test]
fn a_requester_context_binds_owner_and_submission_time_only() {
    let context = |r: &Value| kernel::requester_context(r, r["scope"].as_str().unwrap());
    let mut request = json!({
        "scope":"a", "owner":"user1", "created_at":42,
        "input":{"requester_id":"forged", "created_at":99}
    });
    assert_eq!(context(&request), None);
    request["contract"] = json!({"operations":{"read":{"effect":"state_get"}}});
    let original = context(&request).unwrap();
    assert_eq!(original["created_at"], 42);
    assert_eq!(original.as_object().unwrap().len(), 2);
    assert_eq!(original["requester_id"].as_str().unwrap().len(), 64);
    request["created_at"] = json!(43);
    request["input"] = Value::Null;
    let identity = |r: &Value| context(r).unwrap()["requester_id"].clone();
    assert_eq!(identity(&request), original["requester_id"]);
    request["scope"] = json!("b");
    assert_ne!(identity(&request), original["requester_id"]);
    request["scope"] = json!("a");
    request["owner"] = json!("user2");
    assert_ne!(identity(&request), original["requester_id"]);
}

/// Where a person signs. The link carries no authority: opening it needs a Host session,
/// and the decision is recorded under that session's subject with `assurance: host_session`.
/// It names the request so the domain's own page can open it (`service_id`, `service_request`
/// are the route parameters its pages read).
fn interaction_link(w: &Workspace, a: &Access, r: &Value) -> Result<Value> {
    a.requester()?;
    let interaction = &r["interaction"];
    let role = interaction["role"].as_str().unwrap_or_default();
    require(
        r["status"] == "waiting_interaction" && signer(role),
        "当前没有待人签署的交互",
    )?;
    let project = text(r, "project_id")?;
    let (domain, _) = w
        .domain_packages()?
        .project_binding(project)?
        .ok_or_else(|| err("domain_inactive", "项目没有启用领域"))?;
    let service = text(r, "service")?;
    let version = r["version"].as_u64().ok_or_else(invalid)?;
    let id = text(r, "id")?;
    Ok(json!({
        "request_id":id,"interaction_id":interaction["interaction_id"],
        "revision":interaction["revision"],"role":role,
        "path":link_path(project, &domain, service, version, id)?,
        "needs":"host_session"
    }))
}

/// The Host route that opens one request. Every part is a plain identifier, so nothing
/// needs escaping, and anything else is refused rather than quoted.
pub(super) fn link_path(
    project: &str,
    domain: &str,
    service: &str,
    version: u64,
    id: &str,
) -> Result<String> {
    let safe = |value: &str| {
        !value.is_empty()
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
    };
    require(
        [project, domain, service, id].into_iter().all(safe),
        "链接参数包含不安全字符",
    )?;
    Ok(format!(
        "/?project_id={project}&domain={domain}&service_id={service}&service_version={version}&service_request={id}"
    ))
}

fn visible_request(tx: &Tx<'_>, a: &Access, id: &str, method: &str) -> Result<Value> {
    let r = tx.load(id)?;
    a.check(&r)?;
    // Local audit access is intentionally separate from the operator's
    // authority to answer, cancel or adopt through the workflow outbox.
    if r["controller_ticket"].is_string()
        || (r["parent_request_id"].is_string()
            && tx
                .get("controller", text(&r, "root_request_id")?)?
                .is_some()
            && !matches!(method, "service.get" | "service.files"))
    {
        return Err(denied());
    }
    Ok(r)
}

/// Polling normally needs just a snapshot. Only a missing pilot receipt
/// requires a new writer transaction, which repeats every authorization check.
pub(super) fn poll(tx: &Tx<'_>, a: &Access, p: &Value) -> Result<Option<Value>> {
    let r = visible_request(tx, a, text(p, "request_id")?, "service.get")?;
    if release::needs_readback(tx, a, &r)? {
        return Ok(None);
    }
    Ok(Some(snapshot(&r, a)))
}

pub(super) fn dispatch(
    tx: &Tx<'_>,
    w: &Workspace,
    a: &Access,
    method: &str,
    p: &Value,
) -> Result<Value> {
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
                if r["controller_ticket"].is_null() && a.check(&r).is_ok() {
                    items.push(snapshot(&r, a))
                }
                if items.len() == limit {
                    return Ok(json!({"items":items,"next_cursor":cursor}));
                }
            }
        }
    }
    let id = text(p, "request_id")?;
    let mut r = visible_request(tx, a, id, method)?;
    match method {
        "service.get" => {
            release::readback(tx, a, &r)?;
            return Ok(snapshot(&r, a));
        }
        "service.files" => {
            let start = p["cursor"].as_u64().unwrap_or_default() as usize;
            let files = offered(&r)
                .filter(|f| !signer(&a.role) || f["kind"] != "input")
                .cloned()
                .collect::<Vec<_>>();
            let end = start.saturating_add(limit).min(files.len());
            return Ok(
                json!({"items":files.iter().skip(start).take(limit).map(metadata).collect::<Vec<_>>(),"next_cursor":(end<files.len()).then_some(end)}),
            );
        }
        "service.interaction_link" => return interaction_link(w, a, &r),
        "service.cancel" | "service.respond" | "service.acknowledge" | "service.resolve" => (),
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
                calls::cancel(tx, &mut r, &a.subject, &p["reason"])?;
            }
        }
        "service.resolve" => resolve(tx, a, &mut r, p)?,
        "service.respond" => routing::respond(tx, w, &mut r, a, p)?,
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

/// The operator of this Host ends or resumes a request that does not go on by itself.
fn resolve(tx: &Tx<'_>, a: &Access, r: &mut Value, p: &Value) -> Result<()> {
    use kernel::handling::{self, Move};
    if !a.local {
        return Err(denied());
    }
    if terminal(r) || p["revision"] != r["revision"] {
        return Err(err(
            "revision_conflict",
            "请求在此期间已改变，请刷新后再处置",
        ));
    }
    let reason = p["reason"].as_str().unwrap_or_default();
    match p["action"].as_str().and_then(Move::parse) {
        Some(Move::Resume) => {
            handling::resume(r, &a.subject, reason, now())?;
            let id = text(r, "id")?.to_owned();
            tx.save(r, "message", json!({"resolved":"resume"}))?;
            tx.defer(&id, now())
        }
        Some(Move::Cancel) => {
            handling::note(r, Move::Cancel, &a.subject, reason, Value::Null, now())?;
            calls::cancel(tx, r, &a.subject, &json!(reason))
        }
        _ => Err(invalid()),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A client reads a request the same way from a development Host and from a cluster.
    #[test]
    fn both_hosts_show_whom_a_request_waits_for() {
        let access = Access {
            organization: None,
            subject: "u".into(),
            owner: "u".into(),
            role: "requester".into(),
            scope: "s".into(),
            source: "test".into(),
            local: true,
        };
        let awaiting = json!({"from":"requester","question":"以哪张表为准？",
            "answer_at":"team","where":"领域接入团队的主管页"});
        let row = |status: &str| {
            json!({"id":"r","revision":3,"status":status,"files":[],"contract":{},
                "progress":{"stage":"等待申请人答复","awaiting":awaiting}})
        };
        let shown = |row: &Value| {
            let own = snapshot(row, &access)["progress"].clone();
            assert_eq!(own, crate::cluster::request_view(row)["progress"]);
            own
        };
        assert_eq!(shown(&row("waiting_time"))["awaiting"], awaiting);
        let ended = shown(&row("cancelled"));
        assert_eq!(ended, json!({"stage":"等待申请人答复"}));
    }
}
