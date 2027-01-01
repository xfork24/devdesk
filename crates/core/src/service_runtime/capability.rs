//! A signed service may opt into execution contract v1. The catalog is made
//! from the package, never from an assertion supplied by a remote caller.
//! The target supplies only an upper bound; the intersection is checked again
//! at the last point before execution.
use super::*;
use devdesk_domain::Error;
use std::collections::{BTreeMap, BTreeSet};

pub fn declaration(contract: &Value) -> &Value {
    &contract["resources"]["execution_v1"]
}
fn failure(service: &Value, path: &[String], operation: &str, reason: &str) -> Error {
    denied(vec![fault(service, path, operation, reason)])
}
fn fault(service: &Value, path: &[String], operation: &str, reason: &str) -> Value {
    json!({"contract_version":1,"service":service["id"],"version":service["version"],
        "path":path,"operation":operation,"reason":reason})
}
/// One answer for everything that is missing: the first fault, and the others beside it.
fn denied(mut faults: Vec<Value>) -> Error {
    let mut first = faults.remove(0);
    if !faults.is_empty() {
        first["also"] = json!(faults);
    }
    err("capability_denied", first.to_string())
}
fn includes(list: &Value, name: &str) -> bool {
    list.as_array().is_some_and(|a| a.iter().any(|v| v == name))
}
fn own(contract: &Value, path: &[String], faults: &mut Vec<Value>) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    let d = declaration(contract);
    let fail = |op: &str, reason: &str| failure(contract, path, op, reason);
    let lacks = |op: &str, reason: &str| fault(contract, path, op, reason);
    let handler = contract["handler"]
        .as_str()
        .ok_or_else(|| fail("handler", "missing_handler"))?;
    out.insert(format!("handler:{handler}"));
    if !d.is_null() {
        require(d.is_object(), "执行声明须为对象")?;
        if d["version"] != 1 || !d["effects"].as_array().is_some_and(|a| !a.is_empty()) {
            return Err(fail("effects", "explicit_allowlist_required"));
        }
        for k in d.as_object().unwrap().keys() {
            if !matches!(
                k.as_str(),
                "version"
                    | "effects"
                    | "roles"
                    | "skills"
                    | "models"
                    | "tools"
                    | "agents"
                    | "capabilities"
                    | "max_quorum"
                    | "provider_requirements"
                    | "external_services"
            ) {
                faults.push(lacks(k, "unknown_requirement"));
            }
        }
        for key in [
            "effects",
            "roles",
            "skills",
            "models",
            "tools",
            "agents",
            "capabilities",
        ] {
            if let Some(values) = d.get(key) {
                let values = values
                    .as_array()
                    .filter(|items| items.len() <= 128)
                    .ok_or_else(|| fail(key, "invalid_allowlist"))?;
                for item in values {
                    let name = item
                        .as_str()
                        .filter(|n| {
                            !n.is_empty() && n.len() <= 180 && !n.contains(['*', '\\', '\n'])
                        })
                        .ok_or_else(|| fail(key, "invalid_member"))?;
                    if key == "effects"
                        && serde_json::from_value::<ServiceOperation>(item.clone()).is_err()
                    {
                        faults.push(lacks(name, "unknown_effect"));
                    }
                    out.insert(format!("{key}:{name}"));
                }
            }
        }
        if let Some(q) = d.get("max_quorum") {
            let max = q
                .as_u64()
                .filter(|v| (1..=25).contains(v))
                .ok_or_else(|| fail("quorum", "invalid_threshold"))?;
            out.insert(format!("quorum:{max}"));
        }
        if let Some(items) = d.get("provider_requirements") {
            for (op, spec) in items
                .as_object()
                .ok_or_else(|| fail("provider_requirements", "invalid_requirements"))?
            {
                let cap = spec["contract"]
                    .as_str()
                    .ok_or_else(|| fail(op, "missing_provider_contract"))?;
                if !includes(&d["capabilities"], cap) {
                    faults.push(lacks(op, "undeclared_provider_contract"));
                }
                out.insert(format!("provider:{op}:{cap}"));
            }
        }
    }
    for gate in contract["interactions"].as_array().into_iter().flatten() {
        if let Some(role) = gate["role"].as_str() {
            out.insert(format!("interaction:{role}"));
            if !d.is_null()
                && !gate["actions"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty() && a.iter().all(Value::is_string))
            {
                faults.push(lacks(role, "missing_allowed_actions"));
            }
            for action in gate["actions"].as_array().into_iter().flatten() {
                if let Some(name) = action.as_str() {
                    out.insert(format!("interaction:{role}:{name}"));
                }
            }
        }
    }
    for operation in contract["materials"].as_array().into_iter().flatten() {
        if let Some(op) = operation.as_str() {
            out.insert(format!("material:{op}"));
        }
    }
    for (name, op) in contract["operations"].as_object().into_iter().flatten() {
        let target = op["target"]
            .as_str()
            .ok_or_else(|| fail(name, "missing_target"))?;
        let kind = op["effect"].as_str().unwrap_or("query");
        out.insert(format!("operation:{name}:{kind}:{target}"));
        if !d.is_null() && target == "workflow.step.dispatch" {
            if !op["input_schema"].is_object()
                || op["kind"] != "command"
                || ["agents", "roles", "models"]
                    .iter()
                    .any(|key| !d[*key].as_array().is_some_and(|a| !a.is_empty()))
            {
                faults.push(lacks(name, "missing_workflow_requirements"));
                continue;
            }
            for field in ["role", "spec"] {
                let resource = op["fixed"][field]
                    .as_str()
                    .ok_or_else(|| fail(name, "dynamic_workflow_binding"))?;
                if !d.is_null()
                    && ((field == "role" && !includes(&d["roles"], resource))
                        || (field == "spec" && !contract["resources"][resource].is_object()))
                {
                    faults.push(lacks(name, "undeclared_workflow_binding"));
                }
                out.insert(format!("{field}:{resource}"));
            }
        }
        if !d.is_null() && !production_operation(op) {
            faults.push(lacks(name, "host_operation_forbidden"));
        }
    }
    for (name, op) in contract["transactions"].as_object().into_iter().flatten() {
        if !d.is_null() && crate::service_binding::declaration(contract, name).is_err() {
            faults.push(lacks(name, "invalid_transaction"));
        }
        out.insert(format!(
            "transaction:{name}:{}",
            op["target"].as_str().unwrap_or("")
        ));
    }
    Ok(out)
}

/// The path is retained in each item so denial is actionable without decoding
/// implementation-specific logs. A cycle, public child or unknown target is
/// rejected before attempting to instantiate a handler.
pub fn inventory(services: &[Value], root: &Value) -> Result<Value> {
    let strict = !declaration(root).is_null();
    let mut pending = vec![(root, Vec::<String>::new())];
    let mut rows = BTreeMap::new();
    let mut faults = vec![];
    while let Some((s, mut path)) = pending.pop() {
        let id = s["id"].as_str().ok_or_else(invalid)?;
        let key = format!("{id}@{}", s["version"]);
        if path.contains(&key) || path.len() >= 8 || rows.len() >= 256 {
            return Err(failure(s, &path, id, "dependency_cycle_or_limit"));
        }
        path.push(key.clone());
        if strict && declaration(s).is_null() {
            faults.push(fault(s, &path, id, "unsigned_dynamic_dependency"));
        }
        let mut permissions = own(s, &path, &mut faults)?;
        if strict
            && path.len() > 1
            && declaration(s)["effects"]
                .as_array()
                .is_some_and(|a| !a.iter().all(children::private::may))
        {
            faults.push(fault(s, &path, "effects", "unsupported_nested_effect"));
        }
        for dep in s["dependencies"].as_array().into_iter().flatten() {
            let name = dep["service"]
                .as_str()
                .ok_or_else(|| failure(s, &path, "dependency", "invalid_name"))?;
            permissions.insert(format!("dependency:{name}@{}", dep["version"]));
            if let Some(child) = services.iter().find(|c| {
                c["id"] == dep["service"] && c["version"] == dep["version"] && c["internal"] == true
            }) {
                pending.push((child, path.clone()))
            } else if strict {
                if path.len() != 1 || declaration(s)["external_services"][name] != dep["version"] {
                    faults.push(fault(s, &path, name, "not_private_or_cross_package"));
                    continue;
                }
                permissions.insert(format!("external:{name}@{}", dep["version"]));
            }
        }
        rows.insert(path.join("/"),json!({"service":s["id"],"version":s["version"],"path":path,"digest":hash(s),"needs":permissions}));
    }
    if !faults.is_empty() {
        return Err(denied(faults));
    }
    Ok(
        json!({"version":1,"service":root["id"],"contract_version":root["version"],"explicit":strict,"services":rows}),
    )
}

pub fn authorize(manifest: &Value, snapshot: &Value, now: u64) -> Result<()> {
    if snapshot.is_null() && manifest["explicit"] != true {
        return Ok(());
    }
    if snapshot["version"] != 1
        || !snapshot["source"].as_str().is_some_and(|s| !s.is_empty())
        || !snapshot["expires_at"].as_u64().is_some_and(|t| t > now)
        || snapshot["revoked"] == true
        || manifest["explicit"] != true
        || ["grants", "deny"].iter().any(|key| {
            snapshot
                .get(*key)
                .is_some_and(|v| !v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
        })
    {
        return Err(err("capability_denied",json!({"service":manifest["service"],"contract_version":manifest["contract_version"],
            "path":[manifest["service"]],"operation":"preflight","reason":"expired_or_missing_snapshot_or_declaration"}).to_string()));
    }
    let mut faults = vec![];
    for row in manifest["services"]
        .as_object()
        .ok_or_else(invalid)?
        .values()
    {
        for name in row["needs"].as_array().ok_or_else(invalid)? {
            let name = name.as_str().ok_or_else(invalid)?;
            if !includes(&snapshot["grants"], name) || includes(&snapshot["deny"], name) {
                faults.push(
                    json!({"service":row["service"],"version":row["version"],"contract_version":1,
                    "path":row["path"],"operation":name,"reason":"missing_or_revoked_grant"}),
                );
            }
        }
    }
    if faults.is_empty() {
        Ok(())
    } else {
        Err(denied(faults))
    }
}

/// Capabilities of a production service, independent of installation grants.
pub fn production_operation(op: &Value) -> bool {
    matches!(
        (op["target"].as_str(), op["effect"].as_str()),
        (Some("workflow.step.dispatch"), Some("workflow"))
            | (Some("domain.entity.put"), Some("state_put"))
            | (Some("query.domain.entity"), Some("state_get"))
    )
}

pub fn production_role(contract: &Value, role: &str) -> bool {
    matches!(role, "requester" | "reviewer")
        || (role == "approver" && !declaration(contract).is_null())
}

/// Handler choices that cannot be known from the manifest. Check before preparing work.
pub fn production_effect(contract: &Value, e: &Value) -> Result<()> {
    match e["kind"].as_str() {
        Some("workflow" | "business") => {
            let op = &contract["operations"][e["operation"].as_str().unwrap_or("")];
            if !production_operation(op)
                || (e["kind"] == "workflow") != (op["effect"] == "workflow")
            {
                return Err(err(
                    "unsupported_operation",
                    "请按生产契约选择岗位轮次或状态读写",
                ));
            }
        }
        Some("interaction") => {
            let role = e["role"].as_str().unwrap_or("");
            let valid = if role == "approver" {
                e["quorum"].as_u64().is_some_and(|v| (1..=25).contains(&v))
            } else {
                e.get("quorum").is_none()
            };
            if !valid || !production_role(contract, role) || e.get("publish_key").is_some() {
                return Err(err(
                    "unsupported_gate",
                    "生产审批角色、会签数或发布条件不受支持",
                ));
            }
        }
        Some("complete") if e.get("publish_key").is_some() => {
            return Err(err("unsupported_gate", "生产不接受项目发布签署"));
        }
        Some("wait") if matches!(e["until"].as_str(), Some("workflow" | "delegation")) => {
            return Err(err("unsupported_effect", "项目工作流等待仅适用于开发 Host"));
        }
        _ => {}
    }
    Ok(())
}

pub fn effect(contract: &Value, e: &Value) -> Result<()> {
    if e["kind"] == "business"
        && !e["operation"]
            .as_str()
            .is_some_and(|name| !name.is_empty() && contract["operations"][name].is_object())
    {
        return Err(err(
            "undeclared_operation",
            "服务未声明该业务操作，请由包作者修正契约",
        ));
    }
    let d = declaration(contract);
    if d.is_null() {
        return Ok(());
    }
    let kind = e["kind"].as_str().ok_or_else(invalid)?;
    let op = e["operation"].as_str().unwrap_or("");
    let allowed = match kind {
        "business" => matches!(
            contract["operations"][op]["effect"].as_str(),
            Some("state_get" | "state_put")
        ),
        "workflow" => contract["operations"][op]["effect"] == "workflow",
        "transaction" => contract["transactions"][op].is_object(),
        "material" => includes(&contract["materials"], op),
        "call" => {
            let known = |call: &Value| {
                contract["dependencies"].as_array().is_some_and(|a| {
                    a.iter()
                        .any(|v| v["service"] == call["service"] && v["version"] == call["version"])
                })
            };
            match e["calls"].as_array() {
                Some(calls) => calls.iter().all(known),
                None => known(e),
            }
        }
        "interaction" => {
            contract["interactions"].as_array().is_some_and(|a| {
                a.iter().any(|v| {
                    v["role"] == e["role"]
                        && e["actions"].as_array().is_some_and(|actions| {
                            !actions.is_empty()
                                && actions.iter().all(|action| {
                                    action.as_str().is_some_and(|x| includes(&v["actions"], x))
                                })
                        })
                        && v.get("answer_schema").is_none_or(|schema| {
                            e.get("schema").is_none_or(|value| value == schema)
                        })
                })
            }) && (if e["role"] == "approver" {
                e["quorum"] == d["max_quorum"] && e["quorum"].is_u64()
            } else {
                e.get("quorum").is_none()
            })
        }
        // Its writes need what the same writes as steps of their own need.
        "complete" => {
            completion::writes(contract, e)?.is_empty() || includes(&d["effects"], "business")
        }
        _ => true,
    };
    if !allowed || !includes(&d["effects"], kind) {
        return Err(failure(
            contract,
            &[contract["id"].to_string()],
            kind,
            "undeclared_effect",
        ));
    }
    Ok(())
}

pub fn agent(contract: &Value, role: &str, binding: &Value) -> Result<()> {
    let d = declaration(contract);
    if d.is_null() {
        return Ok(());
    }
    let yes = |k: &str, name: &Value| name.as_str().is_some_and(|n| includes(&d[k], n));
    if !includes(&d["roles"], role)
        || !yes("agents", &binding["principal"])
        || !yes("models", &binding["model"])
        || binding["tools"].as_object().is_some_and(|m| {
            m.iter().any(|(k, v)| {
                !includes(&d["tools"], k) || !matches!(v["kind"].as_str(), Some("atomic" | "input"))
            })
        })
        || d["tools"].as_array().is_some_and(|a| {
            a.iter()
                .any(|t| !binding["tools"][t.as_str().unwrap_or("")].is_object())
        })
    {
        return Err(failure(
            contract,
            &[contract["id"].to_string()],
            role,
            "unavailable_agent_model_or_tool",
        ));
    }
    Ok(())
}

/// Assemble the role from signed bindings. Host ports supply authentication,
/// candidate inventory, skill material and a validator, never alter the Spec.
pub fn round(
    r: &Value,
    e: &Value,
    binding: &Value,
    skill: Option<Value>,
    validate: impl FnOnce(&Value, &Value) -> Result<()>,
) -> Result<Value> {
    let contract = &r["contract"];
    let d = declaration(contract);
    let op = &contract["operations"][e["operation"].as_str().ok_or_else(invalid)?];
    require(
        op["kind"] == "command"
            && op["effect"] == "workflow"
            && op["target"] == "workflow.step.dispatch",
        "角色调度契约无效",
    )?;
    let role = op["fixed"]["role"].as_str().ok_or_else(invalid)?;
    let spec = &contract["resources"][op["fixed"]["spec"].as_str().ok_or_else(invalid)?];
    require(
        spec.is_object() && op["input_schema"].is_object(),
        "角色交付规则缺失",
    )?;
    agent(contract, role, binding)?;
    validate(&op["input_schema"], &e["input"])?;
    let key = command(r, "agent")?;
    let mut round = json!({"id":key,"turn":1,"discussion":[],"role":role,"binding":binding,"input":e["input"],"spec":spec});
    if let Some(skill) = skill {
        if skill["role"] != role
            || !d.is_null()
                && !skill["digest"]
                    .as_str()
                    .is_some_and(|id| includes(&d["skills"], id))
        {
            return Err(err("skill_scope_mismatch", "未声明此岗位技能"));
        }
        round["skill"] = skill;
    } else if d["skills"].as_array().is_some_and(|a| !a.is_empty()) {
        return Err(err("skill_scope_mismatch", "缺少岗位技能"));
    }
    Ok(round)
}

pub fn delivery(
    round: &Value,
    value: &Value,
    validate: impl FnOnce(&Value, &Value) -> Result<()>,
) -> Result<Value> {
    let refused = |why: String| err("delivery_rejected", format!("未满足岗位交付契约：{why}"));
    if !round["spec"].is_object() {
        return Err(refused("岗位没有交付规则".into()));
    }
    if value.to_string().len() > 65536 {
        return Err(refused("交付超过 65536 字节".into()));
    }
    validate(&round["spec"], value).map_err(|error| refused(error.message))?;
    Ok(json!({"round_id":round["id"],"delivery":value}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approval_limits_and_scope_can_only_narrow() {
        let mut contract = json!({"id":"one","version":1,"handler":"h","interactions":[{"role":"approver","actions":["approve","veto"]}],
            "resources":{"execution_v1":{"version":1,"effects":["interaction"],"max_quorum":2}}});
        let several = json!({"id":"p","version":1,"dependencies":[{"service":"a","version":1}],
            "resources":{"execution_v1":{"version":1,"effects":["call"]}}});
        let list = |service: &str| json!({"kind":"call","calls":[{"service":"a","version":1},{"service":service,"version":1}]});
        effect(&several, &list("a")).unwrap();
        assert!(effect(&several, &list("b")).is_err());
        let mut e =
            json!({"kind":"interaction","role":"approver","actions":["approve"],"quorum":2});
        effect(&contract, &e).unwrap();
        for q in [Value::Null, json!(1), json!(3)] {
            e["quorum"] = q;
            assert!(effect(&contract, &e).is_err());
        }
        e["quorum"] = json!(2);
        e["actions"] = json!(["pass"]);
        assert!(effect(&contract, &e).is_err());
        contract["operations"] = json!({"start":{"target":"project.create"}});
        assert!(
            inventory(&[], &contract)
                .unwrap_err()
                .message
                .contains("host_operation_forbidden")
        );
    }
    #[test]
    fn every_missing_ability_is_in_one_answer() {
        let contract = json!({"id":"one","version":1,"handler":"h",
            "dependencies":[{"service":"remote","version":1}],
            "operations":{"start":{"target":"project.create"},"send":{"target":"conversation.send"}},
            "resources":{"execution_v1":{"version":1,"effects":["business","teleport"]}}});
        let said = inventory(&[], &contract).unwrap_err().message;
        let said: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(said["reason"], "unknown_effect");
        let also: Vec<_> = said["also"].as_array().unwrap().iter().collect();
        let named = |op: &str| also.iter().any(|fault| fault["operation"] == op);
        assert!(also.len() == 3 && named("start") && named("send") && named("remote"));
        let manifest = json!({"explicit":true,"services":{"one@1":{"service":"one","version":1,
            "path":["one@1"],"needs":["a","b","c"]}}});
        let snapshot = json!({"version":1,"source":"s","expires_at":9,"grants":["b"]});
        let said = authorize(&manifest, &snapshot, 1).unwrap_err().message;
        let said: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(
            (&said["operation"], &said["also"][0]["operation"]),
            (&json!("a"), &json!("c"))
        );
    }
    #[test]
    fn unsupported_private_egress_and_cross_package_denied_before_start() {
        let root = json!({"id":"outer","version":1,"handler":"start","dependencies":[{"service":"private","version":1}],"resources":{"execution_v1":{"version":1,"effects":["call"]}}});
        let mut child = json!({"id":"private","handler":"hidden","version":1,"internal":true,"resources":{"execution_v1":{"version":1,"effects":["material"]}}});
        assert!(
            inventory(&[], &root)
                .unwrap_err()
                .message
                .contains("not_private_or_cross_package")
        );
        let fail = inventory(std::slice::from_ref(&child), &root).unwrap_err();
        assert!(
            fail.message.contains("unsupported_nested_effect")
                && fail.message.contains("outer@1")
                && fail.message.contains("private@1")
        );
        child["resources"]["execution_v1"]["effects"] = json!(["fail", "cancel_call"]);
        inventory(std::slice::from_ref(&child), &root).unwrap();
        child["resources"]["execution_v1"]["effects"] = json!(["complete"]);
        let mut escape = child.clone();
        escape["dependencies"] = json!([{"service":"remote","version":1}]);
        escape["resources"]["execution_v1"] =
            json!({"version":1,"effects":["call"],"external_services":{"remote":1}});
        assert!(
            inventory(&[escape], &root)
                .unwrap_err()
                .message
                .contains("not_private_or_cross_package")
        );
        let manifest = inventory(&[child], &root).unwrap();
        let mut snapshot = json!({"version":1,"source":"deployment","expires_at":110,"grants":["handler:start","effects:call","dependency:private@1","handler:hidden","effects:complete"]});
        authorize(&manifest, &snapshot, 109).unwrap();
        assert!(authorize(&manifest, &snapshot, 110).is_err());
        snapshot["deny"] = json!(["handler:hidden"]);
        assert!(
            authorize(&manifest, &snapshot, 109)
                .unwrap_err()
                .message
                .contains("private@1")
        );
    }

    #[test]
    fn production_gate_is_checked_before_any_work_is_staged() {
        let s = json!({"resources":{"execution_v1":{"version":1}},"operations":{
        "project":{"target":"domain.workflow.start","effect":"workflow"},
        "read":{"target":"query.domain.entity","effect":"state_get"}}});
        for e in [
            json!({"kind":"workflow","operation":"project"}),
            json!({"kind":"workflow","operation":"read"}),
            json!({"kind":"wait","until":"workflow"}),
            json!({"kind":"complete","publish_key":"x"}),
            json!({"kind":"interaction","role":"reviewer","quorum":1}),
            json!({"kind":"interaction","role":"approver","quorum":26}),
            json!({"kind":"interaction","role":"release_approver"}),
        ] {
            assert!(production_effect(&s, &e).is_err(), "{e}");
        }
        for e in [
            json!({"kind":"business","operation":"read"}),
            json!({"kind":"interaction","role":"reviewer"}),
            json!({"kind":"interaction","role":"approver","quorum":25}),
        ] {
            production_effect(&s, &e).unwrap();
        }
    }
}
