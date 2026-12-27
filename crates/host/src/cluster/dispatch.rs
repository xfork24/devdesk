//! The requests one Runtime executes at the same time. One thread claims for all of them, so the
//! rotation between tenants, projects and services stays fair. Each request then has its own
//! thread, lease and handler: what ends one of them does not touch the others.
use super::*;
use std::{
    collections::{BTreeSet, VecDeque},
    sync::{MutexGuard, mpsc},
    thread,
    time::Instant,
};

const IDLE: Duration = Duration::from_millis(150);

type Service = Arc<Cluster>;
type Project = VecDeque<Service>;
type Tenant = VecDeque<Project>;
type Pool = VecDeque<Tenant>;

// Move only the selected prefix, not the entire partition, to the tail.
// An empty or temporarily unavailable service never monopolizes the worker.
fn take(pool: &mut Pool) -> Option<(Service, Value, Instant)> {
    for _ in 0..pool.len() {
        pool.rotate_left(1);
        let tenant = pool.back_mut()?;
        for _ in 0..tenant.len() {
            tenant.rotate_left(1);
            let project = tenant.back_mut()?;
            for _ in 0..project.len() {
                project.rotate_left(1);
                let service = project.back()?;
                if !node::usable(service) || service.crowded() {
                    continue;
                }
                let asked = Instant::now();
                match worker::claim(service) {
                    Ok(Some(r)) => return Some((service.clone(), r, asked)),
                    Err(e) => eprintln!("claim: {e}"),
                    Ok(None) => (),
                }
            }
        }
    }
    None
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
                c.cfg.get("runtime_pool").is_none() && c.cfg.get("tokens").is_none(),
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
            .push_back(c);
    }
    let mut pool: Pool = grouped
        .into_values()
        .map(|g| g.into_values().collect())
        .collect();
    let done = execute(&mut pool, limit);
    members.iter().for_each(|c| node::left(c));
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
    }
}

/// Claims while a place is free. A process that was asked to stop claims nothing more and ends
/// when its requests have committed their step or were given back.
fn execute(pool: &mut Pool, limit: usize) -> Outcome<()> {
    let (ended, ends) = mpsc::channel();
    thread::scope(|threads| {
        let mut busy = 0;
        while !lease::leaving() {
            node::recheck();
            if busy < limit
                && let Some((c, r, asked)) = take(pool)
            {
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
                if busy < limit {
                    continue;
                }
            }
            let mut end = ends.recv_timeout(IDLE).ok();
            while let Some(sound) = end {
                busy -= 1;
                if !sound {
                    lease::leave();
                    return Err("worker_exit".into());
                }
                end = ends.try_recv().ok();
            }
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
