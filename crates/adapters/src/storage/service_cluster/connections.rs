//! The connections of this process to one database, for one purpose. They open when they are
//! needed, up to a limit, and every service of the process that lives in this database uses them.
use super::{Outcome, PROBING, WRITING, Warn, error, journal, json, link::Session};
use postgres::NoTls;
use std::{
    collections::BTreeMap,
    sync::{Arc, Condvar, Mutex, MutexGuard, Weak},
    time::{Duration, Instant},
};

/// A database that cannot be reached is not asked again before this time is over.
const REFUSED: Duration = Duration::from_millis(500);

/// What the last attempts to reach a database said, for every purpose it is used for. Whoever
/// reaches it again opens it for all, so that nobody is refused once the probe reports success.
#[derive(Default)]
pub(super) struct Reach {
    refused: Option<(Instant, String)>,
    reached: Option<Instant>,
}
impl Reach {
    fn refusal(&self) -> Option<String> {
        let (at, code) = self.refused.as_ref()?;
        (at.elapsed() < REFUSED).then(|| code.clone())
    }
    /// `begun`: when the attempt began. One that is older than the last success says nothing.
    fn note(&mut self, begun: Instant, failure: Option<&String>) {
        match failure {
            None => {
                self.refused = None;
                self.reached = Some(Instant::now());
            }
            Some(_) if self.reached.is_some_and(|at| at > begun) => (),
            Some(code) => self.refused = Some((Instant::now(), code.clone())),
        }
    }
}

/// Everything one process needs of one database, however many of its services live there.
pub(super) struct Shared {
    pub work: Connections,
    pub renewals: Connections,
    pub probes: Connections,
}
static KNOWN: Mutex<BTreeMap<String, Weak<Shared>>> = Mutex::new(BTreeMap::new());
/// The connections of this process to all of its databases: what for, their state, and how many.
pub fn count() -> Vec<(&'static str, &'static str, usize)> {
    let known = KNOWN.lock().unwrap_or_else(|p| p.into_inner());
    let shared: Vec<_> = known.values().filter_map(Weak::upgrade).collect();
    drop(known);
    let mut found = vec![];
    for one in &shared {
        for (purpose, of) in [
            ("work", &one.work),
            ("renewals", &one.renewals),
            ("probes", &one.probes),
        ] {
            let state = of.state();
            found.push((purpose, "lent", state.lent.values().sum()));
            found.push((purpose, "idle", state.idle.len()));
            found.push((purpose, "limit", state.limit));
        }
    }
    found
}
/// It ends with the last store that uses it.
pub(super) fn shared(database: &str) -> Arc<Shared> {
    let mut known = KNOWN.lock().unwrap_or_else(|p| p.into_inner());
    known.retain(|_, one| one.strong_count() > 0);
    if let Some(one) = known.get(database).and_then(Weak::upgrade) {
        return one;
    }
    let reach = Arc::new(Mutex::new(Reach::default()));
    let new = Arc::new(Shared {
        work: Connections::new(1, WRITING, reach.clone()),
        renewals: Connections::new(1, WRITING, reach.clone()),
        probes: Connections::new(2, PROBING, reach),
    });
    known.insert(database.to_owned(), Arc::downgrade(&new));
    new
}

pub(super) struct Connections {
    settings: &'static str,
    state: Mutex<State>,
    returned: Condvar,
    reach: Arc<Mutex<Reach>>,
}
#[derive(Default)]
struct State {
    limit: usize,
    /// The services that use these connections.
    services: usize,
    idle: Vec<Session>,
    lent: BTreeMap<String, usize>,
}
impl State {
    /// Where several services share the connections, whoever has some leaves as many free as it
    /// has itself. Slow transactions of one service then never take all of them.
    fn allows(&self, borrower: &str, most: usize) -> bool {
        let mine = self.lent.get(borrower).copied().unwrap_or(0);
        let free = self.limit.saturating_sub(self.lent.values().sum());
        free > 0 && mine < most && (self.services < 2 || mine < free)
    }
}

/// A connection in use. It goes back when this is dropped, unless it broke.
pub(super) struct Lent<'a> {
    from: &'a Connections,
    borrower: String,
    session: Option<Session>,
    /// It was at rest before, so it may have broken without anybody noticing.
    rested: bool,
}

impl Connections {
    pub fn new(limit: usize, settings: &'static str, reach: Arc<Mutex<Reach>>) -> Self {
        Self {
            settings,
            reach,
            state: Mutex::new(State {
                limit,
                ..State::default()
            }),
            returned: Condvar::new(),
        }
    }
    /// The largest number that a service of this process declares counts for all of them.
    pub fn allow(&self, limit: usize) {
        let mut state = self.state();
        state.limit = state.limit.max(limit);
    }
    pub fn join(&self) {
        self.state().services += 1;
    }
    pub fn leave(&self) {
        self.state().services -= 1;
    }
    pub fn several(&self) -> bool {
        self.state().services > 1
    }
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn reach(&self) -> MutexGuard<'_, Reach> {
        self.reach.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `most`: how many this borrower may have at once. `patience`: how long to wait for one.
    /// `None`: as long as it takes.
    pub fn lend(
        &self,
        database: &str,
        borrower: &str,
        most: usize,
        patience: Option<Duration>,
    ) -> Outcome<Lent<'_>> {
        let start = Instant::now();
        let mut state = self.state();
        while !state.allows(borrower, most) {
            let left = match patience {
                None => Duration::from_secs(60),
                Some(limit) => limit
                    .checked_sub(start.elapsed())
                    .filter(|left| !left.is_zero())
                    .ok_or("writer_unavailable")?,
            };
            state = self
                .returned
                .wait_timeout(state, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        state.idle.retain(|session| !session.is_closed());
        let open = state.idle.pop();
        if open.is_none()
            && let Some(code) = self.reach().refusal()
        {
            return Err(code);
        }
        *state.lent.entry(borrower.to_owned()).or_default() += 1;
        drop(state);
        let mut lent = Lent {
            from: self,
            borrower: borrower.to_owned(),
            rested: open.is_some(),
            session: open,
        };
        if lent.session.is_none() {
            let begun = Instant::now();
            let answer = connect(database, self.settings);
            self.reach().note(begun, answer.as_ref().err());
            lent.session = Some(answer?);
        }
        Ok(lent)
    }
}

fn connect(database: &str, settings: &str) -> Outcome<Session> {
    let mut cfg = database
        .parse::<postgres::Config>()
        .map_err(|_| "invalid_database")?;
    cfg.connect_timeout(Duration::from_secs(2));
    let mut client = cfg.connect(NoTls).map_err(|e| {
        match e.code().map(|state| state.code()) {
            // The server answered: this account or this database is not the right one.
            Some(state) if state.starts_with("28") || matches!(state, "3D000" | "42501") => {
                journal::write(Warn, "database.refused", json!({"sqlstate":state}));
                "database_refused".into()
            }
            _ => error(e),
        }
    })?;
    client.batch_execute(settings).map_err(error)?;
    Ok(Session::new(client))
}

impl Lent<'_> {
    /// Whether it broke while it was at rest. Nothing it was asked for has happened then.
    pub fn stale(&self) -> bool {
        self.rested && self.session.as_ref().is_none_or(Session::is_closed)
    }
    pub fn session(&mut self) -> Outcome<&mut Session> {
        self.session.as_mut().ok_or_else(|| "no_connection".into())
    }
}
impl Drop for Lent<'_> {
    fn drop(&mut self) {
        let session = self.session.take();
        let mut state = self.from.state();
        if let Some(count) = state.lent.get_mut(&self.borrower) {
            *count -= 1;
            if *count == 0 {
                state.lent.remove(&self.borrower);
            }
        }
        let gone = match session {
            Some(session) if !session.is_closed() => {
                state.idle.push(session);
                vec![]
            }
            // The server went away. The connections that are as old would fail one by one.
            Some(_) => std::mem::take(&mut state.idle),
            None => vec![],
        };
        drop(state);
        drop(gone);
        // Not everybody who waits may take this one.
        self.from.returned.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(services: usize, lent: &[(&str, usize)]) -> State {
        State {
            limit: 8,
            services,
            lent: lent.iter().map(|(who, n)| (who.to_string(), *n)).collect(),
            ..State::default()
        }
    }

    #[test]
    fn a_service_alone_may_use_every_connection() {
        assert!(with(1, &[("a", 7)]).allows("a", 8));
        assert!(!with(1, &[("a", 8)]).allows("a", 9));
        assert!(!with(1, &[("a alone", 1)]).allows("a alone", 1));
    }

    #[test]
    fn slow_services_together_leave_a_connection_for_the_next_one() {
        assert!(with(3, &[("a", 3)]).allows("a", 8));
        assert!(!with(3, &[("a", 4)]).allows("a", 8));
        let slow = with(4, &[("a", 4), ("b", 2), ("c", 1)]);
        assert!(!["a", "b", "c"].iter().any(|one| slow.allows(one, 8)));
        assert!(slow.allows("d", 8));
    }

    #[test]
    fn a_database_that_is_away_is_asked_once() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let database = format!("postgresql://nobody@127.0.0.1:{port}/none");
        let pool = Connections::new(1, WRITING, Arc::default());
        let ask = || pool.lend(&database, "a", 1, None).err();
        assert_eq!(ask().as_deref(), Some("runtime_storage"));
        let first = pool.reach().refused.as_ref().unwrap().0;
        assert_eq!(ask().as_deref(), Some("runtime_storage"));
        assert_eq!(pool.reach().refused.as_ref().unwrap().0, first);
        std::thread::sleep(REFUSED);
        ask();
        assert_ne!(pool.reach().refused.as_ref().unwrap().0, first);
        let wrong = Connections::new(1, WRITING, Arc::default());
        assert_eq!(
            wrong.lend("no address", "a", 1, None).err().as_deref(),
            Some("invalid_database")
        );
    }
    #[test]
    fn whoever_reaches_the_database_opens_it_for_all() {
        let mut reach = Reach::default();
        let (early, away) = (Instant::now(), String::from("runtime_storage"));
        reach.note(early, Some(&away));
        assert_eq!(reach.refusal().as_deref(), Some("runtime_storage"));
        reach.note(Instant::now(), None);
        assert_eq!(reach.refusal(), None);
        // An attempt from before the return ends late.
        reach.note(early, Some(&away));
        assert_eq!(reach.refusal(), None);
        std::thread::sleep(Duration::from_millis(1));
        reach.note(Instant::now(), Some(&away));
        assert_eq!(reach.refusal().as_deref(), Some("runtime_storage"));
    }
}
