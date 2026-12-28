//! What an error of a step means for its request. Both hosts take their verdict from here.
//! A code nobody listed stops the request for review; it is neither retried nor failed.
use super::*;
use devdesk_domain::Error;

mod codes;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// The authority gave no answer, or a newer one. Read again under the same identity.
    Store,
    /// Another holder uses the resource. Nothing was sent.
    Busy,
    /// Something outside the platform is down. Nothing was sent.
    Unavailable,
    /// The isolated handler was cut off. It has no network, so it changed nothing.
    Interrupted,
    /// An external operation may have happened.
    Unsettled,
    /// This executor may not, or cannot, run the request.
    Unauthorized,
    /// An outside agent delivered something the contract does not accept.
    Delivery,
    /// The service itself said no.
    Refused,
    /// The step asks for something the contract, the policy or the input does not allow.
    Invalid,
    /// Damaged platform state, or a code without a class.
    Fault,
}

impl Class {
    /// The step did not happen and may run again without any decision by a person.
    pub fn retried(self) -> bool {
        matches!(
            self,
            Self::Store | Self::Busy | Self::Unavailable | Self::Interrupted
        )
    }
    /// The class in a log or a metric.
    pub fn name(self) -> &'static str {
        match self {
            Self::Store => "store",
            Self::Busy => "busy",
            Self::Unavailable => "unavailable",
            Self::Interrupted => "interrupted",
            Self::Unsettled => "unsettled",
            Self::Unauthorized => "unauthorized",
            Self::Delivery => "delivery",
            Self::Refused => "refused",
            Self::Invalid => "invalid",
            Self::Fault => "fault",
        }
    }
}

/// The class of a code, or `None` when nobody classified it.
pub fn registered(code: &str) -> Option<Class> {
    codes::TABLE
        .iter()
        .find(|(_, codes)| codes.contains(&code))
        .map(|(class, _)| *class)
}

/// Every classified code.
#[cfg(test)]
pub(super) fn codes() -> impl Iterator<Item = &'static str> {
    codes::TABLE
        .iter()
        .flat_map(|(_, codes)| codes.iter().copied())
}

pub fn class(error: &Error) -> Class {
    if error.code == HANDLER && handler_code(error).is_none() {
        return Class::Invalid;
    }
    registered(&error.code).unwrap_or(Class::Fault)
}

/// A call from outside that may be repeated with the same key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    /// Nothing changed; there is no room now.
    Full,
    /// Nothing changed.
    Undone,
    /// The change may have been stored.
    Unknown,
}

impl Repeat {
    pub fn outcome(self) -> &'static str {
        if self == Self::Unknown {
            "unknown"
        } else {
            "not_applied"
        }
    }
    pub fn advice(self) -> &'static str {
        match self {
            Self::Full => {
                "当前请求已满，本次没有受理。请稍后用原来的 request_key 或 command_id 重试"
            }
            Self::Undone => {
                "平台暂时不可用，本次没有生效。请稍后用原来的 request_key 或 command_id 重试"
            }
            Self::Unknown => {
                "本次结果未知。请用原来的 request_key 或 command_id 重新调用，已经生效时会返回原结果"
            }
        }
    }
}

/// What a caller may do after this code, or `None` when a repeat would get the same answer.
pub fn repeat(code: &str) -> Option<Repeat> {
    match code {
        "stale" | "stale_lease" => None,
        // The commit, or the check of the standby after it, gave no answer.
        "commit_unknown"
        | "durability_unavailable"
        | "durability_unconfirmed"
        | "database_standby"
        | "database_superseded"
        | "failover_unproven"
        | "standby_unavailable"
        | "runtime_storage"
        | "storage" => Some(Repeat::Unknown),
        "object_io" | "object_unavailable" => Some(Repeat::Undone),
        _ => match registered(code)? {
            Class::Store => Some(Repeat::Undone),
            Class::Busy => Some(Repeat::Full),
            _ => None,
        },
    }
}

const HANDLER: &str = "domain_handler_rejected";

/// The code a handler refused with. An exception nobody caught is not a refusal.
fn handler_code(error: &Error) -> Option<&str> {
    error
        .context
        .iter()
        .filter(|item| item.operation == "domain handler")
        .find_map(|item| item.details["handler_code"].as_str())
        .filter(|code| !code.is_empty() && *code != "handler_failed")
}

/// An error that reached the caller only as a code.
pub fn coded(code: &str) -> Error {
    let class = registered(code).unwrap_or(Class::Fault);
    err(code, statement(class))
}

pub(super) fn statement(class: Class) -> &'static str {
    match class {
        Class::Store => "平台存储暂时没有给出结果，正在按原身份重新核对",
        Class::Busy => "所需资源正被占用，稍后自动重试",
        Class::Unavailable => {
            "服务的运行环境不可用，本步骤未产生结果。请检查 Docker 或执行节点的容器运行时，恢复后自动继续"
        }
        Class::Interrupted => "处理器没有在时限内完成或意外退出，本步骤未产生结果，稍后自动重试",
        Class::Unsettled => "外部操作的结果未知，核对原回执之前不会重发",
        Class::Unauthorized => "当前没有获授权且兼容的执行端",
        Class::Delivery => "交付内容不符合契约",
        Class::Refused => "服务拒绝了本步骤",
        Class::Invalid => "服务步骤未完成，请检查输入及执行记录",
        Class::Fault => "平台内部错误，已停止并等待核对",
    }
}

/// What a caller may read. The service's own refusal and the name of a missing dependency are
/// addressed to people; every other message may hold internal detail.
fn public(error: &Error) -> String {
    let told = matches!(
        error.code.as_str(),
        "dependency_unavailable" | "extension_unavailable" | "lease_losses_exhausted"
    );
    match class(error) {
        Class::Refused => error.message.clone(),
        _ if told => error.message.clone(),
        class => statement(class).to_owned(),
    }
}

/// What a request keeps about a step that did not go through.
/// `trial`: a disposable trial Host tells the developer the cause it hides from callers.
pub fn describe(error: &Error, step: &Value, trial: bool) -> Value {
    let class = class(error);
    let mut message = public(error);
    if trial && class != Class::Unavailable && message != error.message {
        message = format!("{message}：{}", error.message);
    }
    let mut detail = json!({"code":error.code,"message":message,"step":step});
    if error.code == "undeclared_operation" {
        detail["responsible"] = json!("package_author");
        detail["retryable"] = json!(false);
    }
    if let Some(code) = handler_code(error) {
        detail["handler_code"] = json!(code);
    }
    if let Some(refused) = error.context.iter().find(|i| i.operation == "admission") {
        detail["reason"] = refused.details["reason"].clone();
    }
    if class.retried() {
        detail["kind"] = json!("technical");
        detail["retryable"] = json!(true);
    }
    detail
}

/// The error that a request or a child has kept, as far as a rule looks at it.
pub(super) fn kept(detail: &Value) -> Error {
    let text = |key: &str| detail[key].as_str().unwrap_or_default();
    let mut error = err(text("code"), text("message"));
    if detail["handler_code"].is_string() {
        let refused = json!({"handler_code":detail["handler_code"]});
        error = error.with_context("domain handler", refused);
    }
    if !detail["reason"].is_null() {
        error = error.with_context("admission", json!({"reason":detail["reason"]}));
    }
    error
}

/// Pause before the next attempt after `prior` unsuccessful ones. There is no last attempt:
/// the reason stays visible, and a person or the deadline of the request may end it.
pub(super) fn pause(class: Class, prior: u64) -> u64 {
    let (first, cap) = match class {
        Class::Busy => (1_500, 15_000),
        Class::Unavailable => (1_000, 60_000),
        // Every attempt may hold a worker for the whole time limit.
        Class::Interrupted => (1_000, 300_000),
        _ => (1_000, 1_000),
    };
    (first << prior.min(16)).min(cap)
}

/// An external operation whose receipt is missing outweighs the error that hid it. An error of
/// the first group says that nothing was sent, or already asks for a decision.
pub fn weigh(error: &Error, uncertain: impl FnOnce() -> Result<bool>) -> Result<Error> {
    let certain = matches!(
        class(error),
        Class::Store | Class::Busy | Class::Unsettled | Class::Unauthorized
    );
    if !certain && uncertain()? {
        return Ok(coded("receipt_unknown").with_context("cause", json!({"code":error.code})));
    }
    Ok(error.clone())
}

/// How long a request stays out of the runnable set after an error that is not the one of a
/// step, for example a cancel that has to wait until an unknown effect is reconciled. Without
/// it the scheduler repeats the same refusal at every tick.
pub fn held_back(code: &str) -> u64 {
    match code {
        "storage_busy" | "revision_conflict" | "ocr_busy" => 1_000,
        _ => 15_000,
    }
}

/// Work this request started, or was started for, that an error of this class may not end at
/// once. A refusal of the service needs no second attempt for children that have all come to
/// their end.
pub(super) fn outstanding(r: &Value, class: Class) -> bool {
    let some = |key: &str| r[key].as_array().is_some_and(|items| !items.is_empty());
    let mut calls = r["calls"].as_array().into_iter().flatten();
    let open = calls.any(|call| class != Class::Refused || !children::ended(&call["status"]));
    open || some("workflows") || r["ticket"].is_object()
}

/// While such work is open a failed step runs again first. Only a step the service keeps
/// refusing stops it: what the platform gets wrong costs time, never the work.
pub(super) fn step_pause(class: Class, prior: u64) -> Option<u64> {
    (class != Class::Refused || prior < 5).then(|| 30_000 * (1 << prior.min(4)))
}

/// The step went through: its earlier errors are resolved.
pub fn resolved(r: &mut Value) -> bool {
    let Some(row) = r.as_object_mut() else {
        return false;
    };
    let known = ["deferrals", "step_errors", "last_step_error"];
    known
        .iter()
        .filter(|key| row.remove(**key).is_some())
        .count()
        > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_has_one_class() {
        let all: Vec<_> = codes::TABLE.iter().flat_map(|(_, codes)| *codes).collect();
        let unique: std::collections::BTreeSet<_> = all.iter().collect();
        let twice: Vec<_> = unique
            .iter()
            .filter(|code| all.iter().filter(|other| other == *code).count() > 1)
            .collect();
        assert!(twice.is_empty(), "{twice:?}");
        assert_eq!(registered("a_code_nobody_listed"), None);
        assert_eq!(class(&err("a_code_nobody_listed", "")), Class::Fault);
    }

    #[test]
    fn a_caller_learns_whether_a_repeat_is_safe_and_whether_the_call_may_have_worked() {
        for (code, expected) in [
            ("queue_full", Some(Repeat::Full)),
            ("group_limit", Some(Repeat::Full)),
            ("writer_unavailable", Some(Repeat::Undone)),
            ("transaction_rolled_back", Some(Repeat::Undone)),
            ("commit_unknown", Some(Repeat::Unknown)),
            ("durability_unconfirmed", Some(Repeat::Unknown)),
            ("standby_unavailable", Some(Repeat::Unknown)),
            ("stale", None),
            ("invalid_mode", None),
            ("a_code_nobody_listed", None),
        ] {
            assert_eq!(repeat(code), expected, "{code}");
        }
    }

    fn handler(code: &str) -> Error {
        err(HANDLER, "请求被拒绝").with_context("domain handler", json!({"handler_code":code}))
    }

    #[test]
    fn a_handler_refusal_is_told_but_not_a_runtime_error() {
        let told = |error: &Error| describe(error, &json!(1), false)["message"].to_string();
        assert!(told(&handler("invalid_batch")).contains("请求被拒绝"));
        assert_eq!(
            describe(&handler("invalid_batch"), &json!(1), false)["handler_code"],
            "invalid_batch"
        );
        assert!(!told(&handler("handler_failed")).contains("请求被拒绝"));
        assert!(!told(&err("domain_worker_failed", "internal detail")).contains("internal"));
    }

    #[test]
    fn a_dependency_that_is_down_is_a_technical_failure_with_its_recovery() {
        let down = err("dependency_unavailable", "识别引擎没有返回结果：连接被拒绝");
        let detail = describe(&down, &json!(3), false);
        assert_eq!(detail["code"], "dependency_unavailable");
        assert_eq!(
            (&detail["kind"], &detail["retryable"]),
            (&json!("technical"), &json!(true))
        );
        assert!(detail["message"].as_str().unwrap().contains("连接被拒绝"));
        let worker = describe(
            &err("domain_worker_unavailable", "socket /private/x"),
            &json!(0),
            true,
        );
        assert_eq!(worker["kind"], "technical");
        assert!(!worker["message"].as_str().unwrap().contains("/private/x"));
        let refused = err("domain_service_rejected", "日期无效");
        assert!(describe(&refused, &json!(1), false).get("kind").is_none());
    }

    #[test]
    fn a_trial_tells_the_cause_a_caller_is_not_told() {
        let hidden = err("blocked", "重放操作不一致");
        let told = |trial| describe(&hidden, &json!(1), trial)["message"].to_string();
        assert!(told(true).contains("重放操作不一致"));
        assert!(!told(false).contains("重放操作不一致"));
    }

    #[test]
    fn a_refused_step_is_retried_with_growing_pauses_before_its_work_is_stopped() {
        let pauses: Vec<_> = (0..6).map(|n| step_pause(Class::Refused, n)).collect();
        assert_eq!(
            pauses,
            [
                Some(30_000),
                Some(60_000),
                Some(120_000),
                Some(240_000),
                Some(480_000),
                None
            ]
        );
        for class in [Class::Invalid, Class::Fault] {
            assert_eq!(step_pause(class, 500), Some(480_000));
        }
    }

    #[test]
    fn a_missing_receipt_outweighs_an_error_that_does_not_exclude_it() {
        for (code, expected) in [
            ("domain_worker_timeout", "receipt_unknown"),
            ("invalid_effect", "receipt_unknown"),
            ("storage_busy", "storage_busy"),
            ("ocr_busy", "ocr_busy"),
            ("execution_denied", "execution_denied"),
        ] {
            let told = weigh(&coded(code), || Ok(true)).unwrap();
            assert_eq!(told.code, expected);
            assert_eq!(weigh(&coded(code), || Ok(false)).unwrap().code, code);
        }
    }

    /// The scheduler looks every 100 ms.
    #[test]
    fn a_refused_request_waits_longer_than_a_contended_one() {
        for code in ["storage_busy", "revision_conflict", "ocr_busy"] {
            assert_eq!(held_back(code), 1_000);
        }
        assert_eq!(held_back("blocked"), 15_000);
    }

    #[test]
    fn only_the_service_itself_refuses() {
        for error in [
            err("blocked", "平台规则有误"),
            err("a_new_code", ""),
            handler("handler_failed"),
        ] {
            assert_ne!(class(&error), Class::Refused, "{error:?}");
        }
        for error in [
            err("domain_service_rejected", "日期无效"),
            err("domain_service_protocol", "缺少 effect"),
            handler("invalid_batch"),
        ] {
            assert_eq!(class(&error), Class::Refused, "{error:?}");
        }
    }
}
