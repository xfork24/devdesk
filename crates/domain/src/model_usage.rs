//! Provider counters. Cached reads/writes are subsets of input, reasoning is part of output.
use crate::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenCounts {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    #[serde(default)]
    pub cache_write_input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_output_tokens: u64,
    pub total_tokens: u64,
}

impl TokenCounts {
    pub fn valid(&self) -> bool {
        self.cached_input_tokens
            .checked_add(self.cache_write_input_tokens)
            .is_some_and(|v| v <= self.input_tokens)
            && self.reasoning_output_tokens <= self.output_tokens
            && self.input_tokens.checked_add(self.output_tokens) == Some(self.total_tokens)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelUsage {
    pub last: TokenCounts,
    /// Omitted by delta-only providers. Never sum cumulative counters.
    pub total: Option<TokenCounts>,
}
