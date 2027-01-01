//! Bounded recovery of already granted operations. A persisted observation can
//! be admitted again; absence of an observation never grants external I/O.
use crate::{concurrency::*, *};
use std::collections::BTreeMap;

// Only a process that actually saw the result may finish journaling it.
// The key includes the storage root, project and immutable grant. No entry
// authorizes another dispatch or bypasses receipt admission.
struct PendingJournal {
    prepared: Arc<PreparedChangeSet>,
    bytes: usize,
    remaining_windows: Option<u8>,
}

#[derive(Default)]
pub(crate) struct PendingJournals(std::sync::Mutex<BTreeMap<String, PendingJournal>>);
impl PendingJournals {
    pub(crate) fn retain(
        &self,
        key: String,
        prepared: PreparedChangeSet,
        remaining_windows: Option<u8>,
    ) -> Result<()> {
        let bytes = serde_json::to_vec(&prepared.changes[0].value)
            .map_err(|error| err("storage", error.to_string()))?
            .len();
        let mut pending = self.0.lock().map_err(|e| err("storage", e.to_string()))?;
        if let Some(original) = pending.get(&key) {
            return require(
                original.prepared.fingerprint == prepared.fingerprint,
                "同一授权不能替换原始观察",
            );
        }
        if pending.len() >= 128
            || pending
                .values()
                .map(|entry| entry.bytes)
                .sum::<usize>()
                .saturating_add(bytes)
                > 32 * 1024 * 1024
        {
            return Err(err(
                "resource_exhausted",
                "原始观察达到 128 份或 32 MiB 编码预算，需要核对原调用",
            ));
        }
        pending.insert(
            key,
            PendingJournal {
                prepared: Arc::new(prepared),
                bytes,
                remaining_windows,
            },
        );
        Ok(())
    }
    pub(crate) fn contains(&self, key: &str) -> Result<bool> {
        Ok(self
            .0
            .lock()
            .map_err(|e| err("storage", e.to_string()))?
            .contains_key(key))
    }
    pub(crate) fn flush(&self, engine: &Engine, key: String) -> Result<()> {
        let original = self
            .0
            .lock()
            .map_err(|e| err("storage", e.to_string()))?
            .get(&key)
            .map(|entry| entry.prepared.clone());
        if let Some(prepared) = original {
            // Concurrent flushes replay the same immutable command outside the lock.
            let outcome = commit_journal(engine, &prepared);
            let mut pending = self.0.lock().map_err(|e| err("storage", e.to_string()))?;
            if let Some(entry) = pending.get_mut(&key)
                && Arc::ptr_eq(&entry.prepared, &prepared)
            {
                if let Err(error) = &outcome
                    && error.is(ErrorCode::StorageBusy)
                {
                    if let Some(remaining) = &mut entry.remaining_windows {
                        *remaining = remaining.saturating_sub(1);
                        if *remaining == 0 {
                            pending.remove(&key);
                            return Err(err(
                                "conversation_dispatch_unresolved",
                                "原输入已派发但无法保存回执，必须核对原执行",
                            ));
                        }
                    }
                } else {
                    pending.remove(&key);
                }
            }
            outcome?;
        }
        Ok(())
    }
}

pub(crate) fn commit_journal(
    engine: &Engine,
    prepared: &PreparedChangeSet,
) -> Result<CommitReceipt> {
    let mut attempt = 0;
    loop {
        match engine.store.commit_changes(prepared) {
            Err(error) if error.is(ErrorCode::StorageBusy) && attempt < 7 => {
                attempt += 1;
                std::thread::yield_now();
            }
            result => return result,
        }
    }
}

/// Process-local scan position only. After interruption, read the durable queue
/// again from its head; a cursor never conveys permission to execute an intent.
#[derive(Default)]
pub(crate) struct RuntimeCursor<T>(std::sync::Mutex<T>);

impl<T: Default> RuntimeCursor<T> {
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(|interrupted| {
            let mut cursor = interrupted.into_inner();
            *cursor = T::default();
            self.0.clear_poison();
            cursor
        })
    }
}

impl Engine {
    pub fn scheduling_hints(&self) -> Result<crate::read_models::SchedulingHints> {
        let hints = self
            .store
            .scheduling_hints_at(&crate::environment::execution_clock())?;
        self.buffered_hints(hints)
    }
    /// In-memory replies may wake an otherwise unchanged database.
    pub fn buffered_hints(
        &self,
        mut hints: crate::read_models::SchedulingHints,
    ) -> Result<crate::read_models::SchedulingHints> {
        if self.has_buffered_provider_polls()? {
            hints.pending = true;
            if !hints.stages.contains(&SchedulingStage::Conversations) {
                hints.stages.push(SchedulingStage::Conversations);
            }
        }
        if self.has_buffered_context_observations()? {
            hints.pending = true;
            if !hints.stages.contains(&SchedulingStage::Platform) {
                hints.stages.push(SchedulingStage::Platform);
            }
        }
        Ok(hints)
    }
    pub fn pending_runtime_records(
        &self,
        kind: &str,
        status: &str,
    ) -> Result<Vec<ResourceSnapshot>> {
        let cursor_key = format!("{kind}:{status}");
        let after = self
            .runtime_callback_cursors
            .lock()
            .get(&cursor_key)
            .cloned();
        let clock = crate::environment::execution_clock();
        let mut page = self
            .store
            .runtime_record_page_at(kind, status, after.as_deref(), &clock)?;
        // The rows before the cursor are as likely to have changed as those behind it. A caller
        // that finds nothing to do waits for the next commit, so it has to be given both.
        if page.next_after.is_none()
            && let Some(after) = &after
        {
            let head = self
                .store
                .runtime_record_page_at(kind, status, None, &clock)?;
            page.ids
                .extend(head.ids.into_iter().take_while(|id| id <= after));
        }
        if matches!(kind, "sealed_command_intent" | "configuration_transfer") {
            page.ids.truncate(4);
        }
        let keys = page
            .ids
            .iter()
            .map(|id| ResourceKey::new("governance", id))
            .collect::<Vec<_>>();
        let rows = self.store.read_resources(&keys)?;
        require(
            rows.len() == keys.len() && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
            "恢复分页事实读取不完整",
        )?;
        let mut cursors = self.runtime_callback_cursors.lock();
        // A bounded caller may process only the first row before yielding.
        // Advance one candidate, not the entire page: otherwise every short
        // pass wraps to the same first row and permanently skips its siblings.
        if let Some(id) = page.ids.first() {
            cursors.insert(cursor_key, id.clone());
        } else {
            cursors.remove(&cursor_key);
        }
        Ok(rows
            .into_iter()
            .filter(|r| {
                r.value.as_ref().is_some_and(|v| {
                    v["type"] == kind
                        && v["data"][if kind == "workflow_driver" {
                            "mode"
                        } else {
                            "status"
                        }] == status
                })
            })
            .collect())
    }
}

#[cfg(test)]
mod cursor_tests {
    use super::*;

    #[test]
    fn poisoned_scan_restarts_at_head_without_accepting_partial_progress() {
        let cursor = RuntimeCursor::<Option<Id>>::default();
        let peer = RuntimeCursor::<Option<Id>>::default();
        *peer.lock() = Some("other-project".into());
        let failed = std::panic::catch_unwind(|| {
            let mut partial = cursor.lock();
            *partial = Some("uncommitted-offset".into());
            panic!("interrupted before completing the scan");
        });
        assert!(failed.is_err());
        assert_eq!(*cursor.lock(), None);
        assert_eq!(peer.lock().as_deref(), Some("other-project"));
        *cursor.lock() = Some("new-committed-scan-position".into());
        assert_eq!(
            cursor.lock().as_deref(),
            Some("new-committed-scan-position")
        );
    }
}
