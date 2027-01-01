//! Disposable, project-local scheduling hints. Each project has at most
//! one outstanding refresh. No SQL under the queue lock, and no cached
//! admission grants. New engines and writer counts are reconciled directly.
use super::*;
use devdesk_core::read_models::SchedulingHints;
use std::{
    sync::{Weak, atomic::AtomicU64},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(super) struct Candidates {
    pub hints: SchedulingHints,
    pub drivers: Vec<String>,
}

struct Entry {
    engine: Weak<Engine>,
    generation: u64,
    result: Candidates,
    observed: Instant,
    observed_wall: u64,
    deferred: bool,
    reconcile: bool,
}
impl Entry {
    fn due(&self, generation: u64, now: u64, fallback: Duration) -> bool {
        self.reconcile
            || self.generation != generation
            || self
                .result
                .hints
                .next_wake_ms
                .is_some_and(|at| self.observed_wall < at && at <= now)
            || now < self.observed_wall
            || (self.result.hints.pending && self.observed.elapsed() >= self.recheck(fallback))
    }
    /// Stages that act on committed facts become due with the generation or a deadline, and
    /// this is only their fallback, the same second as in `Background::stage_due`. A running
    /// conversation is polled on every tick whether or not the hints are read again. The other
    /// stages poll something outside the database.
    fn recheck(&self, fallback: Duration) -> Duration {
        let hints = &self.result.hints;
        let committed = hints.stages.iter().all(|stage| {
            scheduler::waits_for_a_commit(stage) || *stage == SchedulingStage::Conversations
        });
        if committed {
            fallback
        } else {
            Duration::from_millis(75)
        }
    }
}
struct Offer {
    id: String,
    since: Instant,
}
/// The roots of one project that wait for a worker, the longest wait first.
#[derive(Default)]
struct DriverQueue(std::collections::VecDeque<Offer>);
impl DriverQueue {
    /// Takes over what is due now. A root that already waited keeps its place.
    fn renew(&mut self, due: &[String]) {
        let mut fresh: std::collections::BTreeSet<_> = due.iter().collect();
        self.0.retain(|offer| fresh.remove(&offer.id));
        self.0
            .extend(due.iter().filter(|id| fresh.remove(id)).map(|id| Offer {
                id: id.clone(),
                since: Instant::now(),
            }));
    }
    fn admitted(&mut self, id: &str) {
        self.0.retain(|offer| offer.id != id);
    }
}
type Queues = BTreeMap<String, (Weak<Engine>, DriverQueue)>;

/// How long what a stage judged stands without a commit.
const FALLBACK: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Ready {
    /// A test that lifts the fallback sees only what a commit wakes.
    #[cfg(test)]
    pub only_commits: std::sync::atomic::AtomicBool,
    drivers: Mutex<Queues>,
    entries: Mutex<BTreeMap<String, Entry>>,
    pub deadline: AtomicU64,
    sweep: AtomicU64,
    // Ids only. The current engine set and generation always win over queued work.
    pending: Mutex<std::collections::VecDeque<String>>,
}

/// The worker of one root. Its stage is named like the others, by position.
pub(super) fn driver_key(project: &str, driver: &str) -> String {
    let phase = SchedulingStage::ALL
        .iter()
        .position(|stage| *stage == SchedulingStage::Drivers)
        .unwrap();
    format!("{project}:driver:{driver}:{phase}")
}

/// What a stage that waits for a commit compares. Messages and calls in progress do not move it.
pub(super) fn revision(e: &Engine) -> Result<u64> {
    match e.store.work_generation() {
        Some(value) => Ok(value),
        None => e.store.scheduling_revision(),
    }
}

fn query(project: &str, engine: &Arc<Engine>) -> Result<Candidates> {
    let began = Instant::now();
    let started_at_ms = crate::performance_logging().then(crate::wall_time_ms);
    let _trace = performance::Span::new("scheduler.refresh");
    let hints = engine.scheduling_hints()?;
    let drivers = if hints.live && hints.stages.contains(&SchedulingStage::Drivers) {
        let _page = performance::Span::new("scheduler.driver_page");
        engine.rust_drivers()?
    } else {
        Vec::new()
    };
    if crate::performance_logging() {
        eprintln!(
            "{}",
            json!({"type":"scheduler_project","started_at_ms":started_at_ms,"project":project,"ready":hints.stages.len(),"drivers":drivers.len(),"running":hints.running_conversations,"ms":began.elapsed().as_secs_f64()*1000.})
        );
    }
    Ok(Candidates { hints, drivers })
}

impl Ready {
    pub fn fallback(&self) -> Duration {
        #[cfg(test)]
        if self.only_commits.load(Ordering::Acquire) {
            return Duration::MAX;
        }
        FALLBACK
    }
    pub fn prune(&self) -> Result<()> {
        self.drivers
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?
            .retain(|_, (e, _)| e.strong_count() > 0);
        let mut entries = self
            .entries
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?;
        entries.retain(|_, entry| entry.engine.strong_count() > 0);
        // Events and deadlines drive the fast path. Reconcile missed signals
        // in small rotating slices, never expire all idle projects together.
        let len = entries.len();
        let count = len.min(4);
        let offset = self.sweep.fetch_add(count as u64, Ordering::Relaxed) as usize;
        for (idx, entry) in entries.values_mut().enumerate() {
            if (idx + len - offset % len) % len < count
                && entry.observed.elapsed() >= Duration::from_secs(10)
            {
                entry.reconcile = true;
            }
        }
        Ok(())
    }

    fn refresh(&self, project: &str, engine: &Arc<Engine>, deferred: bool) -> Result<Candidates> {
        let Some(generation) = engine.store.hint_generation() else {
            return query(project, engine);
        };
        // Observe BEFORE the query: a racing commit must leave this entry dirty.
        let observed_wall = crate::wall_time_ms() as u64;
        let result = query(project, engine)?;
        if engine.store.confirmed_writers() != Some(result.hints.running_conversations) {
            engine.store.active_conversation_count()?;
        }
        let entry = Entry {
            engine: Arc::downgrade(engine),
            generation,
            result: result.clone(),
            observed: Instant::now(),
            observed_wall,
            deferred,
            reconcile: false,
        };
        self.entries
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?
            .insert(project.into(), entry);
        Ok(result)
    }

    /// None queues a refresh. A worker that turned a reservation into a running writer has
    /// committed that, so the count is only reused while nothing was committed. After a
    /// commit a project with conversations is read at once.
    pub fn candidates(
        &self,
        project: &str,
        engine: &Arc<Engine>,
        defer: bool,
    ) -> Result<Option<Candidates>> {
        let Some(generation) = engine.store.hint_generation() else {
            return query(project, engine).map(Some);
        };
        let previous = {
            let mut entries = self
                .entries
                .lock()
                .map_err(|e| err("scheduler", e.to_string()))?;
            entries
                .get_mut(project)
                .filter(|e| e.engine.ptr_eq(&Arc::downgrade(engine)))
                .map(|e| {
                    let dirty = e.due(generation, crate::wall_time_ms() as u64, self.fallback())
                        || engine.store.confirmed_writers()
                            != Some(e.result.hints.running_conversations);
                    if !dirty {
                        e.deferred = false;
                    }
                    (dirty, e.result.clone(), e.deferred)
                })
        };
        if let Some((dirty, mut cached, was_deferred)) = previous {
            if !dirty {
                performance::record("scheduler.cache_hit", 0.);
                cached.hints = engine.buffered_hints(cached.hints)?;
                return Ok(Some(cached));
            }
            let talking = cached.hints.running_conversations > 0
                || cached
                    .hints
                    .stages
                    .contains(&SchedulingStage::Conversations);
            // Do not keep deferring under a continuous stream of commits.
            // A refresh invalidated before its first use gets a direct retry.
            if defer && !was_deferred && !talking {
                performance::record("scheduler.queued_refresh", 0.);
                return Ok(None);
            }
        }
        self.refresh(project, engine, false).map(Some)
    }
}

impl Workspace {
    pub(super) fn offer_refreshes(
        self: &Arc<Self>,
        queued: &[(String, Arc<Engine>)],
        should_stop: &impl Fn() -> bool,
    ) -> Result<()> {
        if queued.is_empty() {
            return Ok(());
        }
        let targets = queued
            .iter()
            .map(|(id, e)| (id.clone(), e))
            .collect::<BTreeMap<_, _>>();
        let order = {
            let mut queue = self
                .background
                .ready
                .pending
                .lock()
                .map_err(|e| err("scheduler", e.to_string()))?;
            queue.retain(|id| targets.contains_key(id));
            let seen = queue
                .iter()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>();
            queue.extend(targets.keys().filter(|id| !seen.contains(*id)).cloned());
            queue.clone()
        };
        let mut available = host_tuning::active().background_jobs.div_ceil(2);
        for project in &order {
            if should_stop() || available == 0 {
                break;
            }
            let engine = targets[project];
            let e = engine.clone();
            let id = project.clone();
            let workspace = self.clone();
            if self.background.spawn(
                format!("{project}:refresh"),
                project.clone(),
                None,
                move || {
                    if workspace.background.stopped.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    workspace
                        .background
                        .ready
                        .refresh(&id, &e, true)
                        .map(|_| ())
                },
            )? {
                let mut queue = self
                    .background
                    .ready
                    .pending
                    .lock()
                    .map_err(|e| err("scheduler", e.to_string()))?;
                queue.retain(|id| id != project);
                available -= 1;
            }
        }
        Ok(())
    }
    /// Each driver owns exactly one root (idx_workflow_driver_root). One root per project is
    /// admitted on a pass; a root that is being driven does not hide the others.
    pub(super) fn offer_driver(
        self: &Arc<Self>,
        project: &str,
        engine: &Arc<Engine>,
        due: &[String],
    ) -> Result<()> {
        let mut queues = self
            .background
            .ready
            .drivers
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?;
        let weak = Arc::downgrade(engine);
        let (owner, queue) = queues
            .entry(project.to_owned())
            .or_insert_with(|| (weak.clone(), Default::default()));
        if !owner.ptr_eq(&weak) {
            (*owner, *queue) = (weak, Default::default());
        }
        queue.renew(due);
        if crate::performance_logging() {
            performance::counter("scheduler.offers", queue.0.len() as u64);
            if let Some(first) = queue.0.front() {
                performance::record(
                    "scheduler.first_offer_age",
                    first.since.elapsed().as_secs_f64() * 1000.,
                );
            }
        }
        let mut admitted = None;
        for offer in &queue.0 {
            let key = driver_key(project, &offer.id);
            let e = engine.clone();
            let id = offer.id.clone();
            let workspace = self.clone();
            let worker_key = key.clone();
            let waiting = offer.since;
            if self.background.spawn(key, project.into(), None, move || {
                let live = || {
                    !workspace.background.stopped.load(Ordering::Acquire) && !workspace.draining()
                };
                if !live() {
                    return Ok(());
                }
                performance::record(
                    "driver.offer_to_worker",
                    waiting.elapsed().as_secs_f64() * 1000.,
                );
                let before = revision(&e)?;
                e.drive_rust_visit(&id, || {
                    Ok(live() && e.store.project_metadata()?.execution_mode == "live")
                })?;
                let after = revision(&e)?;
                workspace
                    .background
                    .stage_finished(worker_key, before, after)
            })? {
                admitted = Some(offer.id.clone());
                break;
            }
        }
        if let Some(id) = admitted {
            queue.admitted(&id);
            performance::counter("scheduler.driver_admitted", 1);
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "builtin-engineering"))]
mod tests {
    use super::*;
    #[test]
    fn a_root_keeps_its_place_until_it_is_admitted_or_no_longer_due() {
        let due = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let waiting = |queue: &DriverQueue| {
            queue
                .0
                .iter()
                .map(|offer| offer.id.clone())
                .collect::<Vec<_>>()
        };
        let mut queue = DriverQueue::default();
        queue.renew(&due(&["b", "c"]));
        queue.renew(&due(&["a", "b", "c"]));
        assert_eq!(waiting(&queue), due(&["b", "c", "a"]));
        queue.admitted("b");
        queue.renew(&due(&["a", "b", "c"]));
        assert_eq!(waiting(&queue), due(&["c", "a", "b"]), "others come first");
        queue.renew(&due(&["a"]));
        assert_eq!(waiting(&queue), due(&["a"]));
    }

    /// The driver of a run that waits for a person keeps its project pending for days.
    #[test]
    fn a_project_that_waits_for_a_commit_is_not_read_again_on_every_tick() {
        use SchedulingStage::{Conversations, Drivers, Tools, Workflows};
        let entry = |stages: &[SchedulingStage], age: u64| Entry {
            engine: Weak::new(),
            generation: 1,
            result: Candidates {
                hints: SchedulingHints {
                    next_wake_ms: Some(500),
                    stages: stages.to_vec(),
                    pending: true,
                    live: true,
                    running_conversations: 0,
                },
                drivers: Vec::new(),
            },
            observed: Instant::now() - Duration::from_millis(age),
            observed_wall: 100,
            deferred: false,
            reconcile: false,
        };
        assert!(!entry(&[Drivers, Workflows], 200).due(1, 300, FALLBACK));
        assert!(entry(&[Drivers], 200).due(2, 300, FALLBACK), "a commit");
        assert!(entry(&[Drivers], 200).due(1, 500, FALLBACK), "a deadline");
        assert!(
            entry(&[Drivers], 1_000).due(1, 300, FALLBACK),
            "the fallback"
        );
        // A running Agent is polled on every tick. That reads the provider, not the hints.
        assert!(!entry(&[Drivers, Conversations], 200).due(1, 300, FALLBACK));
        assert!(
            entry(&[Conversations], 200).due(2, 300, FALLBACK),
            "a commit"
        );
        assert!(entry(&[Drivers, Tools], 200).due(1, 300, FALLBACK));
        // A root that waits for a person is known. Knowing it is no reason to read again.
        let mut waiting = entry(&[Drivers], 200);
        waiting.result.drivers.push("driver".into());
        assert!(!waiting.due(1, 300, FALLBACK));
    }

    #[test]
    fn refresh_is_project_local_bounded_and_an_expired_hint_cannot_grant_admission() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let mut projects = Vec::new();
        for title in ["Ready A", "Ready B"] {
            let p = super::super::tests::create(&w, title);
            let e = w.project_engine(Some(&p)).unwrap();
            projects.push((p, e));
        }
        let ready = &w.background.ready;
        for (p, e) in &projects {
            ready.candidates(p, e, true).unwrap().unwrap();
        }
        let (a, ea) = &projects[0];
        let (b, eb) = &projects[1];
        if ea.store.hint_generation().is_none() {
            assert!(ready.entries.lock().unwrap().is_empty());
            return;
        }
        {
            let mut entries = ready.entries.lock().unwrap();
            let entry = entries.get_mut(a).unwrap();
            entry.observed_wall -= 10;
            entry.result.hints.next_wake_ms = Some(entry.observed_wall + 1);
            assert!(entry.due(entry.generation, entry.observed_wall + 1, FALLBACK));
            assert!(entry.due(entry.generation, entry.observed_wall - 1, FALLBACK));
        }
        assert!(ready.candidates(a, ea, true).unwrap().is_none());
        let trace = performance::Trace::start();
        ready.candidates(b, eb, true).unwrap().unwrap();
        assert!(trace.finish()["spans"]["scheduler.refresh"].is_null());
        w.offer_refreshes(&projects[..1], &|| false).unwrap();
        w.background.drain(|| false).unwrap();
        assert!(ready.entries.lock().unwrap()[a].deferred);
        crate::test_runtime::queue_conversation(ea, a);
        let fresh = ready.candidates(a, ea, true).unwrap().unwrap();
        assert!(fresh.hints.stages.contains(&SchedulingStage::Conversations));
        assert!(!ready.entries.lock().unwrap()[a].deferred);
        // Nothing was committed since, so neither the work nor the writers can have changed.
        let trace = performance::Trace::start();
        let same = ready.candidates(a, ea, true).unwrap().unwrap();
        assert!(same.hints.stages.contains(&SchedulingStage::Conversations));
        assert!(trace.finish()["spans"]["scheduler.refresh"].is_null());
        // A commit is read at once: a count of writers is never used after one.
        crate::test_runtime::queue_conversation(ea, a);
        let trace = performance::Trace::start();
        ready.candidates(a, ea, true).unwrap().unwrap();
        assert!(!trace.finish()["spans"]["scheduler.refresh"].is_null());
        {
            let mut entries = ready.entries.lock().unwrap();
            let entry = entries.get_mut(b).unwrap();
            entry.observed -= Duration::from_secs(12);
        }
        ready.prune().unwrap();
        assert!(ready.candidates(b, eb, true).unwrap().is_none());
        assert!(ready.candidates(b, eb, false).unwrap().is_some());
        w.stop_owned_runtime().unwrap();
    }

    #[test]
    fn root_registry_deduplicates_one_driver_but_admits_an_independent_peer() {
        let bg = background::Background::default();
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(
            bg.spawn("p:driver:a:1".into(), "p".into(), None, move || {
                rx.recv_timeout(Duration::from_secs(10)).unwrap();
                Ok(())
            })
            .unwrap()
        );
        assert!(
            !bg.spawn("p:driver:a:1".into(), "p".into(), None, || panic!(
                "duplicate driver"
            ))
            .unwrap()
        );
        assert!(
            bg.spawn("p:driver:b:1".into(), "p".into(), None, move || {
                tx.send(()).unwrap();
                Ok(())
            })
            .unwrap()
        );
        bg.drain(|| false).unwrap();
        assert!(
            bg.spawn("p:driver:a:1".into(), "p".into(), None, || Ok(()))
                .unwrap()
        );
        bg.stop_and_drain().unwrap();
    }
}
