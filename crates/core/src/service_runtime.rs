//! Portable service continuation. No workspace, credentials or process handles.
pub mod alerts;
mod awaiting;
pub mod capability;
pub mod children;
pub mod completion;
mod continuation;
pub mod deadline;
pub mod decision;
pub mod events;
pub mod failure;
pub mod handling;
#[cfg(feature = "planted-rules")]
pub mod planted;
pub mod policy;
pub mod provider;
pub mod replay;
pub mod tool;
pub mod transition;
pub mod turn;
pub use awaiting::progress;
pub use continuation::{ExecutionScope, Facts, Next, clear_wait, reduce, stands};
use devdesk_domain::{
    InvocationStep, ServiceFileReceipt, ServiceOperation, ServiceStepPlan, ServiceWait, require,
};
use devdesk_domain::{Result, configuration_hash as hash, err};
use serde_json::{Value, json};

fn identity(r: &Value) -> Result<InvocationStep> {
    Ok(InvocationStep {
        request_id: r["id"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or_else(invalid)?
            .into(),
        ordinal: r["step"].as_u64().ok_or_else(invalid)?,
    })
}

/// Evaluate only the persisted view and the declared action. A wait and its
/// subsequent check do not consume the handler's computation budget.
pub fn prepare(r: &Value, effect: &Value) -> Result<ServiceStepPlan> {
    capability::effect(&r["contract"], effect)?;
    children::group(effect)?;
    completion::writes(&r["contract"], effect)?;
    if !capability::declaration(&r["contract"]).is_null() && !decision::safe_fact(effect) {
        return Err(err("incompatible_checkpoint", "操作包含临时执行状态"));
    }
    let identity = identity(r)?;
    let idle = r["idle_steps"].as_u64().unwrap_or(0);
    require(
        identity.ordinal < u64::MAX && identity.ordinal.saturating_sub(idle) < 20000,
        "服务步骤超出限额",
    )?;
    let operation: ServiceOperation =
        serde_json::from_value(effect["kind"].clone()).map_err(|_| invalid())?;
    let wait = match operation {
        ServiceOperation::Interaction => Some(ServiceWait::Interaction),
        ServiceOperation::Wait => Some(ServiceWait::Timer {
            delay_ms: effect["seconds"].as_u64().unwrap_or(1).clamp(1, 600) * 1000,
            person: effect["person"] == true,
        }),
        _ => None,
    };
    Ok(ServiceStepPlan {
        identity,
        operation,
        command_id: command(r, effect["kind"].as_str().ok_or_else(invalid)?)?,
        wait,
    })
}

/// Host supplies an authoritative timestamp after acquiring the write lock.
pub fn schedule(r: &mut Value, plan: &ServiceStepPlan, now: u64) -> Result<u64> {
    require(identity(r)? == plan.identity, "等待步骤已过期")?;
    let Some(ServiceWait::Timer { delay_ms, person }) = plan.wait else {
        return Err(invalid());
    };
    let wake = now.checked_add(delay_ms).ok_or_else(invalid)?;
    r["person_wait"] = json!(person);
    r["idle_steps"] = json!(r["idle_steps"].as_u64().unwrap_or(0).saturating_add(2));
    r["wake_at"] = json!(wake);
    Ok(wake)
}

/// Only the trusted storage adapter supplies a reference after sealing bytes.
pub fn attach(r: &mut Value, receipt: ServiceFileReceipt) -> Result<()> {
    require(identity(r)? == receipt.identity, "文件回执与当前步骤不符")?;
    let file = receipt.reference;
    let id = file["file_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid)?;
    require(
        file["kind"] == "intermediate" && file["reference"].is_object(),
        "文件回执无效",
    )?;
    let files = r["files"].as_array_mut().ok_or_else(invalid)?;
    if let Some(existing) = files.iter().find(|f| f["file_id"] == id) {
        require(*existing == file, "文件回执与原引用冲突")?;
    } else {
        files.push(file);
    }
    Ok(())
}

/// Whether a file of the request is offered to whoever reads the request. What a step made for a
/// request that is being cancelled was never delivered: it stays in the project's record, and
/// nobody fetches it as the result.
pub fn offered(r: &Value, file: &Value) -> bool {
    file["kind"] != "intermediate"
        || !matches!(r["status"].as_str(), Some("cancelling" | "cancelled"))
}

/// Run only after the host's schema, authorization and publication gates.
pub fn complete(r: &mut Value, effect: &Value) -> Result<()> {
    let ids = outputs(r, effect)?;
    for f in r["files"].as_array_mut().ok_or_else(invalid)? {
        if ids.contains(&f["file_id"]) {
            f["kind"] = json!("final");
        }
    }
    r["status"] = json!("completed");
    r["result"] = effect["result"].clone();
    Ok(())
}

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

/// A handler can request a duration but never supplies the host clock.
pub fn stamp_question(prompt: &mut Value, now: u64) {
    if let Some(ttl) = prompt["ttl_seconds"].as_u64()
        && matches!(prompt["role"].as_str(), Some("requester" | "reviewer"))
    {
        prompt["expires_at"] = json!(now.saturating_add(ttl.clamp(1, 2592000) * 1000));
    }
}

/// The request waits for the answer to this question. The host names the question.
pub fn ask(r: &mut Value, prompt: &Value, id: &str, revision: u64, now: u64) {
    let mut prompt = prompt.clone();
    stamp_question(&mut prompt, now);
    prompt["interaction_id"] = json!(id);
    prompt["revision"] = json!(revision);
    r["status"] = json!("waiting_interaction");
    r["interaction"] = prompt;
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
    let actions = effect["actions"]
        .as_array()
        .filter(|items| !items.is_empty())
        .ok_or_else(|| protocol("interaction 效果必须带非空 actions 数组".into()))?;
    let mut seen = std::collections::BTreeSet::new();
    for item in actions {
        if !item
            .as_str()
            .is_some_and(|a| !a.trim().is_empty() && seen.insert(a))
        {
            return Err(protocol("交互动作应为互不重复的非空字符串".into()));
        }
    }
    if effect.get("ttl_seconds").is_some_and(|ttl| !ttl.is_u64()) {
        return Err(protocol("交互时限应为非负整数".into()));
    }
    let mut effect = effect.clone();
    effect
        .as_object_mut()
        .ok_or_else(invalid)?
        .remove("expires_at");
    if effect["schema"].is_null() {
        let declared = contract["interactions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| {
                item["role"] == role
                    && item["answer_schema"].is_object()
                    && item["actions"]
                        .as_array()
                        .is_none_or(|allowed| actions.iter().all(|a| allowed.contains(a)))
            });
        effect["schema"] = declared.map_or(Value::Null, |item| item["answer_schema"].clone());
    }
    if !effect["schema"].is_object() {
        return Err(protocol(format!(
            "interaction 效果必须带 schema（答复的 JSON Schema 对象）。契约的 interactions 没有为角色 {role} 声明 answer_schema，无法代为补上"
        )));
    }
    Ok(effect)
}

/// Who asked and when, for a service that keeps state across requests. Frozen on admission from
/// the authenticated owner, never taken from the input: a replay or an upgrade must not change
/// what the handler reads. The raw identity stays with the host.
pub fn requester_context(r: &Value, scope: &str) -> Option<Value> {
    let operations = r["contract"]["operations"].as_object()?;
    operations
        .values()
        .any(|op| matches!(op["effect"].as_str(), Some("state_get" | "state_put")))
        .then(|| {
            json!({
                "requester_id": hash(&("service-requester", scope, &r["owner"])),
                "created_at": r["created_at"]
            })
        })
}

pub fn input(r: &Value, ticket: &Value) -> Result<Value> {
    let id = r["id"].as_str().ok_or_else(invalid)?;
    let input_files = r["files"]
        .as_array()
        .ok_or_else(invalid)?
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
    let mut seen = std::collections::BTreeSet::new();
    for id in ids {
        if !id
            .as_str()
            .is_some_and(|key| !key.is_empty() && seen.insert(key))
        {
            return Err(protocol(
                "交付文件 ID 无效或重复，请使用本请求各次生成文件的 receipt.file_id".into(),
            ));
        }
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
    fn challenge_and_outputs_reject_ambiguous_handler_input() {
        let mut prompt = json!({"role":"reviewer","ttl_seconds":1,"expires_at":99999,"schema":{},"actions":["ok"]});
        let mut q = question(&json!({}), &json!("interactive"), &prompt).unwrap();
        assert!(q.get("expires_at").is_none());
        stamp_question(&mut q, 100);
        assert_eq!(q["expires_at"], 1100);
        for actions in [json!([]), json!([null]), json!(["ok", "ok"]), json!([" "])] {
            prompt["actions"] = actions;
            assert!(question(&json!({}), &json!("interactive"), &prompt).is_err());
        }
        let r = json!({"files":[{"file_id":"f","kind":"intermediate"}]});
        assert!(outputs(&r, &json!({"files":["f","f"]})).is_err());
    }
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

#[cfg(test)]
mod decisions {
    use super::*;

    #[test]
    fn file_reference_cannot_move_to_another_call_or_step() {
        let mut r = json!({"id":"a","step":0,"files":[]});
        let p = prepare(&r, &json!({"kind":"file"})).unwrap();
        let receipt = ServiceFileReceipt {
            identity: p.identity.clone(),
            reference: json!({"file_id":"f","kind":"intermediate","reference":{"sha256":"h"}}),
        };
        attach(&mut r, receipt.clone()).unwrap();
        attach(&mut r, receipt.clone()).unwrap();
        assert_eq!(r["files"].as_array().unwrap().len(), 1);
        let mut other = receipt.clone();
        other.reference["reference"]["sha256"] = json!("different");
        assert!(attach(&mut r, other).is_err());
        for mut stale in [
            json!({"id":"b","step":0,"files":[]}),
            json!({"id":"a","step":1,"files":[]}),
        ] {
            assert!(attach(&mut stale, receipt.clone()).is_err());
            assert_eq!(stale["files"], json!([]));
        }
        r["step"] = json!(1);
        let before = r.clone();
        assert!(complete(&mut r, &json!({"files":["f","foreign"]})).is_err());
        assert_eq!(r, before);
        complete(&mut r, &json!({"files":["f"],"result":{"ok":true}})).unwrap();
        assert_eq!(r["files"][0]["kind"], "final");
        assert_eq!(r["status"], "completed");
    }

    #[test]
    fn waiting_and_rechecking_have_the_same_fuel_on_both_hosts() {
        let mut r = json!({"id":"a","step":19999,"idle_steps":0});
        let p = prepare(&r, &json!({"kind":"wait","seconds":800,"person":true})).unwrap();
        assert_eq!(schedule(&mut r, &p, 1000).unwrap(), 601000);
        assert_eq!(r["person_wait"], true);
        r["step"] = json!(20001);
        assert!(schedule(&mut r, &p, 1).is_err());
        assert!(prepare(&r, &json!({"kind":"continue"})).is_ok());
        r["step"] = json!(20002);
        assert!(prepare(&r, &json!({"kind":"continue"})).is_err());
        assert!(input(&r, &Value::Null).is_err());
    }
}
