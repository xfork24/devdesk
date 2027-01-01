//! Installed domain bundles and the active generation, scoped to one dataset.
use super::*;
use devdesk_core::{DomainOutputBinding, DomainRelation, DomainWorkflowBinding};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::{Cursor, Read},
    sync::{Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError},
};
use uuid::Uuid;

pub mod sandbox;
mod shared_files;
pub mod signature;
mod storage;
pub mod wasm_worker;
pub mod worker;
pub(crate) use storage::{
    externally_stored_projects, migration_project_roots, project_domain_id, project_storage_root,
};
pub use worker::limits as worker_limits;

pub const DOMAIN_STORAGE_UNAVAILABLE: &str = "domain_storage_unavailable";

mod builtin;
mod extension;
mod invocation;
pub use invocation::{ServiceBundle, required_extensions};
mod lifecycle;
mod manifest;
mod package;
mod project_scope;
mod registry;
pub(crate) use registry::registered_archive;
mod overview;
mod release_gate;
mod release_trust;
mod service_upgrade;

use lifecycle::next_epoch;
pub(crate) use manifest::experience_domains;
use manifest::*;
pub use manifest::{SandboxBinding, WorkflowPackage, is_digest, manifest_part_issues, safe_path};
#[cfg(any(test, feature = "test-fixtures"))]
pub use package::package_catalog_sources;
use package::*;
pub use project_scope::{CheckedEntity, is_domain_record};
pub struct DomainConfigurationSources {
    pub namespace: String,
    pub records: Arc<[ConfigurationRecord]>,
    pub automation: Arc<BTreeSet<Id>>,
    pub defaults: Value,
}

/// The installed package that publishes a delegation entry, with the entity type and the
/// workflow family its default entry workflow is bound to. Everything is derived from the
/// package's own services and defaults, so no consumer has to name the provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelegationProvider {
    pub domain_id: String,
    pub type_ref: String,
    /// The default workflow reference without its revision, for example `domain.workflow-x`.
    pub workflow_family: String,
    pub default_workflow_ref: String,
}

#[derive(Clone)]
pub struct DomainTemplateCatalog {
    pub id: String,
    pub version: String,
    pub digest: String,
    pub namespace: String,
    pub records: Arc<[ConfigurationRecord]>,
    pub execution_sources: Arc<[ConfigurationRecord]>,
    pub defaults: Value,
}

#[derive(Clone)]
struct EnabledDomain {
    epoch: u64,
    package: Arc<Package>,
}

struct DomainSlot {
    id: String,
    state: RwLock<Option<EnabledDomain>>,
}

impl DomainSlot {
    fn new(id: String, enabled: Option<EnabledDomain>) -> Self {
        Self {
            id,
            state: RwLock::new(enabled),
        }
    }
}

struct ClockState {
    epoch: u64,
    primary_domain: Option<String>,
}

#[derive(PartialEq, Eq)]
pub struct ProjectVisibility {
    pub active_digest: Option<Id>,
    pub(super) projects: BTreeSet<Id>,
    pub(super) unidentified_projects: BTreeSet<Id>,
}

impl ProjectVisibility {
    pub fn includes(&self, project: &str) -> bool {
        self.projects.contains(project) == self.active_digest.is_some()
    }

    pub fn retain_open_domain_projects(&mut self, mut is_open: impl FnMut(&str) -> bool) {
        if self.active_digest.is_some() {
            self.projects.retain(|id| is_open(id));
        }
    }
}

/// Manages multiple concurrently enabled domain packages with per-domain read/write
/// isolation. Lifecycle transitions on one domain only lock that domain's slot and
/// never block invocations or invalidate epochs of other concurrently enabled domains.
///
/// Lock ordering (strict, deadlock-free):
/// `slots` (short lookup only) -> `slot.state` -> `clock` -> `db`.
pub struct DomainPackages {
    pub(crate) root: PathBuf,
    data_parent: PathBuf,
    release_trust: release_trust::ReleaseTrust,
    pub(crate) db: Mutex<Connection>,
    clock: RwLock<ClockState>,
    slots: RwLock<BTreeMap<String, Arc<DomainSlot>>>,
    /// The archives this Host was started with, see `builtin`.
    builtin: RwLock<Vec<builtin::Supplied>>,
    /// Packages that open requests were accepted with and that are enabled no more, newest
    /// first. See `earlier_package`.
    earlier: Mutex<VecDeque<Arc<Package>>>,
}

/// A package holds some megabytes. More revisions than this in use at once are unpacked again.
const EARLIER_PACKAGES: usize = 8;

#[cfg(test)]
mod tests;
