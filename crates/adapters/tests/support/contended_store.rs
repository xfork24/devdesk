//! A store in which another change wins once, just before a command that has already sealed
//! its files is admitted.
use super::*;
use devdesk_core::concurrency::{CommitOutcome, PreparedChangeSet};
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct Contended {
    inner: Arc<dyn ProjectStore>,
    command: &'static str,
    armed: AtomicBool,
}
impl Contended {
    /// Refuses the first admission of a command whose id starts with `command`.
    pub(crate) fn install(e: &mut Engine, command: &'static str) -> Arc<Self> {
        let store = Arc::new(Self {
            inner: e.store.clone(),
            command,
            armed: AtomicBool::new(true),
        });
        e.store = store.clone();
        store
    }
    pub(crate) fn met(&self) -> bool {
        !self.armed.load(Ordering::SeqCst)
    }
}
delegate_aux_store_ports!(Contended);
impl ResourceCommitStore for Contended {
    fn root(&self) -> String {
        self.inner.root()
    }
    fn snapshot(&self) -> Result<ProjectState> {
        self.inner.snapshot()
    }
    delegated_resource_commit_store!();
    fn submit_changes(&self, changes: &PreparedChangeSet) -> Result<CommitOutcome> {
        if changes.command_id.starts_with(self.command)
            && changes
                .changes
                .iter()
                .any(|change| change.resource.kind == "artifact")
            && self.armed.swap(false, Ordering::SeqCst)
        {
            return Err(err("revision_conflict", "changed at the same time"));
        }
        self.inner.submit_changes(changes)
    }
}
