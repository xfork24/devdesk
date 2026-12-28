//! One private configuration of a deployment, read and checked without its database, and then
//! opened. The two parts fail differently: a wrong file stays wrong, a database comes back.
use super::*;
use devdesk_adapters::service_cluster::CONNECTIONS;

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
}

pub(super) struct Plan {
    role: Role,
    cfg: Value,
    scope: String,
    /// What the scope was created for. It never changes.
    identity: Value,
    peers: delegation::Peers,
    bundles: BTreeMap<String, Arc<ServiceBundle>>,
    connections: usize,
    renewals: usize,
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

fn packages(cfg: &Value, managed: bool) -> Outcome<BTreeMap<String, Arc<ServiceBundle>>> {
    let version = cfg["version"].as_u64().ok_or("missing_version")?;
    let mut bundles: BTreeMap<String, Arc<ServiceBundle>> = BTreeMap::new();
    for (digest, file) in cfg["packages"].as_object().ok_or("missing_packages")? {
        let data = std::fs::read(file.as_str().ok_or("invalid_path")?).map_err(|_| "package_io")?;
        let bundle = ServiceBundle::open(&data, digest, text(cfg, "service")?, version)
            .map_err(|e| format!("{} {}", e.code, e.message))?;
        admission::validate(cfg, &bundle, admission::clock())?;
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
    Ok(bundles)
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
        stores(cfg, &scope)?;
        let idle = transaction_only || recovery;
        Ok(Self {
            role,
            scope,
            identity,
            peers: if recovery {
                Default::default()
            } else {
                delegation::peers(cfg)?
            },
            bundles: if idle {
                Default::default()
            } else {
                packages(cfg, managed)?
            },
            connections: number(cfg, "connections", CONNECTIONS)?,
            renewals,
            cfg: cfg.clone(),
        })
    }
    pub fn cfg(&self) -> &Value {
        &self.cfg
    }
    /// Whether a configured package runs its handlers in containers.
    pub fn contained(&self) -> bool {
        self.bundles.values().any(|bundle| bundle.contained())
    }

    pub fn open(&self) -> Outcome<Cluster> {
        let (cfg, control) = (&self.cfg, self.role.control());
        let initialize = control && cfg["bootstrap"] == true;
        let db = Store::open_guarded(
            text(cfg, "database")?.into(),
            self.scope.clone(),
            text(cfg, "generation")?.into(),
            initialize,
            &cfg["durability"],
        )?;
        db.allow_connections(self.connections, self.renewals);
        db.write(|t| {
            let known = t.get("meta", "deployment")?;
            // The first Control is still at work.
            checked(!known.is_null() || initialize, "authority_closed")?;
            checked(known.is_null() || known == self.identity, "scope_mismatch")?;
            material::initialize(t, cfg, control)?;
            scheduling::initialize(t, cfg, control)?;
            coordination::initialize(t, cfg, control)?;
            if control {
                retention::initialize(t, cfg)?;
            }
            if control && cfg["managed_release"] == true {
                release::distribution::initialize(t, cfg)?;
            }
            if known.is_null() {
                t.put("meta", "deployment", &self.identity, None)?;
            }
            Ok(())
        })?;
        delegation::connect(cfg, &self.peers)?;
        let (objects, mirror) = stores(cfg, &self.scope)?;
        let ttl = cfg["lease_ms"]
            .as_u64()
            .unwrap_or(30000)
            .clamp(1000, 120000);
        Ok(Cluster {
            db,
            peers: self.peers.clone(),
            objects,
            mirror,
            cfg: cfg.clone(),
            bundles: self.bundles.clone(),
            dynamic: Default::default(),
            node: format!("{}-{}", cfg["node"].as_str().unwrap_or("runtime"), id()),
            ttl,
            unsure: Default::default(),
            running: Default::default(),
            word: Default::default(),
        })
    }
}
