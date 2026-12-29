//! The deployments one process serves: its own and those of `catalog` or `runtime_pool`. Each is
//! loaded for itself. One whose database is away is asked again until it answers. One that is
//! configured wrongly is not. Neither of them stops the others.
use super::*;
use deployment::{Plan, Role};
use devdesk_adapters::service_cluster::hold;
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{OnceLock, RwLock, mpsc},
    thread,
    time::Instant,
};

/// Until a database that did not answer is asked again.
const AGAIN: Duration = Duration::from_secs(1);
/// The process reports that it works once every member was tried, but not later than this.
const FIRST: Duration = Duration::from_secs(10);

/// What this process knows about one member.
enum State {
    Waiting(Reason),
    Refused(Reason),
    Open(Arc<Cluster>),
}
/// Why a member cannot be used, and since when.
#[derive(Clone)]
pub(super) struct Reason {
    pub code: String,
    pub since: u64,
    /// Nobody asks again before the process starts again.
    pub refused: bool,
}
impl Reason {
    /// The code without what it says about the configuration.
    pub fn short(&self) -> &str {
        self.code.split(' ').next().unwrap_or_default()
    }
    /// The fields in which the configuration contradicts the rules in force.
    pub fn fields(&self) -> Option<Vec<&str>> {
        policy::named(&self.code)
    }
    pub fn shown(&self) -> Value {
        let mut shown = json!({"status":if self.refused {"refused"} else {"waiting"},
            "reason":self.short(),"since":self.since});
        if let Some(fields) = self.fields() {
            shown["fields"] = json!(fields);
        }
        shown
    }
}

pub(super) struct Slot {
    /// The alias in the catalog, or the file of a pool member. Empty for the process itself.
    pub name: String,
    pub cfg: Value,
    role: Role,
    path: String,
    /// `None`: the process itself says how many.
    renewals: Option<usize>,
    /// Read again only while the file contradicts the rules.
    plan: RwLock<Option<Arc<Plan>>>,
    state: RwLock<State>,
    /// Only one member may use up its health checks.
    pub probes: tokio::sync::Semaphore,
    /// Of the main deployment: everything beside it.
    others: OnceLock<Vec<Arc<Slot>>>,
}
pub(super) type Members = Vec<Arc<Slot>>;

/// Whether the reason may pass by itself. A database that answers and says no does not change
/// its mind, and neither does a file, except one that is not yet what the others agreed on.
fn passes(code: &str) -> bool {
    use kernel::failure::{Class, registered};
    let code = code.split(' ').next().unwrap_or_default();
    match code {
        "database_refused" | "generation_replaced" => false,
        // The first Control creates the tables.
        "schema_missing" => true,
        _ => matches!(
            registered(code),
            Some(Class::Store | Class::Busy | Class::Unavailable)
        ),
    }
}

/// What the file of a member says, and what follows from it.
fn planned(
    role: Role,
    member: bool,
    path: &str,
    renewals: Option<usize>,
) -> (Value, Outcome<Plan>) {
    let cfg = match private_config(path) {
        Ok(cfg) => cfg,
        Err(code) => return (Value::Null, Err(code)),
    };
    let plan = alone(role, member, &cfg)
        .and_then(|()| match renewals {
            Some(renewals) => Ok(renewals),
            None => number(&cfg, "parallel_requests", 1),
        })
        .and_then(|renewals| Plan::new(role, &cfg, renewals));
    (cfg, plan.map(|plan| plan.from(path)))
}

impl Slot {
    fn read(role: Role, name: String, path: &str, renewals: Option<usize>) -> Self {
        let (cfg, plan) = planned(role, !name.is_empty(), path, renewals);
        let reason = |code: &str, refused| Reason {
            code: code.into(),
            since: admission::clock(),
            refused,
        };
        let state = match &plan {
            Ok(_) => State::Waiting(reason("opening", false)),
            Err(code) => State::Refused(reason(code, true)),
        };
        Self {
            name,
            cfg,
            role,
            path: path.to_owned(),
            renewals,
            plan: RwLock::new(plan.ok().map(Arc::new)),
            state: RwLock::new(state),
            probes: tokio::sync::Semaphore::new(16),
            others: OnceLock::new(),
        }
    }
    /// The service, if this process may work for it.
    pub fn cluster(&self) -> Option<Arc<Cluster>> {
        self.opened().filter(|cluster| cluster.differs().is_none())
    }
    /// The same although the file of this process may contradict the rules in force.
    pub fn opened(&self) -> Option<Arc<Cluster>> {
        match &*self.state.read().unwrap_or_else(|p| p.into_inner()) {
            State::Open(cluster) => Some(cluster.clone()),
            _ => None,
        }
    }
    pub fn reason(&self) -> Option<Reason> {
        match &*self.state.read().unwrap_or_else(|p| p.into_inner()) {
            State::Waiting(reason) | State::Refused(reason) => Some(reason.clone()),
            State::Open(cluster) => cluster.differs().map(|why| Reason {
                code: why.code(),
                since: why.since,
                refused: false,
            }),
        }
    }
    pub fn refused(&self) -> Option<String> {
        self.reason()
            .filter(|reason| reason.refused)
            .map(|reason| reason.code)
    }
    pub fn others(&self) -> &[Arc<Slot>] {
        self.others.get().map(Vec::as_slice).unwrap_or_default()
    }
    /// Whether a package of this member runs its handlers in containers.
    pub fn contained(&self) -> bool {
        match self.opened() {
            Some(cluster) => cluster.contained(),
            None => self.plan().is_some_and(|plan| plan.contained()),
        }
    }
    fn plan(&self) -> Option<Arc<Plan>> {
        self.plan.read().unwrap_or_else(|p| p.into_inner()).clone()
    }
    /// The file as it is now, unless it cannot be used or names another scope.
    fn reread(&self, before: Arc<Plan>) -> Arc<Plan> {
        let (_, read) = planned(self.role, !self.name.is_empty(), &self.path, self.renewals);
        let Some(new) = read.ok().filter(|new| new.scope() == before.scope()) else {
            return before;
        };
        let new = Arc::new(new);
        *self.plan.write().unwrap_or_else(|p| p.into_inner()) = Some(new.clone());
        new
    }
    pub fn title(&self) -> String {
        title(&self.cfg).unwrap_or_else(|| self.name.clone())
    }

    /// Returns whether somebody has to try again.
    fn open(&self) -> bool {
        let Some(mut plan) = self.plan() else {
            return false;
        };
        if self.reason().is_some_and(|why| why.fields().is_some()) {
            plan = self.reread(plan);
        }
        let opened = plan.open().and_then(|cluster| {
            let cluster = Arc::new(cluster);
            // Database clients cannot be closed on an async thread, where the process ends.
            std::mem::forget(cluster.clone());
            let mut jobs = background::jobs(&cluster, self.role)?;
            if self.role == Role::Control && cluster.cfg["recovery_only"] != true {
                jobs.extend(alerts::jobs(&cluster, self.others().to_vec())?);
            }
            Ok((cluster, jobs))
        });
        let before = self.reason();
        let next = match opened {
            Ok((cluster, jobs)) => {
                background::enlist(&cluster, jobs);
                if before.is_some_and(|reason| reason.code != "opening") {
                    let _about = cluster.about(None);
                    journal::write(Info, "service.available", json!({}));
                }
                State::Open(cluster)
            }
            Err(code) => {
                let refused = !passes(&code);
                let same = before.filter(|reason| reason.code == code);
                if same.is_none() {
                    let (level, event) = if refused {
                        (Error, "service.refused")
                    } else {
                        (Warn, "service.unavailable")
                    };
                    let _about = journal::about(&self.title(), None);
                    journal::failed(level, event, &code, json!({}));
                }
                let since = same.map_or_else(admission::clock, |reason| reason.since);
                let reason = Reason {
                    code,
                    since,
                    refused,
                };
                if refused {
                    State::Refused(reason)
                } else {
                    State::Waiting(reason)
                }
            }
        };
        let again = matches!(next, State::Waiting(_));
        *self.state.write().unwrap_or_else(|p| p.into_inner()) = next;
        background::wake();
        again
    }
}

/// A member brings nothing that belongs to the process.
fn alone(role: Role, member: bool, cfg: &Value) -> Outcome<()> {
    let process: (&[&str], &str) = match role {
        _ if !member => (&[], ""),
        Role::Control => (&["catalog", "metrics"], "recursive_catalog"),
        _ => (
            &["runtime_pool", "tokens", "containers", "metrics"],
            "invalid_pool_member",
        ),
    };
    checked(
        process.0.iter().all(|key| cfg.get(*key).is_none()),
        process.1,
    )
}

fn absolute(path: &Value, code: &str) -> Outcome<String> {
    path.as_str()
        .filter(|p| Path::new(p).is_absolute())
        .map(str::to_owned)
        .ok_or_else(|| code.into())
}

/// The names and files of the members the main configuration lists.
fn listed(role: Role, cfg: &Value) -> Outcome<Vec<(String, String)>> {
    match (role, cfg.get("catalog"), cfg.get("runtime_pool")) {
        (Role::Control, Some(map), _) => map
            .as_object()
            .ok_or("invalid_catalog")?
            .iter()
            .map(|(alias, path)| {
                checked(
                    !alias.is_empty()
                        && alias.len() <= 64
                        && alias
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
                    "bad_alias",
                )?;
                Ok((alias.clone(), absolute(path, "bad_config")?))
            })
            .collect(),
        (Role::Runtime, _, Some(files)) => files
            .as_array()
            .ok_or("invalid_runtime_pool")?
            .iter()
            .map(|file| {
                let path = absolute(file, "invalid_pool_path")?;
                Ok((path.clone(), path))
            })
            .collect(),
        _ => Ok(vec![]),
    }
}

/// Two members with one scope would both write it, and a catalog finds a service by its identity.
/// Nobody can tell which of the two is meant.
pub(super) fn distinct(role: Role, all: &mut dyn Iterator<Item = &Value>) -> Outcome<()> {
    let (mut scopes, mut services) = (BTreeSet::new(), BTreeSet::new());
    for cfg in all.filter(|cfg| !cfg.is_null()) {
        checked(
            scopes.insert(hash(&(&cfg["tenant"], &cfg["namespace"])))
                && (role != Role::Control
                    || services.insert(hash(&(
                        &cfg["tenant"],
                        &cfg["project_id"],
                        &cfg["service"],
                        &cfg["version"],
                    )))),
            "duplicate_service",
        )?;
    }
    Ok(())
}

/// Reads every configuration. The main one belongs to the process itself, so that its faults, and
/// a list of members that contradicts itself, end the process.
pub(super) fn read(role: Role) -> Outcome<Members> {
    let path = std::env::var("DEVDESK_CLUSTER_CONFIG").map_err(|_| "missing_config")?;
    let main = Slot::read(role, String::new(), &path, None);
    let node = main.cfg["node"].as_str().map(str::to_owned);
    journal::begin(role.name(), &node.unwrap_or_else(machine));
    check::tell(role, false, &main.cfg);
    if let Some(code) = main.refused() {
        return Err(code);
    }
    let renewals = number(&main.cfg, "parallel_requests", 1)?;
    let members = listed(role, &main.cfg)?
        .into_iter()
        .map(|(name, path)| Arc::new(Slot::read(role, name, &path, Some(renewals))))
        .collect::<Members>();
    for slot in &members {
        let _about = journal::about(&slot.title(), None);
        check::tell(role, true, &slot.cfg);
        if let Some(code) = slot.refused() {
            journal::failed(Error, "service.refused", &code, json!({}));
        }
    }
    let _ = main.others.set(members.clone());
    let all: Members = std::iter::once(Arc::new(main)).chain(members).collect();
    for slot in all.iter().filter(|slot| slot.plan().is_some()) {
        durability::warn(&slot.title(), &slot.cfg);
    }
    distinct(role, &mut all.iter().map(|slot| &slot.cfg))?;
    Ok(all)
}

/// The members, together with those that use the same database.
pub(super) fn neighbours(all: &[Arc<Slot>]) -> Vec<Members> {
    let mut found = BTreeMap::<&str, Members>::new();
    for slot in all {
        if let Some(database) = slot.cfg["database"].as_str() {
            found.entry(database).or_default().push(slot.clone());
        }
    }
    found.into_values().collect()
}

/// Opens the members of one database one after the other, and those that have to wait again and
/// again. Ends when nobody waits any more.
fn attend(all: &Members, mut waiting: Members, tried: mpsc::Sender<()>) {
    let mut tried = Some(tried);
    let _known = waiting
        .first()
        .and_then(|slot| hold(slot.cfg["database"].as_str()?, &slot.cfg["durability"]).ok());
    loop {
        let before = waiting.len();
        waiting.retain(|slot| !lease::leaving() && slot.open());
        drop(tried.take());
        if waiting.len() < before {
            startup::tell(&format!("STATUS={}", status(all)));
        }
        if all.iter().all(|slot| slot.refused().is_some()) {
            // Nothing is left to do for this process.
            lease::leave();
        }
        if waiting.is_empty() {
            return;
        }
        let end = Instant::now() + AGAIN;
        while Instant::now() < end && !lease::leaving() {
            thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Returns after the first attempt for every member. Only the main deployment can end the process,
/// and only here: later the others depend on it.
pub(super) fn open(all: &Members) -> Outcome<()> {
    let (tried, done) = mpsc::channel::<()>();
    for members in neighbours(all) {
        let tried = tried.clone();
        let members = members.into_iter().filter(|m| m.plan().is_some()).collect();
        let all = all.clone();
        thread::spawn(move || attend(&all, members, tried));
    }
    drop(tried);
    // Nobody sends. The channel closes with the last first attempt.
    let _ = done.recv_timeout(FIRST);
    if let Some(code) = all[0].refused() {
        return Err(code);
    }
    // Control still has to acquire its listening socket. A failed bind
    // must fail systemctl start, even when every database opened.
    if all[0].role != Role::Control {
        ready(all);
    }
    Ok(())
}

pub(super) fn ready(all: &Members) {
    startup::tell(&format!("READY=1\nSTATUS={}", status(all)));
}

/// For the service manager.
fn status(all: &Members) -> String {
    let missing: Vec<_> = all
        .iter()
        .filter_map(|slot| Some(format!("{}: {}", slot.title(), slot.reason()?.short())))
        .collect();
    if missing.is_empty() {
        format!("{} services", all.len())
    } else {
        format!("unavailable: {}", missing.join(", "))
    }
}

/// The reason why each member cannot be used now, or null. Every database is asked once, through
/// one of its members. The answer comes within the time a load balancer waits.
pub(super) fn look(all: &[Arc<Slot>]) -> Vec<(Arc<Slot>, Option<Reason>)> {
    let end = Instant::now() + Duration::from_millis(1200);
    let asked: Vec<_> = neighbours(all)
        .into_iter()
        .map(|members| {
            let (say, hear) = mpsc::channel();
            let open = members.iter().find_map(|slot| slot.cluster());
            if let Some(cluster) = open {
                thread::spawn(move || say.send(cluster.db.ready().err()));
            }
            (members, hear)
        })
        .collect();
    let mut found = vec![];
    for (members, hear) in asked {
        let answer = hear.recv_timeout(end.saturating_duration_since(Instant::now()));
        let away = answer.unwrap_or_else(|_| Some("runtime_storage".into()));
        for slot in members {
            let now = slot.reason().or_else(|| {
                away.clone().map(|code| Reason {
                    code,
                    since: admission::clock(),
                    refused: false,
                })
            });
            found.push((slot, now));
        }
    }
    // One whose file could not be read names no database.
    for slot in all.iter().filter(|slot| slot.cfg["database"].is_null()) {
        found.push((slot.clone(), slot.reason()));
    }
    found
}

/// The other services of this Control that cannot be used now.
pub(super) fn away(c: &Cluster, others: &[Arc<Slot>], health: &mut Value) {
    if others.is_empty() {
        return;
    }
    let missing: Vec<_> = look(others)
        .into_iter()
        .filter_map(|(other, why)| {
            let mut row = why?.shown();
            row["alias"] = json!(other.name);
            row["service"] = other.cfg["service"].clone();
            Some(row)
        })
        .collect();
    alerts::unavailable(c, &missing, health);
    health["unavailable_services"] = json!(missing);
}
/// Those whose configuration contradicts the rules in force, with the fields.
pub(super) fn differing(found: &[(Arc<Slot>, Option<Reason>)]) -> Vec<Value> {
    let named = |(slot, why): &(Arc<Slot>, Option<Reason>)| {
        let fields = why.as_ref()?.fields()?;
        Some(json!({"service":slot.cfg["service"],"fields":fields}))
    };
    found.iter().filter_map(named).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_can_pass_is_asked_again() {
        for code in [
            "runtime_storage",
            "authority_closed",
            "durability_unavailable",
            "standby_unavailable",
            "failover_unproven",
            "schema_missing",
            "writer_unavailable",
            "configuration_differs trusted_keys, limits",
        ] {
            assert!(passes(code), "{code}");
        }
        for code in [
            "scope_mismatch",
            "generation_replaced",
            "database_refused",
            "invalid_database",
            "schema_outdated",
            "schema_newer",
            "control_policy_drift",
            "coordination_mismatch",
            "package_io",
            "invalid_listen 1: expected an IP address of this machine",
        ] {
            assert!(!passes(code), "{code}");
        }
    }

    #[test]
    fn a_directory_that_contradicts_itself_is_refused_and_has_no_fixed_size() {
        let files: serde_json::Map<_, _> = (0..200)
            .map(|n| (format!("s{n}"), json!(format!("/etc/{n}.json"))))
            .collect();
        let found = listed(Role::Control, &json!({"catalog":files})).unwrap();
        assert_eq!(found.len(), 200);
        for (wrong, code) in [
            (json!({"a/b":"/x"}), "bad_alias"),
            (json!({"a":"x"}), "bad_config"),
            (json!([]), "invalid_catalog"),
        ] {
            let cfg = json!({"catalog":wrong});
            assert_eq!(listed(Role::Control, &cfg).unwrap_err(), code);
        }
        let slot = |namespace: &str| {
            let mut slot = Slot::read(Role::Runtime, "x".into(), "/nowhere", Some(1));
            assert_eq!(slot.refused().as_deref(), Some("config_io"));
            slot.cfg = json!({"tenant":"t","namespace":namespace,"project_id":namespace,
                "service":"s","version":1});
            Arc::new(slot)
        };
        let alike = |role, all: &[Arc<Slot>]| distinct(role, &mut all.iter().map(|one| &one.cfg));
        assert!(alike(Role::Control, &[slot("a"), slot("b")]).is_ok());
        assert_eq!(
            alike(Role::Runtime, &[slot("a"), slot("a")]).unwrap_err(),
            "duplicate_service"
        );
    }
}
