//! Portable domain-service decisions. No lease, workspace, storage or wall clock.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvocationStep {
    pub request_id: String,
    pub ordinal: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceOperation {
    File,
    Material,
    Business,
    Transaction,
    Workflow,
    Interaction,
    Continue,
    Wait,
    Complete,
    Fail,
    Call,
    Observe,
    Forward,
    Adopt,
    CancelCall,
    Answer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceWait {
    Interaction,
    Timer { delay_ms: u64, person: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceStepPlan {
    pub identity: InvocationStep,
    pub operation: ServiceOperation,
    pub command_id: String,
    pub wait: Option<ServiceWait>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceFileReceipt {
    pub identity: InvocationStep,
    pub reference: Value,
}
