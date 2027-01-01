#[cfg(test)]
use crate::default_fixture::*;
#[cfg(all(test, feature = "builtin-engineering"))]
use crate::test_runtime::packaged_agent_id;
#[path = "runtime/background.rs"]
mod background;
#[path = "configuration/configuration_read.rs"]
mod configuration_read;
#[path = "configuration/configuration_views.rs"]
mod configuration_views;
#[path = "records/governance.rs"]
mod governance;
#[cfg(test)]
#[path = "records/history_tests.rs"]
mod history_tests;
#[path = "integrations/integrations.rs"]
mod integrations;
#[path = "configuration/model_providers.rs"]
mod model_providers;
#[path = "configuration/permission_resources.rs"]
mod permission_resources;
#[path = "runtime/ready.rs"]
mod ready;
#[path = "runtime/runtime_reads.rs"]
mod runtime_reads;
#[path = "runtime/runtime_setup.rs"]
mod runtime_setup;
#[path = "configuration/templates.rs"]
mod templates;
#[cfg(all(test, feature = "builtin-engineering"))]
#[path = "runtime/workflow_live.rs"]
mod workflow_live;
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
    claude_auth: claude_auth::ClaudeAuthentication,
    pub(super) configuration: Arc<Engine>,
    reset_publication: Mutex<()>,
    pub(super) domain_project_open: Mutex<()>,
    work_experience_publication: Mutex<()>,
    adapters: ports::ExecutionAdapters,
    opened: Mutex<BTreeMap<String, Arc<Engine>>>,
    loading: Mutex<BTreeMap<String, EngineInitialization>>,
    runtime_setup: session_resources::RuntimePreparation,
    configuration_views: Mutex<configuration_views::ConfigurationViews>,
    catalog_instance: String,
    configuration_sync_epochs: Mutex<BTreeMap<String, (u64, u64)>>,
    event_hubs: Mutex<BTreeMap<String, std::sync::Weak<crate::event_hub::EventHub>>>,
    event_configuration_clocks:
        Mutex<BTreeMap<Option<u64>, std::sync::Weak<crate::event_hub::ConfigurationClock>>>,
    scheduler_next: std::sync::atomic::AtomicUsize,
    directory_next: std::sync::atomic::AtomicUsize,
    runtime_reads: runtime_reads::RuntimeReadCache,
    background: background::Background,
    drain: drain::Drain,
    pub(crate) delegations: crate::domains::delegation::Quiet,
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

#[cfg(test)]
mod adapter_injection_tests;
mod drain;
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
mod source_projects;
#[cfg(test)]
mod tests;
#[cfg(all(test, feature = "builtin-engineering"))]
mod wake_tests;
#[cfg(all(test, feature = "builtin-engineering"))]
pub(super) trait FrozenConfiguredPlanForTests {
    fn frozen_test_plan(&self, feature: &str) -> Option<devdesk_core::ConfiguredWorkflowPlan>;
}
#[cfg(all(test, feature = "builtin-engineering"))]
impl FrozenConfiguredPlanForTests for ProjectState {
    fn frozen_test_plan(&self, feature: &str) -> Option<devdesk_core::ConfiguredWorkflowPlan> {
        self.governance
            .iter()
            .find(|r| {
                r.r#type == "workflow_instance"
                    && r.data["owner_id"] == feature
                    && r.data["parent_execution_id"].is_null()
            })
            .and_then(|r| serde_json::from_value(r.data["plan"].clone()).ok())
    }
}

impl Workspace {
    pub(super) fn session_resources(&self) -> session_resources::SessionResourceAdapter<'_> {
        session_resources::SessionResourceAdapter {
            global: &self.global,
            codex_auth: &self.codex_auth,
            claude_auth: &self.claude_auth,
            preparation: &self.runtime_setup,
        }
    }
}

#[cfg(test)]
impl Workspace {
    pub(super) fn loading_profile(root: &Path) -> devdesk_domain::Result<Arc<Self>> {
        let global = Arc::new(GlobalStore::open(root)?);
        let adapters = crate::test_runtime::adapters();
        let configuration = engine(global.clone(), &adapters, Path::new(&global.root()));
        let mut opened = std::collections::BTreeMap::new();
        let (projects, total) = global.projects(0, 100)?;
        devdesk_domain::require(total <= 100, "性能入口最多打开 100 个项目")?;
        for project in projects {
            let store = Arc::new(SqliteStore::open_project(root, &project.id)?);
            opened.insert(
                project.id,
                engine(store, &adapters, Path::new(&global.root())),
            );
        }
        Ok(Arc::new(Self {
            this: Default::default(),
            global,
            data_parent: root.to_owned(),
            domains: Default::default(),
            configuration,
            reset_publication: Mutex::new(()),
            domain_project_open: Mutex::new(()),
            work_experience_publication: Mutex::new(()),
            codex_auth: devdesk_adapters::codex_auth::CodexAuthentication::new(root)?,
            claude_auth: devdesk_adapters::claude_auth::ClaudeAuthentication::new(root)?,
            adapters,
            opened: Mutex::new(opened),
            loading: Default::default(),
            runtime_setup: Default::default(),
            configuration_views: Default::default(),
            catalog_instance: id(),
            configuration_sync_epochs: Default::default(),
            event_hubs: Default::default(),
            event_configuration_clocks: Default::default(),
            scheduler_next: Default::default(),
            directory_next: Default::default(),
            runtime_reads: Default::default(),
            background: Default::default(),
            drain: Default::default(),
            delegations: Default::default(),
        }))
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
