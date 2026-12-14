//! Domain-owned object data is scoped to its project across package versions.
use crate::{
    concurrency::*,
    governance::{record, update_record},
    platform_facts::{one, restored},
    workflow_commits::WorkflowCommit,
    workflow_resources::{WorkflowResources, version},
    *,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const KIND: &str = "domain_entity";

/// A child workspace belongs to the workflow owner that created its entity.
/// Domain relations can also describe predecessors and other references.
pub fn workspace_parent<'a>(entity: &'a Value, project: &str) -> Option<&'a str> {
    entity["origin"]["owner_id"]
        .as_str()
        .filter(|owner| !owner.is_empty() && *owner != project)
}

pub fn workspace_target_owner<'a>(
    entity: Option<&'a Value>,
    project: &'a str,
    is_child: bool,
) -> Result<&'a str> {
    if !is_child {
        return Ok(project);
    }
    entity
        .and_then(|entity| {
            workspace_parent(entity, project).or_else(|| {
                // Existing child slots may predate entity creation provenance.
                let mut owners = entity["relations"]
                    .as_object()?
                    .values()
                    .filter_map(|targets| match targets.as_array()?.as_slice() {
                        [owner] => owner.as_str(),
                        _ => None,
                    })
                    .filter(|owner| !owner.is_empty() && *owner != project);
                let parent = owners.next()?;
                owners.all(|owner| owner == parent).then_some(parent)
            })
        })
        .ok_or_else(|| err("storage", "子工作空间缺少唯一的上级工作"))
}

/// A trusted package freezes this binding when admitting an entity-owned root.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DomainWorkflowBinding {
    pub digest: String,
    pub owner_type: Id,
    pub input: String,
    pub outputs: BTreeMap<String, DomainOutputBinding>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DomainOutputBinding {
    pub type_ref: Id,
    pub schema: Value,
    #[serde(default)]
    pub owner_relations: Vec<String>,
    #[serde(default)]
    pub indexes: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainRelation {
    pub target: Id,
    #[serde(default)]
    pub min_items: usize,
    pub max_items: usize,
}

type Relations = BTreeMap<String, Vec<Id>>;
const MAX_RELATION_OBJECTS: usize = 256;

/// A declared delegated origin belongs to a receiver-side submission. Neither
/// an ordinary edit nor a batch mutation may introduce, replace or strip it.
fn reject_delegated_origin(previous: Option<&Value>, data: &Value) -> Result<()> {
    require(
        data["origin"]["kind"] != "delegated"
            && data.get("repair_of").is_none()
            && previous.is_none_or(|old| old["origin"]["kind"] != "delegated"),
        "受托工作只能通过原委托及其修订入口创建和变更",
    )?;
    if data.get("request_revision").is_some()
        || previous.is_some_and(|v| v.get("request_revision").is_some())
    {
        let revision = previous
            .and_then(|v| v["request_revision"].as_u64())
            .unwrap_or(0);
        require(
            revision
                .checked_add(1)
                .is_some_and(|next| data["request_revision"] == next),
            "请求修订必须按原版本递增",
        )?;
    }
    Ok(())
}

/// The entities a handler asks the kernel for: every object of these types in its project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntitySelection {
    pub types: Vec<Id>,
    #[serde(default = "default_entity_limit")]
    pub max_items: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<EntityScope>,
}

/// A scope without a continuation input requires a complete answer before running the handler.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityScope {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_type: Option<Id>,
    #[serde(default)]
    pub workflow_receipts: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_after: Option<String>,
}

/// Continue with the opaque `next_after` returned by the previous snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntityQuery {
    pub types: Vec<Id>,
    pub after: Option<Id>,
    pub limit: usize,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EntityFilter {
    pub search: Option<EntitySearch>,
    #[serde(default)]
    pub ids: Vec<Id>,
    pub relation: Option<String>,
    #[serde(default)]
    pub related_to: Vec<Id>,
    pub window: Option<EntityWindow>,
    /// Lookup through a field the entity type declared in `indexes`.
    pub index: Option<EntityIndexFilter>,
}

/// Exact, prefix or numeric range match on one declared index field.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EntityIndexFilter {
    pub field: String,
    #[serde(default)]
    pub equals: Option<Value>,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
}

impl EntityIndexFilter {
    fn validate(&self) -> Result<()> {
        let modes = usize::from(self.equals.is_some())
            + usize::from(self.prefix.is_some())
            + usize::from(self.min.is_some() || self.max.is_some());
        require_params(
            self.field.len() <= 64
                && !self.field.is_empty()
                && self
                    .field
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                && modes == 1
                && self.min.is_none_or(f64::is_finite)
                && self.max.is_none_or(f64::is_finite)
                && self
                    .equals
                    .as_ref()
                    .is_none_or(|v| v.is_string() || v.is_number() || v.is_boolean())
                && self.prefix.as_ref().is_none_or(|p| p.len() <= 256),
            "index 筛选需要已声明字段，以及 equals、prefix 或 min/max 之一",
        )
    }

    /// The SQL predicate over a `domain_entity_index` row alias `x`. Every value is bound
    /// as a literal built here from validated input.
    pub fn predicate(&self) -> String {
        fn quote(text: &str) -> String {
            format!("'{}'", text.replace('\'', "''"))
        }
        let field = quote(&self.field);
        let condition = if let Some(value) = &self.equals {
            match value {
                Value::String(text) => format!("x.text_value={}", quote(text)),
                Value::Bool(flag) => format!("x.num_value={}", u8::from(*flag)),
                other => format!("x.num_value={}", other.as_f64().unwrap_or(f64::NAN)),
            }
        } else if let Some(prefix) = &self.prefix {
            let escaped = prefix
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            format!(
                "x.text_value LIKE {} ESCAPE '\\'",
                quote(&format!("{escaped}%"))
            )
        } else {
            let mut parts = Vec::new();
            if let Some(min) = self.min {
                parts.push(format!("x.num_value>={min}"));
            }
            if let Some(max) = self.max {
                parts.push(format!("x.num_value<={max}"));
            }
            parts.join(" AND ")
        };
        format!("x.field={field} AND {condition}")
    }
}

fn require_params(ok: bool, message: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(err("invalid_params", message))
    }
}

/// The scalar values of a package's declared index fields, as the kernel stores them with
/// the entity. A field the entity lacks is simply not indexed.
pub fn index_entries(indexes: &[String], data: &Value) -> Result<Value> {
    require(indexes.len() <= 8, "领域对象最多声明 8 个索引字段")?;
    let mut entries = serde_json::Map::new();
    for field in indexes {
        match data.get(field) {
            None | Some(Value::Null) => {}
            Some(value @ (Value::Bool(_) | Value::Number(_))) => {
                entries.insert(field.clone(), value.clone());
            }
            Some(Value::String(text)) if text.len() <= 256 => {
                entries.insert(field.clone(), Value::String(text.clone()));
            }
            _ => {
                return Err(err(
                    "invalid_params",
                    format!("索引字段 {field} 需要不超过 256 字节的标量值"),
                ));
            }
        }
    }
    Ok(Value::Object(entries))
}

/// Every artifact id a declared artifact field holds must name an artifact of this project.
fn check_artifact_fields(
    store: &dyn ProjectStore,
    fields: &[String],
    data: &Value,
) -> Result<Vec<ResourceVersion>> {
    let mut versions = Vec::new();
    for field in fields {
        let Some(value) = data.get(field).filter(|value| !value.is_null()) else {
            continue;
        };
        let id = value
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| err("invalid_params", format!("文件字段 {field} 需要文件 ID")))?;
        let row = one(store, "artifact", id)?;
        require(
            row.value.is_some(),
            format!("文件字段 {field} 引用的文件不存在"),
        )?;
        versions.push(version(&row));
    }
    Ok(versions)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EntityWindow {
    pub offset: u32,
    pub activity: Option<String>,
    pub snapshot: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EntitySearch {
    pub text: String,
    pub fields: Vec<String>,
}

impl EntityFilter {
    fn validate(&self) -> Result<()> {
        if let Some(index) = &self.index {
            index.validate()?;
        }
        if let Some(activity) = self
            .window
            .as_ref()
            .and_then(|window| window.activity.as_deref())
            && !matches!(activity, "running" | "waiting_confirmation" | "blocked")
        {
            return Err(err("invalid_params", "未知对象活动筛选条件"));
        }
        if (self.relation.is_some() && self.related_to.is_empty())
            || self.ids.len() + self.related_to.len() > MAX_ENTITY_PAGE
            || self.ids.iter().chain(&self.related_to).any(|id| {
                uuid::Uuid::parse_str(id).map_or(true, |parsed| parsed.to_string() != *id)
            })
        {
            return Err(err(
                "invalid_params",
                "ids 与 related_to 合计最多 100 个规范对象 ID，relation 需要 related_to",
            ));
        }
        if let Some(search) = &self.search
            && (search.text.trim().is_empty()
                || search.text.chars().count() > 100
                || !(1..=8).contains(&search.fields.len())
                || search
                    .fields
                    .iter()
                    .any(|field| field.is_empty() || field.len() > 64))
        {
            return Err(err(
                "invalid_params",
                "search 需要 1 到 100 字的关键词和 1 到 8 个数据字段",
            ));
        }
        Ok(())
    }
}

/// The most entities one handler receives.
pub const MAX_ENTITY_ITEMS: usize = 200;
/// The most entities one page returns.
pub const MAX_ENTITY_PAGE: usize = 100;
/// A handler's entity input stops growing past this size.
const MAX_ENTITY_INPUT: usize = 512 * 1024;
/// Entities read from the store at a time while a handler's input is assembled.
const ENTITY_READ: usize = 64;

fn default_entity_limit() -> usize {
    100
}

/// Distinct type references, at most the 32 a package can declare.
fn distinct_types(types: &[Id]) -> bool {
    !types.is_empty()
        && types.len() <= 32
        && types.iter().collect::<BTreeSet<_>>().len() == types.len()
}

impl EntitySelection {
    /// Checked when the package that declares the handler is installed.
    pub fn validate(&self) -> Result<()> {
        if let Some(scope) = &self.scope
            && ((scope.index.is_some() && scope.relation.is_some())
                || (scope.target_type.is_some() && scope.relation.is_none())
                || [&scope.key]
                    .into_iter()
                    .chain(&scope.page_after)
                    .any(|path| !path.starts_with('/') || path.len() > 256)
                || scope
                    .index
                    .iter()
                    .chain(&scope.relation)
                    .any(|field| field.is_empty() || field.len() > 64))
        {
            return Err(err(
                "invalid_domain_package",
                "领域对象范围需要合法的输入路径与唯一查询方式",
            ));
        }
        if !distinct_types(&self.types) {
            return Err(err(
                "invalid_domain_package",
                "领域对象输入需要 1 到 32 个不重复的对象类型",
            ));
        }
        if !(1..=MAX_ENTITY_ITEMS).contains(&self.max_items) {
            return Err(err(
                "invalid_domain_package",
                "领域对象输入的数量上限需要在 1 到 200 之间",
            ));
        }
        Ok(())
    }
}

impl EntityQuery {
    pub fn validate(&self) -> Result<()> {
        if !distinct_types(&self.types) {
            return Err(err(
                "invalid_params",
                "领域对象查询需要 1 到 32 个不重复的对象类型",
            ));
        }
        if self.after.as_deref().is_some_and(|cursor| {
            cursor.len() > 192
                || cursor.split_once('.').is_none_or(|(id, tag)| {
                    tag.is_empty()
                        || uuid::Uuid::parse_str(id).map_or(true, |parsed| parsed.to_string() != id)
                })
        }) {
            return Err(err(
                "invalid_params",
                "领域对象查询需要上一页返回的 next_after",
            ));
        }
        if !(1..=MAX_ENTITY_PAGE).contains(&self.limit) {
            return Err(err(
                "invalid_params",
                "领域对象查询的页大小需要在 1 到 100 之间",
            ));
        }
        Ok(())
    }
}

fn relations(value: Option<&Value>) -> Result<Relations> {
    value.map_or_else(
        || Ok(BTreeMap::new()),
        |value| {
            serde_json::from_value(value.clone()).map_err(|e| err("invalid_params", e.to_string()))
        },
    )
}

// The authenticated package supplies this annotation. Enforce against the previous
// committed object inside the same revision guard for all mutation paths.
fn transition(rule: &Value, old: Option<&Value>, new: &Value) -> Result<()> {
    if rule.is_null() {
        return Ok(());
    }
    let field = text(rule, "field")?;
    let state = text(new, &field)?;
    let ok = match old {
        None => rule["initial"] == state,
        Some(old) => {
            let previous = text(old, &field)?;
            previous == state
                || rule["transitions"][&previous]
                    .as_array()
                    .is_some_and(|next| next.iter().any(|v| v == &state))
        }
    };
    require(ok, format!("领域对象 {field} 不允许直接转入 {state}"))
}

#[test]
fn state_machine_blocks_new_and_edited_objects_from_skipping_review() {
    let rule = json!({"field":"status","initial":"open","transitions":{"open":["review"],"review":["done"]}});
    let open = json!({"status":"open"});
    let review = json!({"status":"review"});
    let done = json!({"status":"done"});
    transition(&rule, None, &open).unwrap();
    transition(&rule, Some(&open), &review).unwrap();
    transition(&rule, Some(&review), &done).unwrap();
    assert!(transition(&rule, None, &done).is_err());
    assert!(transition(&rule, Some(&open), &done).is_err());
    assert!(transition(&rule, Some(&done), &review).is_err());
}

fn relation_versions(
    store: &dyn ProjectStore,
    project: &str,
    id: &str,
    rules: &BTreeMap<String, DomainRelation>,
    links: &Relations,
) -> Result<Vec<ResourceVersion>> {
    require(
        links.keys().all(|name| rules.contains_key(name)),
        "领域对象关系未声明",
    )?;
    let mut pending = Vec::new();
    for (name, rule) in rules {
        let targets = links.get(name).map(Vec::as_slice).unwrap_or_default();
        require(
            (rule.min_items..=rule.max_items).contains(&targets.len())
                && targets.iter().collect::<BTreeSet<_>>().len() == targets.len(),
            "领域对象关系违反基数或包含重复对象",
        )?;
        require(
            targets.iter().all(|target| {
                uuid::Uuid::parse_str(target).is_ok_and(|id| id.to_string() == *target)
            }),
            "领域对象关系目标需要规范 UUID",
        )?;
        pending.extend(
            targets
                .iter()
                .map(|target| (target.clone(), Some(rule.target.as_str()))),
        );
    }
    let mut seen = BTreeMap::<Id, Id>::new();
    let mut versions = Vec::new();
    while let Some((target, expected_type)) = pending.pop() {
        require(target != id, "领域对象关系不可成环")?;
        if let Some(kind) = seen.get(&target) {
            require(
                expected_type.is_none_or(|expected| kind == expected),
                "领域对象关系类型不符",
            )?;
            continue;
        }
        require(
            seen.len() < MAX_RELATION_OBJECTS,
            "领域对象关系超出遍历预算",
        )?;
        let row = one(store, "governance", &domain_entity_key(project, &target))?;
        let entity = extract(&row, project)?
            .ok_or_else(|| err("not_found", "领域对象关系目标不在当前项目"))?;
        let kind = text(&entity, "type_ref")?;
        require(
            expected_type.is_none_or(|expected| kind == expected),
            "领域对象关系类型不符",
        )?;
        seen.insert(target, kind);
        versions.push(version(&row));
        pending.extend(
            relations(entity.get("relations"))?
                .into_values()
                .flatten()
                .map(|id| (id, None)),
        );
    }
    Ok(versions)
}

impl Engine {
    /// A page of this project's entities of certain types, each with the state of its workflows.
    pub fn domain_entities(&self, query: EntityQuery) -> Result<Value> {
        self.domain_entities_filtered(query, EntityFilter::default())
    }

    pub fn domain_entities_filtered(
        &self,
        query: EntityQuery,
        filter: EntityFilter,
    ) -> Result<Value> {
        self.domain_entities_at(query, filter, "", 0)
    }

    pub fn domain_entities_at(
        &self,
        query: EntityQuery,
        filter: EntityFilter,
        digest: &str,
        epoch: u64,
    ) -> Result<Value> {
        let project = self.domain_entity_project()?;
        filtered_entity_page(
            self.store.as_ref(),
            &project,
            query,
            filter,
            (digest, epoch),
        )
    }

    /// Bind registered list fields to the submitting project's immutable
    /// material identities and OCC versions. Never scan arbitrary user JSON.
    pub(crate) fn material_list_versions(
        &self,
        field: &Value,
        data: &Value,
    ) -> Result<Vec<ResourceVersion>> {
        let Some(list) = field.as_str().and_then(|field| data.get(field)) else {
            return Ok(Vec::new());
        };
        let records: Vec<MaterialRef> = serde_json::from_value(list.clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        require(records.len() <= 32, "材料引用超过单次上限")?;
        require(
            records.iter().all(|m| !m.purpose.starts_with("holdout:")),
            "留验专用材料不可作为业务实体输入",
        )?;
        records
            .iter()
            .map(|reference| self.material_witness(reference))
            .collect()
    }

    pub fn read_domain_entity(&self, id: &str) -> Result<Value> {
        let project = self.domain_entity_project()?;
        let row = one(
            self.store.as_ref(),
            "governance",
            &domain_entity_key(&project, id),
        )?;
        let entity = extract(&row, &project)?;
        entity.ok_or_else(|| err("not_found", "领域对象不存在"))
    }

    pub fn read_domain_submission(&self, root: &str) -> Result<Option<Value>> {
        let row = one(
            self.store.as_ref(),
            "governance",
            &format!("domain-submission:{root}"),
        )?;
        Ok(row.value.map(|value| value["data"].clone()))
    }

    pub fn write_domain_entity(
        &self,
        digest: &str,
        rules: &BTreeMap<String, DomainRelation>,
        command: &Command,
        context: &InvocationContext,
    ) -> Result<Value> {
        let project = self.domain_entity_project()?;
        context.require_project(&project)?;
        require(
            matches!(context.actor(), WorkflowActor::Human),
            "领域对象编辑需要人类会话",
        )?;
        let id = command
            .target
            .as_deref()
            .ok_or_else(|| err("invalid_params", "领域对象缺少 ID"))?;
        let key = domain_entity_key(&project, id);
        let receipt_id = format!(
            "domain-entity:{}",
            configuration_hash(&(digest, &project, &command.command_id))
        );
        let fingerprint = configuration_hash(&(digest, &project, command, context));
        if let Some(receipt) = self.store.replay_commit(&receipt_id, &fingerprint)? {
            return Ok(receipt.result);
        }
        let live = one(self.store.as_ref(), "project_live", &project)?;
        require(live.revision == 1, "历史项目只读")?;
        let active = one(self.store.as_ref(), "workflow_active_owner", id)?;
        require(
            active
                .value
                .as_ref()
                .is_some_and(|row| row["active"] == false),
            "领域对象有在途根流程",
        )?;
        let row = one(self.store.as_ref(), "governance", &key)?;
        if command.expected_revision != Some(row.revision) {
            return Err(err("revision_conflict", "领域对象修订已变化"));
        }
        let type_ref = text(&command.payload, "type_ref")?;
        let previous = extract(&row, &project)?;
        if command.payload["public_origin"] == true {
            require(
                command.payload["data"]["origin"]["kind"] != "improvement",
                "自动立项来源只能由工作流签发",
            )?;
            reject_delegated_origin(
                previous.as_ref().map(|e| &e["data"]),
                &command.payload["data"],
            )?;
        }
        if row.value.is_some() && previous.is_none() {
            return Err(err("not_found", "领域对象已删除"));
        }
        require(
            previous
                .as_ref()
                .is_none_or(|entity| entity["type_ref"] == type_ref),
            "领域对象类型不可变更",
        )?;
        require(
            previous
                .as_ref()
                .is_none_or(|entity| entity.get("origin").is_none()),
            "工作流提交的领域产物不可覆盖",
        )?;
        transition(
            &command.payload["lifecycle"],
            previous.as_ref().map(|entity| &entity["data"]),
            &command.payload["data"],
        )?;
        let links = relations(command.payload.get("relations"))?;
        let mut versions = vec![version(&row), version(&live), version(&active)];
        versions.extend(
            self.material_list_versions(
                &command.payload["material_list"],
                &command.payload["data"],
            )?,
        );
        versions.extend(entity_read_version(command, &project)?);
        let require_unstarted = command
            .payload
            .get("require_unstarted")
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| err("invalid_params", "require_unstarted 必须为布尔值"))
            })
            .transpose()?
            .unwrap_or(false);
        if require_unstarted || command.payload.get("workflow_inputs").is_some() {
            let workflows = one(self.store.as_ref(), "workflows_for_owner", id)?;
            if workflows.revision != 0 {
                return Err(err(
                    "domain_entity_in_use",
                    "此工作已启动过流程，无法保存草稿字段。",
                ));
            }
            versions.push(version(&workflows));
        }
        versions.extend(relation_versions(
            self.store.as_ref(),
            &project,
            id,
            rules,
            &links,
        )?);
        if let Some(fields) = command
            .payload
            .get("artifact_fields")
            .and_then(Value::as_array)
        {
            let names: Vec<String> = fields
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            versions.extend(check_artifact_fields(
                self.store.as_ref(),
                &names,
                &command.payload["data"],
            )?);
        }
        let revision = row.revision + 1;
        let mut entity = json!({
            "id":id,"project_id":project,"type_ref":type_ref,
            "revision":revision,"data":command.payload["data"],"relations":links,
        });
        if let Some(inputs) = command.payload.get("workflow_inputs").or_else(|| {
            previous
                .as_ref()
                .and_then(|entity| entity.get("workflow_inputs"))
        }) {
            require(
                inputs.is_object() && inputs.to_string().len() <= 16 * 1024,
                "流程输入必须是 16 KiB 以内的 JSON 对象",
            )?;
            entity["workflow_inputs"] = inputs.clone();
        }
        let stored = storage_record(
            &project,
            &key,
            digest,
            &entity,
            revision,
            command
                .payload
                .get("index")
                .cloned()
                .unwrap_or_else(|| json!({})),
        )?;
        self.store
            .commit_changes(&PreparedChangeSet {
                command_id: receipt_id,
                fingerprint,
                read_set: ReadSet::new(versions)?,
                changes: vec![ResourceChange {
                    resource: row.resource,
                    value: stored.to_storage(),
                }],
                result: entity,
                time: now() as i64,
            })
            .map(|receipt| receipt.result)
    }

    pub fn delete_domain_entity(
        &self,
        digest: &str,
        command: &Command,
        context: &InvocationContext,
    ) -> Result<Value> {
        let project = self.domain_entity_project()?;
        context.require_project(&project)?;
        require(
            matches!(context.actor(), WorkflowActor::Human),
            "领域对象删除需要人类会话",
        )?;
        let id = command
            .target
            .as_deref()
            .ok_or_else(|| err("invalid_params", "领域对象缺少 ID"))?;
        let receipt_id = format!(
            "domain-entity:{}",
            configuration_hash(&(digest, &project, &command.command_id))
        );
        let fingerprint = configuration_hash(&("delete", digest, &project, command, context));
        if let Some(receipt) = self.store.replay_commit(&receipt_id, &fingerprint)? {
            return Ok(receipt.result);
        }
        let live = one(self.store.as_ref(), "project_live", &project)?;
        require(live.revision == 1, "历史项目只读")?;
        let key = domain_entity_key(&project, id);
        let row = one(self.store.as_ref(), "governance", &key)?;
        let entity =
            extract(&row, &project)?.ok_or_else(|| err("not_found", "领域对象不存在或已删除"))?;
        if command.expected_revision != Some(row.revision) {
            return Err(err("revision_conflict", "领域对象修订已变化"));
        }
        require(
            entity.get("origin").is_none(),
            "工作流提交的领域产物不可删除",
        )?;
        let workflows = one(self.store.as_ref(), "workflows_for_owner", id)?;
        if workflows.revision != 0 {
            return Err(err(
                "domain_entity_in_use",
                "该对象已有工作流记录，无法删除",
            ));
        }
        let references = one(
            self.store.as_ref(),
            "domain_entity_referenced",
            &json!([project, id]).to_string(),
        )?;
        if references.revision != 0 {
            return Err(err(
                "domain_entity_in_use",
                "该对象仍被其他领域对象引用，请先解除关联",
            ));
        }

        // Keep the governance identity and advance its version without retaining live payload.
        let mut deleted = restored(self, &row)?;
        update_record(&mut deleted, json!({"digest":digest,"deleted":true}));
        deleted.immutable = true;
        let revision = deleted.revision;
        let mut versions = vec![
            version(&row),
            version(&live),
            version(&workflows),
            version(&references),
        ];
        versions.extend(entity_read_version(command, &project)?);
        self.store
            .commit_changes(&PreparedChangeSet {
                command_id: receipt_id,
                fingerprint,
                read_set: ReadSet::new(versions)?,
                changes: vec![ResourceChange {
                    resource: row.resource,
                    value: deleted.to_storage(),
                }],
                result: json!({"id":id,"revision":revision,"deleted":true}),
                time: now() as i64,
            })
            .map(|receipt| receipt.result)
    }

    fn domain_entity_project(&self) -> Result<Id> {
        self.store
            .project_id()
            .ok_or_else(|| err("invalid_scope", "领域对象需要项目库"))
    }

    pub(crate) fn native_platform_entities_create(
        &self,
        request: &PlatformToolRequest,
        resources: &WorkflowResources,
    ) -> Result<(Value, ReadSet, Vec<ResourceChange>)> {
        const MAX_ITEMS: usize = 64;
        const MAX_DATA_BYTES: usize = 16 * 1024;
        let project = self.domain_entity_project()?;
        require(project == request.project_id, "领域对象创建跨项目")?;
        let live = one(self.store.as_ref(), "project_live", &project)?;
        require(live.revision == 1, "历史项目只读")?;
        let items = request.arguments["items"]
            .as_array()
            .ok_or_else(|| err("invalid_params", "items 应为数组"))?;
        require(
            !items.is_empty() && items.len() <= MAX_ITEMS,
            "批量创建领域对象数量需在 1 到 64 之间",
        )?;
        let domain_reader = self
            .domain_reader
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "领域运行端未启用"))?;
        let validator = self
            .tool_executor
            .as_ref()
            .ok_or_else(|| err("configuration_required", "缺少领域对象 Schema 校验器"))?;
        let step_execution_id = request.step_execution_id();
        let tool_call_id = request
            .caller
            .as_ref()
            .map(|caller| caller.call_id.as_str())
            .unwrap_or(&request.execution_id);

        let default_type_ref = request.arguments.get("type_ref").and_then(Value::as_str);
        let default_relations = request.arguments.get("relations");

        let mut reads = ReadSet::new(vec![version(&live)])?;
        let mut changes = Vec::new();
        let mut created = Vec::with_capacity(items.len());
        let mut seen_keys = BTreeSet::new();

        for (index, item) in items.iter().enumerate() {
            let item_obj = item
                .as_object()
                .ok_or_else(|| err("invalid_params", "领域对象项应为 JSON 对象"))?;
            let wrapper_form = item_obj.get("data").is_some_and(Value::is_object)
                && (item_obj.contains_key("type_ref")
                    || item_obj
                        .keys()
                        .all(|k| matches!(k.as_str(), "key" | "type_ref" | "data" | "relations")));
            let key = match item_obj.get("key") {
                None => None,
                Some(Value::String(k)) if !k.is_empty() && k.len() <= 64 => {
                    require(seen_keys.insert(k.clone()), "批量创建领域对象的 key 重复")?;
                    Some(k.clone())
                }
                _ => {
                    return Err(err(
                        "invalid_params",
                        "领域对象 key 需为 1 到 64 字符字符串",
                    ));
                }
            };
            let (type_ref, data, raw_links) = if wrapper_form {
                let type_ref = match item_obj.get("type_ref").and_then(Value::as_str) {
                    Some(t) if !t.is_empty() => t.to_owned(),
                    _ => default_type_ref
                        .filter(|t| !t.is_empty())
                        .ok_or_else(|| err("invalid_params", "领域对象缺少 type_ref"))?
                        .to_owned(),
                };
                let data = item_obj
                    .get("data")
                    .filter(|value| value.is_object())
                    .ok_or_else(|| err("invalid_params", "领域对象 data 应为 JSON 对象"))?;
                let raw_links = relations(item_obj.get("relations").or(default_relations))?;
                (type_ref, data, raw_links)
            } else {
                let type_ref = default_type_ref
                    .filter(|t| !t.is_empty())
                    .ok_or_else(|| err("invalid_params", "领域对象缺少 type_ref"))?
                    .to_owned();
                let raw_links = relations(default_relations)?;
                (type_ref, item, raw_links)
            };
            require(
                data.to_string().len() <= MAX_DATA_BYTES,
                "领域对象数据超出预算",
            )?;
            let spec = domain_reader
                .entity_type(&project, &type_ref)?
                .ok_or_else(|| err("not_found", "活动包未声明此领域对象类型"))?;
            validator.validate_arguments(&spec.schema, data)?;
            if spec.schema["x-devdesk-delegated-origin"] == true {
                reject_delegated_origin(None, data)?;
            }
            reads = reads.merge(
                self.material_list_versions(&spec.schema["x-devdesk-material-list"], data)?,
            )?;
            transition(&spec.schema["x-devdesk-lifecycle"], None, data)?;
            reads = reads.merge(check_artifact_fields(
                self.store.as_ref(),
                &spec.artifact_fields,
                data,
            )?)?;

            let expanded_links: Relations = raw_links
                .into_iter()
                .map(|(relation_name, targets)| {
                    let resolved = targets
                        .into_iter()
                        .map(|target| {
                            if target == "$owner" {
                                request.owner_id.clone()
                            } else {
                                target
                            }
                        })
                        .collect();
                    (relation_name, resolved)
                })
                .collect();

            let slot = key
                .as_deref()
                .map(|k| format!("key:{k}"))
                .unwrap_or_else(|| format!("index:{index}"));
            let id = deterministic_entity_id(
                self.store.as_ref(),
                step_execution_id,
                tool_call_id,
                &slot,
            )?;
            let rel_versions = relation_versions(
                self.store.as_ref(),
                &project,
                &id,
                &spec.relations,
                &expanded_links,
            )?;
            reads = reads.merge(rel_versions)?;

            let storage_key = domain_entity_key(&project, &id);
            let existing = one(self.store.as_ref(), "governance", &storage_key)?;
            let entity = json!({
                "id": id,
                "project_id": project,
                "type_ref": type_ref,
                "revision": 1,
                "data": data,
                "relations": expanded_links,
                "origin": {
                    "owner_id": request.owner_id,
                    "root_id": resources.instance.root_instance_id,
                    "execution_id": step_execution_id,
                    "tool_call_id": tool_call_id,
                },
            });
            reads = reads.merge([version(&existing)])?;
            if let Some(mut previous) = extract(&existing, &project)? {
                // A subsequent work configuration change can advance the owner revision.
                // Replaying the creation compares its original data and provenance.
                previous["revision"] = entity["revision"].clone();
                if previous != entity {
                    return Err(err(
                        "revision_conflict",
                        "目标领域对象 ID 已存在且与本次创建内容不符",
                    ));
                }
            } else {
                require(existing.revision == 0, "领域对象原记录状态异常")?;
                let stored = storage_record(
                    &project,
                    &storage_key,
                    &spec.package_digest,
                    &entity,
                    1,
                    index_entries(&spec.indexes, data)?,
                )?;
                changes.push(ResourceChange {
                    resource: existing.resource,
                    value: stored.to_storage(),
                });
            }

            let mut entry = json!({
                "id": id,
                "type_ref": type_ref,
                "revision": 1,
                "data": data,
                "relations": expanded_links,
                "work_ref": {
                    "kind": "entity",
                    "id": id,
                    "project": project,
                },
            });
            if let Some(k) = key {
                entry["key"] = json!(k);
            }
            created.push(entry);
        }

        Ok((json!({"created": created}), reads, changes))
    }

    /// `entities.patch`: atomic, revision-guarded merge-patch of the data of up to 64 live
    /// entities. Every item names the revision it read; one stale item rejects the whole call.
    pub(crate) fn native_platform_entities_patch(
        &self,
        request: &PlatformToolRequest,
    ) -> Result<(Value, ReadSet, Vec<ResourceChange>)> {
        const MAX_ITEMS: usize = 64;
        const MAX_DATA_BYTES: usize = 16 * 1024;
        let project = self.domain_entity_project()?;
        require(project == request.project_id, "领域对象修改跨项目")?;
        let items = request.arguments["items"]
            .as_array()
            .ok_or_else(|| err("invalid_params", "items 应为数组"))?;
        require(
            !items.is_empty() && items.len() <= MAX_ITEMS,
            "批量修改领域对象数量需在 1 到 64 之间",
        )?;
        let domain_reader = self
            .domain_reader
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "领域运行端未启用"))?;
        let validator = self
            .tool_executor
            .as_ref()
            .ok_or_else(|| err("configuration_required", "缺少领域对象 Schema 校验器"))?;
        let mut reads = ReadSet::default();
        let mut changes = Vec::new();
        let mut patched = Vec::with_capacity(items.len());
        let mut seen = BTreeSet::new();
        for item in items {
            let id = item["id"]
                .as_str()
                .filter(|id| {
                    uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == *id)
                })
                .ok_or_else(|| err("invalid_params", "领域对象 ID 需要规范 UUID"))?;
            require(seen.insert(id.to_owned()), "同一批修改不能重复对象")?;
            let expected = item["expected_revision"]
                .as_u64()
                .ok_or_else(|| err("invalid_params", "缺少领域对象原修订"))?;
            let set = item["set"]
                .as_object()
                .filter(|set| !set.is_empty())
                .ok_or_else(|| err("invalid_params", "set 需要非空 JSON 对象"))?;
            let row = one(
                self.store.as_ref(),
                "governance",
                &domain_entity_key(&project, id),
            )?;
            let mut entity = extract(&row, &project)?
                .ok_or_else(|| err("not_found", "领域对象不存在或已删除"))?;
            if row.revision != expected {
                return Err(err(
                    "precondition_failed",
                    format!("领域对象修订已变化: 期望 {expected}，当前 {}", row.revision),
                ));
            }
            let type_ref = text(&entity, "type_ref")?;
            let spec = domain_reader
                .entity_type(&project, &type_ref)?
                .ok_or_else(|| err("not_found", "活动包未声明此领域对象类型"))?;
            let mut data = entity["data"].clone();
            merge_patch(&mut data, &Value::Object(set.clone()));
            require(
                data.is_object() && data.to_string().len() <= MAX_DATA_BYTES,
                "领域对象数据超出预算",
            )?;
            validator.validate_arguments(&spec.schema, &data)?;
            if spec.schema["x-devdesk-delegated-origin"] == true {
                reject_delegated_origin(Some(&entity["data"]), &data)?;
            }
            reads = reads.merge(
                self.material_list_versions(&spec.schema["x-devdesk-material-list"], &data)?,
            )?;
            transition(
                &spec.schema["x-devdesk-lifecycle"],
                Some(&entity["data"]),
                &data,
            )?;
            reads = reads.merge([version(&row)])?;
            reads = reads.merge(check_artifact_fields(
                self.store.as_ref(),
                &spec.artifact_fields,
                &data,
            )?)?;
            let revision = row.revision + 1;
            entity["data"] = data.clone();
            entity["revision"] = json!(revision);
            let stored = storage_record(
                &project,
                &domain_entity_key(&project, id),
                &spec.package_digest,
                &entity,
                revision,
                index_entries(&spec.indexes, &data)?,
            )?;
            changes.push(ResourceChange {
                resource: row.resource,
                value: stored.to_storage(),
            });
            patched.push(json!({"id":id,"type_ref":type_ref,"revision":revision,"data":data}));
        }
        Ok((json!({"patched": patched}), reads, changes))
    }
}

/// RFC 7386 merge patch: objects merge key by key, `null` removes a key, anything else replaces.
fn merge_patch(target: &mut Value, patch: &Value) {
    let Value::Object(changes) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = json!({});
    }
    let fields = target.as_object_mut().expect("object after reset");
    for (key, value) in changes {
        if value.is_null() {
            fields.remove(key);
        } else {
            merge_patch(fields.entry(key.clone()).or_insert(Value::Null), value);
        }
    }
}

fn deterministic_entity_id(
    store: &dyn ProjectStore,
    execution_id: &str,
    tool_call_id: &str,
    item_slot: &str,
) -> Result<Id> {
    let digest = configuration_hash(&(
        "domain-entity/v5",
        store.namespace(),
        store.root(),
        execution_id,
        tool_call_id,
        item_slot,
    ));
    let mut bytes = [0u8; 16];
    for (slot, chunk) in bytes.iter_mut().zip(digest.as_bytes().as_chunks::<2>().0) {
        let hex = std::str::from_utf8(chunk).map_err(|e| err("storage", e.to_string()))?;
        *slot = u8::from_str_radix(hex, 16).map_err(|e| err("storage", e.to_string()))?;
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(uuid::Uuid::from_bytes(bytes).to_string())
}

/// Guard absence as well as revisions. The project journal also advances for a newly
/// matching entity that was not in the original list of object versions.
fn entity_read_version(command: &Command, project: &str) -> Result<Option<ResourceVersion>> {
    command
        .payload
        .get("expected_event_cursor")
        .map(|value| {
            Ok(ResourceVersion {
                resource: ResourceKey::new("domain_entity_snapshot", project),
                revision: value
                    .as_u64()
                    .ok_or_else(|| err("invalid_params", "对象快照版本必须为非负整数"))?,
            })
        })
        .transpose()
}

fn page_token(id: &str, position: u64, scope: &str) -> String {
    let tag = configuration_hash(&(scope, id, position));
    format!("{id}.{tag}")
}

fn query_scope(project: &str, package: (&str, u64), types: &[Id], filter: &EntityFilter) -> String {
    configuration_hash(&("entities/id/v1", project, package, types, filter))
}

fn filtered_entity_page(
    store: &dyn ProjectStore,
    project: &str,
    query: EntityQuery,
    mut filter: EntityFilter,
    package: (&str, u64),
) -> Result<Value> {
    query.validate()?;
    filter.validate()?;
    require(
        filter.window.is_none() || query.after.is_none(),
        "对象窗口不能同时指定 after",
    )?;
    let mut expected = None;
    let offset = filter.window.as_mut().map(|window| {
        expected = window.snapshot.take();
        std::mem::take(&mut window.offset)
    });
    let scope = query_scope(project, package, &query.types, &filter);
    if let Some(window) = &mut filter.window {
        window.offset = offset.unwrap_or_default();
    }
    let boundary = query
        .after
        .as_deref()
        .and_then(|token| token.split_once('.'));
    let page = store.domain_entity_page(&crate::read_models::DomainEntityQuery {
        types: query.types,
        after: boundary.map(|(id, _)| domain_entity_key(project, id)),
        limit: query.limit,
        filter,
    })?;
    let snapshot =
        offset.map(|_| configuration_hash(&("entities/creation/v1", &scope, page.cursor)));
    if expected.is_some() && expected != snapshot
        || boundary.is_some_and(|(id, _)| {
            query.after.as_deref() != Some(&page_token(id, page.cursor, &scope))
        })
    {
        return Err(err(
            "entity_cursor_stale",
            "对象或查询范围已变化，请从第一页重新读取",
        ));
    }
    let records = page
        .records
        .into_iter()
        .map(|row| {
            let mut entity = read_payload(&row.payload, project, row.revision)?;
            let last = row
                .last
                .map(|last| serde_json::from_str::<Value>(&last))
                .transpose()
                .map_err(|error| err("storage", error.to_string()))?;
            entity["creation_order"] = json!(row.creation_order);
            entity["workflow"] = json!({"active": row.active, "last": last});
            Ok(entity)
        })
        .collect::<Result<Vec<_>>>()?;
    let next_after = (page.more && offset.is_none())
        .then(|| records.last().and_then(|record| record["id"].as_str()))
        .flatten()
        .map(|id| page_token(id, page.cursor, &scope));
    let mut result =
        json!({"records": records, "next_after": next_after, "event_cursor": page.cursor});
    if let Some(summary) = page.summary {
        result["window_snapshot"] = json!(snapshot);
        result["summary"] = summary;
        result["next_offset"] = json!(
            offset
                .filter(|_| page.more)
                .map(|value| u64::from(value) + query.limit as u64)
        );
    }
    Ok(result)
}

/// Non-scoped packages retain the original bounded list contract.
pub fn handler_entities(
    store: &dyn ProjectStore,
    project: &str,
    selection: &EntitySelection,
) -> Result<Value> {
    handler_entities_for(store, project, selection, &Value::Null, ("", 0))
}

impl EntityScope {
    fn resolve(&self, input: &Value) -> Result<(EntityFilter, Option<String>)> {
        let invalid = || err("invalid_params", "对象查询键或分页游标不符合声明");
        let key = input.pointer(&self.key).ok_or_else(invalid)?;
        let after = match self
            .page_after
            .as_ref()
            .and_then(|path| input.pointer(path))
        {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_str().ok_or_else(invalid)?.to_owned()),
        };
        let mut filter = EntityFilter::default();
        if let Some(field) = &self.index {
            filter.index = Some(EntityIndexFilter {
                field: field.clone(),
                equals: Some(key.clone()),
                prefix: None,
                min: None,
                max: None,
            });
        } else {
            let values = key
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(key));
            if values.is_empty() || values.len() > MAX_ENTITY_PAGE {
                return Err(invalid());
            }
            let ids = values
                .iter()
                .map(|v| v.as_str().map(str::to_owned).ok_or_else(invalid))
                .collect::<Result<Vec<_>>>()?;
            if let Some(field) = &self.relation {
                filter.relation = Some(field.clone());
                filter.related_to = ids;
            } else {
                filter.ids = ids;
            }
        }
        Ok((filter, after))
    }
}

fn attach_receipt(store: &dyn ProjectStore, project: &str, entity: &mut Value) -> Result<()> {
    let Some(instance) = entity["workflow"]["last"]["id"].as_str() else {
        return Ok(());
    };
    for ext in crate::registered_engine_extensions() {
        if let Some(receipt) = ext.workflow_delivery_summary(store, project, instance)? {
            if receipt["owner_id"] == entity["id"] && receipt["instance_id"] == instance {
                entity["workflow"]["delivery"] = receipt;
            }
            break;
        }
    }
    Ok(())
}

/// A decision requires every matching record in one snapshot. A list may continue at
/// the last record actually returned, even when the byte limit splits a SQL page.
pub fn handler_entities_for(
    store: &dyn ProjectStore,
    project: &str,
    selection: &EntitySelection,
    input: &Value,
    package: (&str, u64),
) -> Result<Value> {
    selection.validate()?;
    let (filter, mut after) = selection
        .scope
        .as_ref()
        .map(|s| s.resolve(input))
        .transpose()?
        .unwrap_or_default();
    let complete = selection
        .scope
        .as_ref()
        .is_some_and(|s| s.page_after.is_none());
    let scope = query_scope(project, package, &selection.types, &filter);
    let mut entities = Vec::new();
    let mut bytes = 2; // opening and closing array brackets
    let receipts = selection
        .scope
        .as_ref()
        .is_some_and(|s| s.workflow_receipts);
    let mut target = None;
    if let Some(kind) = selection
        .scope
        .as_ref()
        .and_then(|s| s.target_type.as_ref())
    {
        require_params(filter.related_to.len() == 1, "关系目标需要唯一对象 ID")?;
        let mut page = filtered_entity_page(
            store,
            project,
            EntityQuery {
                types: vec![kind.clone()],
                after: None,
                limit: 1,
            },
            EntityFilter {
                ids: filter.related_to.clone(),
                ..Default::default()
            },
            package,
        )?;
        let mut record = page["records"]
            .as_array_mut()
            .and_then(Vec::pop)
            .ok_or_else(|| err("not_found", "指定的关系目标不存在"))?;
        if receipts {
            attach_receipt(store, project, &mut record)?;
        }
        bytes += record.to_string().len();
        if bytes > MAX_ENTITY_INPUT {
            return Err(err("entity_too_large", "关系目标超过领域输入上限"));
        }
        target = Some((page["event_cursor"].take(), record));
    }
    let (cursor, more) = 'pages: loop {
        let mut page = filtered_entity_page(
            store,
            project,
            EntityQuery {
                types: selection.types.clone(),
                after,
                limit: (selection.max_items - entities.len()).min(ENTITY_READ),
            },
            filter.clone(),
            package,
        )?;
        let cursor = page["event_cursor"]
            .as_u64()
            .ok_or_else(|| err("storage", "对象快照缺失"))?;
        let Value::Array(rows) = page["records"].take() else {
            return Err(err("storage", "对象快照格式错误"));
        };
        for mut record in rows {
            if receipts {
                attach_receipt(store, project, &mut record)?;
            }
            let next = bytes + usize::from(!entities.is_empty()) + record.to_string().len();
            if next > MAX_ENTITY_INPUT {
                if entities.is_empty() {
                    return Err(err("entity_too_large", "单个对象超过领域输入上限"));
                }
                break 'pages (cursor, true);
            }
            bytes = next;
            entities.push(record);
        }
        after = page["next_after"].as_str().map(str::to_owned);
        if after.is_none() || entities.len() == selection.max_items {
            break (cursor, after.is_some());
        }
    };
    if complete && more {
        return Err(err(
            "evidence_incomplete",
            "限定范围内的对象超出交付上限，无法作出完整判断",
        ));
    }
    let next = if more {
        let last = entities
            .last()
            .ok_or_else(|| err("storage", "对象分页未推进"))?;
        Some(page_token(&text(last, "id")?, cursor, &scope))
    } else {
        None
    };
    if target
        .as_ref()
        .is_some_and(|(version, _)| *version != cursor)
        || (receipts && store.event_cursor()? != cursor)
    {
        return Err(err(
            "entity_cursor_stale",
            "对象或关联回执已更新，请重新读取",
        ));
    }
    let mut result =
        json!({"entities":entities,"truncated":more,"next_after":next,"event_cursor":cursor});
    if let Some((_, record)) = target {
        result["target"] = record;
    }
    Ok(result)
}

fn storage_record(
    project: &str,
    key: &str,
    digest: &str,
    entity: &Value,
    revision: u64,
    index: Value,
) -> Result<ConfigurationRecord> {
    // Domain payloads remain opaque to the configuration source-reference codec.
    let mut stored = record(
        KIND,
        key.into(),
        Scope::project(project),
        text(entity, "type_ref")?,
        revision,
        None,
        json!({"digest":digest,"payload":entity.to_string(),"index":index}),
        false,
    );
    stored.id = key.into();
    stored.revision = revision;
    Ok(stored)
}

pub(crate) fn workflow_binding_key(root: &str) -> String {
    format!("domain-workflow:{root}")
}

impl WorkflowCommit<'_> {
    pub(crate) fn record_domain_submission(
        &mut self,
        root: &ConfiguredWorkflowInstance,
        submitted: &BTreeMap<String, Id>,
    ) -> Result<()> {
        if submitted.is_empty() {
            return Ok(());
        }
        let mut row = record(
            "domain_workflow_submission",
            root.root_instance_id.clone(),
            Scope::project(&root.project_id),
            "Domain workflow submission".into(),
            1,
            None,
            json!({"owner_id":root.owner_id,"entities":submitted}),
            true,
        );
        row.id = format!("domain-submission:{}", root.root_instance_id);
        self.insert_record(&row)
    }
    pub(crate) fn commit_domain_outputs(
        &mut self,
        root: &ConfiguredWorkflowInstance,
        facts: &WorkflowFacts,
        decision: &str,
    ) -> Result<BTreeMap<String, Id>> {
        if root.parent_execution_id.is_some() {
            return Ok(BTreeMap::new());
        }
        let store = self.engine.store.as_ref();
        let frozen = one(
            store,
            "governance",
            &workflow_binding_key(&root.root_instance_id),
        )?;
        let Some(row) = &frozen.value else {
            return Ok(BTreeMap::new());
        };
        let binding: DomainWorkflowBinding = serde_json::from_str(&text(&row["data"], "contract")?)
            .map_err(|error| err("storage", error.to_string()))?;
        require(
            row["type"] == "domain_workflow_binding"
                && row["definition_id"] == root.root_instance_id,
            "原领域交付约束缺失",
        )?;
        let owner = one(
            store,
            "governance",
            &domain_entity_key(&root.project_id, &root.owner_id),
        )?;
        let entity =
            extract(&owner, &root.project_id)?.ok_or_else(|| err("not_found", "原领域对象缺失"))?;
        require(
            entity["type_ref"] == binding.owner_type
                && entity["revision"] == row["data"]["owner_revision"],
            "领域工作流必须提交到原对象修订",
        )?;
        self.witness([version(&frozen), version(&owner)])?;
        let mut submitted = BTreeMap::new();
        for (port, target) in &binding.outputs {
            let source = root
                .plan
                .document
                .outputs
                .get(port)
                .ok_or_else(|| err("blocked", "工作流缺少冻结的领域交付端口"))?;
            let value = facts
                .value(source)
                .ok_or_else(|| err("blocked", "领域交付缺少原产物"))?;
            require(value.to_string().len() <= 16 * 1024, "领域对象数据超出预算")?;
            self.engine
                .tool_executor
                .as_ref()
                .ok_or_else(|| err("configuration_required", "缺少领域交付 Schema 校验器"))?
                .validate_arguments(&target.schema, value)?;
            if target.schema["x-devdesk-delegated-origin"] == true {
                reject_delegated_origin(None, value)?;
            }
            transition(&target.schema["x-devdesk-lifecycle"], None, value)?;
            let execution = root
                .steps
                .iter()
                .find(|step| {
                    step.step == source.step && step.status == StepExecutionStatus::Completed
                })
                .ok_or_else(|| err("blocked", "领域交付需要已接纳的实际步骤"))?;
            let output_id = execution
                .outputs
                .get(&source.port)
                .ok_or_else(|| err("blocked", "领域交付需要原始输出身份"))?;
            let original = one(store, "governance", output_id)?;
            let raw = original
                .value
                .as_ref()
                .ok_or_else(|| err("storage", "原始输出缺失"))?;
            let artifact = text(&raw["data"], "artifact_id")?;
            require(
                raw["type"] == "workflow_output" && raw["data"]["execution_id"] == execution.id,
                "领域交付产物与原执行不符",
            )?;
            self.witness([version(&original)])?;
            let step = root
                .plan
                .document
                .steps
                .iter()
                .find(|step| step.key == source.step)
                .ok_or_else(|| err("storage", "原产物步骤定义缺失"))?;
            let mut signature = None;
            if step.confirmation == ConfirmationPolicy::Human {
                let approvals = one(store, "workflow_confirmations", &execution.id)?;
                signature = approvals
                    .value
                    .as_ref()
                    .and_then(Value::as_array)
                    .and_then(|rows| {
                        rows.iter()
                            .find(|row| {
                                row["data"]["actor"]["kind"] == "human"
                                    && row["data"]["input_digest"] == execution.input_digest
                                    && row["data"]["outputs"] == json!(execution.outputs)
                            })
                            .and_then(|row| row["id"].as_str().map(str::to_owned))
                    });
                require(signature.is_some(), "领域交付缺少绑定原产物的人工签署")?;
                self.witness([version(&approvals)])?;
            }
            let id = self.object_id(&format!("domain-output:{port}"))?;
            let key = domain_entity_key(&root.project_id, &id);
            let links = target
                .owner_relations
                .iter()
                .map(|name| (name, [&root.owner_id]))
                .collect::<BTreeMap<_, _>>();
            let entity = json!({
                "relations":links,
                "id":id,"project_id":root.project_id,"type_ref":target.type_ref,"revision":1,"data":value,
                "origin":{"owner_id":root.owner_id,"owner_revision":owner.revision,
                    "root_id":root.root_instance_id,"plan_revision_id":root.active_plan_revision_id,
                    "execution_id":execution.id,"output_id":output_id,"artifact_id":artifact,
                    "input_digest":execution.input_digest,"value_digest":configuration_hash(value),
                    "producer":raw["data"]["provenance"],"decision_id":decision,"human_signature_id":signature}
            });
            let stored = storage_record(
                &root.project_id,
                &key,
                &binding.digest,
                &entity,
                1,
                index_entries(&target.indexes, value)?,
            )?;
            self.insert_record(&stored)?;
            submitted.insert(port.clone(), id);
        }
        Ok(submitted)
    }
}

pub fn extract(row: &ResourceSnapshot, project: &str) -> Result<Option<Value>> {
    let Some(value) = row.value.as_ref() else {
        return Ok(None);
    };
    let record = ConfigurationRecord::from_storage(value.clone())?;
    require(
        record.r#type == KIND && record.scope == Scope::project(project),
        "领域对象不属于当前项目",
    )?;
    if record.data["deleted"] == true {
        return Ok(None);
    }
    let payload = record.data["payload"]
        .as_str()
        .ok_or_else(|| err("storage", "领域对象数据缺失"))?;
    read_payload(payload, project, row.revision).map(Some)
}

pub(crate) fn live_entity_record(raw: &Value) -> bool {
    raw["type"] == KIND && raw["data"]["deleted"] != true
}

fn read_payload(payload: &str, project: &str, revision: u64) -> Result<Value> {
    let mut entity: Value =
        serde_json::from_str(payload).map_err(|error| err("storage", error.to_string()))?;
    require(
        entity["project_id"] == project
            && entity["revision"]
                .as_u64()
                .is_some_and(|payload_revision| (1..=revision).contains(&payload_revision)),
        "领域对象与存储行不符",
    )?;
    // Work configuration publication advances the row without rewriting its opaque data.
    entity["revision"] = json!(revision);
    Ok(entity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predecessor_does_not_become_a_workspace_parent() {
        let feature = json!({"relations":{"predecessor":["previous-feature"]}});
        assert_eq!(workspace_parent(&feature, "project"), None);
        assert_eq!(
            workspace_target_owner(Some(&feature), "project", false).unwrap(),
            "project"
        );

        let task = json!({"origin":{"owner_id":"feature"},"relations":{"related":["other"]}});
        assert_eq!(workspace_parent(&task, "project"), Some("feature"));
        assert_eq!(
            workspace_target_owner(Some(&task), "project", true).unwrap(),
            "feature"
        );

        let project_output =
            json!({"origin":{"owner_id":"project"},"relations":{"reference":["other"]}});
        assert_eq!(workspace_parent(&project_output, "project"), None);
    }

    #[test]
    fn existing_child_worktree_uses_its_unique_parent_relation() {
        let task = json!({"relations":{"feature":["feature"]}});
        assert_eq!(
            workspace_target_owner(Some(&task), "project", true).unwrap(),
            "feature"
        );

        let ambiguous = json!({"relations":{"feature":["feature"],"other":["different"]}});
        assert!(workspace_target_owner(Some(&ambiguous), "project", true).is_err());
    }
}
