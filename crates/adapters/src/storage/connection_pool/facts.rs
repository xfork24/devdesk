//! Pool-local committed facts. The dataset lock excludes other writers. Do
//! not share entries across replacement pools, even at the same pathname.
use super::*;
use devdesk_domain::Project;
use std::sync::atomic::AtomicU8;

struct State<T> {
    generation: u64,
    writers: usize,
    value: Option<T>,
}
pub(super) struct Fact<T>(Mutex<State<T>>);
impl<T> Default for Fact<T> {
    fn default() -> Self {
        Self(Mutex::new(State {
            generation: 0,
            writers: 0,
            value: None,
        }))
    }
}
impl<T: Clone> Fact<T> {
    fn change(&self, start: bool) {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        s.value = None;
        s.generation = s.generation.wrapping_add(1);
        if start {
            s.writers += 1
        } else {
            s.writers -= 1
        }
    }
    fn get(&self, read: impl FnOnce() -> Result<T>) -> Result<T> {
        self.observe(false, read)
    }
    fn observe(&self, force: bool, read: impl FnOnce() -> Result<T>) -> Result<T> {
        let generation = {
            let mut s = self.0.lock().map_err(storage)?;
            if force {
                // An exact admission check must observe the current committed
                // rows, even if another connection wrote outside this pool.
                s.generation = s.generation.wrapping_add(1);
                s.value = None;
            } else if let Some(value) = &s.value {
                performance::counter("facts.hit", 1);
                return Ok(value.clone());
            }
            s.generation
        };
        // Never hold the fact lock during checkout, SQL, or backoff. A reader
        // racing a transaction may return its snapshot but cannot publish it.
        performance::counter("facts.miss", 1);
        let value = read()?;
        let mut s = self.0.lock().map_err(storage)?;
        if s.writers == 0 && s.generation == generation {
            s.value = Some(value.clone())
        }
        Ok(value)
    }
}

#[derive(Default)]
pub(super) struct Facts {
    project: Fact<Project>,
    clock: Fact<u64>,
    writers: Fact<usize>,
}
const PROJECT: u8 = 1;
const CLOCK: u8 = 2;
const WRITERS: u8 = 4;

impl Facts {
    fn change(&self, mask: u8, start: bool) {
        if mask & PROJECT != 0 {
            self.project.change(start)
        }
        if mask & CLOCK != 0 {
            self.clock.change(start)
        }
        if mask & WRITERS != 0 {
            self.writers.change(start)
        }
    }
}

// A checkout may run several transactions or roll back a savepoint. Mark on
// first mutation and invalidate through the end of the lease in every case.
// catalog_clock is a rowid table updated by the schema triggers (including
// project mutations). The running predicate only reads turns and executions.
pub(super) struct Changes {
    facts: Arc<Facts>,
    mask: AtomicU8,
}
impl Changes {
    pub(super) fn install(conn: &mut ManagedConnection, facts: &Arc<Facts>) -> Result<()> {
        let state = Arc::new(Self {
            facts: facts.clone(),
            mask: AtomicU8::new(0),
        });
        let mark = state.clone();
        conn.connection
            .update_hook(Some(move |_, db: &str, table: &str, _| {
                if db != "main" {
                    return;
                }
                let bit = match table {
                    "projects" => PROJECT | CLOCK,
                    "catalog_clock" => CLOCK,
                    "turns" | "executions" => WRITERS,
                    _ => return,
                };
                let old = mark.mask.fetch_or(bit, Ordering::Relaxed);
                mark.facts.change(bit & !old, true);
            }))
            .map_err(storage)?;
        conn.changes = Some(state);
        Ok(())
    }
    pub(super) fn finish(&self, db: Option<&Connection>) {
        let mask = self.mask.swap(0, Ordering::Relaxed);
        if mask == 0 {
            return;
        }
        self.facts.change(mask, false);
        // Read back only affected facts on the same now-autocommit handle.
        // Failed refresh leaves a miss. It cannot undo an acknowledged write.
        let Some(db) = db else { return };
        let _span = performance::Span::new("facts.publish");
        if mask & PROJECT != 0 {
            let _ = self.facts.project.get(|| {
                let mut rows = crate::sql_rows::load_table::<Project>(db, "projects")?;
                if rows.len() != 1 {
                    return Err(err("storage", "项目摘要不可用"));
                }
                Ok(rows.remove(0))
            });
        }
        if mask & CLOCK != 0 {
            let _ = self
                .facts
                .clock
                .get(|| crate::configuration_cache::revision(db));
        }
        if mask & WRITERS != 0 {
            let _ = self
                .facts
                .writers
                .get(|| crate::scheduling_read::running(db));
        }
    }
}

impl ConnectionPool {
    pub(crate) fn catalog_generation(&self) -> Option<u64> {
        self.0.facts.clock.0.lock().ok().map(|s| s.generation)
    }
    pub(crate) fn project_fact(&self, id: &str) -> Result<Project> {
        let project = self.0.facts.project.get(|| {
            self.native_fact("facts.project", |db| crate::execution_read::project(db, id))
        })?;
        if project.id != id {
            return Err(err("storage", "项目摘要身份不匹配"));
        }
        Ok(project)
    }
    pub(crate) fn clock_fact(&self) -> Result<u64> {
        self.0
            .facts
            .clock
            .get(|| self.native_fact("facts.clock", crate::configuration_cache::revision))
    }
    pub(crate) fn confirmed_writers(&self) -> Option<usize> {
        self.0.facts.writers.0.lock().ok()?.value
    }
    pub(crate) fn writer_fact(&self) -> Result<usize> {
        self.0.facts.writers.observe(true, || {
            self.native_fact("facts.writers", crate::scheduling_read::running)
        })
    }
    // These three private predicates use only authoritative main tables.
    // No feature mount, materialization, owner publication or history scan.
    fn native_fact<T>(
        &self,
        stage: &'static str,
        query: impl Fn(&Connection) -> Result<T>,
    ) -> Result<T> {
        let _span = performance::Span::for_database(stage, self.observation_id());
        super::snapshot(|| {
            let conn = self.checkout(true)?;
            let _sql = performance::Span::new("sqlite.statement");
            query(&conn)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_commit_rollback_and_inflight_snapshot_have_separate_generations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("facts.sqlite3");
        let mut db = ManagedConnection::open(&path).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL;CREATE TABLE catalog_clock(id INTEGER PRIMARY KEY,revision INTEGER);
        INSERT INTO catalog_clock VALUES(1,1); CREATE TABLE config(value);
        CREATE TRIGGER clock AFTER INSERT ON config BEGIN UPDATE catalog_clock SET revision=revision+1; END;").unwrap();
        let pool = ConnectionPool::new(&path, ManagedConnection::existing(&path).unwrap()).unwrap();
        Changes::install(&mut db, &pool.0.facts).unwrap();
        assert_eq!(pool.clock_fact().unwrap(), 1);
        db.execute_batch("BEGIN IMMEDIATE; INSERT INTO config VALUES(1)")
            .unwrap();
        assert_eq!(pool.clock_fact().unwrap(), 1);
        db.execute_batch("ROLLBACK").unwrap();
        db.changes.as_ref().unwrap().finish(Some(&db));
        assert_eq!(pool.clock_fact().unwrap(), 1);
        db.execute_batch("INSERT INTO config VALUES(2)").unwrap();
        db.changes.as_ref().unwrap().finish(Some(&db));
        let trace = performance::Trace::start();
        assert_eq!(pool.clock_fact().unwrap(), 2);
        assert!(trace.finish()["spans"]["sqlite.pool_wait"].is_null());
        drop(pool);
        let replacement = ConnectionPool::read_only(&path).unwrap();
        assert_eq!(replacement.clock_fact().unwrap(), 2);
    }
    #[test]
    fn racing_reader_cannot_republish_an_old_value() {
        let fact = Fact::<usize>::default();
        assert_eq!(
            fact.get(|| {
                fact.change(true);
                fact.change(false);
                fact.get(|| Ok(2))?;
                Ok(1)
            })
            .unwrap(),
            1
        );
        assert_eq!(fact.get(|| panic!("new generation lost")).unwrap(), 2);
    }
}
