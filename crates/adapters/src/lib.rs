#[path = "configuration/catalog.rs"]
mod catalog;
#[path = "configuration/catalog_records.rs"]
mod catalog_records;
#[path = "configuration/configuration_backend.rs"]
mod configuration_backend;
#[path = "configuration/configuration_cache.rs"]
mod configuration_cache;
#[path = "configuration/configuration_reset.rs"]
mod configuration_reset;
#[path = "storage/connection_pool.rs"]
mod connection_pool;
pub mod host_tuning;
#[path = "storage/service_cluster.rs"]
pub mod service_cluster;
pub use connection_pool::{with_busy_limit, with_workspace_read_budget};
#[path = "workflow/domain_entity_page.rs"]
mod domain_entity_page;
#[path = "lifecycle/domain_work_purge.rs"]
mod domain_work_purge;
#[path = "workflow/execution_read.rs"]
mod execution_read;
#[path = "experience/experience_directory.rs"]
mod experience_directory;
#[path = "extensions/extension_ledger.rs"]
mod extension_ledger;
#[path = "extensions/extension_state.rs"]
mod extension_state;
#[path = "storage/named_artifacts.rs"]
mod named_artifacts;
#[path = "workflow/operational_reads.rs"]
mod operational_reads;
#[path = "integrations/outbound_http.rs"]
pub mod outbound_http;
#[path = "integrations/peer_link.rs"]
pub mod peer_link;
#[path = "performance/mod.rs"]
pub mod performance;
#[path = "workflow/read_models.rs"]
mod read_models;
#[path = "storage/resource_commits/mod.rs"]
mod resource_commits;
#[path = "storage/resource_read_scope.rs"]
mod resource_read_scope;
#[path = "runtime/runtime_queries.rs"]
mod runtime_queries;
#[path = "workflow/scheduling_read.rs"]
mod scheduling_read;
pub mod schema_report;
#[path = "configuration/standard_reads.rs"]
mod standard_reads;
#[path = "workflow/step_facts.rs"]
mod step_facts;
#[path = "lifecycle/storage_maintenance.rs"]
pub mod storage_maintenance;
#[path = "performance/store_changes.rs"]
mod store_changes;
pub mod telemetry;
#[path = "conversation/tool_calls.rs"]
mod tool_calls;
#[path = "workflow/workflow_details.rs"]
mod workflow_details;
#[path = "workflow/workflow_events.rs"]
mod workflow_events;
#[path = "workflow/workflow_intents.rs"]
mod workflow_intents;
#[path = "workflow/workflow_observations.rs"]
mod workflow_observations;
#[path = "workflow/workflow_projection.rs"]
mod workflow_projection;
#[path = "workflow/workflow_readers.rs"]
mod workflow_readers;
#[path = "workflow/workflow_stop_events.rs"]
mod workflow_stop_events;
pub use configuration_backend::ConfigurationBackend;
#[path = "conversation/context_calls.rs"]
mod context_calls;
#[path = "conversation/conversation_captures.rs"]
mod conversation_captures;
#[path = "conversation/conversation_queries.rs"]
mod conversation_queries;
#[path = "conversation/conversation_reads.rs"]
mod conversation_reads;
#[path = "conversation/conversation_sources.rs"]
mod conversation_sources;
#[path = "configuration/factory_bundle.rs"]
mod factory_bundle;
pub use factory_bundle::{packaged_runtime, packaged_runtime_in};
#[path = "lifecycle/feature_cache.rs"]
mod feature_cache;
#[path = "lifecycle/feature_pack/mod.rs"]
mod feature_pack;
pub use feature_cache::feature_read_scope;
#[cfg(test)]
#[path = "lifecycle/archive_plan_tests.rs"]
mod archive_plan_tests;
#[path = "storage/body_cache.rs"]
mod body_cache;
#[path = "lifecycle/feature_projection.rs"]
mod feature_projection;
#[path = "lifecycle/history_archive.rs"]
mod history_archive;
#[path = "storage/payload_store.rs"]
mod payload_store;
#[path = "lifecycle/project_migration.rs"]
mod project_migration;
#[path = "configuration/project_records.rs"]
mod project_records;
#[path = "lifecycle/project_storage.rs"]
mod project_storage;
#[path = "conversation/session_resources.rs"]
pub mod session_resources;
#[path = "configuration/source_dependencies.rs"]
mod source_dependencies;
#[path = "configuration/source_store.rs"]
mod source_store;
#[path = "configuration/source_views.rs"]
mod source_views;
#[path = "extensions/workspace_read.rs"]
mod workspace_read;
pub use source_views::runtime_digest;
#[path = "runtime/claude_auth.rs"]
pub mod claude_auth;
#[path = "runtime/codex_auth.rs"]
pub mod codex_auth;
#[path = "extensions/core_workspace.rs"]
pub mod core_workspace;
#[path = "security/credentials.rs"]
pub mod credentials;
#[cfg(target_os = "macos")]
#[path = "security/credentials_macos.rs"]
mod credentials_macos;
#[path = "harness/docker.rs"]
pub mod docker;
#[path = "harness/docker_lease.rs"]
mod docker_lease;
#[path = "domain_packages/mod.rs"]
pub mod domain_packages;
#[path = "experience/experience.rs"]
pub mod experience;
#[path = "experience/experience_index.rs"]
mod experience_index;
#[path = "extensions/external_extensions/mod.rs"]
pub mod external_extensions;
#[path = "harness/mod.rs"]
pub mod harness;
#[path = "integrations/integration_oauth.rs"]
pub mod integration_oauth;
#[path = "integrations/integrations.rs"]
pub mod integrations;
#[path = "harness/jsonl.rs"]
mod jsonl;
#[path = "extensions/local_ocr.rs"]
pub mod local_ocr;
#[path = "integrations/model_providers.rs"]
pub mod model_providers;
#[path = "harness/native_command_output.rs"]
mod native_command_output;
#[path = "security/permission_profiles.rs"]
pub mod permission_profiles;
#[path = "security/permissions.rs"]
pub mod permissions;
pub use harness::{
    CodexHarness, DomainSdkMount, DshHarness, RoutingHarness, RuntimeWorkers, register_domain_sdk,
};
#[path = "runtime/process.rs"]
pub mod process;
#[path = "runtime/runtime_images.rs"]
mod runtime_images;
#[path = "runtime/runtime_preparation.rs"]
pub mod runtime_preparation;
#[path = "runtime/runtime_recipe.rs"]
mod runtime_recipe;
#[path = "runtime/runtime_registry.rs"]
mod runtime_registry;
#[path = "runtime/runtime_verification.rs"]
pub mod runtime_verification;
pub use catalog::GlobalStore;
use devdesk_core::*;
use devdesk_domain::*;
pub use runtime_recipe::{compose_execution_recipe, harness_execution_recipe};
pub use runtime_registry::configuration_digest;
const PROJECT_SCHEMA_VERSION: u32 = 67;
/// The first layout that indexes the sources and payloads a record refers to.
const PROJECT_INDEX_VERSION: u32 = 66;
use rusqlite::{
    Connection,
    types::{Value as SqlValue, ValueRef},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    sync::Mutex,
};
fn retryable_read_busy(e: &Error) -> bool {
    e.context.iter().any(|c| {
        c.operation == "sqlite"
            && matches!(c.details["extended"].as_i64(), Some(5 | 261 | 517 | 773))
    })
}
#[track_caller]
fn storage(e: impl std::fmt::Display + std::fmt::Debug) -> Error {
    err("storage", e.to_string()).with_context("adapter storage", json!({"cause":format!("{e:?}")}))
}
fn sqlite_storage(e: rusqlite::Error) -> Error {
    let error = storage(&e);
    if let rusqlite::Error::SqliteFailure(code, _) = e {
        performance::connections::failure(code.extended_code);
        return error.with_context(
            "sqlite",
            json!({"primary":code.extended_code&255,"extended":code.extended_code}),
        );
    }
    error
}
#[path = "storage/dataset.rs"]
mod dataset;
#[path = "storage/file_artifacts.rs"]
mod file_artifacts;
#[path = "storage/image_integrity.rs"]
mod image_integrity;
#[path = "storage/schema_migration/mod.rs"]
pub mod schema_migration;
#[path = "storage/sql_rows.rs"]
mod sql_rows;
#[path = "storage/store_impls/catalog.rs"]
mod sqlite_catalog;
#[path = "storage/store_impls/entity.rs"]
mod sqlite_entity;
#[path = "storage/store_impls/resource.rs"]
mod sqlite_resource;
#[path = "storage/store_impls/runtime.rs"]
mod sqlite_runtime;
#[path = "storage/sqlite_store.rs"]
mod sqlite_store;
#[path = "storage/store_impls/workflow.rs"]
mod sqlite_workflow;

use dataset::*;
pub use dataset::{core_data_root, reject_symlink};
use file_artifacts::{ARTIFACT_DIRECTORIES, artifact_directory};
pub use file_artifacts::{FileArtifacts, identify_material, project_storage_idle};
use sql_rows::*;
pub use sqlite_store::SqliteStore;
/// Domain-neutral core execution adapters (Harness + Integration ToolExecutor).
/// Pure L0 Host builds can use `core_adapters(root)` without linking engineering adapters.
#[derive(Clone)]
pub struct CoreExecutionAdapters {
    pub harness: std::sync::Arc<dyn ports::Harness>,
    pub tool_executor: std::sync::Arc<dyn ports::ToolExecutor>,
}

/// Constructs domain-neutral core execution adapters for `root` without external I/O.
pub fn core_adapters(root: &Path) -> Result<CoreExecutionAdapters> {
    fs::create_dir_all(root).map_err(storage)?;
    Ok(CoreExecutionAdapters {
        harness: std::sync::Arc::new(RoutingHarness::new(root)?),
        tool_executor: std::sync::Arc::new(integrations::NativeTools::new(root)?),
    })
}

/// Pure L0 Host execution adapters without built-in engineering extensions.
/// Registers all built-in domain-agnostic core L1 extensions (`core.workspace/1`,
/// `ocr.local/1` and `ocr.lighton/1`).
pub fn register_core_extensions() {
    core_workspace::register();
    for (reference, error) in local_ocr::register() {
        eprintln!("本地 OCR 扩展 {reference} 未启用：{}", error.message);
    }
}

pub fn noop_execution_adapters(root: &Path) -> Result<ports::ExecutionAdapters> {
    register_core_extensions();
    fs::create_dir_all(root).map_err(storage)?;
    Ok(ports::ExecutionAdapters::new(std::sync::Arc::new(
        RoutingHarness::new(root)?,
    )))
}

/// Test fixture composition for callers constructing a state without a Store.
#[cfg(any(test, feature = "test-fixtures"))]
pub fn seed_factory_configuration(state: &mut ProjectState) {
    factory_bundle::initialize().expect("validated packaged factory resources");
    devdesk_core::seed_configuration(state);
}
