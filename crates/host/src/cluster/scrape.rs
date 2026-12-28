//! What this process can tell about itself and its services, for Prometheus. It has an address of
//! its own, on this machine unless the deployment names another one, and then only for whoever
//! has the token. No label names a request or a person.
use super::*;
use axum::{
    Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use metrics::Sample;
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::mpsc,
    thread,
    time::Instant,
};

/// Prometheus itself waits ten seconds unless it is told otherwise.
const PATIENCE: Duration = Duration::from_secs(3);

/// `metrics` of a deployment file. It belongs to the process, so every process has its own.
#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Place {
    #[serde(default = "here")]
    listen: IpAddr,
    port: u16,
    token: Option<String>,
}
fn here() -> IpAddr {
    Ipv4Addr::LOCALHOST.into()
}
impl Place {
    pub fn of(cfg: &Value) -> Outcome<Option<Self>> {
        let Some(value) = cfg.get("metrics") else {
            return Ok(None);
        };
        // What serde says may repeat the value, and one of the values is a credential.
        let wrong = |why: &str| format!("invalid_metrics: {why}");
        let place: Self = serde_json::from_value(value.clone())
            .map_err(|_| wrong("expected listen (an IP address), port and token"))?;
        place.check().map_err(wrong)?;
        Ok(Some(place))
    }
    pub fn check(&self) -> Result<(), &'static str> {
        if self.token.as_ref().is_some_and(|token| token.len() < 32) {
            return Err("a token has at least 32 characters");
        }
        if !self.listen.is_loopback() && self.token.is_none() {
            return Err("an address outside this machine needs a token");
        }
        Ok(())
    }
    fn allows(&self, headers: &HeaderMap) -> bool {
        let Some(token) = &self.token else {
            return true;
        };
        let given = headers.get(header::AUTHORIZATION);
        let given = given.and_then(|value| value.to_str().ok());
        let given = given.and_then(|value| value.strip_prefix("Bearer "));
        // Digests take the same time to compare however much of a guess is right.
        given.is_some_and(|given| hash(&given) == hash(token))
    }
}

struct Source {
    place: Place,
    role: &'static str,
    services: members::Members,
    /// Held as long as a question to a store is open.
    asking: Arc<tokio::sync::Semaphore>,
}

/// Starts to answer. An address that cannot be used ends the process before it takes any work.
pub(super) async fn start(
    place: Option<Place>,
    role: &'static str,
    services: members::Members,
) -> Outcome<()> {
    let Some(place) = place else {
        return Ok(());
    };
    let address = SocketAddr::new(place.listen, place.port);
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .map_err(|error| format!("metrics_bind_failed {address}: {error}"))?;
    let source = Arc::new(Source {
        place,
        role,
        services,
        asking: Arc::new(tokio::sync::Semaphore::new(1)),
    });
    let app = Router::new()
        .route("/metrics", get(answer))
        .with_state(source);
    tokio::spawn(async move {
        if axum::serve(listener, app).await.is_err() {
            journal::write(Warn, "metrics.stopped", json!({}));
        }
    });
    Ok(())
}

async fn answer(State(source): State<Arc<Source>>, headers: HeaderMap) -> Response {
    if !source.place.allows(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match tokio::task::spawn_blocking(move || source.tell()).await {
        Ok(text) => {
            let kind = "text/plain; version=0.0.4; charset=utf-8";
            ([(header::CONTENT_TYPE, kind)], text).into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

impl Source {
    fn tell(&self) -> String {
        let mut sample = Sample::process(self.role);
        for (purpose, state, n) in devdesk_adapters::service_cluster::count_connections() {
            let labels = [("purpose", purpose), ("state", state)];
            sample.sum("devdesk_database_connections", &labels, n as f64);
        }
        if self.role == "runtime" {
            let usable = node::fault().is_null();
            sample.set("devdesk_node_usable", &[], f64::from(u8::from(usable)));
        }
        let found = self.look();
        for slot in self.services.iter().filter(|slot| !slot.cfg.is_null()) {
            let name = slot.title();
            let answer = found.get(&name);
            let up = f64::from(u8::from(answer.is_some()));
            sample.set("devdesk_store_up", &[("service", &name)], up);
            if let Some(health) = answer.filter(|health| health.is_object()) {
                describe(&mut sample, &name, health);
            }
        }
        sample.render()
    }

    /// What the store of each service says. Only Control asks for all of it, since the answer is
    /// the same everywhere. One that is late is left out, and nobody asks again until it answered.
    fn look(&self) -> BTreeMap<String, Value> {
        let Ok(turn) = self.asking.clone().try_acquire_owned() else {
            return BTreeMap::new();
        };
        let turn = Arc::new(turn);
        let whole = self.role == "control";
        let (say, hear) = mpsc::channel();
        for members in members::neighbours(&self.services) {
            let (say, turn) = (say.clone(), turn.clone());
            thread::spawn(move || {
                let _turn = turn;
                for slot in members {
                    let Some(c) = slot.opened() else { continue };
                    let _about = c.about(None);
                    let state = if whole {
                        c.db.read(|t| standing(&c, t))
                    } else {
                        c.db.ready().map(|()| Value::Null)
                    };
                    if let Ok(state) = state {
                        let _ = say.send((slot.title(), state));
                    }
                }
            });
        }
        drop(say);
        let end = Instant::now() + PATIENCE;
        let left = || end.saturating_duration_since(Instant::now());
        std::iter::from_fn(|| hear.recv_timeout(left()).ok()).collect()
    }
}

/// The state of a service with everything that has to do with its agents.
pub(super) fn standing(c: &Cluster, t: &mut Tx) -> Outcome<Value> {
    let mut health = coordination::progress(c, t)?;
    // The deployment file stops new requests as well, and only a restart changes it.
    health["paused_by_deployment"] = json!(c.cfg["paused"] == true);
    // Whether the database keeps the tenants apart, or only the program does.
    health["separation"] = t.separation()?;
    agent::desk::health(t, &mut health)?;
    durability::health(c, &mut health)?;
    alerts::outgoing(t, &mut health)?;
    alerts::explain(c, t, &mut health)?;
    Ok(health)
}

fn describe(sample: &mut Sample, service: &str, health: &Value) {
    let number = |value: &Value| value.as_f64().unwrap_or(0.0);
    let mut set = |name, more: Option<(&'static str, &str)>, value: f64| {
        let labels: Vec<_> = std::iter::once(("service", service)).chain(more).collect();
        sample.set(name, &labels, value);
    };
    let counters = &health["counters"];
    for state in ["queued", "running", "blocked"] {
        let n = number(&counters[state]);
        set("devdesk_requests", Some(("state", state)), n);
    }
    set(
        "devdesk_requests",
        Some(("state", "open")),
        number(&health["active"]),
    );
    set("devdesk_leases_expired", None, number(&counters["expired"]));
    set(
        "devdesk_archive_pending",
        None,
        number(&counters["pending_archive"]),
    );
    let oldest = number(&counters["oldest_archive_ms"]) / 1000.0;
    set("devdesk_archive_oldest_seconds", None, oldest);
    for limit in ["concurrency", "queue_limit"] {
        let n = number(&health["limits"][limit]);
        set("devdesk_request_limit", Some(("limit", limit)), n);
    }
    // Every counter of `service.health` that says how many, under its own name.
    for (condition, value) in health["progress"].as_object().into_iter().flatten() {
        if condition != "oldest_transaction_ms" {
            set(
                "devdesk_condition",
                Some(("condition", condition)),
                number(value),
            );
        }
    }
    let nodes = health["runtimes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    for (state, usable) in [("usable", true), ("unusable", false)] {
        let n = nodes.iter().filter(|node| node["usable"] == usable).count();
        set("devdesk_nodes", Some(("state", state)), n as f64);
    }
    for (state, field) in [
        ("claimed", "held"),
        ("waiting", "waiting"),
        ("approval", "waiting_for_approval"),
    ] {
        set(
            "devdesk_agents",
            Some(("state", state)),
            number(&health["agents"][field]),
        );
    }
    for state in ["pending", "retrying", "dead"] {
        let n = number(&health["webhooks"][state]);
        set("devdesk_webhooks", Some(("state", state)), n);
    }
    for state in ["pending", "failing"] {
        let n = number(&health["alert_delivery"][state]);
        set("devdesk_alert_notices", Some(("state", state)), n);
    }
    set(
        "devdesk_retention_held",
        None,
        number(&health["retention"]["held"]),
    );
    set(
        "devdesk_retention_requests",
        None,
        number(&health["retention"]["requests"]),
    );
    for alert in health["alerts"].as_array().into_iter().flatten() {
        if let Some(name) = alert.as_str() {
            set("devdesk_alert_active", Some(("alert", name)), 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_outside_this_machine_reads_the_metrics_without_a_token() {
        let place = |value: Value| Place::of(&json!({"metrics":value}));
        assert!(Place::of(&json!({})).unwrap().is_none());
        let own = place(json!({"port":9464})).unwrap().unwrap();
        assert!(own.listen.is_loopback() && own.allows(&HeaderMap::new()));
        let token = "t".repeat(32);
        for wrong in [
            json!({"port":9464,"listen":"0.0.0.0"}),
            json!({"port":9464,"listen":"10.0.0.5","token":"short"}),
            json!({"port":9464,"token":"short"}),
            json!({"port":9464,"listen":"metrics.example"}),
            json!({"listen":"127.0.0.1"}),
            json!({"port":9464,"token":token,"path":"/x"}),
            json!(9464),
            json!(null),
        ] {
            let refusal = place(wrong).err().unwrap();
            assert!(refusal.starts_with("invalid_metrics: "), "{refusal}");
            assert!(
                !refusal.contains(&token) && !refusal.contains("short"),
                "{refusal}"
            );
        }
        let open = place(json!({"port":9464,"listen":"10.0.0.5","token":token}));
        let open = open.unwrap().unwrap();
        let allowed = |value: &str| {
            let given = [(header::AUTHORIZATION, value.parse().unwrap())];
            open.allows(&given.into_iter().collect())
        };
        assert!(!open.allows(&HeaderMap::new()));
        assert!(allowed(&format!("Bearer {token}")));
        assert!(!allowed(&token) && !allowed("Bearer ") && !allowed(&format!("Bearer {token}t")));
    }

    #[test]
    fn a_service_is_described_with_labels_of_the_deployment_only() {
        let mut sample = Sample::default();
        let health = json!({"active":7,"counters":{"queued":3,"oldest_archive_ms":1500},
            "limits":{"concurrency":4,"queue_limit":9},
            "progress":{"archive_errors":2,"oldest_transaction_ms":5},
            "nodes":{},"runtimes":[{"usable":false,"node":"runtime-1"}],"agents":{"held":1},
            "retention":{"held":1,"oldest_held":[{"request_id":"R1"}]},
            "failing_jobs":[{"request_id":"R1"}],"alerts":["archive_failing"]});
        describe(&mut sample, "t/p/s", &health);
        let text = sample.render();
        for line in [
            "devdesk_requests{service=\"t/p/s\",state=\"queued\"} 3",
            "devdesk_requests{service=\"t/p/s\",state=\"open\"} 7",
            "devdesk_archive_oldest_seconds{service=\"t/p/s\"} 1.5",
            "devdesk_condition{condition=\"archive_errors\",service=\"t/p/s\"} 2",
            "devdesk_nodes{service=\"t/p/s\",state=\"unusable\"} 1",
            "devdesk_alert_active{alert=\"archive_failing\",service=\"t/p/s\"} 1",
        ] {
            assert!(text.lines().any(|l| l == line), "{line} is not in\n{text}");
        }
        assert!(
            !text.contains("R1") && !text.contains("runtime-1"),
            "{text}"
        );
    }
}
