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
    fn due(&self, generation: u64, now: u64) -> bool {
        self.reconcile
            || self.generation != generation
            || self
                .result
                .hints
                .next_wake_ms
                .is_some_and(|at| self.observed_wall < at && at <= now)
            || now < self.observed_wall
            || (self.result.hints.pending && self.observed.elapsed() >= Duration::from_millis(75))
    }
}
#[derive(Default)]
pub(super) struct Ready {
    entries: Mutex<BTreeMap<String, Entry>>,
    pub deadline: AtomicU64,
    sweep: AtomicU64,
    // Ids only. The current engine set and generation always win over queued work.
    pending: Mutex<std::collections::VecDeque<String>>,
}

pub(super) fn revision(e: &Engine) -> Result<u64> {
    match e.store.scheduling_generation() {
        Some(value) => Ok(value),
        None => e.store.scheduling_revision(),
    }
}

fn query(project: &str, engine: &Arc<Engine>, tracked: bool) -> Result<Candidates> {
    let began = Instant::now();
    let started_at_ms = crate::performance_logging().then(crate::wall_time_ms);
    let _trace = performance::Span::new("scheduler.refresh");
    let hints = engine.scheduling_hints()?;
    let drivers = if tracked && hints.live && hints.stages.contains(&SchedulingStage::Drivers) {
        let _page = performance::Span::new("scheduler.driver_page");
        engine.rust_driver_page()?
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
    pub fn prune(&self) -> Result<()> {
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
            return query(project, engine, false);
        };
        // Observe BEFORE the query: a racing commit must leave this entry dirty.
        let observed_wall = crate::wall_time_ms() as u64;
        let result = query(
            project,
            engine,
            engine.store.scheduling_generation().is_some(),
        )?;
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

    /// None queues a refresh. Never reuse a count while a conversation
    /// worker could have turned a reservation into a running writer.
    pub fn candidates(
        &self,
        project: &str,
        engine: &Arc<Engine>,
        defer: bool,
    ) -> Result<Option<Candidates>> {
        let Some(generation) = engine.store.hint_generation() else {
            return query(project, engine, false).map(Some);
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
                    let dirty = e.due(generation, crate::wall_time_ms() as u64)
                        || engine.store.confirmed_writers()
                            != Some(e.result.hints.running_conversations);
                    if !dirty {
                        e.deferred = false;
                    }
                    (dirty, e.result.clone(), e.deferred)
                })
        };
        if let Some((dirty, mut cached, was_deferred)) = previous
            && cached.hints.running_conversations == 0
            && !cached
                .hints
                .stages
                .contains(&SchedulingStage::Conversations)
        {
            if !dirty {
                performance::record("scheduler.cache_hit", 0.);
                cached.hints = engine.buffered_hints(cached.hints)?;
                return Ok(Some(cached));
            }
            // Do not keep deferring under a continuous stream of commits.
            // A refresh invalidated before its first use gets a direct retry.
            if defer && !was_deferred {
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
    /// Each selected driver owns exactly one root (idx_workflow_driver_root).
    /// Offer one per project on a pass. An occupied root cannot hide its peers.
    pub(super) fn offer_driver(
        self: &Arc<Self>,
        project: &str,
        engine: &Arc<Engine>,
        page: &[String],
        phase: usize,
    ) -> Result<()> {
        let generation = revision(engine)?;
        for driver in page {
            let key = format!("{project}:driver:{driver}:{phase}");
            if !self.background.stage_due(&key, generation)? {
                continue;
            }
            let e = engine.clone();
            let id = driver.clone();
            let workspace = self.clone();
            let worker_key = key.clone();
            if self.background.spawn(key, project.into(), None, move || {
                if workspace.background.stopped.load(Ordering::Acquire)
                    || workspace.draining()
                    || e.store.project_metadata()?.execution_mode != "live"
                {
                    return Ok(());
                }
                let before = revision(&e)?;
                e.drive_rust_candidate(&id)?;
                workspace
                    .background
                    .stage_finished(worker_key, before, revision(&e)?)
            })? {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "builtin-engineering"))]
mod tests {
    use super::*;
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
            assert!(entry.due(entry.generation, entry.observed_wall + 1));
            assert!(entry.due(entry.generation, entry.observed_wall - 1));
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
