//! What people are told about the database behind a service: whether a crash of it can lose records
//! that were confirmed, and whether the manager that replaces a primary is in order.
use super::*;
use std::sync::{Mutex, PoisonError};

/// How often a process looks at a managed database although nobody asks it for anything.
pub(super) const LOOK: Duration = Duration::from_secs(5);
const OFF: &str = "durability_off";
const UNNAMED: &str = "No standby is named, so a crash of the database can lose requests that were \
     confirmed to their callers. Set `durability` in the deployment file";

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
        journal::write(
            Warn,
            "database.durability_off",
            json!({"service":title,"message":UNNAMED}),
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
            journal::failed(Error, "database.unconfirmed", &code, json!({}));
            let since = before.map_or_else(std::time::Instant::now, |(_, since)| since);
            stopped.insert(key, (code, since));
        }
        (Some((_, since)), None) => {
            let seconds = since.elapsed().as_secs();
            journal::write(Info, "database.confirmed", json!({"seconds":seconds}));
            stopped.remove(&key);
        }
        (None, None) => {}
    }
    Ok(())
}

/// Adds the state of the database, and an alert for everything that weakens it. All of it is known
/// already, because `supervise` asks the manager outside of every transaction.
pub(super) fn health(c: &Cluster, health: &mut Value) -> Outcome<()> {
    let report = c.db.durability();
    let mut found = warnings(&c.cfg);
    if report["mode"] == "managed" {
        found.extend(weak(&report["manager"]));
    }
    alerts::add(health, found.into_iter().map(Value::from).collect())?;
    health["database"] = report;
    Ok(())
}
/// Reason and message of such an alert.
pub(super) fn reason(alert: &str, database: &Value) -> Option<(&'static str, String)> {
    let manager = &database["manager"];
    let reason = match alert {
        OFF => return Some(("no_standby_named", UNNAMED.into())),
        "manager_unreachable" => "no_member_answers",
        "manager_without_leader" => "leader_lock_free",
        "manager_not_synchronous" => "synchronous_mode",
        "manager_not_strict" => "synchronous_mode_strict",
        "manager_paused" => "pause",
        _ => return None,
    };
    let message = format!(
        "timeline {}, primary {}, {} members of the manager answer",
        database["timeline"],
        manager["leader"].as_str().unwrap_or("unknown"),
        manager["answering"].as_u64().unwrap_or(0)
    );
    Some((reason, message))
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
            let (reason, message) = reason(alert, &json!({"timeline":3,"manager":seen})).unwrap();
            assert!(
                !reason.is_empty() && message.starts_with("timeline 3"),
                "{message}"
            );
        }
    }

    #[test]
    fn only_a_deployment_without_a_standby_is_warned() {
        assert_eq!(warnings(&json!({})), [OFF]);
        assert!(
            reason(OFF, &Value::Null).is_some() && reason("queue_full", &Value::Null).is_none()
        );
        assert!(warnings(&json!({"durability":{"system_id":"7"}})).is_empty());
    }
}
