//! Capture committed configuration views once; never synchronize or restore engineering history on a directory read.
use super::*;

pub(super) fn directory_query(method: &str) -> bool {
    matches!(
        method,
        "query.configurations"
            | "query.configuration_index"
            | "query.configuration_records"
            | "query.configuration_usage"
            | "query.configuration_references"
            | "query.configuration_graph"
            | "query.standard"
            | "query.project_standard_preview"
            | "query.roles"
            | "query.capabilities"
            | "query.workflows"
            | "query.workflow"
            | "query.workflow_draft"
            | "query.workflow_requirements"
            | "query.workflow_task_preview"
            | "query.agent_revision"
            | "query.agent_instances"
            | "query.standard_catalog"
            | "query.configuration_defaults"
            | "query.project_configuration"
            | "query.integrations"
            | "query.integration_bindings"
            | "query.permission_resources"
            | "query.template_catalog"
    )
}

impl Workspace {
    pub(super) fn visit_project_catalogs(
        &self,
        mut visit: impl FnMut(&Project, &ConfigurationCatalogSnapshot) -> Result<()>,
    ) -> Result<()> {
        let root = PathBuf::from(self.global.root());
        let mut offset = 0;
        loop {
            crate::check_read_cancelled()?;
            let (projects, total) = self.global.projects(offset, 100)?;
            for project in &projects {
                crate::check_read_cancelled()?;
                if self.global.removed_project_missing(&project.id)? {
                    continue;
                }
                let catalog = SqliteStore::read_project_catalog(&root, &project.id)?;
                visit(project, &catalog)?;
            }
            offset += projects.len();
            if offset >= total || projects.is_empty() {
                return Ok(());
            }
        }
    }

    pub(super) fn configuration_bundle(
        &self,
        domain_epoch: Option<u64>,
    ) -> Result<(Arc<ConfigurationCatalogSnapshot>, String, Value)> {
        let global = self.global.configuration_snapshot()?;
        let (visibility, domain_sources) = if let Some(packages) = self.domains.get() {
            let (visibility, sources) = packages
                .as_ref()
                .map_err(Clone::clone)?
                .configuration_scope(None, domain_epoch)?;
            (Some(visibility), sources)
        } else {
            (None, None)
        };
        let engines: Vec<_> = self
            .opened
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, _)| id.as_str() != GLOBAL_DISCUSSION_NAMESPACE)
            .filter(|(id, _)| visibility.as_ref().is_none_or(|scope| scope.includes(id)))
            .map(|(id, e)| (id.clone(), e.clone()))
            .collect();
        let mut projects = vec![];
        let mut clocks = vec![];
        for (id, engine) in engines {
            let catalog = engine.store.configuration_snapshot()?;
            clocks.push((id, catalog.revision));
            projects.push(catalog);
        }
        let active_digest = visibility
            .as_ref()
            .and_then(|scope| scope.active_digest.as_deref());
        let clock = configuration_hash(&(active_digest, &clocks));
        let source_epochs = json!(
            clocks
                .iter()
                .cloned()
                .collect::<std::collections::BTreeMap<_, _>>()
        );
        let key = format!("directory:{}:{clock}", global.revision);
        if let Some((_, snapshot)) = self
            .configuration_views
            .lock()
            .unwrap()
            .iter()
            .find(|(k, _)| k == &key)
        {
            return Ok((snapshot.clone(), clock, source_epochs));
        }
        let snapshot = if projects.is_empty()
            && visibility.is_none()
            && domain_sources
                .as_ref()
                .is_none_or(|catalog| catalog.records.is_empty())
        {
            global
        } else {
            // A copy of a domain's source that the global catalog adopted shows only
            // while the active domain provides it.
            let package_ids = match self.domains.get() {
                Some(packages) => packages.as_ref().map_err(Clone::clone)?.package_ids()?,
                None => Vec::new(),
            };
            let mut view = compose_configuration_directory(
                &global,
                domain_sources
                    .as_ref()
                    .map_or(&[], |catalog| catalog.records.as_ref()),
                domain_sources.as_ref().map(|catalog| &catalog.defaults),
                &projects,
                |project| {
                    visibility
                        .as_ref()
                        .is_none_or(|scope| scope.includes(project))
                },
                |record| domain_packages::is_domain_record(record, &package_ids),
            )?;
            if let Some(sources) = domain_sources {
                view = view
                    .with_domain_namespace(sources.namespace)
                    .with_automation_sources(sources.automation);
            }
            Arc::new(view)
        };
        self.retain_configuration_view(key, snapshot.clone())?;
        Ok((snapshot, clock, source_epochs))
    }
    fn retain_configuration_view(
        &self,
        key: String,
        view: Arc<ConfigurationCatalogSnapshot>,
    ) -> Result<()> {
        if serde_json::to_vec(view.state.as_ref())
            .map_err(|e| err("storage", e.to_string()))?
            .len()
            <= 4 * 1024 * 1024
        {
            let mut views = self.configuration_views.lock().unwrap();
            if !views.iter().any(|(k, _)| k == &key) {
                if views.len() >= 8 {
                    views.remove(0);
                }
                views.push((key, view));
            }
        }
        Ok(())
    }
    pub(crate) fn configuration_version(
        &self,
        engine: &Engine,
        domain_epoch: Option<u64>,
    ) -> Result<Value> {
        let global = self.global.catalog_revision()?;
        let visibility = self.project_visibility(domain_epoch)?;
        let engines: Vec<_> = self
            .opened
            .lock()
            .map_err(|e| err("storage", e.to_string()))?
            .iter()
            .filter(|(id, _)| id.as_str() != GLOBAL_DISCUSSION_NAMESPACE)
            .filter(|(id, _)| visibility.as_ref().is_none_or(|scope| scope.includes(id)))
            .map(|(id, engine)| (id.clone(), engine.clone()))
            .collect();
        let mut clocks = Vec::with_capacity(engines.len());
        for (id, engine) in engines {
            clocks.push((id, engine.store.catalog_revision()?));
        }
        let active_digest = visibility
            .as_ref()
            .and_then(|scope| scope.active_digest.as_deref());
        let clock = configuration_hash(&(active_digest, &clocks));
        let source_epochs = json!(
            clocks
                .into_iter()
                .collect::<std::collections::BTreeMap<_, _>>()
        );
        let project = if engine.store.project_id().is_some() {
            engine.store.catalog_revision()?
        } else {
            0
        };
        Ok(
            json!({"host":self.catalog_instance,"global":global,"project":project,"project_sources":clock,"source_epochs":source_epochs}),
        )
    }
    pub(crate) fn event_configuration_version(&self, domain_epoch: Option<u64>) -> Result<Value> {
        self.configuration_version(&self.configuration, domain_epoch)
    }
    pub(super) fn project_directory(
        &self,
        params: &Value,
        domain_epoch: Option<u64>,
    ) -> Result<Value> {
        let offset = params["project_offset"].as_u64().unwrap_or(0) as usize;
        let limit = params["limit"].as_u64().unwrap_or(50).clamp(1, 100) as usize;
        let visibility = self.project_visibility(domain_epoch)?;
        let (projects, total) = self.global.projects_visible(
            offset,
            limit,
            params["connected_only"] == true,
            visibility.as_ref(),
        )?;
        let mut projects = projects;
        for summary in &mut projects {
            let engine = self
                .opened
                .lock()
                .map_err(|e| err("storage", e.to_string()))?
                .get(&summary.id)
                .cloned();
            if let Some(engine) = engine {
                *summary = engine.store.project_metadata()?;
            }
        }
        Ok(json!({"projects":projects,"total_projects":total}))
    }
    pub(super) fn execution_workspace(
        &self,
        params: &Value,
        domain_epoch: Option<u64>,
    ) -> Result<Value> {
        let project = devdesk_core::read_models::identifier(params, "project_id")?;
        let query = devdesk_core::read_models::ExecutionWorkspaceQuery::parse(params)?;
        let engine = self.project_engine(Some(&project))?;
        if let Some(feature) = &query.feature_id {
            self.prefetch_feature_cache(&engine, feature);
        }
        let _cache = feature_read_scope(
            Path::new(&engine.store.root()),
            "query.execution_workspace",
            params,
        );
        let view = engine.store.execution_workspace(&query)?;
        let cursor = view.cursor;
        let mut result = json!(view);
        result["event_cursor"] = json!(cursor);
        // Older installed Web packages still read this display-only field.
        result["configurations"] = result["workflow_roots"].clone();
        let directory = self.project_directory(params, domain_epoch)?;
        result["projects"] = directory["projects"].clone();
        result["total_projects"] = directory["total_projects"].clone();
        result["active_project_id"] = json!(project);
        result["catalog_version"] = self.configuration_version(&engine, domain_epoch)?;
        let settings = devdesk_core::settings::read(self.global.as_ref())?;
        result["global_concurrency"] = json!(settings.global_concurrency);
        result["default_project_concurrency"] = json!(settings.default_project_concurrency);
        result["default_harness"] = json!(settings.default_harness);
        result["settings_versions"] = json!(settings.versions);
        result["data_root"] = json!(self.global.root());
        result["execution_mode"] = result["active_project"]["execution_mode"].clone();
        if serde_json::to_vec(&result)
            .map_err(|e| err("storage", e.to_string()))?
            .len()
            > 128 * 1024
        {
            return Err(err("read_model_limit", "执行摘要超过预算，请缩小分页"));
        }
        Ok(result)
    }
    pub(super) fn ui_bootstrap(&self, params: &Value, domain_epoch: Option<u64>) -> Result<Value> {
        let _span = performance::Span::new("ui.bootstrap");
        let engine = match self.project_engine(params["project_id"].as_str()) {
            Ok(engine) => engine,
            Err(e) if e.code == "project_required" => self.configuration.clone(),
            Err(e) => return Err(e),
        };
        let project_id = engine.store.project_id();
        let cursor = project_id
            .is_some()
            .then(|| engine.store.event_cursor())
            .transpose()?;
        let (global, clock, source_epochs) = self.configuration_bundle(domain_epoch)?;
        let view = if let Some(project) = project_id.as_deref() {
            let local = engine.store.configuration_snapshot()?;
            self.configuration_view(&global, &local, project, &clock)?
        } else {
            global.clone()
        };
        let current = view.state.projects.first();
        let health = if current.is_some() {
            engine.configuration_status_at(view.clone())?
        } else {
            json!({"ready":false,"issues":[]})
        };
        let mut result = self.project_directory(params, domain_epoch)?;
        if let Some(current) = current
            && let Some(rows) = result["projects"].as_array_mut()
            && let Some(summary) = rows.iter_mut().find(|row| row["id"] == current.id)
        {
            *summary = json!(current);
        }
        result["kind"] = json!("ui_bootstrap");
        result["active_project"] = json!(current);
        result["active_project_id"] = json!(project_id);
        result["event_cursor"] = json!(cursor);
        result["repository_ready"] = json!(view.repository_ready);
        result["configuration_ready"] = health["ready"].clone();
        result["configuration_status"] = health;
        result["catalog_generation"] = json!(template_catalog_generation(&global.state));
        result["catalog_version"] = json!({"host":self.catalog_instance,"global":global.revision,"project":if project_id.is_some(){view.revision}else{0},"project_sources":clock,"source_epochs":source_epochs});
        result["definitions"]=json!(view.state.definitions.iter().filter(|d|template_projection_current(&view.state,d) && view.record(&d.id).is_none_or(|r|!view.is_archived(r))).map(|d|json!({"id":d.id,"name":d.name,"family":d.family,"version":d.version,"supersedes":d.supersedes,"agent_profile":d.agent_profile})).collect::<Vec<_>>());
        result["configurations"] = json!(
            view.state
                .governance
                .iter()
                .filter(|r| matches!(
                    r.r#type.as_str(),
                    "project_configuration" | "work_configuration"
                ))
                .collect::<Vec<_>>()
        );
        result["features"] = json!([]);
        result["total_features"] = json!(0);
        result["runtime_installations"] = json!(self.global.runtime_installations()?);
        let settings = devdesk_core::settings::read(self.global.as_ref())?;
        result["global_concurrency"] = json!(settings.global_concurrency);
        result["default_project_concurrency"] = json!(settings.default_project_concurrency);
        result["default_harness"] = json!(settings.default_harness);
        result["settings_versions"] = json!(settings.versions);
        result["data_root"] = json!(self.global.root());
        result["execution_mode"] = json!(current.map_or("live", |p| p.execution_mode.as_str()));
        Ok(result)
    }
    pub(super) fn configuration_view(
        &self,
        global: &Arc<ConfigurationCatalogSnapshot>,
        local: &Arc<ConfigurationCatalogSnapshot>,
        project: &str,
        clock: &str,
    ) -> Result<Arc<ConfigurationCatalogSnapshot>> {
        let key = format!("{project}:{}:{}:{clock}", global.revision, local.revision);
        if let Some((_, view)) = self
            .configuration_views
            .lock()
            .unwrap()
            .iter()
            .find(|(k, _)| k == &key)
        {
            return Ok(view.clone());
        }
        let _span = performance::Span::new("catalog.compose");
        let view = Arc::new(compose_configuration_catalog(global, local, project)?);
        self.retain_configuration_view(key, view.clone())?;
        Ok(view)
    }

    pub(super) fn configuration_read(
        &self,
        method: &str,
        params: &Value,
        domain_epoch: Option<u64>,
    ) -> Option<Result<Value>> {
        if !directory_query(method)
            || (method == "query.configurations"
                && params["kind"]
                    .as_str()
                    .is_some_and(|kind| !catalog_kind(kind)))
        {
            return None;
        }
        Some((|| {
            let _span = performance::Span::new("catalog.query");
            let (global, clock, source_epochs) = self.configuration_bundle(domain_epoch)?;
            let target = params["id"].as_str().or_else(|| params["target"].as_str());
            let project = params["project_id"].as_str();
            let local = match method {
                "query.configuration_defaults" | "query.template_catalog" => false,
                "query.project_configuration" => true,
                "query.configuration_index"
                | "query.configuration_records"
                | "query.configuration_usage"
                | "query.configuration_references"
                | "query.configuration_graph"
                | "query.project_standard_preview" => project.is_some() || params["local"] == true,
                "query.integrations"
                | "query.integration_bindings"
                | "query.permission_resources" => project.is_some() || params["local"] == true,
                _ => {
                    params["local"] == true
                        || (project.is_some()
                            && (method.starts_with("query.workflow")
                                || method.starts_with("query.standard")))
                        || target.is_some_and(|id| global.record(id).is_none())
                }
            };
            let engine = if local {
                self.project_engine(project)?
            } else {
                self.configuration.clone()
            };
            let view = if local {
                let local = engine.store.configuration_snapshot()?;
                self.configuration_view(
                    &global,
                    &local,
                    engine.store.project_id().as_deref().unwrap_or("global"),
                    &clock,
                )?
            } else {
                global.clone()
            };
            let pinned = engine.at_configuration(view.clone());
            let mut compute_params = params.clone();
            if matches!(method, "query.standard" | "query.project_standard_preview") {
                compute_params.as_object_mut().map(|p| p.remove("view"));
            }
            let runtime_key = if method == "query.permission_resources" {
                json!({"installations":self.global.runtime_installations()?,"assets":devdesk_adapters::permissions::asset_digests()})
            } else if method == "query.template_catalog" {
                let enabled: Vec<_> = self
                    .enabled_domain_template_catalogs()?
                    .into_iter()
                    .map(|c| (c.id, c.digest))
                    .collect();
                json!({"enabled_domains": enabled})
            } else {
                Value::Null
            };
            let key = configuration_hash(&(
                "configuration-query/v1",
                method,
                &compute_params,
                runtime_key,
            ));
            crate::check_read_cancelled()?;
            let mut computed = false;
            let mut result = view.cached_query(key, || {
                crate::check_read_cancelled()?;
                computed = true;
                let _compile = performance::Span::new("catalog.query_build");
                match method {
                    "query.configuration_index" => configuration_index(&view, params, project),
                    "query.configuration_records" => configuration_records(&view, params, project),
                    "query.configuration_usage" => {
                        configuration_reference_usages(&view, params, project)
                    }
                    "query.configuration_defaults" if params["view"] == "selection" => {
                        pinned.configuration_default_selection(project)
                    }
                    "query.configuration_defaults" => pinned.configuration_defaults(project),
                    "query.project_configuration" if params["view"] == "selection" => {
                        project_configuration_context(&view, project)
                    }
                    "query.template_catalog" => self.template_catalog_query(&view.state, params),
                    "query.permission_resources" => self
                        .permission_resource_api_at(
                            method,
                            params,
                            Some(view.clone()),
                            Some(global.state.as_ref()),
                            RequestOrigin::Client,
                        )
                        .expect("permission read"),
                    "query.configurations" | "query.workflows" if local => {
                        local_directory(&view, &global, method, params, project)
                    }
                    _ => pinned.query(method, &compute_params, self.global.concurrency()?),
                }
            })?;
            performance::record(
                if computed {
                    "catalog.memo_miss"
                } else {
                    "catalog.memo_hit"
                },
                0.0,
            );
            if params["view"] == "summary" {
                summarize_configuration_result(method, &mut result);
            }
            // Sources and rows come from the same pinned view, including project-only and historical revisions.
            let sources = result["records"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter_map(|row| {
                            let id = row["id"].as_str()?;
                            view.origin(id)
                                .or_else(|| global.origin(id))
                                .map(|origin| (id.to_owned(), origin.clone()))
                        })
                        .collect::<serde_json::Map<String, Value>>()
                })
                .unwrap_or_default();
            if let Some(object) = result.as_object_mut() {
                object.insert(
                    "catalog_generation".into(),
                    json!(template_catalog_generation(&global.state)),
                );
                if !matches!(
                    method,
                    "query.configuration_index" | "query.configuration_records"
                ) {
                    object.insert("template_sources".into(), json!(sources));
                }
                object.insert("catalog_version".into(),json!({"host":self.catalog_instance,"global":global.revision,"project":if local {view.revision}else{0},"project_sources":clock,"source_epochs":source_epochs}));
            }
            Ok(result)
        })())
    }
}

pub(super) fn local_directory(
    view: &ConfigurationCatalogSnapshot,
    global: &ConfigurationCatalogSnapshot,
    method: &str,
    params: &Value,
    project: Option<&str>,
) -> Result<Value> {
    let state = &view.state;
    let mut rows: Vec<_> = state
        .governance
        .iter()
        .filter(|r| {
            if method == "query.workflows" {
                matches!(r.r#type.as_str(), "workflow" | "workflow_draft")
            } else {
                params["kind"]
                    .as_str()
                    .map_or(r.is_definition() || r.r#type == "agent_instance", |kind| {
                        r.r#type == kind
                    })
            }
        })
        .collect();
    if method == "query.workflows" {
        for record in global
            .records("workflow_draft")
            .filter(|r| r.scope == Scope::global())
        {
            if !rows.iter().any(|old| old.id == record.id) {
                rows.push(record);
            }
        }
    }
    rows.retain(|r| {
        view.is_listed(r)
            && (params["include_archived"] == true || !view.is_archived(r))
            && configuration_visible(state, r, project)
            && (params["include_deleted"] == true || !configuration_retired(state, r))
            && (params["include_history"] == true
                || if params["include_archived"] == true {
                    !state.governance.iter().any(|n| {
                        n.r#type == r.r#type
                            && n.definition_id == r.definition_id
                            && n.version > r.version
                    })
                } else {
                    view.is_current_head(r)
                })
            && params
                .get("scope")
                .is_none_or(|scope| json!(r.scope) == *scope)
    });
    rows.sort_by_key(|r| std::cmp::Reverse(r.created_at));
    let offset = params["offset"].as_u64().unwrap_or(0) as usize;
    let limit = params["limit"].as_u64().unwrap_or(50).clamp(1, 100) as usize;
    Ok(
        json!({"records":rows.iter().skip(offset).take(limit).collect::<Vec<_>>(),"total":rows.len()}),
    )
}

