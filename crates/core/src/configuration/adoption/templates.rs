//! Embedded factory definitions, database copies, and append-only catalog generations.
#[cfg(test)]
#[path = "../../../../../tests/support/defaults.rs"]
mod default_fixture;
use crate::governance::{record, update_record};
use crate::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

/// Product-neutral factory data installed by the outer resource loader.
#[derive(Debug, Clone)]
pub struct ConfigurationBundle {
    pub bundle_version: String,
    pub types: BTreeMap<String, Vec<String>>,
    pub entries: Vec<ConfigurationRecord>,
    /// Immutable compatibility sources that remain outside the current catalog.
    pub archived_sources: BTreeSet<Id>,
    pub defaults: Value,
    pub usage_index: ConfigurationUsageIndex,
    pub hash: String,
}
static BUNDLE: OnceLock<ConfigurationBundle> = OnceLock::new();

pub(crate) const CORE_WORKBENCH_PREFIX: &str = "builtin-devdesk-";
pub fn read_configuration_bundle<'a>(
    resource: impl Fn(&str) -> Result<&'a str>,
) -> Result<ConfigurationBundle> {
    let parse_err = |e: serde_json::Error| err("storage", e.to_string());
    let manifest: Value = serde_json::from_str(resource("manifest.json")?).map_err(parse_err)?;
    let types: BTreeMap<String, Vec<String>> =
        serde_json::from_value(manifest["types"].clone()).map_err(parse_err)?;
    let archived_sources: BTreeSet<Id> = manifest
        .get("archived_sources")
        .map(|value| serde_json::from_value(value.clone()).map_err(parse_err))
        .transpose()?
        .unwrap_or_default();
    let mut entries = Vec::new();
    let mut keys = BTreeSet::new();
    let mut hashed = BTreeMap::new();
    for (kind, paths) in &types {
        for path in paths {
            let body = resource(path)?;
            hashed.insert(path.clone(), body.to_owned());
            let mut source: SourceDefinition = serde_json::from_str(body).map_err(parse_err)?;
            require(source.r#type == *kind, "资源分类与类型不一致")?;
            let object = source
                .data
                .as_object_mut()
                .ok_or_else(|| err("invalid_template", "配置正文必须为对象"))?;
            let fields: Vec<_> = object
                .keys()
                .filter(|k| k.ends_with("_file"))
                .cloned()
                .collect();
            for field in fields {
                let filename = object
                    .remove(&field)
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .ok_or_else(|| err("invalid_template", "正文文件引用无效"))?;
                let file = std::path::Path::new(path)
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new(""))
                    .join(filename);
                let name = file
                    .to_str()
                    .ok_or_else(|| err("invalid_template", "无效资源路径"))?;
                let text = resource(name)?;
                hashed.insert(name.to_owned(), text.to_owned());
                object.insert(field.trim_end_matches("_file").into(), json!(text));
            }
            let record = source.into_record()?;
            require(keys.insert(record.id.clone()), "源定义修订重复")?;
            entries.push(record);
        }
    }
    let defaults: Value = serde_json::from_str(resource(
        manifest["defaults"]
            .as_str()
            .ok_or_else(|| err("invalid_template", "默认清单缺失"))?,
    )?)
    .map_err(parse_err)?;
    let usage_path = manifest["usage_index"]
        .as_str()
        .ok_or_else(|| err("invalid_template", "缺少引用索引"))?;
    let usage: Value = serde_json::from_str(resource(usage_path)?).map_err(parse_err)?;
    let usage_index: ConfigurationUsageIndex =
        serde_json::from_value(usage["references"].clone()).map_err(parse_err)?;
    require(
        archived_sources.is_subset(&keys),
        "归档出厂修订必须存在于包中",
    )?;
    let mut contents = json!({"sources":hashed,"defaults":defaults,"usage_index":usage});
    if !archived_sources.is_empty() {
        contents["archived_sources"] = json!(archived_sources);
    }
    let hash = configuration_hash(&contents);
    Ok(ConfigurationBundle {
        bundle_version: manifest["bundle_version"]
            .as_str()
            .ok_or_else(|| err("invalid_template", "缺少包标签"))?
            .into(),
        types,
        entries,
        archived_sources,
        defaults,
        usage_index,
        hash,
    })
}

pub fn install_configuration_bundle(bundle: ConfigurationBundle) -> Result<()> {
    if BUNDLE.get().is_some() {
        return Ok(());
    }
    let _ = BUNDLE.set(bundle);
    Ok(())
}
pub(crate) fn bundle() -> Result<&'static ConfigurationBundle> {
    BUNDLE
        .get()
        .ok_or_else(|| err("configuration_required", "外层尚未提供出厂配置资源"))
}
/// The kernel's own published sources, as a package may reference them.
pub fn builtin_sources() -> Result<Vec<ConfigurationRecord>> {
    Ok(bundle()?.entries.clone())
}

/// Extend an existing factory catalog with the empty workbench's sources.
/// Keep its generation and any newer or archived revisions of these identities.
pub(crate) fn seed_core_workbench(s: &mut ProjectState) -> Result<()> {
    let generation = template_catalog_generation(s);
    let factory = bundle()?;
    for source in factory.entries.iter().filter(|source| {
        source.definition_id.starts_with(CORE_WORKBENCH_PREFIX)
            && !factory.archived_sources.contains(&source.id)
    }) {
        if s.governance.iter().any(|existing| {
            existing.definition_id == source.definition_id && existing.version >= source.version
        }) {
            continue;
        }
        s.governance.push(source.clone());
        add_member(
            s,
            source,
            generation,
            Some((&source.id, &template_source_hash(source))),
        );
    }
    Ok(())
}

/// A newer kernel names sources that a data set initialised earlier does not hold, and
/// packages, agents and capabilities refer to them by exact revision: a capability names
/// its model, a test tool pins the sandbox it runs in. Publish the missing ones. A package
/// default that follows the latest sandbox then selects the new one; saved project choices
/// keep theirs. A new revision of the other kinds a "latest revision" default resolves,
/// such as models, harnesses and agents, stays with template reset; a source whose
/// identity is new cannot replace anyone's choice.
pub(crate) fn publish_missing_kernel_contracts(s: &mut ProjectState) -> Result<()> {
    let generation = template_catalog_generation(s);
    let factory = bundle()?;
    let held: BTreeSet<_> = s
        .governance
        .iter()
        .map(|record| record.id.clone())
        .collect();
    let identities: BTreeSet<_> = s
        .governance
        .iter()
        .filter(|record| record.is_definition())
        .map(|record| record.definition_id.clone())
        .collect();
    for source in factory.entries.iter().filter(|source| {
        (matches!(
            source.r#type.as_str(),
            "tool" | "skill" | "sandbox" | "capability"
        ) || !identities.contains(&source.definition_id))
            && !factory.archived_sources.contains(&source.id)
            && !held.contains(&source.id)
    }) {
        s.governance.push(source.clone());
        add_member(
            s,
            source,
            generation,
            Some((&source.id, &template_source_hash(source))),
        );
    }
    Ok(())
}

pub(crate) fn factory_source_archived(id: &str) -> bool {
    BUNDLE
        .get()
        .is_some_and(|bundle| bundle.archived_sources.contains(id))
}

pub(crate) fn builtin_configuration_usages(
    reference: &str,
) -> Result<Vec<ConfigurationReferenceUsage>> {
    Ok(bundle()?
        .usage_index
        .get(reference)
        .cloned()
        .unwrap_or_default())
}
pub fn template_bundle_info() -> Result<Value> {
    let b = bundle()?;
    Ok(
        json!({"bundle_version":b.bundle_version,"bundle_hash":b.hash,"types":b.types.iter().map(|(k,v)|(k.clone(),json!(v.len()))).collect::<serde_json::Map<String,Value>>()}),
    )
}
// Single materialization site: state plus catalog summary plus origins.
#[allow(clippy::type_complexity)]
fn materialize(_generation: Option<u64>) -> Result<(ProjectState, Value, Vec<(String, String)>)> {
    let b = bundle()?;
    let mut s = ProjectState::default();
    let mut origins = Vec::new();
    for entry in &b.entries {
        let r = entry.clone();
        if b.archived_sources.contains(&r.id) {
            add_member(&mut s, &r, 0, Some((&entry.id, &template_source_hash(&r))));
        } else {
            origins.push((r.id.clone(), entry.id.clone()));
        }
        s.governance.push(r);
    }
    s.refresh_configuration_views()?;
    s.validate_governance(&ProjectState::default())?;
    for r in &s.governance {
        match r.r#type.as_str() {
            "model" => {
                let model: ModelDefinition = r.decode()?;
                validate_model_definition(&model, &s.provider_facts_any(&model.provider)?)?;
            }
            "model_provider" => {
                configuration::validate_model_provider(&s, &r.data, Some(&r.definition_id))?
            }
            "model_catalog" => configuration::validate_model_catalog(&s, &r.data, &r.scope)?,
            "harness" => configuration::validate_harness(&s, &r.refs, &r.data, &r.scope)?,
            "capability" => configuration::validate_capability(&s, &r.refs, &r.scope)?,
            "agent" => governance::validate_composition(&s, &s.resolve_agent(&r.id)?, &r.scope)?,
            "workflow" => {
                r.decode::<WorkflowDefinition>()?.validate()?;
            }
            "standard" => {
                standard_snapshot(&s, &r.id, &r.scope)?;
            }
            "delivery_type" => s.validate_delivery_specs(&r.refs, &r.decode()?, &r.scope)?,
            _ => {}
        }
    }
    Ok((s, b.defaults.clone(), origins))
}
/// Counts published logical definitions, rather than source files or historical revisions.
pub fn template_factory_counts() -> Result<BTreeMap<String, usize>> {
    static COUNTS: OnceLock<Result<BTreeMap<String, usize>>> = OnceLock::new();
    COUNTS
        .get_or_init(|| materialize(None).map(|(s, _, _)| template_catalog_counts(&s)))
        .clone()
}

fn add_member(
    s: &mut ProjectState,
    r: &ConfigurationRecord,
    generation: u64,
    source: Option<(&str, &str)>,
) {
    if !template_definition_kind(&r.r#type)
        || template_catalog_member(s, r).is_some_and(|m| m.data["generation"] == generation)
    {
        return;
    }
    let inherited = r
        .supersedes
        .as_deref()
        .and_then(|id| s.configuration(id).ok())
        .and_then(|old| template_catalog_member(s, old))
        .map(|m| m.data.clone());
    let template_key = source
        .map(|s| json!(s.0))
        .or_else(|| inherited.as_ref().map(|m| m["template_key"].clone()))
        .unwrap_or(Value::Null);
    let source_hash = source
        .map(|s| json!(s.1))
        .or_else(|| inherited.as_ref().map(|m| m["source_hash"].clone()))
        .unwrap_or(Value::Null);
    let data = json!({"kind":template_member_kind(&r.r#type),"generation":generation,"template_key":template_key,"source_hash":source_hash,"origin":if template_key.is_string(){"default"}else{"custom"}});
    let mut member = record(
        "template_catalog_member",
        r.id.clone(),
        r.scope.clone(),
        r.name.clone(),
        1,
        None,
        data,
        true,
    );
    member.created_at = 0;
    member.id = format!(
        "template-member:{}",
        configuration_hash(&(template_member_kind(&r.r#type), &r.id, generation))
    );
    s.governance.push(member);
}
pub fn register_template_members(s: &mut ProjectState, generation: u64) {
    register_template_members_where(s, generation, |_| true);
}
fn register_template_members_where(
    s: &mut ProjectState,
    generation: u64,
    allowed: impl Fn(&ConfigurationRecord) -> bool,
) {
    let records: Vec<_> = s
        .governance
        .iter()
        .filter(|r| {
            allowed(r)
                && template_definition_kind(&r.r#type)
                && template_catalog_member(s, r).is_none()
        })
        .cloned()
        .collect();
    for r in records {
        add_member(s, &r, generation, None);
    }
}
fn register_existing_members(s: &mut ProjectState, allowed: impl Fn(&ConfigurationRecord) -> bool) {
    let before: BTreeSet<_> = s
        .governance
        .iter()
        .filter(|r| r.r#type == "template_catalog_member")
        .map(|r| r.id.clone())
        .collect();
    register_template_members_where(s, TEMPLATE_INITIAL_GENERATION, allowed);
    for member in s.governance.iter_mut().filter(|r| {
        r.r#type == "template_catalog_member"
            && !before.contains(&r.id)
            && r.data["template_key"].is_null()
    }) {
        member.data["origin"] = json!("existing");
        member.content_hash = content_digest(&member.refs, &member.data);
    }
}

fn set_state(s: &mut ProjectState, generation: u64, defaults: Value) -> Result<()> {
    let b = bundle()?;
    let reset = template_hard_reset_generation(s);
    let mut data = json!({"generation":generation,"initial_generation":TEMPLATE_INITIAL_GENERATION,"bundle_version":b.bundle_version,"bundle_hash":b.hash,"defaults":defaults});
    if reset > 0 {
        data["hard_reset_generation"] = json!(reset);
    }
    if let Some(reset_id) = template_hard_reset_id(s) {
        data["hard_reset_id"] = json!(reset_id);
    }
    if let Some(state) = s
        .governance
        .iter_mut()
        .find(|r| r.id == TEMPLATE_CATALOG_STATE)
    {
        update_record(state, data);
    } else {
        let mut state = record(
            "template_catalog_state",
            TEMPLATE_CATALOG_STATE.into(),
            Scope::global(),
            "模板定义目录".into(),
            1,
            None,
            data,
            false,
        );
        state.id = TEMPLATE_CATALOG_STATE.into();
        s.governance.push(state);
    }
    Ok(())
}
pub fn initialize_template_catalog(s: &mut ProjectState) -> Result<()> {
    if template_catalog_state(s).is_some() {
        return Ok(());
    }
    let (factory, mut defaults, origins) = materialize(None)?;
    let empty = s.governance.is_empty()
        && s.definitions.is_empty()
        && s.harnesses.is_empty()
        && s.sandboxes.is_empty();
    if !empty {
        let resolve = |key: &str| -> String {
            let source = factory.governance.iter().find(|r| r.id == key);
            source
                .and_then(|source| {
                    s.governance
                        .iter()
                        .filter(|r| {
                            r.r#type == source.r#type && r.definition_id == source.definition_id
                        })
                        .max_by_key(|r| r.version)
                })
                .map(|r| r.id.clone())
                .unwrap_or_else(|| key.into())
        };
        for key in [
            "workflow_ref",
            "task_workflow_ref",
            "model_ref",
            "harness_ref",
            "capability_ref",
        ] {
            if let Some(id) = defaults[key].as_str() {
                defaults[key] = json!(resolve(id));
            }
        }
        if let Some(bindings) = defaults["role_agent_bindings"].as_object_mut() {
            for value in bindings.values_mut() {
                if let Some(id) = value.as_str() {
                    *value = json!(resolve(id));
                }
            }
        }
    }
    if empty {
        s.governance = factory.governance;
        s.harnesses = factory.harnesses;
        s.sandboxes = factory.sandboxes;
        s.definitions = factory.definitions;
    }
    let b = bundle()?;
    // Known initial IDs are annotated only when the complete record is still identical.
    for (id, key) in origins {
        let Some(r) = s.governance.iter().find(|r| r.id == id).cloned() else {
            continue;
        };
        let source = b.entries.iter().find(|e| e.id == key).unwrap();
        let is_source = r == *source;
        add_member(
            s,
            &r,
            TEMPLATE_INITIAL_GENERATION,
            is_source.then_some((key.as_str(), template_source_hash(&r).as_str())),
        );
    }

    if empty {
        register_template_members(s, TEMPLATE_INITIAL_GENERATION);
    } else {
        register_existing_members(s, |_| true);
    }
    set_state(s, TEMPLATE_INITIAL_GENERATION, defaults)
}
pub fn copy_template_catalog(source: &ProjectState, target: &mut ProjectState) -> Result<()> {
    copy_template_catalog_in_scope(source, target, None)
}

pub(crate) fn copy_template_catalog_in_scope(
    source: &ProjectState,
    target: &mut ProjectState,
    scope: Option<&Scope>,
) -> Result<()> {
    let allowed =
        |record: &ConfigurationRecord| scope.is_none_or(|scope| record.scope.visible_from(scope));
    let generation = template_catalog_generation(source);
    if generation > template_catalog_generation(target)
        && template_hard_reset_generation(source) == template_hard_reset_generation(target)
    {
        // An in-place factory update preserves the project's current local
        // definitions. Shared definitions follow the incoming membership.
        let shared: BTreeSet<_> = source.governance.iter().map(|row| &row.id).collect();
        let local: Vec<_> = target
            .governance
            .iter()
            .filter(|row| {
                allowed(row)
                    && template_definition_kind(&row.r#type)
                    && template_record_current(target, row)
                    && !shared.contains(&row.id)
            })
            .cloned()
            .collect();
        publish_template_members(target, &local, generation);
    }
    // Register existing local resources in the fixed initial generation, including unopened projects.
    for member in source
        .governance
        .iter()
        .filter(|r| r.r#type == "template_catalog_member" && allowed(r))
    {
        if !target.governance.iter().any(|r| r.id == member.id) {
            target.governance.push(member.clone());
        }
    }
    register_existing_members(target, allowed);
    if template_catalog_generation(target) > template_catalog_generation(source) {
        return Ok(());
    }
    if let Some(state) = template_catalog_state(source) {
        if let Some(old) = target.governance.iter_mut().find(|r| r.id == state.id) {
            *old = state.clone();
        } else {
            target.governance.push(state.clone());
        }
    }
    Ok(())
}

pub(crate) fn publish_template_members(
    state: &mut ProjectState,
    sources: &[ConfigurationRecord],
    generation: u64,
) {
    for source in sources {
        add_member(state, source, generation, None);
    }
}
/// Write the factory sources into a state that may already hold some of them.
fn merge_factory_sources(
    s: &mut ProjectState,
    sources: impl IntoIterator<Item = ConfigurationRecord>,
) {
    let mut added: Vec<Id> = Vec::new();
    for source in sources {
        if let Some(saved) = s.governance.iter_mut().find(|r| r.id == source.id) {
            // An existing revision keeps the lineage it was read with.
            let lineage = saved.supersedes.clone();
            *saved = source;
            saved.supersedes = lineage;
        } else {
            added.push(source.id.clone());
            s.governance.push(source);
        }
    }
    // A new revision gets the rule the source store applies when it reads:
    // it supersedes the highest earlier revision of the same definition.
    for id in &added {
        let Some(row) = s.governance.iter().find(|r| &r.id == id) else {
            continue;
        };
        let previous = s
            .governance
            .iter()
            .filter(|r| {
                r.r#type == row.r#type
                    && r.definition_id == row.definition_id
                    && r.version < row.version
            })
            .max_by_key(|r| r.version)
            .map(|r| r.id.clone());
        if let Some(row) = s.governance.iter_mut().find(|r| &r.id == id) {
            row.supersedes = previous;
        }
    }
}
/// Publish the new factory closure and defaults without archiving custom or
/// project members. A generation is still an append-only complete selection.
pub fn update_factory_catalog(s: &mut ProjectState, command_id: &str) -> Result<Value> {
    let old = template_catalog_generation(s);
    let archived = &bundle()?.archived_sources;
    let (next, defaults, origins) = materialize(None)?;
    if current_template_defaults(s).as_ref() == Some(&defaults)
        && next
            .governance
            .iter()
            .filter(|r| template_definition_kind(&r.r#type))
            .all(|source| {
                s.governance.iter().any(|r| {
                    r.source() == source.source()
                        && template_record_current(s, r) != archived.contains(&r.id)
                })
            })
    {
        return Ok(json!({"generation":old,"changed":false,"counts":template_catalog_counts(s)}));
    }
    let generation = old
        .checked_add(1)
        .ok_or_else(|| err("invalid_configuration", "目录代次溢出"))?;
    let existing: Vec<_> = s
        .governance
        .iter()
        .filter(|r| {
            template_definition_kind(&r.r#type)
                && template_record_current(s, r)
                && !archived.contains(&r.id)
        })
        .cloned()
        .collect();
    merge_factory_sources(s, next.governance);
    s.refresh_configuration_views()?;
    for row in existing {
        add_member(s, &row, generation, None);
    }
    for (id, key) in origins {
        let row = s.configuration(&id)?.clone();
        add_member(
            s,
            &row,
            generation,
            Some((&key, &template_source_hash(&row))),
        );
    }
    set_state(s, generation, defaults)?;
    Ok(
        json!({"generation":generation,"previous_generation":old,"changed":true,
        "counts":template_catalog_counts(s),"receipt_id":format!("factory-update:{command_id}")}),
    )
}
pub fn restore_template_catalog(s: &mut ProjectState, command_id: &str) -> Result<Value> {
    let old = template_catalog_generation(s);
    let generation = old
        .checked_add(1)
        .ok_or_else(|| err("invalid_configuration", "目录代次溢出"))?;
    let (next, defaults, origins) = materialize(Some(generation))?;
    let b = bundle()?;
    merge_factory_sources(s, next.governance);
    s.refresh_configuration_views()?;
    // Reset changes catalog selection, never source identities.

    for (id, key) in origins {
        let r = s.configuration(&id)?.clone();
        add_member(s, &r, generation, Some((&key, &template_source_hash(&r))));
    }

    set_state(s, generation, defaults)?;
    let counts = template_catalog_counts(s);
    let result = json!({"generation":generation,"previous_generation":old,"bundle_version":b.bundle_version,"bundle_hash":b.hash,"counts":counts,"changed":true,"receipt_id":format!("template-reset:{command_id}")});
    let mut receipt = record(
        "template_reset_receipt",
        command_id.into(),
        Scope::global(),
        "重置模板定义".into(),
        1,
        None,
        result.clone(),
        true,
    );
    receipt.id = format!("template-reset:{command_id}");
    s.governance.push(receipt);
    Ok(result)
}

pub(crate) fn original_factory_member<'a>(
    state: &'a ProjectState,
    source: &ConfigurationRecord,
) -> Option<&'a ConfigurationRecord> {
    if !source.is_definition() || !source.immutable || !source.scope.is_global() {
        return None;
    }
    template_catalog_member(state, source).filter(|member| {
        member.data["template_key"].as_str() == Some(source.id.as_str())
            && member.data["source_hash"] == template_source_hash(source)
    })
}

/// Restore the factory selection while retaining exact sources that installed domains can reference.
pub fn reset_template_catalog(s: &mut ProjectState, command_id: &str) -> Result<Value> {
    let generation = template_catalog_generation(s)
        .checked_add(1)
        .ok_or_else(|| err("invalid_configuration", "目录代次溢出"))?;
    let projects = s.projects.clone();
    let (mut fresh, defaults, origins) = materialize(None)?;
    fresh.projects = projects;
    for (id, key) in origins {
        let row = fresh.configuration(&id)?.clone();
        add_member(
            &mut fresh,
            &row,
            generation,
            Some((&key, &template_source_hash(&row))),
        );
    }
    let current: BTreeSet<_> = fresh.governance.iter().map(|row| row.id.clone()).collect();
    for source in s
        .governance
        .iter()
        .filter(|source| !current.contains(&source.id))
    {
        let Some(member) = original_factory_member(s, source) else {
            continue;
        };
        let mut data = member.data.clone();
        data["generation"] = json!(generation - 1);
        data["retained_for_domains"] = json!(true);
        let mut archive = member.clone();
        archive.id = format!("template-domain-history:{}", configuration_hash(&source.id));
        update_record(&mut archive, data);
        fresh.governance.push(source.clone());
        fresh.governance.push(archive);
    }
    set_state(&mut fresh, generation, defaults)?;
    let state = fresh
        .governance
        .iter_mut()
        .find(|r| r.id == TEMPLATE_CATALOG_STATE)
        .unwrap();
    let mut data = state.data.clone();
    data["hard_reset_generation"] = json!(generation);
    data["hard_reset_id"] = json!(command_id);
    update_record(state, data);
    *s = fresh;
    let info = template_bundle_info()?;
    Ok(
        json!({"generation":generation,"changed":true,"counts":template_catalog_counts(s),"bundle_version":info["bundle_version"],"receipt_id":format!("template-reset:{command_id}")}),
    )
}

fn value_references_any(value: &Value, namespace: &str, ids: &BTreeSet<String>) -> bool {
    match value {
        Value::String(s) => s.starts_with(namespace) || ids.contains(s),
        Value::Array(items) => items
            .iter()
            .any(|v| value_references_any(v, namespace, ids)),
        Value::Object(map) => map.iter().any(|(k, v)| {
            k.starts_with(namespace) || ids.contains(k) || value_references_any(v, namespace, ids)
        }),
        _ => false,
    }
}

/// Collect global catalog record IDs that belong to `namespace` (either by identity prefix
/// or by transitively referencing records in `namespace`), excluding core factory members.
pub fn domain_owned_global_record_ids(s: &ProjectState, namespace: &str) -> BTreeSet<String> {
    let mut owned = BTreeSet::new();
    let mut def_ids = BTreeSet::new();
    let is_candidate = |r: &ConfigurationRecord| {
        !matches!(
            r.r#type.as_str(),
            "template_catalog_state"
                | "template_catalog_member"
                | "permission_binding"
                | "permission_assignment"
                | "template_reset_receipt"
        ) && !r.id.starts_with("builtin-")
            && original_factory_member(s, r).is_none()
    };
    for r in s.governance.iter().filter(|r| is_candidate(r)) {
        if r.id.starts_with(namespace) || r.definition_id.starts_with(namespace) {
            owned.insert(r.id.clone());
            def_ids.insert(r.definition_id.clone());
        }
    }
    loop {
        let before = owned.len();
        for r in s.governance.iter().filter(|r| is_candidate(r)) {
            if owned.contains(&r.id) {
                continue;
            }
            let refs_match = r.refs.iter().any(|(k, v)| {
                k.starts_with(namespace)
                    || owned.contains(k)
                    || def_ids.contains(k)
                    || value_references_any(v, namespace, &owned)
                    || value_references_any(v, namespace, &def_ids)
            });
            let data_match = matches!(
                r.r#type.as_str(),
                "workflow_draft"
                    | "configuration_retirement"
                    | "role_retirement"
                    | "standard_archive"
                    | "standard_derivation"
            ) && (def_ids.contains(&r.definition_id)
                || value_references_any(&r.data, namespace, &owned)
                || value_references_any(&r.data, namespace, &def_ids));
            if refs_match || data_match {
                owned.insert(r.id.clone());
                def_ids.insert(r.definition_id.clone());
            }
        }
        if owned.len() == before {
            break;
        }
    }
    owned
}

/// Remove global overrides, drafts, and retirements belonging to a single domain namespace
/// while leaving core templates and unrelated domains untouched.
pub fn reset_domain_template_catalog(
    s: &mut ProjectState,
    namespace: &str,
    bundle_version: &str,
    domain_counts: BTreeMap<String, usize>,
    command_id: &str,
) -> Result<Value> {
    let old = template_catalog_generation(s);
    let generation = old
        .checked_add(1)
        .ok_or_else(|| err("invalid_configuration", "目录代次溢出"))?;
    let owned = domain_owned_global_record_ids(s, namespace);
    s.governance.retain(|r| {
        if owned.contains(&r.id) {
            return false;
        }
        if r.r#type == "template_catalog_member" {
            if owned.contains(&r.definition_id) || r.definition_id.starts_with(namespace) {
                return false;
            }
            let member_gen = r.data["generation"].as_u64();
            let retained = r.data["retained_for_domains"] == true
                || r.data["retained_for_sessions"] == true
                || member_gen == Some(0);
            if !retained && member_gen != Some(old) {
                return false;
            }
        }
        true
    });
    for r in &mut s.governance {
        if r.r#type == "template_catalog_member"
            && r.data["retained_for_domains"] != true
            && r.data["retained_for_sessions"] != true
            && r.data["generation"].as_u64() == Some(old)
        {
            let mut data = r.data.clone();
            data["generation"] = json!(generation);
            r.id = format!(
                "template-member:{generation}:{}",
                configuration_hash(&r.definition_id)
            );
            update_record(r, data);
        }
    }
    let defaults = current_template_defaults(s).unwrap_or_else(|| json!({}));
    set_state(s, generation, defaults)?;
    s.refresh_configuration_views()?;
    Ok(json!({
        "generation": generation,
        "changed": true,
        "counts": domain_counts,
        "bundle_version": bundle_version,
        "receipt_id": format!("template-reset:{command_id}")
    }))
}

pub fn template_hard_reset_generation(s: &ProjectState) -> u64 {
    template_catalog_state(s)
        .and_then(|r| r.data["hard_reset_generation"].as_u64())
        .unwrap_or(0)
}

pub(crate) fn template_hard_reset_id(s: &ProjectState) -> Option<&str> {
    template_catalog_state(s).and_then(|row| row.data["hard_reset_id"].as_str())
}

pub fn template_catalog_has_custom_history(s: &ProjectState) -> Result<bool> {
    let factory = bundle()?;
    Ok(s.governance.iter().any(|row| {
        (template_definition_kind(&row.r#type)
            && !template_history_retained(s, row)
            && !factory
                .entries
                .iter()
                .any(|source| source.source() == row.source()))
            || matches!(
                row.r#type.as_str(),
                "standard_archive" | "standard_derivation" | "workflow_draft"
            )
            || (row.r#type == "permission_binding"
                && (row.version > 1
                    || row.data["permission_revision_id"]
                        != if row.data["target"]["kind"] == "harness" {
                            let target = row.data["target"]["revision_id"].as_str().unwrap_or("");
                            factory.defaults["harness_permission_bindings"]
                                .get(target)
                                .unwrap_or(&factory.defaults["harness_permission_ref"])
                                .clone()
                        } else {
                            factory.defaults["sandbox_permission_ref"].clone()
                        }))
    }))
}
pub fn template_catalog_counts(s: &ProjectState) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for r in s.governance.iter().filter(|r| {
        template_definition_kind(&r.r#type)
            && template_record_current(s, r)
            && !configuration::retired(s, r)
    }) {
        if !s.governance.iter().any(|n| {
            n.r#type == r.r#type
                && n.definition_id == r.definition_id
                && n.version > r.version
                && !template_history_retained(s, n)
        }) {
            *counts.entry(r.r#type.clone()).or_default() += 1;
        }
    }
    counts
}
pub fn template_catalog_pristine(s: &ProjectState) -> bool {
    if template_catalog_state(s).is_none_or(|r| {
        r.data["bundle_hash"] != bundle().map(|b| json!(b.hash)).unwrap_or(Value::Null)
    }) {
        return false;
    }
    if s.definitions
        .iter()
        .filter(|d| template_projection_current(s, d))
        .any(|d| {
            !s.governance
                .iter()
                .any(|r| r.id == d.id && r.is_definition())
                && s.governance
                    .iter()
                    .find(|m| m.r#type == "template_catalog_member" && m.definition_id == d.id)
                    .is_none_or(|m| m.data["source_hash"] != configuration_hash(d))
        })
    {
        return false;
    }
    s.governance
        .iter()
        .filter(|r| template_definition_kind(&r.r#type) && template_record_current(s, r))
        .filter(|r| r.r#type != "workflow_draft" || r.data["published_revision_id"].is_null())
        .filter(|r| {
            !s.governance.iter().any(|n| {
                n.r#type == r.r#type
                    && n.definition_id == r.definition_id
                    && n.version > r.version
                    && !template_history_retained(s, n)
            })
        })
        .all(|r| {
            r.r#type != "workflow_draft"
                && !configuration::retired(s, r)
                && !template_record_disabled(s, r)
                && template_catalog_member(s, r)
                    .is_some_and(|m| m.data["source_hash"] == template_source_hash(r))
        })
}
pub fn pinned_template_records(
    s: &ProjectState,
    configuration: Option<&Value>,
) -> Vec<ConfigurationRecord> {
    fn collect(value: &Value, ids: &mut BTreeSet<String>) {
        match value {
            Value::String(v) => {
                ids.insert(v.clone());
            }
            Value::Array(v) => {
                for v in v {
                    collect(v, ids);
                }
            }
            Value::Object(v) => {
                for (k, v) in v {
                    ids.insert(k.clone());
                    collect(v, ids);
                }
            }
            _ => {}
        }
    }
    let mut ids = BTreeSet::new();
    if let Some(data) = configuration {
        collect(data, &mut ids);
    }
    loop {
        let before = ids.len();
        for r in &s.governance {
            if ids.contains(&r.id) || ids.contains(&r.definition_id) {
                collect(&r.data, &mut ids);
                collect(&json!(r.refs), &mut ids);
            }
        }
        if before == ids.len() {
            break;
        }
    }
    s.governance
        .iter()
        .filter(|r| r.is_definition() && (ids.contains(&r.id) || ids.contains(&r.definition_id)))
        .cloned()
        .collect()
}

pub fn current_template_defaults(s: &ProjectState) -> Option<Value> {
    template_catalog_state(s).map(|r| r.data["defaults"].clone())
}

#[cfg(test)]
mod portable_bundle_tests {
    use super::*;
    #[test]
    fn an_outer_bundle_initializes_a_catalog_without_product_files() {
        let source = SourceDefinition {
            r#type: "skill".into(),
            identity: "portable-skill".into(),
            revision: 1,
            name: "Portable".into(),
            scope: Scope::global(),
            refs: References::new(),
            data: json!({"body":"A product-independent method"}),
        }
        .into_record()
        .unwrap();
        install_configuration_bundle(ConfigurationBundle {
            bundle_version: "arbitrary-label".into(),
            types: BTreeMap::from([("skill".into(), vec!["not-a-real-file".into()])]),
            entries: vec![source.clone()],
            archived_sources: BTreeSet::new(),
            defaults: json!({}),
            usage_index: configuration_usage_index([&source]).unwrap(),
            hash: "unit-test-bundle".into(),
        })
        .unwrap();
        let mut state = ProjectState::default();
        initialize_template_catalog(&mut state).unwrap();
        assert_eq!(
            state.configuration("portable-skill:1").unwrap().data["body"],
            "A product-independent method"
        );
        assert_eq!(template_catalog_generation(&state), 1);
        assert_eq!(
            template_bundle_info().unwrap()["bundle_version"],
            "arbitrary-label"
        );
        let mut older = source.clone();
        older.definition_id = "removed-factory-skill".into();
        older.id = "removed-factory-skill:1".into();
        state.governance.push(older.clone());
        add_member(
            &mut state,
            &older,
            1,
            Some((&older.id, &template_source_hash(&older))),
        );
        let mut custom = older.clone();
        custom.id = "custom-skill:1".into();
        custom.definition_id = "custom-skill".into();
        state.governance.push(custom.clone());

        let mut project_catalog = state.clone();
        let mut shared_catalog = state.clone();
        shared_catalog.governance.retain(|row| row.id != custom.id);
        set_state(&mut shared_catalog, 2, json!({})).unwrap();
        add_member(&mut shared_catalog, &source, 2, None);
        copy_template_catalog(&shared_catalog, &mut project_catalog).unwrap();
        assert!(template_record_current(&project_catalog, &custom));
        assert!(!template_record_current(&project_catalog, &older));
        publish_template_members(&mut project_catalog, std::slice::from_ref(&older), 2);
        assert!(template_record_current(&project_catalog, &older));

        reset_template_catalog(&mut state, "reset-command").unwrap();
        let archive = state.configuration(&older.id).unwrap();
        assert!(template_history_retained(&state, archive));
        assert!(!template_record_current(&state, archive));
        assert!(state.configuration(&custom.id).is_err());
        assert_eq!(template_hard_reset_id(&state), Some("reset-command"));
    }
}
