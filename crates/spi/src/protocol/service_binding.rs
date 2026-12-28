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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_key: Option<BusinessKey>,
    pub payload_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compensation: Option<Compensation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saga: Option<SagaRule>,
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
pub struct BusinessKey {
    pub input_pointer: String,
    pub payload_pointer: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Compensation {
    pub payload_schema: Value,
    pub copy_fields: Vec<String>,
    pub units_field: String,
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
    /// None means that the target retains keys for the entire operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_window_ms: Option<u64>,
}

/// Signed, provider-independent instructions. No endpoint or credential may
/// originate from a handler or be selected by a runtime retry.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SagaRule {
    pub version: u8,
    pub action: String,
    pub owner: String,
    pub failure: String,
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub hold: Option<String>,
    #[serde(default)]
    pub consumes: Option<String>,
    #[serde(default)]
    pub undo: Option<String>,
    #[serde(default)]
    pub undo_parts: Vec<u64>,
    #[serde(default)]
    pub reservation_ms: Option<u64>,
    #[serde(default)]
    pub total_pointer: Option<String>,
    #[serde(default)]
    pub accepts_residual: bool,
    /// Where the input of a later `refund` names the entry it pays back: the target's number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_pointer: Option<String>,
    /// Tells apart several operations with the same action, such as two ways to pay. It is part
    /// of the business identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leg: Option<String>,
    /// What a refused item of an independent batch means for the others.
    #[serde(default, skip_serializing_if = "OnRefused::stops")]
    pub on_refused: OnRefused,
    /// How often the same business may be attempted. Every further attempt needs its own
    /// approval, after the one before it ended without a trace at the target.
    #[serde(default = "once", skip_serializing_if = "is_once")]
    pub business_attempts: u32,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OnRefused {
    #[default]
    Stop,
    Continue,
}

impl OnRefused {
    fn stops(&self) -> bool {
        *self == Self::Stop
    }
}

fn once() -> u32 {
    1
}

fn is_once(attempts: &u32) -> bool {
    *attempts == 1
}
