//! 办结时一起提交的业务写入（`complete.state`）。开发 Host 与集群用同一套核对、回执和提交点规则。
//!
//! 集群把写入和办结放在一个 PostgreSQL 事务里，不需要中间状态。开发 Host 的请求账本和项目业务
//! 对象在两个 SQLite 文件里，没有共同的事务：账本先记下提交点（`completing`），项目库再一次写入
//! 全部对象，最后账本办结。提交点之后到达的取消只登记，写入确定没有生效时才执行。
use super::*;

/// 一项写入，授权与单独的 `state_put` 相同：契约声明的同一个操作、同一个对象类型。
#[derive(Debug, Clone, Copy)]
pub struct Write<'a> {
    pub operation: &'a str,
    pub key: &'a str,
    pub type_ref: &'a str,
    pub data: &'a Value,
    pub expected: u64,
}

const FIELDS: [&str; 4] = ["operation", "key", "data", "expected_revision"];
const MARK: &str = "completing";

fn listed(effect: &Value) -> Result<&[Value]> {
    let items = match &effect["state"] {
        Value::Null => &[],
        Value::Array(items) => items.as_slice(),
        _ => return Err(protocol("complete.state 须为数组".into())),
    };
    if effect.get("on_conflict").is_some_and(|v| v != "receipt") {
        return Err(protocol("complete.on_conflict 只能是 receipt".into()));
    }
    Ok(items)
}

fn write<'a>(contract: &'a Value, item: &'a Value, at: usize) -> Result<Write<'a>> {
    let refuse = |what: &str| protocol(format!("complete.state 第 {} 项{what}", at + 1));
    let fields = item.as_object().ok_or_else(|| refuse("须为对象"))?;
    if let Some(name) = fields.keys().find(|name| !FIELDS.contains(&name.as_str())) {
        return Err(refuse(&format!("不接受字段 {name}")));
    }
    let operation = item["operation"]
        .as_str()
        .filter(|name| !name.is_empty() && contract["operations"][name].is_object())
        .ok_or_else(|| {
            err(
                "undeclared_operation",
                "complete.state 用到契约没有声明的业务操作，请由包作者修正契约",
            )
        })?;
    let rule = &contract["operations"][operation];
    if rule["effect"] != "state_put" || rule["target"] != "domain.entity.put" {
        return Err(refuse(&format!(
            "的 {operation} 不是写入业务状态的操作（state_put，command/domain.entity.put）"
        )));
    }
    let key = item["key"]
        .as_str()
        .filter(|key| !key.trim().is_empty() && key.chars().count() <= 128)
        .ok_or_else(|| refuse("需要 1 至 128 个字符的 key"))?;
    if !item["data"].is_object() {
        return Err(refuse("的 data 须为对象"));
    }
    let expected = item["expected_revision"]
        .as_u64()
        .ok_or_else(|| refuse("需要 expected_revision"))?;
    Ok(Write {
        operation,
        key,
        type_ref: rule["fixed"]["type_ref"].as_str().unwrap_or_default(),
        data: &item["data"],
        expected,
    })
}

/// 办结要一起提交的写入，没有写 `state` 时为空。不核对修订是否仍然有效，那要在提交时看。
pub fn writes<'a>(contract: &'a Value, effect: &'a Value) -> Result<Vec<Write<'a>>> {
    if effect["kind"] != "complete" {
        return Ok(Vec::new());
    }
    let items = listed(effect)?;
    if !items.is_empty() && effect.get("publish_key").is_some() {
        // 发布版本变化时请求会重新送签而不办结，写入却已经生效。
        return Err(protocol(
            "complete.state 不能和 publish_key 一起使用，发布签署的结果由平台登记版本".into(),
        ));
    }
    let writes: Vec<_> = items
        .iter()
        .enumerate()
        .map(|(at, item)| write(contract, item, at))
        .collect::<Result<_>>()?;
    let mut seen = std::collections::BTreeSet::new();
    match writes.iter().find(|write| !seen.insert(write.key)) {
        Some(twice) => Err(protocol(format!(
            "complete.state 重复写入 {}，同一个 key 只能写一次",
            twice.key
        ))),
        None => Ok(writes),
    }
}

/// 全部写入生效之后，随办结保存的回执。`revisions` 与写入的顺序相同。
pub fn written(writes: &[Write<'_>], revisions: &[u64]) -> Value {
    let rows = writes.iter().zip(revisions);
    json!({"state":rows
        .map(|(w, revision)| json!({"operation":w.operation,"key":w.key,"revision":revision}))
        .collect::<Vec<_>>()})
}

/// 至少一项写入的修订已变化，什么都没有写。处理器要求了回执时收到冲突的 key，可以重新计算后
/// 再次办结；没有要求时按 `revision_conflict` 结束，与单独的 `state_put` 相同。
pub fn conflicted(effect: &Value, writes: &[Write<'_>]) -> Result<Value> {
    if effect["on_conflict"] != "receipt" {
        return Err(err("revision_conflict", "领域对象修订已变化"));
    }
    Ok(json!({"conflict":true,"conflicts":writes
        .iter()
        .map(|w| json!({"operation":w.operation,"key":w.key}))
        .collect::<Vec<_>>()}))
}

/// 记下请求自己写过哪些业务状态，之后的清理据此辨认。
pub fn remember(r: &mut Value, writes: &[Write<'_>], revisions: &[u64]) {
    for (w, revision) in writes.iter().zip(revisions) {
        r["state_writes"][w.operation][w.key] = json!(revision);
    }
}

/// 请求已到提交点：写入可能已经生效，在核清之前不能取消、到期或失败。
pub fn committing(r: &Value) -> bool {
    r[MARK].is_object()
}

/// 提交点。宿主须在同一个账本事务里保存完整的步骤结果，重启后据此继续办结。
pub fn begin(r: &mut Value, command: &str, now: u64) {
    r[MARK] = json!({"command_id":command,"at":now});
}

/// 提交点之后到达的取消。返回是否第一次登记。
pub fn postpone(r: &mut Value, actor: &str, reason: &Value) -> bool {
    if !committing(r) || r[MARK]["cancel"].is_object() {
        return false;
    }
    r[MARK]["cancel"] = json!({"by":actor,"reason":reason});
    r["pending"] = json!(MARK);
    true
}

/// 提交点之后等着执行的取消。
pub fn cancel_waiting(r: &Value) -> bool {
    r[MARK]["cancel"].is_object()
}

/// 离开提交点：写入已经核清。返回期间登记的取消；写入生效时它已经来不及。
pub fn leave(r: &mut Value) -> Option<Value> {
    let mark = r.as_object_mut()?.remove(MARK)?;
    if r["pending"] == MARK {
        r["pending"] = Value::Null;
    }
    mark.get("cancel").cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contract() -> Value {
        json!({"operations":{
            "save":{"effect":"state_put","target":"domain.entity.put","fixed":{"type_ref":"demo.batch:1"}},
            "load":{"effect":"state_get","target":"query.domain.entity","fixed":{"type_ref":"demo.batch:1"}}}})
    }
    fn item(key: &str) -> Value {
        json!({"operation":"save","key":key,"data":{"n":1},"expected_revision":0})
    }
    fn complete(state: Value) -> Value {
        json!({"kind":"complete","files":[],"result":{},"state":state})
    }

    #[test]
    fn a_completion_lists_its_writes_and_an_ordinary_one_has_none() {
        let contract = contract();
        let effect = complete(json!([item("a"), item("b")]));
        let found = writes(&contract, &effect).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(
            (found[1].key, found[1].type_ref, found[1].expected),
            ("b", "demo.batch:1", 0)
        );
        for none in [
            json!({"kind":"complete","files":[],"result":{}}),
            complete(json!([])),
            json!({"kind":"continue"}),
        ] {
            assert!(writes(&contract, &none).unwrap().is_empty(), "{none}");
        }
    }

    #[test]
    fn a_write_needs_the_declared_operation_and_every_field() {
        let contract = contract();
        let code = |effect: &Value| writes(&contract, effect).unwrap_err().code;
        let with = |field: &str, value: Value| {
            let mut one = item("a");
            one[field] = value;
            complete(json!([one]))
        };
        assert_eq!(
            code(&with("operation", json!("other"))),
            "undeclared_operation"
        );
        for effect in [
            with("operation", json!("load")),
            with("key", json!(" ")),
            with("key", json!("长".repeat(129))),
            with("data", json!("text")),
            with("expected_revision", Value::Null),
            with("on_conflict", json!("receipt")),
            complete(json!([item("a"), item("a")])),
            complete(json!({"operation":"save"})),
        ] {
            assert_eq!(code(&effect), "domain_service_protocol", "{effect}");
        }
        for (field, value) in [
            ("publish_key", json!("daily")),
            ("on_conflict", json!("retry")),
        ] {
            let mut effect = complete(json!([item("a")]));
            effect[field] = value;
            assert_eq!(code(&effect), "domain_service_protocol", "{effect}");
        }
    }

    #[test]
    fn a_conflict_is_told_only_to_a_handler_that_asked_for_it() {
        let contract = contract();
        let mut effect = complete(json!([item("a"), item("b")]));
        let refused = {
            let found = writes(&contract, &effect).unwrap();
            conflicted(&effect, &found[1..]).unwrap_err()
        };
        assert_eq!(refused.code, "revision_conflict");
        effect["on_conflict"] = json!("receipt");
        let found = writes(&contract, &effect).unwrap();
        assert_eq!(
            conflicted(&effect, &found[1..]).unwrap(),
            json!({"conflict":true,"conflicts":[{"operation":"save","key":"b"}]})
        );
        assert_eq!(
            written(&found, &[1, 4]),
            json!({"state":[{"operation":"save","key":"a","revision":1},
                {"operation":"save","key":"b","revision":4}]})
        );
    }

    #[test]
    fn nothing_stops_a_request_between_the_commit_point_and_its_outcome() {
        let mut r = json!({"id":"r","status":"running","step":2,"pending":null});
        assert!(!postpone(&mut r, "user", &Value::Null));
        begin(&mut r, "cmd", 7);
        let held = r.clone();
        assert!(transition::cancel(&mut r, "user").unwrap().is_none());
        assert!(transition::expire(&mut r).is_none());
        assert_eq!(r, held);
        assert!(postpone(&mut r, "user", &json!("撤回")));
        assert!(!postpone(&mut r, "other", &Value::Null));
        assert_eq!(r["pending"], "completing");
        assert_eq!(leave(&mut r).unwrap(), json!({"by":"user","reason":"撤回"}));
        assert!(!committing(&r) && r["pending"].is_null());
        assert!(leave(&mut r).is_none());
        assert!(transition::cancel(&mut r, "user").unwrap().is_some());
        assert_eq!(r["status"], "cancelling");
    }
}
