//! Versioned runtime definitions and concrete execution instances.
use crate::*;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    pub repository: String,
    pub path: String,
    pub mainline: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Harness {
    #[serde(default)]
    pub permission: Option<ResolvedPermission>,
    pub id: Id,
    pub provider: String,
    pub version: String,
    pub capabilities: Vec<String>,
    pub origin: Origin,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sandbox {
    #[serde(default)]
    pub permission: Option<ResolvedPermission>,
    pub id: Id,
    pub provider: String,
    pub version: String,
    pub platform: String,
    pub image: Option<String>,
    pub network: bool,
    pub origin: Origin,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionInstance {
    pub id: Id,
    pub operation_id: Id,
    pub harness: Harness,
    pub sandbox: Sandbox,
    pub external_session: Option<String>,
    pub external_environment: Option<String>,
    pub status: Status,
    pub started: Option<u64>,
    pub finished: Option<u64>,
}
