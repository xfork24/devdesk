//! Opt-in isolated service deployments. One environment / project / service per
//! endpoint. No development workspace, ambient user session or startup recovery.
mod accept;
mod access;
mod admission;
mod agent;
mod agent_provider;
mod alerts;
mod api;
mod archive;
mod audit;
mod background;
mod binding;
mod coordination;
mod decision;
mod delegation;
mod deliveries;
mod deployment;
mod desk;
mod dispatch;
mod durability;
mod effects;
#[cfg(test)]
mod event_tests;
mod executor;
#[cfg(test)]
mod failure_tests;
use binding::transaction_effect;
mod bridge;
mod caller;
mod check;
mod lease;
mod material;
mod members;
mod nested;
mod node;
mod object_generation;
mod offer;
mod places;
mod policy;
mod refusals;
mod release;
mod replay;
mod resolve;
mod retention;
mod rollback;
mod saga;
mod scheduling;
mod schema;
mod scrape;
mod startup;
#[cfg(test)]
mod state_tests;
mod transactions;
mod web;
mod webhook;
mod worker;
#[cfg(test)]
pub(crate) use api::view as request_view;
use deployment::Role;
use devdesk_adapters::{
    domain_packages::{DomainPackages, ServiceBundle},
    service_cluster::{Objects, Outcome, Store, Tx},
    telemetry::{
        journal::{self, Level::*},
        metrics,
    },
};
use devdesk_core::service_runtime as kernel;
use devdesk_domain::configuration_hash as hash;
use policy::authorize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use uuid::Uuid;

fn id() -> String {
    Uuid::new_v4().to_string()
}
fn text<'a>(v: &'a Value, k: &str) -> Outcome<&'a str> {
    v[k].as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 512)
        .ok_or_else(|| format!("invalid_{k}"))
}
fn terminal(r: &Value) -> bool {
    matches!(
        r["status"].as_str(),
        Some("completed" | "cancelled" | "failed")
    )
}
fn checked(ok: bool, code: &str) -> Outcome<()> {
    if ok { Ok(()) } else { Err(code.into()) }
}
/// The error of a code whose only other content is its class.
fn coded(code: impl AsRef<str>) -> devdesk_domain::Error {
    kernel::failure::coded(code.as_ref())
}
fn credential(actor: &Value) -> Value {
    json!({"principal":actor["principal"],"role":actor["role"],"auth_epoch":actor["auth_epoch"].as_u64().unwrap_or(1),"expires_at":actor["expires_at"]})
}
/// A deployment file holds credentials, so nobody else may read it.
fn private_config(path: &str) -> Outcome<Value> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::symlink_metadata(path).map_err(|_| "config_io")?;
        checked(
            meta.is_file()
                && (meta.permissions().mode() & 0o077 == 0
                    || startup::credential(std::path::Path::new(path), &meta)),
            "private_config_required",
        )?;
    }
    serde_json::from_slice(&std::fs::read(path).map_err(|_| "config_io")?)
        .map_err(|_| "invalid_config".into())
}
/// A number of the deployment that has to be at least one.
fn number(cfg: &Value, key: &str, default: usize) -> Outcome<usize> {
    match cfg.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("invalid_{key}")),
    }
}
/// The service as the log and the metrics name it.
fn title(cfg: &Value) -> Option<String> {
    let part = |key: &str| cfg[key].as_str();
    let (tenant, project, service) = (part("tenant")?, part("project_id")?, part("service")?);
    Some(format!("{tenant}/{project}/{service}"))
}
struct Cluster {
    db: Store,
    title: String,
    peers: delegation::Peers,
    objects: Objects,
    mirror: Option<Objects>,
    /// The deployment file. What changes while the service runs is in `rules()`.
    cfg: Value,
    role: Role,
    path: Option<String>,
    /// The digest of the first publisher keys, which every release carries.
    trust: Value,
    local: policy::Local,
    bundles: BTreeMap<String, Arc<ServiceBundle>>,
    dynamic: std::sync::RwLock<BTreeMap<String, Arc<ServiceBundle>>>,
    node: String,
    ttl: u64,
    /// Until then the store may hold a claim of this worker whose answer was lost.
    unsure: std::sync::Mutex<Option<std::time::Instant>>,
    /// The requests this process executes right now, each with the epoch of its claim.
    running: std::sync::Mutex<std::collections::BTreeSet<dispatch::Turn>>,
    /// What this process last said about itself as a node.
    word: std::sync::Mutex<node::Word>,
    /// Refused calls that are not written yet.
    refusals: std::sync::Mutex<refusals::Book>,
}
impl Cluster {
    /// What this thread does from now on is about this service, and about this request.
    fn about(&self, request: Option<&str>) -> journal::Subject {
        // An id that came from outside is only a name if it looks like one.
        let named = |id: &&str| {
            let known = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
            !id.is_empty() && id.len() <= 64 && id.bytes().all(known)
        };
        journal::working(&self.title, Some(&self.node), request.filter(named))
    }
    // Check the same authority as the command after the cross-replica lock.
    // Tokens never enter the ledger. The next token must carry the new epoch.
    fn authorized<T>(
        &self,
        actor: &Value,
        action: impl FnOnce(&mut Tx) -> Outcome<T>,
    ) -> Outcome<T> {
        self.db.write(|t| {
            authorize(t, actor)?;
            action(t)
        })
    }
    /// The same check for work that goes on beside others. A revocation has the scope for itself,
    /// so it is seen by every transaction that begins after it.
    fn together<T>(&self, actor: &Value, action: impl FnOnce(&mut Tx) -> Outcome<T>) -> Outcome<T> {
        self.db.shared(|t| {
            authorize(t, actor)?;
            action(t)
        })
    }
    fn viewed<T>(&self, actor: &Value, action: impl Fn(&mut Tx) -> Outcome<T>) -> Outcome<T> {
        self.db.read(|t| {
            authorize(t, actor)?;
            action(t)
        })
    }
    /// The deployment of the process as a Control opens it.
    #[cfg(test)]
    fn open() -> Outcome<Self> {
        let path = std::env::var("DEVDESK_CLUSTER_CONFIG").map_err(|_| "missing_config")?;
        deployment::Plan::new(deployment::Role::Control, &private_config(&path)?, 1)?.open()
    }
    fn bundle(&self, digest: &str) -> Option<Arc<ServiceBundle>> {
        self.bundles
            .get(digest)
            .cloned()
            .or_else(|| self.dynamic.read().ok()?.get(digest).cloned())
    }
    /// Whether a package of this deployment runs its handlers in containers.
    fn contained(&self) -> bool {
        let dynamic = self.dynamic.read().unwrap_or_else(|p| p.into_inner());
        self.bundles
            .values()
            .chain(dynamic.values())
            .any(|bundle| bundle.contained())
    }
    fn warm(&self) -> Outcome<()> {
        let staged = self.db.read(release::staged_now)?;
        for m in staged {
            if let Err(code) = release::distribution::ensure(self, text(&m, "package_digest")?) {
                let what = json!({"release_id":m["release_id"]});
                journal::failed(Warn, "package.not_loaded", &code, what);
            }
        }
        Ok(())
    }
    fn matches_manifest(&self, m: &Value) -> bool {
        ["project_id", "service", "version"]
            .iter()
            .all(|k| m[*k] == self.cfg[*k])
            && m["environment"] == self.cfg["namespace"]
            && m["organization"] == self.cfg["tenant"]
            && release::distribution::compatible(self, m)
            && m["package_digest"]
                .as_str()
                .is_some_and(|k| self.bundle(k).is_some())
    }
    fn save(&self, t: &mut Tx, r: &mut Value, kind: &str, due: Option<u64>) -> Outcome<()> {
        let open = kernel::transition::Open {
            delegate: r["delegating"].is_string(),
            recognition: (terminal(r) || r["status"] == "cancelling") && material::uncertain(t, r)?,
            ledger: terminal(r) && binding::unsettled(t, r, text(r, "status")?)?,
        };
        let held = kernel::transition::hold(r, &open);
        if held.is_some() && open.ledger {
            binding::stop(t, r)?;
        }
        let kind = held.as_ref().map_or(kind, |verdict| verdict.event.as_str());
        if matches!(
            r["status"].as_str(),
            Some("cancelling" | "cancelled" | "failed")
        ) {
            delegation::stopping(t, r)?;
            if r["has_transactions"] == true {
                t.hold_ledger()?;
            }
            kernel::clear_wait(r);
            kernel::transition::stop_private(r);
            if r["round"].is_object() {
                // Release the execution slot but retain the charge and evidence.
                agent_provider::account(t, r, "stopped_unconfirmed")?;
                agent::revoke(&mut r["round"], t.now);
            }
        }
        r["scheduled_for"] = json!(due);
        if r["progress_at"].is_null() || kind != "transaction.changed" {
            r["progress_at"] = json!(t.now);
            if r["status"] == "running" {
                r["progress_deadline"] = json!(t.now + coordination::stall(&t.policy.rules, r));
            }
        }
        if kind != "transaction.changed"
            && matches!(
                r["status"].as_str(),
                Some("waiting_agent" | "waiting_interaction")
            )
        {
            r["wait_warning_at"] = json!(t.now + coordination::warning(&t.policy.rules, r));
        }
        debug_assert!(
            kernel::events::TIMELINE.contains(&kind),
            "unregistered cluster event type: {kind}"
        );
        saga::schedule(t, r)?;
        let event = t.event(r, kind)?;
        webhook::enqueue(t, r, &event)?;
        let key = text(r, "id")?;
        t.put("request", key, r, due)?;
        // Late evidence belongs to the live audit trail. It must neither
        // re-count a completed release nor queue a replacement archive.
        let ended = terminal(r) && t.get("archive", key)?.is_null();
        if self.cfg["managed_release"] == true && (ended || kind == "request.blocked") {
            release::observe(t, r, &event)?;
        }
        if ended {
            t.put(
                "archive",
                key,
                &json!({"id":key,"through":r["revision"]}),
                Some(t.now),
            )?;
        }
        Ok(())
    }
}

/// The last line of a process that could not do what it was started for.
pub(super) fn failed(code: &str) {
    journal::failed(Error, "process.failed", code, json!({}));
}
/// The name of this machine, for a process whose file gives it none.
fn machine() -> String {
    let told = std::process::Command::new("hostname").output();
    let told = told.map(|done| done.stdout).unwrap_or_default();
    let name = String::from_utf8_lossy(&told).trim().to_owned();
    if name.is_empty() {
        "unnamed".into()
    } else {
        name
    }
}

/// The first signal ends the process in order.
fn stoppable() -> Outcome<()> {
    let asked = crate::termination_signal().map_err(|_| "signal_handler")?;
    tokio::spawn(async move {
        let signal = asked.await.to_string();
        journal::write(Info, "process.stopping", json!({"signal":signal}));
        startup::tell("STOPPING=1");
        lease::leave();
    });
    Ok(())
}

/// The executor of agents has neither the database nor a service of its own.
async fn agent(args: &[String]) -> Outcome<()> {
    stoppable()?;
    blocking(check::executor).await?;
    if !args.iter().any(|arg| arg == "--check") {
        let place = blocking(executor::metrics).await?;
        scrape::start(place, "agent", vec![]).await?;
    }
    let params = args.to_owned();
    let result = tokio::task::spawn_blocking(move || executor::run(&params))
        .await
        .map_err(|_| "executor_exit")?;
    devdesk_adapters::domain_packages::worker::shutdown_pool();
    result
}

pub(super) async fn run(args: &[String], role: &str) -> Outcome<()> {
    devdesk_adapters::register_core_extensions();
    metrics::started();
    if role == "preflight" {
        return admission::preflight(args);
    }
    if matches!(role, "import-rsi" | "migrate") {
        let params = args.to_owned();
        let offline = if role == "migrate" {
            schema::migrate
        } else {
            release::import
        };
        return tokio::task::spawn_blocking(move || offline(&params))
            .await
            .map_err(|_| "import_error")?;
    }
    journal::catch_panics();
    let name = role;
    let role = match name {
        "control" => Role::Control,
        "runtime" => Role::Runtime,
        "adapter" => Role::Adapter,
        "agent" => return agent(args).await,
        _ => return Err("invalid_role".into()),
    };
    stoppable()?;
    let port = match role {
        Role::Control => args
            .windows(2)
            .find(|v| v[0] == "--port")
            .and_then(|v| v[1].parse::<u16>().ok())
            .ok_or("missing_port")?,
        _ => 0,
    };
    let all = blocking(move || members::read(role)).await?;
    let main = &all[0].cfg;
    startup::containers(main, name)?;
    checked(
        main["recovery_only"] != true || role != Role::Runtime,
        "recovery_only",
    )?;
    if role == Role::Adapter {
        saga::configured(main)?;
    }
    scrape::start(scrape::Place::of(main)?, role.name(), all.clone()).await?;
    let opened = all.clone();
    blocking(move || {
        if role == Role::Runtime {
            // The first word about this node says whether it can run handlers.
            node::watch(&opened);
        }
        members::open(&opened)
    })
    .await?;
    let served = all.clone();
    let result = match role {
        Role::Control => api::serve(served, port).await,
        Role::Runtime => blocking(move || dispatch::run(&served)).await,
        _ => blocking(move || saga::run(&served[0])).await,
    };
    devdesk_adapters::domain_packages::worker::shutdown_pool();
    if role == Role::Control {
        let left = all.clone();
        blocking(move || {
            for c in left.iter().filter_map(|slot| slot.opened()) {
                // Best effort: the store may be the reason for the end.
                let _ = refusals::write(&c);
            }
            Ok(())
        })
        .await?;
    }
    // A process whose only deployment turned out to be the wrong one did not end well.
    result.and(all[0].refused().map_or(Ok(()), Err))
}
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Outcome<T> + Send + 'static,
) -> Outcome<T> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|_| Err("process_failed".into()))
}
