//! Retain an original context read/reply observation until its local journal commits.
//! This queue grants no I/O; interruption still needs original-worker reconciliation.
use crate::{concurrency::*, *};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

pub(crate) type BufferedContextObservations = Arc<Mutex<VecDeque<Arc<ContextObservation>>>>;
pub(crate) struct ContextObservation {
    namespace: StoreNamespace,
    prepared: PreparedChangeSet,
    bytes: usize,
}
fn buffer_error() -> Error {
    err("storage", "原上下文观察缓冲已中断，需要核对原调用")
}
impl Engine {
    pub(crate) fn context_observation_buffered(
        &self,
        version: &ResourceVersion,
        phase: &str,
    ) -> Result<bool> {
        let namespace = self.store.namespace();
        let version = json!(version);
        Ok(self
            .unjournaled_context_observations
            .lock()
            .map_err(|_| buffer_error())?
            .iter()
            .any(|entry| {
                entry.namespace == namespace
                    && entry.prepared.changes.iter().any(|change| {
                        change.value["type"] == "context_call_observation"
                            && change.value["data"]["call_version"] == version
                            && change.value["data"]["phase"] == phase
                    })
            }))
    }
    pub(crate) fn has_buffered_context_observations(&self) -> Result<bool> {
        let namespace = self.store.namespace();
        Ok(self
            .unjournaled_context_observations
            .lock()
            .map_err(|_| buffer_error())?
            .iter()
            .any(|entry| entry.namespace == namespace))
    }
    pub(crate) fn journal_context_observation(
        &self,
        prepared: PreparedChangeSet,
    ) -> Result<CommitReceipt> {
        let namespace = self.store.namespace();
        let bytes = serde_json::to_vec(&(
            &namespace,
            &prepared.command_id,
            &prepared.fingerprint,
            prepared.read_set.versions(),
            prepared
                .changes
                .iter()
                .map(|c| (&c.resource, &c.value))
                .collect::<Vec<_>>(),
            &prepared.result,
            prepared.time,
        ))
        .map_err(|error| err("storage", error.to_string()))?
        .len();
        let original = {
            let mut queue = self
                .unjournaled_context_observations
                .lock()
                .map_err(|_| buffer_error())?;
            if let Some(original) = queue.iter().find(|entry| {
                entry.namespace == namespace && entry.prepared.command_id == prepared.command_id
            }) {
                require(
                    original.prepared.fingerprint == prepared.fingerprint
                        && original.prepared.read_set.versions() == prepared.read_set.versions(),
                    "后一份上下文观察不能替换原调用结果或版本",
                )?;
                original.clone()
            } else {
                if queue.len() >= 128
                    || bytes.saturating_add(queue.iter().map(|entry| entry.bytes).sum::<usize>())
                        > 32 * 1024 * 1024
                {
                    return Err(err(
                        "resource_exhausted",
                        "原上下文观察达到 128 份或 32 MiB 编码预算，需要核对原调用",
                    ));
                }
                let original = Arc::new(ContextObservation {
                    namespace,
                    prepared,
                    bytes,
                });
                queue.push_back(original.clone());
                original
            }
        };
        // Never hold the queue mutex across storage I/O.
        let result = self.store.commit_changes(&original.prepared);
        if result.is_ok() {
            self.forget_context_observation(&original)?;
        }
        result
    }
    fn forget_context_observation(&self, original: &Arc<ContextObservation>) -> Result<()> {
        let mut queue = self
            .unjournaled_context_observations
            .lock()
            .map_err(|_| buffer_error())?;
        if let Some(index) = queue.iter().position(|entry| Arc::ptr_eq(entry, original)) {
            queue.remove(index);
        }
        Ok(())
    }
    pub(crate) fn journal_buffered_context_observations(&self) -> Result<()> {
        let namespace = self.store.namespace();
        let pending = self
            .unjournaled_context_observations
            .lock()
            .map_err(|_| buffer_error())?
            .iter()
            .filter(|entry| entry.namespace == namespace)
            .cloned()
            .collect::<Vec<_>>();
        let started = std::time::Instant::now();
        for (index, original) in pending.into_iter().enumerate() {
            if index > 0 && started.elapsed() >= std::time::Duration::from_millis(25) {
                break;
            }
            match self.store.commit_changes(&original.prepared) {
                Ok(_) => self.forget_context_observation(&original)?,
                Err(error) => {
                    let mut queue = self
                        .unjournaled_context_observations
                        .lock()
                        .map_err(|_| buffer_error())?;
                    if let Some(index) =
                        queue.iter().position(|entry| Arc::ptr_eq(entry, &original))
                    {
                        queue.remove(index);
                        queue.push_back(original);
                    }
                    drop(queue);
                    if error.code != "storage_busy" {
                        return Err(error);
                    }
                }
            }
        }
        Ok(())
    }
}
