//! The connections of one store for one purpose. They open when they are needed, up to a limit,
//! so that a slow transaction holds up only itself.
use super::{Outcome, error, link::Session};
use postgres::NoTls;
use std::{
    sync::{Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};

pub(super) struct Connections {
    limit: usize,
    settings: &'static str,
    state: Mutex<State>,
    returned: Condvar,
}
#[derive(Default)]
struct State {
    idle: Vec<Session>,
    lent: usize,
}

/// A connection in use. It goes back when this is dropped, unless it broke.
pub(super) struct Lent<'a> {
    from: &'a Connections,
    session: Option<Session>,
}

impl Connections {
    pub fn new(limit: usize, settings: &'static str) -> Self {
        Self {
            limit: limit.max(1),
            settings,
            state: Mutex::default(),
            returned: Condvar::new(),
        }
    }
    pub fn resize(&mut self, limit: usize) {
        self.limit = limit.max(1);
    }
    /// Closes those that nobody uses. The next transaction opens one again.
    pub fn close_idle(&self) {
        let idle = std::mem::take(&mut self.state().idle);
        drop(idle);
    }
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `patience`: how long to wait while all of them are in use. `None`: as long as it takes.
    pub fn lend(&self, database: &str, patience: Option<Duration>) -> Outcome<Lent<'_>> {
        let start = Instant::now();
        let mut state = self.state();
        while state.lent >= self.limit {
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
        state.lent += 1;
        let open = state.idle.pop().filter(|session| !session.is_closed());
        drop(state);
        let mut lent = Lent {
            from: self,
            session: open,
        };
        if lent.session.is_none() {
            lent.session = Some(connect(database, self.settings)?);
        }
        Ok(lent)
    }
}

fn connect(database: &str, settings: &str) -> Outcome<Session> {
    let mut cfg = database.parse::<postgres::Config>().map_err(error)?;
    cfg.connect_timeout(Duration::from_secs(2));
    let mut client = cfg.connect(NoTls).map_err(error)?;
    client.batch_execute(settings).map_err(error)?;
    Ok(Session::new(client))
}

impl Lent<'_> {
    pub fn session(&mut self) -> Outcome<&mut Session> {
        self.session.as_mut().ok_or_else(|| "no_connection".into())
    }
}
impl Drop for Lent<'_> {
    fn drop(&mut self) {
        let session = self.session.take();
        let mut state = self.from.state();
        state.lent -= 1;
        match session {
            Some(session) if !session.is_closed() => state.idle.push(session),
            // The server went away. The connections that are as old would fail one by one.
            Some(_) => {
                let gone = std::mem::take(&mut state.idle);
                drop(state);
                drop(gone);
                self.from.returned.notify_one();
                return;
            }
            None => {}
        }
        drop(state);
        self.from.returned.notify_one();
    }
}
