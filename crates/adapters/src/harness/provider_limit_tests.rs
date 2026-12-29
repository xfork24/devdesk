//! Every Harness turns its own refusal shape into the same typed status event, and only
//! a refusal without earlier output or tools is reported as free of effects.
use super::*;
use std::time::{Duration, Instant};

/// Zhipu's usage-cap answer as recorded on site; the reset is far enough ahead to stay
/// in the future for the wall clock these projectors read.
const QUOTA: &str = r#"429: {"code":"1308","message":"已达到 5 小时的使用上限。您的限额将在 2099-12-21 19:35:26 重置。"}"#;
/// 2099-12-21 19:35:26 at UTC+8.
const RESET: u64 = 4_101_536_126_000;

fn worker(provider: HarnessProvider) -> Worker {
    let mut command = std::process::Command::new("/bin/cat");
    command.arg("-u");
    Worker {
        acp: None,
        claude: None,
        workspace_dir: PathBuf::new(),
        permissions: None,
        wire: JsonlProcess::spawn(command).unwrap(),
        provider,
        session: "s".into(),
        operation: id(),
        container: "fixture".into(),
        image: "fixture".into(),
        log: PathBuf::new(),
        activity: None,
        requests: HashMap::new(),
    }
}

fn activity() -> Activity {
    let mut limits = provider_limit::ProviderWatch::default();
    limits.scope = ProviderScope {
        provider: "provider".into(),
        account: "account".into(),
        model: "model".into(),
    };
    Activity {
        last_output: Instant::now(),
        dsh: Default::default(),
        limits,
        budget: Duration::from_secs(900),
        deadline: Instant::now() + Duration::from_secs(900),
        turn: "turn".into(),
        request: 2,
        external: None,
        consumed: false,
        terminal: None,
        refused: None,
        wait: None,
        done: false,
        buffered: vec![],
        serial: 0,
        assistant_item: 0,
    }
}

/// The typed error of a turn that ended failed, exactly one of them, before the end.
fn typed(observed: &[Obs]) -> (Error, ProviderLimit) {
    let [
        ..,
        Obs::Message {
            kind: ConversationEventKind::Status,
            content,
            ..
        },
        Obs::Terminal {
            outcome: ProviderTerminal::Failed,
            quiescent: true,
            ..
        },
    ] = observed
    else {
        panic!("missing typed refusal before the failed end: {observed:?}")
    };
    let error: Error = serde_json::from_str(content).unwrap();
    let limit = *error.provider_limit.clone().unwrap();
    assert_eq!(limit.scope.account, "account");
    (error, limit)
}

fn pi(before: Vec<Value>, message: &str) -> (Error, ProviderLimit) {
    let mut frames = vec![
        json!({"type":"response","id":2,"command":"prompt","success":true,"data":{"disposition":"started"}}),
        json!({"type":"message_end","message":{"role":"user"}}),
    ];
    frames.extend(before);
    let refused = json!({"type":"message_end","message":{
        "role":"assistant","stopReason":"error","content":[],"responseId":null,"errorMessage":message,
        "usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{"total":0}}
    }});
    // Pi retries inside the same turn.
    frames.extend([refused.clone(), refused, json!({"type":"agent_settled"})]);
    typed(&pi::project(&mut worker(HarnessProvider::Pi), &mut activity(), frames).unwrap())
}

#[test]
fn pi_reports_the_reset_and_whether_tools_ran_first() {
    let (error, limit) = pi(vec![], QUOTA);
    assert_eq!(error.code, "rate_limited");
    assert_eq!(limit.kind, ProviderLimitKind::Quota);
    assert_eq!(limit.effect, ProviderLimitEffect::None);
    assert_eq!(limit.resets_at, Some(RESET));
    let tool =
        json!({"type":"tool_execution_start","toolCallId":"call","toolName":"bash","args":{}});
    let (error, limit) = pi(vec![tool], QUOTA);
    assert_eq!(limit.effect, ProviderLimitEffect::Unknown);
    assert_eq!(
        error.execution_failure.unwrap().effect,
        ExecutionFailureEffect::Unknown
    );
    let (error, limit) = pi(vec![], "401: invalid api key sk-secret");
    assert_eq!(error.code, "authentication_required");
    assert_eq!(limit.kind, ProviderLimitKind::Auth);
    assert!(!error.message.contains("secret"));
    assert!(error.message.contains("provider") && error.message.contains("重试"));
}

#[test]
fn pi_and_the_shared_projector_type_a_refusal_before_admission() {
    let refused =
        json!({"type":"response","id":2,"command":"prompt","success":false,"error":QUOTA});
    let error = pi::project(
        &mut worker(HarnessProvider::Pi),
        &mut activity(),
        vec![refused],
    )
    .unwrap_err();
    assert_eq!(error.provider_limit.unwrap().resets_at, Some(RESET));
    for provider in [HarnessProvider::Codex, HarnessProvider::Dsh] {
        let refused = json!({"id":2,"error":{"code":-32000,"message":"rate limited","data":{"status":429,"retryAfter":30}}});
        let error = worker(provider)
            .project(&mut activity(), vec![refused])
            .unwrap_err();
        assert_eq!(error.code, "rate_limited");
        let limit = error.provider_limit.unwrap();
        assert_eq!(limit.kind, ProviderLimitKind::Throttled);
        assert_eq!(limit.effect, ProviderLimitEffect::None);
        assert_eq!(limit.retry_after_ms, Some(30_000));
    }
}

fn codex(before: Vec<Value>) -> (Error, ProviderLimit) {
    let mut frames = vec![
        json!({"id":2,"result":{"turn":{"id":"t"}}}),
        json!({"method":"item/started","params":{"threadId":"s","turnId":"t","item":{"type":"userMessage","id":"u"}}}),
        json!({"method":"account/rateLimits/updated","params":{"rateLimits":{
            "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":RESET / 1000},
            "secondary":{"usedPercent":40,"windowDurationMins":10080,"resetsAt":RESET / 1000 + 86_400}}}}),
    ];
    frames.extend(before);
    frames.extend([
        json!({"method":"error","params":{"threadId":"s","turnId":"t","willRetry":false,"error":{
            "message":"You've hit your usage limit.","codexErrorInfo":"usageLimitExceeded","additionalDetails":null}}}),
        json!({"method":"turn/completed","params":{"threadId":"s","turn":{"id":"t","status":"failed","error":null}}}),
    ]);
    typed(
        &worker(HarnessProvider::Codex)
            .project(&mut activity(), frames)
            .unwrap(),
    )
}

#[test]
fn codex_takes_the_reset_from_the_window_that_is_used_up() {
    let (_, limit) = codex(vec![]);
    assert_eq!(limit.kind, ProviderLimitKind::Quota);
    assert_eq!(limit.effect, ProviderLimitEffect::None);
    assert_eq!(limit.resets_at, Some(RESET));
    let command = json!({"method":"item/started","params":{"threadId":"s","turnId":"t",
        "item":{"type":"commandExecution","id":"c","command":"true"}}});
    assert_eq!(codex(vec![command]).1.effect, ProviderLimitEffect::Unknown);
}

fn acp(provider: HarnessProvider, before: Vec<Value>, error: Value) -> Result<Vec<Obs>> {
    let state = tempfile::tempdir().unwrap();
    let mut worker = worker(provider);
    let (bridge, ..) = bridge::Bridge::start(
        std::net::Ipv4Addr::LOCALHOST.into(),
        vec![],
        provider,
        Arc::new(|| {}),
        Duration::from_secs(1),
    )?;
    worker.acp = Some(acp::Acp::new(
        bridge,
        state.path().join("config"),
        state.path().into(),
    ));
    let mut frames = before;
    frames.push(json!({"jsonrpc":"2.0","id":2,"error":error}));
    acp::project(&mut worker, &mut activity(), frames)
}

#[test]
fn acp_harnesses_type_a_refusal_before_and_after_admission() {
    let refused = json!({"code":-32603,"message":"usage limit",
        "data":{"status":429,"resetsAt":RESET / 1000}});
    for provider in [
        HarnessProvider::Opencode,
        HarnessProvider::Mcode,
        HarnessProvider::Zcode,
    ] {
        let error = acp(provider, vec![], refused.clone()).unwrap_err();
        let limit = error.provider_limit.unwrap();
        assert_eq!(limit.kind, ProviderLimitKind::Quota);
        assert_eq!(limit.effect, ProviderLimitEffect::None);
        assert_eq!(limit.resets_at, Some(RESET));
        assert_eq!(limit.scope.model, "model");
        let call = json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s",
            "update":{"sessionUpdate":"tool_call","toolCallId":"call","title":"edit"}}});
        let observed = acp(provider, vec![call], refused.clone()).unwrap();
        assert_eq!(typed(&observed).1.effect, ProviderLimitEffect::Unknown);
    }
}
