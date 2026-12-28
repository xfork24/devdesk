//! Release decisions bind the current revision to one immutable snapshot.
//! No decision changes existing request pins, including during rollback.
use super::*;

pub(super) fn ready_node(s: &Value, node: &str, id: &str, now: u64) -> bool {
    let n = &s["nodes"][node];
    let package = &s["manifests"][id]["package_digest"];
    s["manifests"].get(id).is_some()
        && s["manifests"][id]["bindings"]
            .get("build")
            .is_none_or(|b| *b == n["build_digest"])
        && n["protocol"]
            .as_u64()
            .is_some_and(|p| p >= s["minimum_protocol"].as_u64().unwrap_or(1))
        && s["draining"][node] != true
        && n["at_ms"]
            .as_u64()
            .and_then(|at| now.checked_sub(at))
            .is_some_and(|age| age < SILENT_MS)
        && n["left"].is_null()
        && if n["packages"].is_object() {
            n["packages"][id] == *package
        } else {
            s["storage_protocol"] != 2
                && n["prepared"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|i| i == id))
        }
}

/// The releases that open requests are bound to.
fn pinned(s: &Value) -> BTreeSet<&str> {
    let bound = s["bound"].as_array().into_iter().flatten();
    bound.filter_map(Value::as_str).collect()
}

fn needed(s: &Value) -> BTreeSet<&str> {
    let mut ids = pinned(s);
    ids.extend(s["active"].as_str());
    ids.extend(s["canary"]["release_id"].as_str());
    ids
}

fn nodes<'a>(s: &'a Value, id: &str, now: u64) -> Vec<&'a str> {
    s["nodes"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .map(String::as_str)
        .filter(|node| ready_node(s, node, id, now))
        .collect()
}

pub(super) fn coverage<'a>(
    s: &Value,
    required: impl IntoIterator<Item = &'a str>,
    omit: Option<&str>,
    now: u64,
) -> Result<()> {
    for id in required {
        if !nodes(s, id, now).iter().any(|&node| Some(node) != omit) {
            return Err(format!("release_unavailable:{id}"));
        }
    }
    Ok(())
}

pub(super) fn status(s: &Value, now: u64) -> Value {
    let mut ready = json!({});
    for id in s["manifests"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
    {
        ready[id] = json!(nodes(s, id, now));
    }
    json!({"revision":revision(s),"source":s["source"], "active":s["active"],"canary":s["canary"],
        "available":coverage(s,needed(s),None,now).is_ok() && s["active"].is_string(),
        "minimum_protocol":s["minimum_protocol"].as_u64().unwrap_or(1),
        "storage_protocol":s["storage_protocol"].as_u64().unwrap_or(1),
        "nodes":s["nodes"],"draining":s["draining"],"ready":ready,"needed":needed(s),
        "decisions":s["decisions"],"manifests":s["manifests"],"improvements":s["improvements"],
        "evidence_cursor":s["evidence_cursor"]})
}

pub(super) fn decision(s: &mut Value, c: &Value, now: u64) -> Result<Value> {
    let id = text(c, "release_id")?;
    let op = text(c, "op")?;
    let approval = text(c, "approval")?;
    let receipt_key = hash(&(approval, &s["source"]));
    let fingerprint = hash(c);
    if let Some(saved) = s["decisions"].get(&receipt_key) {
        if saved["fingerprint"] != fingerprint {
            return Err("approval_already_used".into());
        }
        return Ok(saved.clone());
    }
    check_revision(s, c)?;
    let target = s["manifests"].get(id).ok_or("unknown_release")?;
    let next = revision(s).checked_add(1).ok_or("revision_exhausted")?;
    let percent = match c.get("percent") {
        None => 100,
        Some(v) => v
            .as_u64()
            .filter(|p| (1..=100).contains(p))
            .ok_or("invalid_percent")?,
    };
    let receipt = json!({"op":op,"revision":next,"release_id":id,"previous":s["active"],
        "percent":percent,"at_ms":now,"approval":approval,"approved_by":c["approved_by"],"scope":c["scope"],"fingerprint":fingerprint});
    if op == "reject" {
        if needed(s).contains(id) || s["published"][id] == true {
            return Err("release_in_use".into());
        }
        s["rejected"][id] = json!(true);
        remove_manifest(s, id)?;
    } else {
        if op == "rollback" && (s["published"][id] != true || percent != 100) {
            return Err("not_rollback_target".into());
        }
        if let Some(change) = s["improvements"].get(id)
            && op == "promote"
            && change["baseline"] != s["active"]
        {
            return Err("improvement_baseline_mismatch".into());
        }
        if let Some(active) = s["active"].as_str() {
            let baseline = &s["manifests"][active];
            let bindings = |key: &str| {
                s["manifests"][key]
                    .get("verified")
                    .or_else(|| s["legacy_bindings"].get(key))
            };
            if bindings(active) != bindings(id) {
                return Err("incompatible_verified_contract".into());
            }
            if baseline["protocol"]
                .as_u64()
                .ok_or("missing_protocol")?
                .abs_diff(target["protocol"].as_u64().ok_or("missing_protocol")?)
                > 1
            {
                return Err("incompatible_protocol".into());
            }
            // This runtime does not migrate outstanding business obligations.
            // Changing, dropping or first introducing one of these mappings
            // requires a separate, authorized migration of the deployment.
            for binding in [
                "data_contract",
                "business_key",
                "compensation_contract",
                "provider_contract",
            ] {
                if baseline["bindings"][binding] != target["bindings"][binding] {
                    return Err("incompatible_business_contract".into());
                }
            }
            // Both sides of a canary must satisfy the same public contract.
            if percent < 100 && (active == id || baseline["version"] != target["version"]) {
                return Err("canary_contract_changed".into());
            }
        } else if percent < 100 {
            return Err("canary_without_baseline".into());
        }
        // Rollback must be possible when the bad pool has disappeared.
        // Keep every outstanding pin covered, even after changing pointers.
        let mut required = if op == "rollback" {
            pinned(s)
        } else {
            needed(s)
        };
        required.insert(id);
        coverage(s, required, None, now)?;
        if percent == 100 {
            s["active"] = json!(id);
            s["canary"] = Value::Null;
            s["published"][id] = json!(true);
        } else {
            s["canary"] = json!({"release_id":id,"percent":percent});
        }
    }
    s["revision"] = json!(next);
    s["decisions"][receipt_key] = receipt.clone();
    Ok(receipt)
}

pub(super) fn drain(s: &mut Value, c: &Value, now: u64) -> Result<Value> {
    check_revision(s, c)?;
    let node = text(c, "node")?;
    if s["nodes"].get(node).is_none() {
        return Err("unknown_node".into());
    }
    let stopping = c["op"] == "drain";
    if stopping {
        coverage(s, needed(s), Some(node), now)?
    } else if let Some(active) = s["active"].as_str() {
        let mut resumed = s.clone();
        resumed["draining"][node] = json!(false);
        if !ready_node(&resumed, node, active, now) {
            return Err("node_not_upgraded".into());
        }
    }
    // Heartbeat can never clear this administrative marker.
    s["draining"][node] = json!(stopping);
    Ok(json!({"node":node,"draining":stopping,"revision":revision(s)}))
}

pub(super) fn retire(s: &mut Value, c: &Value) -> Result<Value> {
    check_revision(s, c)?;
    let id = text(c, "release_id")?;
    if needed(s).contains(id) {
        return Err("release_in_use".into());
    }
    remove_manifest(s, id)?;
    Ok(json!({"retired":id,"revision":revision(s)}))
}

// A restaged digest requires a fresh readiness statement.
fn remove_manifest(s: &mut Value, id: &str) -> Result<()> {
    s["manifests"]
        .as_object_mut()
        .and_then(|m| m.remove(id))
        .ok_or("unknown_release")?;
    if let Some(nodes) = s["nodes"].as_object_mut() {
        for node in nodes.values_mut() {
            if let Some(packages) = node["packages"].as_object_mut() {
                packages.remove(id);
            }
            if let Some(prepared) = node["prepared"].as_array_mut() {
                prepared.retain(|r| r != id);
            }
        }
    }
    Ok(())
}

/// Takes a node off the list that no longer reports. It decides nothing about the requests the node
/// worked on: their leases do. Should the process come back, it has to register again.
pub(super) fn remove_node(s: &mut Value, c: &Value, now: u64) -> Result<Value> {
    check_revision(s, c)?;
    let node = text(c, "node")?;
    let row = s["nodes"].get(node).ok_or("unknown_node")?;
    let last = row["at_ms"].as_u64().unwrap_or(0);
    if row["left"].is_null() && now.saturating_sub(last) < SILENT_MS {
        return Err("node_alive".into());
    }
    let receipt = json!({"node":node,"removed":true,"protocol":row["protocol"],
        "last_report_ms":last,"at_ms":now,"revision":revision(s)});
    forget(s, node);
    Ok(receipt)
}

fn forget(s: &mut Value, node: &str) {
    for part in ["nodes", "draining"] {
        if let Some(map) = s[part].as_object_mut() {
            map.remove(node);
        }
    }
}

/// The nodes whose last report is not later than `before`. The state no longer has them.
pub(super) fn expire(s: &mut Value, before: u64) -> Vec<String> {
    let gone: Vec<_> = (s["nodes"].as_object().into_iter().flatten())
        .filter(|(_, n)| n["at_ms"].as_u64().is_none_or(|at| at <= before))
        .map(|(name, _)| name.clone())
        .collect();
    gone.iter().for_each(|node| forget(s, node));
    gone
}

/// Whether a change of the floor has to wait for this node.
fn awaited(s: &Value, name: &str, node: &Value) -> bool {
    s["draining"][name] != true && node["left"].is_null()
}

/// A node that only fell silent does not count as gone. An administrator drains or removes it, or
/// the deployment says when it expires.
pub(super) fn raise_minimum(s: &mut Value, c: &Value, now: u64) -> Result<Value> {
    let approval = text(c, "approval")?;
    let key = hash(&(approval, &s["source"]));
    let fingerprint = hash(c);
    if let Some(saved) = s["decisions"].get(&key) {
        if saved["fingerprint"] != fingerprint {
            return Err("approval_already_used".into());
        }
        return Ok(saved.clone());
    }
    check_revision(s, c)?;
    let active = text(s, "active")?;
    let target = s["manifests"][active]["protocol"]
        .as_u64()
        .ok_or("missing_protocol")?;
    if c["protocol"] != target
        || s["minimum_protocol"].as_u64().unwrap_or(1).checked_add(1) != Some(target)
        || !s["canary"].is_null()
    {
        return Err("invalid_minimum".into());
    }
    coverage(s, needed(s), None, now)?;
    for (node, record) in s["nodes"].as_object().ok_or("missing_nodes")? {
        if awaited(s, node, record)
            && (record["protocol"].as_u64().is_none_or(|p| p < target)
                || !ready_node(s, node, active, now)
                || (s["manifests"][active]["verified"].is_object()
                    && (!digest(&record["build_digest"]) || !record["packages"].is_object()))
                || c["allowed_builds"]
                    .as_array()
                    .is_some_and(|builds| !builds.contains(&record["build_digest"])))
        {
            return Err("node_not_upgraded".into());
        }
    }
    let next = revision(s).checked_add(1).ok_or("revision_exhausted")?;
    let receipt = json!({"op":"raise_minimum","revision":next,"release_id":active,
        "minimum_protocol":target,"at_ms":now,"approval":approval,"approved_by":c["approved_by"],"scope":c["scope"],"fingerprint":fingerprint});
    s["revision"] = json!(next);
    s["minimum_protocol"] = json!(target);
    s["decisions"][key] = receipt.clone();
    Ok(receipt)
}

/// Drop the redundant v1 node-ready projection only after every surviving
/// worker has actually dual-written its verified package inventory.
pub(super) fn contract_storage(s: &mut Value, c: &Value, now: u64) -> Result<Value> {
    let approval = text(c, "approval")?;
    let key = hash(&(approval, &s["source"]));
    let fingerprint = hash(c);
    if let Some(saved) = s["decisions"].get(&key) {
        return if saved["fingerprint"] == fingerprint {
            Ok(saved.clone())
        } else {
            Err("approval_already_used".into())
        };
    }
    check_revision(s, c)?;
    if s["minimum_protocol"] != 2 || s["storage_protocol"] == 2 || !s["canary"].is_null() {
        return Err("storage_not_ready".into());
    }
    let active = text(s, "active")?;
    coverage(s, needed(s), None, now)?;
    for (node, record) in s["nodes"].as_object().ok_or("missing_nodes")? {
        if awaited(s, node, record)
            && (!ready_node(s, node, active, now)
                || !digest(&record["build_digest"])
                || !record["packages"].is_object())
        {
            return Err("node_not_upgraded".into());
        }
    }
    let next = revision(s).checked_add(1).ok_or("revision_exhausted")?;
    for record in s["nodes"]
        .as_object_mut()
        .ok_or("missing_nodes")?
        .values_mut()
    {
        record
            .as_object_mut()
            .ok_or("invalid_node")?
            .remove("prepared");
    }
    let receipt = json!({"op":"contract_storage","revision":next,"storage_protocol":2,"at_ms":now,
        "approval":approval,"fingerprint":fingerprint,"approved_by":c["approved_by"],"scope":c["scope"]});
    s["revision"] = json!(next);
    s["storage_protocol"] = json!(2);
    s["decisions"][key] = receipt.clone();
    Ok(receipt)
}
