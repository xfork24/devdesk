//! What one committed fact says went wrong.
//!
//! Pure rules: no store, no clock and no model. The observer hands in facts the store has
//! restored and gets back zero or more signals. A step that completed normally gives none.
use super::*;

/// The file tools of a Harness. Other tools may fail as part of normal work: a test that is
/// red on purpose ends a shell command with an error too.
const FILE_TOOLS: [&str; 7] = ["read", "write", "edit", "ls", "grep", "find", "glob"];
/// A single failed file read is a guess that missed. Repeated ones say the role cannot look.
const FILE_FAILURES: u64 = 3;
/// Longest error form kept, in characters. It names a finding; the evidence holds the rest.
const FORM_CHARS: usize = 160;

/// A place that worked. It says whether a repair holds.
pub(super) struct Use {
    pub place: String,
    pub at: u64,
    pub instance_id: Option<Id>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SignalKind {
    StepFailed,
    HandedBack,
    IndependentCheckFailed,
    DeliveryRejected,
    ResultUnknown,
    Rework,
    CallRefused,
    ToolFailed,
    Redone,
    Stalled,
    PlatformFault,
    OperatorSteppedIn,
    Resubmitted,
}

impl SignalKind {
    /// What the platform established, in words. The diagnosis reads it as a fact.
    pub(super) fn meaning(self) -> &'static str {
        match self {
            Self::IndependentCheckFailed => "独立校验在返工前记录了未满足的验收条件",
            Self::StepFailed => "流程步骤以失败告终",
            Self::HandedBack => "岗位请主管处理它自己不能解决的事项，步骤停下等主管，不是执行失败",
            Self::DeliveryRejected => "平台按已签标准核验上游交付，判为不达标",
            Self::ResultUnknown => "平台无法确定一次执行的结果，步骤停在待核对，不能验收也不能重试",
            Self::Rework => "主管把已提交的工作退回重做",
            Self::CallRefused => "岗位在会话里调用平台工具，平台拒绝了这次调用",
            Self::ToolFailed => "岗位反复读写文件失败",
            Self::Redone => "已完成的步骤被退回重做，重做后的交付与之前逐字节相同，等于白做一遍",
            Self::Stalled => "主管连续多轮没有推动流程，平台停止了它，流程不再前进",
            Self::PlatformFault => "平台自身的后台任务报错",
            Self::OperatorSteppedIn => "本应无人值守的静默流程，由操作员发出了命令才继续",
            Self::Resubmitted => "平台要求岗位在原会话里重交一次",
        }
    }

    /// The status of a finding that has been seen `count` times and nobody has judged yet.
    pub(super) fn status(self, count: u64) -> &'static str {
        match self {
            // A retry inside the session that causes no rework is allowed behaviour.
            Self::Resubmitted => "ignored",
            Self::ToolFailed if count < FILE_FAILURES => "counting",
            _ => "observing",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub(crate) struct Signal {
    pub kind: SignalKind,
    /// Where it happened: `step:<key>` or `tool:<name>`. Never an execution id.
    pub place: String,
    pub form: String,
    /// The committed record this was read from, with the state that made it a signal.
    pub evidence: String,
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<Id>,
    /// The stored row the evidence was read from, so a diagnosis can read it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ResourceKey>,
}

impl Signal {
    pub(super) fn finding_digest(&self, project: &str) -> Id {
        let common = (project, self.kind, &self.place, &self.form);
        if self.kind == SignalKind::Rework && self.form == "rework" {
            // A shared stage name is not a cause. Keep unrelated reviews out
            // of each other's diagnosis without retaining free-form comments.
            return configuration_hash(&(
                common,
                self.instance_id.as_ref().unwrap_or(&self.evidence),
            ));
        }
        configuration_hash(&common)
    }
}

/// Facts of the same page a single record does not carry itself.
#[derive(Default)]
pub(super) struct Page {
    /// Execution id to step key.
    pub steps: BTreeMap<Id, String>,
}

/// The error without the parts that differ between two occurrences of the same cause.
/// Quoted text, paths, numbers and identifiers go; it never keeps customer content.
pub(super) fn shape(message: &str) -> String {
    let head = message.split(['{', '\n']).next().unwrap_or_default();
    let mut out = String::new();
    let mut token = String::new();
    let mut closing = None;
    let flush = |token: &mut String, out: &mut String| {
        let word = std::mem::take(token);
        if word.len() > 1 && word.contains('/') {
            out.push_str("<path>");
        } else if word.contains('@') {
            out.push('…');
        } else if word.bytes().any(|b| b.is_ascii_digit()) {
            out.push('#');
        } else {
            out.push_str(&word);
        }
    };
    for c in head.chars() {
        if let Some(end) = closing {
            if c == end {
                closing = None;
            }
            continue;
        }
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '$' | '~' | '@') {
            token.push(c);
            continue;
        }
        flush(&mut token, &mut out);
        closing = match c {
            '"' => Some('"'),
            '\'' => Some('\''),
            '`' => Some('`'),
            '“' => Some('”'),
            '‘' => Some('’'),
            '「' => Some('」'),
            '『' => Some('』'),
            '《' => Some('》'),
            _ => None,
        };
        if closing.is_some() {
            out.push('…');
        } else {
            out.push(c);
        }
    }
    flush(&mut token, &mut out);
    out.trim().chars().take(FORM_CHARS).collect()
}

/// Rule numbers such as `[E3]` or `[R9]` a review or a check cites, in order, once each.
fn rules(text: &str) -> String {
    let mut found = std::collections::BTreeSet::new();
    for part in text.split('[').skip(1) {
        let Some(name) = part.split(']').next() else {
            continue;
        };
        let mut chars = name.chars();
        if chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && (2..=4).contains(&name.len())
            && chars.all(|c| c.is_ascii_digit())
        {
            found.insert(name);
        }
    }
    found.into_iter().collect::<Vec<_>>().join(",")
}

fn form(parts: [&str; 3]) -> String {
    parts
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn failure_form(error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or_default();
    form([
        error["code"].as_str().unwrap_or_default(),
        &rules(message),
        &shape(message),
    ])
}

fn owned(value: &Value) -> Option<Id> {
    value.as_str().filter(|v| !v.is_empty()).map(str::to_owned)
}

/// A workflow step as it is now or as its history kept it. Both name the same evidence.
pub(super) fn step(value: &Value) -> Option<Signal> {
    let failure = &value["failure"];
    // A restart of the Host, and the check the platform makes of a broken turn, are no trouble of
    // the step. What the check finds is the failure the step is left with.
    if workflow_recovery::ended_with_host(
        failure["code"].as_str().unwrap_or_default(),
        failure["message"].as_str().unwrap_or_default(),
    ) || value["status"] == "needs_reconciliation"
        && value["reason"] == workflow_recovery::CHECKING_STOP
    {
        return None;
    }
    let kind = match value["status"].as_str()? {
        "failed" if failure["code"] == "upstream_defect" => SignalKind::DeliveryRejected,
        "failed" if failure["code"] == "needs_manager" => SignalKind::HandedBack,
        "failed" => SignalKind::StepFailed,
        "needs_reconciliation" => SignalKind::ResultUnknown,
        _ => return None,
    };
    let form = if failure.is_object() {
        failure_form(failure)
    } else {
        shape(value["reason"].as_str().unwrap_or_default())
    };
    Some(Signal {
        kind,
        place: format!("step:{}", value["step"].as_str()?),
        form,
        evidence: format!("{}:{}", value["id"].as_str()?, value["status"].as_str()?),
        at: value["finished"]
            .as_u64()
            .or(value["started"].as_u64())
            .unwrap_or(0),
        instance_id: owned(&value["workflow_instance_id"]),
        source: None,
    })
}

/// A place that did its work: a completed step, or a call the platform answered.
pub(super) fn step_done(value: &Value) -> Option<Use> {
    (value["status"] == "completed").then_some(())?;
    Some(Use {
        place: format!("step:{}", value["step"].as_str()?),
        at: value["finished"].as_u64()?,
        instance_id: owned(&value["workflow_instance_id"]),
    })
}

pub(super) fn call_answered(row: &ConfigurationRecord) -> Option<Use> {
    let d = &row.data;
    let (name, at, instance) = match row.r#type.as_str() {
        "platform_call" if d["preflight"]["binding"]["session_id"].is_string() => (
            &d["handler"],
            d["finished"].as_u64()?,
            &d["preflight"]["binding"]["instance_id"],
        ),
        "controller_tool_call" => (&d["method"], row.created_at, &d["instance_id"]),
        _ => return None,
    };
    d["error"].is_null().then_some(())?;
    Some(Use {
        place: format!("tool:{}", name.as_str()?),
        at,
        instance_id: owned(instance),
    })
}

/// A governance record. `row.created_at` stands in where the fact has no time of its own.
pub(super) fn record_signals(row: &ConfigurationRecord, page: &Page) -> Vec<Signal> {
    let d = &row.data;
    let signal = |kind, place: String, form: String, at: Option<u64>, instance: &Value| Signal {
        kind,
        place,
        form,
        evidence: row.id.clone(),
        at: at.unwrap_or(row.created_at),
        instance_id: owned(instance),
        source: None,
    };
    match row.r#type.as_str() {
        "workflow_execution_history" => step(d).into_iter().collect(),
        "workflow_decision" => {
            let operation = d["operation"].as_str().unwrap_or_default();
            let mut out = vec![];
            if operation == "rework" {
                let reason = d["reason"].as_str().unwrap_or_default();
                let key = d["execution_id"]
                    .as_str()
                    .and_then(|id| page.steps.get(id))
                    .map_or("?", String::as_str);
                out.push(signal(
                    SignalKind::Rework,
                    format!("step:{key}"),
                    // Without a stable rule, finding_digest keeps the work instance boundary.
                    form(["rework", &rules(reason), ""]),
                    None,
                    &d["instance_id"],
                ));
            }
            // Granting the silent approval is how a silent run begins, not an intervention.
            if d["actor"]["kind"] == "human" && operation != "approval.grant" {
                out.push(signal(
                    SignalKind::OperatorSteppedIn,
                    format!("decision:{operation}"),
                    operation.into(),
                    None,
                    &d["instance_id"],
                ));
            }
            out
        }
        // A call a workflow step makes for itself has no session; its step already tells.
        "platform_call"
            if d["error"].is_object() && d["preflight"]["binding"]["session_id"].is_string() =>
        {
            vec![signal(
                SignalKind::CallRefused,
                format!("tool:{}", d["handler"].as_str().unwrap_or("?")),
                failure_form(&d["error"]),
                d["finished"].as_u64(),
                &d["preflight"]["binding"]["instance_id"],
            )]
        }
        "controller_tool_call" if d["error"].is_object() => vec![signal(
            SignalKind::CallRefused,
            format!("tool:{}", d["method"].as_str().unwrap_or("?")),
            failure_form(&d["error"]),
            None,
            &d["instance_id"],
        )],
        "workflow_reconciliation" if d["error"].is_object() => vec![signal(
            SignalKind::ResultUnknown,
            format!(
                "step:{}",
                d["command"]["payload"]["step"].as_str().unwrap_or("?")
            ),
            failure_form(&d["error"]),
            None,
            &d["instance_id"],
        )],
        // The platform dispatches a manager that moves nothing a bounded number of times and
        // then stops it with a diagnosis. That state is the stall, whoever was waited for.
        "workflow_controller" if d["run_state"] == "needs_attention" => {
            let mut found = signal(
                SignalKind::Stalled,
                "role:manager".into(),
                failure_form(&json!({"code":d["status"],"message":d["reason"]})),
                None,
                &d["root_instance_id"],
            );
            found.evidence = format!("{}:{}:{}", row.id, d["epoch"], d["wakeup_turns"]);
            vec![found]
        }
        "workflow_repair_attempt" => vec![signal(
            SignalKind::Resubmitted,
            format!("phase:{}", d["phase"].as_str().unwrap_or("?")),
            failure_form(&d["source_failure"]),
            None,
            &Value::Null,
        )],
        routing::CLAIM if d["independent_check"].is_object() => {
            let check = &d["independent_check"];
            let (Some(step), Some(execution), Some(instance)) = (
                check["step"].as_str(),
                d["execution_id"].as_str(),
                check["instance_id"].as_str(),
            ) else {
                return vec![];
            };
            let mut proof = signal(
                SignalKind::IndependentCheckFailed,
                format!("step:{step}"),
                format!(
                    "{}:{}",
                    sampling::FAILURE,
                    configuration_hash(&(&check["workflow_ref"], &check["agent_ref"]))
                ),
                check["at"].as_u64(),
                &json!(instance),
            );
            proof.evidence = format!("{execution}:failed");
            vec![proof]
        }
        FAULT => vec![signal(
            SignalKind::PlatformFault,
            format!("host:{}", d["place"].as_str().unwrap_or("?")),
            failure_form(&d["error"]),
            d["at"].as_u64(),
            &Value::Null,
        )],
        _ => vec![],
    }
}

/// A reworked step that delivered, byte for byte, what it had delivered before: the work was
/// sent back although nothing about it had to change. `sealed` gives the digest of an output.
pub(super) fn redone(
    value: &Value,
    mut sealed: impl FnMut(&str) -> Result<Option<String>>,
) -> Result<Option<Signal>> {
    let before = &value["rework"]["outputs"];
    let (Some(now), Some(before)) = (value["outputs"].as_object(), before.as_object()) else {
        return Ok(None);
    };
    if value["status"] != "completed" || now.is_empty() || now.len() != before.len() {
        return Ok(None);
    }
    for (port, output) in now {
        let (Some(new), Some(old)) = (output.as_str(), before.get(port).and_then(Value::as_str))
        else {
            return Ok(None);
        };
        let digest = sealed(new)?;
        if digest.is_none() || digest != sealed(old)? {
            return Ok(None);
        }
    }
    let (Some(id), Some(key)) = (value["id"].as_str(), value["step"].as_str()) else {
        return Ok(None);
    };
    Ok(Some(Signal {
        kind: SignalKind::Redone,
        place: format!("step:{key}"),
        form: "same output".into(),
        evidence: format!("{id}:redone"),
        at: value["finished"].as_u64().unwrap_or(0),
        instance_id: owned(&value["workflow_instance_id"]),
        source: None,
    }))
}

/// A result a Harness tool returned inside a conversation.
pub(super) fn tool_result(event: &Value) -> Option<Signal> {
    if event["kind"] != "tool" {
        return None;
    }
    let result: Value = serde_json::from_str(event["content"].as_str()?).ok()?;
    let name = result["toolName"].as_str()?;
    if result["isError"] != true || !FILE_TOOLS.contains(&name) {
        return None;
    }
    let text = result["result"]["content"]
        .as_array()
        .and_then(|parts| parts.iter().find_map(|part| part["text"].as_str()))
        .or_else(|| result["result"].as_str())
        .unwrap_or_default();
    Some(Signal {
        kind: SignalKind::ToolFailed,
        place: format!("tool:{name}"),
        form: shape(text),
        evidence: event["id"].as_str()?.into(),
        at: event["time"].as_u64().unwrap_or(0),
        instance_id: None,
        source: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: &str, data: Value) -> ConfigurationRecord {
        let mut row = record(
            kind,
            "definition".into(),
            Scope::project("project"),
            "fact".into(),
            1,
            None,
            data,
            true,
        );
        row.id = "evidence".into();
        row.created_at = 7;
        row
    }

    fn only(kind: &str, data: Value, page: &Page) -> Signal {
        let mut found = record_signals(&row(kind, data), page);
        assert_eq!(found.len(), 1);
        found.remove(0)
    }

    #[test]
    fn delayed_sample_claim_keeps_original_business_identity_and_time() {
        let mut value =
            json!({"execution_id":"first", "requests":["repair"],"sources":["observed"]});
        assert!(record_signals(&row(routing::CLAIM, value.clone()), &Page::default()).is_empty());
        value["independent_check"] = json!({"step":"gate","instance_id":"first-owner","at":3,"workflow_ref":"w:1","agent_ref":"agent:1"});
        let observed = only(routing::CLAIM, value, &Page::default());
        assert_eq!(observed.evidence, "first:failed");
        assert_eq!(observed.instance_id.as_deref(), Some("first-owner"));
        assert_eq!(observed.place, "step:gate");
        assert_eq!(observed.at, 3);
        assert_eq!(observed.kind, SignalKind::IndependentCheckFailed);
    }

    #[test]
    fn the_form_keeps_the_cause_and_drops_what_differs_between_two_occurrences() {
        let first = shape("ENOENT: no such file, open '/work/a-1/区域 3.json'");
        assert_eq!(first, shape("ENOENT: no such file, open '/other/b.json'"));
        assert!(!first.contains("区域"), "{first}");
        assert_eq!(
            shape("留验未达到上线条件（核对 2 条、16 个字段，准确率 0.875）{\"a\":1}"),
            "留验未达到上线条件（核对 # 条、# 个字段，准确率 #）"
        );
        assert_eq!(shape("OCR 配置不可用"), "OCR 配置不可用");
        assert_eq!(
            shape("不认识 li@example.com 与《甲方合同》‘乙方’『丙方』"),
            "不认识 … 与………"
        );
    }

    #[test]
    fn a_step_tells_its_failure_and_a_completed_one_tells_nothing() {
        let base = json!({"id":"e","step":"build","workflow_instance_id":"i","finished":9});
        let with = |status: &str, failure: Value| {
            let mut value = base.clone();
            value["status"] = json!(status);
            value["failure"] = failure;
            step(&value)
        };
        assert_eq!(with("completed", Value::Null), None);
        assert_eq!(with("running", Value::Null), None);
        let failed = with("failed", json!({"code":"blocked","message":"缺少凭据"})).unwrap();
        assert_eq!(failed.kind, SignalKind::StepFailed);
        assert_eq!(failed.place, "step:build");
        assert_eq!((failed.evidence.as_str(), failed.at), ("e:failed", 9));
        let rejected = with(
            "failed",
            json!({"code":"upstream_defect","message":"[E3] 留验未达到上线条件"}),
        )
        .unwrap();
        assert_eq!(rejected.kind, SignalKind::DeliveryRejected);
        assert!(rejected.form.starts_with("upstream_defect · E3 · "));
        let asked = json!({"code":"needs_manager","message":"请补转条款正文"});
        let asked = with("failed", asked).unwrap();
        assert_eq!(asked.kind, SignalKind::HandedBack);
        let unknown = with("needs_reconciliation", Value::Null).unwrap();
        assert_eq!(unknown.kind, SignalKind::ResultUnknown);
        let mut checking = base.clone();
        checking["status"] = json!("needs_reconciliation");
        checking["reason"] = json!(workflow_recovery::CHECKING_STOP);
        assert_eq!(step(&checking), None, "the platform settles this by itself");
        let broken = |why: &str| {
            let message = format!("原执行已停止，可以重试此步骤。{why}");
            with(
                "failed",
                json!({"code":"agent_interrupted_retryable","message":message}),
            )
        };
        assert_eq!(broken("中断原因：平台停机或重启"), None);
        let memory = broken("中断原因：内存用到了上限").unwrap();
        assert!(memory.form.contains("内存用到了上限"), "{}", memory.form);
        // The history of the same execution is the same evidence.
        let mut kept = base.clone();
        kept["status"] = json!("failed");
        kept["failure"] = json!({"code":"blocked","message":"缺少凭据"});
        assert_eq!(
            only("workflow_execution_history", kept, &Page::default()),
            failed
        );
    }

    #[test]
    fn a_rework_names_its_step_and_the_rules_the_review_cites() {
        let page = Page {
            steps: BTreeMap::from([("e".into(), "implementation".into())]),
        };
        let decision = |operation: &str, actor: &str| {
            json!({"operation":operation,"execution_id":"e","instance_id":"i",
                "actor":{"kind":actor},"reason":"代码评审拒绝（[R9]/[C1]）：回执不符"})
        };
        let found = only("workflow_decision", decision("rework", "controller"), &page);
        assert_eq!(found.kind, SignalKind::Rework);
        let mut other = found.clone();
        other.instance_id = Some("other".into());
        assert_eq!(found.finding_digest("p"), other.finding_digest("p"));
        assert_eq!(
            found.finding_digest("p"),
            configuration_hash(&("p", found.kind, &found.place, &found.form))
        );
        let mut first = found.clone();
        first.form = "rework".into();
        other.form = first.form.clone();
        assert_ne!(first.finding_digest("p"), other.finding_digest("p"));
        other.instance_id = first.instance_id.clone();
        other.evidence = "different-decision".into();
        assert_eq!(first.finding_digest("p"), other.finding_digest("p"));
        other.instance_id = None;
        assert_ne!(first.finding_digest("p"), other.finding_digest("p"));
        assert_eq!(
            (found.place.as_str(), found.form.as_str()),
            ("step:implementation", "rework · C1,R9")
        );
        for quiet in ["dispatch", "accept", "confirm", "complete"] {
            let row = row("workflow_decision", decision(quiet, "controller"));
            assert!(record_signals(&row, &page).is_empty());
        }
        let row = row("workflow_decision", decision("approval.grant", "human"));
        assert!(record_signals(&row, &page).is_empty());
        let stepped = only("workflow_decision", decision("retry", "human"), &page);
        assert_eq!(stepped.kind, SignalKind::OperatorSteppedIn);
    }

    #[test]
    fn a_refused_call_is_told_once_by_its_caller_and_not_again_by_the_step() {
        let call = |session: Value| {
            json!({"handler":"material.process","finished":5,
                "error":{"code":"blocked","message":"OCR 配置不可用"},
                "preflight":{"binding":{"session_id":session,"instance_id":"i"}}})
        };
        let refused = only("platform_call", call(json!("s")), &Page::default());
        assert_eq!(refused.kind, SignalKind::CallRefused);
        assert_eq!(refused.place, "tool:material.process");
        assert_eq!(refused.form, "blocked · OCR 配置不可用");
        let own = row("platform_call", call(Value::Null));
        assert!(record_signals(&own, &Page::default()).is_empty());
        let fine = row("platform_call", json!({"handler":"spec.lint","finished":5}));
        assert!(record_signals(&fine, &Page::default()).is_empty());
        let manager = only(
            "controller_tool_call",
            json!({"method":"workflow.step.accept","error":{"code":"not_found","message":"原步骤不存在"}}),
            &Page::default(),
        );
        assert_eq!(manager.place, "tool:workflow.step.accept");
        assert_eq!(manager.at, 7);
    }

    #[test]
    fn a_manager_the_platform_stopped_is_a_stall_and_a_waiting_one_is_not() {
        let manager = |state: &str| {
            json!({"run_state":state,"status":"failed","epoch":2,"wakeup_turns":9,
                "root_instance_id":"i","reason":"团队主管连续 4 轮结束时流程状态没有变化"})
        };
        let found = only(
            "workflow_controller",
            manager("needs_attention"),
            &Page::default(),
        );
        assert_eq!(found.kind, SignalKind::Stalled);
        assert_eq!(found.evidence, "evidence:2:9");
        for fine in ["waiting", "running", "runnable"] {
            let row = row("workflow_controller", manager(fine));
            assert!(record_signals(&row, &Page::default()).is_empty());
        }
    }

    #[test]
    fn a_rework_that_changes_nothing_is_told_and_one_that_does_is_not() {
        let step = |status: &str, output: &str| {
            json!({"id":"e2","step":"build","status":status,"finished":4,
                "outputs":{"result":output},"rework":{"outputs":{"result":"old"}}})
        };
        let sealed = |id: &str| {
            Ok(match id {
                "old" | "same" => Some("digest".to_owned()),
                "new" => Some("other".to_owned()),
                _ => None,
            })
        };
        let found = redone(&step("completed", "same"), sealed).unwrap().unwrap();
        assert_eq!(found.kind, SignalKind::Redone);
        assert_eq!(redone(&step("completed", "new"), sealed).unwrap(), None);
        assert_eq!(redone(&step("completed", "gone"), sealed).unwrap(), None);
        assert_eq!(redone(&step("running", "same"), sealed).unwrap(), None);
        let first =
            json!({"id":"e","step":"build","status":"completed","outputs":{"result":"same"}});
        assert_eq!(redone(&first, sealed).unwrap(), None);
    }

    #[test]
    fn a_resubmission_is_counted_and_never_raised() {
        let found = only(
            "workflow_repair_attempt",
            json!({"phase":"output","source_failure":{"code":"self_repair","message":"封套后有其他内容"}}),
            &Page::default(),
        );
        assert_eq!(found.kind.status(1), "ignored");
        assert_eq!(found.kind.status(50), "ignored");
    }

    #[test]
    fn only_failed_file_tools_count_and_a_single_miss_is_not_raised() {
        let event = |name: &str, failed: bool| {
            json!({"id":"ev","kind":"tool","time":3,"content":json!({"toolName":name,"isError":failed,
                "result":{"content":[{"type":"text","text":"ENOENT: open '/a/b.md'"}]}}).to_string()})
        };
        let found = tool_result(&event("read", true)).unwrap();
        assert_eq!(found.place, "tool:read");
        assert_eq!(found.kind.status(1), "counting");
        assert_eq!(found.kind.status(FILE_FAILURES), "observing");
        assert_eq!(tool_result(&event("read", false)), None);
        assert_eq!(tool_result(&event("bash", true)), None);
        assert_eq!(
            tool_result(&json!({"kind":"assistant","content":"x"})),
            None
        );
    }
}
