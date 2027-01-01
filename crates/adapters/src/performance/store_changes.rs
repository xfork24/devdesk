use super::*;
use devdesk_core::concurrency::{ResourceKey, ResourceVersion};
use std::sync::{Arc, Weak};

#[derive(Default)]
struct Listeners(Mutex<Vec<Weak<dyn Fn() + Send + Sync>>>);
impl Listeners {
    pub fn subscribe(&self, listener: Weak<dyn Fn() + Send + Sync>) {
        let mut listeners = self.0.lock().unwrap();
        listeners.retain(|value| value.strong_count() > 0);
        listeners.push(listener);
    }
    fn notify(&self) {
        let callbacks: Vec<Arc<dyn Fn() + Send + Sync>> = {
            let mut listeners = self.0.lock().unwrap();
            let callbacks = listeners.iter().filter_map(Weak::upgrade).collect();
            listeners.retain(|listener| listener.strong_count() > 0);
            callbacks
        };
        for callback in callbacks {
            callback();
        }
    }
}
#[derive(Default)]
pub(super) struct StoreChanges {
    readers: Listeners,
    scheduler: Listeners,
    generation: std::sync::atomic::AtomicU64,
    work: std::sync::atomic::AtomicU64,
}
impl StoreChanges {
    pub fn subscribe(&self, listener: Weak<dyn Fn() + Send + Sync>) {
        self.readers.subscribe(listener);
    }
    pub fn subscribe_scheduler(&self, listener: Weak<dyn Fn() + Send + Sync>) {
        self.scheduler.subscribe(listener);
    }
    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::Acquire)
    }
    /// Moves only with what can change a workflow, its steps or its manager.
    pub fn work(&self) -> u64 {
        self.work.load(std::sync::atomic::Ordering::Acquire)
    }
    pub fn notify(&self) {
        self.work.fetch_add(1, std::sync::atomic::Ordering::Release);
        self.notify_call();
    }
    /// There is something to carry out for an Agent, but its workflow stands where it stood.
    pub fn notify_call(&self) {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::Release);
        self.notify_progress();
    }
    /// The scheduler looks again, but what it has already judged stays judged.
    pub fn notify_progress(&self) {
        self.scheduler.notify();
        self.notify_readers();
    }
    pub fn notify_readers(&self) {
        self.readers.notify();
    }
}
pub(super) fn events_after(conn: &Connection, cursor: u64, limit: usize) -> Result<Vec<Event>> {
    let _span = performance::Span::new("events.indexed_read");
    let _history = history_archive::read_scope();
    let cursor = i64::try_from(cursor).unwrap_or(i64::MAX);
    let mut query = conn
        .prepare_cached(
            "SELECT id,target,kind,detail,time FROM events WHERE id>?1 ORDER BY id LIMIT ?2",
        )
        .map_err(storage)?;
    query
        .query_map(rusqlite::params![cursor, limit.clamp(1, 100)], |r| {
            Ok(Event {
                id: r.get(0)?,
                target: r.get(1)?,
                kind: r.get(2)?,
                detail: r.get(3)?,
                time: r.get(4)?,
            })
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?
        .into_iter()
        .map(|event| event_detail(conn, event))
        .collect()
}

pub(super) fn encode_versions(versions: &[ResourceVersion], compact: bool) -> Result<String> {
    if compact {
        let packed: Vec<_> = versions
            .iter()
            .map(|v| (&v.resource.kind, &v.resource.id, v.revision))
            .collect();
        serde_json::to_string(&packed).map_err(storage)
    } else {
        serde_json::to_string(versions).map_err(storage)
    }
}

pub(super) fn decode_versions(detail: &str) -> Result<Vec<ResourceVersion>> {
    if !detail.starts_with("[[") {
        return serde_json::from_str(detail).map_err(storage);
    }
    let parts: Vec<(String, String, u64)> = serde_json::from_str(detail).map_err(storage)?;
    Ok(parts
        .into_iter()
        .map(|(kind, id, revision)| ResourceVersion {
            resource: ResourceKey::new(kind, id),
            revision,
        })
        .collect())
}

pub(super) fn event_detail(conn: &Connection, mut event: Event) -> Result<Event> {
    event.detail =
        history_archive::text(conn, "events", Some(&event.id.to_string()), event.detail)?;
    if event.kind == "resource.changed" && event.detail.starts_with("[[") {
        event.detail = encode_versions(&decode_versions(&event.detail)?, false)?;
    }
    Ok(event)
}
/// The newest event. An aggregate would read every event through the merged views.
pub(super) const CURSOR: &str =
    "SELECT coalesce((SELECT id FROM events ORDER BY id DESC LIMIT 1),0)";
pub(super) fn cursor(conn: &Connection) -> Result<u64> {
    conn.query_row(CURSOR, [], |row| row.get(0))
        .map_err(storage)
}
pub(super) fn tail(
    conn: &Connection,
    cursor: u64,
    limit: usize,
) -> Result<Vec<devdesk_core::read_models::TailEvent>> {
    let _span = performance::Span::new("events.bounded_tail_read");
    let _history = history_archive::read_scope();
    let mut statement = conn.prepare_cached("SELECT id,CASE WHEN length(target)<=1024 THEN target ELSE '' END,CASE WHEN length(kind)<=128 THEN kind ELSE '' END,CASE WHEN length(detail)<=8192 THEN detail ELSE '' END,time,length(target)>1024 OR length(kind)>128 OR length(detail)>8192 FROM events WHERE id>?1 ORDER BY id LIMIT ?2").map_err(storage)?;
    statement
        .query_map(
            rusqlite::params![
                i64::try_from(cursor).unwrap_or(i64::MAX),
                limit.clamp(1, 100)
            ],
            |row| {
                Ok(devdesk_core::read_models::TailEvent {
                    event: Event {
                        id: row.get(0)?,
                        target: row.get(1)?,
                        kind: row.get(2)?,
                        detail: row.get(3)?,
                        time: row.get(4)?,
                    },
                    omitted: row.get(5)?,
                })
            },
        )
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?
        .into_iter()
        .map(|mut item| {
            item.event = event_detail(conn, item.event)?;
            if item.event.detail.len() > 8192 {
                item.event.detail.clear();
                item.omitted = true;
            }
            Ok(item)
        })
        .collect()
}
pub(super) fn pending_tools(conn: &Connection) -> Result<bool> {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM governance_records WHERE type='tool_call' AND (json_extract(data,'$.status') IN ('awaiting_approval','prepared','dispatched','needs_reconciliation') OR (json_extract(data,'$.status') IN ('succeeded','failed','cancelled') AND coalesce(json_extract(data,'$.reply_sent'),0)=0 AND json_extract(data,'$.invocation.session_id') IS NOT NULL)))",[],|r|r.get(0)).map_err(storage)
}
