//! Never capture SQL, bindings or pathnames. Keep errors separate from
//! bounded lifecycle samples so a cold-open burst cannot hide a failure.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
static SEQUENCE: AtomicU64 = AtomicU64::new(1);
#[derive(Default)]
struct FileState {
    live: usize,
    closed: Option<Instant>,
}
static FILES: LazyLock<Mutex<BTreeMap<String, FileState>>> = LazyLock::new(Default::default);

#[derive(Clone, Serialize)]
pub(crate) struct Identity {
    pub(super) database_path_sha256: String,
    role: &'static str,
    connection_id: u64,
    read_only: bool,
}
pub(crate) struct Lifetime {
    id: Identity,
    closing: Option<Instant>,
    pub(crate) recent_reopen: bool,
}
impl Identity {
    pub(crate) fn opening(path: &Path, read_only: bool) -> Self {
        let id = Identity {
            database_path_sha256: format!(
                "{:x}",
                Sha256::digest(path.to_string_lossy().as_bytes())
            ),
            role: if path.parent().is_some_and(|v| v.ends_with("owners-v1")) {
                "owner"
            } else if path.ends_with("project.sqlite3") {
                "project"
            } else if path.ends_with("global.sqlite3") {
                "global"
            } else {
                "auxiliary"
            },
            connection_id: SEQUENCE.fetch_add(1, Ordering::Relaxed),
            read_only,
        };
        CURRENT.with_borrow_mut(|m| {
            if let Some(m) = m {
                m.connection = Some(id.clone());
                m.in_transaction = None;
            }
        });
        id
    }
}
impl Lifetime {
    pub(crate) fn opened(id: Identity) -> Self {
        let (live, age) = {
            let mut files = FILES.lock().unwrap_or_else(|e| e.into_inner());
            if files.len() >= 4096 {
                files.retain(|_, v| v.live > 0);
            }
            let f = files.entry(id.database_path_sha256.clone()).or_default();
            f.live += 1;
            (
                f.live,
                f.closed.take().map(|t| t.elapsed().as_secs_f64() * 1000.),
            )
        };
        let this = Self {
            id,
            closing: None,
            recent_reopen: age.is_some_and(|gap| gap < 100.),
        };
        this.event("open", Some(live), age);
        this
    }
    pub(crate) fn selected(&self, db: &rusqlite::Connection) {
        CURRENT.with_borrow_mut(|m| {
            if let Some(m) = m {
                m.in_transaction = Some(!db.is_autocommit());
                if m.connection.as_ref().map(|x| x.connection_id) != Some(self.id.connection_id) {
                    m.connection = Some(self.id.clone());
                }
            }
        })
    }
    pub(crate) fn event(
        &self,
        operation: &'static str,
        live: Option<usize>,
        duration_ms: Option<f64>,
    ) {
        CURRENT.with_borrow_mut(|m|if let Some(m)=m{
            if m.lifecycle.len()<64 {
                m.lifecycle.push(json!({"connection":self.id,"event":operation,"live":live,"ms":duration_ms,"at_us":crate::performance::connections::wall_us()}));
            }else{m.lifecycle_omitted+=1;}
        })
    }
    pub(crate) fn closing(&mut self) {
        self.closing = Some(Instant::now());
        self.event("close_start", None, None);
    }
}
fn wall_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}
impl Drop for Lifetime {
    fn drop(&mut self) {
        let live = {
            let mut files = FILES.lock().unwrap_or_else(|e| e.into_inner());
            let Some(file) = files.get_mut(&self.id.database_path_sha256) else {
                return;
            };
            file.live -= 1;
            if file.live == 0 {
                file.closed = Some(Instant::now())
            }
            file.live
        };
        if live == 0 {
            counter("sqlite.last_close", 1);
        }
        counter("sqlite.closed", 1);
        self.event(
            "close_end",
            Some(live),
            self.closing.map(|t| t.elapsed().as_secs_f64() * 1000.),
        );
    }
}
pub(crate) fn failure(code: i32) {
    CURRENT.with_borrow_mut(|current|if let Some(m)=current {
        let path=m.active.iter().map(|(_,stage)|*stage).collect::<Vec<_>>();
        m.sqlite_errors.push(json!({"primary":code&255,"extended":code,"connection":m.connection,"stages":path,"transaction_at_borrow":m.in_transaction,"busy_ms":m.spans.get("sqlite.busy_wait").map_or(0.,|v|v.total_ms),"at_us":wall_us(),"busy_callbacks":m.spans.get("sqlite.busy_wait").map_or(0,|v|v.calls)}));
    });
}
