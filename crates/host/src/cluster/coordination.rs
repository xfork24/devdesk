//! Stable merchant claims, deployment limits and bounded locality.
use super::*;

/// Who owns the business identities. It is settled before anything else is written.
pub(super) fn arbitrate(t: &mut Tx, cfg: &Value, control: bool) -> Outcome<()> {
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
    // Opting an existing scope into arbitration without its historical keys must fail closed. An
    // offline import supplies this attestation.
    let new = t.get("meta", "coordination")?.is_null();
    if new && control && !shared.is_null() && t.has_records("request")? {
        checked(
            t.get("meta", "imported_space")? == shared["space"],
            "arbitration_backfill_required",
        )?;
    }
    Ok(())
}

/// The groups of the scope, and who writes for this generation.
pub(super) fn initialize(t: &mut Tx, cfg: &Value, control: bool) -> Outcome<()> {
    let policy = t.policy.clone();
    for (group, limits) in groups(cfg, &policy.rules["limits"])? {
        // A group agrees on its limits when a scope joins it. Afterwards each has its own rules.
        if t.get("quota_membership", &group)? != *limits {
            t.quota_group(&group, limits, control)?;
        }
    }
    if !cfg["durability"].is_null() {
        let generation = text(cfg, "generation")?;
        let actual = hash(&writer(&cfg["durability"]));
        let pin = t.get("writer_pin", generation)?;
        if (pin.is_null() || taken_over(t, cfg, &pin)?) && control {
            t.put("writer_pin", generation, &json!(actual), None)?;
        } else {
            checked(pin == actual, "writer_pin_changed")?;
        }
    }
    Ok(())
}

/// What the pin of a generation is made of. With a manager the timeline and the standby change, and
/// so do the addresses of its members.
fn writer(durability: &Value) -> Value {
    let manager = &durability["manager"];
    if manager.is_null() {
        return durability.clone();
    }
    json!({"system_id":durability["system_id"],
        "manager":{"kind":manager["kind"],"cluster":manager["cluster"]}})
}
/// A deployment that named its timeline and its standby itself is handed to a manager. That needs
/// no new generation as long as the server is still the one the file named.
fn taken_over(t: &mut Tx, cfg: &Value, pin: &Value) -> Outcome<bool> {
    let durability = &cfg["durability"];
    if durability["manager"].is_null() {
        return Ok(false);
    }
    let (timeline, standby) = t.writer()?;
    let named = json!({"system_id":durability["system_id"],"timeline":timeline,"standby":standby});
    Ok(*pin == hash(&named))
}

/// The groups in which the scope has limits.
fn groups<'a>(cfg: &Value, limits: &'a Value) -> Outcome<BTreeMap<String, &'a Value>> {
    let mut result = BTreeMap::new();
    if limits.is_null() {
        return Ok(result);
    }
    kernel::policy::limits(limits).map_err(|e| e.code)?;
    let tenant = text(cfg, "tenant")?;
    let project = text(cfg, "project_id")?;
    for (level, limits) in limits.as_object().ok_or("invalid_limits")? {
        let group = match level.as_str() {
            "tenant" => hash(&("tenant", tenant)),
            "project" => hash(&("project", tenant, project)),
            _ => hash(&("service", tenant, project, text(cfg, "service")?)),
        };
        result.insert(group, limits);
    }
    Ok(result)
}
/// Declares new limits for the groups of the scope and leaves those it has none for any more.
pub(super) fn regroup(t: &mut Tx, cfg: &Value, limits: &Value) -> Outcome<()> {
    let policy = t.policy.clone();
    let none = json!({});
    let mut changed = groups(cfg, &policy.rules["limits"])?;
    changed.values_mut().for_each(|limits| *limits = &none);
    changed.extend(groups(cfg, limits)?);
    for (group, limits) in changed {
        t.quota_change(&group, limits)?;
    }
    Ok(())
}
pub(super) fn capacity(t: &mut Tx, cfg: &Value, meter: &str, delta: u64) -> Outcome<()> {
    let policy = t.policy.clone();
    for (group, limits) in groups(cfg, &policy.rules["limits"])? {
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
/// What a request was accepted with. The later rules are for later requests.
pub(super) fn allowance<'a>(rules: &'a Value, r: &'a Value) -> &'a Value {
    if r["allowance"].is_object() {
        &r["allowance"]
    } else {
        &rules["accepted_before"]
    }
}
pub(super) fn stall(rules: &Value, r: &Value) -> u64 {
    let field = if r["round"].is_object() {
        "agent_stall_ms"
    } else {
        "stall_ms"
    };
    kernel::policy::time(allowance(rules, r), field)
}
/// When somebody is told that nobody has answered yet.
pub(super) fn warning(rules: &Value, r: &Value) -> u64 {
    // An agent whose write waits for a person is not late.
    let asked = kernel::tool::calls::waiting(&r["round"]);
    let given = if r["status"] == "waiting_agent" && !asked {
        &allowance(rules, r)["agent_stall_ms"]
    } else {
        return kernel::policy::time(rules, "approval_warning_ms");
    };
    given
        .as_u64()
        .unwrap_or(1_800_000)
        .clamp(100, 2_592_000_000)
}
/// A running step got further. What comes next may take `limit`, its own time limit, even where
/// that is longer than a silent step may take.
pub(super) fn advanced(t: &mut Tx, r: &Value, limit: u64) -> Outcome<()> {
    let id = text(r, "id")?;
    let mut live = t.get("request", id)?;
    live["progress_at"] = json!(t.now);
    live["progress_deadline"] = json!(t.now + stall(&t.policy.rules, &live).max(limit));
    let due = live["until"].as_u64();
    t.put("request", id, &live, due)
}
pub(super) fn progress(c: &Cluster, t: &mut Tx) -> Outcome<Value> {
    let policy = t.policy.clone();
    let threshold = kernel::policy::time(&policy.rules, "stall_ms") as i64;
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
    let mut noticed = vec![];
    let differing = policy::differing(t)?;
    if !differing.is_empty() {
        noticed.push("configuration_differs");
    }
    health["differing"] = json!(differing);
    let groups: Vec<_> = groups(&c.cfg, &policy.rules["limits"])?
        .into_keys()
        .collect();
    if !groups.is_empty() && t.quota_differs(&groups)? {
        // Every scope of the group applies its own limits to what all of them use.
        noticed.push("group_limits_differ");
    }
    health["alerts"]
        .as_array_mut()
        .ok_or("invalid_health")?
        .extend(noticed.into_iter().map(Value::from));
    health["policy"] = json!({"revision":policy.revision});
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
