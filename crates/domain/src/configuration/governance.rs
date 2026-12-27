//! Versioned configuration and executable workflow contracts. No I/O.
use crate::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Hierarchical scope locator: `global` or `project:<id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Scope(pub String);
impl Default for Scope {
    fn default() -> Self {
        Self::global()
    }
}
impl<'de> Deserialize<'de> for Scope {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        let parts: Vec<_> = value.split(':').collect();
        let valid_id =
            |id: &str| !id.is_empty() && !id.chars().any(|c| c.is_whitespace() || c.is_control());
        let valid = match parts.as_slice() {
            ["global"] => true,
            ["project", project] => valid_id(project),
            _ => false,
        };
        if !valid {
            return Err(serde::de::Error::custom(
                "Scope 必须为 global 或 project:<id>",
            ));
        }
        Ok(Self(value))
    }
}
impl Scope {
    pub fn global() -> Self {
        Self("global".into())
    }
    pub fn project(project_id: impl Into<String>) -> Self {
        Self(format!("project:{}", project_id.into()))
    }
    pub fn is_global(&self) -> bool {
        self.0 == "global"
    }
    /// Owning project for project scopes.
    pub fn project_id(&self) -> Option<&str> {
        self.0.strip_prefix("project:")
    }
    pub fn visible_from(&self, target: &Self) -> bool {
        if self.is_global() {
            return true;
        }
        self.0
            .strip_prefix("project:")
            .is_some_and(|project| target.0.strip_prefix("project:") == Some(project))
    }
}
pub fn configuration_hash<T: Serialize>(value: &T) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).expect("serializable configuration"))
    )
}

/// Flattened reference fields live directly on the envelope, one `identity:revision`
/// string (or array of them) per key, allowlisted per definition type.
pub type References = BTreeMap<String, Value>;
/// Root-level reference keys owned by each definition type; unlisted types carry none.
pub fn reference_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "capability" => &[
            "harness_ref",
            "model_ref",
            "skills",
            "tools",
            "spec_refs",
            "role_refs",
        ],
        "agent" => &["role_ref", "capability_ref", "rsi_agent_ref"],
        "delivery_type" => &["spec_refs"],
        "harness" => &["model_providers", "model_catalog_ref"],
        "standard" => &[
            "root_workflow_refs",
            "default_workflow_ref",
            "base_standard_ref",
        ],
        _ => &[],
    }
}
/// The content digest covers flattened references as well as the remaining payload.
pub fn content_digest(refs: &References, data: &Value) -> String {
    configuration_hash(&(refs, data))
}
/// Missing keys read as JSON null, mirroring `Value` indexing on the payload map.
pub fn reference_value<'a>(refs: &'a References, key: &str) -> &'a Value {
    refs.get(key).unwrap_or(&Value::Null)
}
pub fn reference_id(refs: &References, key: &str) -> Result<Id> {
    refs.get(key)
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .ok_or_else(|| err("invalid_source", format!("缺少引用字段 {key}")))
}
pub fn reference_list(refs: &References, key: &str) -> Result<Vec<Id>> {
    refs.get(key)
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .map(|v| v.as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .ok_or_else(|| err("invalid_source", format!("引用字段 {key} 必须为列表")))
}

/// Typed envelope shared by configuration stores. Mutable kinds are explicitly allowlisted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigurationRecord {
    pub id: Id,
    pub r#type: String,
    pub definition_id: Id,
    pub scope: Scope,
    pub name: String,
    pub version: u64,
    pub supersedes: Option<Id>,
    pub content_hash: String,
    #[serde(flatten)]
    pub refs: References,
    pub data: Value,
    pub immutable: bool,
    pub revision: u64,
    pub created_at: u64,
}
impl ConfigurationRecord {
    pub fn is_deleted_workflow_draft(&self) -> bool {
        self.r#type == "workflow_draft" && self.data["deleted"] == true
    }

    pub fn decode<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_value(self.data.clone())
            .map_err(|e| err("invalid_configuration", format!("{}: {e}", self.id)))
    }
    pub fn is_definition(&self) -> bool {
        [
            "model",
            "model_provider",
            "model_catalog",
            "tool",
            "harness",
            "agent",
            "workflow",
            "standard",
            "skill",
            "spec",
            "delivery_type",
            "role",
            "capability",
            "integration",
            "integration_binding",
            "sandbox",
            "permission_profile",
            "permission_binding",
            "permission_assignment",
        ]
        .contains(&self.r#type.as_str())
    }
    /// Records persisted as source definitions: concept revisions and project selections.
    pub fn is_source_definition(&self) -> bool {
        self.is_definition()
            || ["project_configuration", "integration_project_configuration"]
                .contains(&self.r#type.as_str())
    }
    /// Column stores nest references under a dedicated key instead of the wire flattening.
    pub fn to_storage(&self) -> Value {
        let mut value = serde_json::to_value(self).expect("serializable configuration");
        let object = value.as_object_mut().expect("record is an object");
        let mut refs = serde_json::Map::new();
        // Runtime links belong in the same column but are not source-definition fields.
        let keys = match self.r#type.as_str() {
            "workflow_instance" => &[
                "improvement_evaluation",
                "improvement_request",
                "sampled_delivery",
            ][..],
            kind => reference_fields(kind),
        };
        for key in keys {
            if let Some(reference) = object.remove(*key) {
                refs.insert((*key).into(), reference);
            }
        }
        object.insert("refs".into(), Value::Object(refs));
        value
    }
    pub fn from_storage(value: Value) -> Result<Self> {
        let mut value = value;
        let object = value
            .as_object_mut()
            .ok_or_else(|| err("invalid_configuration", "存储记录必须为对象"))?;
        if let Some(Value::Object(refs)) = object.remove("refs") {
            for (key, reference) in refs {
                object.insert(key, reference);
            }
        }
        serde_json::from_value(value).map_err(|e| {
            err(
                "invalid_configuration",
                format!("存储记录反序列化失败: {e}"),
            )
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelDefinition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<crate::ModelPricing>,
    /// Service family, or an exact legacy connector ID for historical sources.
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default)]
    pub release: Option<String>,
    #[serde(default)]
    pub parameters: BTreeMap<String, Value>,
    #[serde(default)]
    pub capabilities: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessDefinition {
    pub provider: String,
    pub runtime_version: String,
    /// Exact managed build inputs; its first verified image is permanently bound separately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation: Option<HarnessInstallation>,
    #[serde(default)]
    pub capabilities: Vec<String>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolDefinition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<PlatformToolRuntime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_provider: Option<String>,
    pub qualified_name: String,
    /// What the tool does, for people reading its contract. Never part of the
    /// execution contract, so it may be refined without changing behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub implementation: String,
    /// The handler the tool runs. For `domain` it names a handler of the active package; for
    /// `platform` it names a registered implementation. A `platform` revision without it binds
    /// by `qualified_name`, which is how every revision before handlers were explicit reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handler: Option<String>,
    pub input_schema: Value,
    pub output_schema: Value,
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Who may call the tool. The first entry is its primary category. Empty means the
    /// revision predates the field; the implementation contract's default applies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<ToolCategory>,
    /// Behavior the definition declares. Absent means the revision predates the field and the
    /// implementation contract's default semantics apply. Present, it may only be equal to or
    /// stricter than the implementation contract; installation rejects anything looser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantics: Option<DeclaredToolSemantics>,
}

/// Who may call a tool. A tool lists one or more; the first is its primary category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCategory {
    /// Drives workflow execution; offered to workflow controllers.
    Control,
    /// Reads or changes project knowledge and configuration; offered to project managers.
    Manager,
    /// Works on business data; a free-form plan node may run it without the base workflow.
    DataPlane,
    /// Offered to an Agent for its own collaboration and context (messages, experience).
    Agent,
    /// A management-plane step: runs only where a workflow step names it explicitly; it is
    /// offered neither to controllers nor managers, nor reachable from a free-form plan node.
    WorkflowStep,
    /// Run by the kernel or an extension itself; never offered to an Agent.
    Internal,
}

/// An input field whose explicit `null` makes the step unconfigured and skipped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputFieldRef {
    pub input: String,
    pub field: String,
}

/// Behavior a tool definition declares (§2.1 of the tool-definition plan). Safety facts here
/// (`read_only`, `read_only_operations`, `requires_network`, `verifier`, `reconciliation`)
/// are checked against the implementation contract; the definition may only be stricter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredToolSemantics {
    /// The tool changes nothing, so an Agent with a read-only permission may call it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
    /// The tool needs network access in the effective permission profile.
    #[serde(default, skip_serializing_if = "is_false")]
    pub requires_network: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub requires_runtime_lease: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub produces_workspace_snapshot: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub preserves_workspace_continuation: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub emits_verification_report: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub reports_external_verification_failure: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub supports_independent_check_authoring: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional_when_input_field_null: Option<InputFieldRef>,
    /// Operations (selected by an `operation` argument) that never change anything.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_only_operations: Vec<String>,
    /// An argument whose presence makes a read-only operation effectful.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effectful_when_argument: Option<String>,
    /// The receipt verifier's contract (the extension group reference), equal to the code's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifier: Option<String>,
    /// The recovery class, by its wire name; equal to the code's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconciliation: Option<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl ToolDefinition {
    /// The kernel runs this tool itself, through a platform handler or a package's handler.
    pub fn kernel_executed(&self) -> bool {
        matches!(self.implementation.as_str(), "platform" | "domain")
    }
    /// The implementation this tool binds to. A `platform` revision without an explicit
    /// `handler` binds by `qualified_name`; that is the only compatibility rule for old ones.
    pub fn handler_id(&self) -> &str {
        self.handler.as_deref().unwrap_or(&self.qualified_name)
    }
    /// The primary category, if the definition declares one.
    pub fn primary_category(&self) -> Option<ToolCategory> {
        self.categories.first().copied()
    }
    /// Provider function names use portable identifier characters; handler IDs remain unchanged.
    pub fn call_name(&self) -> String {
        if self.kernel_executed() {
            format!("devdesk_{}", self.qualified_name.replace('.', "_"))
        } else {
            self.qualified_name.clone()
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformToolRuntime {
    pub harness_ref: Id,
    pub sandbox_ref: Id,
}
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentRuntimeBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_ref: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_ref: Option<Id>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentComposition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_ref: Option<Id>,
    pub role: AgentRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_ref: Option<Id>,
    pub instructions: String,
    pub model_ref: Id,
    pub harness_ref: Id,
    #[serde(default)]
    pub skills: Vec<Id>,
    #[serde(default)]
    pub tools: Vec<Id>,
    #[serde(default)]
    pub spec_refs: Vec<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_override: Option<AgentRuntimeBinding>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleDefinition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<DefinitionVisibility>,
    pub instructions: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentInstance {
    pub agent_revision_id: Id,
    pub scope: Scope,
    #[serde(default)]
    pub source_instance_id: Option<Id>,
    /// Created by the kernel for a formal task, never supplied by instance.create.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub managed_execution: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentExecutionConfiguration {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_protocol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_lock: Option<IntegrationLock>,
    pub agent_instance_id: Id,
    pub agent_revision_id: Id,
    pub composition_hash: String,
    pub model_revision_id: Id,
    pub harness_revision_id: Id,
    pub model_provider: String,
    pub model_parameters: BTreeMap<String, Value>,
    pub tool_revisions: Vec<Id>,
}

pub fn topological(nodes: &[(String, Vec<String>)]) -> Result<Vec<String>> {
    require(
        nodes.iter().all(|(key, deps)| {
            !key.trim().is_empty()
                && deps.iter().collect::<BTreeSet<_>>().len() == deps.len()
                && !deps.contains(key)
        }),
        "DAG 含空节点、自依赖或重复边",
    )?;
    let indices: BTreeMap<_, _> = nodes
        .iter()
        .enumerate()
        .map(|(index, (key, _))| (key.as_str(), index))
        .collect();
    require(indices.len() == nodes.len(), "DAG 节点重复")?;
    let mut remaining = Vec::with_capacity(nodes.len());
    let mut dependents = vec![Vec::new(); nodes.len()];
    let mut ready = BTreeSet::new();
    for (index, (_, deps)) in nodes.iter().enumerate() {
        remaining.push(deps.len());
        if deps.is_empty() {
            ready.insert(index);
        }
        for dependency in deps {
            let parent = indices
                .get(dependency.as_str())
                .ok_or_else(|| err("blocked", "DAG 有环或引用不存在的节点"))?;
            dependents[*parent].push(index);
        }
    }
    let mut done = Vec::with_capacity(nodes.len());
    // The lowest input index preserves the original first-ready-node order,
    // including nodes that become ready before an already queued sibling.
    while let Some(index) = ready.pop_first() {
        done.push(nodes[index].0.clone());
        for &dependent in &dependents[index] {
            remaining[dependent] -= 1;
            if remaining[dependent] == 0 {
                ready.insert(dependent);
            }
        }
    }
    require(done.len() == nodes.len(), "DAG 有环或引用不存在的节点")?;
    Ok(done)
}

impl ProjectState {
    pub fn configuration(&self, id: &str) -> Result<&ConfigurationRecord> {
        self.governance
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| err("not_found", format!("配置不存在: {id}")))
    }
    pub fn validate_governance(&self, before: &Self) -> Result<()> {
        let mut ids = BTreeSet::new();
        let mut versions = BTreeSet::new();
        for r in &self.governance {
            require(ids.insert(&r.id), "配置 ID 重复")?;
            if r.r#type == "delivery_type" && !before.governance.iter().any(|old| old == r) {
                self.validate_delivery_specs(&r.refs, &r.decode()?, &r.scope)?;
            }
            if r.is_definition() || r.r#type == "project_configuration" {
                require(
                    versions.insert((&r.r#type, &r.definition_id, r.version)),
                    "配置修订版本重复",
                )?;
            }
            if let Some(old) = before.governance.iter().find(|x| x.id == r.id) {
                require(
                    old.r#type == r.r#type
                        && old.definition_id == r.definition_id
                        && old.scope == r.scope,
                    "配置身份和 Scope 不可更改",
                )?;
                // Source definitions are identified by `identity:revision` alone; a
                // later write under the same reference replaces the earlier content.
                if old.immutable && !r.is_source_definition() {
                    require(old == r, "已发布配置和锁不可更改")?;
                }
                if r.r#type == "agent_instance" {
                    require(
                        old.data["agent_revision_id"] == r.data["agent_revision_id"]
                            && old.data["scope"] == r.data["scope"],
                        "Agent 的组合和范围不可更改",
                    )?;
                }
            }
            if r.r#type == "standard" {
                r.decode::<ConfiguredStandard>()?.validate()?;
                if !before.governance.iter().any(|old| old.id == r.id) {
                    standard_snapshot(self, &r.id, &r.scope)?;
                }
            }
            require(
                r.content_hash == content_digest(&r.refs, &r.data),
                "配置内容摘要不一致",
            )?;
        }
        require(
            before
                .governance
                .iter()
                .all(|r| self.governance.iter().any(|x| x.id == r.id)),
            "配置历史不能删除",
        )?;
        Ok(())
    }
}
