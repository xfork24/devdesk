//! The requests one Runtime executes at the same time. One rotation asks for all of them, so that
//! tenants, projects and services take turns. A service that is slow to answer, or whose database
//! is away, is asked beside it. Each request then has its own thread, lease and handler: what ends
//! one of them does not touch the others.
use super::*;
use devdesk_adapters::service_cluster::{Rest, SCAN, Watch};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, VecDeque},
    sync::{
        Mutex, MutexGuard,
        atomic::{
            AtomicBool,
            Ordering::{Acquire, Release},
        },
        mpsc,
    },
    thread,
    time::Instant,
};

/// Until the next look when a due request could not be claimed here.
const BUSY: Duration = Duration::from_millis(150);

/// How long the rotation waits for the answer of one service before it asks the next one.
const PATIENCE: Duration = Duration::from_millis(100);

type Project = VecDeque<Arc<Member>>;
type Tenant = VecDeque<Project>;
type Pool = VecDeque<Tenant>;

/// How many more requests this process may execute.
struct Places(Mutex<usize>);
/// One of them. Whoever drops it wakes the rotation.
pub(super) struct Place(Arc<Places>);
impl Places {
    fn count(&self) -> MutexGuard<'_, usize> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        *self.0.count() += 1;
        metrics::level("devdesk_requests_running", &[], -1.0);
        background::wake();
    }
}
/// The place a claim takes when it has found a request, not before: a service that is slow to
/// answer keeps nobody else from working.
pub(super) struct Seat {
    places: Arc<Places>,
    taken: RefCell<Option<Place>>,
}
impl Seat {
    pub(super) fn take(&self) -> bool {
        let mut taken = self.taken.borrow_mut();
        if taken.is_none() {
            let mut free = self.places.count();
            if *free > 0 {
                *free -= 1;
                metrics::level("devdesk_requests_running", &[], 1.0);
                *taken = Some(Place(self.places.clone()));
            }
        }
        taken.is_some()
    }
}
#[cfg(test)]
impl Seat {
    pub(super) fn free() -> Self {
        Self {
            places: Arc::new(Places(Mutex::new(1))),
            taken: RefCell::default(),
        }
    }
}

struct Claimed {
    service: Arc<Cluster>,
    request: Value,
    asked: Instant,
    place: Place,
}

/// One service of the pool, and what this process knows about its queue.
struct Member {
    slot: Arc<members::Slot>,
    queue: Mutex<Queue>,
    /// A claim is under way.
    asking: AtomicBool,
    /// The last claim took longer than the rotation waits. The next one is not waited for.
    slow: AtomicBool,
}
#[derive(Default)]
struct Queue {
    watch: Option<Watch>,
    /// When this node last said that it waits for requests it has worked on before.
    waits: Option<Instant>,
}
impl Member {
    fn new(slot: Arc<members::Slot>) -> Arc<Self> {
        Arc::new(Self {
            slot,
            queue: Mutex::default(),
            asking: AtomicBool::new(false),
            slow: AtomicBool::new(false),
        })
    }
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner())
    }
    /// The service, if it is worth asking now. Otherwise when to look again. Asks nobody.
    fn due(&self) -> Result<Arc<Cluster>, Instant> {
        let later = Instant::now() + SCAN;
        if self.asking.load(Acquire) {
            return Err(later);
        }
        let c = self.slot.cluster().ok_or(later)?;
        if !node::usable(&c) || c.crowded() {
            return Err(Instant::now() + BUSY);
        }
        let mut queue = self.queue();
        let watch = queue.watch.get_or_insert_with(|| c.db.watch(&["request"]));
        // Also while the answer to a claim is missing: its look follows after the pause. A failed
        // claim wakes the rotation, which would otherwise ask as fast as it is refused.
        if !watch.rang() {
            return Err(watch.again());
        }
        drop(queue);
        Ok(c)
    }
    /// A request, or when to look again.
    fn claim(&self, c: &Arc<Cluster>, places: &Arc<Places>) -> Result<Claimed, Instant> {
        let mut queue = self.queue();
        let Queue {
            watch: Some(watch),
            waits,
        } = &mut *queue
        else {
            return Err(Instant::now() + SCAN);
        };
        let due = c.db.look(watch);
        if due == Ok(false) && !c.unsure() {
            wait(c, waits);
            return Err(watch.again());
        }
        let seat = Seat {
            places: places.clone(),
            taken: RefCell::default(),
        };
        let asked = Instant::now();
        match due.and_then(|_| worker::claim(c, &seat)) {
            Ok(Some(request)) => {
                *waits = None;
                watch.more();
                if let Some(place) = seat.taken.into_inner() {
                    metrics::add("devdesk_claims_total", &[("outcome", "taken")], 1.0);
                    return Ok(Claimed {
                        service: c.clone(),
                        request,
                        asked,
                        place,
                    });
                }
                claim_failed("missing_place");
            }
            // Another service took the last place meanwhile.
            Err(e) if e == "no_place" => (),
            Err(e) => claim_failed(&e),
            Ok(None) => (),
        }
        watch.pause(BUSY);
        wait(c, waits);
        Err(watch.again())
    }
}
fn claim_failed(code: &str) {
    metrics::add("devdesk_claims_total", &[("outcome", "failed")], 1.0);
    journal::failed(Warn, "claim.failed", code, json!({}));
}
/// Keeps the word that this node is free, so that others leave it the requests it knows.
fn wait(c: &Cluster, waits: &mut Option<Instant>) {
    if waits.is_some_and(|at| at.elapsed() < coordination::WAITS / 2) {
        return;
    }
    match coordination::waits(c, true) {
        Ok(()) => *waits = Some(Instant::now()),
        Err(e) => journal::failed(Warn, "node.word_failed", &e, json!({})),
    }
}

/// What the threads of this Runtime tell the rotation.
enum News {
    /// The answer to a claim.
    Answer(Arc<Member>, Result<Claimed, Instant>),
    /// A thread is gone that should not be.
    Broken,
}
/// Tells about a thread that panicked.
struct Watched(mpsc::Sender<News>);
impl Drop for Watched {
    fn drop(&mut self) {
        if thread::panicking() {
            let _ = self.0.send(News::Broken);
            background::wake();
        }
    }
}

/// Claims while a place is free. A process that was asked to stop claims nothing more and ends
/// when its requests have committed their step or were given back.
struct Desk<'scope, 'env> {
    threads: &'scope thread::Scope<'scope, 'env>,
    places: Arc<Places>,
    say: mpsc::Sender<News>,
    hear: mpsc::Receiver<News>,
    /// Claims under way.
    asked: Cell<usize>,
}
impl<'scope> Desk<'scope, '_> {
    /// Asks one service on a thread of its own and waits a moment for the answer. Returns whether
    /// a request was started, or when to look again.
    fn ask(&self, member: &Arc<Member>) -> Outcome<Result<(), Instant>> {
        let c = match member.due() {
            Ok(c) => c,
            Err(again) => return Ok(Err(again)),
        };
        member.asking.store(true, Release);
        self.asked.set(self.asked.get() + 1);
        let (one, places, say) = (member.clone(), self.places.clone(), self.say.clone());
        self.threads.spawn(move || {
            let watched = Watched(say);
            let _about = c.about(None);
            let start = Instant::now();
            let answer = one.claim(&c, &places);
            one.slow.store(start.elapsed() > PATIENCE, Release);
            one.asking.store(false, Release);
            let _ = watched.0.send(News::Answer(one, answer));
            background::wake();
        });
        if member.slow.load(Acquire) {
            return Ok(Err(Instant::now() + SCAN));
        }
        let end = Instant::now() + PATIENCE;
        while let Ok(news) = self
            .hear
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            let mine = matches!(&news, News::Answer(of, _) if Arc::ptr_eq(of, member));
            let done = self.take(news)?;
            if mine {
                return Ok(done);
            }
        }
        Ok(Err(Instant::now() + SCAN))
    }
    fn take(&self, news: News) -> Outcome<Result<(), Instant>> {
        let News::Answer(_, answer) = news else {
            return Err("worker_exit".into());
        };
        self.asked.set(self.asked.get() - 1);
        let claimed = match answer {
            Ok(claimed) => claimed,
            Err(again) => return Ok(Err(again)),
        };
        let say = self.say.clone();
        let mine = claimed.service.start(&claimed.request)?;
        self.threads.spawn(move || {
            let _watched = Watched(say);
            let Claimed {
                service,
                request,
                asked,
                place,
            } = claimed;
            let _place = place;
            let _about = service.about(request["id"].as_str());
            if let Err(e) = worker::execute(&service, request, asked) {
                journal::failed(Warn, "request.interrupted", &e, json!({}));
            }
            service.end(&mine);
        });
        Ok(Ok(()))
    }
    /// Asks the services in turn until one gives a request. Only the selected prefix moves to the
    /// tail, not the entire partition, so that an empty service never monopolizes the worker.
    fn turn(&self, pool: &mut Pool) -> Outcome<Result<(), Instant>> {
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
                    let Some(member) = project.back() else {
                        break;
                    };
                    match self.ask(member)? {
                        Ok(()) => return Ok(Ok(())),
                        Err(next) => again = again.min(next),
                    }
                }
            }
        }
        Ok(Err(again))
    }
    fn serve(&self, pool: &mut Pool) -> Outcome<()> {
        let mut rest = Rest::default();
        while !lease::leaving() {
            node::recheck();
            while let Ok(news) = self.hear.try_recv() {
                let _ = self.take(news)?;
            }
            // With every place taken only the end of a request matters.
            let mut again = Instant::now() + SCAN;
            if *self.places.count() > 0 {
                match self.turn(pool)? {
                    Ok(()) => continue,
                    Err(next) => again = next,
                }
            }
            rest.until(again);
        }
        // What a slow service still gives to this worker is given back.
        while self.asked.get() > 0 {
            let news = self.hear.recv().map_err(|_| "worker_exit")?;
            let _ = self.take(news)?;
        }
        Ok(())
    }
}

pub(super) fn run(all: &members::Members) -> Outcome<()> {
    let limit = number(&all[0].cfg, "parallel_requests", 1)?;
    metrics::level("devdesk_places", &[], limit as f64);
    worker::children::allow(worker::children::most(&all[0].cfg)?);
    let mut grouped = BTreeMap::<String, BTreeMap<String, Project>>::new();
    for slot in all.iter().filter(|slot| !slot.cfg.is_null()) {
        let part = |key: &str| slot.cfg[key].as_str().unwrap_or_default().to_owned();
        grouped
            .entry(part("tenant"))
            .or_default()
            .entry(part("project_id"))
            .or_default()
            .push_back(Member::new(slot.clone()));
    }
    let mut pool: Pool = grouped
        .into_values()
        .map(|g| g.into_values().collect())
        .collect();
    let (say, hear) = mpsc::channel();
    let done = thread::scope(|threads| {
        let desk = Desk {
            threads,
            places: Arc::new(Places(Mutex::new(limit))),
            say,
            hear,
            asked: Cell::new(0),
        };
        desk.serve(&mut pool).inspect_err(|_| lease::leave())
    });
    // A database that does not answer costs only the word to its own services.
    thread::scope(|threads| {
        for members in members::neighbours(all) {
            threads.spawn(move || {
                for c in members.iter().filter_map(|slot| slot.opened()) {
                    node::left(&c);
                    if let Err(e) = coordination::waits(&c, false) {
                        let _about = c.about(None);
                        journal::failed(Warn, "node.word_failed", &e, json!({}));
                    }
                }
            });
        }
    });
    done
}

/// One claim. The same request may be claimed again before the thread of its last turn is gone.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Turn(String, u64);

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
