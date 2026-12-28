//! The alerts of a service: which number raises which of them, and for each one where it happens,
//! which requests it concerns and why.
use super::*;
mod push;
pub(super) use push::jobs;

/// `(alert, counter)`. One that reaches 1 raises the alert.
const COUNTED: &[(&str, &str)] = &[
    ("settlement_review", "disputed"),
    ("approval_overdue", "approval_overdue"),
    ("model_overdue", "model_overdue"),
    ("tool_approval_overdue", "tool_approval_overdue"),
    ("rollback_overdue", "rollback_overdue"),
    // A step that keeps meeting the same obstacle never ends by itself, so somebody is told.
    ("step_retrying", "retrying"),
    ("peer_unreachable", "delegation_errors"),
    ("archive_failing", "archive_errors"),
    ("object_degraded", "missing_replicas"),
    ("compensation_failed", "compensation_failed"),
    ("transaction_blocked", "transaction_blocked"),
    ("outcome_unconfirmed", "outcome_unconfirmed"),
    ("webhook_dead", "webhook_dead"),
    ("stalled", "stalled"),
];
/// Raised by a time or by another query. Their requests are found under this name.
const FOUND: &[(&str, &str)] = &[
    ("transaction_overdue", "transaction_overdue"),
    ("expired_lease", "expired"),
    ("blocked_request", "blocked"),
    ("archive_lag", "archive_late"),
];
/// After so many failed attempts somebody has to look at the receiver of the alerts itself.
const DEAF: u64 = 3;

/// The alerts that follow from the counters of `health`.
pub(super) fn raise(health: &mut Value, threshold: i64) -> Outcome<()> {
    let progress = &health["progress"];
    let many = |counter: &str| progress[counter].as_i64().unwrap_or(0);
    let mut raised: Vec<_> = COUNTED
        .iter()
        .filter(|(_, counter)| many(counter) > 0)
        .map(|(alert, _)| json!(alert))
        .collect();
    if many("oldest_transaction_ms") >= threshold {
        raised.push(json!("transaction_overdue"));
    }
    add(health, raised)
}
pub(super) fn add(health: &mut Value, raised: Vec<Value>) -> Outcome<()> {
    let alerts = health["alerts"].as_array_mut().ok_or("invalid_health")?;
    alerts.extend(raised);
    Ok(())
}

/// What the store still has to send, and whether it gets there.
pub(super) fn outgoing(t: &mut Tx, health: &mut Value) -> Outcome<()> {
    let (mut webhooks, notices) = t.outgoing()?;
    webhooks["dead"] = health["progress"]["webhook_dead"].clone();
    health["webhooks"] = webhooks;
    if notices["attempts"].as_u64().is_some_and(|n| n >= DEAF) {
        add(health, vec![json!("alert_undelivered")])?;
    }
    health["alert_delivery"] = notices;
    Ok(())
}

/// One alert with its reason. `requests` names a few of them, and `count` says how many there are.
struct Detail<'a> {
    alert: &'a str,
    /// What the alert is about, if there may be several of the same name.
    subject: Option<&'a str>,
    node: Value,
    reason: Value,
    message: Value,
    found: Value,
}
impl<'a> Detail<'a> {
    fn new(alert: &'a str, reason: impl Into<Value>, found: Value) -> Self {
        Self {
            alert,
            subject: None,
            node: Value::Null,
            reason: reason.into(),
            message: Value::Null,
            found,
        }
    }
    fn shown(self, reporter: &str) -> Value {
        let first = &self.found["requests"][0];
        let known = |value: Value, other: &Value, last: &str| match (value, other) {
            (Value::Null, Value::Null) => json!(last),
            (Value::Null, other) => other.clone(),
            (value, _) => value,
        };
        let requests = self.found["requests"].as_array().cloned();
        let mut row = json!({"alert":self.alert,"reported_by":reporter,
            "node":known(self.node, &first["node"], reporter),
            "reason":known(self.reason, &first["reason"], self.alert),
            "count":self.found["count"].as_u64().unwrap_or(0),
            "requests":requests.unwrap_or_default()});
        if let Some(subject) = self.subject {
            row["subject"] = json!(subject);
        }
        if !self.message.is_null() {
            row["message"] = self.message;
        }
        row
    }
}

/// Requests that a part of `health` names already.
fn listed<'a>(rows: impl Iterator<Item = &'a Value>, count: &Value) -> Value {
    let rows = rows.map(|row| json!({"request_id":row["request_id"],"reason":row["code"]}));
    let rows: Vec<_> = rows.collect();
    json!({"count":count.as_u64().unwrap_or(rows.len() as u64),"requests":rows})
}

/// Alerts with several subjects, and those whose explanation is in `health` itself.
fn special<'a>(t: &mut Tx, health: &'a Value, alert: &'a str) -> Outcome<Vec<Detail<'a>>> {
    let list = |value: &'a Value| value.as_array().map(Vec::as_slice).unwrap_or_default();
    let nothing = || json!({"count":0,"requests":[]});
    let broken = list(&health["runtimes"])
        .iter()
        .filter(|n| n["usable"] == false);
    let agents = &health["agents"];
    Ok(match alert {
        "node_unusable" => broken
            .map(|node| {
                let name = node["node"].as_str().unwrap_or_default();
                Ok(Detail {
                    subject: Some(name),
                    node: node["node"].clone(),
                    message: node["message"].clone(),
                    ..Detail::new(alert, node["code"].clone(), t.found_at(name)?)
                })
            })
            .collect::<Outcome<_>>()?,
        "no_usable_node" => {
            let first = broken.into_iter().next().unwrap_or(&Value::Null);
            vec![Detail {
                node: first["node"].clone(),
                message: first["message"].clone(),
                ..Detail::new(alert, first["code"].clone(), t.found("queued", 0)?)
            }]
        }
        "queue_full" => {
            let mut found = t.found("queued", 0)?;
            found["count"] = health["active"].clone();
            vec![Detail::new(alert, "queue_limit", found)]
        }
        "agent_turn_unresolved" => {
            let rows = list(&agents["unresolved"]).iter();
            let found = listed(rows, &agents["unresolved_total"]);
            vec![Detail::new(alert, alert, found)]
        }
        "agent_model_failing" => {
            let often = |row: &&Value| row["times"].as_u64().unwrap_or(0) > 2;
            let rows: Vec<_> = list(&agents["set_back"]).iter().filter(often).collect();
            vec![Detail::new(
                alert,
                Value::Null,
                listed(rows.into_iter(), &Value::Null),
            )]
        }
        "configuration_differs" => list(&health["differing"])
            .iter()
            .map(|row| {
                let fields = list(&row["fields"]).iter().filter_map(Value::as_str);
                Detail {
                    subject: row["node"].as_str(),
                    node: row["node"].clone(),
                    message: json!(fields.collect::<Vec<_>>().join(", ")),
                    ..Detail::new(alert, alert, nothing())
                }
            })
            .collect(),
        "alert_undelivered" => vec![Detail {
            message: health["alert_delivery"]["last_error"].clone(),
            ..Detail::new(alert, "receiver_unreachable", nothing())
        }],
        _ => vec![match durability::reason(alert, &health["database"]) {
            Some((reason, message)) => Detail {
                message: json!(message),
                ..Detail::new(alert, reason, nothing())
            },
            None => Detail::new(alert, alert, nothing()),
        }],
    })
}

/// Explains every alert in `health`. Without an alert it asks the store nothing.
pub(super) fn explain(c: &Cluster, t: &mut Tx, health: &mut Value) -> Outcome<()> {
    let threshold = kernel::policy::time(&t.policy.rules, "stall_ms") as i64;
    let mut names: Vec<_> = health["alerts"].as_array().cloned().unwrap_or_default();
    names.dedup();
    let mut details = vec![];
    for name in names.iter().filter_map(Value::as_str) {
        let known = COUNTED
            .iter()
            .chain(FOUND)
            .find(|(alert, _)| *alert == name);
        let found = match known {
            Some((_, counter)) => {
                vec![Detail::new(name, Value::Null, t.found(counter, threshold)?)]
            }
            None => special(t, health, name)?,
        };
        details.extend(found.into_iter().map(|detail| detail.shown(&c.node)));
    }
    health["alert_details"] = json!(details);
    Ok(())
}

/// The other services of this Control that cannot be used now, as `members` found them.
pub(super) fn unavailable(c: &Cluster, missing: &[Value], health: &mut Value) {
    if missing.is_empty() {
        return;
    }
    let details = missing.iter().map(|row| {
        let detail = Detail {
            subject: row["alias"].as_str(),
            message: row["service"].clone(),
            ..Detail::new(
                "service_unavailable",
                row["reason"].clone(),
                json!({"count":0,"requests":[]}),
            )
        };
        detail.shown(&c.node)
    });
    if let Some(known) = health["alert_details"].as_array_mut() {
        known.extend(details);
    }
    if let Some(alerts) = health["alerts"].as_array_mut() {
        alerts.push(json!("service_unavailable"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alert_always_has_a_node_and_a_reason() {
        let found = json!({"count":7,"requests":[{"request_id":"R1","node":"control-2","reason":"object_io"}]});
        let shown = Detail::new("archive_failing", Value::Null, found).shown("control-1");
        assert_eq!(
            (&shown["node"], &shown["reason"]),
            (&json!("control-2"), &json!("object_io"))
        );
        assert_eq!(
            (&shown["count"], &shown["reported_by"]),
            (&json!(7), &json!("control-1"))
        );
        let empty = json!({"count":0,"requests":[]});
        let shown = Detail::new("group_limits_differ", Value::Null, empty).shown("control-1");
        assert_eq!(
            (&shown["node"], &shown["reason"]),
            (&json!("control-1"), &json!("group_limits_differ"))
        );
        assert!(shown.get("subject").is_none() && shown.get("message").is_none());
    }

    #[test]
    fn a_write_that_waits_for_a_person_is_not_a_late_agent() {
        let mut health = json!({"alerts":[],"progress":{"tool_approval_overdue":1,"model_overdue":0,
            "oldest_transaction_ms":500}});
        raise(&mut health, 1_000).unwrap();
        assert_eq!(health["alerts"], json!(["tool_approval_overdue"]));
        health["progress"]["oldest_transaction_ms"] = json!(1_000);
        health["alerts"] = json!([]);
        raise(&mut health, 1_000).unwrap();
        assert_eq!(
            health["alerts"],
            json!(["tool_approval_overdue", "transaction_overdue"])
        );
    }
}
