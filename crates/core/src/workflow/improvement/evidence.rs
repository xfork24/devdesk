//! What a read-only diagnosis is given about one finding, and whether what it cites is there.
//!
//! Everything leaves through [`plain`]: quoted text, long numbers and addresses may be
//! customer content or credentials, so only names a program would use are kept.
use super::{
    signals::{Signal, SignalKind},
    *,
};
use std::collections::BTreeSet;

/// Occurrences shown to the diagnosis, newest first. They share one cause already.
const OCCURRENCES: usize = 5;
const PRIVATE_KEYS: [&str; 17] = [
    "account",
    "user",
    "login",
    "email",
    "secret",
    "password",
    "token",
    "credential",
    "auth",
    "cookie",
    "apikey",
    "api_key",
    "api-key",
    "access_key",
    "private_key",
    "phone",
    "mobile",
];

/// A run of letters and digits this long is a key or a digest, never a name to be read.
const OPAQUE: usize = 20;

fn opaque(text: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| {
            part.len() >= OPAQUE
                && part.bytes().any(|b| b.is_ascii_digit())
                && part.bytes().any(|b| b.is_ascii_alphabetic())
        })
}

/// Five digits or more may be a phone number, an account or a document number.
fn shown_number(value: &Value) -> Value {
    let digits = value.to_string().bytes().filter(u8::is_ascii_digit).count();
    if value.is_number() && digits >= 5 {
        json!("…")
    } else {
        value.clone()
    }
}

/// A name a program would use: ASCII, no spaces. Anything else in quotes may be content.
fn identifier(text: &str) -> bool {
    (1..=96).contains(&text.len())
        && !text.contains('@')
        && !opaque(text)
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.:/[]*$#".contains(&b))
}

fn closing(open: char) -> Option<char> {
    Some(match open {
        '"' => '"',
        '\'' => '\'',
        '`' => '`',
        '“' => '”',
        '‘' => '’',
        '「' => '」',
        '『' => '』',
        '《' => '》',
        _ => return None,
    })
}

/// The text without what may be customer content: quoted spans that are not names, numbers of
/// five or more digits, and mail addresses.
pub(super) fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        if let Some(end) = closing(c)
            && let Some(at) = after.find(end)
        {
            let quoted = &after[..at];
            out.push(c);
            out.push_str(if identifier(quoted) { quoted } else { "…" });
            out.push(end);
            rest = &after[at + end.len_utf8()..];
            continue;
        }
        if c.is_ascii_alphanumeric() {
            let size = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || "_-.@+".contains(c)))
                .unwrap_or(rest.len());
            let word = &rest[..size];
            let digits = word.bytes().filter(u8::is_ascii_digit).count();
            let hidden =
                word.contains('@') || opaque(word) || (digits >= 5 && digits * 2 >= word.len());
            out.push_str(if hidden { "…" } else { word });
            rest = &rest[size..];
            continue;
        }
        out.push(c);
        rest = after;
    }
    out
}

/// The shape of an argument: its keys, and the values only where they are names.
fn outline(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| {
                    let lower = key.to_ascii_lowercase();
                    let shown = if PRIVATE_KEYS.iter().any(|name| lower.contains(name)) {
                        json!("…")
                    } else {
                        outline(value)
                    };
                    (key.clone(), shown)
                })
                .collect(),
        ),
        Value::Array(items) => {
            json!({"items":items.len(),"first":items.first().map(outline)})
        }
        Value::String(text) if identifier(text) => json!(text),
        Value::String(text) => json!(format!("文本（{} 字）", text.chars().count())),
        other => shown_number(other),
    }
}

/// A structured part keeps its keys. Every text in it goes through [`plain`].
fn plain_value(value: &Value) -> Value {
    match value {
        Value::String(text) => json!(plain(text)),
        Value::Array(items) => items.iter().map(plain_value).collect(),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), plain_value(value)))
                .collect(),
        ),
        other => shown_number(other),
    }
}

fn error(value: &Value) -> Value {
    let message = value["message"].as_str().unwrap_or_default();
    // Some checks append their report to the message as JSON. Read as text, every value of it
    // would be a quotation and be lost.
    let report = message
        .find('{')
        .and_then(|at| Some((at, serde_json::from_str::<Value>(&message[at..]).ok()?)));
    let mut shown = json!({"code":value["code"],"kind":value["kind"],"effect":value["effect"]});
    match report {
        Some((at, report)) => {
            shown["message"] = json!(plain(&message[..at]));
            shown["report"] = plain_value(&report);
        }
        None => shown["message"] = json!(plain(message)),
    }
    shown
}

/// A run that stops for a person is recorded because a person was needed, and was read as the
/// platform mistaking the wait for a hang.
const ASKED: &str = "这不是平台把等待误判为停滞或失败：流程按设计停下来等人答复。记录它是因为本该自动走完的流程需要了人。要判断的是为什么需要这次答复：答案是否已在已给的材料里而岗位没有找到、材料是否缺了应随附的内容、还是业务上确实没有说明";

/// The part of one stored record that says what went wrong.
fn excerpt(kind: &str, data: &Value) -> Value {
    let words = |value: &Value| json!(plain(value.as_str().unwrap_or_default()));
    match kind {
        routing::CLAIM => {
            let check = &data["independent_check"];
            json!({"step":check["step"],"agent_ref":check["agent_ref"],"failure":error(&check["failure"])})
        }
        "platform_call" => {
            json!({"tool":data["handler"],"tool_ref":data["request"]["definition_ref"],"status":data["status"],
            "error":error(&data["error"]),"arguments":outline(&data["request"]["arguments"])})
        }
        "controller_tool_call" => {
            json!({"tool":data["method"],"tool_ref":data["tool_ref"],"status":data["status"],
            "error":error(&data["error"]),"arguments":outline(&data["arguments"])})
        }
        "workflow_step" | "workflow_execution_history" => {
            let retried = data["retry_of"].is_string();
            let mut row = json!({"step":data["step"],"status":data["status"],"reason":words(&data["reason"]),
                "failure":error(&data["failure"]),"is_retry":retried,
                "rework_reason":words(&data["rework"]["reason"])});
            if data["status"] == "waiting_input" {
                row["how_to_read"] = json!(ASKED);
            }
            row
        }
        "workflow_decision" => json!({"operation":data["operation"],"by":data["actor"]["kind"],
            "reason":words(&data["reason"])}),
        "workflow_reconciliation" => json!({"operation":"reconcile",
            "step":data["command"]["payload"]["step"],"error":error(&data["error"])}),
        "workflow_controller" => {
            let mut row = json!({"run_state":data["run_state"],"status":data["status"],
                "turns_without_change":data["wakeup_turns"],"reason":words(&data["reason"])});
            if data["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains(crate::possible_actions::SILENT_STOP))
            {
                row["how_to_read"] = json!(ASKED);
            }
            row
        }
        "runtime_evidence" => json!({"event":data["id"],"kind":data["kind"],
            "scope":data["scope"],"place":data["place"],"release":data["release"]}),
        FAULT => json!({"place":data["place"],"error":error(&data["error"])}),
        "conversation_event" => {
            let result: Value = serde_json::from_str(data["content"].as_str().unwrap_or_default())
                .unwrap_or_default();
            let text = result["result"]["content"]
                .as_array()
                .and_then(|parts| parts.iter().find_map(|part| part["text"].as_str()))
                .or_else(|| result["result"].as_str())
                .unwrap_or_default();
            json!({"tool":result["toolName"],"error":plain(text)})
        }
        _ => json!({}),
    }
}

/// What the work was sent back for. The manager names the points in its reason and quotes them
/// from the review in its assessment, so the quotation marks do not enclose customer content.
fn sent_back(rework: &Value) -> Value {
    let words = |key: &str| {
        let text = rework["assessment"][key].as_str().unwrap_or_default();
        plain(&text.replace(['「', '」'], " "))
    };
    json!({"findings":words("assessment"),"wanted":words("acceptance_requirements"),
        "policy":rework["assessment"]["policy"],"target":rework["assessment"]["target"]})
}

/// Whether this record of a step is the attempt the signal was raised from. The step goes on in
/// the same row, so a repaired one no longer says what went wrong; its history does.
fn tells(signal: &Signal, record: &Value) -> bool {
    signals::step(record).is_some_and(|told| {
        (told.kind, &told.evidence, told.at) == (signal.kind, &signal.evidence, signal.at)
    })
}

/// Every string of a value, one per line, so a quotation can be looked up in it.
fn texts(value: &Value, out: &mut String) {
    match value {
        Value::String(text) => {
            out.push_str(text);
            out.push('\n');
        }
        Value::Array(items) => items.iter().for_each(|item| texts(item, out)),
        Value::Object(map) => map.values().for_each(|item| texts(item, out)),
        _ => {}
    }
}

fn text_of(value: &Value) -> String {
    let mut out = String::new();
    texts(value, &mut out);
    out
}

fn squeeze(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Lines that state a rule the finding cites, such as `R9`, wherever the frozen plan says it.
fn rule_lines(form: &str, plan: &ConfiguredWorkflowPlan) -> Vec<Value> {
    let numbers: Vec<&str> = form
        .split(" · ")
        .flat_map(|part| part.split(','))
        .filter(|part| {
            (2..=4).contains(&part.len())
                && part.starts_with(|c: char| c.is_ascii_uppercase())
                && part[1..].bytes().all(|b| b.is_ascii_digit())
        })
        .collect();
    let mut found = vec![];
    for (id, row) in &plan.definitions {
        for line in text_of(&row.data).lines() {
            let cites = line
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| numbers.contains(&word));
            if cites {
                found.push(json!({"source":id,"text":line}));
            }
        }
    }
    found
}

fn evidence_tool(evidence: &Value) -> Option<&str> {
    evidence
        .as_array()?
        .iter()
        .find_map(|item| item["facts"]["tool_ref"].as_str())
}

impl Engine {
    /// The committed facts behind a finding. Rows that were deleted since are left out; the
    /// normalised form in the finding itself always remains.
    pub(super) fn finding_evidence(&self, project: &str, finding: &Value) -> Result<Value> {
        let mut next = finding["latest"].as_str().map(str::to_owned);
        let mut evidence = vec![];
        let mut plan = None;
        let mut session = Value::Null;
        while evidence.len() < OCCURRENCES
            && let Some(key) = next.take()
        {
            let row = restored(self, &one(self.store.as_ref(), "governance", &key)?)?;
            next = row.data["previous"].as_str().map(str::to_owned);
            let signal: Signal =
                serde_json::from_value(row.data).map_err(|e| err("storage", e.to_string()))?;
            let mut item = json!({"source":format!("evidence:{}",evidence.len()+1),
                "record":signal.evidence,"at":signal.at});
            if let Some(source) = &signal.source {
                item["facts"] = self.source_excerpt(&signal, source)?;
                if source.kind == "conversation_event" && session.is_null() {
                    session = self.session_excerpt(source)?;
                }
            }
            if let Some(run) = &signal.instance_id
                && matches!(
                    signal.kind,
                    SignalKind::Stalled | SignalKind::OperatorSteppedIn
                )
            {
                let root = WorkflowHeaderFacts::read(self, run)
                    .map_or_else(|_| run.clone(), |run| run.instance.root_instance_id.clone());
                item["decisions"] = self.exchanges(&root, signal.at)?;
                if let Some(manager) = signal
                    .source
                    .as_ref()
                    .filter(|_| signal.kind == SignalKind::Stalled)
                {
                    item["manager_calls"] = self.manager_calls(&manager.id, signal.at)?;
                }
            }
            if plan.is_none()
                && let Some(id) = &signal.instance_id
                && let Ok(run) = WorkflowHeaderFacts::read(self, id)
            {
                plan = Some(run.instance.plan.clone());
            }
            evidence.push(item);
        }
        let place = finding["place"].as_str().unwrap_or_default();
        let form = finding["form"].as_str().unwrap_or_default();
        let kind: SignalKind = serde_json::from_value(finding["signal"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let mut bundle = json!({"finding":{"signal":kind,"meaning":kind.meaning(),"place":place,
            "form":plain(form),"count":finding["count"],
            "first":finding["first"],"last":finding["last"]},"evidence":evidence});
        if !session.is_null() {
            bundle["session"] = session;
        }
        bundle["related"] = self.related_findings(place, finding)?;
        if let Some(tool) = place.strip_prefix("tool:") {
            let snapshot = self.store.configuration_snapshot()?;
            // Several tools can share one name. The call says which of them was used.
            let used = evidence_tool(&bundle["evidence"]);
            let known = used
                .and_then(|id| snapshot.state.configuration(id).ok())
                .or_else(|| {
                    snapshot.records("tool").find(|row| {
                        row.data["qualified_name"] == tool
                            && snapshot.is_head(row)
                            && configuration_visible(&snapshot.state, row, Some(project))
                    })
                });
            bundle["tool"] = match known {
                Some(row) => json!({"source":row.id,"name":row.name,"data":row.data}),
                None => json!({"name":tool}),
            };
        }
        if let Some(plan) = plan {
            bundle["rules"] = json!(rule_lines(form, &plan));
            let key = place.strip_prefix("step:");
            if let Some(step) = plan
                .document
                .steps
                .iter()
                .find(|s| Some(s.key.as_str()) == key)
            {
                bundle["step"] = json!({"source":plan.workflow_revision_id,"key":step.key,
                    "name":step.name,"task_instructions":step.task_instructions,
                    "executor":step.executor,"skills":step.required_skill_refs,
                    "specs":step.spec_refs});
            }
        }
        Ok(bundle)
    }

    /// Other troubles raised at the same place. A tool that names one missing part at a time
    /// shows only when its refusals stand side by side.
    fn related_findings(&self, place: &str, finding: &Value) -> Result<Value> {
        let mut related = vec![];
        for status in [
            "observing",
            "diagnosing",
            "classified",
            "ignored",
            "repairing",
            "repair_blocked",
            "watching",
            "closed",
        ] {
            for id in self.finding_ids(status)? {
                let data = restored(self, &one(self.store.as_ref(), "governance", &id)?)?.data;
                if data["place"] == place && data["latest"] != finding["latest"] {
                    let form = plain(data["form"].as_str().unwrap_or_default());
                    related.push(json!({"signal":data["signal"],"form":form,
                        "count":data["count"],"first":data["first"],"last":data["last"]}));
                }
            }
        }
        related.sort_by_key(|item| item["first"].as_u64());
        for (index, item) in related.iter_mut().enumerate() {
            item["source"] = json!(format!("related:{}", index + 1));
        }
        Ok(json!(related))
    }

    /// Which tools the session of a failed tool used, and how that went. A role that never
    /// listed a folder has to guess the names in it.
    fn session_excerpt(&self, event: &ResourceKey) -> Result<Value> {
        let row = one(self.store.as_ref(), &event.kind, &event.id)?;
        let Some(id) = row.value.as_ref().and_then(|v| v["session_id"].as_str()) else {
            return Ok(Value::Null);
        };
        let stored = one(self.store.as_ref(), "session", id)?;
        let Some(session) = &stored.value else {
            return Ok(Value::Null);
        };
        let session: Session = serde_json::from_value(self.store.restore_runtime_value(session)?)
            .map_err(|e| err("storage", e.to_string()))?;
        let used: Vec<Value> = self
            .store
            .session_tool_use(id)?
            .into_iter()
            .map(|(tool, succeeded, failed)| {
                json!({"tool":tool,"succeeded":succeeded,"failed":failed})
            })
            .collect();
        Ok(json!({"source":"session","agent":session.agent,
            "tool_policy":session.runtime_binding.map(|binding| binding.tool_policy),
            "tools_used":used}))
    }

    fn source_excerpt(&self, signal: &Signal, source: &ResourceKey) -> Result<Value> {
        let row = one(self.store.as_ref(), &source.kind, &source.id)?;
        let Some(value) = &row.value else {
            return Ok(Value::Null);
        };
        if source.kind == "workflow_step" {
            let current = self.store.restore_runtime_value(value)?;
            if !tells(signal, &current)
                && let Some(id) = current["id"].as_str()
                && let history = one(self.store.as_ref(), "workflow_history_source", id)?
                && history.value.is_some()
            {
                let kept = restored(self, &history)?;
                if tells(signal, &kept.data) {
                    return Ok(excerpt(&kept.r#type, &kept.data));
                }
            }
            return Ok(excerpt(&source.kind, &current));
        }
        if source.kind == "governance" {
            let record = restored(self, &row)?;
            let mut told = excerpt(&record.r#type, &record.data);
            if signal.kind == SignalKind::Rework
                && let Some(rework) = self.rework_of(&record.data)?
            {
                told["review"] = sent_back(&rework);
            }
            return Ok(told);
        }
        Ok(excerpt(
            &source.kind,
            &self.store.restore_runtime_value(value)?,
        ))
    }

    /// The order a decision to send work back gave to the round that followed.
    fn rework_of(&self, decision: &Value) -> Result<Option<Value>> {
        let (Some(run), Some(sent_back)) = (
            decision["instance_id"].as_str(),
            decision["execution_id"].as_str(),
        ) else {
            return Ok(None);
        };
        let stored = one(self.store.as_ref(), "governance", run)?;
        if stored.value.is_none() {
            return Ok(None);
        }
        let steps = restored(self, &stored)?.data["steps"].take();
        for step in steps.as_array().into_iter().flatten() {
            let mut round = step.clone();
            let mut seen = BTreeSet::new();
            loop {
                let rework = &round["rework"];
                let earlier = rework["previous_execution_id"].as_str();
                if earlier == Some(sent_back) {
                    return Ok(Some(rework.clone()));
                }
                let Some(earlier) = earlier.map(str::to_owned) else {
                    break;
                };
                let kept = one(self.store.as_ref(), "workflow_history_source", &earlier)?;
                if !seen.insert(earlier) || kept.value.is_none() {
                    break;
                }
                round = restored(self, &kept)?.data;
            }
        }
        Ok(None)
    }

    /// Whether the quoted words stand in the evidence or configuration the citation names.
    pub(super) fn cited(
        &self,
        project: &str,
        bundle: &Value,
        source: &str,
        quote: &str,
    ) -> Result<bool> {
        let quote = squeeze(quote);
        if quote.is_empty() {
            return Ok(false);
        }
        let given: Vec<&Value> = ["evidence", "rules", "related", "others"]
            .iter()
            .filter_map(|part| bundle[*part].as_array())
            .flatten()
            .chain([&bundle["step"], &bundle["tool"], &bundle["session"]])
            .filter(|item| item["source"] == source || item["record"] == source)
            .collect();
        // A quotation may be the words themselves or a piece of the JSON they stand in.
        let holds = |value: &Value| {
            squeeze(&text_of(value)).contains(&quote)
                || squeeze(&value.to_string()).contains(&quote)
        };
        if given.into_iter().any(holds) {
            return Ok(true);
        }
        let snapshot = self.store.configuration_snapshot()?;
        Ok(snapshot.state.configuration(source).is_ok_and(|row| {
            configuration_visible(&snapshot.state, row, Some(project)) && holds(&row.data)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_and_what_may_be_customer_content_goes() {
        assert_eq!(
            plain("字段 \"data.file\" 的值“张三的合同”不符，编号 20260137 见 a.b@example.com"),
            "字段 \"data.file\" 的值“…”不符，编号 … 见 …"
        );
        assert_eq!(
            plain("[R9] 需要 3 项，ocr.local/1"),
            "[R9] 需要 3 项，ocr.local/1"
        );
        assert_eq!(plain("缺少引号 ' 的一半"), "缺少引号 ' 的一半");
        assert_eq!(
            plain("密钥 sk-proj-a1B2c3D4e5F6g7H8i9J0k 与 \"a1B2c3D4e5F6g7H8i9J0k\" 无效"),
            "密钥 … 与 \"…\" 无效"
        );
    }

    #[test]
    fn work_sent_back_carries_what_the_review_said() {
        let told = sent_back(
            &json!({"reason":"M06 退回","assessment":{"policy":"definition_review",
            "target":"producer_step","acceptance_requirements":"逐项核验 M06",
            "assessment":"报告原文：M06「试装场景未提供该检查路径，样例写的是“甲方 合同”」"}}),
        );
        assert_eq!(
            told["findings"],
            "报告原文：M06 试装场景未提供该检查路径，样例写的是“…” "
        );
        assert_eq!(told["wanted"], "逐项核验 M06");
        assert_eq!(told["target"], "producer_step");
    }

    #[test]
    fn arguments_are_told_by_shape_without_their_content() {
        let shown = outline(
            &json!({"engine":"ocr.local/1","password":"abc","note":"请核对客户资料",
            "files":[{"id":"m1"},{"id":"m2"}]}),
        );
        assert_eq!(
            shown,
            json!({"engine":"ocr.local/1","password":"…","note":"文本（7 字）",
                "files":{"items":2,"first":{"id":"m1"}}})
        );
        assert_eq!(
            outline(
                &json!({"api_key":"abc","Cookie":"s","tel":13800001234_u64,"rows":12,
                "ref":"a1B2c3D4e5F6g7H8i9J0k","tool":"builtin-tool-material-process:3"})
            ),
            json!({"api_key":"…","Cookie":"…","tel":"…","rows":12,
                "ref":"文本（21 字）","tool":"builtin-tool-material-process:3"})
        );
    }

    #[test]
    fn a_report_appended_to_an_error_keeps_its_structure_and_loses_customer_words() {
        let shown = error(&json!({"code":"blocked",
            "message":"规范结构检查未通过: {\"port\":\"result\",\"found\":\"值「甲方 合同」不符\"}"}));
        assert_eq!(shown["message"], "规范结构检查未通过: ");
        assert_eq!(
            shown["report"],
            json!({"port":"result","found":"值「…」不符"})
        );
    }

    #[test]
    fn a_repaired_step_is_judged_by_the_attempt_that_failed() {
        let at = |status: &str, finished: u64, failure: Value| {
            json!({"id":"e1","step":"verify","status":status,"finished":finished,
                "workflow_instance_id":"w1","failure":failure})
        };
        let failed = at(
            "failed",
            7,
            json!({"code":"blocked","message":"多一个字段"}),
        );
        let signal = signals::step(&failed).unwrap();
        assert!(tells(&signal, &failed));
        // The same row after the repair, and a later failure of the same execution.
        assert!(!tells(&signal, &at("completed", 9, Value::Null)));
        assert!(!tells(
            &signal,
            &at("failed", 9, json!({"code":"timeout","message":""}))
        ));
    }

    #[test]
    fn an_excerpt_never_carries_the_message_of_a_customer() {
        let facts = excerpt(
            "platform_call",
            &json!({"handler":"material.process","status":"failed",
                "error":{"code":"blocked","message":"文件「合同 甲方.pdf」不可用"},
                "request":{"arguments":{"title":"甲方 合同"}},"receipt":{"text":"原文"}}),
        );
        assert!(!facts.to_string().contains("甲方") && !facts.to_string().contains("原文"));
    }
}
