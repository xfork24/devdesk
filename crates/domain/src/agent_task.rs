//! Technical payload bounds shared by the canonical Workflow task renderer.
pub const TASK_TEXT_LIMIT: usize = 32 * 1024;
pub const TASK_WORKFLOW_LIMIT: usize = 1024 * 1024;
pub const TASK_PAYLOAD_LIMIT: usize = 512 * 1024;
/// Large-output reading mechanism named inside task contracts: the platform tool the
/// agent must page through, and the first-chunk size it receives inline.
pub const OUTPUT_READ_CALL_NAME: &str = "devdesk_workflow_outputs_read";
pub const OUTPUT_READ_PAGE_BYTES: usize = 32768;
/// Renderer identity recorded on frozen task contracts. It selects the exact
/// wording for reconstruction; admission still compares the complete task.
pub const AGENT_TASK_RENDERER: &str = "agent-task/v7";
