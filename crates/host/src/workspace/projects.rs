use super::*;

struct MaterialProjects(Arc<std::sync::OnceLock<std::sync::Weak<Workspace>>>);

impl MaterialProjects {
    fn workspace(&self) -> Result<Arc<Workspace>> {
        self.0
            .get()
            .and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| err("permission_denied", "材料来源项目不可用"))
    }
}

impl ports::MaterialProjects for MaterialProjects {
    fn domain(&self, project: &str) -> Result<Option<Id>> {
        let w = self.workspace()?;
        w.domains
            .get()
            .map(|packages| {
                Ok(packages
                    .as_ref()
                    .map_err(Clone::clone)?
                    .project_package_namespace(project)?
                    .map(|namespace| namespace.trim_end_matches('.').to_owned()))
            })
            .transpose()
            .map(Option::flatten)
    }
    fn open(&self, project: &str) -> Result<Arc<Engine>> {
        let w = self.workspace()?;
        if project == GLOBAL_DISCUSSION_NAMESPACE {
            return w.initialize_global_discussion();
        }
        w.require_listed_project(project)?;
        if let Some(packages) = w.domains.get() {
            require(
                packages
                    .as_ref()
                    .map_err(Clone::clone)?
                    .permits_project(project)?,
                "材料来源项目已停用",
            )?;
        }
        w.project_engine(Some(project))
    }
}

struct InProcess {
    local: Arc<std::sync::OnceLock<std::sync::Weak<Workspace>>>,
    here: Id,
    there: Id,
}
impl peer_transport::PeerTransport for InProcess {
    fn hosts(&self) -> [Id; 2] {
        [
            format!("project/{}", self.here),
            format!("project/{}", self.there),
        ]
    }
    fn exchange(
        &self,
        request: &peer_transport::Packet,
    ) -> Result<peer_transport::Acknowledgement> {
        require(
            request.project_id == self.there && self.here != self.there,
            "通信项目绑定不一致",
        )?;
        let workspace = self
            .local
            .get()
            .and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| err("peer_disabled", "项目通信未就绪"))?;
        let copy = serde_json::from_value(json!(request))
            .map_err(|_| err("invalid_params", "通信载荷无效"))?;
        workspace.receive_project_packet(&self.hosts()[0], copy)
    }
}

impl Workspace {
    pub(crate) fn bind_peer_assignments(&self, app: &Arc<crate::App>) {
        let weak = Arc::downgrade(app);
        let directory = self
            .adapters
            .service::<ports::CapabilityDirectory>()
            .expect("capability directory");
        let _ = directory.0.set(Box::new(move |call| {
            let app = weak
                .upgrade()
                .ok_or_else(|| err("blocked", "Host 已关闭"))?;
            crate::assistant::invoke(&app, call)
        }));
        let host = Arc::downgrade(app);
        let assignments = self
            .adapters
            .service::<ports::PeerAssignments>()
            .expect("peer service");
        let _ = assignments.0.set(Box::new(move |actor| {
            host.upgrade()
                .ok_or_else(|| err("permission_denied", "Host 已关闭"))?
                .sessions
                .check_peer_assignment(actor)
        }));
    }
    pub(crate) fn domain_packages(&self) -> Result<&Arc<domain_packages::DomainPackages>> {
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

    pub(crate) fn project_visibility(
        &self,
        domain_epoch: Option<u64>,
    ) -> Result<Option<domain_packages::ProjectVisibility>> {
        self.domains
            .get()
            .map(|packages| {
                let mut visibility = packages
                    .as_ref()
                    .map_err(Clone::clone)?
                    .project_visibility(None, domain_epoch)?;
                if domain_epoch.is_some() {
                    let opened = self.opened.lock().unwrap();
                    visibility.retain_open_domain_projects(|id| opened.contains_key(id));
                }
                Ok(visibility)
            })
            .transpose()
    }

    pub(crate) fn with_public_project<T>(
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

    pub(crate) fn require_listed_project(&self, project: &str) -> Result<()> {
        if self.global.project_removed(project)? {
            return Err(err("not_found", "连接项目已移除，请重新打开项目"));
        }
        Ok(())
    }
    pub fn open(base: &Path) -> Result<Arc<Self>> {
        let core = core_data_root(base)?;
        let adapters = crate::composition::execution_adapters(&core)?;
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

    /// The whole data root of a Host, with another provider behind it.
    #[cfg(all(test, feature = "builtin-engineering"))]
    pub fn open_data_root(data: &Path, adapters: ports::ExecutionAdapters) -> Result<Arc<Self>> {
        Self::open_core(&data.join("core"), data, adapters)
    }

    pub(super) fn open_core(
        root: &Path,
        data_parent: &Path,
        adapters: ports::ExecutionAdapters,
    ) -> Result<Arc<Self>> {
        let adapters = adapters.with_service(Arc::new(ports::PeerAssignments::default()));
        let mut transports = Vec::new();
        let mut routes = peer_transport::PeerRoutes::default();
        if let Some(paths) = std::env::var_os("DEVDESK_PEER_LINK") {
            use peer_transport::PeerTransport;
            let mut identity = None;
            for path in std::env::split_paths(&paths) {
                let link = peer_link::Endpoint::open(&path)?;
                let [here, peer] = link.hosts();
                require(
                    identity.as_ref().is_none_or(|id| id == &here)
                        && !routes.0.contains_key(&peer)
                        && routes.0.len() < 32,
                    "每个 Host 使用单一本地身份、每个对端只能配置一条链路，最多 32 条",
                )?;
                identity = Some(here);
                routes
                    .0
                    .insert(peer, Arc::new(peer_transport::PeerLink(link.clone())));
                transports.push(link);
            }
        }
        let adapters = if transports.is_empty() {
            adapters
        } else {
            adapters.with_service(Arc::new(routes))
        };
        let local = Arc::new(std::sync::OnceLock::new());
        let adapters = adapters.with_service(Arc::new(ports::CapabilityDirectory::default()));
        let adapters = adapters.with_service(Arc::new(ports::MaterialDirectory::new(
            MaterialProjects(local.clone()),
        )));
        let peers = local.clone();
        let adapters = adapters.with_service(Arc::new(peer_transport::ProjectRoutes(Arc::new(
            move |here, there| {
                Arc::new(peer_transport::PeerLink(Arc::new(InProcess {
                    local: peers.clone(),
                    here: here.to_owned(),
                    there: there.to_owned(),
                })))
            },
        ))));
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
        crate::composition::register_builtin_extensions();
        let codex_auth = codex_auth::CodexAuthentication::new(root)?;
        let claude_auth = claude_auth::ClaudeAuthentication::new(root)?;
        let workspace = Arc::new_cyclic(|this| Self {
            this: this.clone(),
            data_parent: data_parent.to_owned(),
            codex_auth,
            claude_auth,
            global,
            domains: Default::default(),
            configuration,
            reset_publication: Mutex::new(()),
            domain_project_open: Mutex::new(()),
            work_experience_publication: Mutex::new(()),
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
            drain: Default::default(),
            delegations: Default::default(),
        });
        local
            .set(Arc::downgrade(&workspace))
            .map_err(|_| err("storage", "项目通信已经绑定"))?;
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
            for (domain_id, epoch) in packages.enabled_domain_epochs()? {
                workspace.discover_domain_projects(Some(&domain_id), epoch)?;
            }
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
        for transport in transports {
            let local = Arc::downgrade(&workspace);
            transport.listen(move |source, request| {
                let w = local
                    .upgrade()
                    .ok_or_else(|| err("peer_disabled", "Host 已停止"))?;
                w.receive_project_packet(source, request)
            })?;
        }
        Ok(workspace)
    }
    fn receive_project_packet(
        &self,
        source: &str,
        request: peer_transport::Packet,
    ) -> Result<peer_transport::Acknowledgement> {
        let project = &request.project_id;
        self.require_listed_project(project)?;
        let engine = self.project_engine(Some(project))?;
        if let Some(packages) = self.domains.get() {
            require(
                packages
                    .as_ref()
                    .map_err(Clone::clone)?
                    .permits_project(project)?,
                "通信项目已停用",
            )?;
        }
        self.sync_configuration(&engine)?;
        engine.receive_peer_packet(source, request)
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
    pub(super) fn sync_configuration(&self, e: &Engine) -> Result<()> {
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
    pub(super) fn publish_new_project(&self, engine: &Engine) -> Result<()> {
        let _publication = self
            .reset_publication
            .lock()
            .map_err(|e| err("storage", e.to_string()))?;
        self.sync_configuration(engine)?;
        self.global
            .publish_project(&engine.store.project_metadata()?)
    }

    pub(super) fn reconcile_project_summary(
        &self,
        engine: &Engine,
        project: &Project,
    ) -> Result<()> {
        if self.global.project(&project.id)?.is_none() {
            return self.publish_new_project(engine);
        }
        self.global.publish_project(project)
    }

    fn create_project_metadata(
        &self,
        origin: RequestOrigin<'_>,
        engine: &Engine,
        command: &Command,
    ) -> Result<Value> {
        self.sync_configuration(engine)?;
        let settings = devdesk_core::settings::read(self.global.as_ref())?;
        devdesk_core::project_creation::create_with_concurrency(
            engine.store.as_ref(),
            command,
            &origin.context(engine.store.project_id())?,
            settings.default_project_concurrency,
        )
        .map(|receipt| receipt.result)
    }

    pub(crate) fn create_project(
        &self,
        origin: RequestOrigin<'_>,
        command: Command,
        prepare: impl FnOnce(&str) -> Result<()>,
    ) -> Result<Value> {
        let id = self
            .global
            .reserve_project(&command, &origin.context(None)?)?;
        prepare(&id)?;
        let engine = self.load_project(&id, true)?;
        let result = self.create_project_metadata(origin, &engine, &command)?;
        self.publish_new_project(&engine)?;
        Ok(result)
    }

    pub(crate) fn domain_project_package_change_blocked(&self, project: &str) -> Result<bool> {
        let activity = self.domain_project_activity(project, "domain_project_busy")?;
        // Removing a project hides its reconciliation controls. Its idle
        // connection review can wait until reopening.
        Ok(activity["package_change_blocked"] == true
            || (activity["connection_review"] == true && !self.global.project_removed(project)?))
    }

    /// Whether removing the project would hide work in flight: a running root workflow, or
    /// a repository operation that is runnable or waits for reconciliation. An idle connection
    /// review can wait until the project is opened again.
    pub(crate) fn domain_project_removal_blocked(&self, project: &str) -> Result<bool> {
        Ok(
            self.domain_project_activity(project, "domain_project_busy")?["active_when_removed"]
                == true,
        )
    }

    pub(crate) fn domain_project_has_running_workflow(&self, project: &str) -> Result<bool> {
        Ok(
            self.domain_project_activity(project, "domain_project_running_workflow")?["active"]
                == true,
        )
    }

    pub(super) fn domain_project_activity(&self, project: &str, kind: &str) -> Result<Value> {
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

    pub(super) fn load_project(&self, id: &str, creating: bool) -> Result<Arc<Engine>> {
        let mode = if creating {
            ProjectOpen::Create
        } else {
            ProjectOpen::Reopen
        };
        self.load_project_with_mode(id, mode)
    }

    pub(super) fn reopen_registered_project(&self, id: &str) -> Result<()> {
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

    pub(crate) fn prefetch_feature_cache(&self, engine: &Arc<Engine>, feature: &str) {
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

    pub(crate) fn reopen_available_domain_projects(&self, projects: Vec<Id>) -> Result<()> {
        for project in projects {
            match self.reopen_registered_project(&project) {
                Err(error) if error.code == domain_packages::DOMAIN_STORAGE_UNAVAILABLE => {}
                result => result?,
            }
        }
        Ok(())
    }

    pub(crate) fn discover_domain_projects(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
    ) -> Result<()> {
        let packages = self.domain_packages()?;
        packages.with_configured_storage(domain_id, epoch, |digest, root| {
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

    pub(super) fn load_project_with_mode(
        &self,
        id: &str,
        mode: ProjectOpen,
    ) -> Result<Arc<Engine>> {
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
    pub(crate) fn load_copied_project(&self, project: &devdesk_domain::Project) -> Result<Value> {
        self.global.reserve_copied_project(project)?;
        let engine = self.load_project_with_mode(&project.id, ProjectOpen::AdoptCopy)?;
        Ok(json!(engine.store.project_metadata()?))
    }

    pub(crate) fn open_registered_domain_project(&self, id: &str) -> Result<Arc<Engine>> {
        // The caller already holds a domain lease. Load the recovered project
        // without trying to read the lease again to evaluate pending workflows.
        self.load_project_with_mode(id, ProjectOpen::AdoptCopy)
    }

    pub(super) fn initialize_project(&self, id: &str, mode: ProjectOpen) -> Result<Arc<Engine>> {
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
        crate::materials::recover(&e, id)?;
        if let Some(packages) = self.domains.get() {
            e.domain_reader = Some(Arc::new(crate::domains::ProjectReader {
                workspace: self.this.clone(),
                packages: packages.as_ref().map_err(Clone::clone)?.clone(),
                store: e.store.clone(),
            }));
        }
        let e = Arc::new(e);
        e.store.subscribe_scheduler(self.background.wake.listener());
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
        if mode != ProjectOpen::Create {
            // The observer reports its own trouble and never keeps a project closed.
            if let Err(error) = e.begin_observing() {
                eprintln!("improvement observer: {} {}", error.code, error.message);
            }
        }
        e.bootstrap()?;
        e.initialize_permission_bindings(|state| {
            permission_profiles::refresh_active_bindings(state, &Scope::project(id))
        })?;
        crate::domains::permit_extension_sandboxes(&e)?;
        e.recover_tool_receipts()?;
        if mode == ProjectOpen::Reopen {
            // First, so that a manager woken for this build finds these calls ended.
            e.settle_refused_calls()?;
            e.wake_managers_after_update()?;
        }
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

    pub(crate) fn purge_local_work(&self, project: &str, plan: &Value) -> Result<()> {
        {
            let _publication = self
                .work_experience_publication
                .lock()
                .map_err(|error| err("storage", error.to_string()))?;
            self.global
                .purge_work_experience(project, &plan["experiences"])?;
        }
        let host_root = PathBuf::from(self.global.root());
        if let Some(uploads) = plan["uploads"]
            .as_array()
            .filter(|uploads| !uploads.is_empty())
        {
            crate::materials::purge_uploads(
                &SqliteStore::project_path(&host_root, project)?,
                project,
                uploads,
            )?;
        }
        let ctx = self
            .configuration
            .extension_context_with_host_root(Some(project), &host_root);
        devdesk_core::on_extension_entity_purge(&ctx, plan)
    }
}
