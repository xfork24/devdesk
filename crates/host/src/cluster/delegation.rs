//! An explicit capability for delegating computation to a different package.
//! The caller alone owns business writes. The child is confined to pure steps.
//! A stop arriving before delivery leaves a tombstone at the target.
use super::*;
pub(super) type Peers = BTreeMap<String, Box<Cluster>>;
pub(super) fn open(cfg: &Value) -> Outcome<Peers> {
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
        let peer = Cluster::open_peer(file)?;
        let to = &peer.cfg;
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
        peers.insert(service.to_owned(), Box::new(peer));
    }
    Ok(peers)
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
        let child = t.in_scope(&peer.db, |child| deliver(peer, child, &job))?;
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
    Ok(json!({"request_id":rid,"status":r["status"],"result":r["result"],"revision":r["revision"]}))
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
fn poll(c: &Cluster) -> Outcome<bool> {
    let Some(job) = c.db.write(|t| {
        let Some(mut job) = t.ready("delegation")?.into_iter().next() else {
            return Ok(None);
        };
        let mut parent = t.get("request", text(&job, "parent")?)?;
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
            job = t.get("delegation", text(&job, "key")?)?;
            checked(job["stop"] == true, "missing_stop")?;
        }
        Ok(Some(job))
    })?
    else {
        return Ok(false);
    };
    let k = text(&job, "key")?;
    let name = text(&job, "service")?;
    let peer = c.peers.get(name).ok_or("missing_peer")?;
    checked(
        hash(&c.cfg["dependencies"][name]) == job["grant"],
        "delegation_changed",
    )?;
    let result = peer.db.write(|t| deliver(peer, t, &job));
    c.db.write(|t|{
        if t.get("delegation",k)?!=job {return Ok(true)}
        let mut parent=t.get("request",text(&job,"parent")?)?;
        checked(parent["delegating"]==k,"stale_parent")?;
        let done=match result{
            Ok(ref result) if terminal(result)=>result,
            ref attempt=>{
                let mut retry=job.clone();
                let errors=if attempt.is_err(){job["errors"].as_u64().unwrap_or(0).saturating_add(1)}else{0};
                retry["errors"]=json!(errors);
                t.put("delegation",k,&retry,Some(t.now+350*(1<<errors.min(6))))?;
                return Ok(false)
            }
        };
        let mut ack=job.clone();
        ack["settled"]=done.clone();
        ack["responsibility"]=parent["id"].clone();
        t.put("delegation",k,&ack,None)?;
        parent["delegating"]=Value::Null;
        parent["delegations"][k]=json!({"child":done["request_id"],"revision":done["revision"],
            "effects":[],"owner":parent["id"],"receipt":hash(done)});
        if job["stop"]==true || done["status"]!="completed" {
            let (status,event)=if job["stop"]==true {("cancelled","request.cancelled")}else{("failed","request.failed")};
            parent["status"]=json!(status);
            c.save(t,&mut parent,event,None)?;
        }else{
            parent["receipt"]=json!({"status":"completed","call_key":job["call_key"],"call_revision":1,"result":done["result"]});
            parent["status"]=json!("queued");
            c.save(t,&mut parent,"delegation.accepted",Some(t.now))?;
        }
        Ok(true)
    })
}
pub(super) fn start(c: Arc<Cluster>) {
    if c.peers.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        while !lease::leaving() {
            match poll(&c) {
                Ok(true) => continue,
                Err(e) => eprintln!("delegation: {e}"),
                _ => (),
            }
            std::thread::sleep(Duration::from_millis(150))
        }
    });
}
