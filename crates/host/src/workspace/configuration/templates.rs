//! Reset only the current definition directory; immutable project bindings retain their history.
use super::*;
use devdesk_core::template_reset_jobs::TemplateResetJob;
use std::collections::{BTreeMap, BTreeSet};

impl Workspace {
    fn finish_template_reset(&self) -> Result<()> {
        let _span = performance::Span::new("catalog.reset_finish");
        let discussion = self
            .opened
            .lock()
            .map_err(|error| err("storage", error.to_string()))?
            .get(GLOBAL_DISCUSSION_NAMESPACE)
            .cloned();
        if let Some(engine) = discussion {
            self.sync_configuration(&engine)?;
            performance::record("catalog.reset_target_checked", 0.0);
        }
        let mut offset = 0;
        loop {
            let (projects, total) = self.global.projects(offset, 100)?;
            for project in &projects {
                if self.global.removed_project_missing(&project.id)? {
                    continue;
                }
                let engine = self.project_engine(Some(&project.id))?;
                self.sync_configuration(&engine)?;
                performance::record("catalog.reset_target_checked", 0.0);
            }
            offset += projects.len();
            if offset >= total || projects.is_empty() {
                break;
            }
        }
        Ok(())
    }
    fn template_reset_targets(&self) -> Result<Vec<String>> {
        let mut targets = Vec::new();
        if SqliteStore::global_discussion_path(Path::new(&self.global.root()))?
            .join("project.sqlite3")
            .is_file()
        {
            targets.push(GLOBAL_DISCUSSION_NAMESPACE.into());
        }
        let mut offset = 0;
        loop {
            let (projects, total) = self.global.projects(offset, 100)?;
            let last_page = projects.is_empty();
            offset += projects.len();
            for project in projects {
                if !self.global.removed_project_missing(&project.id)? {
                    targets.push(project.id);
                }
            }
            if offset >= total || last_page {
                return Ok(targets);
            }
        }
    }

    pub(super) fn finish_template_reset_job(&self, job: &TemplateResetJob) -> Result<()> {
        let _span = performance::Span::new("catalog.reset_resume");
        if job.completed_at.is_some() {
            return Ok(());
        }
        let global = self.global.configuration_snapshot()?;
        require(
            devdesk_core::template_hard_reset_generation(&global.state) == job.generation,
            "全局目录与待完成的重置代次不一致",
        )?;
        let mut first_failure = None;
        for target in job
            .targets
            .iter()
            .filter(|target| target.applied_at.is_none())
        {
            let result = (|| {
                let engine = if target.id == GLOBAL_DISCUSSION_NAMESPACE {
                    require(
                        SqliteStore::global_discussion_path(Path::new(&self.global.root()))?
                            .join("project.sqlite3")
                            .is_file(),
                        "全局讨论库缺失，不能自动重建",
                    )?;
                    self.initialize_global_discussion()?
                } else {
                    self.load_project(&target.id, false)?
                };
                self.sync_configuration(&engine)?;
                let view = engine.store.configuration_snapshot()?;
                require(
                    view.same_factory_reset_as(&global),
                    "项目目录尚未应用原重置代次",
                )
            })();
            let failure = result.as_ref().err().map(|error| error.code.as_str());
            job.record_target(self.global.as_ref(), &target.id, failure)?;
            if let Err(error) = result {
                first_failure.get_or_insert(error.with_context(
                    "apply template reset target",
                    json!({"target_id":target.id,"command_id":job.command_id}),
                ));
            } else {
                performance::record("catalog.reset_target_checked", 0.0);
            }
        }
        first_failure.map_or(Ok(()), Err)
    }

    fn finish_template_reset_command(&self, command: &str) -> Result<()> {
        match TemplateResetJob::read(self.global.as_ref(), Some(command))? {
            Some(job) => self.finish_template_reset_job(&job),
            None => self.finish_template_reset(),
        }
    }

    fn domain_template_counts(records: &[ConfigurationRecord]) -> BTreeMap<String, usize> {
        let mut latest: BTreeMap<(String, String), u64> = BTreeMap::new();
        for r in records
            .iter()
            .filter(|r| template_definition_kind(&r.r#type))
        {
            let entry = latest
                .entry((r.r#type.clone(), r.definition_id.clone()))
                .or_insert(0);
            if r.version > *entry {
                *entry = r.version;
            }
        }
        let mut counts = BTreeMap::new();
        for (kind, _) in latest.keys() {
            *counts.entry(kind.clone()).or_default() += 1;
        }
        counts
    }

    fn domain_bundle_version(catalog: &domain_packages::DomainTemplateCatalog) -> String {
        format!("{}@{}", catalog.id, catalog.version)
    }

    fn domain_bundle_hash(
        core_hash: &Value,
        catalog: &domain_packages::DomainTemplateCatalog,
    ) -> String {
        configuration_hash(&("domain-template-bundle/v1", core_hash, &catalog.digest))
    }

    pub(super) fn enabled_domain_template_catalogs(
        &self,
    ) -> Result<Vec<domain_packages::DomainTemplateCatalog>> {
        self.domain_packages()?.template_catalogs()
    }

    fn require_domain_template_catalog(
        &self,
        domain_id: &str,
    ) -> Result<domain_packages::DomainTemplateCatalog> {
        let packages = self.domain_packages()?;
        packages
            .template_catalog(domain_id)?
            .ok_or_else(|| err("domain_inactive", "指定的领域包未启用"))
    }

    pub(super) fn template_catalog_query(
        &self,
        state: &ProjectState,
        params: &Value,
    ) -> Result<Value> {
        let info = template_bundle_info()?;
        let enabled = self.enabled_domain_template_catalogs()?;
        let domains: Vec<Value> = enabled
            .iter()
            .map(|catalog| {
                json!({
                    "id": catalog.id,
                    "version": catalog.version,
                    "bundle_version": Self::domain_bundle_version(catalog),
                    "bundle_hash": Self::domain_bundle_hash(&info["bundle_hash"], catalog),
                    "counts": Self::domain_template_counts(&catalog.records),
                })
            })
            .collect();
        let target_domain_id = params
            .get("target_domain_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        if let Some(domain_id) = target_domain_id {
            let catalog = self.require_domain_template_catalog(domain_id)?;
            return Ok(json!({
                "generation": template_catalog_generation(state),
                "target_domain_id": catalog.id,
                "bundle_version": Self::domain_bundle_version(&catalog),
                "bundle_hash": Self::domain_bundle_hash(&info["bundle_hash"], &catalog),
                "current_bundle_version": Self::domain_bundle_version(&catalog),
                "counts": Self::domain_template_counts(&catalog.records),
                "domains": domains,
            }));
        }
        Ok(json!({
            "generation": template_catalog_generation(state),
            "bundle_version": info["bundle_version"],
            "bundle_hash": info["bundle_hash"],
            "current_bundle_version": template_catalog_state(state).map(|r| &r.data["bundle_version"]),
            "counts": template_catalog_counts(state),
            "domains": domains,
        }))
    }

    fn template_domain_snapshot_summary(&self, domain_id: &str) -> Result<Value> {
        let _span = performance::Span::new("catalog.reset_preview");
        let domain = self.require_domain_template_catalog(domain_id)?;
        let info = template_bundle_info()?;
        let catalog = self.global.configuration_snapshot()?;
        let global = catalog.state.as_ref();
        let owned_global = devdesk_core::domain_owned_global_record_ids(global, &domain.namespace);
        let factory_sources: BTreeMap<String, _> = domain
            .execution_sources
            .iter()
            .map(|r| (r.id.clone(), r.source()))
            .collect();
        let mut fingerprints = Vec::new();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut custom = 0usize;
        let mut drafts = 0usize;
        let mut seen = BTreeSet::new();
        let mut latest_by_def: BTreeMap<(String, String), (u64, bool)> = BTreeMap::new();

        for r in domain
            .records
            .iter()
            .filter(|r| template_definition_kind(&r.r#type))
        {
            let key = (r.r#type.clone(), r.definition_id.clone());
            let entry = latest_by_def.entry(key).or_insert((0, false));
            if r.version > entry.0 {
                *entry = (r.version, false);
            }
        }
        for r in global.governance.iter().filter(|r| {
            owned_global.contains(&r.id)
                && template_definition_kind(&r.r#type)
                && template_record_current(global, r)
        }) {
            fingerprints.push(json!([
                "global",
                r.id,
                r.revision,
                r.content_hash,
                configuration_retired(global, r),
                template_record_disabled(global, r)
            ]));
            seen.insert(r.id.clone());
            if r.r#type == "workflow_draft" && r.data["published_revision_id"].is_null() {
                drafts += 1;
            }
            let key = (r.r#type.clone(), r.definition_id.clone());
            let entry = latest_by_def.entry(key).or_insert((0, true));
            let is_custom = template_record_disabled(global, r)
                || configuration_retired(global, r)
                || factory_sources.get(&r.id) != Some(&r.source());
            if r.version >= entry.0 {
                *entry = (r.version, is_custom);
            }
        }
        // Track domain-owned non-definition governance records (retirements, standard archives/derivations).
        for r in global
            .governance
            .iter()
            .filter(|r| owned_global.contains(&r.id) && !template_definition_kind(&r.r#type))
        {
            fingerprints.push(json!(["global-gov", r.id, r.revision, r.content_hash]));
        }
        for ((kind, _), (_, is_custom)) in &latest_by_def {
            *counts.entry(kind.clone()).or_default() += 1;
            if *is_custom {
                custom += 1;
            }
        }
        let mut pristine = owned_global.is_empty();
        let bound_projects = self.domain_packages()?.domain_projects(domain_id)?;
        let mut projects = Vec::new();
        self.visit_project_catalogs(|p, project_catalog| {
            if !bound_projects.contains(&p.id) {
                return Ok(());
            }
            let mut s = project_catalog.state.as_ref().clone();
            copy_template_catalog(global, &mut s)?;
            let mut project_has_all_domain = true;
            for source in domain.execution_sources.iter() {
                if !s
                    .governance
                    .iter()
                    .any(|r| r.id == source.id && r.source() == source.source())
                {
                    project_has_all_domain = false;
                }
            }
            if !project_has_all_domain {
                pristine = false;
            }
            for r in s
                .governance
                .iter()
                .filter(|r| template_definition_kind(&r.r#type) && template_record_current(&s, r))
            {
                let is_core_factory = template_catalog_member(&s, r)
                    .is_some_and(|m| m.data["source_hash"] == template_source_hash(r));
                let is_domain_factory = factory_sources.get(&r.id) == Some(&r.source());
                if is_core_factory || is_domain_factory {
                    continue;
                }
                fingerprints.push(json!([
                    p.id,
                    r.id,
                    r.revision,
                    r.content_hash,
                    configuration_retired(&s, r),
                    template_record_disabled(&s, r)
                ]));
                pristine = false;
                if !seen.insert(r.id.clone()) {
                    continue;
                }
                if r.r#type == "workflow_draft" && r.data["published_revision_id"].is_null() {
                    drafts += 1;
                }
                if !s.governance.iter().any(|n| {
                    n.r#type == r.r#type
                        && n.definition_id == r.definition_id
                        && n.version > r.version
                        && !template_history_retained(&s, n)
                }) {
                    *counts.entry(r.r#type.clone()).or_default() += 1;
                    custom += 1;
                }
            }
            if s.governance
                .iter()
                .any(|r| r.r#type == "project_configuration" && r.definition_id == p.id)
            {
                projects.push(json!({"id": p.id, "title": p.title}));
            }
            Ok(())
        })?;
        fingerprints.sort_by_key(|v| v.to_string());
        let bundle_version = Self::domain_bundle_version(&domain);
        let bundle_hash = Self::domain_bundle_hash(&info["bundle_hash"], &domain);
        let restore_counts = Self::domain_template_counts(&domain.records);
        Ok(json!({
            "generation": template_catalog_generation(global),
            "target_domain_id": domain.id,
            "bundle_version": bundle_version,
            "bundle_hash": bundle_hash,
            "restore_counts": restore_counts,
            "current_counts": counts,
            "custom_count": custom,
            "draft_count": drafts,
            "pinned_projects": projects,
            "scope": "domain",
            "catalog_fingerprint": configuration_hash(&json!({
                "generation": template_catalog_generation(global),
                "target_domain_id": domain.id,
                "records": fingerprints,
            })),
            "pristine": pristine,
        }))
    }

    fn finish_domain_template_reset(
        &self,
        domain: &domain_packages::DomainTemplateCatalog,
        preserve_custom: bool,
    ) -> Result<bool> {
        let bound_projects = self.domain_packages()?.domain_projects(&domain.id)?;
        let mut changed = false;
        for project_id in bound_projects {
            if self.global.removed_project_missing(&project_id)? {
                continue;
            }
            let engine = self.project_engine(Some(&project_id))?;
            if preserve_custom {
                let before = engine.store.configuration_snapshot()?.revision;
                engine.adopt_domain_sources(&domain.execution_sources)?;
                let after = engine.store.configuration_snapshot()?.revision;
                if after != before {
                    changed = true;
                }
            } else {
                let (package_ids, project_namespace, extension_tools) = self
                    .domain_packages()?
                    .project_allowed_domain_sources(&project_id)?;
                engine.reset_domain_project_catalog(
                    self.global.as_ref(),
                    &domain.execution_sources,
                    |record| {
                        let identity = match record.r#type.as_str() {
                            "template_catalog_member" => record
                                .definition_id
                                .rsplit_once(':')
                                .map_or(record.definition_id.as_str(), |(base, _)| base),
                            _ => record.definition_id.as_str(),
                        };
                        if domain_packages::is_domain_record(record, &package_ids) {
                            project_namespace
                                .as_deref()
                                .is_some_and(|prefix| identity.starts_with(prefix))
                                || extension_tools.contains(identity)
                        } else {
                            devdesk_core::package_role_identity(record).is_none_or(|role| {
                                project_namespace
                                    .as_deref()
                                    .is_some_and(|prefix| role.starts_with(prefix))
                            })
                        }
                    },
                )?;
                changed = true;
            }
        }
        Ok(changed)
    }

    fn template_snapshot_summary(&self) -> Result<Value> {
        let _span = performance::Span::new("catalog.reset_preview");
        let catalog = self.global.configuration_snapshot()?;
        let global = catalog.state.as_ref();
        let mut fingerprints = Vec::new();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut custom = 0usize;
        let mut drafts = 0usize;
        let mut seen = BTreeSet::new();
        let mut inspect =
            |namespace: &str, s: &ProjectState| {
                for r in s.governance.iter().filter(|r| {
                    template_definition_kind(&r.r#type) && template_record_current(s, r)
                }) {
                    fingerprints.push(json!([
                        namespace,
                        r.id,
                        r.revision,
                        r.content_hash,
                        configuration_retired(s, r),
                        template_record_disabled(s, r)
                    ]));
                    if !seen.insert(r.id.clone()) {
                        continue;
                    }
                    if r.r#type == "workflow_draft" && r.data["published_revision_id"].is_null() {
                        drafts += 1;
                    }
                    if s.governance.iter().any(|n| {
                        n.r#type == r.r#type
                            && n.definition_id == r.definition_id
                            && n.version > r.version
                            && !template_history_retained(s, n)
                    }) {
                        continue;
                    }
                    *counts.entry(r.r#type.clone()).or_default() += 1;
                    if template_record_disabled(s, r)
                        || template_catalog_member(s, r)
                            .is_none_or(|m| m.data["source_hash"] != template_source_hash(r))
                    {
                        custom += 1;
                    }
                }
            };
        inspect("global", global);
        let mut projects = Vec::new();
        let mut pristine =
            template_catalog_pristine(global) && !template_catalog_has_custom_history(global)?;
        self.visit_project_catalogs(|p, catalog| {
            let mut s = catalog.state.as_ref().clone();
            // A read-only preview observes the global generation even for a project not yet synchronized.
            copy_template_catalog(global, &mut s)?;
            inspect(&p.id, &s);
            if s.governance
                .iter()
                .any(|r| r.r#type == "project_configuration" && r.definition_id == p.id)
            {
                projects.push(json!({"id":p.id,"title":p.title}));
            }
            pristine &= template_catalog_pristine(&s) && !template_catalog_has_custom_history(&s)?;
            Ok(())
        })?;
        fingerprints.sort_by_key(|v| v.to_string());
        let info = template_bundle_info()?;
        Ok(
            json!({"generation":template_catalog_generation(global),"bundle_version":info["bundle_version"],"bundle_hash":info["bundle_hash"],"restore_counts":template_factory_counts()?,"current_counts":counts,"custom_count":custom,"draft_count":drafts,"pinned_projects":projects,"scope":"dataset","catalog_fingerprint":configuration_hash(&json!({"generation":template_catalog_generation(global),"records":fingerprints})),"pristine":pristine}),
        )
    }
    pub(super) fn template_dispatch(&self, method: &str, params: &Value) -> Option<Result<Value>> {
        if !matches!(
            method,
            "query.template_catalog"
                | "query.template_reset_preview"
                | "query.template_reset_progress"
                | "configuration.templates.reset"
        ) {
            return None;
        }
        Some((|| {
            if method == "query.template_catalog" {
                let catalog = self.global.configuration_snapshot()?;
                return self.template_catalog_query(catalog.state.as_ref(), params);
            }
            if method == "query.template_reset_preview" {
                let target_domain = params
                    .get("target_domain_id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty());
                return match target_domain {
                    Some(domain_id) => self.template_domain_snapshot_summary(domain_id),
                    None => self.template_snapshot_summary(),
                };
            }
            if method == "query.template_reset_progress" {
                devdesk_core::read_models::fields(params, &["command_id"])?;
                let command = params
                    .get("command_id")
                    .map(|_| devdesk_core::read_models::identifier(params, "command_id"))
                    .transpose()?;
                return Ok(
                    TemplateResetJob::read(self.global.as_ref(), command.as_deref())?
                        .map_or_else(|| json!({"phase":"idle"}), |job| job.report()),
                );
            }
            let c: Command = serde_json::from_value(params.clone())
                .map_err(|e| err("invalid_params", e.to_string()))?;
            require(!c.command_id.is_empty(), "command_id 不能为空")?;
            let target_domain = c
                .payload
                .get("target_domain_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_string);
            let fingerprint = command_fingerprint(method, &c);
            if let Some(saved) = self.global.replay(&c.command_id, &fingerprint)? {
                if c.payload["preserve_custom"] != true && target_domain.is_none() {
                    self.finish_template_reset_command(&c.command_id)?;
                }
                return Ok(saved);
            }
            let acceptance = performance::Span::new("catalog.reset_accept");
            let publication = self
                .reset_publication
                .lock()
                .map_err(|e| err("storage", e.to_string()))?;
            if let Some(domain_id) = target_domain {
                let domain = self.require_domain_template_catalog(&domain_id)?;
                let preview = self.template_domain_snapshot_summary(&domain_id)?;
                let payload = &c.payload;
                if payload["expected_catalog_generation"] != preview["generation"]
                    || payload["catalog_fingerprint"] != preview["catalog_fingerprint"]
                    || payload["bundle_hash"] != preview["bundle_hash"]
                {
                    return Err(err(
                        "catalog_changed",
                        "定义或默认版本已变化，请重新打开重置窗口后再操作",
                    ));
                }
                let preserve_custom = payload["preserve_custom"] == true;
                let preserve_changed = if preserve_custom {
                    self.finish_domain_template_reset(&domain, true)?
                } else {
                    false
                };
                let result = self.configuration.reset_domain_catalog(
                    &c,
                    &fingerprint,
                    &preview,
                    &domain.namespace,
                    preserve_changed,
                    &permission_profiles::permission_contract,
                )?;
                drop(publication);
                drop(acceptance);
                if !preserve_custom && result["changed"] == true {
                    self.finish_domain_template_reset(&domain, false)?;
                }
                return Ok(result);
            }
            let mut preview = self.template_snapshot_summary()?;
            let payload = &c.payload;
            if payload["expected_catalog_generation"] != preview["generation"]
                || payload["catalog_fingerprint"] != preview["catalog_fingerprint"]
                || payload["bundle_hash"] != preview["bundle_hash"]
            {
                return Err(err(
                    "catalog_changed",
                    "定义或默认版本已变化，请重新打开重置窗口后再操作",
                ));
            }
            if payload["preserve_custom"] != true && preview["pristine"] != true {
                preview["reset_targets"] = json!(self.template_reset_targets()?);
            }
            let result = self.configuration.reset_factory_catalog(
                &c,
                &fingerprint,
                &preview,
                &permission_profiles::permission_contract,
            )?;
            drop(publication);
            drop(acceptance);
            if payload["preserve_custom"] != true {
                self.finish_template_reset_command(&c.command_id)?;
            }
            Ok(result)
        })())
    }
}

