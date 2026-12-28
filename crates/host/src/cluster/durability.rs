//! What people are told about the database behind a service: whether a crash of it can lose records
//! that were confirmed, and whether the manager that replaces a primary is in order.
use super::*;
use std::sync::{Mutex, PoisonError};

/// How often a process looks at a managed database although nobody asks it for anything.
pub(super) const LOOK: Duration = Duration::from_secs(5);
const OFF: &str = "durability_off";

/// Without `durability` a commit counts as confirmed as soon as one server has it.
pub(super) fn warnings(cfg: &Value) -> Vec<&'static str> {
    if cfg["durability"].is_null() {
        vec![OFF]
    } else {
        vec![]
    }
}
pub(super) fn warn(title: &str, cfg: &Value) {
    if !warnings(cfg).is_empty() {
        eprintln!(
            "{title}: {OFF}. No standby is named, so a crash of the database can lose requests that \
             were confirmed to their callers. Set `durability` in the deployment file"
        );
    }
}

/// Finds a new primary and says once when the database stops confirming and when it goes on.
pub(super) fn supervise(c: &Arc<Cluster>) -> Outcome<()> {
    /// By database, because all services in it stop and go on together.
    static STOPPED: Mutex<BTreeMap<String, (String, std::time::Instant)>> =
        Mutex::new(BTreeMap::new());
    let found = c.db.supervise().err();
    let key = hash(&(&c.cfg["database"], &c.cfg["durability"]));
    let mut stopped = STOPPED.lock().unwrap_or_else(PoisonError::into_inner);
    let before = stopped.get(&key).cloned();
    match (&before, found) {
        (Some((known, _)), Some(code)) if *known == code => {}
        (_, Some(code)) => {
            eprintln!("database: nothing is confirmed now: {code}");
            let since = before.map_or_else(std::time::Instant::now, |(_, since)| since);
            stopped.insert(key, (code, since));
        }
        (Some((_, since)), None) => {
            let time = since.elapsed().as_secs();
            eprintln!("database: confirms again after {time} s");
            stopped.remove(&key);
        }
        (None, None) => {}
    }
    Ok(())
}

/// Adds the state of the database, and an alert for everything that weakens it.
pub(super) fn health(c: &Cluster, health: &mut Value) -> Outcome<()> {
    let report = c.db.durability();
    let mut alerts = warnings(&c.cfg);
    if report["mode"] == "managed" {
        alerts.extend(weak(&report["manager"]));
    }
    health["alerts"]
        .as_array_mut()
        .ok_or("invalid_health")?
        .extend(alerts.into_iter().map(Value::from));
    health["database"] = report;
    Ok(())
}
fn weak(manager: &Value) -> Vec<&'static str> {
    if manager.is_null() {
        return vec!["manager_unreachable"];
    }
    let named = [
        // After a crash nobody may take over, or somebody who does not have everything.
        (manager["synchronous"] != true, "manager_not_synchronous"),
        // The manager gives up waiting for a standby. Nothing is confirmed meanwhile.
        (
            manager["synchronous"] == true && manager["strict"] != true,
            "manager_not_strict",
        ),
        (manager["paused"] == true, "manager_paused"),
        (manager["leader"].is_null(), "manager_without_leader"),
    ];
    named
        .into_iter()
        .filter_map(|(found, name)| found.then_some(name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manager_that_cannot_be_relied_on_is_named() {
        let good = json!({"leader":"a","synchronous":true,"strict":true,"paused":false});
        assert!(weak(&good).is_empty());
        assert_eq!(weak(&Value::Null), ["manager_unreachable"]);
        for (field, value, alert) in [
            ("synchronous", json!(false), "manager_not_synchronous"),
            ("strict", json!(false), "manager_not_strict"),
            ("paused", json!(true), "manager_paused"),
            ("leader", Value::Null, "manager_without_leader"),
        ] {
            let mut seen = good.clone();
            seen[field] = value;
            assert_eq!(weak(&seen), [alert]);
        }
    }

    #[test]
    fn only_a_deployment_without_a_standby_is_warned() {
        assert_eq!(warnings(&json!({})), [OFF]);
        assert!(warnings(&json!({"durability":{"system_id":"7"}})).is_empty());
    }
}
