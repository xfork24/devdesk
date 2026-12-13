//! Bounded recovery of already granted operations. A persisted observation can
//! be admitted again; absence of an observation never grants external I/O.
use crate::{concurrency::*, *};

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
        let mut hints = self
            .store
            .scheduling_hints_at(&crate::environment::execution_clock())?;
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
        if page.ids.is_empty() && after.is_some() {
            page = self
                .store
                .runtime_record_page_at(kind, status, None, &clock)?;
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
