//! Data policies for the installed workflow scheduling primitive.
use crate::*;
use std::collections::BTreeSet;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowScheduling {
    #[serde(default)]
    pub agent: AgentSchedulingBudget,
    #[serde(deserialize_with = "workflow_integer")]
    pub max_concurrency: usize,
    #[serde(deserialize_with = "workflow_integer")]
    pub max_actions_per_tick: usize,
    #[serde(deserialize_with = "workflow_integer")]
    pub lease_seconds: u64,
    #[serde(default, deserialize_with = "workflow_integer")]
    pub max_retries: u64,
    #[serde(default)]
    pub retry_error_codes: BTreeSet<String>,
}
impl WorkflowScheduling {
    pub fn validate(&self) -> Result<()> {
        require(
            (1..=32).contains(&self.max_concurrency)
                && (1..=64).contains(&self.max_actions_per_tick)
                && (5..=3600).contains(&self.lease_seconds)
                && self.max_retries <= 8
                && (1..=64).contains(&self.agent.max_turns_per_wakeup)
                && (1..=256).contains(&self.agent.max_tool_calls_per_turn)
                && (1..=3600).contains(&self.agent.timeout_seconds),
            "Workflow 调度配置超出原语资源边界",
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrchestrationSelection {
    pub mode: String,
}
impl Default for OrchestrationSelection {
    fn default() -> Self {
        Self {
            mode: "agent-auto".into(),
        }
    }
}

impl OrchestrationSelection {
    pub fn validate(&self) -> Result<()> {
        require(
            ["manual", "rust", "agent-workflow", "agent-auto"].contains(&self.mode.as_str()),
            "未知调度模式。可选 manual、rust、agent-workflow、agent-auto；保存过旧名的数据集请停机运行 storage migrate",
        )?;
        Ok(())
    }
}

impl Default for WorkflowScheduling {
    fn default() -> Self {
        Self {
            max_concurrency: 8,
            max_actions_per_tick: 16,
            lease_seconds: 60,
            max_retries: 0,
            retry_error_codes: BTreeSet::new(),
            agent: AgentSchedulingBudget::default(),
        }
    }
}

/// Both Agent drivers share the same runtime controller after the initial plan is frozen.
pub fn agent_driver(mode: &serde_json::Value) -> bool {
    matches!(mode.as_str(), Some("agent-workflow" | "agent-auto"))
}
