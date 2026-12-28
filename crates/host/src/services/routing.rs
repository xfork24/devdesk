//! A relay is a reference to the original live question, never an independent vote.
use super::*;
use requests::signer;

fn live(r: &Value, p: &Value) -> Result<()> {
    let i = &r["interaction"];
    if r["status"] != "waiting_interaction"
        || i["interaction_id"] != p["interaction_id"]
        || i["revision"] != p["revision"]
    {
        return Err(err("interaction_closed", "交互已关闭或版本已变化"));
    }
    if i["expires_at"].as_u64().is_some_and(|v| v <= now()) {
        return Err(err("interaction_expired", "待办已过期，不能继续签署"));
    }
    Ok(())
}

pub(super) fn route(
    tx: &Tx<'_>,
    w: &Workspace,
    r: &mut Value,
    c: &mut Value,
    e: &Value,
    edge: &Value,
) -> Result<()> {
    live(c, e)?;
    let i = &c["interaction"].clone();
    if e["kind"] == "answer" {
        runner::allowed(
            i["role"] == "requester"
                && i["allow_supervisor"] == true
                && e["action"] == "answer"
                && !text(e, "evidence")?.trim().is_empty(),
            "主管缺少代答权限或依据",
        )?;
        let a = Access {
            subject: format!("service:{}", text(r, "service")?),
            owner: String::new(),
            scope: String::new(),
            role: "requester".into(),
            organization: None,
            source: "service".into(),
            local: false,
        };
        return apply(tx, w, c, &a, e, true);
    }
    runner::allowed(
        r["interaction_mode"] == "interactive",
        "本次请求的 mode 是 none，没有人答复，不能转交下级的问题",
    )?;
    runner::allowed(
        i["relay"] == true && i["attachments"] != true && i["quorum"].as_u64().unwrap_or(1) == 1,
        "原待办不允许转交",
    )?;
    let mut prompt = i.clone();
    // Project only the authorized question. Never forward a downstream key or
    // let a child replace a workflow binding in the parent.
    if let Some(data) = prompt["data"].as_object_mut() {
        data.remove("question_id");
        data.remove("signed_fact");
    }
    for k in ["publish_key", "binding", "workflow_id"] {
        prompt.as_object_mut().unwrap().remove(k);
    }
    if signer(text(i, "role")?) {
        let id = &i["data"]["file_id"];
        let copy = calls::copy_file(w, c, text(r, "project_id")?, id, "intermediate")?;
        prompt["data"]["file_id"] = copy["file_id"].clone();
        r["files"].as_array_mut().unwrap().push(copy);
    }
    prompt["interaction_id"] = json!(uid());
    prompt["revision"] = json!(r["revision"].as_u64().ok_or_else(invalid)? + 1);
    r["route"] = json!({"call_id":edge["call_id"],"interaction_id":i["interaction_id"],"revision":i["revision"],"digest":hash(i)});
    r["interaction"] = prompt;
    r["status"] = json!("waiting_interaction");
    Ok(())
}

fn downstream(tx: &Tx<'_>, r: &Value) -> Result<Value> {
    let route = &r["route"];
    let edge = calls::edges(r)
        .find(|c| c["call_id"] == route["call_id"])
        .ok_or_else(denied)?;
    calls::child(tx, r, edge)
}
pub(super) fn refresh(tx: &Tx<'_>, r: &mut Value) -> Result<()> {
    let child = downstream(tx, r)?;
    if live(&child, &r["route"]).is_ok() {
        return tx.defer(text(r, "id")?, now() + 2000);
    }
    let prompt = r["interaction"].take();
    r["route"] = Value::Null;
    r["status"] = json!("running");
    r["receipt"] = json!({"closed":true,"status":child["status"]});
    tx.save(
        r,
        "interaction.closed",
        json!({"interaction_id":prompt["interaction_id"]}),
    )
}

// A worker with a frozen requester identity applies corrections to that
// person's state. A local operator may inspect it, but cannot answer as them.
fn check_requester_owner(r: &Value, owner: &str) -> Result<()> {
    if r["interaction"]["role"] == "requester"
        && r["worker_context"]["requester_id"].is_string()
        && r["owner"].as_str() != Some(owner)
    {
        return Err(denied());
    }
    Ok(())
}

#[test]
fn requester_decisions_preserve_frozen_ownership_even_on_the_workbench() {
    let mut r = json!({"owner":"origin","interaction":{"role":"requester"}});
    assert!(check_requester_owner(&r, "operator").is_ok());
    r["worker_context"] = json!({"requester_id":"frozen"});
    assert!(check_requester_owner(&r, "operator").is_err());
    assert!(check_requester_owner(&r, "origin").is_ok());
    r["interaction"]["role"] = json!("reviewer");
    assert!(check_requester_owner(&r, "operator").is_ok());
}

pub(super) fn respond(
    tx: &Tx<'_>,
    w: &Workspace,
    r: &mut Value,
    a: &Access,
    p: &Value,
) -> Result<()> {
    live(r, p)?;
    check_requester_owner(r, &a.owner)?;
    // `_verified` is written only here, after the signature check. Anything a caller sends
    // under that name is dropped first.
    let mut p = p.clone();
    p.as_object_mut().map(|o| o.remove("_verified"));
    let p = &mut p;
    if p["assertion"].is_object() {
        require(
            a.owner == r["owner"]
                && if a.local {
                    r["source"] == release::LOCAL_SOURCE
                } else {
                    a.role == "requester"
                },
            "身份断言只能由原请求所属的网站或本机申请会话提交",
        )?;
        let role = text(&r["interaction"], "role")?.to_owned();
        require(signer(&role), "只有签署待办接受身份断言")?;
        let verified = idp::verify(tx, &a.scope, r, p)?;
        p["_verified"] = json!({"issuer":verified.issuer,"subject":verified.subject});
        let asserted = Access {
            subject: format!("idp:{}:{}", verified.issuer, verified.subject),
            role,
            owner: a.owner.clone(),
            scope: a.scope.clone(),
            source: a.source.clone(),
            organization: a.organization.clone(),
            local: false,
        };
        return apply(tx, w, r, &asserted, p, false);
    }
    if !a.local
        && ((a.role == "requester" && a.owner != r["owner"])
            || (a.role != "requester" && a.subject == r["subject"]))
    {
        return Err(denied());
    }
    apply(tx, w, r, a, p, false)
}
fn apply(
    tx: &Tx<'_>,
    w: &Workspace,
    r: &mut Value,
    a: &Access,
    p: &Value,
    supervisor: bool,
) -> Result<()> {
    live(r, p)?;
    calls::active(tx, w, r)?;
    let i = &r["interaction"].clone();
    let role = text(i, "role")?;
    let decisions = r["decisions"].as_array().ok_or_else(invalid)?;
    // Grants issued before signer roles were withdrawn may still exist; they cannot sign.
    let asserted = p["_verified"].is_object();
    if !a.local && !asserted && signer(role) {
        return Err(err(
            "permission_denied",
            "签署须由人在 Host 中完成，服务令牌不能代签",
        ));
    }
    if signer(role) && i["data"]["binding"] == "decide" {
        approval::independent(r, &a.subject, &p["_verified"]["subject"])?;
    }
    if (!a.local && role != a.role)
        || (signer(role)
            && decisions.iter().any(|d| {
                d["role"] == "reviewer"
                    && (d["subject"] == a.subject
                        || (asserted && d["subject"] == p["_verified"]["subject"]))
            }))
    {
        return Err(denied());
    }
    require(
        i["actions"]
            .as_array()
            .is_some_and(|v| v.contains(&p["action"])),
        "不支持该动作",
    )?;
    if signer(role) {
        require(i["data"]["sha256"] == p["sha256"], "送审稿摘要不匹配")?
    }
    if r["route"].is_null() {
        workflow::validate_response(w, r, i)?
    }
    DomainPackages::validate_service(&i["schema"], &p["answer"])?;
    if r["route"].is_null()
        && i["schema"]["properties"]["retest"].is_object()
        && p["answer"].get("retest").is_some()
    {
        workflow::validate_retest(w, r, i, p)?;
    }
    let remaining = devdesk_core::service_runtime::decision::remaining(i, decisions, &a.subject)?;
    let mut decision = json!({"interaction_id":i["interaction_id"],"revision":i["revision"],"action":p["action"],"subject":a.subject,"role":role,
        "sha256":i["data"]["sha256"],"file_id":i["data"]["file_id"],"at":now(),"prompt_digest":hash(i),"answer_digest":hash(&p["answer"]),
        // How the signer was identified: a Host session proves a person, a bearer grant
        // only proves who the operator minted the token for.
        "assurance":if a.local { "host_session" } else if asserted { "idp_assertion" } else { "bearer_grant" }});
    if asserted {
        decision["issuer"] = p["_verified"]["issuer"].clone();
        decision["asserted_subject"] = p["_verified"]["subject"].clone();
    }
    if let Some(text) = p["answer"]["suggestion"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
    {
        // A suggestion belongs to the origin. It cannot create a policy, start
        // another workflow or grant access to customer materials.
        let source = hash(&(
            &r["organization"],
            &r["project_id"],
            &r["id"],
            &i["interaction_id"],
            &a.subject,
        ));
        let provenance = json!({"source_id":source,"kind":"human_suggestion","digest":hash(&text),
            "interaction_id":i["interaction_id"],"prompt_digest":hash(i),"proof":i["data"]["proof"],
            "workflows":r["workflows"],"target_root":r["target_root"],"at":decision["at"]});
        r["feedback"][&source] = provenance;
    }
    if supervisor {
        require(
            i["allow_supervisor"] == true && role == "requester",
            "原端未授权代答",
        )?;
        decision["evidence_digest"] = json!(hash(&p["evidence"]));
    }
    let mut files = vec![];
    if let Some(ids) = p.get("files") {
        let ids = ids.as_array().ok_or_else(invalid)?;
        require(
            ids.is_empty()
                || (role == "requester"
                    && i["attachments"] == true
                    && r["owner"] == a.owner
                    && ids.len() <= r["contract"]["max_files"].as_u64().unwrap_or(0) as usize),
            "当前待办不接受补件",
        )?;
        for id in ids {
            let f = tx
                .get("upload", &hash(&(&a.owner, id)))?
                .ok_or_else(denied)?;
            require(requests::find(r, id).is_err(), "重复补件")?;
            files.push(runner::exposed(&f));
            r["files"].as_array_mut().unwrap().push(f);
        }
    }
    if r["route"].is_object() {
        let mut c = downstream(tx, r)?;
        let route = &r["route"];
        require(
            route["digest"] == hash(&c["interaction"]) && c["interaction"]["relay"] == true,
            "下游问题已变化",
        )?;
        let mut next = p.clone();
        for k in ["interaction_id", "revision"] {
            next[k] = route[k].clone()
        }
        apply(tx, w, &mut c, a, &next, supervisor)?;
        decision["downstream_digest"] = route["digest"].clone();
        r["route"] = Value::Null;
    }
    r["decisions"]
        .as_array_mut()
        .unwrap()
        .push(decision.clone());
    tx.put("response",&hash(&(&decision["interaction_id"],&a.subject)),&json!({"decision":decision,"answer":p["answer"],"prompt":i,"files":files,"evidence":if supervisor{&p["evidence"]}else{&Value::Null}}))?;
    if remaining > 0 && p["action"] == "approve" {
        r["interaction"]["remaining"] = json!(remaining);
        return tx.save(
            r,
            "message",
            json!({"interaction_id":decision["interaction_id"],"remaining":remaining}),
        );
    }
    r["status"] = json!("running");
    r["interaction"] = Value::Null;
    decision["answer"] = p["answer"].clone();
    decision["files"] = json!(files);
    decision["question_id"] = i["data"]["question_id"].clone();
    r["receipt"] = decision.clone();
    tx.save(
        r,
        "interaction.resolved",
        json!({"interaction_id":decision["interaction_id"],"action":p["action"]}),
    )
}
