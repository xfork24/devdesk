//! Stable merchant claims, deployment limits and bounded locality.
use super::*;

pub(super) fn initialize(t: &mut Tx, cfg: &Value, control: bool) -> Outcome<()> {
    let shared = &cfg["arbitration"];
    let imported = t.get("meta", "imported_space")?;
    checked(
        imported.is_null() || imported == shared["space"],
        "arbitration_required",
    )?;
    if !shared.is_null() {
        t.check_authority(text(shared, "system_id")?, text(shared, "database")?)?;
        text(shared, "space")?;
        checked(cfg["transaction_only"] != true, "shared_requires_service")?;
        checked(
            shared["targets"]
                .as_array()
                .is_some_and(|a| !a.is_empty() && a.iter().all(Value::is_string)),
            "missing_target_grants",
        )?;
    }
    let identity = hash(&(
        shared,
        &cfg["limits"],
        &cfg["dependencies"],
        &cfg["delegators"],
        &cfg["durability"]["system_id"],
        &cfg["locality_ms"],
        &cfg["stall_ms"],
        &cfg["agent_stall_ms"],
        &cfg["approval_warning_ms"],
        &cfg["paused"],
    ));
    let existing = t.get("meta", "coordination")?;
    if existing.is_null() && control {
        // Opting an existing scope into arbitration without its historical keys
        // must fail closed. An offline import supplies this attestation.
        if !shared.is_null() && t.has_records("request")? {
            checked(
                t.get("meta", "imported_space")? == shared["space"],
                "arbitration_backfill_required",
            )?;
        }
        t.put("meta", "coordination", &json!(identity), None)?;
    } else {
        checked(existing == identity, "coordination_mismatch")?;
    }
    if cfg["limits"].is_object() {
        for (group, limits) in groups(cfg)? {
            t.quota_group(&group, limits, control)?;
        }
    } else {
        checked(cfg.get("limits").is_none(), "invalid_limits")?;
    }
    if !cfg["durability"].is_null() {
        let generation = text(cfg, "generation")?;
        let actual = hash(&cfg["durability"]);
        let pin = t.get("writer_pin", generation)?;
        if pin.is_null() && control {
            t.put("writer_pin", generation, &json!(actual), None)?;
        } else {
            checked(pin == actual, "writer_pin_changed")?;
        }
    }
    if control && cfg["control_policy"].is_object() {
        let mut policy = json!([
            cfg["tokens"],
            &cfg["webhook"],
            &cfg["transaction_targets"],
            target_identities(cfg)?,
            &cfg["agents"],
            &cfg["control_policy"],
            &cfg["trusted_keys"],
            &cfg["authorized_digests"],
            &cfg["dependencies"],
            &cfg["digest"],
            cfg["revoked_digests"]
        ]);
        // Preserve the legacy pin only if none of the new inputs are set.
        let extra = [
            "capability_snapshot",
            "internal_services",
            "agent_providers",
            "require_execution_v1",
            "strict_trust",
            "managed_release",
            "recovery_only",
        ];
        if extra.iter().any(|k| cfg.get(*k).is_some()) {
            let values = policy.as_array_mut().ok_or("invalid_control_policy")?;
            values.extend(extra.map(|k| cfg[k].clone()));
        }
        let actual = hash(&policy);
        let pinned = t.get("meta", "control_policy")?;
        if pinned.is_null() {
            t.put("meta", "control_policy", &json!(actual), None)?;
        } else {
            checked(pinned == actual, "control_policy_drift")?;
        }
    } else if control {
        checked(
            t.get("meta", "control_policy")?.is_null(),
            "control_policy_required",
        )?;
    }
    Ok(())
}

/// The pin holds who the targets are, so that a renewed certificate is no new policy.
fn target_identities(cfg: &Value) -> Outcome<Value> {
    let Some(routes) = cfg["saga_targets"].as_object() else {
        return Ok(Value::Null);
    };
    let identities = routes
        .iter()
        .map(|(name, route)| Ok((name.clone(), saga::identity(route)?)))
        .collect::<Outcome<serde_json::Map<_, _>>>()?;
    Ok(Value::Object(identities))
}

fn groups(cfg: &Value) -> Outcome<BTreeMap<String, &Value>> {
    let mut result = BTreeMap::new();
    let tenant = text(cfg, "tenant")?;
    let project = text(cfg, "project_id")?;
    for (level, limits) in cfg["limits"].as_object().ok_or("invalid_limits")? {
        let group = match level.as_str() {
            "tenant" => hash(&("tenant", tenant)),
            "project" => hash(&("project", tenant, project)),
            "service" => hash(&("service", tenant, project, text(cfg, "service")?)),
            _ => return Err("invalid_limits".into()),
        };
        checked(
            limits.as_object().is_some_and(|l| {
                !l.is_empty()
                    && l.iter().all(|(k, v)| {
                        matches!(k.as_str(), "queue" | "bytes" | "running" | "micros")
                            && v.as_u64().is_some()
                    })
            }),
            "invalid_limits",
        )?;
        result.insert(group, limits);
    }
    Ok(result)
}
pub(super) fn capacity(t: &mut Tx, cfg: &Value, meter: &str, delta: u64) -> Outcome<()> {
    if cfg["limits"].is_null() {
        return Ok(());
    }
    for (group, limits) in groups(cfg)? {
        if let Some(limit) = limits[meter].as_u64() {
            t.quota_group(&group, limits, false)?;
            checked(
                t.quota_usage(&group, meter)?
                    .checked_add(delta)
                    .is_some_and(|n| n <= limit),
                "group_limit",
            )?;
        }
    }
    Ok(())
}
pub(super) fn occupy(
    c: &Cluster,
    t: &mut Tx,
    r: &Value,
    commands: &[(Value, String)],
) -> Outcome<()> {
    let a = &c.cfg["arbitration"];
    if a.is_null() {
        return Ok(());
    }
    let space = text(a, "space")?;
    let mut claims = BTreeMap::new();
    for (cmd, legacy) in commands {
        let spec = &cmd["spec"];
        if spec["reverse"].is_string() {
            continue;
        }
        checked(
            a["targets"]
                .as_array()
                .is_some_and(|v| v.contains(&spec["target"])),
            "target_not_granted",
        )?;
        let op = text(spec, "key")?;
        let owner = hash(&(&r["id"], op));
        for key in [legacy.as_str(), op] {
            checked(!key.is_empty(), "missing_business_key")?;
            let alias = hash(&("occupation/v1", space, key));
            if let Some(prior) = claims.insert(alias, owner.clone()) {
                checked(prior == owner, "alias_conflict")?;
            }
        }
    }
    for (key, owner) in claims {
        t.occupy(&key, &owner)?;
    }
    Ok(())
}

/// The next request for this node, held by the transaction, and whether a lost wake was seen.
pub(super) fn take(
    c: &Cluster,
    t: &mut Tx,
    prepared: Option<&[String]>,
) -> Outcome<(Option<Value>, bool)> {
    let w = c.cfg["locality_ms"].as_u64().unwrap_or(0).min(2000);
    let host = c.cfg["host_id"].as_str().unwrap_or(&c.node);
    let (r, missing) = t.claimable(prepared, &c.node, host, w as i64)?;
    if w > 0 && r.is_some() {
        t.put("idle", &c.node, &json!({"host":host,"until":0}), None)?;
    }
    Ok((r, missing))
}
/// How long the word of a node that it waits for work counts. If the node dies meanwhile, its
/// requests go to others after `locality_ms`.
pub(super) const WAITS: Duration = Duration::from_secs(60);
pub(super) fn waits(c: &Cluster, waits: bool) -> Outcome<()> {
    if c.cfg["locality_ms"].as_u64().unwrap_or(0) == 0 {
        return Ok(());
    }
    let host = c.cfg["host_id"].as_str().unwrap_or(&c.node);
    c.db.shared(|t| {
        let until = if waits {
            t.now + WAITS.as_millis() as u64
        } else {
            0
        };
        t.put("idle", &c.node, &json!({"host":host,"until":until}), None)
    })
}
/// Whether the declared groups allow one more running request.
pub(super) fn admits(c: &Cluster, t: &mut Tx) -> Outcome<bool> {
    match capacity(t, &c.cfg, "running", 1) {
        Err(code) if code == "group_limit" => Ok(false),
        done => done.map(|()| true),
    }
}
/// A background job that failed keeps its reason and waits longer each time, so that the jobs
/// behind it go on. Returns whether the reason is new.
pub(super) fn postpone(
    t: &mut Tx,
    kind: &str,
    key: &str,
    code: &str,
    first: u64,
    cap: u64,
) -> Outcome<bool> {
    if kind != "delegation" {
        // The key of these jobs is their request. A delegation comes with its parent held.
        t.get("request", key)?;
    }
    let mut job = t.get(kind, key)?;
    if job["settled"].is_object() || job["sha256"].is_string() {
        return Ok(false);
    }
    let errors = job["errors"].as_u64().unwrap_or(0);
    let known = job["last_error"] == code;
    job["errors"] = json!(errors.saturating_add(1));
    job["last_error"] = json!(code);
    let pause = (first << errors.min(20)).min(cap);
    t.put(kind, key, &job, Some(t.now + pause))?;
    Ok(!known)
}
pub(super) fn stall(cfg: &Value, r: &Value) -> u64 {
    let key = if r["round"].is_object() {
        "agent_stall_ms"
    } else {
        "stall_ms"
    };
    cfg[key]
        .as_u64()
        .unwrap_or(if key == "stall_ms" { 300000 } else { 1800000 })
        .clamp(100, 86400000)
}
/// A running step got further. What comes next may take `limit`, its own time limit, even where
/// that is longer than a silent step may take.
pub(super) fn advanced(c: &Cluster, t: &mut Tx, r: &Value, limit: u64) -> Outcome<()> {
    let id = text(r, "id")?;
    let mut live = t.get("request", id)?;
    live["progress_at"] = json!(t.now);
    live["progress_deadline"] = json!(t.now + stall(&c.cfg, &live).max(limit));
    let due = live["until"].as_u64();
    t.put("request", id, &live, due)
}
pub(super) fn progress(c: &Cluster, t: &mut Tx) -> Outcome<Value> {
    let threshold = c.cfg["stall_ms"]
        .as_i64()
        .unwrap_or(300000)
        .clamp(100, 86400000);
    let mut health = scheduling::health(t, &c.node)?;
    health["progress"] = t.stale_progress(threshold)?;
    health["failing_jobs"] = t.failing_jobs()?;
    let blocked: Vec<_> = t
        .blocked()?
        .iter()
        .filter_map(|r| {
            let handling = kernel::handling::shown(r, false);
            handling.is_object().then(|| {
                json!({"request_id":r["id"],"revision":r["revision"],"since":r["progress_at"],
                    "handling":handling})
            })
        })
        .collect();
    health["blocked_requests"] = json!(blocked);
    if health["progress"]["stalled"] != 0 {
        health["alerts"]
            .as_array_mut()
            .ok_or("invalid_health")?
            .push(json!("stalled"));
    }
    for (counter, alert, min) in [
        ("oldest_transaction_ms", "transaction_overdue", threshold),
        ("disputed", "settlement_review", 1),
        ("approval_overdue", "approval_overdue", 1),
        ("model_overdue", "model_overdue", 1),
        // A step that keeps meeting the same obstacle never ends by itself, so somebody is told.
        ("retrying", "step_retrying", 1),
        ("delegation_errors", "peer_unreachable", 1),
        ("archive_errors", "archive_failing", 1),
        ("missing_replicas", "object_degraded", 1),
        ("compensation_failed", "compensation_failed", 1),
        ("transaction_blocked", "transaction_blocked", 1),
        ("outcome_unconfirmed", "outcome_unconfirmed", 1),
    ] {
        if health["progress"][counter].as_i64().unwrap_or(0) >= min {
            health["alerts"]
                .as_array_mut()
                .ok_or("invalid_health")?
                .push(json!(alert));
        }
    }
    let retention = t.retention()?;
    if !retention::Policy::is_active(&c.cfg, &retention)? {
        // This Control was given another policy than the scope has.
        health["alerts"]
            .as_array_mut()
            .ok_or("invalid_health")?
            .push(json!("retention_policy_mismatch"));
    }
    health["retention"] = retention;
    health["admission"] = t.get("meta", "admission")?;
    health["digest"] = c.cfg["digest"].clone();
    health["generation"] = c.cfg["generation"].clone();
    health["target"] = t.peek("meta", "release")?["active"].clone();
    Ok(health)
}
