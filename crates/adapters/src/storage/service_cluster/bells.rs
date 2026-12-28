//! Who learns that there is something to do. A loop looks at the store once, with one read, and
//! then sleeps until the next record is due, until somebody rings, or for `SCAN` at the latest.
//! A lost notice therefore costs time and nothing else.
//!
//! A notice leaves after the commit it speaks of, in a transaction of its own: PostgreSQL lets
//! only one transaction with a notice commit at a time. What waits to be sent is sent once.
use super::{
    Outcome, Store, Warn,
    connections::{Connections, Place, SILENT},
    error, journal, json,
};
use postgres::fallible_iterator::FallibleIterator;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicI32, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

/// How often the connection that listens looks whether another service of this process has opened.
const NEW: Duration = Duration::from_secs(1);
/// Without a notice every loop looks again after this time.
pub const SCAN: Duration = Duration::from_secs(3);
/// How often a silent connection has to prove that it is still there.
const ALIVE: Duration = Duration::from_secs(10);

const NAMED: &str =
    "SET application_name='devdesk notices';SET lock_timeout='2s';SET statement_timeout='4s'";

/// What was heard in this process, about all of its databases.
#[derive(Default)]
struct Heard {
    /// Grows with everything, so that a sleeper notices what happened while it was awake.
    total: u64,
    /// Everything may have changed: notices were lost.
    lost: u64,
    /// Only for the names somebody in this process waits for.
    named: BTreeMap<String, u64>,
}
static HEARD: Mutex<Heard> = Mutex::new(Heard {
    total: 0,
    lost: 0,
    named: BTreeMap::new(),
});
static STIRRED: Condvar = Condvar::new();

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|p| p.into_inner())
}
fn hear(change: impl FnOnce(&mut Heard)) {
    let mut heard = lock(&HEARD);
    heard.total += 1;
    change(&mut heard);
    drop(heard);
    STIRRED.notify_all();
}
fn hear_name(name: &str) {
    hear(|heard| {
        if let Some(count) = heard.named.get_mut(name) {
            *count += 1;
        }
    });
}
/// Wakes every sleeper of this process, for example because the process ends.
pub fn stir() {
    hear(|_| ());
}

/// The sleep of one loop. Whatever happened since it last woke ends the next one at once.
#[derive(Default)]
pub struct Rest(u64);
impl Rest {
    pub fn until(&mut self, end: Instant) {
        let mut heard = lock(&HEARD);
        while heard.total == self.0 {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            heard = STIRRED
                .wait_timeout(heard, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        self.0 = heard.total;
    }
}

/// What one loop knows about the records it waits for.
pub struct Watch {
    kinds: &'static [&'static str],
    names: Vec<String>,
    seen: Option<u64>,
    again: Instant,
}
impl Watch {
    fn count(&self) -> u64 {
        let heard = lock(&HEARD);
        let named = self.names.iter().filter_map(|name| heard.named.get(name));
        heard.lost + named.sum::<u64>()
    }
    /// Whether it is time to look: somebody rang, or the time to look again has come. The caller
    /// looks after this call, so that a notice during the look counts for the next one.
    pub fn rang(&mut self) -> bool {
        let count = self.count();
        if self.seen == Some(count) && Instant::now() < self.again {
            return false;
        }
        self.seen = Some(count);
        self.pause(SCAN);
        true
    }
    /// Looks again after this time even if nobody rings.
    pub fn pause(&mut self, time: Duration) {
        self.again = Instant::now() + time;
    }
    /// Looks again right away.
    pub fn more(&mut self) {
        self.seen = None;
    }
    pub fn again(&self) -> Instant {
        if self.seen.is_none() {
            Instant::now()
        } else {
            self.again
        }
    }
}

impl Store {
    /// Waits for records of these kinds in the scope of this store.
    pub fn watch(&self, kinds: &'static [&'static str]) -> Watch {
        let names: Vec<_> = kinds.iter().map(|kind| name(&self.scope, kind)).collect();
        {
            let mut heard = lock(&HEARD);
            for name in &names {
                heard.named.entry(name.clone()).or_default();
            }
        }
        wire(&self.pool.place).listen(&self.scope);
        Watch {
            kinds,
            names,
            seen: None,
            again: Instant::now(),
        }
    }
    /// Whether one of the records is due. Reads at most once until somebody rings, until the next
    /// one is due or until it is time for a scan.
    pub fn stirs(&self, watch: &mut Watch) -> Outcome<bool> {
        if !watch.rang() {
            return Ok(false);
        }
        self.look(watch)
    }
    /// The same for a loop that has already been rung for.
    pub fn look(&self, watch: &mut Watch) -> Outcome<bool> {
        let due = self.due(watch.kinds)?;
        if let Some(wait) = due {
            watch.pause(wait.min(SCAN));
        }
        Ok(due.is_some_and(|wait| wait.is_zero()))
    }
    /// The time until the next record is due. A request that lost its wake is due now.
    fn due(&self, kinds: &[&str]) -> Outcome<Option<Duration>> {
        let wire = wire(&self.pool.place);
        let mut lent = self.lend(&wire.looks, &self.scope, usize::MAX)?;
        let row = lent
            .session()?
            .look(
                "SELECT CASE WHEN 'request'=ANY($2) AND EXISTS(SELECT 1 FROM runtime_record
                   WHERE scope=$1 AND kind='request' AND due IS NULL
                   AND body->>'scheduled_for' IS NOT NULL
                   AND body->>'status' IN ('running','queued')) THEN 0
                 ELSE (SELECT CASE WHEN min(next) IS NOT NULL
                   THEN greatest(min(next)-runtime_clock(),0) END FROM unnest($2) k,
                   LATERAL (SELECT min(due) next FROM runtime_record
                     WHERE scope=$1 AND kind=k AND due IS NOT NULL) r) END",
                &[&self.scope, &kinds],
            )
            .map_err(error)?;
        let wait: Option<i64> = row.get(0);
        Ok(wait.map(|ms| Duration::from_millis(ms as u64)))
    }
    /// Tells everybody about the records of a transaction that has just been committed.
    pub(super) fn ring(&self, names: BTreeSet<String>) {
        if names.is_empty() {
            return;
        }
        names.iter().for_each(|name| hear_name(name));
        wire(&self.pool.place).send(names);
    }
}
pub(super) fn name(scope: &str, kind: &str) -> String {
    format!("{scope} {kind}")
}

/// What the loops of this process share for one database, however many services there are: a
/// connection that listens, and one that looks for due records and sends notices.
struct Wire {
    place: Arc<Place>,
    looks: Connections,
    listening: AtomicBool,
    /// The scopes whose notices this process wants to hear.
    scopes: Mutex<BTreeSet<String>>,
    waiting: Mutex<BTreeSet<String>>,
    more: Condvar,
    /// The backend that sends for this process, which has already heard its own notices.
    own: AtomicI32,
}
fn wire(place: &Arc<Place>) -> Arc<Wire> {
    static WIRES: Mutex<Vec<Arc<Wire>>> = Mutex::new(vec![]);
    let mut wires = lock(&WIRES);
    if let Some(known) = wires.iter().find(|wire| Arc::ptr_eq(&wire.place, place)) {
        return known.clone();
    }
    let new = Arc::new(Wire {
        place: place.clone(),
        looks: Connections::new(1, NAMED, SILENT, Arc::default()),
        listening: AtomicBool::default(),
        scopes: Mutex::default(),
        waiting: Mutex::default(),
        more: Condvar::new(),
        own: AtomicI32::default(),
    });
    wires.push(new.clone());
    let sender = new.clone();
    keep("out", move || sender.speak());
    new
}
/// Runs until it fails, again and again.
fn keep(what: &'static str, run: impl Fn() -> Outcome<()> + Send + 'static) {
    thread::spawn(move || {
        let mut pause = Duration::from_millis(100);
        loop {
            let start = Instant::now();
            if let Err(code) = run() {
                journal::failed(
                    Warn,
                    "notices.interrupted",
                    &code,
                    json!({"direction":what}),
                );
            }
            if start.elapsed() > ALIVE {
                pause = Duration::from_millis(100);
            }
            thread::sleep(pause);
            pause = (pause * 2).min(SCAN);
        }
    });
}
impl Wire {
    fn send(&self, names: BTreeSet<String>) {
        lock(&self.waiting).extend(names);
        self.more.notify_one();
    }
    fn speak(&self) -> Outcome<()> {
        loop {
            let names: Vec<String> = {
                let mut waiting = lock(&self.waiting);
                while waiting.is_empty() {
                    waiting = self.more.wait(waiting).unwrap_or_else(|p| p.into_inner());
                }
                std::mem::take(&mut *waiting).into_iter().collect()
            };
            let mut lent = self.looks.lend(&self.place, "", 1, None)?;
            let client = lent.session()?.client();
            let own = client
                .query_one("SELECT pg_backend_pid()", &[])
                .map_err(error)?;
            self.own.store(own.get(0), Relaxed);
            client
                .execute(
                    "SELECT pg_notify(bell,name) FROM unnest($1::text[]) name
                     JOIN runtime_authority ON scope=split_part(name,' ',1)",
                    &[&names],
                )
                .map_err(error)?;
        }
    }
    fn listen(self: &Arc<Self>, scope: &str) {
        lock(&self.scopes).insert(scope.to_owned());
        if self.listening.swap(true, Relaxed) {
            return;
        }
        let wire = self.clone();
        keep("in", move || wire.hear());
    }
    fn hear(&self) -> Outcome<()> {
        let named = "SET application_name='devdesk notices'";
        let (mut db, patience, ..) = self.place.open(named, true)?;
        let (mut joined, mut heard) = (BTreeSet::new(), Instant::now());
        loop {
            self.join(&mut db, &mut joined)?;
            // Silence is normal from here on. `ALIVE` finds out whether it means anything.
            patience.set(None);
            let next = db.notifications().timeout_iter(NEW).next();
            match next.map_err(error)? {
                Some(notice) if notice.process_id() == self.own.load(Relaxed) => {}
                Some(notice) => hear_name(notice.payload()),
                None if heard.elapsed() < ALIVE => {
                    patience.set(Some(SILENT));
                    continue;
                }
                None => {
                    db.is_valid(Duration::from_secs(2)).map_err(error)?;
                    // A primary that was replaced may live on and never say anything again.
                    if let Some(guard) = &self.place.guard {
                        patience.set(Some(SILENT));
                        guard.check(&mut db)?;
                    }
                }
            }
            heard = Instant::now();
            patience.set(Some(SILENT));
        }
    }
    /// Listens to the channels of scopes that are new here. The name of a channel is a secret of
    /// its scope: whoever has the database can listen, but only to what he can name.
    fn join(&self, db: &mut postgres::Client, joined: &mut BTreeSet<String>) -> Outcome<()> {
        let new: Vec<_> = lock(&self.scopes).difference(joined).cloned().collect();
        if new.is_empty() {
            return Ok(());
        }
        let channels = db
            .query(
                "SELECT scope,format('LISTEN %I',bell) FROM runtime_authority WHERE scope=ANY($1)",
                &[&new],
            )
            .map_err(error)?;
        for row in &channels {
            db.batch_execute(row.get(1)).map_err(error)?;
            joined.insert(row.get(0));
        }
        // Nobody knows what was said there before.
        hear(|heard| heard.lost += 1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch(name: &str) -> Watch {
        lock(&HEARD).named.entry(name.into()).or_default();
        Watch {
            kinds: &[],
            names: vec![name.into()],
            seen: None,
            again: Instant::now(),
        }
    }

    #[test]
    fn a_loop_looks_once_until_somebody_rings_for_it() {
        let mut mine = watch("scope mine");
        assert!(mine.rang() && !mine.rang());
        hear_name("scope other");
        assert!(!mine.rang());
        hear_name("scope mine");
        assert!(mine.rang() && !mine.rang());
        hear(|heard| heard.lost += 1);
        assert!(mine.rang() && !mine.rang());
        mine.pause(Duration::ZERO);
        assert!(mine.rang());
    }

    #[test]
    fn what_happened_while_a_loop_was_awake_ends_its_next_sleep() {
        let mut rest = Rest::default();
        rest.until(Instant::now());
        stir();
        let start = Instant::now();
        rest.until(start + Duration::from_secs(60));
        assert!(start.elapsed() < Duration::from_secs(30));
    }
}
