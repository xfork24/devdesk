//! Project state and the records shared across configuration and runtime.

use crate::*;

/// Isolated execution namespace for dataset-wide discussions, never a Project row.
pub const GLOBAL_DISCUSSION_NAMESPACE: &str = "00000000-0000-4000-8000-000000000000";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MaterialOwner {
    Global,
    Project { id: Id },
}
pub fn material_owner(project: Option<&str>) -> Result<MaterialOwner> {
    match project {
        None => Ok(MaterialOwner::Global),
        Some(id) => Ok(MaterialOwner::Project { id: id.into() }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Draft,
    Completed,
    Prepared,
    Running,
    Failed,
    Cancelled,
    Interrupted,
    Queued,
    Succeeded,
    Active,
    Released,
    CleanupFailed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Human,
    External,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: Id,
    pub title: String,
    pub workspace: String,
    pub workspace_definition: Option<Workspace>,
    /// What the package's project connection handler returned for this project. The kernel
    /// keeps it as it is; an extension that recognizes it reads it its own way.
    #[serde(default)]
    pub connection: Option<Value>,
    pub execution_mode: String,
    pub concurrency: u32,
    pub revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub id: Id,
    #[serde(default)]
    pub project_id: Option<Id>,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub version: u64,
    pub supersedes: Option<Id>,
    #[serde(default)]
    pub input_refs: Vec<Id>,
    pub origin: Origin,
    pub artifact_id: Option<Id>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Definition {
    pub id: Id,
    pub family: String,
    pub name: String,
    pub version: u64,
    pub supersedes: Option<Id>,
    pub body: String,
    #[serde(default)]
    pub agent_profile: Option<AgentProfile>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: Id,
    pub owner_id: Id,
    pub agent: Id,
    pub harness: String,
    pub sandbox: String,
    pub snapshot_id: Option<Id>,
    pub instance: Option<ExecutionInstance>,
    pub origin: Origin,
    #[serde(default)]
    pub project_id: Option<Id>,
    #[serde(default)]
    pub scope: Option<SessionScope>,
    #[serde(default)]
    pub lifecycle: Option<SessionLifecycle>,
    #[serde(default)]
    pub runtime_binding: Option<RuntimeBinding>,
    #[serde(default)]
    pub external_session: Option<String>,
    #[serde(default)]
    pub predecessor: Option<Id>,
    #[serde(default)]
    pub revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Context {
    pub id: Id,
    pub owner_id: Id,
    pub content: String,
    pub revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub id: Id,
    #[serde(default)]
    pub project_id: Option<Id>,
    pub kind: String,
    pub content: String,
    pub documents: Vec<Id>,
    pub inherited_from: Option<Id>,
    pub capture: SnapshotCapture,
    #[serde(default)]
    pub runtime_bindings: Vec<RuntimeBinding>,
    #[serde(default)]
    pub execution_instances: Vec<Id>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub id: Id,
    #[serde(default)]
    pub project_id: Option<Id>,
    pub relative_path: String,
    pub sha256: String,
    pub media_type: String,
    pub origin: Origin,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: u64,
    pub target: Id,
    pub kind: String,
    pub detail: String,
    pub time: u64,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectState {
    #[serde(default)]
    pub orchestration_wakeups: Vec<OrchestrationWakeup>,
    #[serde(default)]
    pub orchestration_leases: Vec<OrchestrationLease>,
    #[serde(default)]
    pub governance: Vec<ConfigurationRecord>,
    #[serde(default)]
    pub turns: Vec<ConversationTurn>,
    #[serde(default)]
    pub conversation_events: Vec<ConversationEvent>,
    #[serde(default)]
    pub interactions: Vec<PendingInteraction>,
    #[serde(default)]
    pub proposals: Vec<Proposal>,
    #[serde(default)]
    pub executions: Vec<RuntimeExecution>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub extension_tables: std::collections::BTreeMap<String, Vec<Value>>,
    #[serde(skip)]
    pub harnesses: Vec<Harness>,
    #[serde(skip)]
    pub sandboxes: Vec<Sandbox>,
    pub projects: Vec<Project>,
    pub documents: Vec<Document>,
    #[serde(skip)]
    pub definitions: Vec<Definition>,
    pub sessions: Vec<Session>,
    pub contexts: Vec<Context>,
    pub snapshots: Vec<Snapshot>,
    pub artifacts: Vec<Artifact>,
    pub events: Vec<Event>,
}

impl ProjectState {
    pub fn extension_table(&self, name: &str) -> &[Value] {
        self.extension_tables.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn extension_table_mut(&mut self, name: &str) -> &mut Vec<Value> {
        self.extension_tables.entry(name.to_owned()).or_default()
    }
}

/// Exact provenance of the captured execution context.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SnapshotCapture {
    #[serde(default)]
    pub step_execution_ids: Vec<Id>,
    pub sessions: Vec<Id>,
    pub captured_at: Option<u64>,
    pub reason: String,
}
impl ProjectState {
    /// Agent revisions share one identity; a new revision is not an independent reviewer.
    pub fn agent_identity(&self, revision: &str) -> Result<Id> {
        let mut current = revision;
        let mut seen = std::collections::HashSet::new();
        loop {
            require(seen.insert(current.to_owned()), "Agent 修订链有环")?;
            let definition = self
                .definitions
                .iter()
                .find(|d| d.id == current && d.family == "agent")
                .ok_or_else(|| err("blocked", "Agent 身份修订缺失"))?;
            match definition.supersedes.as_deref() {
                Some(previous) => current = previous,
                None => return Ok(definition.id.clone()),
            }
        }
    }
}
