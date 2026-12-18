#[cfg(test)]
use crate::default_fixture::*;
#[path = "runtime/background.rs"]
mod background;
#[path = "configuration/configuration_read.rs"]
mod configuration_read;
#[path = "records/governance.rs"]
mod governance;
#[path = "integrations/integrations.rs"]
mod integrations;
#[path = "configuration/model_providers.rs"]
mod model_providers;
#[path = "configuration/permission_resources.rs"]
mod permission_resources;
#[path = "runtime/runtime_reads.rs"]
mod runtime_reads;
#[path = "runtime/runtime_setup.rs"]
mod runtime_setup;
#[path = "configuration/templates.rs"]
mod templates;
// Project selection pins every request to one Engine and therefore one database.
use devdesk_adapters::*;
use devdesk_core::*;
use devdesk_domain::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering},
};

type EngineInitialization = Arc<std::sync::OnceLock<Result<Arc<Engine>>>>;
#[derive(Clone, Copy, PartialEq, Eq)]
enum ProjectOpen {
    Create,
    Reopen,
    AdoptCopy,
}
pub struct Workspace {
    this: std::sync::Weak<Workspace>,
    pub global: Arc<GlobalStore>,
    pub(super) data_parent: PathBuf,
    domains: std::sync::OnceLock<Result<Arc<domain_packages::DomainPackages>>>,
    codex_auth: codex_auth::CodexAuthentication,
    pub(super) configuration: Arc<Engine>,
    reset_publication: Mutex<()>,
    pub(super) domain_project_open: Mutex<()>,
    work_experience_publication: Mutex<()>,
    adapters: ports::ExecutionAdapters,
    opened: Mutex<BTreeMap<String, Arc<Engine>>>,
    loading: Mutex<BTreeMap<String, EngineInitialization>>,
    runtime_setup: session_resources::RuntimePreparation,
    configuration_views: Mutex<Vec<(String, Arc<ConfigurationCatalogSnapshot>)>>,
    catalog_instance: String,
    configuration_sync_epochs: Mutex<BTreeMap<String, (u64, u64)>>,
    event_hubs: Mutex<BTreeMap<String, std::sync::Weak<crate::event_hub::EventHub>>>,
    event_configuration_clocks:
        Mutex<BTreeMap<Option<u64>, std::sync::Weak<crate::event_hub::ConfigurationClock>>>,
    scheduler_next: std::sync::atomic::AtomicUsize,
    directory_next: std::sync::atomic::AtomicUsize,
    runtime_reads: runtime_reads::RuntimeReadCache,
    background: background::Background,
}
pub struct RpcOutcome {
    pub value: Value,
    pub commit: Option<Value>,
}
pub(super) fn engine(
    store: Arc<dyn ProjectStore>,
    adapters: &ports::ExecutionAdapters,
    data_root: &Path,
) -> Arc<Engine> {
    let root = PathBuf::from(store.root());
    let artifacts = Arc::new(FileArtifacts::new(root.clone()));
    let tools = Arc::new(
        devdesk_adapters::integrations::NativeTools::for_host(&root, data_root)
            .expect("existing execution root"),
    );
    let mut engine = Engine::new(store, artifacts, adapters.clone())
        .with_context_reader(Arc::new(experience::Reader::new(data_root.to_owned())))
        .with_tool_executor(tools)
        .with_configuration_backend(Arc::new(devdesk_adapters::ConfigurationBackend));
    if engine
        .extension_service::<ports::MaterialInspector>()
        .is_none()
    {
        engine.set_extension_service(Arc::new(ports::MaterialInspector(
            crate::material_processor::process,
        )));
    }
    Arc::new(engine)
}

mod global_discussion;
#[cfg(test)]
mod global_discussion_tests;
mod projects;
#[cfg(test)]
mod pure_l0_host_tests;
mod rpc_commands;
mod rpc_dispatch;
pub(crate) use rpc_dispatch::RequestOrigin;
mod scheduler;
#[cfg(test)]
mod tests;

impl Workspace {
    pub(super) fn session_resources(&self) -> session_resources::SessionResourceAdapter<'_> {
        session_resources::SessionResourceAdapter {
            global: &self.global,
            codex_auth: &self.codex_auth,
            preparation: &self.runtime_setup,
        }
    }
}

#[cfg(all(test, feature = "builtin-engineering"))]
impl Workspace {
    pub(crate) fn install_software_domain(&self) {
        let packages = self.domain_packages().unwrap();
        packages
            .activate_for_test(include_bytes!(
                "../../../../tests/fixtures/domain-packages/software-development-current.zip"
            ))
            .unwrap();
        crate::test_runtime::install_software_domain(&self.configuration);
    }
}
