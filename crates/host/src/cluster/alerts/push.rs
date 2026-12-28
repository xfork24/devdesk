//! Tells a receiver outside when an alert begins and when it is over. The state and the messages
//! are rows of the scope, so several Controls send each message once, and a message that cannot be
//! delivered waits there until it can.
use super::*;
use devdesk_adapters::outbound_http::Client;
use kernel::alerts::{pause_ms, track};

const LOOK: Duration = Duration::from_secs(5);
/// The one that sends has this long. A connection gives up much earlier.
const SENDING_MS: u64 = 60_000;
const NOTICE: &str = "alert_notice";

/// `alerts` of a deployment file. Without `url` the receiver is the one of `webhook`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    url: Option<String>,
    secret: Option<String>,
    /// The receiver may have an address of the own network.
    #[serde(default)]
    private: bool,
    /// The certificate authority of a private receiver.
    ca: Option<std::path::PathBuf>,
}

struct Receiver {
    url: String,
    secret: String,
    client: Client,
}
impl Receiver {
    fn of(cfg: &Value) -> Outcome<Option<Self>> {
        let Some(value) = cfg.get("alerts") else {
            return Ok(None);
        };
        let wrong = |why: &str| format!("invalid_alerts: {why}");
        // The message of serde may repeat a value, and one of the values is a secret.
        let given: Settings = serde_json::from_value(value.clone())
            .map_err(|_| wrong("expected url, secret, private and ca"))?;
        let hook = &cfg["webhook"];
        let (url, secret) = match (given.url, given.secret) {
            (Some(url), Some(secret)) => (url, secret),
            (None, None) if !hook.is_null() => (
                text(hook, "url")?.to_owned(),
                text(hook, "secret")?.to_owned(),
            ),
            _ => return Err(wrong("url and secret belong together, or webhook has them")),
        };
        if secret.len() < 32 {
            return Err(wrong("a secret has at least 32 characters"));
        }
        let ca = given.ca.map(std::fs::read).transpose();
        let ca = ca.map_err(|_| wrong("ca cannot be read"))?;
        let client = if given.private {
            Client::inside(ca.as_deref())
        } else if ca.is_some() {
            return Err(wrong("ca is for a private receiver"));
        } else {
            Client::strict()
        };
        let client = client.map_err(|error| wrong(&error.message))?;
        client.accepts(&url).map_err(|why| wrong(&why.describe()))?;
        Ok(Some(Self {
            url,
            secret,
            client,
        }))
    }
}

/// `others`: the services beside this one in the same Control.
pub(in crate::cluster) fn jobs(
    c: &Arc<Cluster>,
    others: Vec<Arc<members::Slot>>,
) -> Outcome<Vec<background::Job>> {
    let Some(receiver) = Receiver::of(&c.cfg)? else {
        return Ok(vec![]);
    };
    let pause = Duration::from_millis(500);
    Ok(vec![
        background::Job::every(c, "alerts", LOOK, move |c| look(c, &others)),
        background::Job::when(c, "alert delivery", &[NOTICE], pause, move |c| {
            send(c, &receiver)
        }),
    ])
}

/// Compares what is wrong now with what is known, and writes only what changes.
fn look(c: &Cluster, others: &[Arc<members::Slot>]) -> Outcome<()> {
    let mut health = c.db.read(|t| scrape::standing(c, t))?;
    members::away(c, others, &mut health);
    let found: Vec<_> = health["alert_details"]
        .as_array()
        .into_iter()
        .flatten()
        // It ends when its receiver is back, and then it is no news any more.
        .filter(|alert| alert["alert"] != "alert_undelivered")
        .cloned()
        .collect();
    let known = |t: &mut Tx| -> Outcome<BTreeMap<String, Value>> {
        Ok(t.all("alert")?.into_iter().collect())
    };
    let steps = c.db.read(|t| Ok(track(&known(t)?, &found, t.now)))?;
    if steps.is_empty() {
        return Ok(());
    }
    let told = c.db.shared(|t| {
        t.turn("alerts")?;
        let mut told = vec![];
        for step in track(&known(t)?, &found, t.now) {
            t.put("alert", &step.key, &step.row, None)?;
            if let Some(notice) = step.notice {
                told.push(queue(c, t, &step.key, notice)?);
            }
        }
        Ok(told)
    })?;
    for notice in told {
        let _about = c.about(notice["requests"][0]["request_id"].as_str());
        let begins = notice["type"] == "alert.started";
        let (level, event) = if begins {
            (Warn, "alert.started")
        } else {
            (Info, "alert.ended")
        };
        let fields = json!({"alert":notice["alert"],"subject":notice["subject"],
            "at_node":notice["node"],"code":notice["reason"],"count":notice["count"]});
        journal::write(level, event, fields);
    }
    Ok(())
}

/// The same state has the same identity in every attempt and in every Control.
fn identity(c: &Cluster, key: &str, notice: &Value, kind: &str) -> String {
    let scope = (&c.cfg["tenant"], &c.cfg["namespace"], &c.title);
    hash(&("alert/v1", scope, key, &notice["started_at"], kind))
}

fn queue(c: &Cluster, t: &mut Tx, key: &str, mut notice: Value) -> Outcome<Value> {
    let kind = text(&notice, "type")?.to_owned();
    let id = identity(c, key, &notice, &kind);
    if kind == "alert.ended" {
        // The receiver must not hear of the end first.
        notice["after"] = json!(identity(c, key, &notice, "alert.started"));
    }
    notice["id"] = json!(id);
    let mut row = notice.clone();
    row["at"] = json!(t.now);
    row["attempt"] = json!(0);
    t.put(NOTICE, &id, &row, Some(t.now))?;
    Ok(notice)
}

fn payload(c: &Cluster, row: &Value) -> Value {
    let mut body = json!({"tenant":c.cfg["tenant"],"project_id":c.cfg["project_id"],
        "service":c.cfg["service"],"version":c.cfg["version"]});
    for field in [
        "id",
        "type",
        "alert",
        "subject",
        "node",
        "reported_by",
        "reason",
        "message",
        "count",
        "requests",
        "started_at",
        "ended_at",
    ] {
        if !row[field].is_null() {
            body[field] = row[field].clone();
        }
    }
    body
}

/// Takes the next message, unless the one before it has not arrived yet.
fn take(c: &Cluster, t: &mut Tx) -> Outcome<Option<Value>> {
    t.turn(NOTICE)?;
    for mut row in t.ready(NOTICE)? {
        let id = text(&row, "id")?.to_owned();
        if let Some(first) = row["after"].as_str() {
            let first = t.get(NOTICE, first)?;
            if first.is_object() && first["state"] != "delivered" {
                t.put(NOTICE, &id, &row, Some(t.now + LOOK.as_millis() as u64))?;
                continue;
            }
        }
        row["attempt"] = json!(row["attempt"].as_u64().unwrap_or(0) + 1);
        row["lease"] = json!(super::super::id());
        row["sent_by"] = json!(c.node);
        row["sent_at"] = json!(t.now / 1000);
        t.put(NOTICE, &id, &row, Some(t.now + SENDING_MS))?;
        return Ok(Some(row));
    }
    Ok(None)
}

fn send(c: &Cluster, to: &Receiver) -> Outcome<bool> {
    let Some(sent) = c.db.shared(|t| take(c, t))? else {
        return Ok(false);
    };
    let body = serde_json::to_vec(&payload(c, &sent)).map_err(|_| "invalid_payload")?;
    let headers = webhook::headers(&to.secret, &sent, text(&sent, "type")?, &body)?;
    let answer = to.client.post(&to.url, &headers, &body);
    let attempt = sent["attempt"].as_u64().unwrap_or(1);
    if let Err(why) = &answer {
        let what = json!({"code":"receiver_unreachable","message":why.describe(),
            "alert":sent["alert"],"attempt":attempt});
        journal::write(Warn, "alert.not_delivered", what);
    }
    c.db.shared(|t| {
        t.turn(NOTICE)?;
        let id = text(&sent, "id")?;
        let mut row = t.get(NOTICE, id)?;
        checked(row["lease"] == sent["lease"], "stale")?;
        let due = match &answer {
            Ok(_) => {
                row["state"] = json!("delivered");
                None
            }
            Err(why) => {
                row["last_error"] = json!(why.describe());
                Some(t.now + pause_ms(attempt))
            }
        };
        t.put(NOTICE, id, &row, due)?;
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receiver_inside_the_own_network_has_to_be_asked_for() {
        let of = |alerts: Value, webhook: Value| {
            let cfg = json!({"alerts":alerts,"webhook":webhook});
            Receiver::of(&cfg).map(|found| found.map(|found| found.url))
        };
        let secret = "s".repeat(32);
        let hook = json!({"url":"https://events.example.com/x","secret":secret});
        assert_eq!(
            Receiver::of(&json!({"webhook":hook}))
                .unwrap()
                .map(|r| r.url),
            None
        );
        assert_eq!(
            of(json!({}), hook.clone()).unwrap().as_deref(),
            Some("https://events.example.com/x")
        );
        let own = |url: &str, private: bool| json!({"url":url,"secret":secret,"private":private});
        for (url, private, good) in [
            ("https://alerts.example.com/x", false, true),
            ("https://10.0.0.7:9443/x", true, true),
            ("http://127.0.0.1:9000/x", true, true),
            ("https://10.0.0.7:9443/x", false, false),
            ("http://127.0.0.1:9000/x", false, false),
            ("http://10.0.0.7/x", true, false),
            ("https://user:word@alerts.example.com", true, false),
        ] {
            assert_eq!(
                of(own(url, private), Value::Null).is_ok(),
                good,
                "{url} {private}"
            );
        }
        for wrong in [
            json!({"url":"https://a.example.com","secret":"short-secret"}),
            json!({"url":"https://a.example.com"}),
            json!({"url":"https://a.example.com","secret":["hidden-secret"]}),
            json!({}),
            json!({"to":"x"}),
        ] {
            let refusal = of(wrong, Value::Null).unwrap_err();
            assert!(refusal.starts_with("invalid_alerts"), "{refusal}");
            assert!(
                !refusal.contains("secret\"") && !refusal.contains("hidden"),
                "{refusal}"
            );
        }
    }
}
