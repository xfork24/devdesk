//! The cause of a failed turn from the harness's own log. ACP carries only a generic error,
//! so the status, code and message of the provider are read where the harness wrote them.
use super::*;

/// What the harness recorded about the provider's refusal.
#[derive(Default)]
pub(super) struct Logged {
    pub detail: String,
    /// The provider's own code, which tells a used-up plan from a short throttle.
    pub code: Option<String>,
}

impl Logged {
    pub(super) fn read(worker_log: &Path) -> Self {
        let Some(session) = worker_log.parent().and_then(Path::parent) else {
            return Self::default();
        };
        zcode(session)
            .or_else(|| {
                mcode(session).map(|detail| Self {
                    detail,
                    ..Default::default()
                })
            })
            .unwrap_or_default()
    }
}

fn newest(dir: &Path, prefix: &str, suffix: &str) -> Option<String> {
    let latest = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(prefix) && name.ends_with(suffix))
        })
        .max()?;
    fs::read_to_string(latest).ok()
}

/// The failure of the last turn ZCode ran. One process serves one DevDesk turn and the log
/// keeps those before it, so nothing is read beyond the start of the last turn or process.
fn zcode(session: &Path) -> Option<Logged> {
    const BOUNDS: [&str; 4] = [
        "turn.failed",
        "turn.completed",
        "turn.started",
        "zcode_protocol.startup.started",
    ];
    let content = newest(
        &session.join("state/zcode/.zcode/cli/log"),
        "zcode-",
        ".jsonl",
    )?;
    let last = content
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|line| {
            line["event"]
                .as_str()
                .is_some_and(|event| BOUNDS.contains(&event))
        })
        .filter(|line| line["event"] == BOUNDS[0])?;
    let cause = &last["error"]["cause"];
    let context = &cause["context"];
    let code = context["providerCode"]
        .as_str()
        .filter(|code| !code.is_empty())
        .map(str::to_owned);
    let parts: Vec<_> = [
        context["modelId"].as_str().map(str::to_owned),
        context["statusCode"]
            .as_u64()
            .map(|status| format!("HTTP {status}")),
        code.clone()
            .or_else(|| cause["code"].as_str().map(str::to_owned)),
        cause["message"]
            .as_str()
            .map(str::trim)
            .filter(|said| !said.contains("sk-") && !said.to_ascii_lowercase().contains("bearer "))
            .map(|said| said.chars().take(180).collect()),
    ]
    .into_iter()
    .flatten()
    .filter(|part| !part.is_empty())
    .collect();
    Some(Logged {
        detail: parts.join(" · "),
        code,
    })
}

fn mcode(session: &Path) -> Option<String> {
    let content = newest(
        &session.join("state/mcode/v2/observability/logs"),
        "runtime-",
        ".log",
    )?;
    for line in content.lines().rev() {
        let Some((_, rest)) = line.split_once("llm_request_failed ") else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(rest.trim()) else {
            continue;
        };
        let mut parts = Vec::new();
        if let Some(model) = value["model"].as_str().filter(|s| !s.trim().is_empty()) {
            parts.push(model.to_owned());
        }
        if let Some(status) = value["response_status"]
            .as_u64()
            .or_else(|| value["status"].as_u64())
        {
            parts.push(format!("HTTP {status}"));
        }
        if let Some(kind) = value["error"]["kind"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
        {
            parts.push(format!("kind={kind}"));
        }
        if let Some(codes) = value["error"]["codes"].as_array() {
            for item in codes.iter().filter_map(Value::as_str).take(4) {
                if !item.trim().is_empty() && !parts.iter().any(|p| p == item) {
                    parts.push(item.to_owned());
                }
            }
        }
        if !parts.is_empty() {
            return Some(parts.join(" · "));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const STARTED: &str = r#"{"event":"zcode_protocol.startup.started"}"#;
    const BEGUN: &str = r#"{"event":"turn.started"}"#;
    // As ZCode wrote it when the plan's five hours were used up, without the noise.
    const FAILED: &str = r#"{"event":"turn.failed","error":{"message":"Turn execution failed","code":"UNKNOWN_ERROR","cause":{"name":"AiSdkModelAdapterError","message":"已达到 5 小时的使用上限。您的限额将在 2099-12-21 19:35:26 重置。","code":"model_rate_limited","context":{"modelId":"glm-5.3-flash","providerCode":"1308","statusCode":429}}}}"#;

    fn rejected(lines: &[&str]) -> Error {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("state/zcode/.zcode/cli/log");
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("zcode-2099-12-20.jsonl"), FAILED).unwrap();
        fs::write(logs.join("zcode-2099-12-21.jsonl"), lines.join("\n")).unwrap();
        acp::prompt_rejection(
            &json!({"code":-32000,"message":"[redacted]"}),
            &dir.path().join("coordinator/op.stderr.log"),
            &Default::default(),
        )
    }

    #[test]
    fn a_used_up_plan_behind_zcodes_generic_error_waits_for_its_reset() {
        let error = rejected(&[STARTED, BEGUN, FAILED, r#"{"event":"mcp.server.closed"}"#]);
        assert_eq!(error.code, "rate_limited", "{}", error.message);
        let limit = error.provider_limit.expect("a typed limit");
        assert_eq!(limit.kind, ProviderLimitKind::Quota);
        assert_eq!(limit.effect, ProviderLimitEffect::None);
        assert_eq!(limit.resets_at, Some(4_101_536_126_000));
        assert!(
            error.message.contains("HTTP 429 · 1308"),
            "{}",
            error.message
        );
    }

    #[test]
    fn an_earlier_turns_refusal_is_not_this_turns_cause() {
        for now in [vec![STARTED], vec![STARTED, BEGUN]] {
            let error = rejected(&[&[STARTED, BEGUN, FAILED][..], &now].concat());
            assert_eq!(error.code, "provider_rejected", "{}", error.message);
            assert!(error.provider_limit.is_none());
        }
    }
}
