//! Publication of a complete configuration candidate. Only configuration
//! records are compared; execution history is never loaded or diffed here.
use crate::{concurrency::*, *};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

thread_local! {
    static EPHEMERAL_DOMAIN_SOURCES: RefCell<Vec<ConfigurationRecord>> = const { RefCell::new(Vec::new()) };
}

struct EphemeralDomainSourcesGuard {
    previous: Vec<ConfigurationRecord>,
}

impl Drop for EphemeralDomainSourcesGuard {
    fn drop(&mut self) {
        let previous = std::mem::take(&mut self.previous);
        EPHEMERAL_DOMAIN_SOURCES.with(|cell| {
            *cell.borrow_mut() = previous;
        });
    }
}

/// Overlays read-only domain package sources in memory for global configuration commands
/// without ever writing copies of domain sources into `global.sqlite3`.
pub fn with_ephemeral_domain_sources<T>(
    sources: Vec<ConfigurationRecord>,
    f: impl FnOnce() -> T,
) -> T {
    let previous =
        EPHEMERAL_DOMAIN_SOURCES.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), sources));
    let _guard = EphemeralDomainSourcesGuard { previous };
    f()
}

fn current_ephemeral_domain_sources() -> Vec<ConfigurationRecord> {
    EPHEMERAL_DOMAIN_SOURCES.with(|cell| cell.borrow().clone())
}

pub struct ConfigurationPublication {
    pub read_set: ReadSet,
    pub changes: Vec<ResourceChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ConfigurationWorkFact {
    pub work: WorkReference,
    pub scope: Scope,
    pub owner: ResourceSnapshot,
    pub read_set: ReadSet,
}

/// Two catalog copies of the same immutable record carry the same content and
/// content hash: only the per-store meta columns (`revision`, `created_at`) can
/// differ between stores. Normalizing those meta columns turns the whole-row
/// comparison into an exact content identity check (record id included), so an
/// identical copy never republishes over the stored row.
pub(crate) fn same_immutable_content(a: &ConfigurationRecord, b: &ConfigurationRecord) -> bool {
    ConfigurationRecord {
        revision: b.revision,
        created_at: b.created_at,
        ..a.clone()
    } == *b
}

/// A row revision counts one store's writes, so a copy taken from another store
/// can differ in it alone; publishing that would never settle. Two catalog
/// copies of the same immutable record can likewise only differ in the
/// per-store meta columns (`revision`/`created_at`), and rewriting either row
/// would trip the immutability trigger without changing any content, so such
/// pairs count as unchanged.
fn content_changed(old: &ConfigurationRecord, new: &ConfigurationRecord) -> bool {
    if new.is_source_definition() {
        // Derived fields (history link, row revision) are not source content.
        old.source() != new.source()
    } else if old.immutable && new.immutable {
        !same_immutable_content(old, new)
    } else {
        old != new
            && *old
                != ConfigurationRecord {
                    revision: old.revision,
                    ..new.clone()
                }
    }
}

/// The caller pins the complete catalog used by its pure configuration rules.
/// Graph-wide validation reads the catalog predicate; exact source heads and
/// changed rows retain their own CAS identities in the same short commit.
pub fn prepare_configuration_publication(
    store: &dyn ProjectStore,
    before: &ConfigurationCatalogSnapshot,
    candidate: &ConfigurationCatalogSnapshot,
) -> Result<ConfigurationPublication> {
    require(
        before.state.projects.len() == candidate.state.projects.len()
            && before
                .state
                .projects
                .iter()
                .all(|p| candidate.state.projects.iter().any(|n| n.id == p.id)),
        "配置发布不能增加或删除项目",
    )?;
    let projects = candidate
        .state
        .projects
        .iter()
        .filter(|p| {
            before
                .state
                .projects
                .iter()
                .find(|old| old.id == p.id)
                .is_some_and(|old| json!(old) != json!(p))
        })
        .collect::<Vec<_>>();
    let old: BTreeMap<_, _> = before.state.governance.iter().map(|r| (&r.id, r)).collect();
    require(
        old.keys().all(|id| candidate.record(id).is_some()),
        "配置源及目录记录不能删除",
    )?;
    let selected = candidate
        .state
        .governance
        .iter()
        .filter(|r| old.get(&r.id).is_none_or(|v| content_changed(v, r)))
        .collect::<Vec<_>>();
    let mut keys = vec![ResourceKey::new("catalog_clock", "configuration")];
    keys.extend(projects.iter().map(|p| ResourceKey::new("project", &p.id)));
    let mut heads = BTreeMap::new();
    for row in &selected {
        require(catalog_record(row), "候选目录包含运行事实")?;
        if row.is_definition()
            || matches!(
                row.r#type.as_str(),
                "project_configuration" | "integration_project_configuration"
            )
        {
            keys.push(ResourceKey::new("source", &row.id));
            let head = ResourceKey::new("source_head", &row.definition_id);
            heads
                .entry(head)
                .and_modify(|r: &mut &ConfigurationRecord| {
                    if row.version > r.version {
                        *r = row
                    }
                })
                .or_insert(row);
        } else {
            keys.push(ResourceKey::new("governance", &row.id));
        }
    }
    keys.extend(heads.keys().cloned());
    let rows = store.read_resources(&keys)?;
    require(
        rows.len() == keys.len() && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
        "配置发布版本读取不完整",
    )?;
    if rows[0].revision != before.revision {
        return Err(err("revision_conflict", "配置目录已变化，请重新载入并合并")
            .technical_not_applied()
            .with_context(
                "prepare_configuration_publication",
                json!({"resource": keys[0], "expected_revision": before.revision, "actual_revision": rows[0].revision}),
            ));
    }
    let mut guards = rows
        .iter()
        .map(|r| ResourceVersion {
            resource: r.resource.clone(),
            revision: r.revision,
        })
        .collect::<Vec<_>>();
    let snapshots = rows
        .iter()
        .map(|r| (&r.resource, r))
        .collect::<BTreeMap<_, _>>();
    let mut changes = Vec::new();
    for project in projects {
        let key = ResourceKey::new("project", &project.id);
        let old = before
            .state
            .projects
            .iter()
            .find(|p| p.id == project.id)
            .unwrap();
        require(
            snapshots[&key].revision == old.revision && project.revision == old.revision + 1,
            "项目配置必须按原版本推进一次",
        )?;
        changes.push(ResourceChange {
            resource: key,
            value: json!(project),
        });
    }
    for row in selected {
        if row.is_definition()
            || matches!(
                row.r#type.as_str(),
                "project_configuration" | "integration_project_configuration"
            )
        {
            let key = ResourceKey::new("source", &row.id);
            changes.push(ResourceChange {
                resource: key,
                value: json!(row.source()),
            });
        } else {
            let key = ResourceKey::new("governance", &row.id);
            let original = snapshots[&key];
            match old.get(&row.id) {
                Some(previous) => require(
                    original.revision == previous.revision,
                    "配置目录原记录已变化",
                )?,
                None => require(original.revision == 0, "配置目录新记录已经存在")?,
            }
            let mut next = row.clone();
            next.revision = original.revision + 1;
            changes.push(ResourceChange {
                resource: key,
                value: store.encode_configuration_record(candidate, &next)?,
            });
        }
    }
    for (head, row) in heads {
        if snapshots[&head].value.as_ref().is_some_and(|current| {
            current["revision"]
                .as_u64()
                .is_some_and(|r| r >= row.version)
        }) {
            continue;
        }
        changes.push(ResourceChange {
            resource: head,
            value: json!({"reference":row.id}),
        });
    }
    // Deduplicate witnesses without refreshing any original version.
    let mut seen = BTreeSet::new();
    guards.retain(|g| seen.insert(g.resource.clone()));
    Ok(ConfigurationPublication {
        read_set: ReadSet::new(guards)?,
        changes,
    })
}

pub fn configuration_transfer_witness(store: &dyn ProjectStore) -> Result<ResourceVersion> {
    let key = ResourceKey::new("configuration_transfers_active", "configuration");
    let rows = store.read_resources(std::slice::from_ref(&key))?;
    require(
        rows.len() == 1 && rows[0].resource == key,
        "跨库发布谓词读取不完整",
    )?;
    if !rows[0]
        .value
        .as_ref()
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        return Err(err(
            "configuration_transfer_pending",
            "有待完成的跨库配置操作，请先完成或取消",
        ));
    }
    Ok(ResourceVersion {
        resource: key,
        revision: rows[0].revision,
    })
}

impl Engine {
    pub(crate) fn configuration_work_facts(
        &self,
        change: &ConfigurationChangeSet,
    ) -> Result<BTreeMap<Id, ConfigurationWorkFact>> {
        let mut facts = BTreeMap::new();
        let project = self.store.project_id();
        let mut selected = BTreeSet::new();
        for operation in &change.operations {
            if let ConfigurationOperation::SelectProject { project_id, .. } = operation {
                require(
                    selected.insert(project_id.clone()),
                    "同一变更集不能重复选择工作配置",
                )?;
            }
            let ConfigurationOperation::SelectWork {
                owner_id,
                expected_revision,
                ..
            } = operation
            else {
                continue;
            };
            require(
                selected.insert(owner_id.clone()),
                "同一变更集不能重复选择工作配置",
            )?;
            let project = project
                .as_deref()
                .ok_or_else(|| err("project_required", "工作配置需要项目"))?;
            let keys = [
                ResourceKey::new("project", owner_id),
                ResourceKey::new("governance", domain_entity_key(project, owner_id)),
                ResourceKey::new("workflows_for_owner", owner_id),
            ];
            let rows = self.store.read_resources(&keys)?;
            require(
                rows.len() == 3 && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
                "工作选择原事实读取不完整",
            )?;
            require(
                rows[2].value.as_ref().is_some_and(|v| v["exists"] == false),
                "工作已经开始，请通过计划变更切换规范",
            )?;
            let owners = rows[..2]
                .iter()
                .filter(|r| r.value.is_some())
                .collect::<Vec<_>>();
            require(owners.len() == 1, "工作对象不存在或身份有歧义")?;
            let owner = (*owners[0]).clone();
            let raw = owner.value.as_ref().unwrap();
            if owner.revision != *expected_revision {
                return Err(err(
                    "revision_conflict",
                    "原工作版本已改变，请重新预演并保留草稿",
                ));
            }
            let versions = rows
                .iter()
                .map(|r| ResourceVersion {
                    resource: r.resource.clone(),
                    revision: r.revision,
                })
                .collect::<Vec<_>>();
            let (work, scope) = match owner.resource.kind.as_str() {
                "project" => {
                    require(owner_id == project, "工作对象跨项目")?;
                    (
                        WorkReference::Project {
                            id: owner_id.clone(),
                        },
                        Scope::project(project),
                    )
                }
                "governance" => {
                    require(
                        crate::domain_entities::live_entity_record(raw)
                            && serde_json::from_value::<Scope>(raw["scope"].clone())
                                .is_ok_and(|scope| scope == Scope::project(project)),
                        "领域对象不属于此项目",
                    )?;
                    (
                        WorkReference::Entity {
                            id: owner_id.clone(),
                            project: project.into(),
                        },
                        Scope::project(project),
                    )
                }
                _ => return Err(err("invalid_scope", "无效工作归属")),
            };
            facts.insert(
                owner_id.clone(),
                ConfigurationWorkFact {
                    work,
                    scope,
                    owner,
                    read_set: ReadSet::new(versions)?,
                },
            );
        }
        Ok(facts)
    }

    pub(crate) fn configuration_publication_base(
        &self,
    ) -> Result<Arc<ConfigurationCatalogSnapshot>> {
        let before_store = self.store.configuration_snapshot()?;
        let ephemeral = if self.store.project_id().is_none() {
            current_ephemeral_domain_sources()
        } else {
            Vec::new()
        };
        if ephemeral.is_empty() {
            Ok(before_store)
        } else {
            let mut overlaid = before_store.state.as_ref().clone();
            let mut existing: BTreeSet<String> =
                overlaid.governance.iter().map(|r| r.id.clone()).collect();
            for source in ephemeral {
                if existing.insert(source.id.clone()) {
                    overlaid.governance.push(source);
                }
            }
            register_template_members(
                &mut overlaid,
                template_catalog_generation(&before_store.state),
            );
            Ok(Arc::new(ConfigurationCatalogSnapshot::new(
                overlaid,
                before_store.revision,
                before_store.repository_ready,
            )?))
        }
    }

    pub(crate) fn native_configuration_command(
        &self,
        method: &str,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Option<Value>> {
        if method == "work.configuration.update" {
            // A concurrently starting workflow can publish unrelated catalog
            // records between snapshot and preparation. Re-read and recompile
            // only a not-applied preparation race. Owner revision, workflow
            // guards and the original command fingerprint remain unchanged.
            for attempt in 0..3 {
                match self.native_work_configuration(c, fingerprint, context) {
                    Err(error)
                        if attempt < 2
                            && error.retryable_conflict()
                            && error
                                .context
                                .iter()
                                .any(|x| x.operation == "prepare_configuration_publication") =>
                    {
                        continue;
                    }
                    other => return other.map(Some),
                }
            }
            unreachable!();
        }
        let (family, action) = method.split_once('.').unwrap_or((method, ""));
        let source = template_definition_kind(family) && matches!(action, "create" | "revise");
        let selected = source
            || matches!(
                method,
                "role.delete"
                    | "configuration.retire"
                    | "agent.instance.create"
                    | "agent.instance.rebind"
                    | "agent.instance.remove"
                    | "permission.profile.create"
                    | "permission.profile.revise"
                    | "permission.profile.import"
                    | "permission.bindings.apply"
                    | "skill.import"
                    | "skill.import_package"
                    | "integration.delete"
                    | "integration.disable"
                    | "integration.retire"
                    | "integration.create"
                    | "integration.revise"
                    | "integration.binding.create"
                    | "integration.binding.revise"
                    | "integration.tool.create"
                    | "integration.tool.revise"
                    | "integration.openapi.import"
                    | "integration.tools.publish"
                    | "integration.project.bind"
                    | "project.configuration.update"
                    | "workflow.publish"
                    | "workflow.delete"
                    | "workflow.draft.create"
                    | "workflow.draft.update"
                    | "standard.capture"
                    | "standard.archive"
                    | "configuration.change.apply"
            );
        if !selected {
            return Ok(None);
        }
        if !matches!(context.actor(), WorkflowActor::Human) {
            return Ok(None);
        }
        if method == "agent.instance.create"
            && (c.payload["frozen_controller_id"].is_string()
                || c.payload["frozen_work_id"].is_string()
                || c.payload["frozen_feature_id"].is_string())
        {
            return Err(err(
                "permission_denied",
                "冻结实例只能由确切正式会话授权创建，不能从普通配置接口指定运行来源",
            ));
        }
        context.require_scope(
            self.store
                .project_id()
                .as_deref()
                .filter(|id| *id != GLOBAL_DISCUSSION_NAMESPACE),
        )?;
        if let Some(receipt) = self.store.replay_commit(&c.command_id, fingerprint)? {
            return Ok(Some(receipt.result));
        }
        let before = self.configuration_publication_base()?;
        let transfer = configuration_transfer_witness(self.store.as_ref())?;
        if template_definition_write(method)
            && let Some(target) = c.target.as_deref().and_then(|id| before.record(id))
        {
            require(
                template_record_current(&before.state, target),
                "模板目录已重置，请重新载入后再编辑",
            )?;
        }
        if matches!(
            method,
            "integration.delete" | "integration.disable" | "integration.retire"
        ) {
            let source = before
                .record(c.target.as_deref().unwrap_or(""))
                .ok_or_else(|| err("not_found", "原接入源不存在"))?;
            if c.expected_revision != Some(source.revision) {
                return Err(err(
                    "revision_conflict",
                    "原接入源版本已改变，请保留草稿并刷新",
                ));
            }
            if method != "integration.retire" {
                require(
                    before
                        .state
                        .governance
                        .iter()
                        .filter(|r| {
                            r.r#type == source.r#type && r.definition_id == source.definition_id
                        })
                        .all(|r| r.version <= source.version),
                    "接入源已有新修订，请重新选择",
                )?;
            }
        }
        let mut work = BTreeMap::new();
        let mut next = before.state.as_ref().clone();
        let result = if method == "configuration.change.apply" {
            let change: ConfigurationChangeSet =
                serde_json::from_value(c.payload["changeset"].clone())
                    .map_err(|e| err("invalid_params", e.to_string()))?;
            work = self.configuration_work_facts(&change)?;
            let preview =
                self.configuration_preview_with(&before.state, &change, context.actor(), &work)?;
            next = self
                .configuration_candidate_with(&before.state, &change, context.actor(), &work)?
                .0;
            json!({"id":c.command_id,"accepted":true,"published_refs":preview["published_refs"],"selections":preview["selections"]})
        } else {
            self.apply_command(method, c, &mut next, context.actor(), Some(context))?
        };
        register_template_members(&mut next, template_catalog_generation(&before.state));
        let candidate =
            ConfigurationCatalogSnapshot::new(next, before.revision, before.repository_ready)?;
        let publication =
            prepare_configuration_publication(self.store.as_ref(), &before, &candidate)?;
        let ctx = context.prepare_record(method, c);
        let mut guards = vec![
            transfer,
            ResourceVersion {
                resource: ctx.resource.clone(),
                revision: 0,
            },
        ];
        let mut changes = publication.changes;
        for fact in work.values() {
            guards.extend(fact.read_set.versions().iter().cloned());
            if fact.owner.resource.kind != "project" {
                let mut raw = fact
                    .owner
                    .value
                    .clone()
                    .ok_or_else(|| err("not_found", "原工作对象缺失"))?;
                raw["revision"] = json!(fact.owner.revision + 1);
                changes.push(ResourceChange {
                    resource: fact.owner.resource.clone(),
                    value: raw,
                });
            }
        }
        changes.push(ctx);
        let receipt = self.store.commit_changes(&PreparedChangeSet {
            command_id: c.command_id.clone(),
            fingerprint: fingerprint.into(),
            read_set: publication.read_set.merge(guards)?,
            changes,
            result,
            time: now() as i64,
        })?;
        Ok(Some(receipt.result))
    }

    fn native_work_configuration(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        require(
            matches!(context.actor(), WorkflowActor::Human),
            "工作配置选择需要实际 Human 来源",
        )?;
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "工作配置需要明确项目"))?;
        context.require_project(&project)?;
        if let Some(receipt) = self.store.replay_commit(&c.command_id, fingerprint)? {
            return Ok(receipt.result);
        }
        let owner = c
            .target
            .as_deref()
            .ok_or_else(|| err("invalid_params", "缺少工作对象"))?;
        let before = self.store.configuration_snapshot()?;
        let keys = [
            ResourceKey::new("project", owner),
            ResourceKey::new("governance", domain_entity_key(&project, owner)),
            ResourceKey::new("workflows_for_owner", owner),
        ];
        let rows = self.store.read_resources(&keys)?;
        require(
            rows.len() == 3 && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
            "工作配置原事实读取不完整",
        )?;
        require(
            rows[2].value.as_ref().is_some_and(|v| v["exists"] == false),
            "工作已开始，请通过计划变更切换规范",
        )?;
        let owners = rows[..2]
            .iter()
            .filter(|r| r.value.is_some())
            .collect::<Vec<_>>();
        require(owners.len() == 1, "工作对象不存在或身份有歧义")?;
        let row = owners[0];
        let raw = row.value.as_ref().unwrap();
        if c.expected_revision != Some(row.revision) {
            return Err(err(
                "revision_conflict",
                "工作原版本已变化，请保留草稿并刷新",
            ));
        }
        let mut guards = rows
            .iter()
            .map(|r| ResourceVersion {
                resource: r.resource.clone(),
                revision: r.revision,
            })
            .collect::<Vec<_>>();
        let (work, scope) = match row.resource.kind.as_str() {
            "project" => {
                require(owner == project, "工作对象跨项目")?;
                (
                    WorkReference::Project { id: owner.into() },
                    Scope::project(&project),
                )
            }
            "governance" => {
                require(
                    crate::domain_entities::live_entity_record(raw)
                        && serde_json::from_value::<Scope>(raw["scope"].clone())
                            .is_ok_and(|scope| scope == Scope::project(&project)),
                    "领域对象不属于此项目",
                )?;
                (
                    WorkReference::Entity {
                        id: owner.into(),
                        project: project.clone(),
                    },
                    Scope::project(&project),
                )
            }
            _ => return Err(err("invalid_scope", "无效工作归属")),
        };
        guards.push(configuration_transfer_witness(self.store.as_ref())?);
        let mut next = before.state.as_ref().clone();
        let selection = self.select_work_update(&mut next, &work, &scope, &c.payload)?;
        let selected =
            crate::standards::work_selection_state(&next, &selection.data, &selection.scope)?;
        let workflow = selected.configuration(selection.data["workflow_ref"].as_str().unwrap())?;
        let bindings = serde_json::from_value(selection.data["role_agent_bindings"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        self.compile_configured_workflow(&selected, workflow, &selection.scope, Some(&bindings))?;
        register_template_members(&mut next, template_catalog_generation(&before.state));
        let mut owner_next = raw.clone();
        owner_next["revision"] = json!(row.revision + 1);
        if row.resource.kind == "project" {
            let project = next
                .projects
                .iter_mut()
                .find(|p| p.id == owner)
                .ok_or_else(|| err("not_found", "项目配置归属缺失"))?;
            project.revision += 1;
        }
        let candidate =
            ConfigurationCatalogSnapshot::new(next, before.revision, before.repository_ready)?;
        let publication =
            prepare_configuration_publication(self.store.as_ref(), &before, &candidate)?;
        let ctx = context.prepare_record("work.configuration.update", c);
        guards.push(ResourceVersion {
            resource: ctx.resource.clone(),
            revision: 0,
        });
        let read_set = publication.read_set.merge(guards)?;
        let mut changes = publication.changes;
        if row.resource.kind != "project" {
            changes.push(ResourceChange {
                resource: row.resource.clone(),
                value: owner_next,
            });
        }
        changes.push(ctx);
        self.store
            .commit_changes(&PreparedChangeSet {
                command_id: c.command_id.clone(),
                fingerprint: fingerprint.into(),
                read_set,
                changes,
                result: json!(selection),
                time: now() as i64,
            })
            .map(|r| r.result)
    }
}

impl Engine {
    /// Adopt a package's immutable revisions into the project's catalog before starting work.
    pub fn adopt_domain_sources(&self, sources: &[ConfigurationRecord]) -> Result<()> {
        for attempt in 0..3 {
            match self.adopt_domain_sources_once(sources) {
                Err(error) if error.code == "revision_conflict" && attempt < 2 => continue,
                result => return result,
            }
        }
        unreachable!()
    }

    fn adopt_domain_sources_once(&self, sources: &[ConfigurationRecord]) -> Result<()> {
        let before = self.store.configuration_snapshot()?;
        let mut candidate = before.state.as_ref().clone();
        for source in sources {
            if let Some(existing) = candidate.governance.iter_mut().find(|r| r.id == source.id) {
                // The reference is the identity: equal content keeps the stored record
                // (with its derived history link), different content replaces it.
                if existing.source() != source.source() {
                    let mut next = source.clone();
                    next.supersedes = existing.supersedes.clone();
                    *existing = next;
                }
            } else {
                candidate.governance.push(source.clone());
            }
        }
        crate::templates::publish_template_members(
            &mut candidate,
            sources,
            template_catalog_generation(&before.state),
        );
        candidate.validate_governance(&before.state)?;
        let candidate =
            ConfigurationCatalogSnapshot::new(candidate, before.revision, before.repository_ready)?;
        for source in sources.iter().filter(|source| source.r#type == "workflow") {
            self.compile_configured_workflow(&candidate.state, source, &Scope::global(), None)?;
        }
        let publication =
            prepare_configuration_publication(self.store.as_ref(), &before, &candidate)?;
        if !publication.changes.is_empty() {
            let fingerprint = configuration_hash(&(
                "domain-source-adoption",
                &candidate.fingerprint,
                before.revision,
            ));
            self.store.commit_changes(&PreparedChangeSet {
                command_id: format!("domain-sources:{fingerprint}"),
                fingerprint,
                read_set: publication.read_set,
                changes: publication.changes,
                result: Value::Null,
                time: now() as i64,
            })?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct DomainConfiguration {
    pub role_agent_bindings: BTreeMap<Id, Id>,
    pub agent_workflows: BTreeSet<Id>,
    pub agent_auto_workflows: BTreeSet<Id>,
}

/// A package's source graph is resolved against the platform bundle before it
/// becomes active. ZIP handling and executable asset discovery stay in the adapter.
/// Checks that a package's sources close over what they may use: their own definitions,
/// `provided` (the kernel's sources the package may reference), and when reopening an
/// installed package, original factory revisions retained in its dataset.
pub fn validate_domain_configuration(
    namespace: &str,
    bundle: &ConfigurationBundle,
    provided: &[ConfigurationRecord],
    installed_catalog: Option<&ProjectState>,
) -> Result<DomainConfiguration> {
    require(
        bundle
            .entries
            .iter()
            .all(|record| record.scope.is_global() && record.definition_id.starts_with(namespace)),
        "领域源定义命名空间不符",
    )?;
    let bindings: BTreeMap<Id, Id> = match bundle.defaults.get("role_agent_bindings") {
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|_| err("invalid_domain_package", "领域默认 Role 与 Agent 绑定无效"))?,
        None => BTreeMap::new(),
    };
    let mut catalog = ProjectState::default();
    initialize_template_catalog(&mut catalog)?;
    // Validate against the same factory permission targets as a fresh Host.
    // These in-memory bindings only check graph closure. Activation resolves
    // the real enforcement contracts from the installed runtime.
    template_permission_defaults(&mut catalog, &|_, _| Ok("domain-package-validation".into()))?;
    catalog.governance.extend(provided.iter().cloned());
    if let Some(installed) = installed_catalog {
        // An installed package can reference an exact factory source that the
        // current Host no longer bundles. Only retain original factory content.
        let mut bindings = Vec::new();
        let defaults = current_template_defaults(&catalog)
            .ok_or_else(|| err("invalid_template", "默认模板目录未初始化"))?;
        for source in installed
            .governance
            .iter()
            .filter(|source| crate::templates::original_factory_member(installed, source).is_some())
        {
            if catalog.configuration(&source.id).is_ok() {
                continue;
            }
            catalog.governance.push(source.clone());
            if source.r#type == "harness" {
                let target =
                    permission_target(&catalog, PermissionTargetKind::Harness, &source.id)?;
                bindings.push(json!({"target":target,"permission_revision_id":defaults["harness_permission_ref"],"expected_revision":0,"enforcement_contract":"domain-package-validation"}));
            }
        }
        if !bindings.is_empty() {
            apply_permission_bindings(&mut catalog, &bindings)?;
        }
    }
    catalog.governance.extend(bundle.entries.iter().cloned());
    for (role, agent) in &bindings {
        let role = catalog.configuration(role)?;
        let agent = catalog.resolve_agent(agent)?;
        require(
            role.r#type == "role" && agent.role == role.definition_id,
            "领域默认 Agent 必须属于绑定的 Role",
        )?;
    }
    if let Some(goal) = bundle.defaults.get("goal_entry") {
        let role = bundle.defaults["orchestrator_role_ref"]
            .as_str()
            .ok_or_else(|| err("invalid_domain_package", "业务目标缺少规划角色"))?;
        require(
            goal == true
                && bundle.defaults["orchestration"]["mode"] == "agent_auto"
                && bindings.len() > 1
                && role.starts_with(namespace),
            "业务目标需要独立的规划与执行角色",
        )?;
        for (key, id) in &bindings {
            let agent = catalog.resolve_agent(id)?;
            crate::governance::validate_composition(&catalog, &agent, &Scope::global())?;
            if key == role {
                crate::auto_planning::require_planner(&catalog, &agent, None)?;
                let harness = catalog.configuration(&agent.harness_ref)?;
                require(
                    harness.data["provider"]
                        .as_str()
                        .is_some_and(|p| driver_supports(p, "orchestration")),
                    "业务目标的规划 Harness 不支持编排",
                )?;
            }
        }
        require(
            bindings.contains_key(role),
            "业务目标的规划角色未绑定 Agent",
        )?;
    }
    let mut agent_workflows = BTreeSet::new();
    let mut agent_auto_workflows = BTreeSet::new();
    for source in &bundle.entries {
        for edge in configuration_edges(source)? {
            let target = catalog.configuration(&edge.to)?;
            require(target.r#type == edge.expected_type, "领域源引用类型不匹配")?;
        }
        if source.r#type != "workflow" {
            continue;
        }
        // A retained revision is not a new launch. New package defaults
        // need not contain historical skills. Still validate the full graph,
        // and never advertise orchestration without a compatible composition.
        let plan = match compile_workflow_sources(
            None,
            &catalog,
            source,
            &Scope::global(),
            Some(&bindings),
        ) {
            Ok(plan) => plan,
            Err(error) => {
                let superseded = bundle.entries.iter().any(|other| {
                    other.r#type == "workflow"
                        && other.definition_id == source.definition_id
                        && other.version > source.version
                });
                let selected = ["workflow_ref", "task_workflow_ref"]
                    .iter()
                    .any(|k| bundle.defaults[*k] == source.id)
                    || bundle.entries.iter().any(|s| {
                        s.r#type == "standard"
                            && (bundle.defaults["standard_ref"] == s.id
                                || !bundle.entries.iter().any(|other| {
                                    other.r#type == "standard"
                                        && other.definition_id == s.definition_id
                                        && other.version > s.version
                                }))
                            && s.refs
                                .get("root_workflow_refs")
                                .and_then(Value::as_array)
                                .is_some_and(|ids| ids.iter().any(|id| id == &source.id))
                    });
                let stale_skill = error.context.iter().any(|item| {
                    item.operation == "missing_required_skill"
                        && item.details["workflow"] == source.id
                });
                if !stale_skill || !superseded || selected {
                    return Err(error);
                }
                compile_workflow_sources(None, &catalog, source, &Scope::global(), None)?;
                continue;
            }
        };
        if let Some(agent) = plan
            .document
            .orchestrator_role_ref
            .as_ref()
            .and_then(|role| bindings.get(role))
        {
            let composition = catalog.resolve_agent(agent)?;
            crate::governance::validate_composition(&catalog, &composition, &Scope::global())?;
            require(
                composition.tools.iter().any(|tool| {
                    catalog.configuration(tool).is_ok_and(|tool| {
                        crate::handler_registry::stored_definition_categories(&tool.data)
                            .contains(&ToolCategory::Control)
                    })
                }),
                "领域 Workflow 的编排 Agent 需要明确选择编排工具",
            )?;
            let harness = catalog.configuration(&composition.harness_ref)?;
            require(
                harness.data["provider"]
                    .as_str()
                    .is_some_and(|provider| driver_supports(provider, "orchestration")),
                "领域 Workflow 的编排 Agent 需要支持编排工具的 Harness",
            )?;
            if crate::auto_planning::require_planner(&catalog, &composition, None).is_ok() {
                agent_auto_workflows.insert(source.id.clone());
            }
            agent_workflows.insert(source.id.clone());
        }
    }
    Ok(DomainConfiguration {
        role_agent_bindings: bindings,
        agent_workflows,
        agent_auto_workflows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 冻结样例（AC-1 实例）：harness_materialization 同 ID 对，内容+摘要完全相同，
    /// 仅 per-store 元列不同（global created_at=1798262504512，
    /// project created_at=1798248040111）。
    fn harness_record(created_at: u64, revision: u64) -> ConfigurationRecord {
        ConfigurationRecord {
            id: "harness_materialization:shared".to_string(),
            r#type: "harness_materialization".to_string(),
            definition_id: "harness.core.default".to_string(),
            scope: Scope::global(),
            name: "默认 Harness 物化".to_string(),
            version: 1,
            supersedes: None,
            content_hash: format!("sha256:{}", "a".repeat(64)),
            refs: References::new(),
            data: json!({"provider":"builtin","materialization":"default"}),
            immutable: true,
            revision,
            created_at,
        }
    }

    #[test]
    fn identical_immutable_pair_is_unchanged() {
        // AC-1：同 ID 双不可变、仅 revision/created_at 不同 → 判未变更（保留既有行，
        // 同步完成，不再报 SQLite 1811）。
        let global = harness_record(1798262504512, 3);
        let project = harness_record(1798248040111, 3);
        assert!(same_immutable_content(&global, &project));
        assert!(same_immutable_content(&project, &global));
        assert!(!content_changed(&project, &global));
        assert!(!content_changed(&global, &project));
        // 仅 revision / 仅 created_at / 双元列差异同样判未变更。
        let mut only_revision = project.clone();
        only_revision.revision += 1;
        assert!(!content_changed(&project, &only_revision));
        let mut only_created_at = project.clone();
        only_created_at.created_at += 1;
        assert!(!content_changed(&project, &only_created_at));
        let mut both = project.clone();
        both.revision += 1;
        both.created_at += 7;
        assert!(!content_changed(&project, &both));
    }

    #[test]
    fn immutable_content_differences_still_change() {
        // AC-2：任一非元列字段（type/definition_id/scope/name/version/supersedes/
        // content_hash/refs/data）不同 → 照旧判变更（拒绝路径不放宽、真实冲突不忽略）。
        let stored = harness_record(1798248040111, 3);
        let mut incoming = stored.clone();
        incoming.r#type = "harness_materialization_retirement".to_string();
        assert!(content_changed(&stored, &incoming));

        let mut incoming = stored.clone();
        incoming.definition_id = "harness.core.other".to_string();
        assert!(content_changed(&stored, &incoming));

        let mut incoming = stored.clone();
        incoming.scope = Scope::project("other");
        assert!(content_changed(&stored, &incoming));

        let mut incoming = stored.clone();
        incoming.name = "其他名称".to_string();
        assert!(content_changed(&stored, &incoming));

        let mut incoming = stored.clone();
        incoming.version += 1;
        assert!(content_changed(&stored, &incoming));

        let mut incoming = stored.clone();
        incoming.supersedes = Some("harness.core.default:0".to_string());
        assert!(content_changed(&stored, &incoming));

        let mut incoming = stored.clone();
        incoming.content_hash = format!("sha256:{}", "f".repeat(64));
        assert!(content_changed(&stored, &incoming));

        let mut incoming = stored.clone();
        incoming
            .refs
            .insert("harness_ref".to_string(), json!("harness.core.other"));
        assert!(content_changed(&stored, &incoming));

        let mut incoming = stored.clone();
        incoming.data = json!({"provider":"other","materialization":"default"});
        assert!(content_changed(&stored, &incoming));
    }

    #[test]
    fn mutable_pairs_keep_current_rule() {
        // AC-3：双方可变仅 created_at 不同 → 照旧判变更（revision+1 推进）；双方可变
        // 仅 revision 不同 → 照旧不判变更（现行规则不回归）；任一侧可变时元时间
        // 差异仍判变更，不进入不可变归一化分支。
        let mut stored = harness_record(1798248040111, 3);
        stored.immutable = false;
        let mut incoming = stored.clone();
        incoming.created_at += 5;
        assert!(content_changed(&stored, &incoming));

        let mut only_revision = stored.clone();
        only_revision.revision += 1;
        assert!(!content_changed(&stored, &only_revision));

        let identical = stored.clone();
        assert!(!content_changed(&stored, &identical));

        let immutable_stored = harness_record(1798248040111, 3);
        let mut mutable_incoming = harness_record(1798262504512, 3);
        mutable_incoming.immutable = false;
        assert!(content_changed(&immutable_stored, &mutable_incoming));
    }

    #[test]
    fn source_definitions_keep_source_comparison() {
        // AC-3：源定义分支保持在不可变归一化之前——workflow / project_configuration
        // 记录对的元时间差异照旧不判变更；source() 不含 supersedes/content_hash，
        // 仅这两项（或元列）不同的源定义对照旧判未变更，data/version 差异判变更。
        let mut stored = harness_record(1000, 1);
        stored.r#type = "workflow".to_string();
        stored.definition_id = "wf.demo".to_string();
        stored.content_hash = format!("sha256:{}", "1".repeat(64));
        stored.data = json!({"steps":[]});
        let incoming = ConfigurationRecord {
            revision: 2,
            created_at: 2000,
            ..stored.clone()
        };
        assert!(!content_changed(&stored, &incoming));

        let mut supersedes_changed = incoming.clone();
        supersedes_changed.supersedes = Some("wf.demo:0".to_string());
        assert!(!content_changed(&stored, &supersedes_changed));

        let mut data_changed = incoming.clone();
        data_changed.data = json!({"steps":[{"changed":true}]});
        assert!(content_changed(&stored, &data_changed));

        let mut version_changed = incoming.clone();
        version_changed.version += 1;
        assert!(content_changed(&stored, &version_changed));

        let mut pc = harness_record(1000, 1);
        pc.r#type = "project_configuration".to_string();
        pc.definition_id = "pc.demo".to_string();
        pc.content_hash = format!("sha256:{}", "2".repeat(64));
        let pc_incoming = ConfigurationRecord {
            created_at: 2000,
            ..pc.clone()
        };
        assert!(!content_changed(&pc, &pc_incoming));
    }
}
