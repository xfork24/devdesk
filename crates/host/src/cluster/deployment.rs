//! One private configuration of a deployment, read and checked without its database, and then
//! opened. The two parts fail differently: a wrong file stays wrong, a database comes back.
use super::*;
use devdesk_adapters::service_cluster::CONNECTIONS;

/// `lease_ms`: the first value, the smallest and the largest.
pub(super) const LEASE_MS: (u64, u64, u64) = (30_000, 1_000, 120_000);

/// What a process needs of a deployment.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Control,
    Runtime,
    Adapter,
    /// Another deployment that this one delegates to.
    Peer,
}
impl Role {
    fn control(self) -> bool {
        self == Self::Control
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Control => "control",
            Self::Runtime => "runtime",
            Self::Adapter => "adapter",
            Self::Peer => "peer",
        }
    }
}

pub(super) struct Plan {
    role: Role,
    cfg: Value,
    scope: String,
    /// What the scope was created for. It never changes.
    identity: Value,
    peers: delegation::Peers,
    bundles: BTreeMap<String, Arc<ServiceBundle>>,
    /// The file does not trust the publisher of a package it names. It may only lag behind.
    strange: bool,
    connections: usize,
    renewals: usize,
    /// Where the configuration came from, so that a later change of it is seen.
    path: Option<String>,
}
/// Everybody but the keys, which come and go: `[.., managed, hash of the first trusted keys]`.
fn same(known: &Value, mine: &Value, first: bool) -> bool {
    let (Some(known), Some(mine)) = (known.as_array(), mine.as_array()) else {
        return false;
    };
    let fixed = if first { mine.len() } else { mine.len() - 1 };
    known.len() == mine.len() && known[..fixed] == mine[..fixed]
}

fn stores(cfg: &Value, scope: &str) -> Outcome<(Objects, Option<Objects>)> {
    let place = |v: &Value| {
        if let Some(file) = v["object_store"]["credentials_file"].as_str() {
            private_config(file)?;
        }
        Objects::open(v, scope)
    };
    let main = place(cfg)?;
    let Some(second) = cfg.get("mirror") else {
        return Ok((main, None));
    };
    checked(
        text(second, "bucket")?.trim_end_matches('/') != text(cfg, "bucket")?.trim_end_matches('/'),
        "duplicate_mirror",
    )?;
    Ok((main, Some(place(second)?)))
}

type Packages = BTreeMap<String, Arc<ServiceBundle>>;
/// The packages of the file, and whether one of them has a publisher the file does not trust.
fn packages(cfg: &Value, managed: bool) -> Outcome<(Packages, bool)> {
    let mut strange = false;
    let version = cfg["version"].as_u64().ok_or("missing_version")?;
    let mut bundles = Packages::new();
    for (digest, file) in cfg["packages"].as_object().ok_or("missing_packages")? {
        let data = std::fs::read(file.as_str().ok_or("invalid_path")?).map_err(|_| "package_io")?;
        let bundle = ServiceBundle::open(&data, digest, text(cfg, "service")?, version)
            .map_err(|e| format!("{} {}", e.code, e.message))?;
        match admission::validate(cfg, &bundle, admission::clock()) {
            Err(code) if code == "untrusted_release" => strange = true,
            known => drop(known?),
        }
        if managed {
            checked(
                bundles.values().all(|b| b.contract() == bundle.contract()),
                "incompatible_contract",
            )?;
        }
        // Old workers must still be able to drain pre-upgrade packages.
        // New submissions and releases enforce the current inverse declaration.
        binding::policies(bundle.contract(), cfg, false)?;
        bundles.insert(digest.clone(), Arc::new(bundle));
    }
    checked(
        bundles.contains_key(text(cfg, "digest")?),
        "unknown_package",
    )?;
    Ok((bundles, strange))
}

impl Plan {
    /// `renewals`: how many requests the process executes at once, for all of its services.
    pub fn new(role: Role, cfg: &Value, renewals: usize) -> Outcome<Self> {
        startup::listen(cfg)?;
        let scope = hash(&(text(cfg, "namespace")?, text(cfg, "tenant")?));
        if role == Role::Peer {
            checked(cfg.get("dependencies").is_none(), "delegation_depth")?;
        }
        let recovery = cfg["recovery_only"] == true;
        checked(
            !recovery
                || (role != Role::Peer && cfg["bootstrap"] != true && cfg.get("catalog").is_none()),
            "recovery_scope",
        )?;
        let version = cfg["version"].as_u64().ok_or("missing_version")?;
        let service = text(cfg, "service")?;
        let transaction_only = cfg["transaction_only"] == true;
        checked(
            !transaction_only || role.control(),
            "transaction_control_only",
        )?;
        let managed = cfg["managed_release"] == true;
        checked(
            !managed || (!transaction_only && matches!(cfg["protocol"].as_u64(), Some(1 | 2))),
            "unsupported_protocol",
        )?;
        let identity = json!([
            text(cfg, "project_id")?,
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
        if role.control() {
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
        text(cfg, "database")?;
        text(cfg, "generation")?;
        bridge::definitions(cfg)?;
        retention::Policy::of(cfg)?;
        places::most(cfg)?;
        worker::children::most(cfg)?;
        stores(cfg, &scope)?;
        let (bundles, strange) = if transaction_only || recovery {
            Default::default()
        } else {
            packages(cfg, managed)?
        };
        Ok(Self {
            role,
            scope,
            identity,
            peers: if recovery {
                Default::default()
            } else {
                delegation::peers(cfg)?
            },
            bundles,
            strange,
            path: None,
            connections: number(cfg, "connections", CONNECTIONS)?,
            renewals,
            cfg: cfg.clone(),
        })
    }
    pub fn from(self, path: &str) -> Self {
        Self {
            path: Some(path.to_owned()),
            ..self
        }
    }
    pub fn cfg(&self) -> &Value {
        &self.cfg
    }
    pub fn scope(&self) -> &str {
        &self.scope
    }
    /// Whether a configured package runs its handlers in containers.
    pub fn contained(&self) -> bool {
        self.bundles.values().any(|bundle| bundle.contained())
    }

    pub fn store(&self, initialize: bool) -> Outcome<Store> {
        let cfg = &self.cfg;
        Store::open_guarded(
            text(cfg, "database")?.into(),
            self.scope.clone(),
            text(cfg, "generation")?.into(),
            initialize,
            &cfg["durability"],
        )
    }
    pub fn open(&self) -> Outcome<Cluster> {
        let (cfg, control) = (&self.cfg, self.role.control());
        let initialize = control && cfg["bootstrap"] == true;
        let db = self.store(initialize)?;
        db.allow_connections(self.connections, self.renewals);
        let settled = self.settle(&db, initialize);
        let fields = settled.as_ref().err().and_then(|code| policy::named(code));
        if settled.is_ok() || fields.is_some() {
            policy::tell(&db, cfg, self.role, &fields.unwrap_or_default())?;
        }
        let trust = settled?;
        delegation::connect(cfg, &self.peers)?;
        let (objects, mirror) = stores(cfg, &self.scope)?;
        let (first, low, high) = LEASE_MS;
        let ttl = cfg["lease_ms"].as_u64().unwrap_or(first).clamp(low, high);
        Ok(Cluster {
            db,
            title: title(cfg).unwrap_or_default(),
            peers: self.peers.clone(),
            objects,
            mirror,
            cfg: cfg.clone(),
            role: self.role,
            path: self.path.clone(),
            trust,
            local: Default::default(),
            bundles: self.bundles.clone(),
            dynamic: Default::default(),
            node: format!("{}-{}", cfg["node"].as_str().unwrap_or("runtime"), id()),
            ttl,
            unsure: Default::default(),
            running: Default::default(),
            word: Default::default(),
            refusals: Default::default(),
        })
    }
    /// What the scope and this process have to agree on before it works. Returns the digest of the
    /// first publisher keys.
    fn settle(&self, db: &Store, initialize: bool) -> Outcome<Value> {
        let (cfg, control) = (&self.cfg, self.role.control());
        db.write(|t| {
            let account = t.separation()?["account"].take();
            let enough = match self.role {
                Role::Control => account != "runtime" && account != "adapter",
                Role::Adapter => account != "runtime",
                Role::Runtime | Role::Peer => true,
            };
            checked(enough, "account_role_mismatch")?;
            let known = t.get("meta", "deployment")?;
            // The first Control is still at work.
            checked(!known.is_null() || initialize, "authority_closed")?;
            let first = t.policy.revision == 0;
            checked(
                known.is_null() || same(&known, &self.identity, first),
                "scope_mismatch",
            )?;
            coordination::arbitrate(t, cfg, control)?;
            policy::settle(t, cfg, self.role, self.strange)?;
            if self.strange {
                policy::trusted(t, cfg, &self.bundles)?;
            }
            material::initialize(t, cfg, control)?;
            scheduling::initialize(t, cfg, control)?;
            coordination::initialize(t, cfg, control)?;
            if control {
                retention::initialize(t, cfg)?;
            }
            if known.is_null() {
                t.put("meta", "deployment", &self.identity, None)?;
                return Ok(policy::trust_root(&self.identity));
            }
            Ok(policy::trust_root(&known))
        })
    }
}
