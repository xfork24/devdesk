//! The requests one Runtime executes at the same time. One thread claims for all of them, so the
//! rotation between tenants, projects and services stays fair. Each request then has its own
//! thread, lease and handler: what ends one of them does not touch the others.
use super::*;
use devdesk_adapters::service_cluster::{Rest, SCAN, Watch};
use std::{
    collections::{BTreeSet, VecDeque},
    sync::{MutexGuard, mpsc},
    thread,
    time::Instant,
};

/// Until the next look when a due request could not be claimed here.
const BUSY: Duration = Duration::from_millis(150);

type Service = Arc<Cluster>;
type Project = VecDeque<Member>;
type Tenant = VecDeque<Project>;
type Pool = VecDeque<Tenant>;

type Claimed = (Service, Value, Instant);

/// One service of the pool, and what this process knows about its queue.
struct Member {
    service: Service,
    watch: Watch,
    /// When this node last said that it waits for requests it has worked on before.
    waits: Option<Instant>,
}
impl Member {
    fn new(service: Service) -> Self {
        Self {
            watch: service.db.watch(&["request"]),
            service,
            waits: None,
        }
    }
    /// A request, or when to look again.
    fn claim(&mut self) -> Result<Claimed, Instant> {
        let c = &self.service;
        if !node::usable(c) || c.crowded() {
            return Err(Instant::now() + BUSY);
        }
        let stirs = c.db.stirs(&mut self.watch);
        if stirs == Ok(false) && !c.unsure() {
            self.wait();
            return Err(self.watch.again());
        }
        let asked = Instant::now();
        match stirs.and_then(|_| worker::claim(c)) {
            Ok(Some(r)) => {
                self.waits = None;
                return Ok((c.clone(), r, asked));
            }
            Err(e) => eprintln!("claim: {e}"),
            Ok(None) => (),
        }
        self.watch.pause(BUSY);
        self.wait();
        Err(self.watch.again())
    }
    /// Keeps the word that this node is free, so that others leave it the requests it knows.
    fn wait(&mut self) {
        if self
            .waits
            .is_some_and(|at| at.elapsed() < coordination::WAITS / 2)
        {
            return;
        }
        match coordination::waits(&self.service, true) {
            Ok(()) => self.waits = Some(Instant::now()),
            Err(e) => eprintln!("idle: {e}"),
        }
    }
}

// Move only the selected prefix, not the entire partition, to the tail.
// An empty or temporarily unavailable service never monopolizes the worker.
fn take(pool: &mut Pool) -> Result<Claimed, Instant> {
    let mut again = Instant::now() + SCAN;
    for _ in 0..pool.len() {
        pool.rotate_left(1);
        let Some(tenant) = pool.back_mut() else {
            break;
        };
        for _ in 0..tenant.len() {
            tenant.rotate_left(1);
            let Some(project) = tenant.back_mut() else {
                break;
            };
            for _ in 0..project.len() {
                project.rotate_left(1);
                let Some(member) = project.back_mut() else {
                    break;
                };
                match member.claim() {
                    Ok(claimed) => return Ok(claimed),
                    Err(next) => again = again.min(next),
                }
            }
        }
    }
    Err(again)
}

pub(super) fn run(first: Service) -> Outcome<()> {
    let limit = number(&first.cfg, "parallel_requests", 1)?;
    let mut all = vec![first.clone()];
    if let Some(entries) = first.cfg.get("runtime_pool") {
        let entries = entries
            .as_array()
            .filter(|v| v.len() <= 63)
            .ok_or("invalid_runtime_pool")?;
        for file in entries {
            let path = file
                .as_str()
                .filter(|p| std::path::Path::new(p).is_absolute())
                .ok_or("invalid_pool_path")?;
            let mut c = Cluster::open_path(false, path)?;
            checked(
                ["runtime_pool", "tokens", "containers"]
                    .iter()
                    .all(|key| c.cfg.get(*key).is_none()),
                "invalid_pool_member",
            )?;
            let work = number(&c.cfg, "connections", CONNECTIONS)?;
            c.db.allow_connections(work, limit);
            all.push(Arc::new(c));
        }
    }
    node::watch(&all);
    let members = all.clone();
    let mut grouped = BTreeMap::<String, BTreeMap<String, Project>>::new();
    let mut seen = std::collections::BTreeSet::new();
    for c in all {
        let tenant = text(&c.cfg, "tenant")?.to_owned();
        let project = text(&c.cfg, "project_id")?.to_owned();
        checked(
            seen.insert((tenant.clone(), text(&c.cfg, "namespace")?.to_owned())),
            "duplicate_scope",
        )?;
        if c.cfg["managed_release"] == true {
            let member = c.clone();
            thread::spawn(move || {
                loop {
                    if let Err(e) = member.report() {
                        eprintln!("release report: {e}")
                    }
                    thread::sleep(Duration::from_secs(3))
                }
            });
            if !Arc::ptr_eq(&c, &first) {
                let extra = c.clone();
                thread::spawn(move || {
                    loop {
                        if let Err(e) = extra.warm() {
                            eprintln!("package refresh: {e}")
                        }
                        thread::sleep(Duration::from_secs(3))
                    }
                });
            }
        }
        grouped
            .entry(tenant)
            .or_default()
            .entry(project)
            .or_default()
            .push_back(Member::new(c));
    }
    let mut pool: Pool = grouped
        .into_values()
        .map(|g| g.into_values().collect())
        .collect();
    startup::tell("READY=1");
    let done = execute(&mut pool, limit);
    for c in &members {
        node::left(c);
        if let Err(e) = coordination::waits(c, false) {
            eprintln!("idle: {e}");
        }
    }
    done
}

/// One claim. The same request may be claimed again before the thread of its last turn is gone.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Turn(String, u64);

/// Says that a request ended, and whether its thread is sound.
struct Place(mpsc::Sender<bool>);
impl Drop for Place {
    fn drop(&mut self) {
        let _ = self.0.send(!thread::panicking());
        background::wake();
    }
}

/// Claims while a place is free. A process that was asked to stop claims nothing more and ends
/// when its requests have committed their step or were given back.
fn execute(pool: &mut Pool, limit: usize) -> Outcome<()> {
    let (ended, ends) = mpsc::channel::<bool>();
    thread::scope(|threads| {
        let (mut busy, mut rest) = (0, Rest::default());
        while !lease::leaving() {
            node::recheck();
            while let Ok(sound) = ends.try_recv() {
                busy -= 1;
                if !sound {
                    lease::leave();
                    return Err("worker_exit".into());
                }
            }
            // With every place taken only the end of a request matters.
            let mut again = Instant::now() + SCAN;
            if busy < limit {
                match take(pool) {
                    Ok((c, r, asked)) => {
                        busy += 1;
                        let place = Place(ended.clone());
                        let mine = c.start(&r)?;
                        threads.spawn(move || {
                            let _place = place;
                            if let Err(e) = worker::execute(&c, r, asked) {
                                eprintln!("request interrupted: {e}")
                            }
                            c.end(&mine);
                        });
                        continue;
                    }
                    Err(next) => again = next,
                }
            }
            rest.until(again);
        }
        Ok(())
    })
}

impl Cluster {
    fn local(&self) -> MutexGuard<'_, BTreeSet<Turn>> {
        self.running.lock().unwrap_or_else(|p| p.into_inner())
    }
    /// The answer to a claim was lost.
    pub(super) fn doubt(&self) {
        let until = Instant::now() + Duration::from_millis(self.ttl);
        *self.unsure.lock().unwrap_or_else(|p| p.into_inner()) = Some(until);
    }
    pub(super) fn unsure(&self) -> bool {
        let until = *self.unsure.lock().unwrap_or_else(|p| p.into_inner());
        until.is_some_and(|until| Instant::now() < until)
    }
    pub(super) fn running(&self) -> Vec<String> {
        self.local().iter().map(|turn| turn.0.clone()).collect()
    }
    fn start(&self, r: &Value) -> Outcome<Turn> {
        let epoch = r["epoch"].as_u64().ok_or("invalid_checkpoint")?;
        let turn = Turn(text(r, "id")?.to_owned(), epoch);
        self.local().insert(turn.clone());
        Ok(turn)
    }
    fn end(&self, turn: &Turn) {
        self.local().remove(turn);
    }
    /// Whether this process runs as many requests of the service as its package allows.
    fn crowded(&self) -> bool {
        let known = self.dynamic.read().unwrap_or_else(|p| p.into_inner());
        self.bundles
            .values()
            .chain(known.values())
            .filter_map(|b| b.contract()["limits"]["concurrency"].as_u64())
            .min()
            .is_some_and(|limit| self.local().len() as u64 >= limit)
    }
}
