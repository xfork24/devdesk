//! A reply that carries the finished work in a defective wrapper goes back to the session
//! that wrote it. The request quotes the diagnostic and the place, and asks for the
//! defective part only; the rest is taken from the reply already on record.
use super::repair_attempts::repair_attempt_id;
use crate::{
    governance::record,
    platform_facts::one,
    workflow_commits::WorkflowCommit,
    workflow_resources::{WorkflowResources, version},
    *,
};

/// Marks an attempt the platform asked for because of a defective reply.
pub(crate) const PHASE: &str = "output";
const EXCERPT_CHARS: usize = 60;

fn unescape(token: &str) -> String {
    token.replace("~1", "/").replace("~0", "~")
}

/// Where the reply breaks, quoted from the reply itself.
fn defect_position(raw: &str, message: &str) -> String {
    if let Some(port) = message
        .strip_prefix("outputs 下出现未声明端口 \"")
        .and_then(|rest| rest.split('"').next())
    {
        return format!("位置 /outputs/{port}");
    }
    let number = |name: &str| {
        let rest = &message[message.rfind(name)? + name.len()..];
        rest.trim_start()
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse::<usize>()
            .ok()
    };
    if let (Some(line), Some(column)) = (number("line "), number("column "))
        && let Some(text) = raw.lines().nth(line.saturating_sub(1))
    {
        let chars = text.chars().collect::<Vec<_>>();
        let at = column.min(chars.len());
        let excerpt = chars
            [at.saturating_sub(EXCERPT_CHARS)..(at + EXCERPT_CHARS).min(chars.len())]
            .iter()
            .collect::<String>();
        return format!("位置第 {line} 行第 {column} 列，附近原文「{excerpt}」");
    }
    let head = raw.trim().chars().take(EXCERPT_CHARS).collect::<String>();
    let count = raw.trim().chars().count();
    let tail = raw
        .trim()
        .chars()
        .skip(count.saturating_sub(EXCERPT_CHARS))
        .collect::<String>();
    format!("回复共 {count} 字符，开头「{head}」，结尾「{tail}」")
}

/// The object a reply consists of, bare or in one code fence.
fn whole_object(raw: &str) -> Option<Value> {
    let text = raw.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .and_then(|body| body.strip_suffix("```"))
        .unwrap_or(text);
    serde_json::from_str::<Value>(text)
        .ok()
        .filter(Value::is_object)
}

fn put(target: &mut Value, pointer: &str, value: Value) -> Result<()> {
    let refused = || {
        err(
            "output_invalid",
            format!("repairs 的 path {pointer} 在上一轮回复中没有对应的父对象"),
        )
    };
    let tokens = pointer
        .strip_prefix('/')
        .ok_or_else(refused)?
        .split('/')
        .map(unescape)
        .collect::<Vec<_>>();
    let (last, parents) = tokens.split_last().ok_or_else(refused)?;
    let mut current = target;
    for token in parents {
        current = match current {
            Value::Object(fields) => fields.get_mut(token),
            Value::Array(items) => token.parse::<usize>().ok().and_then(|i| items.get_mut(i)),
            _ => None,
        }
        .ok_or_else(refused)?;
    }
    match current {
        Value::Object(fields) => {
            if value.is_null() {
                fields.remove(last);
            } else {
                fields.insert(last.clone(), value);
            }
            Ok(())
        }
        Value::Array(items) => {
            let index = last.parse::<usize>().map_err(|_| refused())?;
            *items.get_mut(index).ok_or_else(refused)? = value;
            Ok(())
        }
        _ => Err(refused()),
    }
}

/// Joins a repair reply with the reply it repairs. Returns what was reused, or `None`
/// when the repair stands on its own.
fn join(previous: Option<&Value>, reply: &Value, ports: &[&str]) -> Result<Option<(Value, Value)>> {
    if let Some(repairs) = reply["repairs"].as_array() {
        let mut joined = previous.cloned().ok_or_else(|| {
            err(
                "output_invalid",
                "上一轮回复不是完整的 JSON，不能只交 repairs。请重交完整封套，正文照抄上一轮",
            )
        })?;
        // A reply that left the wrapper out has no object to put a port into. That is the
        // defect the repair was asked for, and its path names the place.
        if !joined["outputs"].is_object()
            && repairs.iter().any(|repair| {
                repair["path"]
                    .as_str()
                    .is_some_and(|path| path.starts_with("/outputs/"))
            })
        {
            joined["outputs"] = json!({});
        }
        let mut paths = vec![];
        for repair in repairs {
            let path = repair["path"]
                .as_str()
                .ok_or_else(|| err("output_invalid", "repairs 每项都要写 path 和 value"))?;
            put(&mut joined, path, repair["value"].clone())?;
            paths.push(json!(path));
        }
        return Ok(Some((joined, json!({"patched":paths}))));
    }
    let (Some(previous), Some(outputs)) = (previous, reply["outputs"].as_object()) else {
        return Ok(None);
    };
    if reply["status"] != "completed" {
        return Ok(None);
    }
    let reused = ports
        .iter()
        .filter(|port| !outputs.contains_key(**port) && !previous["outputs"][**port].is_null())
        .collect::<Vec<_>>();
    if reused.is_empty() {
        return Ok(None);
    }
    let mut joined = reply.clone();
    for port in &reused {
        joined["outputs"][**port] = previous["outputs"][**port].clone();
    }
    Ok(Some((joined, json!({"reused_ports":reused}))))
}

impl Engine {
    /// Asks the original session to correct a reply it can correct without redoing work.
    /// `false` leaves the failure to the manager or a retry.
    pub(crate) fn request_output_repair(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        next: &mut StepExecution,
        error: &Error,
        raw: &str,
    ) -> Result<bool> {
        let failure = json!({"code":error.code,"message":error.message,"effect":"applied"});
        if resources.instance.paused
            || resources.instance.cancel_requested
            || super::repair_attempts::correction_scope(&failure).0 != "format"
        {
            return Ok(false);
        }
        let Some(session) = next.session_id.as_deref() else {
            return Ok(false);
        };
        let session = one(self.store.as_ref(), "session", session)?;
        if session
            .value
            .as_ref()
            .is_none_or(|row| matches!(row["status"].as_str(), Some("archived" | "closed")))
        {
            return Ok(false);
        }
        let position = defect_position(raw, &error.message);
        let diagnosis = format!("{}。{position}", error.message);
        // The action names this very defect, so meeting it again ends the repair.
        let action = format!("只修正交付封套：{diagnosis}");
        let request = json!({"origin":"output_repair","diagnosis":diagnosis,
            "instructions":"正文和已完成的工作有效，不要重做，不要再运行工具核验。上一轮回复是完整 JSON 时，只回一个对象 {\"repairs\":[{\"path\":\"/outputs/<端口>/<字段>\",\"value\":…}]}，路径以整个封套为根，value 为 null 表示删除该字段。上一轮不是完整 JSON 时，重交完整封套，正文照抄，outputs 可省略没有缺陷的端口。结论和证据保持原样，发现实质错误时如实说明。"});
        Ok(self
            .schedule_session_repair(commit, resources, next, &diagnosis, &action, PHASE, request)?
            .is_none())
    }

    /// The full envelope behind a repair reply, or `None` when this turn repaired nothing.
    pub(crate) fn complete_repair_reply(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        execution: &StepExecution,
        raw: &str,
    ) -> Result<Option<String>> {
        let attempt = one(
            self.store.as_ref(),
            "governance",
            &repair_attempt_id(execution),
        )?;
        let Some(data) = attempt.value.as_ref().map(|row| &row["data"]) else {
            return Ok(None);
        };
        if data["phase"] != PHASE && data["source_failure"]["code"] != "output_invalid" {
            return Ok(None);
        }
        commit.witness([version(&attempt)])?;
        let Some(source) = data["source_turn_id"].as_str() else {
            return Ok(None);
        };
        let reply = match whole_object(raw).filter(|reply| reply["repairs"].is_array()) {
            Some(reply) => reply,
            None => match crate::agent_output::agent_output_envelope(raw) {
                Ok(parsed) => parsed.value,
                Err(_) => return Ok(None),
            },
        };
        let observed = one(self.store.as_ref(), "workflow_turn_observation", source)?;
        commit.witness([version(&observed)])?;
        let previous = observed
            .value
            .as_ref()
            .and_then(|row| row["assistant"].as_str())
            .and_then(|text| crate::agent_output::agent_output_envelope(text).ok())
            .map(|parsed| parsed.value);
        let step = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|step| step.key == execution.step)
            .ok_or_else(|| err("storage", "原输出步骤定义缺失"))?;
        let ports = step.outputs.keys().map(String::as_str).collect::<Vec<_>>();
        let Some((mut joined, reused)) = join(previous.as_ref(), &reply, &ports)? else {
            return Ok(None);
        };
        // An undeclared port was the defect; the repair says where its content belongs.
        if let Some(outputs) = joined["outputs"].as_object_mut()
            && data["phase"] == PHASE
        {
            outputs.retain(|port, _| ports.contains(&port.as_str()));
        }
        let mut proof = record(
            "workflow_output_completion",
            execution.id.clone(),
            resources.record.scope.clone(),
            "补正与上一轮回复合并".into(),
            1,
            None,
            json!({"turn_id":execution.turn_id,"source_turn_id":source,"reuse":reused,
                "value_digest":configuration_hash(&joined)}),
            true,
        );
        proof.id = format!(
            "workflow-output-completion:{}:{}",
            execution.id, execution.sequence
        );
        commit.insert_record(&proof)?;
        Ok(Some(joined.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_position_quotes_the_reply() {
        let raw = "说明\n{\"status\":\"completed\",\"outputs\":{\"report\":{\"a\":1,,\"b\":2}}}";
        let place = defect_position(raw, "…封套: expected value at line 2 column 51");
        assert!(
            place.contains("第 2 行") && place.contains("\"a\":1,,"),
            "{place}"
        );
        assert_eq!(
            defect_position(raw, "outputs 下出现未声明端口 \"summary\"。请核对"),
            "位置 /outputs/summary"
        );
        assert!(defect_position(raw, "封套之外还有其他结构化结果或围栏").contains("开头「说明"));
    }

    #[test]
    fn a_patch_changes_only_the_named_field_and_keeps_the_rest() {
        let previous = json!({"status":"completed","outputs":{"report":{"checks":[{"passed":true}],"text":"长正文"},"stray":"摘要"}});
        let reply = json!({"repairs":[{"path":"/outputs/report/summary","value":"摘要"},
            {"path":"/outputs/stray","value":null},{"path":"/summary","value":"已完成"}]});
        let (joined, reuse) = join(Some(&previous), &reply, &["report"]).unwrap().unwrap();
        assert_eq!(joined["outputs"]["report"]["text"], "长正文");
        assert_eq!(joined["outputs"]["report"]["checks"][0]["passed"], true);
        assert_eq!(joined["outputs"]["report"]["summary"], "摘要");
        assert!(joined["outputs"].get("stray").is_none());
        assert_eq!(joined["summary"], "已完成");
        assert_eq!(reuse["patched"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn a_patch_supplies_the_wrapper_the_reply_left_out() {
        for previous in [
            json!({"status":"completed","summary":"已完成","checks":[]}),
            json!({"status":"completed","summary":"已完成","outputs":"见上文"}),
        ] {
            let reply = json!({"repairs":[{"path":"/outputs/report","value":{"passed":true}}]});
            let (joined, _) = join(Some(&previous), &reply, &["report"]).unwrap().unwrap();
            assert_eq!(joined["outputs"], json!({"report":{"passed":true}}));
            assert_eq!(joined["summary"], "已完成");
        }
    }

    #[test]
    fn a_full_reply_may_leave_out_ports_without_defects() {
        let previous = json!({"status":"completed","outputs":{"first":{"a":1},"second":{"b":1}}});
        let reply = json!({"status":"completed","summary":"改","outputs":{"second":{"b":2}}});
        let (joined, _) = join(Some(&previous), &reply, &["first", "second"])
            .unwrap()
            .unwrap();
        assert_eq!(joined["outputs"], json!({"first":{"a":1},"second":{"b":2}}));
        assert!(join(None, &reply, &["first"]).unwrap().is_none());
    }

    #[test]
    fn a_patch_without_a_readable_original_or_parent_is_refused() {
        let reply = json!({"repairs":[{"path":"/outputs/report/missing/deep","value":1}]});
        assert_eq!(join(None, &reply, &[]).unwrap_err().code, "output_invalid");
        let previous = json!({"outputs":{"report":{}}});
        assert!(
            join(Some(&previous), &reply, &[])
                .unwrap_err()
                .message
                .contains("/outputs/report/missing/deep")
        );
    }
}
