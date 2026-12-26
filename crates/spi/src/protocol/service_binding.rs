//! Signed service declarations contain logical names, never dispatch credentials.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EffectMode {
    Compensatable,
    Irreversible,
    Atomic,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TransactionDeclaration {
    pub target: String,
    pub currency: String,
    pub mode: EffectMode,
    pub key_namespace: String,
    pub payload_schema: Value,
    pub max_attempts: u8,
    #[serde(default)]
    pub result_required: bool,
    #[serde(default)]
    pub batch: Batch,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Batch {
    #[default]
    Single,
    Independent,
    Atomic,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TransactionItem {
    pub key: String,
    pub payload: Value,
    pub units: u64,
    pub expires_at: u64,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetCapabilities {
    pub target: String,
    pub currency: String,
    pub key_namespace: String,
    pub idempotent: bool,
    pub lookup: bool,
    pub close_attempt: bool,
    pub compensate: bool,
    pub atomic: bool,
    pub result_lookup: bool,
    pub max_units: u64,
}
