//! Constants shared by the canonical Workflow task renderer.
/// Large-output reading mechanism named inside task contracts: the platform tool the
/// agent must page through, and the first-chunk size it receives inline.
pub const OUTPUT_READ_CALL_NAME: &str = "devdesk_workflow_outputs_read";
pub const OUTPUT_READ_PAGE_BYTES: usize = 32768;
/// Renderer identity recorded on frozen task contracts. It selects the exact
/// wording for reconstruction; admission still compares the complete task.
pub const AGENT_TASK_RENDERER: &str = "agent-task/v10";
