//! Runs the private children a request waits for. Their handlers only compute, so they run side
//! by side on the node that holds the lease, and each commits on its own as soon as it is done.
//! One that is cut off has changed nothing and runs again when its parent waits for it again.
use super::*;
use devdesk_adapters::domain_packages::worker::stoppable;
use kernel::children::private::Path;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const TICK: Duration = Duration::from_millis(100);

/// `parallel_children` of a deployment file: how many handlers of children one Runtime runs
/// beside the requests it executes. A handler takes a whole CPU, so without a number there are
/// as many as the node has. With 0 the children of a request take turns.
pub(in crate::cluster) fn most(cfg: &Value) -> Outcome<usize> {
    let cores = thread::available_parallelism().map_or(1, |n| n.get());
    let most = match &cfg["parallel_children"] {
        Value::Null => Some(cores),
        given => given.as_u64().and_then(|n| usize::try_from(n).ok()),
    };
    let most = most.filter(|n| *n <= Semaphore::MAX_PERMITS);
    Ok(most.ok_or("invalid_parallel_children")?)
}

static PLACES: OnceLock<Arc<Semaphore>> = OnceLock::new();

pub(in crate::cluster) fn allow(most: usize) {
    let _ = PLACES.set(Arc::new(Semaphore::new(most)));
}

/// The first child of a request computes in the place of the request itself.
fn place(first: bool) -> Option<Option<OwnedSemaphorePermit>> {
    if first {
        return Some(None);
    }
    let places = PLACES.get()?.clone();
    places.try_acquire_owned().ok().map(Some)
}

type Answer = (Path, devdesk_domain::Result<Value>);
/// With the number of the flight. The answer of one that was cut off comes too late.
type Heard = (u64, Answer);

/// A handler that computes. Dropping it ends the handler.
struct Flight<'scope> {
    number: u64,
    path: Path,
    began: Instant,
    stop: Arc<AtomicBool>,
    thread: thread::ScopedJoinHandle<'scope, ()>,
}
impl Drop for Flight<'_> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

struct Family<'scope, 'env> {
    c: &'scope Cluster,
    lease: &'scope Lease,
    bundle: &'scope ServiceBundle,
    threads: &'scope thread::Scope<'scope, 'env>,
    flights: Vec<Flight<'scope>>,
    launched: u64,
    say: mpsc::Sender<Heard>,
    hear: mpsc::Receiver<Heard>,
}

/// The time of the store, never later than it is.
struct Clock(u64, Instant);
impl Clock {
    fn of(c: &Cluster, r: &Value) -> Self {
        let until = r["until"].as_u64().unwrap_or(0);
        Self(until.saturating_sub(c.ttl), Instant::now())
    }
    fn now(&self) -> u64 {
        self.0.saturating_add(self.1.elapsed().as_millis() as u64)
    }
}

/// Until the request takes a step of its own again, waits, ends, or has to be given back.
pub(super) fn step(
    c: &Cluster,
    lease: &Lease,
    bundle: &ServiceBundle,
    r: &mut Value,
) -> Outcome<()> {
    thread::scope(|threads| {
        let (say, hear) = mpsc::channel();
        let mut family = Family {
            c,
            lease,
            bundle,
            threads,
            flights: vec![],
            launched: 0,
            say,
            hear,
        };
        loop {
            family.round(r)?;
            if r["status"] != "running" || !private::active(r) || stops(c) {
                return Ok(());
            }
        }
    })
}

impl Family<'_, '_> {
    /// Starts what is due and commits the next answer.
    fn round(&mut self, r: &mut Value) -> Outcome<()> {
        let clock = Clock::of(self.c, r);
        loop {
            let due = private::due(r, clock.now());
            // A child that went on with the first of its own no longer waits for the others.
            let awaited = private::due(r, u64::MAX).now;
            self.flights.retain(|f| awaited.contains(&f.path));
            for path in due.now {
                self.launch(r, path);
            }
            if self.flights.is_empty() {
                return self.sleep(r);
            }
            let next = due.at.map_or(TICK, |at| {
                Duration::from_millis(at.saturating_sub(clock.now())).min(TICK)
            });
            let gone = self.flights.iter().any(|f| f.thread.is_finished());
            let answer = if gone {
                // A handler that ended without an answer took its thread with it.
                Some(self.hear.try_recv().map_err(|_| "worker_exit")?)
            } else {
                self.hear.recv_timeout(next).ok()
            };
            if self.lease.stopped() {
                return Err("stale".into());
            }
            if let Some((number, answer)) = answer
                && let Some(place) = self.flights.iter().position(|f| f.number == number)
            {
                let began = self.flights.swap_remove(place).began;
                return self.commit(r, &answer, began);
            }
        }
    }

    fn launch(&mut self, r: &Value, path: Path) {
        if self.flights.iter().any(|f| f.path == path) {
            return;
        }
        let Some(place) = place(self.flights.is_empty()) else {
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (c, bundle, row, say) = (self.c, self.bundle, r.clone(), self.say.clone());
        let (at, ended) = (path.clone(), stop.clone());
        self.launched += 1;
        let number = self.launched;
        let thread = self.threads.spawn(move || {
            let _place = place;
            let _about = c.about(row["id"].as_str());
            let made = stoppable(ended, || {
                admitted(c, &row, admission::clock())?;
                nested::dispatch(c, bundle, &row, &at)
            });
            let _ = say.send((number, (at, made)));
        });
        self.flights.push(Flight {
            number,
            path,
            began: Instant::now(),
            stop,
            thread,
        });
    }

    fn commit(&mut self, r: &mut Value, answer: &Answer, began: Instant) -> Outcome<()> {
        let c = self.c;
        let lone = self.flights.is_empty();
        let failed = answer.1.as_ref().err();
        conclude(c, self.lease, r, (failed, began), |t, active| {
            if failed.is_none()
                && let Err(error) = admitted(c, active, t.now)
            {
                return Ok(Err(error));
            }
            t.attempt(|t| {
                let (event, due) = nested::settle(c, t, active, answer, lone)?;
                active["lease_losses"] = json!(0);
                kernel::failure::resolved(active);
                if let Some(why) = private::held_up(active).cloned() {
                    active["last_step_error"] = why;
                }
                c.save(t, active, event, due).map_err(coded)
            })
        })
    }

    /// Every child waits for its time. The lease goes back until the first one is due.
    fn sleep(&self, r: &mut Value) -> Outcome<()> {
        let c = self.c;
        conclude(c, self.lease, r, (None, Instant::now()), |t, active| {
            t.attempt(|t| match nested::asleep(active, t.now) {
                Some(at) => {
                    active["status"] = json!("queued");
                    c.save(t, active, "child.waiting", Some(at)).map_err(coded)
                }
                // One of them became due meanwhile.
                None => {
                    active["until"] = json!(t.now + c.ttl);
                    let due = active["until"].as_u64();
                    c.save(t, active, "child.waiting", due).map_err(coded)
                }
            })
        })
    }
}
