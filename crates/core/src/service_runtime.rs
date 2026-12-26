//! Portable service continuation. No workspace, credentials or process handles.
use devdesk_domain::{Result, configuration_hash as hash, err};
use serde_json::{Value, json};
use uuid::Uuid;
fn protocol(message: String) -> devdesk_domain::Error {
    err("domain_service_protocol", message)
}
fn invalid() -> devdesk_domain::Error {
    err("invalid_params", "服务参数无效")
}
pub fn command(r: &Value, kind: &str) -> Result<String> {
    let h = hash(&(&r["id"], &r["step"], kind));
    Uuid::parse_str(&h[..32])
        .map(|x| x.to_string())
        .map_err(|_| invalid())
}
pub fn exposed(f: &Value) -> Value {
    let mut reference = f["reference"].clone();
    reference["file_id"] = f["file_id"].clone();
    reference
}
pub fn settle(r: &mut Value, next: &Value) {
    r["state"] = next["state"].clone();
    for key in ["intent", "wake_at", "person_wait", "watch"] {
        r[key] = Value::Null;
    }
}

pub fn question(contract: &Value, mode: &Value, effect: &Value) -> Result<Value> {
    const ROLES: [&str; 5] = [
        "requester",
        "reviewer",
        "approver",
        "developer_authorizer",
        "release_approver",
    ];
    if mode != "interactive" {
        return Err(protocol(
            "本次请求的 mode 是 none，处理器不能返回 interaction 效果".into(),
        ));
    }
    let Some(role) = effect["role"].as_str().filter(|role| ROLES.contains(role)) else {
        return Err(protocol(format!(
            "interaction 效果的 role 只能是 {}，收到 {}",
            ROLES.join("、"),
            effect["role"]
        )));
    };
    if !effect["actions"].is_array() {
        return Err(protocol("interaction 效果必须带 actions 数组".into()));
    }
    let mut effect = effect.clone();
    if effect["schema"].is_null() {
        let declared = contract["interactions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["role"] == role && item["answer_schema"].is_object());
        effect["schema"] = declared.map_or(Value::Null, |item| item["answer_schema"].clone());
    }
    if !effect["schema"].is_object() {
        return Err(protocol(format!(
            "interaction 效果必须带 schema（答复的 JSON Schema 对象）。契约的 interactions 没有为角色 {role} 声明 answer_schema，无法代为补上"
        )));
    }
    Ok(effect)
}

pub fn input(r: &Value, ticket: &Value) -> Result<Value> {
    let id = r["id"].as_str().ok_or_else(invalid)?;
    let input_files = r["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "input")
        .map(exposed)
        .collect::<Vec<_>>();
    let mut input = json!({"delegation":ticket,"request_id":id,"mode":r["interaction_mode"],"input":r["input"],"files":input_files,"state":r["state"],"receipt":r["receipt"]});
    if let Some(context) = r.get("worker_context") {
        input["requester_id"] = context["requester_id"].clone();
        input["created_at"] = context["created_at"].clone();
    }
    Ok(input)
}

/// Validate file provenance before either transport publishes the result.
pub fn outputs<'a>(r: &Value, effect: &'a Value) -> Result<&'a [Value]> {
    let ids = effect["files"]
        .as_array()
        .ok_or_else(|| protocol("complete 效果必须带 files 数组（没有交付文件时写 []）".into()))?;
    for id in ids {
        let produced = r["files"].as_array().is_some_and(|files| {
            files
                .iter()
                .any(|f| f["file_id"] == *id && f["kind"] == "intermediate")
        });
        if !produced {
            let got: String = id.to_string().chars().take(120).collect();
            return Err(protocol(format!(
                "complete.files 只能列本请求生成的 file_id。材料操作直接用 receipt.output.file_id。自产文件先返回 \
                 {{kind:\"file\",name,content_base64}}（文本可用 content），\
                 下一步从 receipt.file_id 取得 id 再 complete；收到 {got}"
            )));
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restore_independent_request() {
        let mut a = json!({"id":"a","files":[],"step":3,"state":{"branch":0},"intent":{"key":1}});
        let b = json!({"id":"b","files":[],"step":3,"state":{"branch":1}});
        let before = input(&b, &Value::Null).unwrap();
        settle(&mut a, &json!({"state":{"branch":2}}));
        let restored: Value = serde_json::from_slice(&serde_json::to_vec(&a).unwrap()).unwrap();
        assert_eq!(
            input(&restored, &Value::Null).unwrap()["state"]["branch"],
            2
        );
        assert!(restored["intent"].is_null());
        assert_ne!(command(&a, "file").unwrap(), command(&b, "file").unwrap());
        assert_eq!(before, input(&b, &Value::Null).unwrap());
        assert!(outputs(&a, &json!({"files":["foreign"]})).is_err());
    }
}
