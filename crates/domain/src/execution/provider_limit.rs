//! A model provider's refusal, as the Harness adapter observed it, and the wait the
//! Host holds for it. Pure values and time arithmetic; the caller supplies the clock.
use crate::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderLimitKind {
    /// A usage cap of the plan or account. It opens again at a known or unknown time.
    Quota,
    /// Too many requests or tokens in a short window.
    Throttled,
    /// The login or key is missing, expired or not allowed to use this model.
    Auth,
    /// The account has no balance or an expired plan.
    Balance,
    /// The platform's own request limit, not the provider's.
    Platform,
    /// The connection broke, or the provider failed on its own side.
    Unreachable,
}

/// Whether the refused input already produced anything outside the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderLimitEffect {
    /// Refused before any output or tool call.
    None,
    /// Output or tool calls came first; receipts must be reconciled before a retry.
    Unknown,
}

/// The account and model a refusal applies to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderScope {
    pub provider: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
}

impl ProviderScope {
    pub fn of(binding: &RuntimeBinding) -> Self {
        let connection = binding.model_connection.as_ref();
        let account = connection
            .map(|c| c.credential_account.clone())
            .filter(|account| !account.is_empty())
            .or_else(|| binding.credential_ref.clone())
            .unwrap_or_default();
        Self {
            provider: connection
                .map(|c| c.provider.clone())
                .filter(|provider| !provider.is_empty())
                .unwrap_or_else(|| binding.installation.key.provider.as_str().into()),
            account,
            model: binding.model.clone(),
        }
    }
    /// The accounts and models one limit covers. A usage cap belongs to the
    /// account; a throttle belongs to one model of it.
    fn key(&self, kind: ProviderLimitKind) -> String {
        match kind {
            ProviderLimitKind::Throttled => {
                format!("model|{}|{}|{}", self.provider, self.account, self.model)
            }
            ProviderLimitKind::Platform => "platform".into(),
            ProviderLimitKind::Unreachable => {
                format!("reach|{}|{}|{}", self.provider, self.account, self.model)
            }
            _ => format!("account|{}|{}", self.provider, self.account),
        }
    }
    /// Every limit that an accepted request on this scope proves open.
    pub fn keys(&self) -> [String; 4] {
        [
            self.key(ProviderLimitKind::Quota),
            self.key(ProviderLimitKind::Throttled),
            self.key(ProviderLimitKind::Platform),
            self.key(ProviderLimitKind::Unreachable),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderLimit {
    pub kind: ProviderLimitKind,
    pub scope: ProviderScope,
    pub effect: ProviderLimitEffect,
    /// The provider's own code, when it gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// When the provider says the limit opens again, in UTC milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
    /// How long the provider asks to wait, from the moment it refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
}

impl ProviderLimit {
    /// Time alone lifts this limit; a person does not have to act.
    pub fn waitable(&self) -> bool {
        matches!(
            self.kind,
            ProviderLimitKind::Quota
                | ProviderLimitKind::Throttled
                | ProviderLimitKind::Platform
                | ProviderLimitKind::Unreachable
        )
    }
    /// The Host may hold the refused work and resend it later as it is.
    pub fn holds_work(&self) -> bool {
        self.waitable() && self.effect == ProviderLimitEffect::None
    }
    pub fn key(&self) -> String {
        self.scope.key(self.kind)
    }
    pub fn error_code(&self) -> &'static str {
        match self.kind {
            ProviderLimitKind::Quota
            | ProviderLimitKind::Throttled
            | ProviderLimitKind::Platform => "rate_limited",
            ProviderLimitKind::Unreachable => "provider_unreachable",
            ProviderLimitKind::Auth => "authentication_required",
            ProviderLimitKind::Balance => "provider_balance",
        }
    }
    /// The typed error a boundary raises for this refusal.
    #[track_caller]
    pub fn error(self, message: impl Into<String>) -> Error {
        let error = err(self.error_code(), message);
        let mut error = match self.effect {
            ProviderLimitEffect::None => error.technical_not_applied(),
            ProviderLimitEffect::Unknown => error.technical_unknown(),
        };
        error.provider_limit = Some(Box::new(self));
        error
    }
}

/// A provider clock can run slightly ahead of the Host's.
const RESET_MARGIN_MS: u64 = 5_000;
/// A stated reset further away than any real usage window is a misread text.
const FURTHEST_RESET_MS: u64 = 35 * 86_400_000;
const QUOTA_BACKOFF_MS: u64 = 5 * 60_000;
const THROTTLE_BACKOFF_MS: u64 = 15_000;
const LONGEST_BACKOFF_MS: u64 = 30 * 60_000;

/// When to try again: the provider's reset time, else the delay it asked for, else a
/// growing delay. `seed` spreads waiters of one limit so they do not wake together.
pub fn provider_wake_at(limit: &ProviderLimit, attempts: u64, now: u64, seed: &str) -> u64 {
    let digest = configuration_hash(&(seed, attempts));
    let spread = u64::from_str_radix(&digest[..8], 16).unwrap_or(0);
    let jitter = |up_to: u64| spread % up_to.max(1);
    if let Some(at) = limit
        .resets_at
        .filter(|at| *at > now && *at - now <= FURTHEST_RESET_MS)
    {
        return at + RESET_MARGIN_MS + jitter(10_000);
    }
    if let Some(delay) = limit
        .retry_after_ms
        .filter(|delay| (1..=FURTHEST_RESET_MS).contains(delay))
    {
        return now + delay + jitter((delay / 10).clamp(1_000, 10_000));
    }
    let base = match limit.kind {
        ProviderLimitKind::Quota => QUOTA_BACKOFF_MS,
        _ => THROTTLE_BACKOFF_MS,
    };
    let delay = base
        .saturating_mul(1 << attempts.saturating_sub(1).min(16))
        .min(LONGEST_BACKOFF_MS);
    now + delay + jitter(delay / 5)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderWaitState {
    Waiting,
    /// Sent again; the outcome is not known yet.
    Resumed,
}

/// Held on the step or manager that was refused. It keeps its identity and spends no
/// retry; the record alone is enough to continue after a Host restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderWait {
    pub state: ProviderWaitState,
    pub limit: ProviderLimit,
    /// Start of the current wait.
    pub since: u64,
    pub wake_at: u64,
    /// Refusals in a row, without an accepted request in between.
    pub attempts: u64,
    /// How often this same execution was sent again after a wait.
    #[serde(default)]
    pub resumes: u64,
    /// The refused turn, whose input is sent again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<Id>,
    /// The files the stopped work left behind; the resent step goes on from them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_id: Option<Id>,
}

impl ProviderWait {
    pub fn begin(
        previous: Option<&Self>,
        limit: ProviderLimit,
        turn_id: Option<Id>,
        now: u64,
        seed: &str,
    ) -> Self {
        let attempts = previous.map_or(0, |wait| wait.attempts) + 1;
        Self {
            state: ProviderWaitState::Waiting,
            wake_at: provider_wake_at(&limit, attempts, now, seed),
            limit,
            since: now,
            attempts,
            resumes: previous.map_or(0, |wait| wait.resumes),
            turn_id: turn_id.or_else(|| previous.and_then(|wait| wait.turn_id.clone())),
            checkpoint_id: previous.and_then(|wait| wait.checkpoint_id.clone()),
        }
    }
    pub fn waiting(&self) -> bool {
        self.state == ProviderWaitState::Waiting
    }
    pub fn due(&self, now: u64) -> bool {
        self.waiting() && self.wake_at <= now
    }
    pub fn resumed(&self) -> Self {
        Self {
            state: ProviderWaitState::Resumed,
            resumes: self.resumes + 1,
            ..self.clone()
        }
    }
    /// What an operator reads while the wait lasts.
    pub fn reason(&self) -> String {
        let what = match self.limit.kind {
            ProviderLimitKind::Quota => "模型服务额度已用完",
            ProviderLimitKind::Platform => "平台请求过于频繁",
            ProviderLimitKind::Unreachable => "模型服务连接中断",
            _ => "模型服务限流",
        };
        let source = [&self.limit.scope.provider, &self.limit.scope.model]
            .into_iter()
            .filter(|part| !part.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" / ");
        let source = if source.is_empty() {
            source
        } else {
            format!("（{source}）")
        };
        format!("{what}{source}，平台会在恢复后自动重试，不消耗重试额度")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(kind: ProviderLimitKind) -> ProviderLimit {
        ProviderLimit {
            kind,
            scope: ProviderScope {
                provider: "provider".into(),
                account: "account".into(),
                model: "model".into(),
            },
            effect: ProviderLimitEffect::None,
            code: None,
            resets_at: None,
            retry_after_ms: None,
        }
    }

    #[test]
    fn the_stated_reset_wins_over_the_requested_delay_and_the_backoff() {
        let now = 1_000_000;
        let mut quota = limit(ProviderLimitKind::Quota);
        quota.retry_after_ms = Some(60_000);
        quota.resets_at = Some(now + 5 * 3_600_000);
        let at = provider_wake_at(&quota, 1, now, "a");
        assert!((now + 5 * 3_600_000..now + 5 * 3_600_000 + 20_000).contains(&at));
        // A reset that already passed says nothing about when to try again.
        quota.resets_at = Some(now - 1);
        let at = provider_wake_at(&quota, 1, now, "a");
        assert!((now + 60_000..now + 80_000).contains(&at));
        // Nor does one that no real window reaches.
        quota.resets_at = Some(now + 400 * 86_400_000);
        assert!(provider_wake_at(&quota, 1, now, "a") < now + 80_000);
    }

    #[test]
    fn an_unstated_reset_backs_off_with_a_ceiling_and_spreads_the_waiters() {
        let now = 1_000_000;
        for (kind, first) in [
            (ProviderLimitKind::Quota, QUOTA_BACKOFF_MS),
            (ProviderLimitKind::Throttled, THROTTLE_BACKOFF_MS),
        ] {
            let limit = limit(kind);
            let mut previous = 0;
            for attempts in 1..40 {
                let delay = provider_wake_at(&limit, attempts, now, "a") - now;
                assert!(delay >= first && delay <= LONGEST_BACKOFF_MS * 6 / 5);
                assert!(delay >= previous || delay >= LONGEST_BACKOFF_MS);
                previous = delay;
            }
        }
        let quota = limit(ProviderLimitKind::Quota);
        assert_ne!(
            provider_wake_at(&quota, 1, now, "a"),
            provider_wake_at(&quota, 1, now, "b")
        );
    }

    #[test]
    fn a_usage_cap_covers_the_account_and_a_throttle_one_model() {
        let quota = limit(ProviderLimitKind::Quota);
        let throttled = limit(ProviderLimitKind::Throttled);
        let mut other = quota.clone();
        other.scope.model = "other".into();
        assert_eq!(quota.key(), other.key());
        let mut other = throttled.clone();
        other.scope.model = "other".into();
        assert_ne!(throttled.key(), other.key());
        assert!(quota.scope.keys().contains(&quota.key()));
        assert!(quota.scope.keys().contains(&throttled.key()));
    }

    #[test]
    fn only_an_effect_free_limit_that_time_lifts_holds_the_work() {
        for (kind, waits, code) in [
            (ProviderLimitKind::Quota, true, "rate_limited"),
            (ProviderLimitKind::Throttled, true, "rate_limited"),
            (ProviderLimitKind::Platform, true, "rate_limited"),
            (ProviderLimitKind::Auth, false, "authentication_required"),
            (ProviderLimitKind::Balance, false, "provider_balance"),
        ] {
            let mut value = limit(kind);
            assert_eq!(value.holds_work(), waits);
            let error = value.clone().error("refused");
            assert_eq!(error.code, code);
            assert_eq!(
                error.execution_failure.unwrap().effect,
                ExecutionFailureEffect::NotApplied
            );
            let restored: Error =
                serde_json::from_value(serde_json::to_value(&error).unwrap()).unwrap();
            assert_eq!(restored.provider_limit.as_deref(), Some(&value));
            value.effect = ProviderLimitEffect::Unknown;
            assert!(!value.holds_work());
            assert_eq!(
                value.error("refused").execution_failure.unwrap().effect,
                ExecutionFailureEffect::Unknown
            );
        }
        // Errors written before this field existed stay readable.
        let old: Error =
            serde_json::from_str(r#"{"code":"rate_limited","message":"429"}"#).unwrap();
        assert!(old.provider_limit.is_none());
    }
}
