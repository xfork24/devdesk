//! Opt-in isolated service deployments. One environment / project / service per
//! endpoint. No development workspace, ambient user session or startup recovery.
mod accept;
mod admission;
mod agent;
mod agent_provider;
mod api;
mod binding;
mod coordination;
mod delegation;
mod effects;
#[cfg(test)]
mod event_tests;
#[cfg(test)]
mod failure_tests;
use binding::transaction_effect;
mod bridge;
mod lease;
mod material;
mod nested;
mod node;
mod object_generation;
mod release;
mod rollback;
mod saga;
mod scheduling;
mod transactions;
mod web;
mod webhook;
mod worker;
use devdesk_adapters::{
    domain_packages::{DomainPackages, ServiceBundle},
    service_cluster::{Objects, Outcome, Store, Tx},
};
use devdesk_core::service_runtime as kernel;
use devdesk_domain::configuration_hash as hash;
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
fn authorize(t: &mut Tx, actor: &Value) -> Outcome<()> {
    let principal = text(actor, "principal")?;
    let role = text(actor, "role")?;
    let auth = t.get("access", &hash(&(principal, role)))?;
    checked(
        actor["auth_epoch"].as_u64().unwrap_or(1) == auth["epoch"].as_u64().unwrap_or(1)
            && (actor["expires_at"].is_null()
                || actor["expires_at"].as_u64().is_some_and(|u| u > t.now)),
        "denied",
    )
}
struct Cluster {
    db: Store,
    peers: delegation::Peers,
    objects: Objects,
    mirror: Option<Objects>,
    cfg: Value,
    bundles: BTreeMap<String, Arc<ServiceBundle>>,
    dynamic: std::sync::RwLock<BTreeMap<String, Arc<ServiceBundle>>>,
    node: String,
    ttl: u64,
    /// The answer to the last claim was lost, so the store may hold one this worker never saw.
    unsure: std::sync::atomic::AtomicBool,
}
impl Cluster {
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
    fn open(control: bool) -> Outcome<Self> {
        let path = std::env::var("DEVDESK_CLUSTER_CONFIG").map_err(|_| "missing_config")?;
        Self::open_path(control, &path)
    }
    fn open_peer(path: &str) -> Outcome<Self> {
        Self::read_deployment(false, path, true)
    }
    fn open_path(control: bool, path: &str) -> Outcome<Self> {
        Self::read_deployment(control, path, false)
    }
    fn read_deployment(control: bool, path: &str, leaf: bool) -> Outcome<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = std::fs::symlink_metadata(path).map_err(|_| "config_io")?;
            checked(
                meta.is_file() && meta.permissions().mode() & 0o077 == 0,
                "private_config_required",
            )?;
        }
        let cfg: Value = serde_json::from_slice(&std::fs::read(path).map_err(|_| "config_io")?)
            .map_err(|_| "invalid_config")?;
        let scope = hash(&(text(&cfg, "namespace")?, text(&cfg, "tenant")?));
        if leaf {
            checked(cfg.get("dependencies").is_none(), "delegation_depth")?;
        }
        let recovery = cfg["recovery_only"] == true;
        checked(
            !recovery || (!leaf && cfg["bootstrap"] != true && cfg.get("catalog").is_none()),
            "recovery_scope",
        )?;
        let peers = if recovery {
            Default::default()
        } else {
            delegation::open(&cfg)?
        };
        let version = cfg["version"].as_u64().ok_or("missing_version")?;
        let service = text(&cfg, "service")?;
        let transaction_only = cfg["transaction_only"] == true;
        checked(!transaction_only || control, "transaction_control_only")?;
        let managed = cfg["managed_release"] == true;
        checked(
            !managed || (!transaction_only && matches!(cfg["protocol"].as_u64(), Some(1 | 2))),
            "unsupported_protocol",
        )?;
        let identity = json!([
            text(&cfg, "project_id")?,
            service,
            version,
            transaction_only,
            if managed {
                Value::Null
            } else {
                cfg["digest"].clone()
            },
            managed,
            hash(&cfg["trusted_keys"])
        ]);
        let initialize = control && cfg["bootstrap"] == true;
        if control {
            checked(
                cfg["tokens"].as_object().is_some_and(|m| {
                    !m.is_empty()
                        && m.iter().all(|(token, a)| {
                            token.len() >= 32
                                && text(a, "role").is_ok()
                                && text(a, "principal").is_ok()
                        })
                }),
                "missing_credentials",
            )?;
        }
        let db = Store::open_guarded(
            text(&cfg, "database")?.into(),
            scope.clone(),
            text(&cfg, "generation")?.into(),
            initialize,
            &cfg["durability"],
        )?;
        db.write(|t| {
            material::initialize(t, &cfg, control)?;
            scheduling::initialize(t, &cfg, control)?;
            coordination::initialize(t, &cfg, control)?;
            if managed && control {
                release::distribution::initialize(t, &cfg)?;
            }
            let v = t.get("meta", "deployment")?;
            if v.is_null() && initialize {
                t.put("meta", "deployment", &identity, None)
            } else {
                checked(v == identity, "scope_mismatch")
            }
        })?;
        let objects = Objects::new(
            text(&cfg, "bucket")?,
            text(&cfg, "access")?,
            text(&cfg, "secret")?,
            &scope,
        )?;
        let mirror = if let Some(m) = cfg.get("mirror") {
            checked(
                text(m, "bucket")?.trim_end_matches('/')
                    != text(&cfg, "bucket")?.trim_end_matches('/'),
                "duplicate_mirror",
            )?;
            Some(Objects::new(
                text(m, "bucket")?,
                text(m, "access")?,
                text(m, "secret")?,
                &scope,
            )?)
        } else {
            None
        };
        let mut bundles: BTreeMap<String, Arc<ServiceBundle>> = BTreeMap::new();
        if !transaction_only && !recovery {
            for (digest, file) in cfg["packages"].as_object().ok_or("missing_packages")? {
                let data = std::fs::read(file.as_str().ok_or("invalid_path")?)
                    .map_err(|_| "package_io")?;
                let bundle = ServiceBundle::open(&data, digest, service, version)
                    .map_err(|e| format!("{} {}", e.code, e.message))?;
                admission::validate(&cfg, &bundle, admission::clock())?;
                if managed {
                    checked(
                        bundles.values().all(|b| b.contract() == bundle.contract()),
                        "incompatible_contract",
                    )?;
                }
                // Old workers must still be able to drain pre-upgrade packages.
                // New submissions and releases enforce the current inverse declaration.
                binding::policies(bundle.contract(), &cfg, false)?;
                bundles.insert(digest.clone(), Arc::new(bundle));
            }
            checked(
                bundles.contains_key(text(&cfg, "digest")?),
                "unknown_package",
            )?;
        }
        let ttl = cfg["lease_ms"]
            .as_u64()
            .unwrap_or(30000)
            .clamp(1000, 120000);
        let node = format!("{}-{}", cfg["node"].as_str().unwrap_or("runtime"), id());
        Ok(Self {
            db,
            peers,
            objects,
            mirror,
            cfg,
            bundles,
            dynamic: Default::default(),
            node,
            ttl,
            unsure: Default::default(),
        })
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
        let staged = self
            .db
            .write(|t| Ok(release::staged(&t.get("meta", "release")?)))?;
        for m in staged {
            if let Err(code) = release::distribution::ensure(self, text(&m, "package_digest")?) {
                eprintln!("release not loaded: {code}");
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
    fn report(&self) -> Outcome<()> {
        let build = release::distribution::build()?;
        self.db.write(|t| {
            let mut registry = t.get("meta", "release")?;
            let ids = release::staged(&registry)
                .iter()
                .filter(|m| {
                    node::usable(self)
                        && self.matches_manifest(m)
                        && release::improvement::supported(&self.cfg, m, build)
                })
                .filter_map(|m| m["release_id"].as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            release::report(
                &mut registry,
                &self.node,
                self.cfg["protocol"].as_u64().ok_or("missing_protocol")?,
                &ids,
                t.now,
            )?;
            registry["nodes"][&self.node]["build_digest"] = json!(build);
            t.put("meta", "release", &registry, None)
        })
    }
    fn save(&self, t: &mut Tx, r: &mut Value, kind: &str, due: Option<u64>) -> Outcome<()> {
        if matches!(
            r["status"].as_str(),
            Some("cancelling" | "failed" | "cancelled")
        ) {
            delegation::stopping(t, r)?;
        }
        let was_terminal = terminal(r);
        binding::terminal_gate(t, r)?;
        let kind = if rollback::defer(r) || (was_terminal && !terminal(r)) {
            "request.cancelling"
        } else {
            kind
        };
        if matches!(
            r["status"].as_str(),
            Some("cancelling" | "cancelled" | "failed")
        ) {
            kernel::clear_wait(r);
            nested::cancel(r);
            if r["round"].is_object() {
                // Release the execution slot but retain the charge and evidence.
                agent_provider::account(t, r, "stopped_unconfirmed")?;
                agent::revoke(&mut r["round"]);
            }
        }
        r["scheduled_for"] = json!(due);
        if r["progress_at"].is_null() || kind != "transaction.changed" {
            r["progress_at"] = json!(t.now);
            if r["status"] == "running" {
                r["progress_deadline"] = json!(t.now + coordination::stall(&self.cfg, r));
            }
        }
        if kind != "transaction.changed"
            && matches!(
                r["status"].as_str(),
                Some("waiting_agent" | "waiting_interaction")
            )
        {
            let (k, default) = if r["status"] == "waiting_agent" {
                ("agent_stall_ms", 1800000)
            } else {
                ("approval_warning_ms", 86400000)
            };
            r["wait_warning_at"] = json!(
                t.now
                    + self.cfg[k]
                        .as_u64()
                        .unwrap_or(default)
                        .clamp(100, 2592000000)
            );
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
        if terminal(r) && t.get("archive", key)?.is_null() {
            if self.cfg["managed_release"] == true {
                let mut registry = t.get("meta", "release")?;
                if registry["pins"][key].is_object() {
                    release::improvement::usage(&mut registry, r)?;
                    release::observe(&mut registry, key, &event)?;
                }
                release::finish(&mut registry, key)?;
                t.put("meta", "release", &registry, None)?;
            }
            t.put(
                "archive",
                key,
                &json!({"id":key,"through":r["revision"]}),
                Some(t.now),
            )?;
        }
        Ok(())
    }
    fn archive(&self) -> Outcome<()> {
        let next = self
            .db
            .write(|t| Ok(t.ready("archive")?.into_iter().next()))?;
        let Some(job) = next else { return Ok(()) };
        let key = text(&job, "id")?;
        let mut events = vec![];
        // Legacy queued jobs have no explicit upper bound. Their first
        // terminal event is still authoritative.
        let through = job["through"].as_u64();
        loop {
            let page = self
                .db
                .write(|t| t.history(key, events.len() as i64, true))?;
            let n = page.len();
            for event in page {
                let done =
                    through.map_or_else(|| terminal(&event), |limit| event["revision"] == limit);
                events.push(event);
                if done {
                    break;
                }
            }
            if events.last().is_some_and(terminal) || n < 256 {
                break;
            }
        }
        let revision = events.len() as u64;
        let bytes = serde_json::to_vec(&json!({"request_id":key,"events":events}))
            .map_err(|_| "archive_error")?;
        let stage = self.stage(&bytes)?;
        let digest = &stage.digest;
        self.db.write(|t| {
            let current = t.get("request", key)?;
            checked(
                terminal(&current)
                    && current["revision"].as_u64().is_some_and(|v| v >= revision)
                    && events.last().is_some_and(terminal)
                    && through.is_none_or(|limit| revision == limit)
                    && t.get("archive", key)? == job,
                "archive_changed",
            )?;
            stage.pin(t)?;
            t.put(
                "archive",
                key,
                &json!({"id":key,"sha256":digest,"revision":revision}),
                None,
            )
        })
    }
}

pub(super) async fn run(args: &[String], role: &str) -> Outcome<()> {
    devdesk_adapters::register_core_extensions();
    if role == "preflight" {
        return admission::preflight(args);
    }
    if role == "import-rsi" {
        let params = args.to_owned();
        return tokio::task::spawn_blocking(move || release::import(&params))
            .await
            .map_err(|_| "import_error")?;
    }
    checked(
        matches!(role, "control" | "runtime" | "adapter"),
        "invalid_role",
    )?;
    let asked = crate::termination_signal().map_err(|_| "signal_handler")?;
    tokio::spawn(async move {
        eprintln!("stopping after {}", asked.await);
        lease::leave();
    });
    let control = role == "control";
    let c = tokio::task::spawn_blocking(move || Cluster::open(control))
        .await
        .map_err(|_| "init_error")??;
    let c = Arc::new(c);
    checked(
        c.cfg["recovery_only"] != true || control || role == "adapter",
        "recovery_only",
    )?;
    if c.cfg["recovery_only"] != true && c.cfg["managed_release"] == true && !control {
        let a = c.clone();
        std::thread::spawn(move || {
            loop {
                if let Err(code) = a.warm() {
                    eprintln!("control refresh: {code}")
                }
                std::thread::sleep(Duration::from_secs(3))
            }
        });
    }
    let result = if role == "adapter" {
        tokio::task::spawn_blocking(move || saga::run(c))
            .await
            .map_err(|_| "adapter_failed")?
    } else if control {
        let port = args
            .windows(2)
            .find(|v| v[0] == "--port")
            .and_then(|v| v[1].parse::<u16>().ok())
            .ok_or("missing_port")?;
        api::serve(c, port).await
    } else {
        tokio::task::spawn_blocking(move || scheduling::run(c))
            .await
            .map_err(|_| "worker_exit".to_string())?
    };
    devdesk_adapters::domain_packages::worker::shutdown_pool();
    result
}

fn start_background(c: Arc<Cluster>) -> Outcome<()> {
    if c.cfg["recovery_only"] == true {
        return Ok(());
    }
    webhook::start(c.clone())?;
    delegation::start(c.clone());
    let gc = c.clone();
    std::thread::spawn(move || {
        while !lease::leaving() {
            if let Err(e) = gc.collect() {
                eprintln!("object gc: {e}")
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
    let a = c.clone();
    std::thread::spawn(move || {
        while !lease::leaving() {
            if let Err(e) = a.archive() {
                eprintln!("archive: {e}")
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    });

    if c.cfg["managed_release"] == true {
        let refresh = c.clone();
        std::thread::spawn(move || {
            loop {
                if let Err(e) = refresh.warm() {
                    eprintln!("refresh: {e}")
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        });
    }
    Ok(())
}
