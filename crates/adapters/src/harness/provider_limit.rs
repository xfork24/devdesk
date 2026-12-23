//! Reads a model provider's refusal into one typed value for every Harness. Providers
//! put the same facts in different places (HTTP status, vendor codes, prose), so this
//! module is the only one that interprets their wording.
use super::*;
use chrono::{DateTime, FixedOffset, NaiveDateTime, NaiveTime, TimeZone, Utc};
use devdesk_core::extension_runtime::now;

/// What one turn showed about the provider before it ended.
#[derive(Default)]
pub(super) struct ProviderWatch {
    pub scope: ProviderScope,
    /// Output or tool calls reached us, so a later refusal does not undo them.
    touched: bool,
    /// The last error and usage windows the provider reported outside the terminal.
    pub error: Value,
    pub windows: Value,
}

impl ProviderWatch {
    pub(super) fn begin(binding: Option<&RuntimeBinding>) -> Self {
        Self {
            scope: binding.map(ProviderScope::of).unwrap_or_default(),
            ..Default::default()
        }
    }
    pub(super) fn observe(&mut self, observed: &[Obs]) {
        self.touched |= observed.iter().any(|observation| match observation {
            Obs::ToolCall { .. } | Obs::Interaction { .. } => true,
            Obs::Message { kind, .. } => !matches!(
                kind,
                ConversationEventKind::Status | ConversationEventKind::User
            ),
            _ => false,
        });
    }
    pub(super) fn effect(&self) -> ProviderLimitEffect {
        if self.touched {
            ProviderLimitEffect::Unknown
        } else {
            ProviderLimitEffect::None
        }
    }
    /// The refusal in `text` and the provider's structured `details`, if it is one.
    pub(super) fn limit(
        &self,
        details: &Value,
        text: &str,
        effect: ProviderLimitEffect,
    ) -> Option<ProviderLimit> {
        read(details, text, self.scope.clone(), effect, now())
    }
}

/// The typed status event that precedes a failed terminal. `message` already is redacted.
pub(super) fn refusal(turn: &str, error: &Error) -> Result<Obs> {
    Ok(Obs::Message {
        turn: turn.into(),
        key: format!("{turn}:provider-limit"),
        content: serde_json::to_string(error).map_err(storage)?,
        kind: ConversationEventKind::Status,
        mode: MessageMode::Full,
        item: "provider-limit".into(),
    })
}

/// One sentence naming the dependency, what happened and what to do about it.
pub(super) fn explain(limit: &ProviderLimit, detail: &str) -> String {
    let source = [&limit.scope.provider, &limit.scope.model]
        .into_iter()
        .filter(|part| !part.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(" / ");
    let source = if source.is_empty() {
        "模型服务".to_owned()
    } else {
        format!("模型服务 {source} ")
    };
    let detail = if detail.is_empty() {
        String::new()
    } else {
        format!("（{detail}）")
    };
    match limit.kind {
        ProviderLimitKind::Quota => format!("{source}额度已用完{detail}，额度恢复后可继续"),
        ProviderLimitKind::Throttled => format!("{source}限流{detail}，稍后可继续"),
        ProviderLimitKind::Platform => format!("平台请求过于频繁{detail}，稍后可继续"),
        ProviderLimitKind::Unreachable => format!("{source}连接中断{detail}，恢复后可继续"),
        ProviderLimitKind::Auth => {
            format!("{source}拒绝了登录凭据{detail}，请重新登录或更新密钥，然后重试此步骤")
        }
        ProviderLimitKind::Balance => {
            format!("{source}账户余额不足或套餐已到期{detail}，请充值或续费，然后重试此步骤")
        }
    }
}

fn read(
    details: &Value,
    text: &str,
    scope: ProviderScope,
    effect: ProviderLimitEffect,
    now: u64,
) -> Option<ProviderLimit> {
    let body = text
        .find('{')
        .zip(text.rfind('}'))
        .and_then(|(from, to)| serde_json::from_str::<Value>(text.get(from..=to)?).ok())
        .unwrap_or_default();
    let code = [
        &body["code"],
        &body["error"]["code"],
        &details["code"],
        &details["data"]["code"],
    ]
    .into_iter()
    .find_map(|code| match code {
        Value::String(code) if !code.is_empty() => Some(code.clone()),
        Value::Number(code) => Some(code.to_string()),
        _ => None,
    });
    let resets_at = [details, &body]
        .into_iter()
        .find_map(|value| structured_reset(value, now, 0))
        .or_else(|| stated_reset(text, code.as_deref(), now));
    let mut kind = kind(details, text, code.as_deref())?;
    if kind == ProviderLimitKind::Balance && resets_at.is_some() {
        kind = ProviderLimitKind::Quota;
    }
    Some(ProviderLimit {
        kind,
        scope,
        effect,
        code,
        resets_at,
        retry_after_ms: [details, &body]
            .into_iter()
            .find_map(|value| structured_delay(value, 0))
            .or_else(|| stated_delay(text)),
    })
}

fn kind(details: &Value, text: &str, code: Option<&str>) -> Option<ProviderLimitKind> {
    use ProviderLimitKind::*;
    // Zhipu's documented codes; their messages alone do not separate these cases.
    match code {
        Some("1304" | "1308" | "1310") => return Some(Quota),
        Some("1302" | "1303" | "1305") => return Some(Throttled),
        Some("1113" | "1309" | "1311") => return Some(Balance),
        Some("1110" | "1111" | "1112") => return Some(Auth),
        _ => {}
    }
    let mut lower = text.to_lowercase();
    for key in ["codexErrorInfo", "errorName", "kind", "codes", "type"] {
        for value in [&details[key], &details["data"][key]] {
            if !value.is_null() {
                lower.push(' ');
                lower.push_str(&value.to_string().to_lowercase());
            }
        }
    }
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let status = status(details, &lower);
    if has(&["devdesk"]) && status == Some(429) {
        return Some(Platform);
    }
    if status == Some(402)
        || has(&[
            "insufficient_quota",
            "insufficient balance",
            "insufficient_balance",
            "insufficient credit",
            "credit balance",
            "payment required",
            "billing details",
            "余额不足",
            "欠费",
        ])
    {
        return Some(Balance);
    }
    if has(&[
        "usage_limit",
        "usage limit",
        "usagelimit",
        "quota",
        "使用上限",
        "额度已用",
    ]) {
        return Some(Quota);
    }
    if status == Some(429)
        || has(&[
            "rate_limit",
            "rate-limit",
            "rate limit",
            "too many requests",
            "限流",
            "请求过于频繁",
        ])
    {
        return Some(Throttled);
    }
    if matches!(status, Some(401 | 403))
        || has(&[
            "unauthorized",
            "invalid api key",
            "invalid_api_key",
            "incorrect api key",
            "authentication_error",
            "authentication failed",
            "token expired",
            "token_expired",
            "not logged in",
            "login required",
            "please log in",
            "身份验证失败",
        ])
    {
        return Some(Auth);
    }
    (matches!(status, Some(500 | 502 | 503 | 504 | 529)) || outage(&lower) || has(OUTAGES))
        .then_some(Unreachable)
}

/// What Harnesses and HTTP clients say when a connection broke or the provider failed on
/// its own side. A refusal of the request itself never reads like this.
const OUTAGES: &[&str] = &[
    "connection reset",
    "connection refused",
    "connection closed",
    "connection error",
    "connection aborted",
    "connection timed out",
    "econnreset",
    "econnrefused",
    "econnaborted",
    "etimedout",
    "enetunreach",
    "ehostunreach",
    "eai_again",
    "socket hang up",
    "fetch failed",
    "network error",
    "request timed out",
    "stream disconnected",
    "stream closed before",
    "error sending request",
    "service unavailable",
    "bad gateway",
    "gateway timeout",
    "internal server error",
    "overloaded",
    // Codex error kinds.
    "httpconnectionfailed",
    "responsestreamconnectionfailed",
    "responsestreamdisconnected",
    "internalservererror",
];

/// A server failure stated as a status: `503: ...`, `HTTP 503`, `status 503`. A bare number
/// in prose is not one.
fn outage(lower: &str) -> bool {
    ["500", "502", "503", "504", "529"].iter().any(|status| {
        lower
            .strip_prefix(status)
            .is_some_and(|rest| rest.starts_with([':', ' ']))
            || ["http ", "status ", "status code ", "status: "]
                .iter()
                .any(|before| lower.contains(&format!("{before}{status}")))
    })
}

/// The HTTP status a provider reports, as a field or as `429:`, `HTTP 429`, `status 429`.
fn status(details: &Value, lower: &str) -> Option<u64> {
    let data = &details["data"];
    for value in [details, data] {
        for key in [
            "status",
            "response_status",
            "statusCode",
            "status_code",
            "httpStatusCode",
        ] {
            if let Some(status) = value[key].as_u64() {
                return Some(status);
            }
        }
    }
    let bytes = lower.as_bytes();
    [429_u64, 402, 401, 403].into_iter().find(|status| {
        let digits = status.to_string();
        lower.match_indices(&digits).any(|(at, _)| {
            let digit = |index: Option<usize>| {
                index
                    .and_then(|index| bytes.get(index))
                    .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
            };
            !digit(at.checked_sub(1)) && !digit(Some(at + digits.len()))
        })
    })
}

fn epoch_ms(value: f64) -> Option<u64> {
    // Seconds until the year 2286, milliseconds since 2001.
    match value {
        v if v >= 1e12 => Some(v as u64),
        v if v >= 1e9 => Some((v * 1000.0) as u64),
        _ => None,
    }
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|number| number.is_finite() && *number >= 0.0)
}

/// Error objects nest their hints; anything deeper is not one.
const DETAIL_DEPTH: usize = 4;

fn nested<'a, T>(
    value: &'a Value,
    depth: usize,
    find: &mut dyn FnMut(&'a serde_json::Map<String, Value>) -> Option<T>,
) -> Option<T> {
    let object = match value {
        Value::Object(object) => object,
        Value::Array(items) if depth < DETAIL_DEPTH => {
            return items.iter().find_map(|item| nested(item, depth + 1, find));
        }
        _ => return None,
    };
    if let Some(found) = find(object) {
        return Some(found);
    }
    if depth >= DETAIL_DEPTH {
        return None;
    }
    object
        .values()
        .find_map(|item| nested(item, depth + 1, find))
}

fn structured_reset(value: &Value, now: u64, depth: usize) -> Option<u64> {
    nested(value, depth, &mut |object| {
        for (key, value) in object {
            match key.to_ascii_lowercase().replace(['_', '-'], "").as_str() {
                "resetsat" | "resetat" | "resettime" => {
                    let at = number(value).and_then(epoch_ms).or_else(|| {
                        let text = value.as_str()?;
                        dated(text, utc(), now)
                    });
                    if at.is_some() {
                        return at;
                    }
                }
                "resetsinseconds" | "resetinseconds" | "resetafterseconds" => {
                    if let Some(seconds) = number(value) {
                        return Some(now + (seconds * 1000.0) as u64);
                    }
                }
                _ => {}
            }
        }
        None
    })
}

fn structured_delay(value: &Value, depth: usize) -> Option<u64> {
    nested(value, depth, &mut |object| {
        object.iter().find_map(|(key, value)| {
            match key.to_ascii_lowercase().replace(['_', '-'], "").as_str() {
                "retryafterms" => number(value).map(|ms| ms as u64),
                "retryafter" | "retryafterseconds" => {
                    number(value).map(|seconds| (seconds * 1000.0) as u64)
                }
                _ => None,
            }
        })
    })
}

fn utc() -> FixedOffset {
    FixedOffset::east_opt(0).expect("UTC offset")
}
fn beijing() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).expect("UTC+8 offset")
}

/// Zhipu states Beijing time without saying so, whatever the caller's zone. Every other
/// time without an offset is read as UTC, which is what containers run in.
fn stated_reset(text: &str, code: Option<&str>, now: u64) -> Option<u64> {
    let assumed = if code.is_some_and(|code| code.len() == 4 && code.starts_with("13"))
        || text.contains("重置")
    {
        beijing()
    } else {
        utc()
    };
    dated(text, assumed, now).or_else(|| clocked(text, assumed, now))
}

/// The offset written after a time, when there is one.
fn offset(rest: &str) -> Option<FixedOffset> {
    let rest = rest.trim_start_matches([' ', '(', '（', '[']);
    let lower = rest.to_ascii_lowercase();
    if rest.starts_with("北京时间") || lower.starts_with("asia/shanghai") {
        return Some(beijing());
    }
    let (named, rest) = match ["utc", "gmt", "z"]
        .into_iter()
        .find(|name| lower.starts_with(name))
    {
        Some(name) => (true, &rest[name.len()..]),
        None => (false, rest),
    };
    let sign = match rest.chars().next() {
        Some('+') => 1,
        Some('-') => -1,
        _ => return named.then(utc),
    };
    let digits = rest[1..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ':')
        .collect::<String>();
    let (hours, minutes) = match digits.split_once(':') {
        Some((hours, minutes)) => (hours.parse::<i32>().ok()?, minutes.parse::<i32>().ok()?),
        None if digits.len() == 4 => (digits[..2].parse().ok()?, digits[2..].parse().ok()?),
        None => (digits.parse().ok()?, 0),
    };
    FixedOffset::east_opt(sign * (hours * 3600 + minutes * 60))
}

fn dated(text: &str, assumed: FixedOffset, now: u64) -> Option<u64> {
    text.char_indices()
        .filter(|(at, c)| {
            c.is_ascii_digit() && !text[..*at].ends_with(|before: char| before.is_ascii_digit())
        })
        .filter_map(|(at, _)| {
            let candidate = &text[at..];
            let (local, rest) = [
                "%Y-%m-%d %H:%M:%S",
                "%Y-%m-%dT%H:%M:%S%.f",
                "%Y/%m/%d %H:%M:%S",
                "%Y-%m-%d %H:%M",
            ]
            .into_iter()
            .find_map(|format| NaiveDateTime::parse_and_remainder(candidate, format).ok())?;
            millis(local, offset(rest).unwrap_or(assumed))
        })
        // A log line may start with the time it was written.
        .find(|at| *at > now)
}

/// `reset at 00:15`, `try again at 7:35 PM`: the next time that clock shows.
fn clocked(text: &str, assumed: FixedOffset, now: u64) -> Option<u64> {
    let lower = text.to_ascii_lowercase();
    ["resets at ", "reset at ", "try again at ", "available at "]
        .into_iter()
        .find_map(|lead| {
            let rest = &text[lower.find(lead)? + lead.len()..];
            let (time, rest) = ["%I:%M %p", "%I:%M%p", "%H:%M:%S", "%H:%M"]
                .into_iter()
                .find_map(|format| NaiveTime::parse_and_remainder(rest, format).ok())?;
            let zone = offset(rest).unwrap_or(assumed);
            let today = DateTime::<Utc>::from_timestamp_millis(now as i64)?
                .with_timezone(&zone)
                .date_naive();
            [today, today.succ_opt()?]
                .into_iter()
                .filter_map(|day| millis(day.and_time(time), zone))
                .find(|at| *at > now)
        })
}

fn millis(local: NaiveDateTime, zone: FixedOffset) -> Option<u64> {
    u64::try_from(
        zone.from_local_datetime(&local)
            .single()?
            .timestamp_millis(),
    )
    .ok()
}

fn stated_delay(text: &str) -> Option<u64> {
    let lower = text.to_ascii_lowercase();
    if let Some(delay) = [
        "try again in ",
        "retry in ",
        "retry after ",
        "retry-after: ",
        "retry-after:",
        "resets in ",
        "reset in ",
        "reset after ",
    ]
    .into_iter()
    .find_map(|lead| duration(&lower[lower.find(lead)? + lead.len()..]))
    {
        return Some(delay);
    }
    // "请在 30 秒后重试"
    let end = lower.find("后重试").or_else(|| lower.find("后再试"))?;
    let start = lower[..end]
        .char_indices()
        .rev()
        .take_while(|(_, c)| {
            c.is_ascii_digit() || matches!(c, ' ' | '.' | '秒' | '分' | '钟' | '小' | '时' | '天')
        })
        .last()?
        .0;
    duration(&lower[start..end])
}

/// `1h2m3.5s`, `20s`, `5 minutes`, `30` (seconds), `2 小时`.
fn duration(text: &str) -> Option<u64> {
    let mut rest = text.trim_start();
    let mut total = 0.0;
    let mut read = false;
    while rest.starts_with(|c: char| c.is_ascii_digit()) {
        let digits = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(rest.len());
        let amount: f64 = rest[..digits].trim_end_matches('.').parse().ok()?;
        rest = rest[digits..].trim_start();
        let unit = [
            ("milliseconds", 1.0),
            ("ms", 1.0),
            ("days", 86_400_000.0),
            ("day", 86_400_000.0),
            ("d", 86_400_000.0),
            ("天", 86_400_000.0),
            ("hours", 3_600_000.0),
            ("hour", 3_600_000.0),
            ("hr", 3_600_000.0),
            ("h", 3_600_000.0),
            ("小时", 3_600_000.0),
            ("minutes", 60_000.0),
            ("minute", 60_000.0),
            ("min", 60_000.0),
            ("m", 60_000.0),
            ("分钟", 60_000.0),
            ("分", 60_000.0),
            ("seconds", 1000.0),
            ("second", 1000.0),
            ("sec", 1000.0),
            ("s", 1000.0),
            ("秒", 1000.0),
        ]
        .into_iter()
        .find(|(name, _)| rest.starts_with(name));
        if unit.is_none() && read {
            break;
        }
        let (name, scale) = unit.unwrap_or(("", 1000.0));
        total += amount * scale;
        read = true;
        rest = rest[name.len()..].trim_start();
        if name.is_empty() {
            break;
        }
    }
    (read && total > 0.0).then_some(total as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-21T09:16:51Z, 17:16:51 in Beijing.
    const NOW: u64 = 1_797_844_611_000;

    fn limit(details: Value, text: &str) -> Option<ProviderLimit> {
        read(
            &details,
            text,
            ProviderScope::default(),
            ProviderLimitEffect::None,
            NOW,
        )
    }

    #[test]
    fn a_vendor_reset_without_an_offset_is_beijing_time() {
        let text = r#"429: {"code":"1308","message":"已达到 5 小时的使用上限。您的限额将在 2026-12-21 19:35:26 重置。"}"#;
        let found = limit(Value::Null, text).unwrap();
        assert_eq!(found.kind, ProviderLimitKind::Quota);
        assert_eq!(found.code.as_deref(), Some("1308"));
        assert_eq!(
            found.resets_at,
            Some(NOW + (2 * 3600 + 18 * 60 + 35) * 1000)
        );
        // The window can end after midnight, in either zone.
        let text = text.replace("2026-12-21 19:35:26", "2026-12-22 01:16:51");
        assert_eq!(
            limit(Value::Null, &text).unwrap().resets_at,
            Some(NOW + 8 * 3_600_000)
        );
        // A reset that has already passed is no information.
        let text = text.replace("2026-12-22 01:16:51", "2026-12-21 16:00:00");
        let found = limit(Value::Null, &text).unwrap();
        assert_eq!(
            (found.kind, found.resets_at),
            (ProviderLimitKind::Quota, None)
        );
    }

    #[test]
    fn an_explicit_offset_or_epoch_wins_over_the_assumed_zone() {
        let hour = Some(NOW + 3_600_000);
        for (details, text) in [
            (
                Value::Null,
                "429 usage limit, resets at 2026-12-21T10:16:51Z",
            ),
            (
                Value::Null,
                "429 usage limit, resets at 2026-12-21 18:16:51 +08:00",
            ),
            (
                Value::Null,
                "429 使用上限，将在 2026-12-21 10:16:51 (UTC) 重置",
            ),
            (
                Value::Null,
                "429 usage limit, resets at 2026-12-21 05:16:51 UTC-5",
            ),
            (
                json!({"data":{"resetsAt":(NOW + 3_600_000) / 1000}}),
                "429 quota",
            ),
            (json!({"resets_at":NOW + 3_600_000}), "429 quota"),
            (json!({"error":{"resets_in_seconds":3600}}), "429 quota"),
        ] {
            assert_eq!(limit(details, text).unwrap().resets_at, hour, "{text}");
        }
        // A bare clock is its next occurrence, tomorrow if today's has passed.
        let at = |text: &str| limit(Value::Null, text).unwrap().resets_at;
        assert_eq!(
            at("usage limit reached, try again at 9:46 AM"),
            Some(NOW - 51_000 + 30 * 60_000)
        );
        assert_eq!(
            at("usage limit reached, resets at 00:16 UTC"),
            Some(NOW - 51_000 + 15 * 3_600_000)
        );
    }

    #[test]
    fn a_requested_delay_is_read_from_a_field_a_header_or_prose() {
        for (details, text, expected) in [
            (json!({"retry_after":30}), "429", 30_000),
            (
                json!({"data":{"headers":{"retry-after":"12"}}}),
                "429",
                12_000,
            ),
            (json!({"retryAfterMs":1500}), "429", 1_500),
            (Value::Null, "HTTP 429, Retry-After: 45", 45_000),
            (
                Value::Null,
                "Rate limit reached. Please try again in 1h2m3s.",
                3_723_000,
            ),
            (Value::Null, "rate limit, try again in 5 minutes", 300_000),
            (Value::Null, "429 请求过于频繁，请 30 秒后重试", 30_000),
        ] {
            let found = limit(details, text).unwrap();
            assert_eq!(found.kind, ProviderLimitKind::Throttled, "{text}");
            assert_eq!(found.retry_after_ms, Some(expected), "{text}");
            assert_eq!(found.resets_at, None, "{text}");
        }
    }

    #[test]
    fn an_outage_is_waited_out_and_a_refused_request_is_not() {
        for (details, text) in [
            (Value::Null, "read ECONNRESET"),
            (Value::Null, "connection reset"),
            (Value::Null, "500: upstream overloaded"),
            (Value::Null, "unexpected HTTP 503"),
            (json!({"statusCode":502}), "upstream"),
            (
                json!({"codexErrorInfo":{"responseStreamDisconnected":{"httpStatusCode":null}}}),
                "stopped",
            ),
        ] {
            let found = limit(details, text).unwrap();
            assert_eq!(found.kind, ProviderLimitKind::Unreachable, "{text}");
            assert!(found.waitable());
        }
    }

    #[test]
    fn refusals_only_a_person_can_lift_are_not_limits_that_expire() {
        for (details, text, kind) in [
            (Value::Null, "401 Unauthorized", ProviderLimitKind::Auth),
            (json!({"status":403}), "forbidden", ProviderLimitKind::Auth),
            (
                Value::Null,
                r#"401: {"code":"1002","message":"Authorization Token非法"}"#,
                ProviderLimitKind::Auth,
            ),
            (
                Value::Null,
                r#"429: {"code":"1113","message":"您的账户已欠费，请充值后重试。"}"#,
                ProviderLimitKind::Balance,
            ),
            (
                json!({"data":{"code":"insufficient_quota"}}),
                "429 You exceeded your current quota, please check your plan and billing details.",
                ProviderLimitKind::Balance,
            ),
            (
                Value::Null,
                "devdesk control plane: 429 too many requests",
                ProviderLimitKind::Platform,
            ),
        ] {
            assert_eq!(limit(details, text).unwrap().kind, kind, "{text}");
        }
        for text in [
            "invalid tool schema",
            "maximum is 500 items",
            "400: messages 503 is empty",
            "request 14290 failed",
            "",
        ] {
            assert_eq!(limit(Value::Null, text), None, "{text}");
        }
    }
}
