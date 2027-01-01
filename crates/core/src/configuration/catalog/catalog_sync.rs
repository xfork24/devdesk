//! Explicit background publication; ordinary reads only compose disposable catalogs.
use crate::{concurrency::*, *};

fn publish(
    store: &dyn ProjectStore,
    before: &ConfigurationCatalogSnapshot,
    next: ProjectState,
    kind: &str,
) -> Result<()> {
    let candidate =
        ConfigurationCatalogSnapshot::new(next, before.revision, before.repository_ready)?;
    // This operation only copies immutable source identities. A stale no-op
    // needs no publication and must not reject an unrelated business command.
    if candidate.fingerprint == before.fingerprint {
        return Ok(());
    }
    let publication = prepare_configuration_publication(store, before, &candidate)?;
    if publication.changes.is_empty() {
        return Ok(());
    }
    let transfer = match configuration_transfer_witness(store) {
        Ok(witness) => witness,
        Err(error) if error.code == "configuration_transfer_pending" => return Ok(()),
        Err(error) => return Err(error),
    };
    let digest = configuration_hash(&(
        kind,
        store.namespace(),
        store.root(),
        before.revision,
        &candidate.fingerprint,
    ));
    store.commit_changes(&PreparedChangeSet {
        command_id: format!("{kind}:{digest}"),
        fingerprint: digest,
        read_set: publication.read_set.merge([transfer])?,
        changes: publication.changes,
        result: json!({"ok":true}),
        time: now() as i64,
    })?;
    Ok(())
}
impl Engine {
    pub fn sync_shared_configuration(
        &self,
        global: &dyn ProjectStore,
        package_namespace: Option<&str>,
    ) -> Result<()> {
        self.sync_shared_configuration_with_filter(global, package_namespace, |record| {
            package_role_identity(record).is_none_or(|identity| {
                package_namespace.is_some_and(|namespace| identity.starts_with(namespace))
            })
        })
    }
    pub fn sync_shared_configuration_with_filter(
        &self,
        global: &dyn ProjectStore,
        package_namespace: Option<&str>,
        allow_record: impl Fn(&ConfigurationRecord) -> bool,
    ) -> Result<()> {
        // Rebuild only this derived copy after a concurrent catalog publication.
        // The caller's original business command/versions are never retried.
        for attempt in 0..3 {
            match self.sync_shared_configuration_once(global, package_namespace, &allow_record) {
                Err(error) if error.code == "revision_conflict" && attempt < 2 => continue,
                result => return result,
            }
        }
        unreachable!()
    }
    fn sync_shared_configuration_once(
        &self,
        global: &dyn ProjectStore,
        package_namespace: Option<&str>,
        allowed: impl Fn(&ConfigurationRecord) -> bool,
    ) -> Result<()> {
        let project = self.store.project_id();
        let scope = project.as_deref().map(Scope::project);
        let allowed = |record: &ConfigurationRecord| {
            allowed(record)
                && scope
                    .as_ref()
                    .is_none_or(|scope| record.scope.visible_from(scope))
        };
        let existing = self.store.configuration_snapshot()?;
        let known = global.configuration_snapshot()?;
        if existing.needs_factory_reset_from(&known) {
            return self.sync_factory_reset(global, allowed);
        }
        let mut directory = known.state.as_ref().clone();
        for role in existing.state.governance.iter().filter(|r| {
            matches!(r.r#type.as_str(), "role" | "role_retirement")
                && package_role_identity(r).is_none()
                && !template_history_retained(&existing.state, r)
                && (package_namespace.is_none()
                    || !r.scope.is_global()
                    || known.record(&r.id).is_some())
        }) {
            if let Some(existing) = directory.governance.iter_mut().find(|r| r.id == role.id) {
                *existing = role.clone();
            } else {
                directory.governance.push(role.clone());
            }
        }
        publish(global, &known, directory, "role-directory-sync")?;
        if existing
            .state
            .projects
            .iter()
            .any(|p| p.execution_mode != "live")
        {
            return Ok(());
        }
        let mut visible_global = known.state.as_ref().clone();
        let project_known: std::collections::BTreeSet<String> = existing
            .state
            .governance
            .iter()
            .map(|r| r.id.clone())
            .collect();
        retain_closed_governance(
            &mut visible_global.governance,
            &allowed,
            &|target, present| present.get(target).is_none() && !project_known.contains(target),
        )?;
        // A shared Agent can reference an immutable Role or Capability already
        // adopted from the project's domain package. Evaluate Agent visibility
        // with those exact revisions present.
        let global_ids = visible_global
            .governance
            .iter()
            .map(|record| record.id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let adopted = existing
            .state
            .governance
            .iter()
            .filter(|record| {
                matches!(record.r#type.as_str(), "role" | "capability")
                    && !global_ids.contains(record.id.as_str())
                    && allowed(record)
            })
            .cloned()
            .collect::<Vec<_>>();
        visible_global.governance.extend(adopted);
        let mut next = existing.state.as_ref().clone();
        let mut ids = next
            .governance
            .iter()
            .map(|r| (r.id.clone(), r.content_hash.clone()))
            .collect::<std::collections::BTreeMap<_, _>>();
        // Use the same global snapshot as the reset check. Role records just
        // published to the directory are already present in this project.
        for record in visible_global.governance.iter().filter(|r| {
            r.r#type != "template_catalog_member"
                && r.immutable
                && (matches!(r.r#type.as_str(), "role" | "role_retirement")
                    || configuration_visible(&visible_global, r, project.as_deref()))
        }) {
            if ids.contains_key(&record.id) {
                if let Some(existing) = next.governance.iter_mut().find(|r| r.id == record.id) {
                    *existing = record.clone();
                }
                ids.insert(record.id.clone(), record.content_hash.clone());
            } else {
                ids.insert(record.id.clone(), record.content_hash.clone());
                next.governance.push(record.clone());
            }
        }
        crate::templates::copy_template_catalog_in_scope(
            &visible_global,
            &mut next,
            scope.as_ref(),
        )?;
        // Definitions/Harness/Sandbox views are rebuilt from source revisions;
        // they are not a second mutable configuration store.
        next.refresh_configuration_views()?;
        publish(self.store.as_ref(), &existing, next, "shared-catalog-sync")
    }

    fn sync_factory_reset(
        &self,
        global: &dyn ProjectStore,
        allowed: impl Fn(&ConfigurationRecord) -> bool,
    ) -> Result<()> {
        // A foreground reset and the background publisher can see the same
        // generation change. Only one needs to prepare its historical evidence.
        let _reset = self
            .configuration_reset
            .lock()
            .map_err(|error| err("storage", error.to_string()))?;
        let existing = self.store.configuration_snapshot()?;
        let known = global.configuration_snapshot()?;
        if !existing.needs_factory_reset_from(&known) {
            return Ok(());
        }
        let mut records = known.state.governance.clone();
        retain_closed_governance(&mut records, &allowed, &|target, present| {
            present.get(target).is_none()
        })?;
        let publication = self
            .store
            .prepare_configuration_reset(&records, existing.revision)?;
        let transfer = configuration_transfer_witness(self.store.as_ref())?;
        let digest = configuration_hash(&(
            "factory-reset-sync",
            self.store.namespace(),
            known.revision,
            existing.revision,
        ));
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("factory-reset-sync:{digest}"),
            fingerprint: digest,
            read_set: publication.read_set.merge([transfer])?,
            changes: publication.changes,
            result: json!({"ok":true}),
            time: now() as i64,
        })?;
        Ok(())
    }

    pub fn reset_domain_project_catalog(
        &self,
        global: &dyn ProjectStore,
        domain_sources: &[ConfigurationRecord],
        allowed: impl Fn(&ConfigurationRecord) -> bool,
    ) -> Result<()> {
        let _reset = self
            .configuration_reset
            .lock()
            .map_err(|error| err("storage", error.to_string()))?;
        let existing = self.store.configuration_snapshot()?;
        let known = global.configuration_snapshot()?;
        let mut records = known.state.governance.clone();
        retain_closed_governance(&mut records, &allowed, &|target, present| {
            present.get(target).is_none()
        })?;
        let mut temp = ProjectState {
            governance: records,
            ..ProjectState::default()
        };
        let generation = template_catalog_generation(&known.state);
        let mut adopted = Vec::new();
        for source in domain_sources {
            if !temp.governance.iter().any(|r| r.id == source.id) {
                temp.governance.push(source.clone());
                adopted.push(source.clone());
            }
        }
        crate::templates::publish_template_members(&mut temp, &adopted, generation);
        let publication = self
            .store
            .prepare_configuration_reset(&temp.governance, existing.revision)?;
        let transfer = configuration_transfer_witness(self.store.as_ref())?;
        let digest = configuration_hash(&(
            "domain-template-reset-sync",
            self.store.namespace(),
            known.revision,
            existing.revision,
            generation,
        ));
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("domain-reset-sync:{digest}"),
            fingerprint: digest,
            read_set: publication.read_set.merge([transfer])?,
            changes: publication.changes,
            result: json!({"ok":true}),
            time: now() as i64,
        })?;
        Ok(())
    }
}
