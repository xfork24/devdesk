//! The connections of this process to one database, for one purpose. They open when they are
//! needed, up to a limit, and every service of the process that lives in this database uses them.
use super::{
    Outcome, PROBING, WRITING, Warn, address::Address, error, journal, json, line, link::Session,
};
use postgres::SimpleQueryMessage;
use std::{
    collections::BTreeMap,
    sync::{Arc, Condvar, Mutex, MutexGuard, Weak},
    time::{Duration, Instant},
};

/// A database that cannot be reached is not asked again before this time is over.
const REFUSED: Duration = Duration::from_millis(500);

/// How long this side waits without hearing anything: twice what the server allows a statement
/// (`WRITING`, `PROBING`). The server has no limit of its own for a commit.
pub(super) const SILENT: Duration = Duration::from_secs(8);
const PROBED: Duration = Duration::from_millis(1200);

/// What the last attempts to reach a database said, for every purpose it is used for. Whoever
/// reaches it again opens it for all, so that nobody is refused once the probe reports success.
#[derive(Default)]
pub(super) struct Reach {
    refused: Option<(Instant, String)>,
    reached: Option<Instant>,
    /// When a connection was last found broken. The others were open then, whatever they are for.
    broke: Option<Instant>,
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
    if let Ok(address) = Address::parse(database)
        && address.exposed()
    {
        let text = "passwords and data travel unencrypted to another machine. Set sslmode=verify-full \
                    in its address, or sslmode=disable to say that this is intended";
        journal::write(Warn, "database.unprotected", json!({"message":text}));
    }
    let reach = Arc::new(Mutex::new(Reach::default()));
    let new = Arc::new(Shared {
        work: Connections::new(1, WRITING, SILENT, reach.clone()),
        renewals: Connections::new(1, WRITING, SILENT, reach.clone()),
        probes: Connections::new(2, PROBING, PROBED, reach),
    });
    known.insert(database.to_owned(), Arc::downgrade(&new));
    new
}

pub(super) struct Connections {
    settings: &'static str,
    silent: Duration,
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
    /// The backends of connections that were given up in silence. One of them may still wait for
    /// a standby inside its commit. Until it is through, it counts as one of ours.
    left: Vec<i32>,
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
    pub fn new(
        limit: usize,
        settings: &'static str,
        silent: Duration,
        reach: Arc<Mutex<Reach>>,
    ) -> Self {
        Self {
            settings,
            silent,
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
        let (refusal, broke) = {
            let reach = self.reach();
            (reach.refusal(), reach.broke)
        };
        let known = std::mem::take(&mut state.idle);
        let (usable, gone): (Vec<_>, Vec<_>) = known
            .into_iter()
            .partition(|session| !session.is_closed() && Some(session.used) > broke);
        state.idle = usable;
        let open = state.idle.pop();
        if open.is_none()
            && let Some(code) = refusal
        {
            return Err(code);
        }
        *state.lent.entry(borrower.to_owned()).or_default() += 1;
        drop(state);
        drop(gone);
        let mut lent = Lent {
            from: self,
            borrower: borrower.to_owned(),
            rested: open.is_some(),
            session: open,
        };
        if lent.session.is_none() {
            let begun = Instant::now();
            let answer = self
                .connect(database)
                .and_then(|session| self.settle(session));
            self.reach().note(begun, answer.as_ref().err());
            lent.session = Some(answer?);
        }
        Ok(lent)
    }

    fn connect(&self, database: &str) -> Outcome<Session> {
        let (mut client, patience) = line::open(&Address::parse(database)?)?;
        let said = client
            .simple_query(&format!("{};SELECT pg_backend_pid()", self.settings))
            .map_err(error)?;
        let backend = said.iter().find_map(|one| match one {
            SimpleQueryMessage::Row(row) => row.get(0)?.parse().ok(),
            _ => None,
        });
        let backend = backend.ok_or("runtime_storage")?;
        Ok(Session::new(client, patience, self.silent, backend))
    }
    /// A server that keeps commits waiting for its standby would otherwise get another
    /// connection for each one that was given up here, until it has none left for anybody.
    fn settle(&self, mut session: Session) -> Outcome<Session> {
        let left = self.state().left.clone();
        if left.is_empty() {
            return Ok(session);
        }
        let waiting: Vec<i32> = session
            .client()
            .query_one(
                "SELECT coalesce(array_agg(pid),'{}') FROM pg_stat_activity
                 WHERE pid=ANY($1) AND wait_event='SyncRep'",
                &[&left],
            )
            .map_err(error)?
            .get(0);
        let mut state = self.state();
        state
            .left
            .retain(|pid| waiting.contains(pid) || !left.contains(pid));
        // This one is among those that are lent.
        if state.left.len() + state.lent.values().sum::<usize>() > state.limit {
            return Err("writer_unavailable".into());
        }
        Ok(session)
    }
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
        let mut session = self.session.take();
        if session.as_ref().is_some_and(Session::is_closed) {
            // The server went away, or its packets do. What rests now would fail one by one, each
            // after its own wait.
            self.from.reach().broke = Some(Instant::now());
        }
        let mut state = self.from.state();
        if let Some(count) = state.lent.get_mut(&self.borrower) {
            *count -= 1;
            if *count == 0 {
                state.lent.remove(&self.borrower);
            }
        }
        if let Some(mut open) = session.take_if(|one| !one.is_closed()) {
            open.used = Instant::now();
            state.idle.push(open);
        }
        if let Some(silent) = session.as_ref().filter(|one| one.silent()) {
            state.left.push(silent.backend);
        }
        drop(state);
        drop(session);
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
    fn two_accounts_at_one_server_never_share_a_connection() {
        let [one, again, other] = ["a", "a", "b"]
            .map(|who| shared(&format!("postgresql://{who}:x@shared.test:5432/runtime")));
        assert!(Arc::ptr_eq(&one, &again));
        assert!(!Arc::ptr_eq(&one, &other));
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
        let pool = Connections::new(1, WRITING, SILENT, Arc::default());
        let ask = || pool.lend(&database, "a", 1, None).err();
        assert_eq!(ask().as_deref(), Some("runtime_storage"));
        let first = pool.reach().refused.as_ref().unwrap().0;
        assert_eq!(ask().as_deref(), Some("runtime_storage"));
        assert_eq!(pool.reach().refused.as_ref().unwrap().0, first);
        std::thread::sleep(REFUSED);
        ask();
        assert_ne!(pool.reach().refused.as_ref().unwrap().0, first);
        let wrong = Connections::new(1, WRITING, SILENT, Arc::default());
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
