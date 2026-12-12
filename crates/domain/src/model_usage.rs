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
    pub reasoning_output_tokens: Option<u64>,
    pub total_tokens: u64,
}

impl TokenCounts {
    pub fn valid(&self) -> bool {
        self.cached_input_tokens
            .checked_add(self.cache_write_input_tokens)
            .is_some_and(|v| v <= self.input_tokens)
            && self
                .reasoning_output_tokens
                .is_none_or(|n| n <= self.output_tokens)
            && self.input_tokens.checked_add(self.output_tokens) == Some(self.total_tokens)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelUsage {
    pub last: TokenCounts,
    /// Omitted by delta-only providers. Never sum cumulative counters.
    pub total: Option<TokenCounts>,
}

/// An operator-supplied rate card in micro currency units per million tokens.
/// The version identifies the range selection and rounding contract permanently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPricing {
    pub revision: String,
    pub currency: String,
    pub rule: String,
    pub tiers: Vec<PriceTier>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PriceTier {
    pub through_input_tokens: Option<u64>,
    pub input: u64,
    pub cached_input: u64,
    pub cache_write_input: Option<u64>,
    pub output: u64,
}

impl ModelPricing {
    pub fn validate(&self) -> Result<()> {
        require(
            self.rule == "micros_per_million_half_up_v1"
                && self.currency.len() == 3
                && self.currency.bytes().all(|b| b.is_ascii_uppercase())
                && !self.revision.trim().is_empty()
                && self.revision.len() <= 128
                && !self.revision.chars().any(char::is_control)
                && (1..=32).contains(&self.tiers.len()),
            "计价版本、币种、舍入规则或分档数量无效",
        )?;
        let mut previous = 0;
        for (index, tier) in self.tiers.iter().enumerate() {
            let upper = tier.through_input_tokens.unwrap_or(u64::MAX);
            require(
                upper > previous
                    && (tier.through_input_tokens.is_none() == (index + 1 == self.tiers.len()))
                    && [
                        tier.input,
                        tier.cached_input,
                        tier.cache_write_input.unwrap_or_default(),
                        tier.output,
                    ]
                    .into_iter()
                    .all(|rate| rate <= 1_000_000_000_000),
                "费率超限或分档不连续，末档必须无上限",
            )?;
            previous = upper;
        }
        Ok(())
    }

    /// Select one tier from total call input. Round once, after summing all
    /// components. Never replace missing write rates or overflow by zero.
    pub fn cost_micros(&self, counts: &TokenCounts) -> Option<u64> {
        self.validate().ok()?;
        if !counts.valid() {
            return None;
        }
        let tier = self.tiers.iter().find(|t| {
            t.through_input_tokens
                .is_none_or(|n| counts.input_tokens <= n)
        })?;
        let plain =
            counts.input_tokens - counts.cached_input_tokens - counts.cache_write_input_tokens;
        let mut cost = plain as u128 * tier.input as u128
            + counts.cached_input_tokens as u128 * tier.cached_input as u128
            + counts.output_tokens as u128 * tier.output as u128;
        if counts.cache_write_input_tokens != 0 {
            cost += counts.cache_write_input_tokens as u128 * tier.cache_write_input? as u128;
        }
        ((cost + 500_000) / 1_000_000).try_into().ok()
    }
}

impl TokenCounts {
    /// Cumulative reports can arrive out of order. A jump signals a missed
    /// observation, never a delta to invent and price on an unrelated Turn.
    pub fn continues(&self, previous: Option<&Self>, delta: &Self) -> bool {
        macro_rules! matches_sum {
            ($field:ident) => {
                previous.map_or(0, |p| p.$field).checked_add(delta.$field) == Some(self.$field)
            };
        }
        self.valid()
            && delta.valid()
            && matches_sum!(total_tokens)
            && matches_sum!(input_tokens)
            && matches_sum!(output_tokens)
            && matches_sum!(cached_input_tokens)
            && matches_sum!(cache_write_input_tokens)
            && self.reasoning_output_tokens
                == delta.reasoning_output_tokens.and_then(|n| {
                    previous
                        .map_or(Some(0), |p| p.reasoning_output_tokens)?
                        .checked_add(n)
                })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pricing_is_per_call_tiered_checked_and_cache_inclusive() {
        let mut rate: ModelPricing = serde_json::from_value(serde_json::json!({
            "currency":"USD", "revision":"example-v1", "rule":"micros_per_million_half_up_v1",
            "tiers":[{"through_input_tokens":10,"input":1_000_000,"cached_input":250_000,"output":2_000_000},
                     {"input":3_000_000,"cached_input":500_000,"cache_write_input":4_000_000,"output":5_000_000}]
        })).unwrap();
        let mut counts = TokenCounts {
            input_tokens: 10,
            cached_input_tokens: 2,
            cache_write_input_tokens: 0,
            output_tokens: 2,
            reasoning_output_tokens: Some(1),
            total_tokens: 12,
        };
        assert_eq!(rate.cost_micros(&counts), Some(13));
        counts.cache_write_input_tokens = 1;
        assert_eq!(rate.cost_micros(&counts), None);
        counts.input_tokens += 1;
        counts.total_tokens += 1;
        assert_eq!(rate.cost_micros(&counts), Some(39));
        counts.cached_input_tokens = 11;
        assert_eq!(rate.cost_micros(&counts), None);
        counts.input_tokens = u64::MAX;
        assert_eq!(rate.cost_micros(&counts), None);
        counts.output_tokens = 0;
        counts.reasoning_output_tokens = Some(0);
        counts.total_tokens = u64::MAX;
        assert_eq!(rate.cost_micros(&counts), None);
        rate.tiers.reverse();
        assert!(rate.validate().is_err());
    }
}
