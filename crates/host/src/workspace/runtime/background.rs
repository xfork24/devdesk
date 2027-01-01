//! Bounded scheduler workers. This registry deduplicates coordinator stages;
//! requests and resource commits never acquire it to read or write business data.
use super::ready;
use devdesk_adapters::docker::DAEMON_UNAVAILABLE;
use devdesk_domain::{Error, Result, configuration_hash, err};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::Instant,
};

struct StageRetry {
    signature: String,
    attempts: u32,
    first: std::time::Instant,
    next: std::time::Instant,
    reported: Option<std::time::Instant>,
}
pub(super) fn failures(operation: &str, values: Vec<Value>) -> Result<()> {
    if values.is_empty() {
        return Ok(());
    }
    Err(err(
        "scheduler_stage_failed",
        format!("{} 个调度操作失败", values.len()),
    )
    .with_context(operation, json!({"failures":values})))
}
fn stage_name(key: &str) -> &str {
    let suffix = key.rsplit(':').next().unwrap_or(key);
    match suffix.parse::<usize>() {
        Ok(index) => devdesk_core::SchedulingStage::ALL
            .get(index)
            .map(|s| s.name())
            .unwrap_or(if index == devdesk_core::SchedulingStage::ALL.len() {
                "catalog"
            } else {
                "workflow_intents"
            }),
        Err(_) => suffix,
    }
}
pub(super) struct Wake {
    pub notify: Arc<tokio::sync::Notify>,
    listener: Arc<dyn Fn() + Send + Sync>,
    request_at: Arc<Mutex<Option<Instant>>>,
}
impl Default for Wake {
    fn default() -> Self {
        let notify = Arc::new(tokio::sync::Notify::new());
        let signal = notify.clone();
        let request_at = Arc::new(Mutex::new(None));
        let observation = request_at.clone();
        Self {
            notify,
            listener: Arc::new(move || {
                if crate::performance_logging()
                    && let Ok(mut pending) = observation.try_lock()
                {
                    pending.get_or_insert_with(Instant::now);
                }
                signal.notify_one();
            }),
            request_at,
        }
    }
}
impl Wake {
    pub fn listener(&self) -> std::sync::Weak<dyn Fn() + Send + Sync> {
        Arc::downgrade(&self.listener)
    }
    pub fn observed_delay_ms(&self) -> Option<f64> {
        self.request_at
            .lock()
            .ok()?
            .take()
            .map(|earliest| earliest.elapsed().as_secs_f64() * 1000.0)
    }
}
const STAGE_RECHECK: u8 = 1;
const STAGE_FINISHED: u8 = 2;

struct StageCompletion {
    finished: Option<Arc<std::sync::OnceLock<Instant>>>,
    state: Arc<AtomicU8>,
    notify: Arc<dyn Fn() + Send + Sync>,
}
impl Drop for StageCompletion {
    fn drop(&mut self) {
        if let Some(time) = &self.finished {
            let _ = time.set(Instant::now());
        }
        if self.state.fetch_or(STAGE_FINISHED, Ordering::AcqRel) & STAGE_RECHECK != 0 {
            (self.notify)();
        }
    }
}

struct Job {
    finished: Option<Arc<std::sync::OnceLock<Instant>>>,
    project: String,
    reserved_conversations: Option<usize>,
    state: Arc<AtomicU8>,
    handle: JoinHandle<Result<()>>,
}
#[derive(Default)]
pub(super) struct Background {
    jobs: Mutex<BTreeMap<String, Job>>,
    pub stopped: Arc<AtomicBool>,
    pub stage_next: AtomicUsize,
    pub maintenance_next: AtomicUsize,
    pub conversation_next: AtomicUsize,
    pub catalog_next: AtomicUsize,
    pub wake: Wake,
    pub ready: ready::Ready,
    pub runnable: AtomicBool,
    maintenance: Mutex<Option<std::time::Instant>>,
    idle_stages: Mutex<BTreeMap<String, (u64, std::time::Instant)>>,
    stage_retries: Mutex<BTreeMap<String, StageRetry>>,
    docker_wait_notice: Mutex<Option<std::time::Instant>>,
}
impl Background {
    pub(super) fn clear_stage_retry(&self, key: &str) -> Result<()> {
        self.stage_retries
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?
            .remove(key);
        Ok(())
    }
    pub(super) fn retry_stage(&self, key: &str, error: &Error) -> Result<Option<Error>> {
        // Re-read on the next scheduling attempt. Never label this as an idle
        // successful stage or reuse its old task/view/command with a new identity.
        self.idle_stages
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?
            .remove(key);
        let mut retries = self
            .stage_retries
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?;
        let signature = configuration_hash(&json!(error));
        let now = std::time::Instant::now();
        if retries.len() >= 128
            && !retries.contains_key(key)
            && let Some(oldest) = retries
                .iter()
                .min_by_key(|(_, state)| state.first)
                .map(|(key, _)| key.clone())
        {
            retries.remove(&oldest);
        }
        let state = retries.entry(key.into()).or_insert_with(|| StageRetry {
            signature: signature.clone(),
            attempts: 0,
            first: now,
            next: now,
            reported: None,
        });
        if state.signature != signature {
            *state = StageRetry {
                signature,
                attempts: 0,
                first: now,
                next: now,
                reported: None,
            };
        }
        state.attempts = state.attempts.saturating_add(1);
        if error.code == DAEMON_UNAVAILABLE {
            state.next = now + std::time::Duration::from_secs(2);
            let mut reported = self
                .docker_wait_notice
                .lock()
                .map_err(|e| err("scheduler", e.to_string()))?;
            if reported
                .is_none_or(|last| now.duration_since(last) >= std::time::Duration::from_secs(30))
            {
                *reported = Some(now);
                eprintln!("DevDesk: {} Docker 恢复后会自动重试。", error.message);
            }
            return Ok(None);
        }
        state.next =
            now + std::time::Duration::from_millis((25u64 << state.attempts.min(6)).min(1000));
        if state.attempts >= 8
            && state.first.elapsed() >= std::time::Duration::from_secs(5)
            && state
                .reported
                .is_none_or(|last| last.elapsed() >= std::time::Duration::from_secs(30))
        {
            state.reported = Some(now);
            return Ok(Some(err("scheduler_retry_stalled", "调度阶段持续遇到相同冲突，自动重试未取得进展")
                .with_context("Background::retry_stage", json!({"attempts":state.attempts,"elapsed_ms":state.first.elapsed().as_millis(),"retry_scheduled":true,"last_error":error}))));
        }
        Ok(None)
    }
    fn finish_jobs(&self, jobs: Vec<(String, Job)>, stopping: bool) -> Result<()> {
        let mut errors = vec![];
        for (key, job) in jobs {
            let result = job.handle.join().unwrap_or_else(|payload| {
                let message = payload
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| payload.downcast_ref::<&str>().copied())
                    .unwrap_or("non-string panic payload");
                Err(
                    err("scheduler_panic", "后台调度阶段发生 panic，原持久意图保留")
                        .with_context("Background::finish_jobs", json!({"panic_message":message})),
                )
            });
            if let Some(at) = job.finished.as_ref().and_then(|f| f.get()) {
                devdesk_adapters::performance::record(
                    "scheduler.reap_delay",
                    at.elapsed().as_secs_f64() * 1000.,
                );
            }
            let error = match result {
                Err(error) if error.retryable_conflict() || error.code == DAEMON_UNAVAILABLE => {
                    if stopping {
                        None
                    } else {
                        self.retry_stage(&key, &error)?
                    }
                }
                other => {
                    self.clear_stage_retry(&key)?;
                    other.err()
                }
            };
            if let Some(error) = error {
                errors.push(json!({"project_id":job.project,"stage":stage_name(&key),"stage_key":key,"stopping":stopping,"error":error}));
            }
        }
        failures("Background::finish_jobs", errors)
    }
    pub fn stage_due(&self, key: &str, cursor: u64) -> Result<bool> {
        let idle = self
            .idle_stages
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?;
        Ok(idle.get(key).is_none_or(|(observed, since)| {
            *observed != cursor || since.elapsed() >= self.ready.fallback()
        }))
    }
    /// The roots of a project to visit now: each of them after a commit. Without one the fallback
    /// looks at a single root a second, the one that was judged longest ago. What a commit does
    /// not announce is rare, so waiting roots must not each cost a visit every second.
    pub fn roots_due(&self, project: &str, roots: Vec<String>, cursor: u64) -> Result<Vec<String>> {
        let keys: Vec<_> = roots
            .iter()
            .map(|root| ready::driver_key(project, root))
            .collect();
        let known: std::collections::BTreeSet<_> = keys.iter().collect();
        let workers = format!("{project}:driver:");
        let mut idle = self
            .idle_stages
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?;
        // The workers of roots that have ended.
        idle.retain(|key, _| !key.starts_with(&workers) || known.contains(key));
        let judged = |key: &String| {
            idle.get(key)
                .filter(|(observed, _)| *observed == cursor)
                .map(|(_, since)| *since)
        };
        let latest = keys.iter().filter_map(judged).max();
        let oldest = keys.iter().filter_map(judged).min();
        let quiet = latest.is_some_and(|at| at.elapsed() >= self.ready.fallback());
        let mut fallback = oldest.filter(|_| quiet);
        let due: Vec<_> = keys
            .iter()
            .map(|key| match judged(key) {
                None => true,
                since => since == fallback && fallback.take().is_some(),
            })
            .collect();
        Ok(roots
            .into_iter()
            .zip(due)
            .filter_map(|(root, due)| due.then_some(root))
            .collect())
    }
    pub fn stage_finished(&self, key: String, before: u64, after: u64) -> Result<()> {
        let mut idle = self
            .idle_stages
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?;
        if before == after {
            idle.insert(key, (after, std::time::Instant::now()));
        } else {
            idle.remove(&key);
        }
        Ok(())
    }
    pub fn maintenance_due(&self) -> Result<bool> {
        let mut last = self
            .maintenance
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?;
        if last.is_some_and(|last| last.elapsed() < std::time::Duration::from_secs(1)) {
            return Ok(false);
        }
        *last = Some(std::time::Instant::now());
        Ok(true)
    }
    pub fn poll(&self) -> Result<()> {
        self.collect(false)
    }
    // Conversation reservations must survive until their corresponding
    // running counts are freshly observed by the next tick.
    pub fn collect(&self, controls_only: bool) -> Result<()> {
        let finished = {
            let mut jobs = self
                .jobs
                .lock()
                .map_err(|e| err("scheduler", e.to_string()))?;
            let keys = jobs
                .iter()
                .filter(|(_, job)| {
                    (!controls_only || job.reserved_conversations.is_none())
                        && (job.state.load(Ordering::Acquire) & STAGE_FINISHED != 0
                            || job.handle.is_finished())
                })
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>();
            keys.into_iter()
                .filter_map(|key| jobs.remove(&key).map(|job| (key, job)))
                .collect::<Vec<_>>()
        };
        self.finish_jobs(finished, false)
    }
    #[cfg(test)]
    pub fn drain(&self, stop: impl Fn() -> bool) -> Result<()> {
        let began = std::time::Instant::now();
        loop {
            if stop() {
                self.stopped.store(true, Ordering::Release);
            }
            // A fixture tick observes a whole scheduling pass. Returning on
            // the first error can leave another project's poll occupying its
            // stage key when the next pass offers that project a free slot.
            if self
                .jobs
                .lock()
                .map_err(|e| err("scheduler", e.to_string()))?
                .values()
                .all(|job| job.handle.is_finished())
            {
                return self.poll();
            }
            if began.elapsed() > std::time::Duration::from_secs(10) {
                return Err(err("fixture_timeout", "后台阶段未在夹具期限内完成"));
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    pub fn reserve_count(&self, running: &BTreeMap<String, usize>) -> Result<usize> {
        let jobs = self
            .jobs
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?;
        Ok(jobs
            .values()
            .filter_map(|j| {
                j.reserved_conversations.map(|allowance| {
                    allowance.saturating_sub(*running.get(&j.project).unwrap_or(&0))
                })
            })
            .sum())
    }
    /// Whether a stage that may start a new turn is still running.
    pub fn admitting(&self) -> Result<bool> {
        let jobs = self
            .jobs
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?;
        Ok(jobs.values().any(|job| {
            job.reserved_conversations
                .is_some_and(|allowed| allowed > 0)
        }))
    }
    pub fn spawn(
        &self,
        key: String,
        project: String,
        reservation: Option<usize>,
        work: impl FnOnce() -> Result<()> + Send + 'static,
    ) -> Result<bool> {
        let mut jobs = self
            .jobs
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?;
        if self
            .stage_retries
            .lock()
            .map_err(|e| err("scheduler", e.to_string()))?
            .get(&key)
            .is_some_and(|retry| std::time::Instant::now() < retry.next)
        {
            devdesk_adapters::performance::scheduler_offer(&key, "retry_deferred");
            devdesk_adapters::performance::counter("scheduler.retry_deferred", 1);
            return Ok(false);
        }
        if self.stopped.load(Ordering::Acquire) {
            devdesk_adapters::performance::scheduler_offer(&key, "stopped");
            return Ok(false);
        }
        if let Some(job) = jobs.get(&key) {
            devdesk_adapters::performance::scheduler_offer(&key, "already_running");
            devdesk_adapters::performance::counter("scheduler.already_running", 1);
            // A wake can reach the scheduler while the only worker for this
            // stage is still handling the previous committed facts. Schedule
            // another scan on completion without starting duplicate work.
            if job.state.fetch_or(STAGE_RECHECK, Ordering::AcqRel) & STAGE_FINISHED != 0 {
                (self.wake.listener)();
            }
            return Ok(false);
        }
        let limit = devdesk_adapters::host_tuning::active().background_jobs;
        if jobs.len() >= limit
            || (key.ends_with(":refresh")
                && jobs.keys().filter(|key| key.ends_with(":refresh")).count() >= limit.div_ceil(2))
            || (key.contains(":driver:")
                && jobs
                    .iter()
                    .filter(|(k, j)| j.project == project && k.contains(":driver:"))
                    .count()
                    >= limit.div_ceil(2))
        {
            let reason = if jobs.len() >= limit {
                "scheduler.no_slot"
            } else if key.ends_with(":refresh") {
                "scheduler.refresh_full"
            } else {
                "scheduler.lane_full"
            };
            devdesk_adapters::performance::scheduler_offer(&key, reason);
            devdesk_adapters::performance::counter(reason, 1);
            return Ok(false);
        }
        let state = Arc::new(AtomicU8::new(
            if key.ends_with(":refresh") || key.contains(":driver:") {
                STAGE_RECHECK
            } else {
                0
            },
        ));
        let finished = crate::performance_logging().then(|| Arc::new(std::sync::OnceLock::new()));
        let completion = StageCompletion {
            finished: finished.clone(),
            state: state.clone(),
            notify: self.wake.listener.clone(),
        };
        let stage = key.clone();
        devdesk_adapters::performance::scheduler_offer(&key, "reserved");
        let work_project = project.clone();
        let admitted_at = crate::performance_logging().then(Instant::now);
        let handle = std::thread::Builder::new()
            .name(format!("devdesk-stage-{}", jobs.len()))
            .spawn(move || {
                let _completion = completion;
                let trace = crate::performance_logging()
                    .then(devdesk_adapters::performance::Trace::start);
                let started_at_ms = trace.as_ref().map(|_| crate::wall_time_ms());
                if let Some(admitted) = admitted_at {
                    devdesk_adapters::performance::scheduler_offer(&stage, "started");
                    devdesk_adapters::performance::record("scheduler.stage_worker_delay", admitted.elapsed().as_secs_f64() * 1000.0);
                }
                let result = work();
                if let Some(trace) = trace {
                    devdesk_adapters::performance::scheduler_offer(&stage, "released");
                    eprintln!("{}", serde_json::json!({"type":"performance","context":"scheduler_stage","stage":stage,"started_at_ms":started_at_ms,"success":result.is_ok(),"measurement":trace.finish()}));
                }
                result.map_err(|error| {
                    if error.retryable_conflict() || error.code == DAEMON_UNAVAILABLE { error } else {
                        error.with_context("scheduler worker", json!({"project_id":work_project,"stage":stage_name(&stage),"stage_key":stage,"boundary_backtrace":std::backtrace::Backtrace::force_capture().to_string()}))
                    }
                })
            })
            .map_err(|e| err("scheduler", e.to_string()))?;
        jobs.insert(
            key,
            Job {
                finished,
                project,
                reserved_conversations: reservation,
                state,
                handle,
            },
        );
        Ok(true)
    }
    pub fn stop_and_drain(&self) -> Result<()> {
        self.stopped.store(true, Ordering::Release);
        let jobs = std::mem::take(
            &mut *self
                .jobs
                .lock()
                .map_err(|e| err("scheduler", e.to_string()))?,
        );
        self.finish_jobs(jobs.into_iter().collect(), true)
    }
}

#[cfg(test)]
mod idle_tests {
    use super::*;
    #[test]
    fn unchanged_stage_waits_for_a_commit_or_bounded_fallback_without_hiding_new_work() {
        let background = Background::default();
        assert!(background.stage_due("project:stage:driver", 3).unwrap());
        background
            .stage_finished("project:stage:driver".into(), 3, 3)
            .unwrap();
        assert!(!background.stage_due("project:stage:driver", 3).unwrap());
        assert!(background.stage_due("project:stage:driver", 4).unwrap());
        assert!(background.stage_due("other:stage:driver", 3).unwrap());
        background
            .idle_stages
            .lock()
            .unwrap()
            .get_mut("project:stage:driver")
            .unwrap()
            .1 -= std::time::Duration::from_secs(2);
        assert!(background.stage_due("project:stage:driver", 3).unwrap());
        background
            .stage_finished("project:stage:driver".into(), 3, 4)
            .unwrap();
        assert!(background.stage_due("project:stage:driver", 4).unwrap());
    }

    #[test]
    fn a_commit_makes_every_root_due_and_the_fallback_one_a_second() {
        let background = Background::default();
        let roots = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let all = roots(&["a", "b", "c"]);
        let due = |cursor| background.roots_due("p", all.clone(), cursor).unwrap();
        let judged = |root: &str, cursor| {
            background
                .stage_finished(ready::driver_key("p", root), cursor, cursor)
                .unwrap();
        };
        let pass = |ms| {
            for (_, since) in background.idle_stages.lock().unwrap().values_mut() {
                *since -= std::time::Duration::from_millis(ms);
            }
        };
        assert_eq!(due(1), all, "never judged");
        for root in ["b", "a", "c"] {
            judged(root, 1);
            pass(10);
        }
        assert!(due(1).is_empty());
        for expected in ["b", "a", "c", "b"] {
            pass(1_000);
            assert_eq!(due(1), roots(&[expected]));
            assert_eq!(due(1), roots(&[expected]), "until it has been judged");
            judged(expected, 1);
            assert!(due(1).is_empty());
        }
        assert_eq!(due(2), all, "a commit");
        judged("a", 2);
        assert_eq!(due(2), roots(&["b", "c"]));
        // A root that has ended leaves nothing behind, and other projects are not touched.
        judged("b", 2);
        background
            .stage_finished(ready::driver_key("q", "a"), 2, 2)
            .unwrap();
        assert!(
            background
                .roots_due("p", roots(&["a"]), 2)
                .unwrap()
                .is_empty()
        );
        assert_eq!(background.idle_stages.lock().unwrap().len(), 2);
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    fn wait_finished(background: &Background) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while background
            .jobs
            .lock()
            .unwrap()
            .values()
            .any(|job| !job.handle.is_finished())
        {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    #[test]
    fn fixture_drain_collects_the_other_project_even_after_a_stage_error() {
        let background = Background::default();
        assert!(
            background
                .spawn("a:stage:0".into(), "a".into(), Some(1), || {
                    Err(err("blocked", "first project failed"))
                })
                .unwrap()
        );
        wait_finished(&background);
        let (release, wait) = std::sync::mpsc::channel();
        assert!(
            background
                .spawn("b:stage:0".into(), "b".into(), Some(0), move || {
                    wait.recv_timeout(std::time::Duration::from_secs(3))
                        .unwrap();
                    Err(err("blocked", "second project failed"))
                })
                .unwrap()
        );
        let first = std::cell::Cell::new(true);
        let failure = background
            .drain(|| {
                if !first.replace(false) {
                    let _ = release.send(());
                }
                false
            })
            .unwrap_err();
        assert!(background.jobs.lock().unwrap().is_empty());
        let details = format!("{failure:?}");
        assert!(details.contains("first project failed"), "{details}");
        assert!(details.contains("second project failed"), "{details}");
    }
    #[test]
    fn busy_stage_rechecks_on_completion_without_waiting_for_periodic_poll() {
        let background = Background::default();
        let key = "project:stage:0";
        let (release, wait) = std::sync::mpsc::channel();
        assert!(
            background
                .spawn(key.into(), "project".into(), Some(1), move || {
                    wait.recv_timeout(std::time::Duration::from_secs(3))
                        .unwrap();
                    Ok(())
                })
                .unwrap()
        );
        assert!(
            !background
                .spawn(key.into(), "project".into(), Some(1), || panic!(
                    "a running stage owns its original work"
                ))
                .unwrap()
        );
        assert_eq!(background.reserve_count(&BTreeMap::new()).unwrap(), 1);
        release.send(()).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(1),
                background.wake.notify.notified(),
            )
            .await
            .expect("the completed worker should wake the scheduler");
        });
        background.poll().unwrap();
        assert_eq!(background.reserve_count(&BTreeMap::new()).unwrap(), 0);
        assert!(
            background
                .spawn(key.into(), "project".into(), Some(1), || Ok(()))
                .unwrap()
        );
        wait_finished(&background);
        background.poll().unwrap();
        runtime.block_on(async {
            assert!(
                tokio::time::timeout(
                    std::time::Duration::from_millis(1),
                    background.wake.notify.notified(),
                )
                .await
                .is_err(),
                "a stage with no deferred work must not create a wake loop"
            );
        });
    }

    #[test]
    fn conflict_releases_the_stage_and_idle_hint_then_recovers_without_failure() {
        let background = Background::default();
        let key = "project:stage:5";
        background.stage_finished(key.into(), 1, 1).unwrap();
        background
            .spawn(key.into(), "project".into(), None, || {
                Err(err("revision_conflict", "原步骤在准备期间已变化"))
            })
            .unwrap();
        wait_finished(&background);
        background.poll().unwrap();
        assert!(background.jobs.lock().unwrap().is_empty());
        assert!(background.stage_due(key, 1).unwrap());
        assert!(
            !background
                .spawn(key.into(), "project".into(), None, || panic!(
                    "cooldown must defer this attempt"
                ))
                .unwrap()
        );
        background
            .stage_retries
            .lock()
            .unwrap()
            .get_mut(key)
            .unwrap()
            .next = std::time::Instant::now();
        let attempts = Arc::new(AtomicUsize::new(0));
        let count = attempts.clone();
        background
            .spawn(key.into(), "project".into(), None, move || {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .unwrap();
        wait_finished(&background);
        background.poll().unwrap();
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(!background.stage_retries.lock().unwrap().contains_key(key));
    }
    #[test]
    fn unavailable_docker_defers_only_its_stage_and_recovers_when_it_returns() {
        let background = Background::default();
        let key = "project:stage:0";
        let fail = || {
            Err(err(
                DAEMON_UNAVAILABLE,
                devdesk_adapters::docker::DAEMON_UNAVAILABLE_MESSAGE,
            ))
        };
        background
            .spawn(key.into(), "project".into(), None, fail)
            .unwrap();
        wait_finished(&background);
        background.poll().unwrap();
        let reported = *background.docker_wait_notice.lock().unwrap();
        assert!(reported.is_some());
        background
            .retry_stage("another:stage:0", &fail().unwrap_err())
            .unwrap();
        assert_eq!(*background.docker_wait_notice.lock().unwrap(), reported);
        assert!(
            !background
                .spawn(key.into(), "project".into(), None, fail)
                .unwrap()
        );
        assert!(
            background
                .spawn("project:stage:1".into(), "project".into(), None, || Ok(()))
                .unwrap()
        );
        wait_finished(&background);
        background.poll().unwrap();

        for work in [fail as fn() -> Result<()>, || Ok(())] {
            background
                .stage_retries
                .lock()
                .unwrap()
                .get_mut(key)
                .unwrap()
                .next = std::time::Instant::now();
            assert!(
                background
                    .spawn(key.into(), "project".into(), None, work)
                    .unwrap()
            );
            wait_finished(&background);
            background.poll().unwrap();
            assert_eq!(*background.docker_wait_notice.lock().unwrap(), reported);
        }
        assert!(!background.stage_retries.lock().unwrap().contains_key(key));
    }
    #[test]
    fn real_errors_and_panic_payloads_are_all_retained_alongside_normal_conflicts() {
        let background = Background::default();
        for (key, code) in [
            ("one:stage:1", "storage"),
            ("two:stage:3", "adapter_contract"),
            ("retry:stage:4", "revision_conflict"),
        ] {
            background
                .spawn(
                    key.into(),
                    key.split(':').next().unwrap().into(),
                    None,
                    move || Err(err(code, format!("failure in {key}"))),
                )
                .unwrap();
        }
        background
            .spawn("panic:stage:0".into(), "panic".into(), None, || {
                panic!("original stage panic details")
            })
            .unwrap();
        wait_finished(&background);
        let error = background.poll().unwrap_err();
        let failures = error.context[0].details["failures"].as_array().unwrap();
        assert_eq!(failures.len(), 3);
        assert!(failures.iter().all(|f| f["project_id"] != "retry"));
        assert!(failures.iter().any(|f| f["project_id"] == "one"
            && f["stage"] == "workflows"
            && f["error"]["code"] == "storage"));
        assert!(
            failures
                .iter()
                .any(|f| f["project_id"] == "two" && f["stage"] == "tools")
        );
        assert!(
            failures
                .iter()
                .any(|f| f["error"]["context"][0]["details"]["panic_message"]
                    == "original stage panic details")
        );
        assert!(failures.iter().find(|f|f["project_id"] == "one").unwrap()["error"]["context"][0]["details"]["boundary_backtrace"].as_str().is_some_and(|s|!s.is_empty()));
        assert!(background.jobs.lock().unwrap().is_empty());
    }
    #[test]
    fn repeated_unchanged_conflicts_are_reported_but_recovery_remains_enabled() {
        let background = Background::default();
        let key = "stalled:stage:7";
        let original = err("revision_conflict", "unchanged stale selection");
        for _ in 0..7 {
            assert!(background.retry_stage(key, &original).unwrap().is_none());
        }
        background
            .stage_retries
            .lock()
            .unwrap()
            .get_mut(key)
            .unwrap()
            .first -= std::time::Duration::from_secs(6);
        let failure = background.retry_stage(key, &original).unwrap().unwrap();
        assert_eq!(failure.code, "scheduler_retry_stalled");
        assert_eq!(failure.context[0].details["retry_scheduled"], true);
        assert_eq!(
            failure.context[0].details["last_error"]["code"],
            "revision_conflict"
        );
        assert!(
            background.retry_stage(key, &original).unwrap().is_none(),
            "repeated diagnostics must be rate-limited"
        );
        let fresh = original.with_context("changed step", json!({"actual_revision":2}));
        assert!(background.retry_stage(key, &fresh).unwrap().is_none());
        assert_eq!(background.stage_retries.lock().unwrap()[key].attempts, 1);
    }
    #[test]
    fn an_unknown_effect_is_not_suppressed_as_contention() {
        let background = Background::default();
        background
            .spawn("unknown:stage:2".into(), "unknown".into(), None, || {
                Err(err("revision_conflict", "effect requires reconciliation").technical_unknown())
            })
            .unwrap();
        wait_finished(&background);
        let error = background.poll().unwrap_err();
        assert_eq!(
            error.context[0].details["failures"][0]["error"]["execution_failure"]["effect"],
            "unknown"
        );
        assert!(background.stage_retries.lock().unwrap().is_empty());
    }
}
