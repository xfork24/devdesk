use super::*;

impl DomainPackages {
    pub fn projects(&self, domain: &str) -> Result<Vec<String>> {
        let db = self.registry_connection()?;
        let mut query = db
            .prepare("SELECT d.project FROM domain_projects d
                      JOIN domain_package_identities p ON p.digest=d.digest WHERE p.id=? ORDER BY d.project")
            .map_err(storage)?;
        query
            .query_map([domain], |row| row.get(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<_>>()
            .map_err(storage)
    }

    /// A directory view follows the committed pointer, scoped to the target domain when
    /// `domain_epoch` is supplied (either matching a domain's own epoch, explicit `domain_id`,
    /// or the primary domain at the current clock epoch).
    pub fn project_visibility(
        &self,
        domain_id: Option<&str>,
        domain_epoch: Option<u64>,
    ) -> Result<ProjectVisibility> {
        let db = self.registry_connection()?;
        let (active_digest, domain) = if let Some(expected) = domain_epoch {
            let (clock_epoch, primary_domain): (u64, Option<String>) = db
                .query_row(
                    "SELECT epoch, primary_domain FROM domain_epoch_clock WHERE singleton=1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(storage)?;
            let resolved: Option<(String, String, u64)> = if let Some(requested) = domain_id {
                db.query_row(
                    "SELECT domain_id, digest, epoch FROM enabled_domains WHERE domain_id=?",
                    [requested],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(storage)?
            } else {
                let by_epoch: Option<(String, String, u64)> = db
                    .query_row(
                        "SELECT domain_id, digest, epoch FROM enabled_domains WHERE epoch=?",
                        [expected],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()
                    .map_err(storage)?;
                if by_epoch.is_some() {
                    by_epoch
                } else if expected == clock_epoch {
                    if let Some(primary) = &primary_domain {
                        db.query_row(
                            "SELECT domain_id, digest, epoch FROM enabled_domains WHERE domain_id=?",
                            [primary],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        )
                        .optional()
                        .map_err(storage)?
                    } else {
                        db.query_row(
                            "SELECT domain_id, digest, epoch FROM enabled_domains ORDER BY epoch DESC LIMIT 1",
                            [],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        )
                        .optional()
                        .map_err(storage)?
                    }
                } else {
                    return Err(err("domain_epoch_conflict", "活动的领域代次已变化"));
                }
            };
            let Some((domain_id, digest, domain_epoch)) = resolved else {
                return Err(err("domain_inactive", "当前没有活动领域"));
            };
            Self::verify_domain_epoch(expected, domain_epoch, clock_epoch)?;
            (Some(digest), Some(domain_id))
        } else {
            (None, None)
        };
        let mut query = db
            .prepare(
                "SELECT d.project,p.id FROM domain_projects d
                      LEFT JOIN domain_package_identities p ON p.digest=d.digest
                      WHERE ?1 IS NULL OR p.id=?1 OR p.id IS NULL",
            )
            .map_err(storage)?;
        let mut projects = BTreeSet::new();
        let mut unidentified_projects = BTreeSet::new();
        let rows = query
            .query_map([&domain], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .map_err(storage)?;
        for row in rows {
            let (project, owner) = row.map_err(storage)?;
            if domain.is_none() || owner.is_some() {
                projects.insert(project);
            } else {
                unidentified_projects.insert(project);
            }
        }
        Ok(ProjectVisibility {
            active_digest,
            projects,
            unidentified_projects,
        })
    }

    pub fn configuration_scope(
        &self,
        domain_id: Option<&str>,
        domain_epoch: Option<u64>,
    ) -> Result<(ProjectVisibility, Option<DomainConfigurationSources>)> {
        let Some(epoch) = domain_epoch else {
            return Ok((self.project_visibility(None, None)?, None));
        };
        let (slot, clock_epoch) = self.resolve_slot(domain_id, epoch)?;
        // A project RPC may already pin the domain. Never wait for a second
        // lease while a switch on this domain is waiting for the write lock.
        let guard = slot
            .state
            .try_read()
            .map_err(|_| err("domain_busy", "领域正在切换，请重新读取配置"))?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let visibility =
            self.project_visibility(Some(&entry.package.manifest.id), Some(entry.epoch))?;
        let package = entry.package.as_ref();
        let sources = DomainConfigurationSources {
            namespace: format!("{}.", package.manifest.id),
            records: package.execution_sources()?.into(),
            automation: package.automation_sources.clone(),
            defaults: package.defaults.clone(),
        };
        Ok((visibility, Some(sources)))
    }

    /// Ephemeral read-only configuration sources for the targeted domain at `epoch`, used to
    /// overlay global catalog commands in memory without writing copies into `global.sqlite3`.
    pub fn domain_sources_at(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
    ) -> Result<Vec<ConfigurationRecord>> {
        match self.resolve_slot(domain_id, epoch) {
            Ok((slot, clock_epoch)) => {
                let guard = self.try_read_slot(&slot)?;
                let Some(entry) = guard.as_ref() else {
                    return Ok(Vec::new());
                };
                Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
                entry.package.execution_sources()
            }
            Err(error) if error.code == "domain_inactive" && domain_id.is_none() => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// The current global clock epoch when at least one domain is enabled.
    pub fn active_epoch(&self) -> Result<Option<u64>> {
        let (clock_epoch, _, enabled) = self.enabled_snapshot()?;
        Ok((!enabled.is_empty()).then_some(clock_epoch))
    }

    /// The ids of every package this dataset has held.
    pub fn package_ids(&self) -> Result<Vec<String>> {
        let db = self.registry_connection()?;
        let mut query = db
            .prepare("SELECT DISTINCT id FROM domain_package_identities")
            .map_err(storage)?;
        query
            .query_map([], |row| row.get(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<_>>()
            .map_err(storage)
    }

    pub fn template_catalogs(&self) -> Result<Vec<DomainTemplateCatalog>> {
        let slots: Vec<Arc<DomainSlot>> = self
            .slots
            .read()
            .map_err(|e| err("storage", e.to_string()))?
            .values()
            .cloned()
            .collect();
        let mut catalogs = Vec::new();
        for slot in slots {
            let guard = self.try_read_slot(&slot)?;
            let Some(entry) = guard.as_ref() else {
                continue;
            };
            let package = entry.package.as_ref();
            if package.sources.is_empty() {
                continue;
            }
            catalogs.push(DomainTemplateCatalog {
                id: package.manifest.id.clone(),
                version: package.manifest.version.clone(),
                digest: package.digest.clone(),
                namespace: format!("{}.", package.manifest.id),
                records: package.sources.clone(),
                execution_sources: package.execution_sources()?.into(),
                defaults: package.defaults.clone(),
            });
        }
        catalogs.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(catalogs)
    }

    /// Resolves which installed package publishes the delegation entry `entry`. When several
    /// packages declare it, the lowest package id wins so the answer is stable.
    pub fn delegation_provider(&self, entry: &str) -> Result<Option<DelegationProvider>> {
        let mut slots = self.snapshot_slots();
        slots.sort_by(|a, b| a.0.cmp(&b.0));
        for (domain_id, slot) in slots {
            let guard = self.try_read_slot(&slot)?;
            let Some(enabled) = guard.as_ref() else {
                continue;
            };
            let package = enabled.package.as_ref();
            if !package
                .manifest
                .services
                .iter()
                .any(|service| service["delegation_entry"].as_str() == Some(entry))
            {
                continue;
            }
            let Some(default_workflow_ref) = package.defaults["workflow_ref"].as_str() else {
                continue;
            };
            let Some(type_ref) = package
                .entity_types
                .iter()
                .find(|(_, entity)| entity.workflows.contains_key(default_workflow_ref))
                .map(|(type_ref, _)| type_ref.clone())
            else {
                continue;
            };
            let workflow_family = default_workflow_ref
                .rsplit_once(':')
                .map_or(default_workflow_ref, |(family, _)| family)
                .to_owned();
            return Ok(Some(DelegationProvider {
                domain_id,
                type_ref,
                workflow_family,
                default_workflow_ref: default_workflow_ref.to_owned(),
            }));
        }
        Ok(None)
    }

    pub fn template_catalog(&self, domain_id: &str) -> Result<Option<DomainTemplateCatalog>> {
        let Some(slot) = self.slot_if_present(domain_id) else {
            return Ok(None);
        };
        let guard = self.try_read_slot(&slot)?;
        let Some(entry) = guard.as_ref() else {
            return Ok(None);
        };
        let package = entry.package.as_ref();
        if package.sources.is_empty() {
            return Ok(None);
        }
        Ok(Some(DomainTemplateCatalog {
            id: package.manifest.id.clone(),
            version: package.manifest.version.clone(),
            digest: package.digest.clone(),
            namespace: format!("{}.", package.manifest.id),
            records: package.sources.clone(),
            execution_sources: package.execution_sources()?.into(),
            defaults: package.defaults.clone(),
        }))
    }

    pub fn domain_projects(&self, domain_id: &str) -> Result<BTreeSet<String>> {
        let db = self.registry_connection()?;
        let mut query = db
            .prepare(
                "SELECT d.project FROM domain_projects d
                 JOIN domain_package_identities p ON p.digest=d.digest
                 WHERE p.id=?1",
            )
            .map_err(storage)?;
        query
            .query_map([domain_id], |row| row.get(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<_>>()
            .map_err(storage)
    }

    /// Returns `true` if `project` is unbound or its bound domain is currently enabled.
    /// One registry snapshot per scheduling pass. Unbound projects are
    /// allowed, orphan bindings are not. Never wait on a domain slot while
    /// holding the registry connection (activation takes the reverse order).
    pub fn blocked_scheduler_projects(&self, projects: &[String]) -> Result<BTreeSet<String>> {
        if projects.is_empty() {
            return Ok(BTreeSet::new());
        }
        let _span = crate::performance::Span::new("scheduler.domain_visibility");
        let keys = serde_json::to_string(projects).map_err(storage)?;
        let bindings = {
            let db = self.registry_connection()?;
            let mut query = db
                .prepare_cached(
                    "SELECT d.project,coalesce(p.id,'') FROM json_each(?1) requested
                 JOIN domain_projects d ON d.project=requested.value
                 LEFT JOIN domain_package_identities p ON p.digest=d.digest",
                )
                .map_err(storage)?;
            query
                .query_map([keys], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?
        };
        let mut enabled = BTreeMap::new();
        let mut blocked = BTreeSet::new();
        for (project, domain) in bindings {
            let permitted = match enabled.entry(domain) {
                std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let permitted = match self.slot_if_present(entry.key()) {
                        Some(slot) if !entry.key().is_empty() => self.read_slot(&slot)?.is_some(),
                        _ => false,
                    };
                    *entry.insert(permitted)
                }
            };
            if !permitted {
                blocked.insert(project);
            }
        }
        Ok(blocked)
    }
    pub fn permits_project(&self, project: &str) -> Result<bool> {
        let Some(domain) = self.project_domain(project)? else {
            return Ok(true);
        };
        if domain.is_empty() {
            return Ok(false);
        }
        match self.slot_if_present(&domain) {
            Some(slot) => Ok(self.read_slot(&slot)?.is_some()),
            None => Ok(false),
        }
    }

    /// The saved owner of a project, readable while its domain is off or switching.
    pub fn project_domain(&self, project: &str) -> Result<Option<String>> {
        self.registry_connection()?
            .query_row(
                "SELECT coalesce(p.id, '') FROM domain_projects d
                 LEFT JOIN domain_package_identities p ON p.digest=d.digest WHERE d.project=?",
                [project],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)
    }

    pub(super) fn require_project_domain(&self, project: &str) -> Result<String> {
        let saved = self.project_domain(project)?;
        saved
            .filter(|id| !id.is_empty())
            .ok_or_else(|| err("blocked", "项目不属于任何领域"))
    }

    /// Bind scoped clients to the project's active revision without exposing the domain directory.
    pub fn project_binding(&self, project: &str) -> Result<Option<(String, u64)>> {
        Ok(self
            .bound_package(project)?
            .map(|(package, epoch)| (package.manifest.id.clone(), epoch)))
    }

    /// The repository the package of a project says it is built from.
    pub fn project_repository(&self, project: &str) -> Result<Option<String>> {
        Ok(self.bound_package(project)?.and_then(|(package, _)| {
            let source = super::extension::declared_source(&package)?;
            super::extension::valid_source(&source, &package.manifest.id)
                .then(|| source["repository"].as_str().map(str::to_owned))?
        }))
    }

    pub fn project_package_namespace(&self, project: &str) -> Result<Option<String>> {
        Ok(self
            .project_domain(project)?
            .filter(|id| !id.is_empty())
            .map(|id| format!("{id}.")))
    }

    pub fn project_default(&self, project: &str, key: &str) -> Result<Option<Value>> {
        let Some(domain) = self.project_domain(project)?.filter(|id| !id.is_empty()) else {
            return Ok(None);
        };
        let Some(slot) = self.slot_if_present(&domain) else {
            return Ok(None);
        };
        let guard = self.try_read_slot(&slot)?;
        Ok(guard
            .as_ref()
            .and_then(|entry| entry.package.defaults.get(key).cloned()))
    }

    pub(super) fn project_required_extensions(
        &self,
        project: &str,
        domain: &str,
    ) -> Result<Vec<String>> {
        if let Some(slot) = self.slot_if_present(domain) {
            let guard = self.try_read_slot(&slot)?;
            if let Some(entry) = guard.as_ref() {
                return Ok(entry.package.manifest.requires.extensions.clone());
            }
        }
        // Read directly from the SQL metadata index — never decompress ZIP archives on the hot path.
        let raw: Option<String> = self
            .registry_connection()?
            .query_row(
                "SELECT m.required_extensions FROM domain_projects d
                 JOIN domain_package_metadata m ON m.digest=d.digest
                 WHERE d.project=?",
                [project],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        match raw {
            Some(json_text) => serde_json::from_str(&json_text).map_err(storage),
            None => Ok(Vec::new()),
        }
    }

    /// The extension groups the package of a project requires, and whether its handlers
    /// run in the pinned worker container.
    pub fn project_needs(&self, project: &str) -> Result<(Vec<String>, bool)> {
        Ok(self
            .bound_package(project)?
            .map(|(package, _)| {
                (
                    package.manifest.requires.extensions.clone(),
                    package.runtime().is_some_and(|r| r.entry.ends_with(".mjs")),
                )
            })
            .unwrap_or_default())
    }

    /// What a project may inherit from the global catalog: every known package id (to identify
    /// domain-owned copies), this project's own `{id}.` namespace, and the extension tool
    /// identities its package's extension groups provide.
    pub fn project_allowed_domain_sources(
        &self,
        project: &str,
    ) -> Result<(Vec<String>, Option<String>, BTreeSet<String>)> {
        let package_ids = self.package_ids()?;
        let Some(domain) = self.project_domain(project)?.filter(|id| !id.is_empty()) else {
            return Ok((package_ids, None, BTreeSet::new()));
        };
        let extensions = self.project_required_extensions(project, &domain)?;
        let tools = extension_sources(&extensions)?
            .into_iter()
            .map(|record| record.definition_id)
            .collect();
        Ok((package_ids, Some(format!("{domain}.")), tools))
    }

    pub fn bind_project(&self, project: &str, digest: &str) -> Result<()> {
        self.bind_project_at(project, digest, None)
    }

    pub fn bind_copied_project(&self, project: &str, digest: &str, root: &Path) -> Result<()> {
        self.bind_project_at(project, digest, Some(root))
    }

    pub(super) fn bind_project_at(
        &self,
        project: &str,
        digest: &str,
        root: Option<&Path>,
    ) -> Result<()> {
        let mut db = self.registry_connection()?;
        let tx = db.transaction().map_err(storage)?;
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO domain_projects VALUES(?,?)",
                params![project, digest],
            )
            .map_err(storage)?;
        let same_domain: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM domain_projects d
                 JOIN domain_package_identities p ON p.digest=d.digest
                 JOIN domain_packages active ON active.id=p.id
                 WHERE d.project=?1 AND active.digest=?2)",
                params![project, digest],
                |row| row.get(0),
            )
            .map_err(storage)?;
        require(same_domain, "项目已登记到其他领域")?;
        if inserted == 1 {
            let package: String = tx
                .query_row(
                    "SELECT id FROM domain_packages WHERE digest=?1",
                    [digest],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            let destination = storage::project_import_root(&tx, &self.data_parent, &package)?;
            tx.execute(
                "INSERT INTO domain_project_storage(project,data_root) VALUES(?1,?2)",
                params![project, destination.to_str()],
            )
            .map_err(storage)?;
        }
        if let Some(expected) = root {
            let pinned: Option<String> = tx
                .query_row(
                    "SELECT data_root FROM domain_project_storage WHERE project=?",
                    [project],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage)?;
            if pinned.as_deref().map(Path::new) != Some(expected) {
                return Err(err(
                    "revision_conflict",
                    "领域项目数据目录已改变，请重新打开项目",
                ));
            }
        }
        tx.commit().map_err(storage)
    }

    pub fn with_project<T>(
        &self,
        project: &str,
        epoch: u64,
        action: impl FnOnce(&str) -> Result<T>,
    ) -> Result<T> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let clock_epoch = self.read_clock()?.epoch;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        action(&entry.package.digest)
    }

    pub fn workflow_binding(
        &self,
        project: &str,
        type_ref: &str,
        workflow_ref: &str,
    ) -> Result<Option<DomainWorkflowBinding>> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        Ok(entry
            .package
            .entity_workflow_binding(type_ref, workflow_ref))
    }

    pub fn entity_type(
        &self,
        project: &str,
        type_ref: &str,
    ) -> Result<Option<devdesk_core::ports::DomainEntityTypeSpec>> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        Ok(entry.package.entity_types.get(type_ref).map(|entity| {
            devdesk_core::ports::DomainEntityTypeSpec {
                package_digest: entry.package.digest.clone(),
                schema: entity.schema.clone(),
                relations: entity.relations.clone(),
                indexes: entity.indexes.clone(),
                artifact_fields: entity.artifact_fields.clone(),
            }
        }))
    }

    pub fn with_work_purge<T>(
        &self,
        project: &str,
        epoch: u64,
        entity_relation: Option<(&str, &str, &str)>,
        action: impl FnOnce(BTreeMap<String, BTreeSet<String>>) -> Result<T>,
    ) -> Result<T> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let clock_epoch = self.read_clock()?.epoch;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let package = entry.package.as_ref();
        self.require_admission(&domain, None, None)?;
        if let Some((parent, child, relation)) = entity_relation {
            require(
                parent != child
                    && package.entity_types.contains_key(parent)
                    && package
                        .entity_types
                        .get(child)
                        .and_then(|child| child.relations.get(relation))
                        .is_some_and(|link| {
                            link.target == parent && link.min_items == 1 && link.max_items == 1
                        }),
                "永久删除需要活动领域声明的具有唯一父归属的子对象关系",
            )?;
        }
        let optional_relations = package
            .entity_types
            .iter()
            .filter_map(|(type_ref, entity)| {
                let links: BTreeSet<_> = entity
                    .relations
                    .iter()
                    .filter(|(_, link)| {
                        link.min_items == 0
                            && entity_relation.is_none_or(|(parent, child, _)| {
                                link.target == parent || link.target == child
                            })
                    })
                    .map(|(name, _)| name.clone())
                    .collect();
                (!links.is_empty()).then(|| (type_ref.clone(), links))
            })
            .collect();
        action(optional_relations)
    }

    pub fn validate_entity(
        &self,
        project: &str,
        epoch: u64,
        (reference, data): (&str, &Value),
        write: impl FnOnce(
            &str,
            &BTreeMap<String, DomainRelation>,
            Value,
            &[String],
            &Value,
        ) -> Result<Value>,
    ) -> Result<Value> {
        self.validate_entities(
            project,
            epoch,
            &[(reference, data)],
            |digest, mut checked| {
                let one = checked
                    .pop()
                    .ok_or_else(|| err("internal", "对象核对没有结果"))?;
                write(
                    digest,
                    one.relations,
                    one.index,
                    one.artifact_fields,
                    one.schema,
                )
            },
        )
    }

    /// 按项目当前绑定的包核对几个对象，`write` 执行期间包不会更换。结果与 `entities` 顺序相同。
    pub fn validate_entities<T>(
        &self,
        project: &str,
        epoch: u64,
        entities: &[(&str, &Value)],
        write: impl FnOnce(&str, Vec<CheckedEntity<'_>>) -> Result<T>,
    ) -> Result<T> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let clock_epoch = self.read_clock()?.epoch;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let package = entry.package.as_ref();
        let checked = entities
            .iter()
            .map(|(reference, data)| {
                let entity = package
                    .entity_types
                    .get(*reference)
                    .ok_or_else(|| err("not_found", "活动包未声明此领域对象类型"))?;
                validate_exchange(Some(&entity.schema), data)?;
                Ok(CheckedEntity {
                    relations: &entity.relations,
                    index: devdesk_core::index_entries(&entity.indexes, data)?,
                    artifact_fields: &entity.artifact_fields,
                    schema: &entity.schema,
                })
            })
            .collect::<Result<_>>()?;
        write(&package.digest, checked)
    }

    /// Pins existing public project endpoints to the project's bound enabled domain.
    pub fn with_public_project<T>(
        &self,
        project: &str,
        epoch: Option<u64>,
        action: impl FnOnce(Option<u64>) -> Result<T>,
    ) -> Result<T> {
        let Some(saved) = self.project_domain(project)? else {
            if epoch.is_some() {
                return Err(err("domain_inactive", "项目未绑定领域包"));
            }
            return action(None);
        };
        if saved.is_empty() {
            return Err(err("domain_inactive", "项目所属领域当前不可用"));
        }
        let Some(slot) = self.slot_if_present(&saved) else {
            return Err(err("domain_inactive", "项目所属领域当前不可用"));
        };
        let guard = self.read_slot(&slot)?;
        let Some(entry) = guard.as_ref() else {
            return Err(err("domain_inactive", "项目所属领域当前不可用"));
        };
        let expected =
            epoch.ok_or_else(|| err("invalid_params", "领域项目请求需要 domain_epoch"))?;
        let clock_epoch = self.read_clock()?.epoch;
        Self::verify_domain_epoch(expected, entry.epoch, clock_epoch)?;
        action(Some(entry.epoch))
    }
}
/// 一个通过核对的对象，以及写入它要遵守的类型规则。
pub struct CheckedEntity<'a> {
    pub relations: &'a BTreeMap<String, DomainRelation>,
    pub index: Value,
    pub artifact_fields: &'a [String],
    pub schema: &'a Value,
}

/// Whether a record of the global catalog is a copy of a domain's source: a tool one of
/// the kernel's engineering groups provides, or a definition in a package's namespace
/// (`<package id>.<name>`, also for a template member of such a definition). The
/// directory view shows such a copy only while the active domain provides the source.
pub fn is_domain_record(record: &ConfigurationRecord, packages: &[String]) -> bool {
    let identity = record.definition_id.as_str();
    devdesk_core::registered_extension_bundles()
        .iter()
        .any(|bundle| {
            bundle
                .entries
                .iter()
                .any(|entry| entry.definition_id == identity)
        })
        || packages.iter().any(|id| {
            identity
                .strip_prefix(id.as_str())
                .is_some_and(|rest| rest.starts_with('.'))
        })
}
