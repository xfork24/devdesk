use super::*;

type EnabledSnapshot = (u64, Option<String>, Vec<(String, EnabledDomain)>);

fn registry_interrupted() -> Error {
    err(
        "storage",
        "领域注册事务尚未恢复，请重启 Host 后重新打开数据集",
    )
}

impl DomainPackages {
    pub(super) fn registry_connection(&self) -> Result<MutexGuard<'_, Connection>> {
        match self.db.lock() {
            Ok(db) => Ok(db),
            Err(interrupted) => {
                let db = interrupted.into_inner();
                // SQLite rolled back the interrupted transaction or finished its commit.
                // Any open transaction has an unknown outcome and fences the registry.
                if !db.is_autocommit() {
                    return Err(registry_interrupted());
                }
                self.db.clear_poison();
                Ok(db)
            }
        }
    }

    pub(super) fn read_slot<'a>(
        &self,
        slot: &'a DomainSlot,
    ) -> Result<RwLockReadGuard<'a, Option<EnabledDomain>>> {
        loop {
            match slot.state.read() {
                Ok(state) => return Ok(state),
                Err(interrupted) => drop(interrupted),
            }
            drop(self.write_slot(slot)?);
        }
    }

    pub(super) fn try_read_slot<'a>(
        &self,
        slot: &'a DomainSlot,
    ) -> Result<RwLockReadGuard<'a, Option<EnabledDomain>>> {
        match slot.state.try_read() {
            Ok(state) => Ok(state),
            Err(TryLockError::WouldBlock) => Err(err("domain_busy", "领域正在切换，请重试")),
            Err(TryLockError::Poisoned(interrupted)) => {
                drop(interrupted);
                self.read_slot(slot)
            }
        }
    }

    pub(super) fn write_slot<'a>(
        &self,
        slot: &'a DomainSlot,
    ) -> Result<RwLockWriteGuard<'a, Option<EnabledDomain>>> {
        match slot.state.write() {
            Ok(state) => Ok(state),
            Err(interrupted) => {
                let mut state = interrupted.into_inner();
                let row = {
                    let db = self.registry_connection()?;
                    let row: Option<(u64, String)> = db.query_row(
                        "SELECT enabled.epoch, enabled.digest FROM enabled_domains enabled
                         LEFT JOIN domain_packages p ON p.digest=enabled.digest WHERE enabled.domain_id=?",
                        [&slot.id],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    ).optional().map_err(storage)?;
                    if let Some((_, digest)) = &row {
                        storage::require_configured_storage(&db, &slot.id)?;
                        if crate::external_extensions::registry::package_dependency_unavailable(
                            &db, digest,
                        )? {
                            return Err(err(
                                "extension_unavailable",
                                "活动领域包依赖的扩展暂不可用",
                            ));
                        }
                    }
                    row.map(|(epoch, digest)| {
                        let archive = registered_archive(&db, &self.root, &digest)?;
                        Ok::<_, Error>((epoch, digest, archive))
                    })
                    .transpose()?
                };
                *state = match row {
                    Some((epoch, _digest, archive)) => {
                        let package = Package::read(&archive, Some(&self.root))?;
                        if package.manifest.id != slot.id {
                            return Err(err("storage", "活动领域包标识与存储内容不符"));
                        }
                        Some(EnabledDomain {
                            epoch,
                            package: Arc::new(package),
                        })
                    }
                    None => None,
                };
                slot.state.clear_poison();
                Ok(state)
            }
        }
    }

    pub(super) fn read_clock(&self) -> Result<RwLockReadGuard<'_, ClockState>> {
        loop {
            match self.clock.read() {
                Ok(clock) => return Ok(clock),
                Err(interrupted) => drop(interrupted),
            }
            drop(self.write_clock()?);
        }
    }

    fn write_clock(&self) -> Result<RwLockWriteGuard<'_, ClockState>> {
        match self.clock.write() {
            Ok(clock) => Ok(clock),
            Err(interrupted) => {
                let mut clock = interrupted.into_inner();
                *clock = self
                    .registry_connection()?
                    .query_row(
                        "SELECT epoch, primary_domain FROM domain_epoch_clock WHERE singleton=1",
                        [],
                        |row| {
                            Ok(ClockState {
                                epoch: row.get(0)?,
                                primary_domain: row.get(1)?,
                            })
                        },
                    )
                    .map_err(storage)?;
                self.clock.clear_poison();
                Ok(clock)
            }
        }
    }

    fn slot_directory(&self) -> RwLockReadGuard<'_, BTreeMap<String, Arc<DomainSlot>>> {
        // Only complete slot handles are inserted. Registry contents live in each slot and SQLite.
        self.slots
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn slot(&self, domain_id: &str) -> Arc<DomainSlot> {
        if let Some(slot) = self.slot_directory().get(domain_id) {
            return slot.clone();
        }
        self.slots
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(domain_id.to_owned())
            .or_insert_with(|| Arc::new(DomainSlot::new(domain_id.to_owned(), None)))
            .clone()
    }

    pub(super) fn slot_if_present(&self, domain_id: &str) -> Option<Arc<DomainSlot>> {
        self.slot_directory().get(domain_id).cloned()
    }

    pub(super) fn snapshot_slots(&self) -> Vec<(String, Arc<DomainSlot>)> {
        self.slot_directory()
            .iter()
            .map(|(id, slot)| (id.clone(), slot.clone()))
            .collect()
    }

    pub(super) fn enabled_snapshot(&self) -> Result<EnabledSnapshot> {
        let slots = self.snapshot_slots();
        let mut enabled = Vec::new();
        for (id, slot) in slots {
            if let Some(entry) = self.read_slot(&slot)?.clone() {
                enabled.push((id, entry));
            }
        }
        let clock = self.read_clock()?;
        Ok((clock.epoch, clock.primary_domain.clone(), enabled))
    }

    /// Resolves the target domain slot for a request, holding NO locks after returning the
    /// slot handle. Callers then acquire ONLY that single domain's `slot.state` read lock.
    pub(super) fn resolve_slot(
        &self,
        domain_id: Option<&str>,
        expected_epoch: u64,
    ) -> Result<(Arc<DomainSlot>, u64)> {
        if let Some(id) = domain_id {
            let slot = self
                .slot_if_present(id)
                .ok_or_else(|| err("domain_inactive", "指定领域当前未启用"))?;
            let clock_epoch = self.read_clock()?.epoch;
            return Ok((slot, clock_epoch));
        }
        let slots = self.snapshot_slots();
        let mut matched_by_epoch = None;
        for (id, slot) in &slots {
            if let Some(entry) = self.read_slot(slot)?.as_ref()
                && entry.epoch == expected_epoch
            {
                matched_by_epoch = Some((id.clone(), slot.clone()));
                break;
            }
        }
        let (clock_epoch, primary_domain) = {
            let clock = self.read_clock()?;
            (clock.epoch, clock.primary_domain.clone())
        };
        if let Some((_, slot)) = matched_by_epoch {
            return Ok((slot, clock_epoch));
        }
        if expected_epoch != clock_epoch {
            return Err(err("domain_epoch_conflict", "活动的领域代次已变化"));
        }
        if let Some(primary) = primary_domain
            && let Some(slot) = self.slot_if_present(&primary)
        {
            return Ok((slot, clock_epoch));
        }
        for (_, slot) in slots {
            if self.read_slot(&slot)?.is_some() {
                return Ok((slot, clock_epoch));
            }
        }
        Err(err("domain_inactive", "当前没有活动领域"))
    }

    pub(super) fn verify_domain_epoch(
        expected: u64,
        domain_epoch: u64,
        clock_epoch: u64,
    ) -> Result<()> {
        if expected == domain_epoch || expected == clock_epoch {
            Ok(())
        } else {
            Err(err("domain_epoch_conflict", "活动的领域代次已变化"))
        }
    }

    pub fn epoch(&self) -> Result<u64> {
        Ok(self.read_clock()?.epoch)
    }

    pub fn enabled_domain_epochs(&self) -> Result<Vec<(String, u64)>> {
        let (_, _, enabled) = self.enabled_snapshot()?;
        Ok(enabled
            .into_iter()
            .map(|(id, entry)| (id, entry.epoch))
            .collect())
    }

    pub fn status(&self) -> Result<Value> {
        self.status_for(None)
    }

    pub fn status_for(&self, domain_id: Option<&str>) -> Result<Value> {
        self.directory(domain_id, true)
    }

    /// The enabled domains. Without `source_bodies` a source is only its id, type, name and
    /// version: the bodies are megabytes, and a navigation shell needs none of them.
    pub fn directory(&self, domain_id: Option<&str>, source_bodies: bool) -> Result<Value> {
        let sources_of = |package: &Package| -> Value {
            if source_bodies {
                return json!(package.sources.as_ref());
            }
            package
                .sources
                .iter()
                .map(|source| {
                    json!({"id":source.id,"type":source.r#type,
                        "name":source.name,"version":source.version})
                })
                .collect()
        };
        let (clock_epoch, primary_domain, enabled) = self.enabled_snapshot()?;
        let trust_sensitive = !std::env::var_os("DEVDESK_FORCE_DOMAIN_IFRAME")
            .is_some_and(|v| v == "1")
            && enabled.iter().any(|(_, entry)| {
                entry
                    .package
                    .manifest
                    .ui
                    .iter()
                    .flat_map(|ui| &ui.targets)
                    .any(|target| matches!(target.isolation, Some(UiIsolation::Inline)))
            });
        let trusted = if trust_sensitive {
            self.trusted_keys().unwrap_or_default()
        } else {
            Vec::new()
        };
        let targets_for = |package: &Package| {
            let targets = &package.manifest.ui.as_ref()?.targets;
            let allow_inline = !trusted.is_empty()
                && targets
                    .iter()
                    .any(|target| matches!(target.isolation, Some(UiIsolation::Inline)))
                && package.signature_report(&trusted).status == "trusted";
            Some(
                targets
                    .iter()
                    .map(|target| {
                        let mut value = json!(target);
                        if allow_inline && !package.manifest.services.is_empty() {
                            value["services"] = json!(package.manifest.services);
                        }
                        value["isolation"] = json!(if allow_inline
                            && matches!(target.isolation, Some(UiIsolation::Inline))
                        {
                            "inline"
                        } else {
                            "iframe"
                        });
                        value
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let domains: Vec<Value> = enabled
            .iter()
            .map(|(id, entry)| {
                let p = entry.package.as_ref();
                json!({
                    "id": id,
                    "digest": p.digest,
                    "version": p.manifest.version,
                    "title": p.manifest.title,
                    "description": p.manifest.description,
                    "epoch": entry.epoch,
                    "active": p.summary(),
                    "receive_action": p.files.get("ui/web/devdesk-entry-action.json")
                        .and_then(|body|serde_json::from_slice::<String>(body).ok())
                        .filter(|name| !name.trim().is_empty() && name.chars().count()<=32),
                    "contributions": &p.contributions,
                    "businesses": p.business_pages(),
                    "targets": targets_for(p),
                    "sources": sources_of(p),
                    "agent_workflows": &p.agent_workflows,
                    "agent_auto_workflows": &p.agent_auto_workflows,
                    "orchestration_modes":["manual","rust","agent-workflow","agent-auto"],
                    "defaults": &p.defaults,
                    "project_connection": p.runtime().and_then(|r| r.project_connection.as_deref()),
                    "entity_types": &p.entity_types,
                    "integration_templates": &p.integration_templates,
                })
            })
            .collect();
        let selected = if let Some(requested) = domain_id {
            enabled.iter().find(|(id, _)| id == requested)
        } else {
            primary_domain
                .as_deref()
                .and_then(|id| enabled.iter().find(|(k, _)| k == id))
                .or_else(|| enabled.first())
        };
        let package = selected.map(|(_, entry)| entry.package.as_ref());
        Ok(json!({
            "epoch": clock_epoch,
            "trust_sensitive": trust_sensitive,
            "domains": domains,
            "active": package.map(|p| p.summary()),
            "contributions": package.map(|p| &p.contributions),
            "targets": package.and_then(targets_for),
            "sources": package.map(sources_of),
            "agent_workflows": package.map(|p| &p.agent_workflows),
            "agent_auto_workflows": package.map(|p| &p.agent_auto_workflows),
            "orchestration_modes":["manual","rust","agent-workflow","agent-auto"],
            "defaults": package.map(|p| &p.defaults),
            "project_connection": package.and_then(|p| p.runtime()).and_then(|r| r.project_connection.as_deref()),
            "entity_types": package.map(|p| &p.entity_types),
            "integration_templates": package.map(|p| &p.integration_templates),
        }))
    }

    pub fn sandbox_binding(
        &self,
        domain: &str,
        epoch: u64,
        digest: &str,
        contribution: &str,
    ) -> Result<SandboxBinding> {
        let unavailable = || err("permission_denied", "领域页面已停用或版本已变更");
        let slot = self.slot_if_present(domain).ok_or_else(unavailable)?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .filter(|entry| entry.epoch == epoch && entry.package.digest == digest)
            .ok_or_else(unavailable)?;
        let package = &entry.package;
        let (target, binding) = package
            .manifest
            .ui
            .iter()
            .flat_map(|ui| &ui.targets)
            .filter(|target| target.renderer == "web.react" && target.sdk == 1)
            .find_map(|target| {
                target
                    .bindings
                    .iter()
                    .find(|binding| binding.contribution == contribution)
                    .map(|binding| (target, binding))
            })
            .ok_or_else(|| err("not_found", "领域贡献未绑定页面"))?;
        require(
            binding.entry.starts_with("ui/web/"),
            "领域页面入口必须位于 ui/web/",
        )?;
        Ok(SandboxBinding {
            entry: binding.entry.clone(),
            export: binding.export.clone(),
            styles: target.styles.clone(),
            rpc: package.manifest.requires.rpc.clone(),
            services: package.manifest.services.clone(),
        })
    }

    pub fn sandbox_project_matches(&self, domain: &str, project: &str) -> Result<bool> {
        Ok(self.project_domain(project)?.as_deref() == Some(domain))
    }

    pub fn integration_template(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
        template_id: &str,
    ) -> Result<devdesk_domain::IntegrationTemplate> {
        let (slot, clock_epoch) = self.resolve_slot(domain_id, epoch)?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        entry
            .package
            .integration_templates
            .get(template_id)
            .cloned()
            .ok_or_else(|| err("not_found", "当前领域包未声明此集成模板"))
    }

    pub fn events_snapshot(&self) -> Result<Value> {
        let (clock_epoch, _, enabled) = self.enabled_snapshot()?;
        let domains: Vec<Value> = enabled
            .iter()
            .map(|(id, entry)| {
                json!({
                    "id": id,
                    "digest": entry.package.digest,
                    "version": entry.package.manifest.version,
                    "epoch": entry.epoch,
                })
            })
            .collect();
        Ok(json!({
            "epoch": clock_epoch,
            "domains": domains,
        }))
    }
    pub fn activate(
        &self,
        digest: &str,
        expected: u64,
        prepare: impl FnOnce(Vec<String>) -> Result<()>,
        quiescent: impl FnOnce(Vec<String>) -> Result<()>,
    ) -> Result<u64> {
        self.activate_for_release(digest, expected, None, prepare, quiescent)
    }
    pub fn activate_for_release(
        &self,
        digest: &str,
        expected: u64,
        release: Option<&str>,
        prepare: impl FnOnce(Vec<String>) -> Result<()>,
        quiescent: impl FnOnce(Vec<String>) -> Result<()>,
    ) -> Result<u64> {
        self.switch(digest, expected, (release, false), prepare, quiescent)
    }
    /// A package this Host brings, in place of the enabled one if there is one. The
    /// primary domain is the operator's choice and stays as it is.
    pub(super) fn enable_builtin(
        &self,
        digest: &str,
        expected: u64,
        prepare: impl FnOnce(Vec<String>) -> Result<()>,
    ) -> Result<u64> {
        self.switch(digest, expected, (None, true), prepare, |_| Ok(()))
    }
    fn switch(
        &self,
        digest: &str,
        expected: u64,
        (release, keep_primary): (Option<&str>, bool),
        prepare: impl FnOnce(Vec<String>) -> Result<()>,
        quiescent: impl FnOnce(Vec<String>) -> Result<()>,
    ) -> Result<u64> {
        let archive = registered_archive(&*self.registry_connection()?, &self.root, digest)?;
        let package = Arc::new(Package::read(&archive, Some(&self.root))?);
        self.release_trust.enforce(&package)?;
        let domain_id = package.manifest.id.clone();
        let slot = self.slot(&domain_id);
        // Fast epoch pre-check before spawning Docker worker or reopening projects.
        {
            let current_slot_epoch = self.read_slot(&slot)?.as_ref().map(|e| e.epoch);
            let clock_epoch = self.read_clock()?.epoch;
            if let Some(slot_epoch) = current_slot_epoch {
                Self::verify_domain_epoch(expected, slot_epoch, clock_epoch)?;
            } else {
                check_epoch(expected, clock_epoch)?;
            }
        }
        if let Some(runtime) = package.runtime() {
            worker::describe(&package, runtime)?;
        }
        // Reopening a project can read the current domain lease.
        storage::recover_configured_projects(
            &*self.registry_connection()?,
            &self.root,
            &self.data_parent,
            &domain_id,
        )?;
        prepare(self.projects(&domain_id)?)?;
        // Only lock this domain's slot: other enabled domains keep executing concurrently.
        let mut slot_guard = self.write_slot(&slot)?;
        self.require_admission(&domain_id, None, release)?;
        let clock_epoch = self.read_clock()?.epoch;
        if let Some(existing) = slot_guard.as_ref() {
            Self::verify_domain_epoch(expected, existing.epoch, clock_epoch)?;
            if existing.package.digest == digest {
                return Ok(existing.epoch);
            }
            package.validate_upgrade(&existing.package, None)?;
            if !package.retains_active_contract(&existing.package) {
                quiescent(self.projects(&existing.package.manifest.id)?)?;
            }
        } else {
            check_epoch(expected, clock_epoch)?;
        }
        let previous = slot_guard.as_ref().map(|item| &item.package);
        let steady = previous
            .map(|old| service_upgrade::steady(old, &package))
            .unwrap_or_default();
        let source = if release.is_some() {
            "managed"
        } else if keep_primary {
            "builtin"
        } else {
            "direct"
        };
        let mut clock_guard = self.write_clock()?;
        let epoch = next_epoch(clock_guard.epoch)?;
        let primary = match &clock_guard.primary_domain {
            Some(current) if keep_primary => current.clone(),
            _ => domain_id.clone(),
        };
        let mut db = self.registry_connection()?;
        let tx = db.transaction().map_err(storage)?;
        let trusted = Self::trusted_keys_locked(&tx)?;
        let signature = package.signature_report(self.release_trust.keys(&domain_id, &trusted));
        let receipt = json!({"id":domain_id,"version":package.manifest.version,"digest":digest,
            "epoch":epoch,"source":source,"release":release,"signature":signature.status,
            "previous_digest":previous.map(|old|&old.digest),"steady_services":steady,
            "compatibility":if release.is_some(){"managed_release"}else{"domain_id_only"}});
        tx.execute(
            "INSERT INTO domain_package_history(digest,action,receipt) VALUES(?,'activate',?)",
            params![digest, receipt.to_string()],
        )
        .map_err(storage)?;
        tx.execute(
            "INSERT INTO enabled_domains(domain_id, digest, epoch) VALUES(?1, ?2, ?3)
             ON CONFLICT(domain_id) DO UPDATE SET digest=excluded.digest, epoch=excluded.epoch",
            params![&domain_id, digest, epoch],
        )
        .map_err(storage)?;
        tx.execute(
            "DELETE FROM unloaded_domains WHERE domain_id=?",
            [&domain_id],
        )
        .map_err(storage)?;
        tx.execute(
            "UPDATE domain_epoch_clock SET epoch=?1, primary_domain=?2 WHERE singleton=1",
            params![epoch, &primary],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        drop(db);
        let previous_digest = slot_guard
            .as_ref()
            .map(|existing| existing.package.digest.clone());
        *slot_guard = Some(EnabledDomain { epoch, package });
        *clock_guard = ClockState {
            epoch,
            primary_domain: Some(primary),
        };
        drop(clock_guard);
        drop(slot_guard);
        if let Some(prev) = previous_digest
            && prev != digest
        {
            worker::evict_package(&prev);
        }
        Ok(epoch)
    }

    /// Installs and activates a packaged domain archive without launching Docker, for
    /// unit tests exercising Host catalog/project scoping against a real package.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn activate_for_test(&self, archive: &[u8]) -> Result<(String, u64)> {
        let installed = self.install(archive)?;
        let digest = installed["digest"]
            .as_str()
            .ok_or_else(|| err("storage", "领域包安装缺少摘要"))?
            .to_owned();
        let package = Arc::new(Package::read(archive, Some(&self.root))?);
        let domain_id = package.manifest.id.clone();
        let slot = self.slot(&domain_id);
        let mut slot_guard = self.write_slot(&slot)?;
        if let Some(existing) = slot_guard.as_ref()
            && existing.package.digest == digest
        {
            return Ok((digest, existing.epoch));
        }
        let mut clock_guard = self.write_clock()?;
        let epoch = next_epoch(clock_guard.epoch)?;
        let mut db = self.registry_connection()?;
        let tx = db.transaction().map_err(storage)?;
        tx.execute(
            "INSERT INTO enabled_domains(domain_id, digest, epoch) VALUES(?1, ?2, ?3)
             ON CONFLICT(domain_id) DO UPDATE SET digest=excluded.digest, epoch=excluded.epoch",
            params![&domain_id, &digest, epoch],
        )
        .map_err(storage)?;
        tx.execute(
            "UPDATE domain_epoch_clock SET epoch=?1, primary_domain=?2 WHERE singleton=1",
            params![epoch, &domain_id],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        drop(db);
        *slot_guard = Some(EnabledDomain { epoch, package });
        *clock_guard = ClockState {
            epoch,
            primary_domain: Some(domain_id),
        };
        Ok((digest, epoch))
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn active_digest_for_test(&self) -> Result<Option<String>> {
        let (_, primary, enabled) = self.enabled_snapshot()?;
        Ok(primary
            .as_deref()
            .and_then(|id| enabled.iter().find(|(k, _)| k == id))
            .or_else(|| enabled.first())
            .map(|(_, entry)| entry.package.digest.clone()))
    }

    pub fn deactivate(
        &self,
        digest: &str,
        expected: u64,
        uninstall: bool,
        quiescent: impl FnOnce(Vec<String>) -> Result<()>,
    ) -> Result<u64> {
        self.deactivate_for_release(digest, expected, uninstall, None, quiescent)
    }
    pub fn deactivate_for_release(
        &self,
        digest: &str,
        expected: u64,
        uninstall: bool,
        release: Option<&str>,
        quiescent: impl FnOnce(Vec<String>) -> Result<()>,
    ) -> Result<u64> {
        // Identify which domain owns `digest` without taking any other domain's write lock.
        let target_domain: Option<String> = {
            let mut found = None;
            for (id, slot) in self.snapshot_slots() {
                if self
                    .read_slot(&slot)?
                    .as_ref()
                    .is_some_and(|entry| entry.package.digest == digest)
                {
                    found = Some(id);
                    break;
                }
            }
            if found.is_none() {
                found = self
                    .registry_connection()?
                    .query_row(
                        "SELECT id FROM domain_packages WHERE digest=?",
                        [digest],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(storage)?;
            }
            found
        };
        let Some(domain_id) = target_domain else {
            let clock_epoch = self.read_clock()?.epoch;
            check_epoch(expected, clock_epoch)?;
            return Ok(clock_epoch);
        };
        let slot = self.slot(&domain_id);
        let mut slot_guard = self.write_slot(&slot)?;
        self.require_admission(&domain_id, None, release)?;
        let clock_epoch = self.read_clock()?.epoch;
        let stopping = slot_guard
            .as_ref()
            .filter(|entry| entry.package.digest == digest);
        if let Some(entry) = stopping {
            Self::verify_domain_epoch(expected, entry.epoch, clock_epoch)?;
            quiescent(self.projects(&entry.package.manifest.id)?)?;
        } else if let Some(entry) = slot_guard.as_ref() {
            Self::verify_domain_epoch(expected, entry.epoch, clock_epoch)?;
        } else {
            check_epoch(expected, clock_epoch)?;
        }
        let was_stopping = stopping.is_some();
        let mut clock_guard = self.write_clock()?;
        let mut db = self.registry_connection()?;
        let tx = db.transaction().map_err(storage)?;
        let mut new_epoch = clock_guard.epoch;
        let mut next_primary = clock_guard.primary_domain.clone();
        if was_stopping {
            new_epoch = next_epoch(clock_guard.epoch)?;
            tx.execute(
                "DELETE FROM enabled_domains WHERE domain_id=?",
                [&domain_id],
            )
            .map_err(storage)?;
            if next_primary.as_deref() == Some(domain_id.as_str()) {
                next_primary = tx
                    .query_row(
                        "SELECT domain_id FROM enabled_domains ORDER BY epoch DESC LIMIT 1",
                        [],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(storage)?;
            }
            tx.execute(
                "UPDATE domain_epoch_clock SET epoch=?1, primary_domain=?2 WHERE singleton=1",
                params![new_epoch, &next_primary],
            )
            .map_err(storage)?;
        }
        // A start brings the built-in packages back, but not one that was turned off.
        if was_stopping || slot_guard.is_none() {
            tx.execute(
                "INSERT OR IGNORE INTO unloaded_domains VALUES(?)",
                [&domain_id],
            )
            .map_err(storage)?;
        }
        if uninstall {
            tx.execute("DELETE FROM domain_packages WHERE digest=?", [digest])
                .map_err(storage)?;
        }
        tx.commit().map_err(storage)?;
        drop(db);
        if was_stopping {
            *slot_guard = None;
            *clock_guard = ClockState {
                epoch: new_epoch,
                primary_domain: next_primary,
            };
        }
        drop(clock_guard);
        drop(slot_guard);
        if was_stopping || uninstall {
            worker::evict_package(digest);
        }
        Ok(new_epoch)
    }

    pub fn check_epoch(&self, epoch: u64) -> Result<()> {
        self.check_epoch_for(None, epoch)
    }

    /// Validates `(domain_id, expected_epoch)` and returns the unique per-domain `slot.epoch`
    /// (or the global clock epoch when no domain is enabled and `domain_id` is `None`).
    pub fn pin_domain_epoch(&self, domain_id: Option<&str>, expected_epoch: u64) -> Result<u64> {
        match self.resolve_slot(domain_id, expected_epoch) {
            Ok((slot, clock_epoch)) => {
                let guard = self.read_slot(&slot)?;
                let entry = guard
                    .as_ref()
                    .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
                Self::verify_domain_epoch(expected_epoch, entry.epoch, clock_epoch)?;
                Ok(entry.epoch)
            }
            Err(error) if error.code == "domain_inactive" && domain_id.is_none() => {
                let clock_epoch = self.read_clock()?.epoch;
                check_epoch(expected_epoch, clock_epoch)?;
                Ok(clock_epoch)
            }
            Err(error) => Err(error),
        }
    }

    pub fn check_epoch_for(&self, domain_id: Option<&str>, epoch: u64) -> Result<()> {
        if let Some(id) = domain_id {
            let slot = self
                .slot_if_present(id)
                .ok_or_else(|| err("domain_inactive", "指定领域当前未启用"))?;
            let guard = self.read_slot(&slot)?;
            let entry = guard
                .as_ref()
                .ok_or_else(|| err("domain_inactive", "指定领域当前未启用"))?;
            let clock_epoch = self.read_clock()?.epoch;
            return Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch);
        }
        let clock_epoch = self.read_clock()?.epoch;
        if epoch == clock_epoch {
            return Ok(());
        }
        for (_, slot) in self.snapshot_slots() {
            if self
                .read_slot(&slot)?
                .as_ref()
                .is_some_and(|entry| entry.epoch == epoch)
            {
                return Ok(());
            }
        }
        Err(err("domain_epoch_conflict", "活动的领域代次已变化"))
    }

    pub fn defaults_at(&self, domain_id: Option<&str>, epoch: u64) -> Result<Option<Value>> {
        match self.resolve_slot(domain_id, epoch) {
            Ok((slot, clock_epoch)) => {
                let guard = self.read_slot(&slot)?;
                let Some(entry) = guard.as_ref() else {
                    return Ok(None);
                };
                Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
                Ok(Some(entry.package.defaults.clone()))
            }
            Err(error) if error.code == "domain_inactive" && domain_id.is_none() => Ok(None),
            Err(error) => Err(error),
        }
    }
}
pub(super) fn check_epoch(expected: u64, actual: u64) -> Result<()> {
    if expected != actual {
        return Err(err("domain_epoch_conflict", "活动的领域代次已变化"));
    }
    Ok(())
}

pub(super) fn next_epoch(epoch: u64) -> Result<u64> {
    epoch
        .checked_add(1)
        .ok_or_else(|| err("storage", "领域代次溢出"))
}
