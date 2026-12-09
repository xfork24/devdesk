#[cfg(test)]
use crate::default_fixture::*;
#[path = "background.rs"]
mod background;
#[path = "configuration_read.rs"]
mod configuration_read;
#[path = "governance.rs"]
mod governance;
#[cfg(test)]
#[path = "history_tests.rs"]
mod history_tests;
#[path = "integrations.rs"]
mod integrations;
#[path = "model_providers.rs"]
mod model_providers;
#[path = "permission_resources.rs"]
mod permission_resources;
#[path = "runtime_reads.rs"]
mod runtime_reads;
#[path = "runtime_setup.rs"]
mod runtime_setup;
#[path = "templates.rs"]
mod templates;
#[cfg(all(test, feature = "builtin-engineering"))]
#[path = "workflow_live.rs"]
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
    pub global: Arc<GlobalStore>,
    pub(super) data_parent: PathBuf,
    domains: std::sync::OnceLock<Result<Arc<domain_packages::DomainPackages>>>,
    codex_auth: codex_auth::CodexAuthentication,
    pub(super) configuration: Arc<Engine>,
    reset_publication: Mutex<()>,
    pub(super) domain_project_open: Mutex<()>,
    work_experience_publication: Mutex<()>,
    /// The (domain epoch, template generation) whose sources the global catalog has
    /// adopted; see `adopt_domain_sources_globally`.
    domain_sources_adopted: Mutex<Option<(u64, u64)>>,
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
    Arc::new(
        Engine::new(store, artifacts, adapters.clone())
            .with_context_reader(Arc::new(experience::Reader::new(data_root.to_owned())))
            .with_tool_executor(tools)
            .with_configuration_backend(Arc::new(devdesk_adapters::ConfigurationBackend)),
    )
}
impl Workspace {
    pub(super) fn domain_packages(&self) -> Result<&Arc<domain_packages::DomainPackages>> {
        self.domains
            .get_or_init(|| {
                let packages = domain_packages::DomainPackages::open(
                    Path::new(&self.global.root()),
                    &self.data_parent,
                )?;
                packages.forget_missing_removed_roots(&self.global)?;
                Ok(Arc::new(packages))
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    pub(super) fn project_visibility(
        &self,
        domain_epoch: Option<u64>,
    ) -> Result<Option<domain_packages::ProjectVisibility>> {
        self.domains
            .get()
            .map(|packages| {
                let mut visibility = packages
                    .as_ref()
                    .map_err(Clone::clone)?
                    .project_visibility(domain_epoch)?;
                if domain_epoch.is_some() {
                    let opened = self.opened.lock().unwrap();
                    visibility.retain_open_domain_projects(|id| opened.contains_key(id));
                }
                Ok(visibility)
            })
            .transpose()
    }

    pub(super) fn with_public_project<T>(
        &self,
        project: Option<&str>,
        epoch: Option<u64>,
        action: impl FnOnce(Option<u64>) -> Result<T>,
    ) -> Result<T> {
        if let Some(project) = project {
            self.require_listed_project(project)?;
            if project != GLOBAL_DISCUSSION_NAMESPACE && self.global.project(project)?.is_none() {
                return Err(err("not_found", "项目不存在或尚未创建完成"));
            }
        }
        if let (Some(project), Some(packages)) = (project, self.domains.get()) {
            return packages
                .as_ref()
                .map_err(Clone::clone)?
                .with_public_project(project, epoch, action);
        }
        if let Some(epoch) = epoch {
            self.domain_packages()?.check_epoch(epoch)?;
        }
        action(epoch)
    }

    fn global_catalog_mutation(method: &str) -> bool {
        if method.starts_with("query.")
            || matches!(
                method,
                "configuration.templates.reset"
                    | "workflow.inspect"
                    | "workflow.execution.inspect"
                    | "workflow.outputs.read"
                    | "workflow.events.read"
            )
            || matches!(
                method.rsplit('.').next(),
                Some(
                    "preflight"
                        | "export"
                        | "browse"
                        | "read"
                        | "list"
                        | "status"
                        | "check"
                        | "validate"
                        | "diff"
                        | "inspect"
                )
            )
        {
            return false;
        }
        matches!(
            method.split('.').next(),
            Some(
                "configuration"
                    | "role"
                    | "capability"
                    | "agent"
                    | "model"
                    | "model_provider"
                    | "model_catalog"
                    | "harness"
                    | "sandbox"
                    | "tool"
                    | "skill"
                    | "spec"
                    | "standard"
                    | "workflow"
                    | "delivery_type"
                    | "integration"
                    | "permission"
            )
        )
    }

    /// A command at global scope resolves the active package's sources the way a project
    /// does: they are adopted into the global catalog as immutable revisions. Once per
    /// domain epoch and template generation is enough. A reset of the templates drops the
    /// copies and the next command adopts them again; the directory view hides the copies
    /// while no domain provides them.
    fn adopt_domain_sources_globally(&self, epoch: u64) -> Result<()> {
        let Some(packages) = self.domains.get() else {
            return Ok(());
        };
        let packages = packages.as_ref().map_err(Clone::clone)?;
        if packages.active_epoch()? != Some(epoch) {
            return Ok(());
        }
        let generation = template_catalog_generation(&self.global.configuration_snapshot()?.state);
        let mut adopted = self.domain_sources_adopted.lock().unwrap();
        if adopted.is_some_and(|key| key == (epoch, generation)) {
            return Ok(());
        }
        let sources = packages.active_sources()?;
        if !sources.is_empty() {
            self.configuration.adopt_domain_sources(&sources)?;
        }
        *adopted = Some((epoch, generation));
        Ok(())
    }

    pub(super) fn require_listed_project(&self, project: &str) -> Result<()> {
        if self.global.project_removed(project)? {
            return Err(err("not_found", "连接项目已移除，请重新打开项目"));
        }
        Ok(())
    }

    pub(super) fn dispatch_public_rpc(
        &self,
        method: &str,
        mut params: Value,
    ) -> Result<RpcOutcome> {
        let epoch = params
            .as_object_mut()
            .and_then(|fields| fields.remove("domain_epoch"))
            .map(|raw| {
                raw.as_u64()
                    .ok_or_else(|| err("invalid_params", "领域代次无效"))
            })
            .transpose()?;
        let project = params["project_id"]
            .as_str()
            .or_else(|| params["payload"]["project_id"].as_str())
            .map(str::to_owned);
        let defaults = if method == "query.configuration_defaults"
            && let Some(epoch) = epoch
        {
            self.domain_packages()?.defaults_at(epoch)?
        } else {
            None
        };
        let mut reply = if let (None, Some(epoch)) = (project.as_deref(), epoch) {
            let packages = self.domain_packages()?;
            packages.check_epoch(epoch)?;
            if Self::global_catalog_mutation(method) {
                self.adopt_domain_sources_globally(epoch)?;
            }
            let reply = self.dispatch_display_read(method, params, Some(epoch))?;
            packages.check_epoch(epoch)?;
            reply
        } else {
            self.with_public_project(project.as_deref(), epoch, |epoch| {
                self.dispatch_display_read(method, params, epoch)
            })?
        };
        if let Some(defaults) = defaults.as_ref().and_then(Value::as_object)
            && let Some(selection) = reply.value.as_object_mut()
        {
            selection.extend(defaults.clone());
        }
        Ok(reply)
    }

    fn open_conversation(&self, e: &Engine, command: Command) -> Result<Value> {
        e.open_prepared_session(&self.session_resources(), command)
    }

    pub fn open(base: &Path) -> Result<Arc<Self>> {
        let core = core_data_root(base)?;
        #[cfg(feature = "builtin-engineering")]
        let adapters = devdesk_engineering_adapters::execution_adapters(&core)?;
        #[cfg(not(feature = "builtin-engineering"))]
        let adapters = devdesk_adapters::noop_execution_adapters(&core)?;
        Self::open_core(
            &core,
            core.parent().expect("Core has a data parent"),
            adapters,
        )
    }

    #[cfg(test)]
    pub fn open_with_adapters(
        root: &Path,
        adapters: ports::ExecutionAdapters,
    ) -> Result<Arc<Self>> {
        Self::open_core(root, root, adapters)
    }

    fn open_core(
        root: &Path,
        data_parent: &Path,
        adapters: ports::ExecutionAdapters,
    ) -> Result<Arc<Self>> {
        let global = Arc::new(GlobalStore::open(root)?);
        let configuration = engine(global.clone(), &adapters, Path::new(&global.root()));
        configuration.bootstrap()?;
        configuration.recover_tool_receipts()?;
        let catalog = global.configuration_snapshot()?;
        // Built-in preset revisions may reference tools from the new bundle. Load
        // them once the dataset has adopted that bundle's complete catalog.
        if template_catalog_generation(&catalog.state) == TEMPLATE_INITIAL_GENERATION
            && let Some(template) = template_catalog_state(&catalog.state)
            && template.data["bundle_hash"] == template_bundle_info()?["bundle_hash"]
        {
            let source = global.permission_preset_source()?;
            if source.is_builtin {
                global.initialize_permission_presets(&Command {
                    command_id: id(),
                    target: None,
                    expected_revision: Some(source.revision),
                    payload: json!({}),
                })?;
            }
        }
        configuration.initialize_permission_bindings(|state| {
            template_permission_defaults(state, &permission_profiles::permission_contract)?;
            permission_profiles::refresh_active_bindings(state, &Scope::global())
        })?;
        #[cfg(feature = "builtin-engineering")]
        devdesk_engineering_adapters::register();
        let workspace = Arc::new(Self {
            data_parent: data_parent.to_owned(),
            codex_auth: codex_auth::CodexAuthentication::new(root)?,
            global,
            domains: Default::default(),
            configuration,
            reset_publication: Mutex::new(()),
            domain_project_open: Mutex::new(()),
            work_experience_publication: Mutex::new(()),
            domain_sources_adopted: Mutex::new(None),
            adapters,
            opened: Mutex::new(BTreeMap::new()),
            loading: Default::default(),
            runtime_setup: session_resources::RuntimePreparation::default(),
            configuration_views: Default::default(),
            catalog_instance: id(),
            configuration_sync_epochs: Default::default(),
            event_hubs: Default::default(),
            event_configuration_clocks: Default::default(),
            scheduler_next: Default::default(),
            directory_next: Default::default(),
            runtime_reads: Default::default(),
            background: Default::default(),
        });
        if domain_packages::DomainPackages::registry_exists(Path::new(&workspace.global.root())) {
            workspace.domain_packages()?;
        }
        workspace
            .global
            .subscribe_changes(workspace.background.wake.listener());
        workspace
            .adapters
            .harness
            .subscribe_wakeup(workspace.background.wake.listener());
        let reset = devdesk_core::template_reset_jobs::TemplateResetJob::read(
            workspace.global.as_ref(),
            None,
        )?
        .filter(|job| job.completed_at.is_none());
        let recover_target = |target: &str, status: Result<()>| -> Result<()> {
            match status {
                Ok(_) => Ok(()),
                Err(error) => {
                    if let Some(job) = reset.as_ref().filter(|job| {
                        job.targets
                            .iter()
                            .any(|entry| entry.id == target && entry.applied_at.is_none())
                    }) {
                        job.record_target(workspace.global.as_ref(), target, Some(&error.code))
                    } else if error.code == domain_packages::DOMAIN_STORAGE_UNAVAILABLE {
                        Ok(())
                    } else {
                        Err(error)
                    }
                }
            }
        };
        let mut offset = 0;
        loop {
            let (projects, total) = workspace.global.projects(offset, 100)?;
            for project in projects {
                recover_target(
                    &project.id,
                    workspace.reopen_registered_project(&project.id),
                )?;
            }
            offset += 100;
            if offset >= total {
                break;
            }
        }
        if let Some(Ok(packages)) = workspace.domains.get() {
            workspace.discover_domain_projects(packages.epoch())?;
        }
        if SqliteStore::global_discussion_path(Path::new(&workspace.global.root()))?
            .join("project.sqlite3")
            .is_file()
        {
            recover_target(
                GLOBAL_DISCUSSION_NAMESPACE,
                workspace.initialize_global_discussion().map(|_| ()),
            )?;
        }
        if let Some(job) = &reset
            && let Err(error) = workspace.finish_template_reset_job(job)
        {
            eprintln!(
                "{}",
                json!({"type":"template_reset_recovery","generation":job.generation,"error_code":error.code,"message":error.message,"context":error.context})
            );
        }
        Ok(workspace)
    }
    pub fn project_engine(&self, project_id: Option<&str>) -> Result<Arc<Engine>> {
        let project_id =
            project_id.ok_or_else(|| err("project_required", "请求需要明确的 project_id"))?;
        require(
            project_id != GLOBAL_DISCUSSION_NAMESPACE,
            "全局讨论需要明确的讨论作用域",
        )?;
        if self.global.project(project_id)?.is_none() {
            return Err(err("not_found", "项目不存在或尚未创建完成"));
        }
        self.opened
            .lock()
            .map_err(|e| err("storage", e.to_string()))?
            .get(project_id)
            .cloned()
            .ok_or_else(|| err("not_found", "项目尚未打开"))
    }
    fn sync_configuration(&self, e: &Engine) -> Result<()> {
        let basis = (self.global.catalog_revision()?, e.store.catalog_revision()?);
        let key = e.store.root();
        if self
            .configuration_sync_epochs
            .lock()
            .map_err(|error| err("storage", error.to_string()))?
            .get(&key)
            == Some(&basis)
        {
            return Ok(());
        }
        let project_id = e.store.project_id();
        if project_id.as_deref() == Some(GLOBAL_DISCUSSION_NAMESPACE) {
            e.sync_shared_configuration_with_filter(self.global.as_ref(), None, |_| true)?;
        } else if let (Some(project), Some(packages)) = (project_id.as_deref(), self.domains.get())
        {
            let (package_ids, namespace, allowed_tools) = packages
                .as_ref()
                .map_err(Clone::clone)?
                .project_allowed_domain_sources(project)?;
            e.sync_shared_configuration_with_filter(
                self.global.as_ref(),
                namespace.as_deref(),
                |record| {
                    let identity = match record.r#type.as_str() {
                        "template_catalog_member" => record
                            .definition_id
                            .rsplit_once(':')
                            .map_or(record.definition_id.as_str(), |(base, _)| base),
                        _ => record.definition_id.as_str(),
                    };
                    if domain_packages::is_domain_record(record, &package_ids) {
                        namespace
                            .as_deref()
                            .is_some_and(|prefix| identity.starts_with(prefix))
                            || allowed_tools.contains(identity)
                    } else {
                        devdesk_core::package_role_identity(record).is_none_or(|role| {
                            namespace
                                .as_deref()
                                .is_some_and(|prefix| role.starts_with(prefix))
                        })
                    }
                },
            )?;
        } else {
            e.sync_shared_configuration(self.global.as_ref(), None)?;
        }
        // Cache only the clocks captured before publication. A concurrent new
        // source must cause another sync, never be labelled already copied.
        self.configuration_sync_epochs
            .lock()
            .map_err(|error| err("storage", error.to_string()))?
            .insert(key, basis);
        Ok(())
    }
    fn publish_new_project(&self, engine: &Engine) -> Result<()> {
        let _publication = self
            .reset_publication
            .lock()
            .map_err(|e| err("storage", e.to_string()))?;
        self.sync_configuration(engine)?;
        self.global
            .publish_project(&engine.store.project_metadata()?)
    }

    fn reconcile_project_summary(&self, engine: &Engine, project: &Project) -> Result<()> {
        if self.global.project(&project.id)?.is_none() {
            return self.publish_new_project(engine);
        }
        self.global.publish_project(project)
    }

    fn create_project_metadata(&self, engine: &Engine, command: &Command) -> Result<Value> {
        self.sync_configuration(engine)?;
        let settings = devdesk_core::settings::read(self.global.as_ref())?;
        devdesk_core::project_creation::create_with_concurrency(
            engine.store.as_ref(),
            command,
            &InvocationContext::human(engine.store.project_id()),
            settings.default_project_concurrency,
        )
        .map(|receipt| receipt.result)
    }

    pub(super) fn create_project(
        &self,
        command: Command,
        prepare: impl FnOnce(&str) -> Result<()>,
    ) -> Result<Value> {
        let id = self
            .global
            .reserve_project(&command, &InvocationContext::human(None))?;
        prepare(&id)?;
        let engine = self.load_project(&id, true)?;
        let result = self.create_project_metadata(&engine, &command)?;
        self.publish_new_project(&engine)?;
        Ok(result)
    }

    pub(super) fn domain_project_package_change_blocked(&self, project: &str) -> Result<bool> {
        let activity = self.domain_project_activity(project, "domain_project_busy")?;
        // Removing a project hides its reconciliation controls. Its idle
        // connection review can wait until reopening.
        Ok(activity["package_change_blocked"] == true
            || (activity["connection_review"] == true && !self.global.project_removed(project)?))
    }

    /// Whether removing the project would hide work in flight: a running root workflow, or
    /// a repository operation that is runnable or waits for reconciliation. An idle connection
    /// review can wait until the project is opened again.
    pub(super) fn domain_project_removal_blocked(&self, project: &str) -> Result<bool> {
        Ok(
            self.domain_project_activity(project, "domain_project_busy")?["active_when_removed"]
                == true,
        )
    }

    pub(super) fn domain_project_has_running_workflow(&self, project: &str) -> Result<bool> {
        Ok(
            self.domain_project_activity(project, "domain_project_running_workflow")?["active"]
                == true,
        )
    }

    fn domain_project_activity(&self, project: &str, kind: &str) -> Result<Value> {
        if self.global.project(project)?.is_none()
            || self.global.removed_project_missing(project)?
        {
            return Ok(Value::Null);
        }
        let engine = match self.project_engine(Some(project)) {
            Err(error) if error.code == "not_found" => return Ok(Value::Null),
            result => result?,
        };
        let key = devdesk_core::concurrency::ResourceKey::new(kind, project);
        Ok(engine
            .store
            .read_resources(&[key])?
            .into_iter()
            .next()
            .and_then(|row| row.value)
            .unwrap_or_default())
    }

    fn load_project(&self, id: &str, creating: bool) -> Result<Arc<Engine>> {
        let mode = if creating {
            ProjectOpen::Create
        } else {
            ProjectOpen::Reopen
        };
        self.load_project_with_mode(id, mode)
    }

    fn reopen_registered_project(&self, id: &str) -> Result<()> {
        if self.global.project(id)?.is_some() && !self.global.removed_project_missing(id)? {
            match self.load_project(id, false) {
                // A different Host can own this project while this Host uses the directory.
                Err(error) if error.code == "dataset_locked" => {}
                result => {
                    result?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn prefetch_feature_cache(&self, engine: &Arc<Engine>, feature: &str) {
        let Some(project) = engine.store.project_id() else {
            return;
        };
        if uuid::Uuid::parse_str(feature).is_err() {
            return;
        }
        let engine = engine.clone();
        let feature = feature.to_owned();
        let _ = self.background.spawn(
            format!("{project}:feature-cache:{feature}"),
            project,
            None,
            move || engine.store.archived_work_cache(&feature, true).map(|_| ()),
        );
    }

    pub(super) fn reopen_available_domain_projects(&self, projects: Vec<Id>) -> Result<()> {
        for project in projects {
            match self.reopen_registered_project(&project) {
                Err(error) if error.code == domain_packages::DOMAIN_STORAGE_UNAVAILABLE => {}
                result => result?,
            }
        }
        Ok(())
    }

    pub(super) fn discover_domain_projects(&self, epoch: u64) -> Result<()> {
        let packages = self.domain_packages()?;
        packages.with_configured_storage(epoch, |digest, root| {
            let _open = self
                .domain_project_open
                .lock()
                .map_err(|e| err("storage", e.to_string()))?;
            for id in self.global.unregistered_projects(root)? {
                let load = || {
                    if self.global.project_removed(&id)? {
                        return Ok(());
                    }
                    if let Some(project) = GlobalStore::copied_project(root, &id)? {
                        packages.bind_copied_project(&id, digest, root)?;
                        self.load_copied_project(&project)?;
                    }
                    Ok::<(), Error>(())
                };
                if let Err(error) = load() {
                    eprintln!(
                        "{}",
                        json!({"type":"domain_project_discovery_skipped", "project_id":id,
                        "code":error.code, "message":error.message})
                    );
                }
            }
            Ok(())
        })
    }

    fn load_project_with_mode(&self, id: &str, mode: ProjectOpen) -> Result<Arc<Engine>> {
        if mode == ProjectOpen::Reopen {
            require(self.global.project(id)?.is_some(), "项目不存在")?;
        }
        let _span = performance::Span::new("project.open");
        let root = PathBuf::from(self.global.root());
        if mode != ProjectOpen::Create {
            require(
                SqliteStore::project_path(&root, id)?
                    .join("project.sqlite3")
                    .is_file(),
                "项目数据库缺失，不能自动重建",
            )?;
        }
        if let Some(e) = self.opened.lock().unwrap().get(id).cloned() {
            return Ok(e);
        }
        let cell = self
            .loading
            .lock()
            .map_err(|e| err("storage", e.to_string()))?
            .entry(id.into())
            .or_default()
            .clone();
        let result = cell
            .get_or_init(|| self.initialize_project(id, mode))
            .clone();
        if result.is_err() {
            let mut loading = self
                .loading
                .lock()
                .map_err(|e| err("storage", e.to_string()))?;
            if loading
                .get(id)
                .is_some_and(|current| Arc::ptr_eq(current, &cell))
            {
                loading.remove(id);
            }
        }
        result
    }
    pub(super) fn load_copied_project(&self, project: &devdesk_domain::Project) -> Result<Value> {
        self.global.reserve_copied_project(project)?;
        let engine = self.load_project_with_mode(&project.id, ProjectOpen::AdoptCopy)?;
        Ok(json!(engine.store.project_metadata()?))
    }

    pub(super) fn open_registered_domain_project(&self, id: &str) -> Result<Arc<Engine>> {
        // The caller already holds a domain lease. Load the recovered project
        // without trying to read the lease again to evaluate pending workflows.
        self.load_project_with_mode(id, ProjectOpen::AdoptCopy)
    }

    fn initialize_project(&self, id: &str, mode: ProjectOpen) -> Result<Arc<Engine>> {
        let root = PathBuf::from(self.global.root());
        let store = SqliteStore::open_project(&root, id)?;
        if let Err(error) = store.finish_domain_work_purges(&|plan| self.purge_local_work(id, plan))
        {
            eprintln!("DevDesk work cleanup remains pending: {}", error.message);
        }
        store.maintain_runtime_storage(&root);
        let e = engine(Arc::new(store), &self.adapters, &root);
        let mut e = Arc::try_unwrap(e)
            .map_err(|_| err("storage", "装配项目服务失败"))?
            .with_manager_services(ManagerServices {
                shared: self.configuration.clone(),
                inventory: self.global.clone(),
            });
        if let Some(packages) = self.domains.get() {
            e.domain_reader = Some(Arc::new(crate::domains::ProjectReader {
                packages: packages.as_ref().map_err(Clone::clone)?.clone(),
                store: e.store.clone(),
            }));
        }
        let e = Arc::new(e);
        e.store.subscribe_changes(self.background.wake.listener());
        if mode != ProjectOpen::Create {
            require(
                e.store.project_metadata()?.id == id,
                "项目数据库未包含对应的有效 Project",
            )?;
        }
        if let Some(packages) = self.domains.get() {
            crate::domains::adopt_extension_tools(packages.as_ref().map_err(Clone::clone)?, &e)?;
        }
        self.configuration.recover_configuration_transfers(&e)?;
        self.sync_configuration(&e)?;
        e.bootstrap()?;
        e.initialize_permission_bindings(|state| {
            permission_profiles::refresh_active_bindings(state, &Scope::project(id))
        })?;
        e.recover_tool_receipts()?;
        if mode == ProjectOpen::Reopen && e.store.project_metadata()?.execution_mode == "live" {
            let allowed = self.domains.get().map_or(Ok(true), |packages| {
                packages.as_ref().map_err(Clone::clone)?.permits_project(id)
            })?;
            if allowed {
                // Re-evaluate native facts once on reopen before the idle-project filter.
                e.evaluate_workflows()?;
            }
        }
        // Repair a stale directory summary after a crash between the two independent commits.
        match e.store.project_metadata() {
            Ok(_) if mode == ProjectOpen::Create => self.publish_new_project(&e)?,
            Ok(project) => self.global.publish_project(&project)?,
            Err(error) if mode == ProjectOpen::Create && error.code == "not_found" => {}
            Err(error) => return Err(error),
        }
        self.opened.lock().unwrap().insert(id.into(), e.clone());
        Ok(e)
    }

    pub(super) fn purge_local_work(&self, project: &str, plan: &Value) -> Result<()> {
        {
            let _publication = self
                .work_experience_publication
                .lock()
                .map_err(|error| err("storage", error.to_string()))?;
            self.global
                .purge_work_experience(project, &plan["experiences"])?;
        }
        let host_root = PathBuf::from(self.global.root());
        let ctx = self
            .configuration
            .extension_context_with_host_root(Some(project), &host_root);
        devdesk_core::on_extension_entity_purge(&ctx, plan)
    }
    #[cfg(all(test, feature = "builtin-engineering"))]
    pub(super) fn performance_discussion_fixture(&self) -> Result<Arc<Engine>> {
        self.initialize_global_discussion()
    }
    fn initialize_global_discussion(&self) -> Result<Arc<Engine>> {
        let cell = self
            .loading
            .lock()
            .map_err(|e| err("storage", e.to_string()))?
            .entry(GLOBAL_DISCUSSION_NAMESPACE.into())
            .or_default()
            .clone();
        let result = cell
            .get_or_init(|| {
                let _publication = self
                    .reset_publication
                    .lock()
                    .map_err(|e| err("storage", e.to_string()))?;
                let data = PathBuf::from(self.global.root());
                let root = SqliteStore::global_discussion_path(&data)?;
                let store = SqliteStore::open(&root)?;
                store.maintain_runtime_storage(&data);
                let e = engine(Arc::new(store), &self.adapters, &data);
                e.store.subscribe_changes(self.background.wake.listener());
                self.sync_configuration(&e)?;
                e.bootstrap()?;
                self.opened
                    .lock()
                    .map_err(|e| err("storage", e.to_string()))?
                    .insert(GLOBAL_DISCUSSION_NAMESPACE.into(), e.clone());
                Ok(e)
            })
            .clone();
        if result.is_err() {
            let mut loading = self
                .loading
                .lock()
                .map_err(|e| err("storage", e.to_string()))?;
            if loading
                .get(GLOBAL_DISCUSSION_NAMESPACE)
                .is_some_and(|current| Arc::ptr_eq(current, &cell))
            {
                loading.remove(GLOBAL_DISCUSSION_NAMESPACE);
            }
        }
        result
    }
    fn global_conversation_dispatch(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
    ) -> Result<Value> {
        require(params["project_id"].is_null(), "全局讨论不能同时指定项目")?;
        let existing = {
            self.opened
                .lock()
                .unwrap()
                .get(GLOBAL_DISCUSSION_NAMESPACE)
                .cloned()
        };
        let read =
            method.starts_with("query.") || matches!(method, "session.list" | "session.read");
        if read && existing.is_none() {
            return if matches!(method, "query.sessions" | "session.list") {
                Ok(json!({"sessions":[],"total":0}))
            } else {
                Err(err("not_found", "全局讨论尚未建立"))
            };
        }
        let e = if let Some(e) = existing {
            e
        } else {
            self.initialize_global_discussion()?
        };
        if !read {
            self.sync_configuration(&e)?;
        }
        if (method == "session.open" || method == "experience.restore")
            && let Some(instance) = params["payload"]["agent_instance_id"].as_str()
        {
            let sources = experience::discussion_catalog(
                Path::new(&self.global.root()),
                self.project_visibility(domain_epoch)?.as_ref(),
            )?;
            e.import_discussion_agent(&sources, instance)?;
        }
        if method == "experience.restore" {
            return self.restore_experience(&params, &e, domain_epoch);
        }
        if method == "session.open" {
            require(params["target"] == "global", "全局讨论必须以 global 为目标")?;
            if params["payload"]["agent_instance_id"].is_null()
                && let Some(agent) = params["payload"]["agent"].as_str()
            {
                let (catalog, _, _) = self.configuration_bundle(domain_epoch)?;
                e.import_discussion_agent_revision(&catalog, agent)?;
            }
            return self.open_conversation(
                &e,
                serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?,
            );
        }
        if method == "conversation.send" {
            let c = serde_json::from_value(params.clone())
                .map_err(|e| err("invalid_params", e.to_string()))?;
            if let Some(result) = self.send_permission_conversation(&e, c)? {
                return Ok(result);
            }
        }
        if method.starts_with("query.") || ["session.list", "session.read"].contains(&method) {
            let name = match method {
                "session.list" => "query.sessions",
                "session.read" => "query.session",
                _ => method,
            };
            let _cache = feature_read_scope(Path::new(&e.store.root()), name, &params);
            let mut result = e.query(name, &params, self.global.concurrency()?)?;
            if name == "query.session"
                && let Some(id) = params["id"].as_str()
            {
                result["permission_status"] = self.permission_session_status(&e, id)?;
            }
            return Ok(result);
        }
        e.execute(
            method,
            serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?,
        )
    }
    #[cfg(test)]
    pub fn dispatch(&self, method: &str, params: Value) -> Result<Value> {
        #[cfg(test)]
        let epoch = self
            .domains
            .get()
            .and_then(|packages| packages.as_ref().ok())
            .and_then(|packages| packages.active_epoch().ok().flatten());
        #[cfg(not(test))]
        let epoch = None;
        let mut value = self.dispatch_with_receipt(method, params, epoch)?.value;
        #[cfg(test)]
        if let Some(epoch) = epoch
            && let Some(Ok(packages)) = self.domains.get()
            && method == "query.configuration_defaults"
            && let Some(defaults) = packages
                .defaults_at(epoch)?
                .as_ref()
                .and_then(Value::as_object)
            && let Some(selection) = value.as_object_mut()
        {
            selection.extend(defaults.clone());
        }
        Ok(value)
    }
    /// HTTP display snapshots may lag by at most this short cache interval.
    /// Native tools, exact bodies, editor baselines and action qualification
    /// continue to read their original authoritative paths.
    pub fn dispatch_display_read(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
    ) -> Result<RpcOutcome> {
        let eligible = runtime_reads::eligible(method, &params);
        if !eligible {
            let project = params["project_id"].as_str().map(str::to_owned);
            let outcome = self.dispatch_with_receipt(method, params, domain_epoch);
            if outcome.is_ok()
                && devdesk_core::rpc_contracts::contract(method).is_some_and(|c| {
                    matches!(
                        c.access,
                        devdesk_core::rpc_contracts::Access::Mutation
                            | devdesk_core::rpc_contracts::Access::PlatformMutation
                    )
                })
            {
                let _ = self.runtime_reads.invalidate(project.as_deref());
            }
            return outcome;
        }
        let key = configuration_hash(&(
            "http-display/v1",
            self.global.root(),
            method,
            &params,
            domain_epoch,
        ));
        let key = self
            .runtime_reads
            .scoped_key(params["project_id"].as_str().unwrap(), &key)?;
        let value =
            self.runtime_reads
                .read_for(&key, std::time::Duration::from_millis(100), || {
                    let outcome = self.dispatch_with_receipt(method, params, domain_epoch)?;
                    require(outcome.commit.is_none(), "显示缓存不能保存修改回执")?;
                    Ok(outcome.value)
                })?;
        Ok(RpcOutcome {
            value,
            commit: None,
        })
    }
    pub fn dispatch_with_receipt(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
    ) -> Result<RpcOutcome> {
        if let Some(value) = self.configuration.dispatch_extension_rpc_with_host_root(
            Path::new(&self.global.root()),
            method,
            params.clone(),
        )? {
            return Ok(RpcOutcome {
                value,
                commit: None,
            });
        }
        if method == "credentials.configure" {
            let command = devdesk_core::credential_updates::parse(&params)?;
            let vault = credentials::CredentialVault::new(Path::new(&self.global.root()))?;
            let receipt = devdesk_core::credential_updates::configure(
                self.global.as_ref(),
                &vault,
                &command,
                &InvocationContext::human(None),
            )?;
            return Ok(RpcOutcome {
                value: receipt.result,
                commit: Some(
                    json!({"namespace":self.global.namespace(),"versions":receipt.versions,"cursor":receipt.cursor}),
                ),
            });
        }
        if method == "query.role_experience" {
            let project = self.role_experience_project(&params, &params, domain_epoch)?;
            let visibility = self.project_visibility(domain_epoch)?;
            let value = experience::query_role(
                Path::new(&self.global.root()),
                project,
                visibility.as_ref(),
                &params,
            )?;
            return Ok(RpcOutcome {
                value,
                commit: None,
            });
        }
        if method == "query.agent_experience" {
            let pid = self.experience_scope(&params, &params, domain_epoch)?;
            return experience::query(Path::new(&self.global.root()), &pid, &params).map(|value| {
                RpcOutcome {
                    value,
                    commit: None,
                }
            });
        }
        if method == "experience.delete" {
            let command: Command = serde_json::from_value(params.clone())
                .map_err(|e| err("invalid_params", e.to_string()))?;
            let root = PathBuf::from(self.global.root());
            let by_role = command.payload["role_id"].is_string();
            let pid = if by_role {
                self.role_experience_project(&params, &command.payload, domain_epoch)?
                    .unwrap_or(GLOBAL_DISCUSSION_NAMESPACE)
                    .to_owned()
            } else {
                self.experience_scope(&params, &command.payload, domain_epoch)?
            };
            let receipt = devdesk_core::experience_directory::delete(
                self.global.as_ref(),
                if params["scope"] == "global" {
                    GLOBAL_DISCUSSION_NAMESPACE
                } else {
                    &pid
                },
                &command,
                || {
                    if by_role {
                        experience::visible_role_entry(
                            &root,
                            (pid != GLOBAL_DISCUSSION_NAMESPACE).then_some(pid.as_str()),
                            self.project_visibility(domain_epoch)?.as_ref(),
                            &command.payload,
                        )
                    } else {
                        experience::visible_entry(&root, &pid, &command.payload)
                    }
                },
            )?;
            return Ok(RpcOutcome {
                value: receipt.result,
                commit: Some(
                    json!({"namespace":self.global.namespace(),"versions":receipt.versions,"cursor":receipt.cursor}),
                ),
            });
        }
        if method == "query.execution_workspace" {
            return self
                .execution_workspace(&params, domain_epoch)
                .map(|value| RpcOutcome {
                    value,
                    commit: None,
                });
        }
        if method == "query.archived_work_cache" {
            devdesk_core::read_models::fields(&params, &["project_id", "work_id", "prepare"])?;
            let project = devdesk_core::read_models::identifier(&params, "project_id")?;
            let work = devdesk_core::read_models::identifier(&params, "work_id")?;
            let prepare = match params.get("prepare") {
                Some(Value::Bool(prepare)) => *prepare,
                None => false,
                _ => return Err(err("invalid_params", "prepare 必须为布尔值")),
            };
            let engine = self.project_engine(Some(&project))?;
            let state = engine.store.archived_work_cache(&work, prepare)?;
            return Ok(RpcOutcome {
                value: json!({"state":state}),
                commit: None,
            });
        }
        if [
            "query.orchestration_summary",
            "query.workflow_driver_summary",
            "query.orchestration_decision",
            "query.workflow_management_summary",
            "query.workflow_progress",
        ]
        .contains(&method)
        {
            if method == "query.workflow_progress" {
                devdesk_core::read_models::fields(&params, &["project_id", "id", "stage_offset"])?;
            } else if method == "query.workflow_management_summary" {
                devdesk_core::read_models::fields(&params, &["project_id", "id", "child_offset"])?;
            } else if method != "query.orchestration_summary" {
                devdesk_core::read_models::fields(&params, &["project_id", "id"])?;
            }
            let project = devdesk_core::read_models::identifier(&params, "project_id")?;
            let engine = self.project_engine(Some(&project))?;
            let _cache = feature_read_scope(Path::new(&engine.store.root()), method, &params);
            let value = match method {
                "query.orchestration_summary" => json!(engine.store.orchestration_summary(
                    &devdesk_core::read_models::ControllerQuery::parse(&params)?
                )?),
                "query.workflow_driver_summary" => json!(engine.store.workflow_driver_summary(
                    &devdesk_core::read_models::identifier(&params, "id")?
                )?),
                "query.workflow_progress" => {
                    let offset = params
                        .get("stage_offset")
                        .map(|value| {
                            value
                                .as_u64()
                                .filter(|n| *n <= 1_000_000)
                                .ok_or_else(|| err("invalid_params", "阶段页偏移无效"))
                        })
                        .transpose()?
                        .unwrap_or(0);
                    json!(engine.store.workflow_progress(
                        &devdesk_core::read_models::identifier(&params, "id")?,
                        offset
                    )?)
                }
                "query.workflow_management_summary" => {
                    let offset = params
                        .get("child_offset")
                        .map(|value| {
                            value
                                .as_u64()
                                .filter(|offset| *offset <= 1_000_000)
                                .ok_or_else(|| err("invalid_params", "子流程页偏移无效"))
                        })
                        .transpose()?
                        .unwrap_or(0);
                    json!(engine.store.workflow_management_summary(
                        &devdesk_core::read_models::identifier(&params, "id")?,
                        offset
                    )?)
                }
                _ => {
                    json!(engine.store.workflow_decision(
                        &devdesk_core::read_models::identifier(&params, "id")?
                    )?)
                }
            };
            return Ok(RpcOutcome {
                value,
                commit: None,
            });
        }
        if method == "runtime.register" {
            require(
                params.as_object().is_some_and(|fields| {
                    fields.keys().all(|key| {
                        ["command_id", "target", "expected_revision", "payload"]
                            .contains(&key.as_str())
                    })
                }),
                "安装登记包含未知字段",
            )?;
            let command: Command = serde_json::from_value(params)
                .map_err(|error| err("invalid_params", error.to_string()))?;
            let receipt = self
                .global
                .register_runtime_command(&command, &InvocationContext::human(None))?;
            return Ok(RpcOutcome {
                value: receipt.result,
                commit: Some(
                    json!({"namespace":self.global.namespace(),"versions":receipt.versions,"cursor":receipt.cursor}),
                ),
            });
        }
        if method == "query.settings" {
            return Ok(RpcOutcome {
                value: json!(devdesk_core::settings::read(self.global.as_ref())?),
                commit: None,
            });
        }
        if method == "settings.update" {
            require(
                params.as_object().is_some_and(|fields| {
                    fields.keys().all(|key| {
                        [
                            "command_id",
                            "target",
                            "expected_revision",
                            "payload",
                            "preconditions",
                        ]
                        .contains(&key.as_str())
                    })
                }),
                "设置请求包含未知字段",
            )?;
            let preconditions = devdesk_core::settings::preconditions(&params)?;
            let command: Command =
                serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?;
            let receipt = devdesk_core::settings::save(
                self.global.as_ref(),
                &command,
                &preconditions,
                &InvocationContext::human(None),
            )?;
            return Ok(RpcOutcome {
                value: receipt.result,
                commit: Some(
                    json!({"namespace":self.global.namespace(),"versions":receipt.versions,"cursor":receipt.cursor}),
                ),
            });
        }
        self.dispatch_method(method, params, domain_epoch)
            .map(|value| RpcOutcome {
                value,
                commit: None,
            })
    }
    fn dispatch_method(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
    ) -> Result<Value> {
        if method == "query.ui_bootstrap" {
            return self.ui_bootstrap(&params, domain_epoch);
        }
        if method == "query.project_directory" {
            return self.project_directory(&params, domain_epoch);
        }
        if method == "query.work_configuration"
            && let Some(project) = params["project_id"].as_str()
        {
            return self
                .project_engine(Some(project))?
                .query(method, &params, 0);
        }
        if matches!(
            method,
            "query.workflow_instance"
                | "query.workflow_driver"
                | "query.execution_task"
                | "query.workflow_contexts"
                | "query.workflow_materials"
                | "query.workflow_executions"
                | "query.workflow_record"
        ) {
            let engine = self.project_engine(params["project_id"].as_str())?;
            let _cache = feature_read_scope(Path::new(&engine.store.root()), method, &params);
            // Display reads use committed project facts. They never synchronize
            // sources, enter lifecycle gates, or inspect other projects' quota.
            if method == "query.workflow_instance" && params["view"] == "status" {
                let key = configuration_hash(&(
                    "workflow-status/v1",
                    engine.store.namespace(),
                    engine.store.root(),
                    &params,
                ));
                let key = self
                    .runtime_reads
                    .scoped_key(params["project_id"].as_str().unwrap(), &key)?;
                return self
                    .runtime_reads
                    .read(&key, || engine.query(method, &params, 0));
            }
            return engine.query(method, &params, 0);
        }
        if let Some(result) = self.configuration_read(method, &params, domain_epoch) {
            return result;
        }

        if let Some(result) = self.template_dispatch(method, &params) {
            return result;
        }
        if template_definition_write(method) {
            if method == "skill.import_package" {
                let command: Command = serde_json::from_value(params.clone())
                    .map_err(|e| err("invalid_params", e.to_string()))?;
                let engine = self.integration_engine(method, &params)?;
                if let Some(value) = engine.replay_integration_operation(
                    method,
                    &command,
                    &InvocationContext::human(engine.store.project_id()),
                )? {
                    return Ok(value);
                }
            } else if let Ok(command) = serde_json::from_value::<Command>(params.clone()) {
                let fingerprint = command_fingerprint(method, &command);
                if let Some(saved) = self.global.replay(&command.command_id, &fingerprint)? {
                    return Ok(saved);
                }
                if let Ok(engine) = self.project_engine(params["project_id"].as_str())
                    && let Some(saved) = engine.store.replay(&command.command_id, &fingerprint)?
                {
                    return Ok(saved);
                }
            }
            let state =
                self.global
                    .read_resources(&[devdesk_core::concurrency::ResourceKey::new(
                        "governance",
                        TEMPLATE_CATALOG_STATE,
                    )])?;
            let generation = state[0]
                .value
                .as_ref()
                .and_then(|row| row["data"]["generation"].as_u64())
                .unwrap_or(TEMPLATE_INITIAL_GENERATION);
            if (params.get("expected_catalog_generation").is_some()
                || generation > TEMPLATE_INITIAL_GENERATION)
                && params["expected_catalog_generation"].as_u64() != Some(generation)
            {
                return Err(err("catalog_changed", "模板目录已重置，请重新载入后再编辑"));
            }
        }
        let params_for_sources = params.clone();
        let mut result = self.dispatch_inner(method, params, domain_epoch)?;
        if template_catalog_query(method) {
            let global = self.global.configuration_snapshot()?.state.clone();
            let local = if params_for_sources["local"] == true
                || params_for_sources["project_id"].is_string()
            {
                self.project_engine(params_for_sources["project_id"].as_str())
                    .ok()
                    .and_then(|e| {
                        e.store
                            .configuration_snapshot()
                            .ok()
                            .map(|catalog| catalog.state.clone())
                    })
            } else {
                None
            };
            let directory = local.as_ref().unwrap_or(&global);
            let sources=result["records"].as_array().map(|rows|rows.iter().filter_map(|row|{
                let r=directory.configuration(row["id"].as_str()?).ok().or_else(||global.configuration(row["id"].as_str()?).ok())?;
                let member=template_catalog_member(directory,r).or_else(||template_catalog_member(&global,r));
                let origin=if !template_record_current(directory,r){"archived"}else if member.is_some_and(|m|m.data["template_key"].is_string()){if member.unwrap().data["source_hash"]==template_source_hash(r) {"default"}else{"modified"}}else if member.is_some_and(|m|m.data["origin"]=="existing"){"existing"}else{"custom"};
                Some((r.id.clone(),json!({"origin":origin,"template_key":member.map(|m|&m.data["template_key"])})))
            }).collect::<serde_json::Map<String,Value>>()).unwrap_or_default();
            if let Some(object) = result.as_object_mut() {
                object.insert(
                    "catalog_generation".into(),
                    json!(template_catalog_generation(&global)),
                );
                object.insert("template_sources".into(), json!(sources));
            }
        }
        Ok(result)
    }
    fn dispatch_inner(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
    ) -> Result<Value> {
        if method == "query.discussion_agents" {
            let records = experience::discussion_catalog(
                Path::new(&self.global.root()),
                self.project_visibility(domain_epoch)?.as_ref(),
            )?;
            let offset = params["offset"].as_u64().unwrap_or(0) as usize;
            let limit = params["limit"].as_u64().unwrap_or(100).clamp(1, 100) as usize;
            let requested: Option<Vec<String>> = params
                .get("refs")
                .map(|v| serde_json::from_value(v.clone()))
                .transpose()
                .map_err(|e| err("invalid_params", e.to_string()))?;
            require(
                requested.as_ref().is_none_or(|refs| refs.len() <= 64),
                "一次最多读取 64 个确切修订",
            )?;
            let records: Vec<_> = records
                .into_iter()
                .filter(|r| requested.as_ref().is_none_or(|refs| refs.contains(&r.id)))
                .collect();
            let page = records
                .iter()
                .skip(offset)
                .take(limit)
                .map(|r| {
                    let mut row = if params["view"] == "index" {
                        configuration_selection_record(r)
                    } else {
                        json!(r)
                    };
                    if r.r#type == "agent_instance"
                        && let Some(project) = r
                            .scope
                            .project_id()
                            .and_then(|pid| self.global.project(pid).ok().flatten())
                    {
                        row["origin_project_name"] = json!(project.title);
                    }
                    row
                })
                .collect::<Vec<_>>();
            return Ok(json!({"records":page,"total":records.len()}));
        }

        if params["scope"] == "global"
            && [
                "session.open",
                "session.list",
                "session.read",
                "query.sessions",
                "query.session",
                "query.tool_calls",
                "conversation.send",
                "conversation.cancel",
                "conversation.delete_turn",
                "session.delete",
                "execution.retry_cleanup",
                "interaction.answer",
                "experience.restore",
            ]
            .contains(&method)
        {
            return self.global_conversation_dispatch(method, params, domain_epoch);
        }
        if let Some(result) = self.model_provider_api(method, &params) {
            return result;
        }
        if method == "query.configuration_defaults" {
            return self
                .configuration
                .configuration_defaults(params["project_id"].as_str());
        }
        if method == "runtime.prepare_harness" {
            let id = params["id"]
                .as_str()
                .ok_or_else(|| err("invalid_params", "需要 Harness 修订"))?;
            let global = self.global.configuration_snapshot()?;
            let (engine, catalog) = if global.record(id).is_some() {
                (self.configuration.clone(), global)
            } else {
                let engine = self.project_engine(params["project_id"].as_str())?;
                let catalog = engine.store.configuration_snapshot()?;
                (engine, catalog)
            };
            let harness = catalog.state.configuration(id)?;
            require(harness.r#type == "harness", "需要 Harness 修订")?;
            return Ok(json!(self.materialize_harness(&engine, harness)?));
        }
        if method == "query.history" && params["scope"] == "global" {
            return self
                .configuration
                .query(method, &params, self.global.concurrency()?);
        }
        if let Some(result) = self.integration_dispatch(method, &params) {
            return result;
        }
        if let Some(result) = self.governance_dispatch(method, &params, domain_epoch) {
            return result;
        }
        if method == "runtime.preparation_status" {
            let mut status = self.runtime_preparation_status();
            status["intents"] = json!(self.global.runtime_preparation_records()?);
            return Ok(status);
        }
        if method == "runtime.preparation_cancel" {
            return self
                .global
                .cancel_runtime_preparation(params["recipe_digest"].as_str().unwrap_or(""));
        }
        if method == "runtime.preparation_reconcile" {
            let digest = params["recipe_digest"].as_str().unwrap_or("");
            let provider = self.global.preparation_provider(digest)?;
            return self.runtime_setup.run(&provider, |_| {
                self.global.reconcile_runtime_preparation(digest)
            });
        }
        if method == "runtime.prepare" {
            let provider = serde_json::from_value(params["provider"].clone())
                .map_err(|_| err("invalid_params", "需要 Harness provider"))?;
            if matches!(
                provider,
                HarnessProvider::Pi
                    | HarnessProvider::Opencode
                    | HarnessProvider::Mcode
                    | HarnessProvider::Zcode
            ) {
                let harness = self.global.default_execution_harness(provider)?;
                return Ok(json!(
                    self.materialize_harness(&self.configuration, &harness)?
                ));
            }
            return Ok(json!(self.ensure_runtime(provider, None)?));
        }
        if let Some(result) = self.permission_resource_api(method, &params) {
            return result;
        }
        if method == "runtime.discover_codex" {
            return Ok(json!(self.global.discover_codex()?));
        }
        if method == "runtime.discover_docker" {
            let provider: HarnessProvider = serde_json::from_value(params["provider"].clone())
                .map_err(|_| err("invalid_params", "需要 provider"))?;
            return Ok(json!(self.global.discover_docker_runtime(provider)?));
        }
        if method == "codex.auth.preparation_status" {
            return Ok(self.runtime_preparation_status());
        }
        if method == "codex.auth.preparation_cancel" {
            self.runtime_setup.cancel_auth();
            return Ok(json!({"cancel_requested":true}));
        }
        if method == "codex.auth.status" && params["installation_id"].is_null() {
            return Ok(self.codex_auth.local_status());
        }
        if method.starts_with("codex.auth.") {
            let prepared;
            let installation = if let Some(id) = params["installation_id"].as_str() {
                id
            } else {
                prepared = self.ensure_codex_auth()?;
                &prepared.id
            };
            return match method {
                "codex.auth.status" => self.codex_auth.status(&self.global, installation),
                "codex.auth.models" => self.codex_auth.models(&self.global, installation),
                "codex.auth.start" => {
                    require(!self.runtime_setup.auth_cancelled(), "登录准备已取消")?;
                    let result = self.codex_auth.start_observed(
                        &self.global,
                        installation,
                        params["device"].as_bool().unwrap_or(false),
                        &|message| self.runtime_setup.auth_progress(message),
                    );
                    let result = if self.runtime_setup.auth_cancelled() {
                        if let Ok(value) = &result
                            && let Some(login) = value["loginId"].as_str()
                        {
                            self.codex_auth.cancel(&self.global, installation, login)?;
                        }
                        Err(err("cancelled", "登录已取消，所属认证请求已停止"))
                    } else {
                        result
                    };
                    self.runtime_setup.auth_login_result(&result);
                    result
                }
                "codex.auth.cancel" => self.codex_auth.cancel(
                    &self.global,
                    installation,
                    params["login_id"]
                        .as_str()
                        .ok_or_else(|| err("invalid_params", "需要 login_id"))?,
                ),
                _ => Err(err("method_not_found", "未知 Codex 认证命令")),
            };
        }
        if method == "query.runtime_installations" {
            let settings = devdesk_core::settings::read(self.global.as_ref())?;
            return Ok(json!({"installations":self.global.runtime_installations()?,
                "default_harness":settings.default_harness,"settings_versions":settings.versions}));
        }
        if method == "query.runtime_options" {
            let installations: Vec<_> = self
                .global
                .runtime_installations()?
                .into_iter()
                .map(|runtime| {
                    let supported = runtime.key.os == "linux"
                        && runtime.key.arch == std::env::consts::ARCH
                        && matches!(runtime.artifact, RuntimeArtifact::DockerImage { .. })
                        && permissions::validate_runtime_version(&runtime).is_ok();
                    let reason = if supported {
                        None
                    } else {
                        Some(if runtime.key.provider == HarnessProvider::Codex {
                            "本机 Codex 用于登录及模型目录；项目执行使用隔离的 Docker worker"
                        } else {
                            "此安装不是项目执行支持的 Docker worker"
                        })
                    };
                    let mut value = json!(runtime);
                    value["execution_supported"] = json!(supported);
                    value["usage_reason"] = json!(reason);
                    value
                })
                .collect();
            let vault = credentials::CredentialVault::new(Path::new(&self.global.root()))?;
            let providers:Vec<_>=self.model_provider_facts()?.into_iter().map(|(_,p)|{
                let reference=self.global.model_credential_reference(&p).ok().flatten();
                let status=vault.status_model_reference(&p,reference.as_deref()).ok();
                json!({"id":p.id,"label":p.label,"configured":status.as_ref().is_some_and(|s|s.configured),"available":status.as_ref().is_some_and(|s|s.available),"auth_kind":if p.requires_key{"api_key"}else{"none"}})
            }).collect();
            let catalog = if let Ok(engine) = self.project_engine(params["project_id"].as_str()) {
                engine.store.configuration_snapshot()?
            } else {
                self.global.configuration_snapshot()?
            };
            let recipes: Vec<_> = catalog.records("harness").filter(|r| !devdesk_core::configuration_retired(&catalog.state, r))
                .filter_map(|r| devdesk_adapters::harness_execution_recipe(&catalog.state,r).ok().map(|d|json!({"reference":r.id,"name":r.name,"provider":d.provider,"version":d.version,"recipe_digest":d.recipe_digest(),"os":"linux","arch":std::env::consts::ARCH}))).collect();
            return Ok(
                json!({"default_harness":self.global.default_harness()?,"host_os":std::env::consts::OS,"host_arch":std::env::consts::ARCH,
                "installations":installations,"model_providers":providers,"recipes":recipes,"drivers":devdesk_core::driver_capabilities()}),
            );
        }
        if method == "runtime.integrity" {
            let id = params["id"]
                .as_str()
                .ok_or_else(|| err("invalid_params", "需要安装 ID"))?;
            return Ok(json!(self.global.runtime_integrity(id)?));
        }
        if method == "project.create" {
            let command: Command =
                serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?;
            return self.create_project(command, |_project| {
                #[cfg(test)]
                if let Some(Ok(packages)) = self.domains.get()
                    && let Some(digest) = packages.active_digest_for_test()
                {
                    packages.bind_project(_project, &digest)?;
                }
                Ok(())
            });
        }
        if ["agent.create", "agent.revise"].contains(&method) {
            let c =
                serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?;
            return self.configuration.execute(method, c);
        }
        if devdesk_core::rpc_contracts::contract(method).is_none()
            && !devdesk_core::extension_owns_rpc(method)
        {
            return Err(err("method_not_found", format!("未知方法 {method}")));
        }
        let expected = params["project_id"]
            .as_str()
            .or_else(|| params["payload"]["project_id"].as_str());
        let e = match self.project_engine(expected) {
            Ok(e) => e,
            Err(error)
                if error.code == "project_required"
                    && [
                        "query.workspace",
                        "query.history",
                        "query.events",
                        "query.runtimes",
                    ]
                    .contains(&method) =>
            {
                self.configuration.clone()
            }
            Err(error) => return Err(error),
        };
        let read_only =
            method.starts_with("query.") || matches!(method, "session.list" | "session.read");
        if !read_only
            && e.store
                .project_id()
                .is_some_and(|id| id != GLOBAL_DISCUSSION_NAMESPACE)
        {
            require(
                e.store.project_metadata()?.execution_mode == "live",
                "历史项目只读，请创建新项目",
            )?;
        }
        if e.store.project_id().is_some()
            && matches!(
                method,
                "project.configuration.update"
                    | "workflow.start"
                    | "session.open"
                    | "conversation.send"
            )
        {
            self.sync_configuration(&e)?;
        }
        if method == "conversation.send" {
            let command: Command = serde_json::from_value(params.clone())
                .map_err(|e| err("invalid_params", e.to_string()))?;
            if let Some(result) = self.send_permission_conversation(&e, command)? {
                return Ok(result);
            }
            return Err(err("adapter_contract", "讨论输入未由原生入口处理"));
        }
        if method == "experience.restore" {
            return self.restore_experience(&params, &e, domain_epoch);
        }
        if method == "session.open" {
            let command = serde_json::from_value(params)
                .map_err(|_| err("invalid_params", "无效 Session Command"))?;
            return self.open_conversation(&e, command);
        }
        if ["session.list", "session.read"].contains(&method) {
            let _cache = feature_read_scope(Path::new(&e.store.root()), method, &params);
            let mut result = e.query(
                if method == "session.list" {
                    "query.sessions"
                } else {
                    "query.session"
                },
                &params,
                self.global.concurrency()?,
            )?;
            if method == "session.read"
                && let Some(sid) = params["id"].as_str()
            {
                result["permission_status"] = self.permission_session_status(&e, sid)?;
            }
            return Ok(result);
        }
        if let Some(result) = e.dispatch_extension_rpc(method, params.clone())? {
            return Ok(result);
        }
        let global_limit = self.global.concurrency()?;
        if method.starts_with("query.") {
            let _cache = feature_read_scope(Path::new(&e.store.root()), method, &params);
            let cursor = (method == "query.workspace" && e.store.project_id().is_some())
                .then(|| e.store.event_cursor())
                .transpose()?;
            let mut result = e.query(method, &params, global_limit)?;
            if method == "query.session"
                && let Some(sid) = params["id"].as_str()
            {
                result["permission_status"] = self.permission_session_status(&e, sid)?;
            }
            if method == "query.workspace" {
                result["event_cursor"] = json!(cursor);
                let mut directory = self.project_directory(&params, domain_epoch)?;
                result["projects"] = directory["projects"].take();
                result["total_projects"] = directory["total_projects"].take();
                let current = e
                    .store
                    .project_id()
                    .map(|_| e.store.project_metadata())
                    .transpose()?;
                result["active_project_id"] = json!(e.store.project_id());
                result["execution_mode"] = json!(
                    current
                        .as_ref()
                        .map(|p| p.execution_mode.as_str())
                        .unwrap_or("live")
                );
                result["active_project"] = json!(current);
                result["project_data_root"] = if e.store.project_id().is_some() {
                    json!(e.store.root())
                } else {
                    Value::Null
                };
                result["project_database"] = if e.store.project_id().is_some() {
                    json!(PathBuf::from(e.store.root()).join("project.sqlite3"))
                } else {
                    Value::Null
                };
                result["global_database"] =
                    json!(PathBuf::from(self.global.root()).join("global.sqlite3"));
                result["data_root"] = json!(self.global.root());
                let settings = devdesk_core::settings::read(self.global.as_ref())?;
                result["global_concurrency"] = json!(settings.global_concurrency);
                result["default_project_concurrency"] = json!(settings.default_project_concurrency);
                result["default_harness"] = json!(settings.default_harness);
                result["settings_versions"] = json!(settings.versions);
                result["runtime_installations"] = json!(self.global.runtime_installations()?);
            }
            return Ok(result);
        }
        let c = serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?;
        if method == "project.configuration.update"
            && let Some(epoch) = domain_epoch
        {
            // The preview overlays the active package on the project directory.
            // A project created before an upgrade or reset may still lack those sources.
            let (_, sources) = self.domain_packages()?.configuration_scope(Some(epoch))?;
            if let Some(sources) = sources {
                e.adopt_domain_sources(&sources.records)?;
            }
        }
        let result = e.execute(method, c)?;
        self.global.publish_project(&e.store.project_metadata()?)?;
        Ok(result)
    }
    pub(crate) fn subscribe_configuration_changes(
        &self,
        listener: std::sync::Weak<dyn Fn() + Send + Sync>,
    ) {
        for engine in self.opened.lock().unwrap().values() {
            engine.store.subscribe_changes(listener.clone());
        }
    }
    pub(crate) fn invalidate_project_display_reads(&self, project: &str) -> Result<()> {
        self.runtime_reads.invalidate(Some(project))
    }
    pub fn event_engine(&self, expected: Option<&str>) -> Result<(String, Arc<Engine>)> {
        match self.project_engine(expected) {
            Ok(e) => Ok((e.store.project_id().unwrap(), e)),
            Err(error) if error.code == "project_required" => {
                Ok(("global".into(), self.configuration.clone()))
            }
            Err(error) => Err(error),
        }
    }
    pub(crate) fn event_hub(
        self: &Arc<Self>,
        scope: &str,
        engine: Arc<Engine>,
    ) -> Result<Arc<crate::event_hub::EventHub>> {
        let mut hubs = self
            .event_hubs
            .lock()
            .map_err(|e| err("storage", e.to_string()))?;
        hubs.retain(|_, hub| hub.strong_count() > 0);
        if let Some(hub) = hubs.get(scope).and_then(std::sync::Weak::upgrade) {
            return Ok(hub);
        }
        require(hubs.len() < 128, "活跃事件作用域超过预算")?;
        let hub = crate::event_hub::EventHub::new(self, engine, scope.to_owned());
        hubs.insert(scope.to_owned(), Arc::downgrade(&hub));
        Ok(hub)
    }
    pub(crate) fn event_configuration_clock(
        self: &Arc<Self>,
        domain_epoch: Option<u64>,
    ) -> Result<Arc<crate::event_hub::ConfigurationClock>> {
        let mut subscriptions = self
            .event_configuration_clocks
            .lock()
            .map_err(|e| err("storage", e.to_string()))?;
        subscriptions.retain(|_, clock| clock.strong_count() > 0);
        if let Some(clock) = subscriptions
            .get(&domain_epoch)
            .and_then(std::sync::Weak::upgrade)
        {
            return Ok(clock);
        }
        let clock = crate::event_hub::ConfigurationClock::new(self, domain_epoch);
        subscriptions.insert(domain_epoch, Arc::downgrade(&clock));
        Ok(clock)
    }
    #[cfg(test)]
    pub fn tick_fixture(self: &Arc<Self>, should_stop: impl Fn() -> bool) -> Result<()> {
        self.tick(&should_stop)?;
        self.background.drain(should_stop)
    }
    pub fn scheduler_notify(&self) -> Arc<tokio::sync::Notify> {
        self.background.wake.notify.clone()
    }
    pub fn scheduler_wake_ms(&self) -> Option<f64> {
        self.background.wake.observed_delay_ms()
    }
    pub fn scheduler_delay(&self) -> std::time::Duration {
        std::time::Duration::from_millis(if self.background.runnable.load(Ordering::Acquire) {
            75
        } else {
            1000
        })
    }
    pub fn tick(self: &Arc<Self>, should_stop: impl Fn() -> bool) -> Result<()> {
        if should_stop() {
            self.background.stopped.store(true, Ordering::Release);
            return Ok(());
        }
        let poll = performance::Span::new("scheduler.poll");
        let completed = self.background.poll();
        drop(poll);
        let maintain = self.background.maintenance_due()?;
        let opened: Vec<_> = self.opened.lock().unwrap().values().cloned().collect();
        let mut failures = vec![];
        let mut report = |project: Option<&str>, operation: &str, error: Error| {
            let error = if error.retryable_conflict() {
                match self.background.retry_stage(
                    &format!("{}:{operation}", project.unwrap_or("global")),
                    &error,
                ) {
                    Ok(problem) => problem,
                    Err(problem) => Some(problem),
                }
            } else {
                Some(error)
            };
            if let Some(error) = error {
                failures.push(json!({"project_id":project,"operation":operation,"error":error}));
            }
        };
        let resolved = |project: Option<&str>, operation: &str| {
            self.background
                .clear_stage_retry(&format!("{}:{operation}", project.unwrap_or("global")))
        };
        if let Err(error) = completed {
            report(None, "collect_background", error);
        }
        let maintenance = performance::Span::new("scheduler.maintenance");
        // Repair directory summaries independently of pending workflow work.
        // The rotation includes idle projects; frontend queries never publish.
        if maintain && !opened.is_empty() {
            let start = self.directory_next.load(Ordering::Relaxed) % opened.len();
            let started = std::time::Instant::now();
            let mut visited = 0;
            for engine in opened.iter().cycle().skip(start).take(opened.len().min(8)) {
                if should_stop()
                    || (visited > 0 && started.elapsed() >= std::time::Duration::from_millis(25))
                {
                    break;
                }
                visited += 1;
                if engine.store.project_id().is_some() {
                    match engine.store.project_metadata() {
                        Ok(project) => {
                            resolved(
                                engine.store.project_id().as_deref(),
                                "read_project_metadata",
                            )?;
                            if let Err(error) = self.reconcile_project_summary(engine, &project) {
                                report(
                                    engine.store.project_id().as_deref(),
                                    "publish_project",
                                    error,
                                );
                            } else {
                                resolved(engine.store.project_id().as_deref(), "publish_project")?;
                            }
                        }
                        Err(error) if error.code == "not_found" => {}
                        Err(error) => {
                            report(
                                engine.store.project_id().as_deref(),
                                "read_project_metadata",
                                error,
                            );
                        }
                    }
                }
                let publication = self
                    .work_experience_publication
                    .lock()
                    .map_err(|error| err("storage", error.to_string()))?;
                let published = engine.publish_experience_index(self.global.as_ref());
                drop(publication);
                if let Err(error) = published {
                    report(
                        engine.store.project_id().as_deref(),
                        "publish_experience_index",
                        error,
                    );
                } else {
                    resolved(
                        engine.store.project_id().as_deref(),
                        "publish_experience_index",
                    )?;
                }
            }
            self.directory_next.fetch_add(visited, Ordering::Relaxed);
        }
        if maintain && !should_stop() && !opened.is_empty() {
            let selected =
                self.background.catalog_next.fetch_add(1, Ordering::Relaxed) % opened.len();
            let engine = opened[selected].clone();
            let project = engine.store.project_id().unwrap_or_else(|| "global".into());
            let workspace = self.clone();
            let stopping = self.background.stopped.clone();
            self.background.spawn(
                format!(
                    "{project}:stage:{}",
                    devdesk_core::SchedulingStage::ALL.len()
                ),
                project,
                None,
                move || {
                    if stopping.load(Ordering::Acquire) {
                        Ok(())
                    } else {
                        let catalog = workspace.sync_configuration(&engine);
                        let history = engine.store.maintain_terminal_history();
                        catalog.and(history)?;
                        engine
                            .tick_extensions_with_host_root(Path::new(&workspace.global.root()))?;
                        Ok(())
                    }
                },
            )?;
        }
        drop(maintenance);
        let scan = performance::Span::new("scheduler.project_scan");
        let mut engines = vec![];
        let mut running = BTreeMap::new();
        let mut total: usize = 0;
        for engine in opened {
            if should_stop() {
                self.background.stopped.store(true, Ordering::Release);
                break;
            }
            let project = engine.store.project_id().unwrap_or_else(|| "global".into());
            if let Some(Ok(packages)) = self.domains.get()
                && !packages.permits_project(&project)?
            {
                continue;
            }
            let hints = match engine.scheduling_hints() {
                Ok(hints) => {
                    resolved(Some(&project), "read_scheduling_hints")?;
                    hints
                }
                Err(error) => {
                    report(Some(&project), "read_scheduling_hints", error);
                    // Unknown writer counts must not create extra global
                    // capacity. Reserve this project's maximum until it can
                    // be read again, while other stages keep making progress.
                    let uncertain = engine
                        .store
                        .project_metadata()
                        .map(|p| p.concurrency as usize)
                        .unwrap_or_else(|_| self.global.concurrency().unwrap_or(usize::MAX));
                    total = total.saturating_add(uncertain);
                    running.insert(project, uncertain);
                    continue;
                }
            };
            total = total.saturating_add(hints.running_conversations);
            running.insert(project.clone(), hints.running_conversations);
            if hints.pending && hints.live {
                let mut stages = vec![];
                let cursor = if hints.stages.iter().any(|stage| {
                    matches!(
                        stage,
                        devdesk_core::SchedulingStage::Drivers
                            | devdesk_core::SchedulingStage::Segments
                            | devdesk_core::SchedulingStage::Workflows
                    )
                }) {
                    match engine.store.event_cursor() {
                        Ok(cursor) => {
                            resolved(Some(&project), "read_event_cursor")?;
                            Some(cursor)
                        }
                        Err(error) => {
                            report(Some(&project), "read_event_cursor", error);
                            continue;
                        }
                    }
                } else {
                    None
                };
                for stage in hints.stages {
                    let phase = devdesk_core::SchedulingStage::ALL
                        .iter()
                        .position(|item| *item == stage)
                        .unwrap();
                    if !matches!(
                        stage,
                        devdesk_core::SchedulingStage::Drivers
                            | devdesk_core::SchedulingStage::Segments
                            | devdesk_core::SchedulingStage::Workflows
                    ) || self
                        .background
                        .stage_due(&format!("{project}:stage:{phase}"), cursor.unwrap())?
                    {
                        stages.push(stage);
                    }
                }
                if !stages.is_empty() {
                    engines.push((project, engine, stages));
                }
            }
        }
        // Configuration callbacks share the worker bound, independently of any
        // project's potentially slow Git, Docker or runtime setup operation.
        let global_tools = match self.configuration.store.has_pending_tool_calls() {
            Ok(pending) => {
                resolved(None, "read_global_tool_calls")?;
                pending
            }
            Err(error) => {
                report(None, "read_global_tool_calls", error);
                false
            }
        };
        drop(scan);
        let _admission = performance::Span::new("scheduler.stage_admission");
        self.background
            .runnable
            .store(!engines.is_empty() || global_tools, Ordering::Release);
        if !should_stop() && global_tools {
            let engine = self.configuration.clone();
            let stopping = self.background.stopped.clone();
            self.background
                .spawn("global:tools".into(), "global".into(), None, move || {
                    if !stopping.load(Ordering::Acquire) {
                        engine.drive_tool_calls()?;
                    }
                    Ok(())
                })?;
        }
        if !engines.is_empty() {
            let start = self.scheduler_next.fetch_add(1, Ordering::Relaxed) % engines.len();
            engines.rotate_left(start);
        }
        let stages = devdesk_core::SchedulingStage::ALL;
        let stage_start =
            self.background.stage_next.fetch_add(1, Ordering::Relaxed) % (stages.len() + 2);
        let global_limit = match self.global.concurrency() {
            Ok(limit) => {
                resolved(None, "read_global_concurrency")?;
                limit
            }
            Err(error) => {
                report(None, "read_global_concurrency", error);
                0
            }
        };
        let mut reserved = self.background.reserve_count(&running)?;
        // Each pass offers one stage per project before offering another stage
        // to the same project. SQL OCC still arbitrates every business change.
        for slot in 0..stages.len() + 2 {
            for (project, engine, ready) in &engines {
                if should_stop() {
                    self.background.stopped.store(true, Ordering::Release);
                    break;
                }
                let phase = (stage_start + slot) % (stages.len() + 2);
                // Catalog synchronization has its own all-project rotation.
                // Offering it again here could consume every worker before
                // projects with real runtime work get their first stage.
                if phase == stages.len() {
                    continue;
                }
                if phase < stages.len() && !ready.contains(&stages[phase]) {
                    continue;
                }
                if phase == stages.len() + 1
                    && !ready.iter().any(|s| {
                        matches!(
                            s,
                            devdesk_core::SchedulingStage::Workflows
                                | devdesk_core::SchedulingStage::Controllers
                                | devdesk_core::SchedulingStage::Platform
                        )
                    })
                {
                    continue;
                }
                let key = format!("{project}:stage:{phase}");
                let engine = engine.clone();
                let workspace = self.clone();
                let stopping = self.background.stopped.clone();
                let mut reservation = None;
                let mut allowance = 0;
                if phase < stages.len()
                    && stages[phase] == devdesk_core::SchedulingStage::Conversations
                {
                    let actual = *running.get(project).unwrap_or(&0);
                    let project_limit = engine
                        .store
                        .project_metadata()
                        .map(|p| p.concurrency as usize)
                        .unwrap_or(global_limit);
                    let free = global_limit.saturating_sub(total.saturating_add(reserved));
                    let new = free.min(project_limit.saturating_sub(actual));
                    allowance = actual + new;
                    reservation = Some(allowance);
                }
                let stage_key = key.clone();
                let observed_idle = phase < stages.len()
                    && matches!(
                        stages[phase],
                        devdesk_core::SchedulingStage::Drivers
                            | devdesk_core::SchedulingStage::Segments
                            | devdesk_core::SchedulingStage::Workflows
                    );
                let started =
                    self.background
                        .spawn(key, project.clone(), reservation, move || {
                            let stop = || stopping.load(Ordering::Acquire);
                            if stop() {
                                return Ok(());
                            }
                            // Only pure control stages use this technical idle
                            // hint. External polling, stop and native replies
                            // remain runnable without a database event.
                            let before = if observed_idle {
                                Some(engine.store.event_cursor()?)
                            } else {
                                None
                            };
                            let result = if phase == stages.len() {
                                workspace.sync_configuration(&engine)
                            } else if phase == stages.len() + 1 {
                                workspace.tick_workflow_engine(&engine, &stop)
                            } else {
                                engine.run_scheduling_stage(stages[phase], allowance, &stop)
                            };
                            if result.is_ok()
                                && let Some(before) = before
                            {
                                let after = engine.store.event_cursor()?;
                                workspace
                                    .background
                                    .stage_finished(stage_key, before, after)?;
                            }
                            result
                        })?;
                if started && let Some(allowance) = reservation {
                    reserved += allowance.saturating_sub(*running.get(project).unwrap_or(&0));
                }
            }
        }
        background::failures("Workspace::tick", failures)
    }
    pub fn stop_owned_runtime(&self) -> Result<()> {
        let drained = self.background.stop_and_drain();
        let engines: Vec<_> = self.opened.lock().unwrap().values().cloned().collect();
        let mut failure = drained.err();
        for engine in engines {
            if let Err(e) = engine.stop_owned_runtime() {
                failure.get_or_insert(e);
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

#[cfg(all(test, feature = "builtin-engineering"))]
impl Workspace {
    pub(crate) fn install_software_domain(&self) {
        let packages = self.domain_packages().unwrap();
        packages
            .activate_for_test(include_bytes!(
                "../../../tests/fixtures/domain-packages/software-development-current.zip"
            ))
            .unwrap();
        crate::test_runtime::install_software_domain(&self.configuration);
    }
}

#[cfg(test)]
mod pure_l0_host_tests {
    use super::*;

    #[test]
    fn pure_l0_host_runs_non_engineering_domain_and_gates_engineering_packages() {
        let root = tempfile::tempdir().unwrap();
        let workspace = Workspace::open_with_adapters(
            root.path(),
            devdesk_adapters::noop_execution_adapters(root.path()).unwrap(),
        )
        .unwrap();
        let packages = workspace.domain_packages().unwrap();
        packages
            .activate_for_test(include_bytes!(
                "../../../tests/fixtures/domain-packages/ecommerce-outbound-current.zip"
            ))
            .unwrap();
        let caps = devdesk_core::domain_protocol::Capabilities::current();
        #[cfg(not(feature = "builtin-engineering"))]
        {
            assert!(
                caps.extensions.is_empty(),
                "pure L0 host must register zero engineering extensions"
            );
            assert!(
                caps.rpc.iter().all(|m| {
                    !m.starts_with("git.")
                        && !m.starts_with("github.")
                        && !m.starts_with("repository.")
                        && !m.starts_with("tests.")
                        && !m.starts_with("workspace.")
                        && !m.starts_with("query.core.git.")
                        && m != "query.project_test_configuration"
                        && m != "query.repository"
                        && m != "workflow.delivery.republish"
                }),
                "pure L0 host capabilities must not expose engineering RPCs"
            );
            let err = packages
                .activate_for_test(include_bytes!(
                    "../../../tests/fixtures/domain-packages/software-development-current.zip"
                ))
                .unwrap_err();
            assert_eq!(err.code, "handler_unsupported");
        }
        #[cfg(feature = "builtin-engineering")]
        {
            assert!(
                caps.extensions
                    .iter()
                    .any(|ext| ext.reference() == "engineering.git/1")
            );
            assert!(caps.rpc.iter().any(|m| m == "repository.connect"));
            assert!(caps.rpc.iter().any(|m| m == "github.auth_status"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "builtin-engineering")]
    use std::sync::atomic::AtomicUsize;
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn role_experience_uses_historical_agent_revisions_and_keeps_project_scope() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        w.install_software_domain();
        let one = create(&w, "First experience project");
        let two = create(&w, "Second experience project");
        let analyst = default_configured_agent_id("analyst");
        let alternate = "software-development.agent-glm-analyst:11";
        let reviewer = default_configured_agent_id("reviewer");
        assert_ne!(analyst, alternate);
        let snapshot = id();
        for (project, agent, instance, capture) in [
            (&one, analyst.as_str(), "first-identity", snapshot.clone()),
            (&one, alternate, "second-identity", id()),
            (&one, reviewer.as_str(), "different-role", id()),
            (&two, alternate, "other-project", id()),
        ] {
            let e = w.project_engine(Some(project)).unwrap();
            // Imported workflow experience can outlive the Agent instance row.
            e.store
                .seed_fixture_state(None, &mut |state| {
                    let data = json!({"project_id": project,"agent_instance_id":instance,
                    "agent_revision_id":agent,"feature_id":"same-feature",
                    "project_name":project,"feature_name":"Fixture work",
                    "snapshot_id":capture,"session_id":id(),"captured_at":1});
                    state.governance.push(ConfigurationRecord {
                        id: id(),
                        r#type: "experience".into(),
                        definition_id: capture.clone(),
                        scope: Scope::project(project),
                        name: "Workflow experience".into(),
                        version: 1,
                        supersedes: None,
                        content_hash: content_digest(&References::new(), &data),
                        refs: References::new(),
                        data,
                        immutable: true,
                        revision: 1,
                        created_at: 1,
                    });
                    Ok(Value::Null)
                })
                .unwrap();
        }
        let pid = &one;
        let role = "software-development.role-analyst";
        let project = json!({"project_id": pid, "role_id": role, "limit": 1});
        let result = w
            .dispatch("query.role_experience", project.clone())
            .unwrap();
        assert_eq!(result["total"], 2);
        assert_eq!(result["next_offset"], 1);
        assert_eq!(result["records"][0]["restorable"], false);
        let global = json!({"scope":"global","role_id":role});
        assert_eq!(
            w.dispatch("query.role_experience", global.clone()).unwrap()["total"],
            3
        );
        let command = json!({"scope":"global","command_id":id(),"target":snapshot,"expected_revision":0,
            "payload":{"role_id":role,"agent_instance_id":"first-identity",
                "source_project_id":pid,"snapshot_id":snapshot}});
        w.dispatch("experience.delete", command).unwrap();
        assert_eq!(
            w.dispatch("query.role_experience", project).unwrap()["total"],
            1
        );
        assert_eq!(
            w.dispatch("query.role_experience", global).unwrap()["total"],
            2
        );
    }

    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn experience_uses_one_entry_per_turn_and_hides_late_captures_after_deletion() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        w.install_software_domain();
        let pid = create(&w, "Discussion captures");
        let agent = "software-development.agent-gpt-6-2-sol-analyst:8";
        let role = "software-development.role-analyst";
        let instance = w
            .dispatch(
                "agent.instance.create",
                json!({"command_id":id(),"payload":{
                    "name":"Discussion experience Agent","agent_revision_id":agent,"scope":"global"
                }}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let engine = w.project_engine(Some(&pid)).unwrap();
        let session = id();
        let first = id();
        let second = id();
        let pending = id();
        let capture = |turn: &str, kind: &str, time: u64| {
            let snapshot = id();
            engine.store.seed_fixture_state(None, &mut |state| {
                let data = json!({"project_id":pid,"agent_instance_id":instance,"agent_revision_id":agent,
                    "snapshot_id":snapshot,"session_id":session,"turn_id":turn,"kind":kind,"captured_at":time});
                state.governance.push(ConfigurationRecord {
                    id: id(),
                    r#type: "experience".into(),
                    definition_id: snapshot.clone(),
                    scope: Scope::project(&pid),
                    name: "Discussion capture".into(),
                    version: 1,
                    supersedes: None,
                    content_hash: content_digest(&References::new(), &data),
                    refs: References::new(),
                    data,
                    immutable: true,
                    revision: 1,
                    created_at: time,
                });
                Ok(Value::Null)
            }).unwrap();
            snapshot
        };
        capture(&first, "conversation_input", 1);
        let first_completed = capture(&first, "conversation_completed", 2);
        let pending_input = capture(&pending, "conversation_input", 3);
        let second_completed = capture(&second, "conversation_completed", 5);
        // Projection order must not let a later input hide the reply.
        let second_input = capture(&second, "conversation_input", 6);
        let list = |limit| {
            w.dispatch(
                "query.role_experience",
                json!({
                    "project_id":pid,"role_id":role,"limit":limit
                }),
            )
            .unwrap()
        };
        let result = list(1);
        assert_eq!(result["total"], 3);
        assert_eq!(result["next_offset"], 1);
        assert_eq!(result["records"][0]["snapshot_id"], second_completed);
        assert_eq!(result["records"][0]["snapshot_count"], 2);
        assert_eq!(list(10)["records"][2]["snapshot_id"], first_completed);
        assert_eq!(list(10)["records"][1]["snapshot_id"], pending_input);
        let agent_list = w
            .dispatch(
                "query.agent_experience",
                json!({
                    "project_id":pid,"agent_instance_id":instance,
                }),
            )
            .unwrap();
        assert_eq!(agent_list["total"], 3);

        let delete = |snapshot: &str| {
            json!({"project_id":pid,"command_id":id(),
            "target":snapshot,"expected_revision":0,"payload":{"role_id":role,
            "agent_instance_id":instance,"source_project_id":pid,"snapshot_id":snapshot}})
        };
        let command = delete(&second_completed);
        let receipt = w.dispatch("experience.delete", command.clone()).unwrap();
        assert_eq!(w.dispatch("experience.delete", command).unwrap(), receipt);
        assert_eq!(list(10)["total"], 2);
        assert_eq!(
            w.dispatch("experience.delete", delete(&second_input))
                .unwrap_err()
                .code,
            "not_found"
        );
        w.dispatch("experience.delete", delete(&pending_input))
            .unwrap();
        let late = capture(&pending, "conversation_completed", 7);
        assert_eq!(list(10)["total"], 1);
        assert_eq!(list(10)["records"][0]["snapshot_id"], first_completed);
        assert!(
            engine
                .store
                .snapshot()
                .unwrap()
                .governance
                .iter()
                .any(|row| row.r#type == "experience" && row.data["snapshot_id"] == late)
        );
    }

    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn experience_can_be_deleted_from_global_discussion_before_opening_a_session() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        w.install_software_domain();
        let pid = create(&w, "Experience source");
        let instance = w.dispatch("agent.instance.create", json!({"command_id":id(),"payload":{
            "name":"Experience Agent","agent_revision_id":"software-development.agent-gpt-6-2-sol-analyst:8","scope":"global"
        }})).unwrap();
        let engine = w.project_engine(Some(&pid)).unwrap();
        let snapshot = id();
        let session = id();
        engine
            .store
            .seed_fixture_state(None, &mut |state| {
                let data = json!({"project_id":pid,"agent_instance_id":instance["id"],
                "snapshot_id":snapshot,"session_id":session,"captured_at":1});
                state.governance.push(ConfigurationRecord {
                    id: id(),
                    r#type: "experience".into(),
                    definition_id: snapshot.clone(),
                    scope: Scope::project(&pid),
                    name: "Discussion experience".into(),
                    version: 1,
                    supersedes: None,
                    content_hash: content_digest(&References::new(), &data),
                    refs: References::new(),
                    data,
                    immutable: true,
                    revision: 1,
                    created_at: 1,
                });
                Ok(Value::Null)
            })
            .unwrap();
        let query = json!({"scope":"global","agent_instance_id":instance["id"]});
        assert_eq!(
            w.dispatch("query.agent_experience", query.clone()).unwrap()["total"],
            1
        );
        let command = json!({"scope":"global","command_id":id(),"target":snapshot,"expected_revision":0,
            "payload":{"agent_instance_id":instance["id"],"source_project_id":pid,"snapshot_id":snapshot}});
        let removed = w
            .dispatch_with_receipt("experience.delete", command.clone(), None)
            .unwrap();
        assert_eq!(removed.value["snapshot_id"], snapshot);
        assert!(removed.commit.is_some());
        assert_eq!(
            w.dispatch("experience.delete", command).unwrap(),
            removed.value
        );
        assert_eq!(
            w.dispatch("query.agent_experience", query).unwrap()["total"],
            0
        );
        assert!(
            !SqliteStore::global_discussion_path(root.path())
                .unwrap()
                .exists()
        );
        assert!(
            engine
                .store
                .snapshot()
                .unwrap()
                .governance
                .iter()
                .any(|row| row.r#type == "experience" && row.data["snapshot_id"] == snapshot)
        );
    }

    #[test]
    fn idle_rounds_publish_experience_metadata_without_restoring_project_history() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let project = create(&workspace, "Idle experience metadata");
        let engine = workspace.project_engine(Some(&project)).unwrap();
        engine.store.seed_fixture_state(None,&mut|state|{
            let data=json!({"project_id":project,"project_name":"Idle experience metadata","agent_instance_id":"fixture-agent","snapshot_id":"fixture-snapshot","session_id":"fixture-session","captured_at":1});
            state.governance.push(ConfigurationRecord {id:"fixture-experience".into(),r#type:"experience".into(),definition_id:"fixture-snapshot".into(),scope:Scope::project(&project),name:"Fixture metadata".into(),version:1,supersedes:None,content_hash:content_digest(&References::new(),&data),refs:References::new(),data,immutable:true,revision:1,created_at:1});
            Ok(Value::Null)
        }).unwrap();
        assert!(!engine.store.scheduling_hints().unwrap().pending);
        let trace = performance::Trace::start();
        workspace.tick_fixture(|| false).unwrap();
        let report = trace.finish();
        let key = devdesk_core::experience_directory::resource_key(
            &engine.store.namespace(),
            "fixture-experience",
        );
        let row = workspace.global.read_resources(&[key]).unwrap().remove(0);
        let row = ConfigurationRecord::from_storage(row.value.unwrap()).unwrap();
        assert_eq!(row.data["value"]["snapshot_id"], "fixture-snapshot");
        for stage in [
            "project.full_snapshot",
            "global.full_snapshot",
            "project.transaction",
            "global.transaction",
            "source.restore_records",
            "workflow.compile",
        ] {
            assert!(report["spans"][stage].is_null(), "{report}");
        }
    }
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn a_project_with_broken_scheduling_reads_does_not_starve_other_projects() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let mut projects = [
            create(&workspace, "Broken scheduler fixture"),
            create(&workspace, "Healthy scheduler fixture"),
        ];
        projects.sort();
        let broken_quota = workspace
            .project_engine(Some(&projects[0]))
            .unwrap()
            .store
            .project_metadata()
            .unwrap()
            .concurrency as usize;
        workspace.global.set_concurrency(broken_quota).unwrap();
        let healthy = workspace.project_engine(Some(&projects[1])).unwrap();
        crate::test_runtime::queue_conversation(&healthy, &projects[1]);
        // Fault injection is confined to the disposable project database. It
        // sorts first, so an early-returning hints read would starve the other project.
        let path = devdesk_adapters::SqliteStore::project_path(root.path(), &projects[0])
            .unwrap()
            .join("project.sqlite3");
        let broken = rusqlite::Connection::open(path).unwrap();
        broken.execute_batch("DROP TABLE turns;").unwrap();
        // Until the broken project's count is known, all its writer slots
        // remain reserved; the scheduler must not over-admit globally.
        for _ in 0..3 {
            let _ = workspace.tick(|| false);
            let _ = workspace.background.drain(|| false);
        }
        assert_eq!(healthy.conversation_running().unwrap(), 0);
        workspace.global.set_concurrency(broken_quota + 1).unwrap();
        let mut diagnostics = None;
        for _ in 0..16 {
            if let Err(error) = workspace.tick(|| false) {
                diagnostics = Some(serde_json::to_value(error).unwrap());
            }
            let _ = workspace.background.drain(|| false);
            if healthy.conversation_running().unwrap() == 1 {
                break;
            }
        }
        assert_eq!(healthy.conversation_running().unwrap(), 1);
        let diagnostics = diagnostics.expect("the real SQL fault must still be reported");
        assert!(diagnostics.to_string().contains(&projects[0]));
        assert!(diagnostics.to_string().contains("read_scheduling_hints"));
        assert!(diagnostics.to_string().contains("turns"));
    }
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn scheduler_polls_each_writer_once_and_shares_available_quota() {
        struct CountingHarness(AtomicUsize);
        impl ports::Harness for CountingHarness {
            fn open_session(&self, request: &ports::SessionStart) -> Result<ports::SessionReceipt> {
                ports::Harness::open_session(&crate::test_runtime::IdleHarness, request)
            }
            fn dispatch_turn(&self, _: &ports::TurnDispatch) -> Result<()> {
                Ok(())
            }
            fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(vec![])
            }
        }
        let root = tempfile::tempdir().unwrap();
        let harness = Arc::new(CountingHarness(AtomicUsize::new(0)));
        let mut adapters = crate::test_runtime::adapters();
        adapters.harness = harness.clone();
        let workspace = Workspace::open_with_adapters(root.path(), adapters).unwrap();
        workspace.global.set_concurrency(3).unwrap();
        let first = create(&workspace, "First");
        let first = workspace.project_engine(Some(&first)).unwrap();
        let first_id = first.store.project_id().unwrap();
        crate::test_runtime::queue_conversation(&first, &first_id);
        workspace.tick_fixture(|| false).unwrap();
        assert_eq!(first.conversation_running().unwrap(), 1);
        harness.0.store(0, Ordering::SeqCst);
        // Existing writers are counted once. Poll the original writer and admit
        // another in the same round.
        crate::test_runtime::queue_conversation(&first, &first_id);
        workspace.tick_fixture(|| false).unwrap();
        assert_eq!(first.conversation_running().unwrap(), 2);
        assert_eq!(harness.0.load(Ordering::SeqCst), 1);
        harness.0.store(0, Ordering::SeqCst);
        // A slow first poll can consume the time budget. The next tick then
        // continues from the cursor and visits the other writer.
        for _ in 0..2 {
            workspace.tick_fixture(|| false).unwrap();
            if harness.0.load(Ordering::SeqCst) >= 2 {
                break;
            }
        }
        assert_eq!(harness.0.load(Ordering::SeqCst), 2);
        let second = create(&workspace, "Second");
        let second = workspace.project_engine(Some(&second)).unwrap();
        let second_id = second.store.project_id().unwrap();
        crate::test_runtime::queue_conversation(&second, &second_id);
        crate::test_runtime::queue_conversation(&second, &second_id);
        for _ in 0..8 {
            workspace.tick_fixture(|| false).unwrap();
            let total =
                first.conversation_running().unwrap() + second.conversation_running().unwrap();
            assert!(total <= 3);
            if total == 3 {
                break;
            }
        }
        assert!(first.conversation_running().unwrap() >= 1);
        assert!(second.conversation_running().unwrap() >= 1);
        assert_eq!(
            first.conversation_running().unwrap() + second.conversation_running().unwrap(),
            3
        );
        assert_eq!(
            [first, second]
                .iter()
                .map(|engine| engine
                    .store
                    .snapshot()
                    .unwrap()
                    .turns
                    .iter()
                    .filter(|turn| turn.status == TurnStatus::Queued)
                    .count())
                .sum::<usize>(),
            1
        );
    }
    #[test]
    fn workspace_reads_do_not_publish_directory_state_and_idle_ticks_repair_it() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let created=workspace.dispatch("project.create",json!({"command_id":"directory-project","payload":{"title":"Original directory title"}})).unwrap();
        let project = created["id"].as_str().unwrap();
        let engine = workspace.project_engine(Some(project)).unwrap();
        let current = engine.store.project_metadata().unwrap();
        engine
            .execute(
                "project.update",
                Command {
                    command_id: "background-title".into(),
                    target: Some(project.into()),
                    expected_revision: Some(current.revision),
                    payload: json!({"title":"Background authoritative title"}),
                },
            )
            .unwrap();
        let trace = performance::Trace::start();
        let value = workspace
            .dispatch("query.workspace", json!({"project_id":project}))
            .unwrap();
        let report = trace.finish();
        assert_eq!(
            value["active_project"]["title"],
            "Background authoritative title"
        );
        assert!(report["spans"]["directory.publish"].is_null(), "{report}");
        assert_eq!(
            workspace.global.project(project).unwrap().unwrap().title,
            "Original directory title"
        );
        workspace.tick_fixture(|| false).unwrap();
        assert_eq!(
            workspace.global.project(project).unwrap().unwrap().title,
            "Background authoritative title"
        );
    }
    pub(super) fn cmd(
        w: &Workspace,
        method: &str,
        scope: Option<&str>,
        target: Option<&str>,
        key: &str,
        payload: Value,
    ) -> Value {
        w.dispatch(
            method,
            json!({"project_id":scope,"command_id":key,"target":target,"payload":payload}),
        )
        .unwrap()
    }
    pub(super) fn create(w: &Workspace, title: &str) -> String {
        cmd(
            w,
            "project.create",
            None,
            None,
            &devdesk_core::id(),
            json!({"title":title}),
        )["id"]
            .as_str()
            .unwrap()
            .into()
    }
    pub(super) fn read_project(w: &Workspace, id: &str) -> Value {
        w.dispatch("query.workspace", json!({"project_id":id}))
            .unwrap()
    }

    #[test]
    fn runtime_registration_uses_finite_receipts_and_rejects_another_creation() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let registration = json!({"key":{"provider":"codex","version":"protocol-fixture","os":"linux","arch":"aarch64"},"artifact":{"kind":"oci_image","reference":format!("example.com/fixture/runtime@sha256:{}","a".repeat(64))},"source":"metadata fixture; not executed","license":"test"});
        let params =
            json!({"command_id":"register-fixture","expected_revision":0,"payload":registration});
        let trace = performance::Trace::start();
        let first = workspace
            .dispatch_with_receipt("runtime.register", params.clone(), None)
            .unwrap();
        let repeated = workspace
            .dispatch_with_receipt("runtime.register", params.clone(), None)
            .unwrap();
        let measurement = trace.finish();
        assert_eq!(first.value, repeated.value);
        assert_eq!(first.commit, repeated.commit);
        assert_eq!(first.commit.as_ref().unwrap()["versions"][0]["revision"], 1);
        for span in [
            "global.full_snapshot",
            "global.transaction",
            "project.full_snapshot",
            "catalog.gate_wait",
        ] {
            assert!(measurement["spans"][span].is_null(), "{measurement}");
        }
        let mut another = params.clone();
        another["command_id"] = json!("another-creation");
        assert_eq!(
            workspace
                .dispatch("runtime.register", another)
                .unwrap_err()
                .code,
            "revision_conflict"
        );
        let mut missing = params;
        missing["command_id"] = json!("missing");
        missing.as_object_mut().unwrap().remove("expected_revision");
        assert_eq!(
            workspace
                .dispatch("runtime.register", missing)
                .unwrap_err()
                .code,
            "precondition_required"
        );
    }

    #[test]
    fn execution_summaries_bypass_the_catalog_gate_and_legacy_project_writer() {
        use std::{sync::mpsc, time::Duration};
        let dir = tempfile::tempdir().unwrap();
        let workspace = Arc::new(
            Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap(),
        );
        let project = create(&workspace, "Read admission");
        let engine = workspace.project_engine(Some(&project)).unwrap();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let writer = std::thread::spawn(move || {
            engine.store.seed_fixture_state(None, &mut |_| {
                ready_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                Ok(Value::Null)
            })
        });
        ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let (result_tx, result_rx) = mpsc::channel();
        let reader_workspace = workspace.clone();
        let reader = std::thread::spawn(move || {
            let trace = performance::Trace::start();
            let summary = reader_workspace.dispatch(
                "query.orchestration_summary",
                json!({"project_id":project,"id":"missing"}),
            );
            let driver = reader_workspace.dispatch(
                "query.workflow_driver_summary",
                json!({"project_id":project,"id":"missing"}),
            );
            let decision = reader_workspace.dispatch(
                "query.orchestration_decision",
                json!({"project_id":project,"id":"missing"}),
            );
            let management = reader_workspace.dispatch(
                "query.workflow_management_summary",
                json!({"project_id":project,"id":"missing"}),
            );
            let progress = reader_workspace.dispatch(
                "query.workflow_progress",
                json!({"project_id":project,"id":"missing"}),
            );
            let execution = reader_workspace
                .dispatch("query.execution_workspace", json!({"project_id":project}));
            let metadata =
                reader_workspace.dispatch("query.workspace", json!({"project_id":project}));
            let hints = reader_workspace
                .project_engine(Some(&project))
                .unwrap()
                .store
                .scheduling_hints();
            result_tx
                .send((
                    summary,
                    driver,
                    decision,
                    management,
                    progress,
                    execution,
                    metadata,
                    hints,
                    trace.finish(),
                ))
                .unwrap();
        });
        // Test admission independently of the locks; this is not a latency benchmark.
        let result = result_rx.recv_timeout(Duration::from_secs(2));
        release_tx.send(()).unwrap();
        writer.join().unwrap().unwrap();
        reader.join().unwrap();
        let (summary, driver, decision, management, progress, execution, metadata, hints, trace) =
            result.expect("summary reads waited for a business lock");
        assert!(summary.unwrap()["record"].is_null());
        assert_eq!(driver.unwrap_err().code, "not_found");
        assert_eq!(decision.unwrap_err().code, "not_found");
        assert_eq!(management.unwrap_err().code, "not_found");
        assert_eq!(progress.unwrap_err().code, "not_found");
        assert_eq!(execution.unwrap()["kind"], "execution_workspace");
        assert_eq!(metadata.unwrap()["kind"], "workspace_metadata");
        assert_eq!(hints.unwrap().running_conversations, 0);
        for span in [
            "catalog.build",
            "catalog.gate_wait",
            "project.full_snapshot",
            "project.transaction",
            "source.restore_records",
            "source.restore_reference",
        ] {
            assert!(trace["spans"][span].is_null(), "{span}: {trace}");
        }
    }

    #[test]
    fn project_updates_reject_obsolete_or_unrecognized_execution_settings() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let project = create(&w, "Explicit Agent configuration");
        for payload in [
            json!({"runtime_preferences":{"default":{},"roles":[]}}),
            json!({"role_models":{}}),
        ] {
            assert!(w.dispatch("project.update",json!({"project_id":project,"command_id":id(),"target":project,"expected_revision":1,"payload":payload})).is_err());
        }
        let state = w
            .project_engine(Some(&project))
            .unwrap()
            .store
            .snapshot()
            .unwrap();
        assert_eq!(state.projects[0].revision, 1);
        assert!(
            json!(state.projects[0])
                .get("runtime_preferences")
                .is_none()
        );
    }

    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn switching_projects_isolates_state_artifacts_and_idempotency() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open(dir.path()).unwrap();
        let a = create(&w, "项目 A");
        let engine_a = w.project_engine(Some(&a)).unwrap();
        crate::test_runtime::configure_project(&engine_a, &a);
        let rev_a = engine_a.store.project_metadata().unwrap().revision;
        let doc_a = w
            .dispatch(
                "document.revise",
                json!({"project_id":a,"command_id":"same-doc-command","target":a,"expected_revision":rev_a,"payload":{"kind":"requirement","title":"A 需求","body":"项目 A 专属内容"}}),
            )
            .unwrap();
        let artifact = engine_a.store.snapshot().unwrap().artifacts[0].clone();
        let b = create(&w, "项目 B");
        let engine_b = w.project_engine(Some(&b)).unwrap();
        crate::test_runtime::configure_project(&engine_b, &b);
        let rev_b = engine_b.store.project_metadata().unwrap().revision;
        let doc_b = w
            .dispatch(
                "document.revise",
                json!({"project_id":b,"command_id":"same-doc-command","target":b,"expected_revision":rev_b,"payload":{"kind":"requirement","title":"B 需求","body":"项目 B 专属内容"}}),
            )
            .unwrap();
        assert_ne!(doc_a, doc_b);
        assert_ne!(engine_a.store.root(), engine_b.store.root());
        let view = w
            .dispatch("query.workspace", json!({"project_id":b}))
            .unwrap();
        assert_eq!(view["active_project_id"], b);
        assert_eq!(view["total_projects"], 2);
        let page = w
            .dispatch("query.workspace", json!({"project_id":b,"limit":1}))
            .unwrap();
        assert_eq!(page["projects"].as_array().unwrap().len(), 1);
        assert_eq!(page["projects"][0]["id"], a);
        assert_eq!(page["active_project"]["id"], b);
        assert!(
            engine_b
                .query("query.artifact", &json!({"id":artifact.id}), 4)
                .is_err()
        );
        assert_eq!(read_project(&w, &a)["active_project_id"], a);
        let rev_a2 = engine_a.store.project_metadata().unwrap().revision;
        w.dispatch("document.revise",json!({"project_id":a,"command_id":"independent-a","target":a,"expected_revision":rev_a2,"payload":{"kind":"requirement","title":"A 的独立请求","body":"独立内容"}})).unwrap();
        // Requests for A keep writing to A while another frontend reads B.
        let rev_a3 = engine_a.store.project_metadata().unwrap().revision;
        engine_a
            .execute(
                "document.revise",
                Command {
                    command_id: "in-flight-a".into(),
                    target: Some(a.clone()),
                    expected_revision: Some(rev_a3),
                    payload: json!({"kind":"requirement","title":"已绑定的 A 请求","body":"绑定内容"}),
                },
            )
            .unwrap();
        assert_eq!(engine_b.store.snapshot().unwrap().documents.len(), 1);
        read_project(&w, &a);
        assert_eq!(
            w.dispatch(
                "document.revise",
                json!({"project_id":a,"command_id":"same-doc-command","target":a,"expected_revision":rev_a,"payload":{"kind":"requirement","title":"A 需求","body":"项目 A 专属内容"}}),
            )
            .unwrap(),
            doc_a
        );
        assert_eq!(
            engine_a.artifacts.read(&artifact).unwrap(),
            "项目 A 专属内容".as_bytes()
        );
        assert_eq!(engine_a.store.snapshot().unwrap().projects.len(), 1);
        assert_eq!(
            w.dispatch("query.workspace", json!({})).unwrap()["documents"]
                .as_array()
                .map_or(0, Vec::len),
            0
        );
        assert_eq!(engine_a.store.snapshot().unwrap().documents.len(), 3);
    }
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn global_settings_definitions_and_project_routing_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open(dir.path()).unwrap();
        w.install_software_domain();
        let a = create(&w, "A");
        let old = w
            .global
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .find(|r| r.r#type == "skill")
            .unwrap()
            .clone();
        let b = create(&w, "B");
        let mut data = old.data.clone();
        data["body"] = json!("共享新修订");
        let new=w.dispatch("skill.revise",json!({"command_id":"global-definition","target":old.id,"expected_revision":old.revision,"payload":{"name":old.name,"data":data}})).unwrap();
        let versions = devdesk_core::settings::read(w.global.as_ref())
            .unwrap()
            .versions;
        let versions: Vec<_> = versions
            .into_iter()
            .filter(|v| v.resource.id == "global_concurrency")
            .collect();
        w.dispatch("settings.update", json!({"command_id":"set-limit","preconditions":versions,"payload":{"global_concurrency":3}})).unwrap();
        // Catalog propagation is eventual and maintenance is time bounded.
        // Wait for its observable result rather than assuming four busy ticks.
        let began = std::time::Instant::now();
        let a_state = loop {
            w.tick_fixture(|| false).unwrap();
            let state = w
                .project_engine(Some(&a))
                .unwrap()
                .store
                .snapshot()
                .unwrap();
            if state
                .definitions
                .iter()
                .any(|d| d.id == new["id"].as_str().unwrap())
            {
                break state;
            }
            assert!(
                began.elapsed() < std::time::Duration::from_secs(5),
                "global catalog publication did not reach project A"
            );
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        assert_eq!(
            a_state
                .definitions
                .iter()
                .find(|d| d.id == old.id)
                .unwrap()
                .body,
            old.data["body"].as_str().unwrap()
        );
        drop(w);
        let w = Workspace::open(dir.path()).unwrap();
        assert_eq!(read_project(&w, &a)["active_project_id"], a);
        assert_eq!(w.global.concurrency().unwrap(), 3);
        assert_eq!(
            w.dispatch("query.workspace", json!({})).unwrap()["total_projects"],
            2
        );
        read_project(&w, &b);
        assert!(
            w.project_engine(Some(&b))
                .unwrap()
                .store
                .snapshot()
                .unwrap()
                .definitions
                .iter()
                .any(|d| d.id == new["id"].as_str().unwrap())
        );
        assert!(!dir.path().join("runtime.json").exists());
        assert!(!dir.path().join("project.sqlite3").exists());
    }
    #[test]
    fn invalid_project_reads_preserve_other_projects_and_creation_resumes_reserved_identity() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open(dir.path()).unwrap();
        let a = create(&w, "A");
        let c = Command {
            command_id: "reserved".into(),
            target: None,
            expected_revision: None,
            payload: json!({"title":"恢复创建"}),
        };
        let reserved = w
            .global
            .reserve_project(&c, &devdesk_core::InvocationContext::human(None))
            .unwrap();
        drop(w);
        let w = Workspace::open(dir.path()).unwrap();
        assert_eq!(
            cmd(
                &w,
                "project.create",
                None,
                None,
                &c.command_id,
                c.payload.clone()
            )["id"],
            reserved
        );
        read_project(&w, &a);
        assert!(
            w.dispatch("query.workspace", json!({"project_id":devdesk_core::id()}))
                .is_err()
        );
        assert_eq!(read_project(&w, &a)["active_project_id"], a);
        let projects = dir.path().join("core/projects");
        let missing = projects.join(&reserved).join("project.sqlite3");
        std::fs::rename(&missing, missing.with_file_name("missing.sqlite3")).unwrap();
        assert_eq!(read_project(&w, &a)["active_project_id"], a);
        drop(w);
        assert!(Workspace::open(dir.path()).is_err());
        assert!(!missing.exists());
        assert!(projects.join(&a).join("project.sqlite3").is_file());
    }
}

#[cfg(test)]
mod adapter_injection_tests {
    use super::tests::{create, read_project};
    use super::*;
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn shutdown_during_tick_preserves_queued_work_and_cleans_up_the_started_writer() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        struct StopOnDispatch {
            stopping: AtomicBool,
            dispatched: AtomicUsize,
            stopped: AtomicUsize,
            cleaned: AtomicUsize,
        }
        impl ports::Harness for StopOnDispatch {
            fn open_session(&self, request: &ports::SessionStart) -> Result<ports::SessionReceipt> {
                ports::Harness::open_session(&crate::test_runtime::IdleHarness, request)
            }
            fn dispatch_turn(&self, _: &ports::TurnDispatch) -> Result<()> {
                self.dispatched.fetch_add(1, Ordering::SeqCst);
                self.stopping.store(true, Ordering::SeqCst);
                Ok(())
            }
            fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
                Ok(vec![])
            }
            fn stop_session(
                &self,
                _: &Session,
                execution: &RuntimeExecution,
            ) -> Result<ports::WorkerStop> {
                self.stopped.fetch_add(1, Ordering::SeqCst);
                Ok(ports::WorkerStop {
                    operation_id: execution.operation_id.clone(),
                    writer_revoked: true,
                    mode: "shutdown-test".into(),
                    requires_successor: true,
                })
            }
            fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
                self.cleaned.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
            fn session_log(&self, _: &RuntimeExecution) -> Result<Option<String>> {
                Ok(Some("synthetic shutdown protocol".into()))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let harness = Arc::new(StopOnDispatch {
            stopping: AtomicBool::new(false),
            dispatched: AtomicUsize::new(0),
            stopped: AtomicUsize::new(0),
            cleaned: AtomicUsize::new(0),
        });
        let mut providers = crate::test_runtime::adapters();
        providers.harness = harness.clone();
        let w = Workspace::open_with_adapters(dir.path(), providers).unwrap();
        let mut engines = vec![];
        for title in ["A", "B"] {
            let pid = create(&w, title);
            let engine = w.project_engine(Some(&pid)).unwrap();
            crate::test_runtime::queue_conversation(&engine, &pid);
            engines.push(engine);
        }
        harness.stopping.store(true, Ordering::SeqCst);
        w.tick_fixture(|| harness.stopping.load(Ordering::SeqCst))
            .unwrap();
        assert_eq!(harness.dispatched.load(Ordering::SeqCst), 0);
        harness.stopping.store(false, Ordering::SeqCst);
        w.background.stopped.store(false, Ordering::Release);
        w.tick_fixture(|| harness.stopping.load(Ordering::SeqCst))
            .unwrap();
        let dispatched = harness.dispatched.load(Ordering::SeqCst);
        assert!((1..=2).contains(&dispatched));
        w.stop_owned_runtime().unwrap();
        assert_eq!(harness.stopped.load(Ordering::SeqCst), dispatched);
        assert_eq!(harness.cleaned.load(Ordering::SeqCst), dispatched);
        let states: Vec<_> = engines
            .iter()
            .map(|e| e.store.snapshot().unwrap())
            .collect();
        assert_eq!(
            states
                .iter()
                .filter(|s| s.turns[0].status == TurnStatus::Queued)
                .count(),
            2 - dispatched
        );
        let started = states.iter().find(|s| !s.executions.is_empty()).unwrap();
        assert_eq!(started.turns[0].status, TurnStatus::NeedsReconciliation);
        assert!(started.executions[0].writer_revoked);
        assert_eq!(started.executions[0].status, Status::Released);
        assert!(
            started
                .artifacts
                .iter()
                .any(|artifact| Some(&artifact.id)
                    == started.executions[0].protocol_artifact.as_ref())
        );
    }
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn bounded_scheduler_rounds_rotate_across_more_than_one_project_budget() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let settings = w.dispatch("query.settings", json!({})).unwrap();
        let guard = settings["versions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|guard| guard["resource"]["id"] == "global_concurrency")
            .unwrap();
        w.dispatch("settings.update",json!({"command_id":"scheduler-quota","preconditions":[guard],"payload":{"global_concurrency":32}})).unwrap();
        let mut engines = Vec::new();
        for n in 0..12 {
            let pid = create(&w, &format!("Scheduler project {n}"));
            let engine = w.project_engine(Some(&pid)).unwrap();
            crate::test_runtime::queue_conversation(&engine, &pid);
            engines.push(engine);
        }
        // A round has at most eight project visits and a time budget checked
        // between project stages. All twelve must progress over later rounds.
        w.tick_fixture(|| false).unwrap();
        let started = engines
            .iter()
            .filter(|engine| engine.conversation_running().unwrap() > 0)
            .count();
        assert!(started > 0 && started <= 8, "{started}");
        for _ in 0..24 {
            if engines
                .iter()
                .all(|engine| engine.conversation_running().unwrap() > 0)
            {
                break;
            }
            w.tick_fixture(|| false).unwrap();
        }
        assert!(
            engines
                .iter()
                .all(|engine| engine.conversation_running().unwrap() > 0),
            "scheduler facts: {:?}",
            engines
                .iter()
                .map(|engine| {
                    let s = engine.store.snapshot().unwrap();
                    (
                        engine.store.project_id(),
                        s.turns
                            .iter()
                            .map(|t| (t.status, t.revision))
                            .collect::<Vec<_>>(),
                        s.executions
                            .iter()
                            .map(|e| (e.status, e.writer_revoked))
                            .collect::<Vec<_>>(),
                        engine.store.scheduling_hints().unwrap(),
                    )
                })
                .collect::<Vec<_>>()
        );
        assert!(w.scheduler_next.load(Ordering::Relaxed) > 0);
        // IdleHarness is a test-only protocol port; no native worker was started.
    }
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn injected_providers_are_shared_after_opening_another_project() {
        let dir = tempfile::tempdir().unwrap();
        let providers = crate::test_runtime::adapters();
        let harness = providers.harness.clone();
        let w = Workspace::open_with_adapters(dir.path(), providers).unwrap();
        let mut engines = vec![];
        for title in ["A", "B"] {
            let pid = w
                .dispatch(
                    "project.create",
                    json!({"command_id":id(),"payload":{"title":title}}),
                )
                .unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string();
            let e = w.project_engine(Some(&pid)).unwrap();
            let (_, tid) = crate::test_runtime::queue_conversation(&e, &pid);
            for _ in 0..4 {
                if e.conversation_running().unwrap() > 0 {
                    break;
                }
                w.tick_fixture(|| false).unwrap();
            }
            assert!(e.store.snapshot().unwrap().turns.iter().any(|t| t.id == tid
                && [TurnStatus::Dispatching, TurnStatus::Running].contains(&t.status)));
            engines.push(e);
        }
        for e in engines {
            assert!(Arc::ptr_eq(&e.harness, &harness));
        }
    }
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn switching_keeps_inactive_native_conversation_and_shared_quota() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        w.global.set_concurrency(1).unwrap();
        let mut engines = vec![];
        for title in ["A", "B"] {
            let pid = w
                .dispatch(
                    "project.create",
                    json!({"command_id":id(),"payload":{"title":title}}),
                )
                .unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string();
            let e = w.project_engine(Some(&pid)).unwrap();
            crate::test_runtime::queue_conversation(&e, &pid);
            w.tick_fixture(|| false).unwrap();
            engines.push(e);
        }
        assert_eq!(engines[0].conversation_running().unwrap(), 1);
        assert_eq!(engines[1].conversation_running().unwrap(), 0);
        assert_eq!(
            engines[1].store.snapshot().unwrap().turns[0].status,
            TurnStatus::Queued
        );
    }
    #[test]
    fn project_owned_role_has_one_global_history_and_multiple_project_visibility() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let one = create(&w, "One");
        let two = create(&w, "Two");
        let other = create(&w, "Other");
        let role=w.dispatch("role.create",json!({"command_id":id(),"payload":{"name":"Shared specialist","scope":format!("project:{one}"),"data":{"instructions":"# Shared duty","visibility":{"kind":"projects","project_ids":[one,two]}}}})).unwrap();
        for pid in [&one, &two, &other] {
            read_project(&w, pid);
            let roles = w
                .dispatch(
                    "query.roles",
                    json!({"local":true,"project_id":pid,"limit":100}),
                )
                .unwrap();
            assert_eq!(
                roles["records"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["id"] == role["id"]),
                pid != &other
            );
        }
        let revised=w.dispatch("role.revise",json!({"command_id":id(),"target":role["id"],"expected_revision":role["revision"],"payload":{"name":"Narrowed specialist","data":{"instructions":"# Shared duty v2","visibility":{"kind":"projects","project_ids":[one]}}}})).unwrap();
        read_project(&w, &two);
        let roles = w
            .dispatch(
                "query.roles",
                json!({"local":true,"project_id":two,"include_history":true,"limit":100}),
            )
            .unwrap();
        assert!(
            roles["records"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["definition_id"] == role["definition_id"])
        );
        let global = w.global.snapshot().unwrap();
        assert_eq!(
            global
                .governance
                .iter()
                .filter(|r| r.r#type == "role" && json!(r.definition_id) == role["definition_id"])
                .count(),
            2
        );
        assert_eq!(
            global
                .configuration(revised["id"].as_str().unwrap())
                .unwrap()
                .scope,
            Scope::project(one)
        );
    }
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn composition_preserves_separate_harness_and_sandbox_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        w.install_software_domain();
        let pid = create(&w, "Permission references");
        let create_resource = |method: &str, payload: Value| {
            w.dispatch(method, json!({"command_id":id(),"payload":payload}))
                .unwrap()
        };
        let harness = create_resource(
            "harness.create",
            json!({"name":"Explicit pinned Harness","model_providers":["builtin-model-provider-openai:1"],"data":w.project_engine(Some(&pid)).unwrap().store.snapshot().unwrap().configuration("builtin-harness-codex-managed:2").unwrap().data}),
        );
        let capability = create_resource(
            "capability.create",
            json!({"name":"Explicit capability","model_ref":DEFAULT_MODEL_ID,"harness_ref":harness["id"],"tools":[DEFAULT_NATIVE_TOOL_ID],"skills":[],"data":{}}),
        );
        let agent = create_resource(
            "agent.create",
            json!({"name":"Permission pair","role_ref":default_role_id("analyst"),"capability_ref":capability["id"],"data":{}}),
        );
        let e = w.project_engine(Some(&pid)).unwrap();
        w.sync_configuration(&e).unwrap();
        let mut command = Command {
            command_id: id(),
            target: Some(pid),
            expected_revision: Some(1),
            payload: json!({"agent":agent["id"]}),
        };
        e.resolve_session_composition(
            &crate::test_runtime::ResourceFixture {
                store: w.global.as_ref(),
            },
            &mut command,
        )
        .unwrap();
        assert!(command.payload.get("permission_overrides").is_none());
        let state = e.store.snapshot().unwrap();
        state.resolve_agent(agent["id"].as_str().unwrap()).unwrap();
        assert!(permission_selection(&state).ok().is_some());
    }
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn role_revisions_do_not_change_agents_pinned_to_the_previous_source() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        w.install_software_domain();
        let one = create(&w, "Visible");
        let two = create(&w, "Frozen");
        let e = w.project_engine(Some(&two)).unwrap();
        crate::test_runtime::configure_project(&e, &two);
        let rev_two = e.store.project_metadata().unwrap().revision;
        let defaults = w
            .dispatch("query.configuration_defaults", json!({"project_id":two}))
            .unwrap();
        w.dispatch(
            "workflow.start",
            json!({"project_id":two,"command_id":"frozen-workflow","target":two,"expected_revision":rev_two,"payload":{"workflow_ref":defaults["workflow_ref"],"role_agent_bindings":defaults["role_agent_bindings"]}}),
        )
        .unwrap();
        let fid = two.as_str();
        let frozen = json!(e.store.snapshot().unwrap().frozen_test_plan(fid).unwrap());
        w.dispatch("role.revise",json!({"command_id":id(),"target":default_role_id("analyst"),"expected_revision":1,"payload":{"name":"Narrow analyst","data":{"instructions":"# Narrow responsibility","visibility":{"kind":"projects","project_ids":[one]}}}})).unwrap();
        w.sync_configuration(&e).unwrap();
        assert_eq!(e.project_configuration_status().unwrap()["ready"], true);
        let mut command = Command {
            command_id: id(),
            target: Some(two.clone()),
            expected_revision: Some(2),
            payload: json!({"agent":default_configured_agent_id("analyst")}),
        };
        assert!(
            e.resolve_session_composition(
                &crate::test_runtime::ResourceFixture {
                    store: w.global.as_ref(),
                },
                &mut command,
            )
            .inspect_err(|error| eprintln!("compose failed: {error:?}"))
            .is_ok()
        );
        let payload = json!({"name":"Continuation instance","scope":format!("project:{two}"),"agent_revision_id":default_configured_agent_id("analyst")});
        assert!(
            e.execute(
                "agent.instance.create",
                Command {
                    command_id: id(),
                    target: None,
                    expected_revision: None,
                    payload: payload.clone()
                }
            )
            .is_ok()
        );
        let mut payload = payload;
        payload["frozen_feature_id"] = json!(fid);
        let error = e
            .execute(
                "agent.instance.create",
                Command {
                    command_id: id(),
                    target: None,
                    expected_revision: None,
                    payload,
                },
            )
            .unwrap_err();
        assert!(error.message.contains("冻结"), "{error}");
        assert_eq!(
            json!(e.store.snapshot().unwrap().frozen_test_plan(fid).unwrap()),
            frozen
        );
    }
}

#[cfg(test)]
mod global_discussion_tests {
    use super::*;
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn discussion_open_resolves_an_instance_from_the_agent_definition() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        workspace.install_software_domain();
        let engine = workspace.initialize_global_discussion().unwrap();
        let epoch = workspace.domain_packages().unwrap().active_epoch().unwrap();
        let (catalog, _, _) = workspace.configuration_bundle(epoch).unwrap();
        let agent = default_configured_agent_id("analyst");
        engine
            .import_discussion_agent_revision(&catalog, &agent)
            .unwrap();
        let resources = crate::test_runtime::ResourceFixture {
            store: engine.store.as_ref(),
        };
        let open = |force_new: bool| {
            engine
                .open_prepared_session(
                    &resources,
                    Command {
                        command_id: id(),
                        target: Some("global".into()),
                        expected_revision: Some(0),
                        payload: json!({"agent":agent,"force_new":force_new}),
                    },
                )
                .unwrap()
        };
        let first = open(false);
        assert_eq!(open(false)["id"], first["id"]);
        let next = open(true);
        assert_ne!(first["id"], next["id"]);
        let before = engine
            .query("query.session", &json!({"id":first["id"]}), 1)
            .unwrap();
        let after = engine
            .query("query.session", &json!({"id":next["id"]}), 1)
            .unwrap();
        assert_eq!(before["session"]["agent"], agent);
        let instance = &before["agent_instance_id"];
        assert!(instance.is_string());
        assert_eq!(after["agent_instance_id"], *instance);
    }

    #[test]
    fn dataset_discussions_are_separate_from_project_selection_and_require_an_unambiguous_scope() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let empty = w
            .dispatch(
                "query.sessions",
                json!({"scope":"global","owner_id":"global"}),
            )
            .unwrap();
        assert_eq!(empty["total"], 0);
        assert!(w.project_engine(None).is_err());
        assert!(
            SqliteStore::read_global_discussion_snapshot(root.path())
                .unwrap()
                .projects
                .is_empty()
        );
        let project = w
            .dispatch(
                "project.create",
                json!({"command_id":id(),"payload":{"title":"Separate selection"}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        w.dispatch("query.sessions", json!({"scope":"global"}))
            .unwrap();
        assert_eq!(
            w.project_engine(Some(&project)).unwrap().store.project_id(),
            Some(project.clone())
        );
        assert!(
            w.dispatch(
                "query.sessions",
                json!({"scope":"global","project_id":project})
            )
            .is_err()
        );
    }
}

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
            global,
            data_parent: root.to_owned(),
            domains: Default::default(),
            configuration,
            reset_publication: Mutex::new(()),
            domain_project_open: Mutex::new(()),
            work_experience_publication: Mutex::new(()),
            domain_sources_adopted: Mutex::new(None),
            codex_auth: devdesk_adapters::codex_auth::CodexAuthentication::new(root)?,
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
        }))
    }
}
