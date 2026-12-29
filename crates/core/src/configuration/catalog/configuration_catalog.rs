//! A disposable, configuration-only read model. Execution facts remain in ProjectStore.
use crate::*;
use std::collections::{BTreeMap, BTreeSet};

pub const CATALOG_RECORD_KINDS: &[&str] = &[
    "project_configuration",
    "work_configuration",
    "integration_project_configuration",
    "workflow_draft",
    "agent_instance",
    "agent_instance_retirement",
    "skill_package",
    "role_retirement",
    "configuration_retirement",
    "template_catalog_state",
    "template_catalog_member",
    "standard_archive",
    "standard_derivation",
    "integration_discovery",
    "integration_disabled",
    "integration_operation",
    "harness_materialization",
    "permission_origin",
    "permission_file_origin",
    "permission_source_selection",
];
pub fn catalog_kind(kind: &str) -> bool {
    template_definition_kind(kind)
        || matches!(kind, "permission_binding" | "permission_assignment")
        || CATALOG_RECORD_KINDS.contains(&kind)
}
pub fn catalog_record(record: &ConfigurationRecord) -> bool {
    record.is_definition() || CATALOG_RECORD_KINDS.contains(&record.r#type.as_str())
}

pub fn package_role_identity(record: &ConfigurationRecord) -> Option<&str> {
    // Domain bundles must namespace their Role identities. Built-in Roles and
    // identities allocated by role.create have no namespace.
    let identity = match record.r#type.as_str() {
        "role" | "role_retirement" => record.definition_id.as_str(),
        "template_catalog_member" if record.data["kind"] == "role" => {
            record.definition_id.rsplit_once(':')?.0
        }
        _ => return None,
    };
    identity.contains('.').then_some(identity)
}

/// An adapter may attach its memory reservation to the view's complete lifetime.
/// Old views can remain pinned by readers after eviction from the current cache.
pub trait SnapshotAllocation: Send + Sync {}

pub struct ConfigurationCatalogSnapshot {
    pub revision: u64,
    pub fingerprint: String,
    pub state: Arc<ProjectState>,
    pub repository_ready: bool,
    references: BTreeMap<String, usize>,
    kinds: BTreeMap<String, Vec<usize>>,
    heads: BTreeMap<(String, String), u64>,
    origins: BTreeMap<String, Value>,
    current: BTreeSet<String>,
    automation_sources: Arc<BTreeSet<Id>>,
    domain_catalog: bool,
    domain_namespace: Option<String>,
    historical_sources: BTreeSet<Id>,
    all_heads: BTreeMap<(String, String), u64>,
    retired_identities: BTreeSet<String>,
    retired_sources: BTreeSet<(String, String)>,
    archived_standards: BTreeMap<String, bool>,
    health: std::sync::OnceLock<Result<Value>>,
    memo: std::sync::Mutex<crate::configuration_queries::QueryMemo>,
    pub(crate) headers: crate::workflow_commits::HeaderMemo,
    _allocation: Option<Box<dyn SnapshotAllocation>>,
}
impl ConfigurationCatalogSnapshot {
    pub fn new(state: ProjectState, revision: u64, repository_ready: bool) -> Result<Self> {
        Self::observed(state, revision, repository_ready, |_| ())
    }
    pub fn observed<S>(
        state: ProjectState,
        revision: u64,
        repository_ready: bool,
        span: impl Fn(&'static str) -> S,
    ) -> Result<Self> {
        let mut state = {
            let _span = span("catalog.projection");
            let projected = catalog_projection(&state);
            drop(state);
            projected
        };
        {
            let _span = span("catalog.projected_views");
            state.refresh_configuration_views()?;
        }
        let fingerprint = {
            let _span = span("catalog.fingerprint");
            configuration_hash(&(&state.governance, &state.projects, repository_ready))
        };
        let _span = span("catalog.index");
        let mut snapshot = Self {
            revision,
            fingerprint,
            state: Arc::new(state),
            repository_ready,
            references: BTreeMap::new(),
            kinds: BTreeMap::new(),
            heads: BTreeMap::new(),
            origins: BTreeMap::new(),
            current: Default::default(),
            automation_sources: Default::default(),
            domain_catalog: false,
            domain_namespace: None,
            historical_sources: BTreeSet::new(),
            all_heads: Default::default(),
            retired_identities: Default::default(),
            retired_sources: Default::default(),
            archived_standards: Default::default(),
            health: Default::default(),
            memo: Default::default(),
            headers: Default::default(),
            _allocation: None,
        };
        let mut members: BTreeMap<(&str, &str), &ConfigurationRecord> = BTreeMap::new();
        for (index, record) in snapshot.state.governance.iter().enumerate() {
            snapshot.references.insert(record.id.clone(), index);
            snapshot
                .kinds
                .entry(record.r#type.clone())
                .or_default()
                .push(index);
            let head = snapshot
                .all_heads
                .entry((record.r#type.clone(), record.definition_id.clone()))
                .or_default();
            *head = (*head).max(record.version);
            if record.r#type == "template_catalog_member" {
                let key = (
                    record.definition_id.as_str(),
                    record.data["kind"].as_str().unwrap_or(""),
                );
                if members.get(&key).is_none_or(|old| {
                    old.data["generation"].as_u64().unwrap_or(0)
                        <= record.data["generation"].as_u64().unwrap_or(0)
                }) {
                    members.insert(key, record);
                }
            }
            if matches!(
                record.r#type.as_str(),
                "role_retirement" | "agent_instance_retirement"
            ) {
                snapshot
                    .retired_identities
                    .insert(record.definition_id.clone());
            }
            if record.r#type == "standard_archive" {
                snapshot.archived_standards.insert(
                    record.definition_id.clone(),
                    record.data["archived"] == true,
                );
            }
        }
        snapshot.retired_sources = snapshot
            .records("configuration_retirement")
            .filter_map(|record| snapshot.record(&record.definition_id))
            .map(|source| (source.r#type.clone(), source.definition_id.clone()))
            .collect();
        let generation = template_catalog_generation(&snapshot.state);
        for record in &snapshot.state.governance {
            let member = members
                .get(&(record.id.as_str(), template_member_kind(&record.r#type)))
                .copied();
            let current = if template_definition_kind(&record.r#type) {
                member
                    .and_then(|m| m.data["generation"].as_u64())
                    .unwrap_or(TEMPLATE_INITIAL_GENERATION)
                    == generation
            } else {
                template_record_current(&snapshot.state, record)
            };
            if current {
                snapshot.current.insert(record.id.clone());
                let head = snapshot
                    .heads
                    .entry((record.r#type.clone(), record.definition_id.clone()))
                    .or_default();
                *head = (*head).max(record.version);
            }
            let origin = if !current {
                "archived"
            } else if let Some(member) = member.filter(|m| m.data["template_key"].is_string()) {
                if member.data["source_hash"] == template_source_hash(record) {
                    "default"
                } else {
                    "modified"
                }
            } else if member.is_some_and(|m| m.data["origin"] == "existing") {
                "existing"
            } else {
                "custom"
            };
            snapshot.origins.insert(
                record.id.clone(),
                json!({"origin":origin,"template_key":member.map(|m|&m.data["template_key"])}),
            );
        }
        Ok(snapshot)
    }
    pub fn with_automation_sources(mut self, automation_sources: Arc<BTreeSet<Id>>) -> Self {
        if !automation_sources.is_empty() {
            self.fingerprint =
                configuration_hash(&(&self.fingerprint, automation_sources.as_ref()));
            self.automation_sources = automation_sources;
        }
        self
    }

    pub fn with_domain_defaults(mut self, defaults: &Value) -> Self {
        let Some(entries) = defaults.as_object().filter(|entries| !entries.is_empty()) else {
            return self;
        };
        let state = Arc::make_mut(&mut self.state);
        if let Some(record) = state
            .governance
            .iter_mut()
            .find(|r| r.id == TEMPLATE_CATALOG_STATE)
            && let Some(target) = record.data["defaults"].as_object_mut()
        {
            for (key, value) in entries {
                target.insert(key.clone(), value.clone());
            }
            record.content_hash = content_digest(&record.refs, &record.data);
            self.fingerprint = configuration_hash(&(&self.fingerprint, entries));
        }
        self
    }

    pub fn with_domain_namespace(mut self, namespace: String) -> Self {
        self.domain_catalog = true;
        self.domain_namespace = Some(namespace);
        self
    }

    pub fn is_listed(&self, record: &ConfigurationRecord) -> bool {
        let execution_workflow = |reference: &str| {
            [
                "execution-workflow.",
                "project-source.",
                "runtime-workflow.",
            ]
            .iter()
            .any(|prefix| reference.starts_with(prefix))
        };
        let unused_execution_source = (record.r#type == "workflow"
            && execution_workflow(&record.definition_id))
            || record.definition_id.starts_with("project-standard.")
            || (record.r#type == "standard"
                && reference_value(&record.refs, "root_workflow_refs")
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .any(execution_workflow));
        let superseded_domain_entry = matches!(record.r#type.as_str(), "standard" | "workflow")
            && self.is_historical_domain_source(record)
            && self
                .domain_namespace
                .as_ref()
                .is_some_and(|namespace| record.definition_id.starts_with(namespace))
            && self.records(&record.r#type).any(|source| {
                source.definition_id == record.definition_id
                    && source.version > record.version
                    && source.scope.is_global()
                    && self.is_current(source)
                    && !self.is_historical_domain_source(source)
            });
        !crate::templates::factory_source_archived(&record.id)
            && !self.automation_sources.contains(&record.id)
            && !unused_execution_source
            && !superseded_domain_entry
            && !(self.domain_catalog
                && record
                    .definition_id
                    .starts_with(crate::templates::CORE_WORKBENCH_PREFIX))
    }

    fn with_historical_sources(mut self, sources: BTreeSet<Id>) -> Self {
        if !sources.is_empty() {
            self.fingerprint = configuration_hash(&(&self.fingerprint, &sources));
            for id in &sources {
                if let Some(origin) = self.origins.get_mut(id) {
                    origin["origin"] = json!("archived");
                }
            }
            self.historical_sources = sources;
        }
        self
    }

    pub fn with_allocation(mut self, allocation: impl SnapshotAllocation + 'static) -> Self {
        self._allocation = Some(Box::new(allocation));
        self
    }
    pub fn record(&self, reference: &str) -> Option<&ConfigurationRecord> {
        self.references
            .get(reference)
            .map(|index| &self.state.governance[*index])
    }
    pub(crate) fn needs_factory_reset_from(&self, global: &Self) -> bool {
        // Local and global counters can advance independently before a project
        // is opened by this Host. Only the global reset is authoritative.
        template_hard_reset_generation(&global.state) > 0 && !self.same_factory_reset_as(global)
    }
    pub fn same_factory_reset_as(&self, other: &Self) -> bool {
        let generation = template_hard_reset_generation(&self.state);
        if generation != template_hard_reset_generation(&other.state) {
            return false;
        }
        match (
            crate::templates::template_hard_reset_id(&self.state),
            crate::templates::template_hard_reset_id(&other.state),
        ) {
            (None, None) if generation > 0 => true,
            (local, other) => local == other,
        }
    }
    pub fn records(&self, kind: &str) -> impl Iterator<Item = &ConfigurationRecord> {
        self.kinds
            .get(kind)
            .into_iter()
            .flatten()
            .map(|index| &self.state.governance[*index])
    }
    pub fn is_current_head(&self, record: &ConfigurationRecord) -> bool {
        self.heads
            .get(&(record.r#type.clone(), record.definition_id.clone()))
            .is_none_or(|version| record.version >= *version)
    }
    pub fn is_current(&self, record: &ConfigurationRecord) -> bool {
        self.current.contains(&record.id)
    }
    pub fn is_head(&self, record: &ConfigurationRecord) -> bool {
        self.all_heads
            .get(&(record.r#type.clone(), record.definition_id.clone()))
            .is_none_or(|version| record.version >= *version)
    }
    pub fn is_retired(&self, record: &ConfigurationRecord) -> bool {
        record.is_deleted_workflow_draft()
            || self.retired_identities.contains(&record.definition_id)
            || self
                .retired_sources
                .contains(&(record.r#type.clone(), record.definition_id.clone()))
    }
    pub fn is_archived(&self, record: &ConfigurationRecord) -> bool {
        // Earlier datasets keep exact pins for old discussions and signed rules.
        // Do not offer the retired factory copies as package-independent roles.
        matches!(
            record.id.as_str(),
            "builtin-devdesk-role-domain-analyst:1"
                | "builtin-devdesk-capability-domain-analyst:1"
                | "builtin-devdesk-agent-domain-analyst:1"
        ) || crate::templates::factory_source_archived(&record.id)
            || self.is_historical_domain_source(record)
            || !self.is_current(record)
            || (record.r#type == "standard"
                && self.archived_standards.get(&record.id) == Some(&true))
    }
    pub fn is_historical_domain_source(&self, record: &ConfigurationRecord) -> bool {
        self.historical_sources.contains(&record.id)
    }
    pub fn origin(&self, reference: &str) -> Option<&Value> {
        self.origins.get(reference)
    }
    pub fn cached_query(
        &self,
        key: String,
        build: impl FnOnce() -> Result<Value>,
    ) -> Result<Value> {
        if let Some(value) = self.memo.lock().unwrap().get(&key) {
            return Ok(value);
        }
        // Expensive work never holds the catalog or memo lock. Concurrent readers can use other keys.
        let value = build()?;
        self.memo.lock().unwrap().insert(key, &value);
        Ok(value)
    }
}

/// Configuration commits are compared without serializing or restoring execution history.
pub fn catalog_changed(before: &ProjectState, after: &ProjectState) -> bool {
    json!(before.projects) != json!(after.projects)
        || !before
            .governance
            .iter()
            .filter(|r| catalog_record(r))
            .eq(after.governance.iter().filter(|r| catalog_record(r)))
        || before
            .extension_table("extension_resources")
            .iter()
            .any(|w| w["affects_catalog"] == true)
            != after
                .extension_table("extension_resources")
                .iter()
                .any(|w| w["affects_catalog"] == true)
}

pub fn catalog_projection(state: &ProjectState) -> ProjectState {
    ProjectState {
        governance: state
            .governance
            .iter()
            .filter(|r| catalog_record(r))
            .cloned()
            .collect(),
        projects: state.projects.clone(),
        ..Default::default()
    }
}

struct CatalogView {
    catalog: Arc<ConfigurationCatalogSnapshot>,
    root: String,
    project: Option<String>,
    source: Arc<dyn ProjectStore>,
}
impl ResourceCommitStore for CatalogView {
    fn observe_query(&self, stage: &'static str) -> Box<dyn ports::QueryObservation> {
        self.source.observe_query(stage)
    }
    fn snapshot(&self) -> Result<ProjectState> {
        Ok(self.catalog.state.as_ref().clone())
    }
    fn root(&self) -> String {
        self.root.clone()
    }
    fn project_id(&self) -> Option<String> {
        self.project.clone()
    }
}
impl CatalogStore for CatalogView {
    fn configuration_snapshot(&self) -> Result<Arc<ConfigurationCatalogSnapshot>> {
        Ok(self.catalog.clone())
    }
}
impl EntityStore for CatalogView {}
impl WorkflowReadStore for CatalogView {}
impl RuntimeQueueStore for CatalogView {}
impl ExtensionStateStore for CatalogView {}
impl Engine {
    pub fn configuration_status_at(
        &self,
        catalog: Arc<ConfigurationCatalogSnapshot>,
    ) -> Result<Value> {
        catalog
            .health
            .get_or_init(|| {
                self.at_configuration(catalog.clone())
                    .project_configuration_status()
            })
            .clone()
    }
    /// Reuse one pinned configuration view across existing pure query implementations.
    pub fn at_configuration(&self, catalog: Arc<ConfigurationCatalogSnapshot>) -> Self {
        Self {
            pending_journals: self.pending_journals.clone(),
            effect_in_flight: self.effect_in_flight.clone(),
            configuration_reset: std::sync::Mutex::new(()),
            driver_indexes: Default::default(),
            runtime_callback_cursors: Default::default(),
            experience_cursor: Default::default(),
            workflow_intent_cursor: Default::default(),
            provider_tool_cursor: Default::default(),
            provider_poll_cursor: Default::default(),
            unjournaled_provider_polls: self.unjournaled_provider_polls.clone(),
            unjournaled_context_observations: self.unjournaled_context_observations.clone(),
            conversation_capture_cursor: Default::default(),
            session_schedule: Default::default(),
            context_call_cursor: Default::default(),
            peer_cursor: Default::default(),
            tool_cursor: Default::default(),
            store: Arc::new(CatalogView {
                catalog,
                root: self.store.root(),
                project: self.store.project_id(),
                source: self.store.clone(),
            }),
            context_reader: self.context_reader.clone(),
            manager_services: self.manager_services.clone(),
            configuration_backend: self.configuration_backend.clone(),
            tool_executor: self.tool_executor.clone(),
            domain_reader: self.domain_reader.clone(),
            artifacts: self.artifacts.clone(),
            harness: self.harness.clone(),
            provider_gate: Default::default(),
            extension_services: self.extension_services.clone(),
        }
    }
}

pub fn compose_configuration_catalog(
    global: &ConfigurationCatalogSnapshot,
    local: &ConfigurationCatalogSnapshot,
    project: &str,
) -> Result<ConfigurationCatalogSnapshot> {
    let mut state = local.state.as_ref().clone();
    let package_roles: BTreeSet<_> = global
        .records("role")
        .filter_map(package_role_identity)
        .collect();
    // A new revision of the same domain can remove a Role from the directory.
    // Its old project bindings still need the exact locally adopted source.
    state.governance.retain(|record| {
        package_role_identity(record).is_none_or(|role| {
            package_roles.contains(role)
                || global
                    .domain_namespace
                    .as_ref()
                    .is_some_and(|namespace| role.starts_with(namespace))
        })
    });
    // A hard reset may recreate IDs such as permission bindings at revision one.
    // The independent snapshots can straddle either side of the reset.
    if local.same_factory_reset_as(global)
        && state.projects.iter().all(|p| p.execution_mode == "live")
    {
        for record in global.state.governance.iter().filter(|r| {
            // Membership is local catalog metadata and is reconciled below.
            r.r#type != "template_catalog_member"
                && r.immutable
                && (r.r#type == "role"
                    || r.r#type == "role_retirement"
                    || configuration_visible(&global.state, r, Some(project)))
        }) {
            if let Some(existing) = state.governance.iter_mut().find(|r| r.id == record.id) {
                *existing = record.clone();
            } else {
                state.governance.push(record.clone());
            }
        }
        copy_template_catalog(&global.state, &mut state)?;
        // Shared mutable drafts are read from their owning store, never published by a reader.
        for draft in global
            .records("workflow_draft")
            .filter(|r| r.scope == Scope::global())
        {
            state.governance.retain(|r| r.id != draft.id);
            state.governance.push(draft.clone());
        }
    }

    let historical_sources = state
        .governance
        .iter()
        .filter(|r| {
            global.historical_sources.contains(&r.id)
                || (global.domain_catalog
                    && r.is_definition()
                    && r.scope.is_global()
                    && global.record(&r.id).is_none())
        })
        .map(|r| r.id.clone())
        .collect();
    let mut catalog =
        ConfigurationCatalogSnapshot::new(state, local.revision, local.repository_ready)?
            .with_automation_sources(global.automation_sources.clone())
            .with_historical_sources(historical_sources);
    catalog.domain_catalog = global.domain_catalog;
    catalog.domain_namespace = global.domain_namespace.clone();
    Ok(catalog)
}

/// Retain records matching `visible` and drop any record that transitively refers to
/// a hidden record, so the remaining slice remains a closed configuration graph.
pub fn retain_visible_governance(
    governance: &mut Vec<ConfigurationRecord>,
    visible: &dyn Fn(&ConfigurationRecord) -> bool,
) -> Result<()> {
    let mut hidden = BTreeSet::new();
    let mut kept = Vec::with_capacity(governance.len());
    for record in std::mem::take(governance) {
        if visible(&record) {
            kept.push(record);
        } else {
            hidden.insert(record.id);
        }
    }
    *governance = kept;
    if hidden.is_empty() {
        return Ok(());
    }
    loop {
        let mut next = Vec::with_capacity(governance.len());
        let mut newly_hidden = Vec::new();
        for record in std::mem::take(governance) {
            let drop_record = (matches!(
                record.r#type.as_str(),
                "template_catalog_member" | "configuration_retirement" | "standard_archive"
            ) && hidden.contains(&record.definition_id))
                || configuration_edges(&record)?
                    .iter()
                    .any(|edge| hidden.contains(&edge.to));
            if drop_record {
                newly_hidden.push(record.id);
            } else {
                next.push(record);
            }
        }
        *governance = next;
        if newly_hidden.is_empty() {
            break;
        }
        hidden.extend(newly_hidden);
    }
    Ok(())
}

/// Retain records matching `visible` and drop any record whose live references target
/// either a hidden record or an unresolved external reference identified by `unresolved_ref`.
pub fn retain_closed_governance(
    governance: &mut Vec<ConfigurationRecord>,
    visible: &dyn Fn(&ConfigurationRecord) -> bool,
    unresolved_ref: &dyn Fn(&str, &BTreeSet<String>) -> bool,
) -> Result<()> {
    let mut hidden = BTreeSet::new();
    let mut kept = Vec::with_capacity(governance.len());
    for record in std::mem::take(governance) {
        if visible(&record) {
            kept.push(record);
        } else {
            hidden.insert(record.id);
        }
    }
    *governance = kept;
    loop {
        let present: BTreeSet<String> = governance.iter().map(|r| r.id.clone()).collect();
        let mut next = Vec::with_capacity(governance.len());
        let mut newly_hidden = Vec::new();
        for record in std::mem::take(governance) {
            let drop_record = (matches!(
                record.r#type.as_str(),
                "template_catalog_member" | "configuration_retirement" | "standard_archive"
            ) && hidden.contains(&record.definition_id))
                || configuration_edges(&record)?
                    .iter()
                    .any(|edge| hidden.contains(&edge.to) || unresolved_ref(&edge.to, &present));
            if drop_record {
                newly_hidden.push(record.id);
            } else {
                next.push(record);
            }
        }
        *governance = next;
        if newly_hidden.is_empty() {
            break;
        }
        hidden.extend(newly_hidden);
    }
    Ok(())
}

/// Include active domain sources and discoverable project Roles in one read view.
pub fn compose_configuration_directory(
    global: &ConfigurationCatalogSnapshot,
    domain_sources: &[ConfigurationRecord],
    domain_defaults: Option<&Value>,
    projects: &[Arc<ConfigurationCatalogSnapshot>],
    include_project: impl Fn(&str) -> bool,
    domain_record: impl Fn(&ConfigurationRecord) -> bool,
) -> Result<ConfigurationCatalogSnapshot> {
    let mut state = global.state.as_ref().clone();
    // Package defaults and sources can pin platform entries. Retain the exact dependency closure
    // for resolution without adding workbench-only entries to the domain's public index.
    let used: Vec<_> = domain_sources.iter().map(|r| (&r.refs, &r.data)).collect();
    let roots = json!([domain_defaults, used]);
    let pinned: BTreeSet<_> = crate::templates::pinned_template_records(&state, Some(&roots))
        .into_iter()
        .map(|source| source.id)
        .collect();
    let package_roles: BTreeSet<_> = domain_sources
        .iter()
        .filter_map(package_role_identity)
        .collect();
    // A copy of a domain's source that the global catalog adopted shows only while the
    // active domain provides that source; its template member follows it.
    let provided: BTreeSet<_> = domain_sources
        .iter()
        .map(|source| source.definition_id.as_str())
        .collect();
    fn source_identity(record: &ConfigurationRecord) -> &str {
        match record.r#type.as_str() {
            "template_catalog_member" => record
                .definition_id
                .rsplit_once(':')
                .map_or(record.definition_id.as_str(), |(base, _)| base),
            _ => record.definition_id.as_str(),
        }
    }
    let visible = |record: &ConfigurationRecord| {
        record.scope.project_id().is_none_or(&include_project)
            && (domain_sources.is_empty()
                || pinned.contains(&record.id)
                || !source_identity(record).starts_with(crate::templates::CORE_WORKBENCH_PREFIX))
            && package_role_identity(record).is_none_or(|role| package_roles.contains(role))
            && (!domain_record(record) || provided.contains(source_identity(record)))
    };
    let domain_source_ids: BTreeSet<String> = domain_sources
        .iter()
        .map(|source| source.id.clone())
        .collect();
    let unresolved_domain_ref = |target: &str, present: &BTreeSet<String>| {
        if present.contains(target) || domain_source_ids.contains(target) {
            return false;
        }
        let identity = target.rsplit_once(':').map_or(target, |(base, _)| base);
        let probe = ConfigurationRecord {
            id: target.to_owned(),
            r#type: String::new(),
            definition_id: identity.to_owned(),
            scope: Scope::global(),
            name: String::new(),
            version: 1,
            supersedes: None,
            content_hash: String::new(),
            refs: References::new(),
            data: Value::Null,
            immutable: true,
            revision: 1,
            created_at: 0,
        };
        domain_record(&probe)
    };
    retain_closed_governance(&mut state.governance, &visible, &unresolved_domain_ref)?;
    let mut known: BTreeMap<String, String> = state
        .governance
        .iter()
        .map(|r| (r.id.clone(), r.content_hash.clone()))
        .collect();
    for source in domain_sources {
        if known.contains_key(&source.id) {
            if let Some(existing) = state.governance.iter_mut().find(|r| r.id == source.id) {
                *existing = source.clone();
            }
            known.insert(source.id.clone(), source.content_hash.clone());
        } else {
            known.insert(source.id.clone(), source.content_hash.clone());
            state.governance.push(source.clone());
        }
    }
    if !domain_sources.is_empty() {
        register_template_members(&mut state, template_catalog_generation(&global.state));
    }
    for project in projects
        .iter()
        .filter(|project| project.same_factory_reset_as(global))
    {
        for role in project
            .state
            .governance
            .iter()
            .filter(|r| matches!(r.r#type.as_str(), "role" | "role_retirement"))
            .filter(|r| package_role_identity(r).is_none())
            .filter(|r| visible(r))
        {
            if !domain_sources.is_empty() && role.scope.is_global() && !known.contains_key(&role.id)
            {
                continue;
            }
            if !known.contains_key(&role.id) {
                known.insert(role.id.clone(), role.content_hash.clone());
                state.governance.push(role.clone());
            }
            if let Some(member) = template_catalog_member(&project.state, role)
                && !known.contains_key(&member.id)
            {
                known.insert(member.id.clone(), member.content_hash.clone());
                state.governance.push(member.clone());
            }
        }
    }
    let mut catalog = ConfigurationCatalogSnapshot::new(state, global.revision, false)?;
    catalog.domain_catalog = !domain_sources.is_empty();
    if let Some(defaults) = domain_defaults {
        catalog = catalog.with_domain_defaults(defaults);
    }
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::governance::record;

    #[test]
    fn software_development_lists_only_current_engineering_entries_even_with_archived_items() {
        let scope = Scope::project("project");
        let entry = |kind: &str, identity: &str, version, scope| {
            record(
                kind,
                identity.into(),
                scope,
                identity.into(),
                version,
                None,
                json!({}),
                true,
            )
        };
        let standard = "software-development.standard-engineering-delivery";
        let feature = "software-development.workflow-feature-development";
        let old = entry("standard", standard, 15, Scope::global());
        let generated = entry("workflow", "execution-workflow.generated", 1, scope);
        let current = [
            entry("standard", standard, 17, Scope::global()),
            entry("workflow", feature, 17, Scope::global()),
            entry(
                "workflow",
                "software-development.workflow-task-development",
                14,
                Scope::global(),
            ),
        ];
        let global = ConfigurationCatalogSnapshot::new(
            ProjectState {
                governance: current.to_vec(),
                ..Default::default()
            },
            1,
            true,
        )
        .unwrap()
        .with_domain_namespace("software-development.".into());
        let local = ConfigurationCatalogSnapshot::new(
            ProjectState {
                governance: vec![old.clone(), generated.clone()],
                ..Default::default()
            },
            1,
            true,
        )
        .unwrap();
        let view = compose_configuration_catalog(&global, &local, "project").unwrap();
        let rows = crate::configuration_index(
            &view,
            &json!({"include_archived":true,"include_history":true}),
            Some("project"),
        )
        .unwrap();
        let ids = rows["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| record["id"].as_str().unwrap())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            ids,
            current.iter().map(|record| record.id.as_str()).collect()
        );
        assert_eq!(view.record(&old.id), Some(&old));
        assert_eq!(view.record(&generated.id), Some(&generated));
    }

    #[test]
    fn imported_global_sources_remain_readable_as_history_in_a_domain_project() {
        let role = |id: &str, scope| {
            record(
                "role",
                id.into(),
                scope,
                "Reviewer".into(),
                1,
                None,
                json!({"instructions":"Review the result."}),
                true,
            )
        };
        let project_copy = role("old-project-global-reviewer", Scope::global());
        let prior_revision = role("software-development.role-former-reviewer", Scope::global());
        let foreign_role = role("another-domain.role-reviewer", Scope::global());
        let project_role = role("project-reviewer", Scope::project("project"));
        let packaged = role("software-development.role-reviewer", Scope::global());
        let global = ConfigurationCatalogSnapshot::new(ProjectState::default(), 1, false).unwrap();
        let local = Arc::new(
            ConfigurationCatalogSnapshot::new(
                ProjectState {
                    governance: vec![
                        project_copy.clone(),
                        project_role.clone(),
                        prior_revision.clone(),
                        foreign_role.clone(),
                    ],
                    ..Default::default()
                },
                1,
                true,
            )
            .unwrap(),
        );
        let directory = compose_configuration_directory(
            &global,
            std::slice::from_ref(&packaged),
            None,
            std::slice::from_ref(&local),
            |_| true,
            |_| false,
        )
        .unwrap()
        .with_domain_namespace("software-development.".into());
        assert!(directory.record(&project_copy.id).is_none());
        assert!(directory.record(&prior_revision.id).is_none());
        let view = compose_configuration_catalog(&directory, &local, "project").unwrap();
        let sources =
            crate::configuration_index(&view, &json!({"kind":"role"}), Some("project")).unwrap();
        let ids = sources["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            ids,
            BTreeSet::from([packaged.id.as_str(), project_role.id.as_str()])
        );
        assert_eq!(view.record(&project_copy.id), Some(&project_copy));
        assert!(view.is_archived(&project_copy));
        assert_eq!(view.record(&prior_revision.id), Some(&prior_revision));
        assert!(view.is_archived(&prior_revision));
        assert!(view.record(&foreign_role.id).is_none());
    }

    #[test]
    fn domain_defaults_resolve_only_pinned_workbench_dependencies_without_listing_them() {
        let role = |id: &str| {
            record(
                "role",
                id.into(),
                Scope::global(),
                id.into(),
                1,
                None,
                json!({"instructions":"Review."}),
                true,
            )
        };
        let pinned = role("builtin-devdesk-reviewer");
        let other = role("builtin-devdesk-editor");
        let package = role("sample-domain.reviewer");
        let global = ConfigurationCatalogSnapshot::new(
            ProjectState {
                governance: vec![pinned.clone(), other.clone()],
                ..Default::default()
            },
            1,
            false,
        )
        .unwrap();
        let defaults = json!({"role_ref":pinned.id});
        let view = compose_configuration_directory(
            &global,
            std::slice::from_ref(&package),
            Some(&defaults),
            &[],
            |_| true,
            |_| false,
        )
        .unwrap();
        assert_eq!(view.record(&pinned.id), Some(&pinned));
        assert!(view.record(&other.id).is_none());
        assert!(!view.is_listed(&pinned));
        assert!(view.is_listed(&package));
    }

    #[test]
    fn what_a_package_source_refers_to_resolves_in_its_domain() {
        let spec = |id: &str| {
            let data = json!({"schema_version":3,"body":"Text.","checks":[]});
            record(
                "spec",
                id.into(),
                Scope::global(),
                id.into(),
                1,
                None,
                data,
                true,
            )
        };
        let used = spec("builtin-devdesk-spec-text");
        let other = spec("builtin-devdesk-spec-other");
        let capability = crate::governance::record_with_refs(
            "capability",
            "sample-domain.capability".into(),
            Scope::global(),
            "Coordinate".into(),
            1,
            None,
            References::from([("spec_refs".into(), json!([used.id]))]),
            json!({}),
            true,
        );
        let kernel = ProjectState {
            governance: vec![used.clone(), other.clone()],
            ..Default::default()
        };
        let global = ConfigurationCatalogSnapshot::new(kernel, 1, false).unwrap();
        let view = compose_configuration_directory(
            &global,
            std::slice::from_ref(&capability),
            Some(&json!({"capability_ref":capability.id})),
            &[],
            |_| true,
            |_| false,
        )
        .unwrap();
        assert_eq!(view.record(&used.id), Some(&used));
        assert!(!view.is_listed(&used));
        assert!(view.record(&other.id).is_none());
    }

    #[test]
    fn global_catalog_keeps_agent_sources_whose_package_is_temporarily_unavailable() {
        let packaged = record(
            "skill",
            "sample-domain.skill".into(),
            Scope::global(),
            "Domain skill".into(),
            1,
            None,
            json!({"body":"Follow the domain rules.","rules":[]}),
            true,
        );
        let kernel = record(
            "role",
            "builtin-role-writer".into(),
            Scope::global(),
            "Writer".into(),
            1,
            None,
            json!({"instructions":"Write."}),
            true,
        );
        let packaged_role = record(
            "role",
            "sample-domain.reviewer".into(),
            Scope::global(),
            "Reviewer".into(),
            1,
            None,
            json!({"instructions":"Review."}),
            true,
        );
        // A global definition written while the domain was active refers to the copy.
        let capability = crate::governance::record_with_refs(
            "capability",
            "global-review-capability".into(),
            Scope::global(),
            "Review capability".into(),
            1,
            None,
            References::from([
                ("harness_ref".into(), json!("builtin-harness:1")),
                ("model_ref".into(), json!("builtin-model:1")),
                ("skills".into(), json!([packaged.id])),
                ("tools".into(), json!([])),
            ]),
            json!({}),
            true,
        );
        // The Role is supplied only by the package. The global store has the Agent record.
        let agent = crate::governance::record_with_refs(
            "agent",
            "global-reviewer-agent".into(),
            Scope::global(),
            "Reviewer agent".into(),
            1,
            None,
            References::from([
                ("role_ref".into(), json!(packaged_role.id)),
                ("capability_ref".into(), json!(capability.id)),
            ]),
            json!({}),
            true,
        );
        let global = ConfigurationCatalogSnapshot::new(
            ProjectState {
                governance: vec![
                    packaged.clone(),
                    capability.clone(),
                    agent.clone(),
                    kernel.clone(),
                ],
                ..Default::default()
            },
            1,
            false,
        )
        .unwrap();
        assert!(global.record(&agent.id).is_some());
        assert!(
            !global
                .state
                .definitions
                .iter()
                .any(|row| row.id == agent.id)
        );
        assert!(global.state.resolve_agent(&agent.id).is_err());
        let is_domain =
            |record: &ConfigurationRecord| record.definition_id.starts_with("sample-domain.");

        let active = compose_configuration_directory(
            &global,
            &[packaged.clone(), packaged_role.clone()],
            None,
            &[],
            |_| true,
            is_domain,
        )
        .unwrap();
        for id in [
            &packaged.id,
            &packaged_role.id,
            &capability.id,
            &agent.id,
            &kernel.id,
        ] {
            assert!(active.record(id).is_some(), "{id} is visible while active");
        }
        assert_eq!(
            active.state.resolve_agent(&agent.id).unwrap().role,
            packaged_role.definition_id
        );

        let inactive =
            compose_configuration_directory(&global, &[], None, &[], |_| true, is_domain).unwrap();
        assert!(inactive.record(&packaged.id).is_none());
        assert!(inactive.record(&packaged_role.id).is_none());
        assert!(inactive.record(&capability.id).is_none());
        assert!(inactive.record(&agent.id).is_none());
        assert!(inactive.record(&kernel.id).is_some());
    }

    #[test]
    fn packaged_role_composition_preserves_project_membership() {
        let role = record(
            "role",
            "test-domain.reviewer".into(),
            Scope::global(),
            "Reviewer".into(),
            1,
            None,
            json!({"instructions":"Review the current result."}),
            true,
        );
        let mut project = ProjectState::default();
        project.governance.push(role.clone());
        register_template_members(&mut project, TEMPLATE_INITIAL_GENERATION);
        let member = template_catalog_member(&project, &role).unwrap();
        let member_id = member.id.clone();

        // A shared directory can first discover the role without its membership.
        let mut directory = ProjectState::default();
        directory.governance.push(role);
        copy_template_catalog(&ProjectState::default(), &mut directory).unwrap();
        let global = ConfigurationCatalogSnapshot::new(directory, 1, false).unwrap();
        let local = ConfigurationCatalogSnapshot::new(project, 1, true).unwrap();
        assert_ne!(
            global.record(&member_id).unwrap().content_hash,
            local.record(&member_id).unwrap().content_hash
        );

        let composed = compose_configuration_catalog(&global, &local, "project").unwrap();
        assert_eq!(
            composed.record(&member_id).unwrap(),
            local.record(&member_id).unwrap()
        );

        // Older hosts could publish package Roles into the shared catalog.
        let core = compose_configuration_directory(
            &global,
            &[],
            None,
            &[Arc::new(local)],
            |_| true,
            |_| false,
        )
        .unwrap();
        assert_eq!(core.records("role").count(), 0);
        assert!(core.record(&member_id).is_none());
        let core_project = compose_configuration_catalog(&core, &composed, "project").unwrap();
        assert_eq!(core_project.records("role").count(), 0);
        assert!(core_project.record(&member_id).is_none());
    }
}
