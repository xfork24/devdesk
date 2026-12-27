//! Scheduling across explicit deployment grants. A scope owns one service;
//! tenant, project, and finally service rotate independently on each worker.
use super::*;
use std::{collections::VecDeque, thread, time::Instant};

#[derive(serde::Deserialize, serde::Serialize)]
pub(super) struct Policy {
    pub queue_limit: i64,
    pub concurrency: i64,
    pub retry_limit: u64,
}

pub(super) fn initialize(t: &mut Tx, cfg: &Value, control: bool) -> Outcome<()> {
    let redundant = cfg.get("mirror").is_some();
    let prior = t.get("meta", "redundant")?;
    if prior.is_null() && control {
        t.put("meta", "redundant", &json!(redundant), None)?;
    } else {
        checked(prior == redundant, "mirror_policy_mismatch")?;
    }
    if !control {
        return Ok(());
    }
    let mut p = json!({"concurrency":64,"queue_limit":1000,"retry_limit":8});
    for key in ["queue_limit", "concurrency", "retry_limit"] {
        if let Some(value) = cfg.get(key) {
            p[key] = value.clone();
        }
    }
    let chosen: Policy =
        serde_json::from_value(p.clone()).map_err(|_| "invalid_scheduler_policy")?;
    checked(
        (1..=65536).contains(&chosen.concurrency)
            && (1..=1_000_000).contains(&chosen.queue_limit)
            && chosen.retry_limit <= 100,
        "invalid_scheduler_policy",
    )?;
    let prior = t.get("meta", "scheduler")?;
    if prior.is_null() {
        t.put("meta", "scheduler", &p, None)
    } else {
        checked(p == prior, "scheduler_policy_mismatch")
    }
}
pub(super) fn policy(t: &mut Tx) -> Outcome<Policy> {
    serde_json::from_value(t.get("meta", "scheduler")?)
        .map_err(|_| "invalid_scheduler_policy".into())
}

type Service = Arc<Cluster>;
type Project = VecDeque<Service>;
type Tenant = VecDeque<Project>;
type Pool = VecDeque<Tenant>;

// Move only the selected prefix, not the entire partition, to the tail.
// An empty or temporarily unavailable service never monopolizes the worker.
fn take(pool: &mut Pool) -> Option<(Service, Value, Instant)> {
    for _ in 0..pool.len() {
        pool.rotate_left(1);
        let tenant = pool.back_mut()?;
        for _ in 0..tenant.len() {
            tenant.rotate_left(1);
            let project = tenant.back_mut()?;
            for _ in 0..project.len() {
                project.rotate_left(1);
                let service = project.back()?;
                if !node::usable(service) {
                    continue;
                }
                let asked = Instant::now();
                match worker::claim(service) {
                    Ok(Some(r)) => return Some((service.clone(), r, asked)),
                    Err(e) => eprintln!("claim: {e}"),
                    Ok(None) => (),
                }
            }
        }
    }
    None
}

pub(super) fn run(first: Service) -> Outcome<()> {
    let mut all = vec![first.clone()];
    if let Some(entries) = first.cfg.get("runtime_pool") {
        let entries = entries
            .as_array()
            .filter(|v| v.len() <= 63)
            .ok_or("invalid_runtime_pool")?;
        for file in entries {
            let path = file
                .as_str()
                .filter(|p| std::path::Path::new(p).is_absolute())
                .ok_or("invalid_pool_path")?;
            let c = Cluster::open_path(false, path)?;
            checked(
                c.cfg.get("runtime_pool").is_none() && c.cfg.get("tokens").is_none(),
                "invalid_pool_member",
            )?;
            all.push(Arc::new(c));
        }
    }
    node::watch(&all);
    let members = all.clone();
    let mut grouped = BTreeMap::<String, BTreeMap<String, Project>>::new();
    let mut seen = std::collections::BTreeSet::new();
    for c in all {
        let tenant = text(&c.cfg, "tenant")?.to_owned();
        let project = text(&c.cfg, "project_id")?.to_owned();
        checked(
            seen.insert((tenant.clone(), text(&c.cfg, "namespace")?.to_owned())),
            "duplicate_scope",
        )?;
        if c.cfg["managed_release"] == true {
            let member = c.clone();
            thread::spawn(move || {
                loop {
                    if let Err(e) = member.report() {
                        eprintln!("release report: {e}")
                    }
                    thread::sleep(Duration::from_secs(3))
                }
            });
            if !Arc::ptr_eq(&c, &first) {
                let extra = c.clone();
                thread::spawn(move || {
                    loop {
                        if let Err(e) = extra.warm() {
                            eprintln!("package refresh: {e}")
                        }
                        thread::sleep(Duration::from_secs(3))
                    }
                });
            }
        }
        grouped
            .entry(tenant)
            .or_default()
            .entry(project)
            .or_default()
            .push_back(c);
    }
    let mut pool: Pool = grouped
        .into_values()
        .map(|g| g.into_values().collect())
        .collect();
    while !lease::leaving() {
        if let Some((c, r, asked)) = take(&mut pool) {
            if let Err(e) = worker::execute(&c, r, asked) {
                eprintln!("request interrupted: {e}")
            }
            node::recheck();
        } else {
            thread::sleep(Duration::from_millis(150))
        }
    }
    members.iter().for_each(|c| node::left(c));
    Ok(())
}

fn signal_key(request: &str, step: u64, source: &str) -> String {
    hash(&("signal-v1", request, step, source))
}

/// The only source of a condition is its dedicated authenticated principal.
/// A callback cannot select a different participant, step or payload on replay.
pub(super) fn signal(c: &Cluster, a: &Value, p: &Value) -> Outcome<Value> {
    checked(
        a["role"] == "signal" && c.cfg["transaction_only"] != true,
        "denied",
    )?;
    let source = text(a, "principal")?;
    let rid = text(p, "request_id")?;
    let step = p["step"].as_u64().ok_or("invalid_step")?;
    let payload = p
        .get("fact")
        .filter(|v| v.is_object() && v.to_string().len() <= 16384)
        .ok_or("invalid_fact")?;
    c.authorized(a, |t| {
        let key = signal_key(rid, step, source);
        let existing = t.get("signal", &key)?;
        if !existing.is_null() {
            checked(existing["fact"] == *payload, "idempotency_conflict")?;
            return Ok(existing["receipt"].clone());
        }
        let mut r = t.get("request", rid)?;
        let waiting = r["status"] == "waiting_signals";
        if waiting {
            checked(
                r["barrier"]["step"] == step
                    && r["barrier"]["sources"]
                        .as_array()
                        .is_some_and(|v| v.contains(&a["principal"])),
                "stale",
            )?;
        } else {
            checked(
                matches!(r["status"].as_str(), Some("running" | "queued")) && r["step"] == step,
                "stale",
            )?;
        }
        let receipt = json!({"signal_id":key,"at":t.now});
        t.put(
            "signal",
            &key,
            &json!({"receipt":receipt,"fact":payload,"actor":credential(a)}),
            None,
        )?;
        if waiting && satisfied(t, &mut r)? {
            c.save(t, &mut r, "signals.resolved", Some(t.now))?;
        }
        Ok(receipt)
    })
}

fn satisfied(t: &mut Tx, r: &mut Value) -> Outcome<bool> {
    let b = &r["barrier"];
    let request = text(r, "id")?;
    let step = b["step"].as_u64().ok_or("invalid_step")?;
    let mut facts = vec![];
    for source in b["sources"].as_array().ok_or("invalid_barrier")? {
        let source = source.as_str().ok_or("invalid_source")?;
        let fact = t.get("signal", &signal_key(request, step, source))?;
        if fact.is_null() {
            return Ok(false);
        }
        facts.push(
            json!({"source":source,"fact":fact["fact"],"signal_id":fact["receipt"]["signal_id"]}),
        );
    }
    r["receipt"] = json!({"signals":facts});
    r["barrier"] = Value::Null;
    r["status"] = json!("queued");
    Ok(true)
}

pub(super) fn validate_sources(sources: &Value) -> Outcome<()> {
    let list = sources
        .as_array()
        .filter(|v| (1..=32).contains(&v.len()))
        .ok_or("invalid_barrier")?;
    let mut names = std::collections::BTreeSet::new();
    for name in list {
        let name = name
            .as_str()
            .filter(|v| !v.trim().is_empty() && v.len() <= 512)
            .ok_or("invalid_source")?;
        checked(names.insert(name), "duplicate_source")?;
    }
    Ok(())
}

pub(super) fn barrier(
    t: &mut Tx,
    r: &mut Value,
    sources: &Value,
) -> Outcome<(&'static str, Option<u64>)> {
    let step = r["step"]
        .as_u64()
        .and_then(|n| n.checked_sub(1))
        .ok_or("invalid_step")?;
    r["barrier"] = json!({"step":step,"sources":sources});
    r["wake_at"] = Value::Null;
    if satisfied(t, r)? {
        Ok(("signals.resolved", Some(t.now)))
    } else {
        r["status"] = json!("waiting_signals");
        Ok(("signals.required", None))
    }
}

pub(super) fn health(t: &mut Tx, node: &str) -> Outcome<Value> {
    let policy = policy(t)?;
    let active = t.active_requests()?;
    let counters = t.health()?;
    let mut alerts = vec![];
    if active >= policy.queue_limit {
        alerts.push("queue_full");
    }
    if counters["expired"].as_i64().unwrap_or_default() > 0 {
        alerts.push("expired_lease");
    }
    if counters["blocked"].as_i64().unwrap_or_default() > 0 {
        alerts.push("blocked_request");
    }
    if counters["oldest_archive_ms"].as_i64().unwrap_or_default() >= 30000 {
        alerts.push("archive_lag");
    }
    let (runtimes, faults) = node::health(t)?;
    alerts.extend(faults);
    Ok(
        json!({"node":node,"at":t.now,"limits":policy,"active":active,"counters":counters,"alerts":alerts,
            "runtimes":runtimes}),
    )
}
