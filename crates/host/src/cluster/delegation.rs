//! An explicit capability for delegating computation to a different package.
//! The caller alone owns business writes. The child is confined to pure steps.
//! A stop arriving before delivery leaves a tombstone at the target.
use super::*;
/// A deployment this one may delegate to. A database of its own may be away without harm to the
/// caller: only the delegations wait.
pub(super) struct Peer {
    plan: deployment::Plan,
    open: std::sync::Mutex<Option<Arc<Cluster>>>,
}
impl Peer {
    fn get(&self) -> Outcome<Arc<Cluster>> {
        let mut open = self.open.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(known) = &*open {
            return Ok(known.clone());
        }
        let new = Arc::new(self.plan.open()?);
        *open = Some(new.clone());
        Ok(new)
    }
}
pub(super) type Peers = BTreeMap<String, Arc<Peer>>;

pub(super) fn peers(cfg: &Value) -> Outcome<Peers> {
    let mut peers = Peers::new();
    let Some(deps) = cfg.get("dependencies") else {
        return Ok(peers);
    };
    let scope = hash(&(&cfg["namespace"], &cfg["tenant"]));
    for (service, grant) in deps
        .as_object()
        .filter(|v| v.len() <= 16)
        .ok_or("invalid_delegations")?
    {
        let file = text(&cfg["delegate_files"], service)?;
        checked(
            std::path::Path::new(file).is_absolute(),
            "invalid_delegation_path",
        )?;
        let plan = deployment::Plan::new(deployment::Role::Peer, &private_config(file)?, 1)?;
        let to = plan.cfg();
        let permission = &to["delegators"][&scope];
        checked(
            to["service"] == *service
                && to["tenant"] == cfg["tenant"]
                && to["version"] == grant["version"]
                && to["project_id"] == grant["project_id"]
                && to["namespace"] == grant["namespace"]
                && to["digest"] == grant["digest"]
                && to["managed_release"] != true
                && to["transaction_only"] != true
                && permission["service"] == cfg["service"]
                && permission["project_id"] == cfg["project_id"]
                && permission["compute"] == true
                && to["tokens"].is_null()
                && !to["webhook"].is_object()
                && to["namespace"] != cfg["namespace"],
            "delegation_denied",
        )?;
        if grant["transport"] == "local" {
            checked(
                cfg["database"] == to["database"] && cfg["durability"] == to["durability"],
                "wrong_database",
            )?;
        } else {
            checked(grant["transport"] == "outbox", "invalid_transport")?;
        }
        let open = Default::default();
        peers.insert(service.to_owned(), Arc::new(Peer { plan, open }));
    }
    Ok(peers)
}

/// A child in the same database is created together with the step of its parent.
pub(super) fn connect(cfg: &Value, peers: &Peers) -> Outcome<()> {
    for (service, peer) in peers {
        if cfg["dependencies"][service]["transport"] == "local" {
            peer.get()?;
        }
    }
    Ok(())
}

pub(super) fn begin(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    e: &Value,
) -> Outcome<(&'static str, Option<u64>)> {
    let service = text(e, "service")?;
    let peer = c.peers.get(service).ok_or("delegation_denied")?;
    let grant = &c.cfg["dependencies"][service];
    checked(
        r["dependency_digest"] == hash(&c.cfg["dependencies"])
            && e["version"] == grant["version"]
            && r["delegated"].is_null()
            && r["delegating"].is_null()
            && e["budget"] == 1
            && e["call_revision"] == 1
            && e["interaction_mode"] == "none"
            && e.get("files")
                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
        "delegation_denied",
    )?;
    let key = hash(&(
        "delegate/v1",
        &c.cfg["tenant"],
        &c.cfg["namespace"],
        &r["id"],
        text(e, "call_key")?,
        &e["call_revision"],
    ));
    checked(t.get("delegation", &key)?.is_null(), "duplicate_child")?;
    let mut job = json!({"key":key,"parent":r["id"],"service":service,"input":e["input"],
        "call_key":e["call_key"],"grant":hash(grant),"stop":false});
    if grant["transport"] == "local" {
        let peer = peer.get()?;
        let child = t.in_scope(&peer.db, |child| deliver(&peer, child, &job))?;
        job["child"] = child["request_id"].clone();
    }
    r["delegating"] = json!(key);
    r["status"] = json!("waiting_child");
    r["receipt"] = Value::Null;
    t.put("delegation", &key, &job, Some(t.now))?;
    Ok(("delegation.required", None))
}
fn deliver(peer: &Cluster, t: &mut Tx, job: &Value) -> Outcome<Value> {
    let key = text(job, "key")?;
    let mut inbox = t.get("delegate_in", key)?;
    let sig = hash(&(&job["input"], &job["grant"], &job["parent"]));
    if inbox.is_null() {
        inbox = json!({"signature":sig,"stopped":false});
    }
    checked(inbox["signature"] == sig, "delegation_conflict")?;
    if job["stop"] == true {
        inbox["stopped"] = json!(true);
    }
    if inbox["request_id"].is_null() && inbox["stopped"] != true {
        let p = json!({"request_key":key,"input":job["input"],"service":peer.cfg["service"],
            "version":peer.cfg["version"],"project_id":peer.cfg["project_id"]});
        let accepted = peer.admit(t, &format!("delegate-{key}"), &p, Some(job))?;
        inbox["request_id"] = accepted["request_id"].clone();
    }
    if inbox["answer"].is_object() {
        // The child was reduced to its archive.
        return Ok(inbox["answer"].clone());
    }
    t.put("delegate_in", key, &inbox, None)?;
    let Some(rid) = inbox["request_id"].as_str() else {
        return Ok(json!({"status":"cancelled"}));
    };
    let mut r = t.get("request", rid)?;
    checked(r["delegated"] == key, "delegation_conflict")?;
    if inbox["stopped"] == true && !terminal(&r) {
        r["status"] = json!("cancelled");
        peer.save(t, &mut r, "request.cancelled", None)?;
    }
    Ok(
        json!({"request_id":rid,"status":r["status"],"result":r["result"],
        "error":r["error"],"revision":r["revision"]}),
    )
}
pub(super) fn stopping(t: &mut Tx, r: &mut Value) -> Outcome<()> {
    if let Some(k) = r["delegating"].as_str() {
        let mut job = t.get("delegation", k)?;
        checked(job["parent"] == r["id"], "missing_child")?;
        job["stop"] = json!(true);
        t.put("delegation", k, &job, Some(t.now))?;
        r["status"] = json!("cancelling");
    }
    Ok(())
}
/// The job as it may be sent now, or `None` when it changed meanwhile. A parent that lost its
/// permission asks its child to stop.
fn sendable(c: &Cluster, t: &mut Tx, job: &Value) -> Outcome<Option<Value>> {
    let key = text(job, "key")?;
    let mut parent = t.get("request", text(job, "parent")?)?;
    if t.get("delegation", key)? != *job {
        return Ok(None);
    }
    checked(
        parent["delegating"] == job["key"] && job["settled"].is_null(),
        "stale_parent",
    )?;
    if job["stop"] != true
        && let Err(reason) = admission::recheck(c, &parent, t.now)
    {
        parent["status"] = json!("cancelling");
        parent["error"] = json!({"code":reason});
        c.save(t, &mut parent, "delegation.withdrawn", None)?;
        let stopped = t.get("delegation", key)?;
        checked(stopped["stop"] == true, "missing_stop")?;
        return Ok(Some(stopped));
    }
    Ok(Some(job.clone()))
}

/// Hands the end of the child to its parent.
fn settle(c: &Cluster, t: &mut Tx, job: &Value, done: &Value) -> Outcome<()> {
    let k = text(job, "key")?;
    let mut parent = t.get("request", text(job, "parent")?)?;
    checked(parent["delegating"] == k, "stale_parent")?;
    let mut ack = job.clone();
    ack["settled"] = done.clone();
    ack["responsibility"] = parent["id"].clone();
    t.put("delegation", k, &ack, None)?;
    kernel::failure::resolved(&mut parent);
    parent["delegating"] = Value::Null;
    parent["delegations"][k] = json!({"child":done["request_id"],"revision":done["revision"],
        "effects":[],"owner":parent["id"],"receipt":hash(done)});
    if job["stop"] == true {
        parent["status"] = json!("cancelled");
        return c.save(t, &mut parent, "request.cancelled", None);
    }
    if done["status"] != "completed" {
        parent["status"] = json!("failed");
        parent["error"] = json!({"code":"delegate_not_completed","service":job["service"],
            "status":done["status"],"cause":done["error"],"message":"委托的服务没有完成本请求"});
        return c.save(t, &mut parent, "request.failed", None);
    }
    parent["receipt"] = json!({"status":"completed","call_key":job["call_key"],"call_revision":1,
        "result":done["result"]});
    parent["status"] = json!("queued");
    c.save(t, &mut parent, "delegation.accepted", Some(t.now))
}

/// Returns whether the parent may go on.
fn advance(c: &Cluster, job: &Value) -> Outcome<bool> {
    let Some(job) = c.db.shared(|t| sendable(c, t, job))? else {
        return Ok(false);
    };
    let k = text(&job, "key")?;
    let name = text(&job, "service")?;
    let peer = c.peers.get(name).ok_or("missing_peer")?.get()?;
    checked(
        hash(&c.cfg["dependencies"][name]) == job["grant"],
        "delegation_changed",
    )?;
    let answer = peer.db.limited(|t| deliver(&peer, t, &job))?;
    c.db.shared(|t| {
        let mut parent = t.get("request", text(&job, "parent")?)?;
        if t.get("delegation", k)? != job {
            return Ok(true);
        }
        if terminal(&answer) {
            settle(c, t, &job, &answer)?;
            return Ok(true);
        }
        let mut waiting = job.clone();
        if let Some(row) = waiting.as_object_mut()
            && row.remove("errors").is_some()
        {
            row.remove("last_error");
            kernel::failure::resolved(&mut parent);
            c.save(t, &mut parent, "child.progress", None)?;
        }
        t.put("delegation", k, &waiting, Some(t.now + 350))?;
        Ok(false)
    })
}

/// The job keeps its reason and its parent shows it. Nothing else waits for it.
fn postpone(c: &Cluster, t: &mut Tx, job: &Value, code: &str) -> Outcome<()> {
    let mut parent = t.get("request", text(job, "parent")?)?;
    if !coordination::postpone(c, t, "delegation", text(job, "key")?, code, 350, 22_400)? {
        return Ok(());
    }
    if parent["delegating"] != job["key"] {
        return Ok(());
    }
    parent["last_step_error"] = json!({"code":code,"step":parent["step"],"retryable":true,
        "service":job["service"],"message":"委托给其他服务的工作暂时没有送达，稍后自动重试"});
    c.save(t, &mut parent, "effect.deferred", None)
}

pub(super) fn poll(c: &Cluster) -> Outcome<bool> {
    let mut moved = false;
    for job in c.db.read(|t| t.ready("delegation"))? {
        match advance(c, &job) {
            Ok(done) => moved |= done,
            Err(code) => {
                let _about = c.about(job["parent"].as_str());
                let to = json!({"delegate":job["service"]});
                journal::failed(Warn, "delegation.failed", &code, to);
                c.db.shared(|t| postpone(c, t, &job, &code))?;
            }
        }
    }
    Ok(moved)
}
