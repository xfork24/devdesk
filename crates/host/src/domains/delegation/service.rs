//! A service can only observe or control the ticket created by its own source
//! workflow. Starting a second work item from a service callback is forbidden.
use super::*;
use crate::domains::protocol;

fn ticket(source: &Engine, root: &str, id: &str) -> Result<ExtensionRecord> {
    require(is_digest(id) && !root.is_empty(), "无效的原委托引用")?;
    let row = ledger::item(source, &format!("out:{id}"))?;
    let t = &row.value;
    require(
        t["root"] == root
            && t["id"] == id
            && t["source"].as_str() == source.store.project_id().as_deref(),
        "委托不属于当前来源项目及根流程",
    )?;
    Ok(row)
}

// A workflow summary is an internal record. The entry's protocol decides
// which question a service caller may see.
fn service_question(t: &Value) -> Option<Value> {
    match protocol::of_ticket(t) {
        Some(p) => p.public_question(t),
        None => protocol::plain_question(t),
    }
}

fn validate(t: &Value, destination: &str, entry: &str, service: &str, input: &Value) -> Result<()> {
    let req = &t["request"];
    require(
        req["destination"] == destination
            && req["entry"] == entry
            && input
                .get("request_key")
                .is_none_or(|v| v == &req["request_key"])
            && input
                .get("request_revision")
                .is_none_or(|v| v == &req["revision"]),
        "委托入口、目的项目或需求修订与调用不符",
    )?;
    match protocol::of(&req["entry"]) {
        Some(p) => p.check_service_call(req, service, input),
        None => Ok(()),
    }
}

pub(crate) fn check_service_ticket(
    source: &Engine,
    root: &str,
    id: &str,
    destination: &str,
    entry: &str,
    service: &str,
    input: &Value,
) -> Result<()> {
    let row = ticket(source, root, id)?;
    let t = &row.value;
    validate(t, destination, entry, service, input)?;
    let latest = ledger::item(source, &format!("root:{root}"))?;
    require(
        latest.value["latest_by_key"][field(&t["request"], "request_key")?]["id"] == id
            && !matches!(
                t["status"].as_str(),
                Some("rejected" | "cancelled" | "cancelling" | "expired")
            )
            && ledger::within_deadline(t, now()),
        "原票已失效或被替代",
    )
}

/// Tells whoever waits for this delegation why the platform could not hand it over yet.
pub(crate) fn report_held_up(source: &Engine, root: &str, id: &str, error: &Error) -> Result<()> {
    let row = ticket(source, root, id)?;
    if matches!(
        row.value["status"].as_str(),
        Some("accepted" | "rejected" | "cancelled" | "cancelling")
    ) {
        return Ok(());
    }
    ledger::report_held_up(source, &row, &error.code, &error.message)?;
    Ok(())
}

/// Whether the entry still takes this ticket. Work the other side already took on
/// needs its source to stay authorized, nothing more: an entry is also published
/// again when another project is let in, and that must not stop running work.
fn entry_admits(ticket: &Value, entry: &ExtensionRecord) -> bool {
    let taken = ticket["target_owner"].is_string();
    entry.value["sources"]
        .as_array()
        .is_some_and(|sources| sources.contains(&ticket["source"]))
        && (taken
            || ticket
                .get("entry_version")
                .is_none_or(|version| version == entry.revision))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn service_binding(
    w: &Workspace,
    source: &Engine,
    root: &str,
    id: &str,
    destination: &str,
    entry: &str,
    service: &str,
    input: &Value,
) -> Result<Value> {
    let row = ticket(source, root, id)?;
    let t = &row.value;
    validate(t, destination, entry, service, input)?;
    let req = &t["request"];
    let latest = ledger::item(source, &format!("root:{root}"))?;
    require(
        latest.value["latest_by_key"][field(req, "request_key")?]["id"] == id,
        "委托修订已被替代",
    )?;
    w.require_listed_project(destination)?;
    let target = w.project_engine(Some(destination))?;
    let published = ledger::item(&target, &format!("entry:{entry}"))?;
    require(entry_admits(t, &published), "委托入口已更换或撤权")?;
    if let Some(p) = protocol::of(&json!(entry)) {
        let key = configuration_hash(&(id, entry, destination, service, input));
        p.bind_service_call(source, &row, &published, key)?;
    }
    let mut snapshot = json!({
        "delegation_id":id,"status":t["status"],"revision":row.revision,"request_key":req["request_key"],"request_revision":req["revision"],
        "target_owner":t["target_owner"],"target_root":t["target_root"],"report_digest":t["report_digest"],
        "question":null,"report":null,"service":service
    });
    if t["status"] == "waiting_input" {
        if let Some(q) = service_question(t) {
            snapshot["question"] = q;
        } else {
            // The original ticket stays available for internal clarification
            // or cancellation. Do not create an external vote on the summary.
            snapshot["progress"] = json!({"status":"waiting_input","waiting_recovery":true});
        }
    }
    if matches!(t["status"].as_str(), Some("reported" | "accepted")) {
        require(
            t["report_digest"] == configuration_hash(&t["report"])
                && t["report"]["status"] == "completed"
                && t["report"]["root"] == t["target_root"],
            "原委托回报无效",
        )?;
        snapshot["report"] = t["report"].clone();
    } else if t["status"] == "running" && t["planning"] == true {
        let waiting = target
            .planning_requires_recovery(field(t, "target_owner")?, field(t, "target_root")?)?;
        snapshot["progress"] = json!({"status":"planning","waiting_recovery":waiting});
    } else if t["status"] == "running"
        && t["planning"] != true
        && let Some(exec) = t["target_root"].as_str()
    {
        let current = WorkflowHeaderFacts::read(&target, exec)?;
        require(
            current.instance.owner_id == t["target_owner"],
            "委托执行归属不符",
        )?;
        snapshot["progress"] = json!({
            "status":current.instance.status,
            "waiting_recovery":current.instance.paused || target.workflow_controller_requires_recovery(exec)?,
            "completed":current.instance.steps.iter().filter(|step|step.status==StepExecutionStatus::Completed).count(),
            "total":current.instance.steps.len()
        });
    }
    Ok(snapshot)
}

/// Stops a delegation the service started. `reason` is the concrete error that
/// made the service stop it, so the delegating side can act on it; without one
/// the service request itself was withdrawn upstream.
pub(crate) fn service_stop(
    w: &Workspace,
    source: &Engine,
    root: &str,
    id: &str,
    reason: Option<&str>,
) -> Result<bool> {
    let row = ticket(source, root, id)?;
    match field(&row.value, "status")? {
        "accepted" | "rejected" | "cancelled" => return Ok(true),
        "reported" if !protocol::of_ticket(&row.value).is_some_and(|p| p.keeps_reported_open()) => {
            return Ok(true);
        }
        "failed" if row.value["report"]["status"] == "cancelled" => return Ok(true),
        "cancelling" => {}
        _ => {
            ledger::update(
                source,
                &row,
                "cancelling",
                json!({
                    "operator":"service",
                    "reason":reason.map_or_else(|| "上游已撤销本次委托".to_owned(), |r| format!("受托服务步骤反复失败后停止：{r}")),
                    "service_stop":true,"answer":null
                }),
            )?;
        }
    }
    advance(w, source, id)?;
    Ok(ticket(source, root, id)?.value["status"] == "cancelled")
}

pub(crate) fn service_answer(
    w: &Workspace,
    source: &Engine,
    root: &str,
    id: &str,
    question_id: &str,
    subject: &str,
    answer: &Value,
) -> Result<bool> {
    require(
        !subject.trim().is_empty()
            && !question_id.is_empty()
            && answer
                .as_object()
                .is_some_and(|a| a.keys().all(|k| matches!(k.as_str(), "input" | "intent")))
            && answer
                .get("intent")
                .is_none_or(|v| matches!(v.as_str(), Some("supplement" | "change_requirements")))
            && field(answer, "input").is_ok(),
        "本授权只允许原问题的文本答复",
    )?;
    let intent = answer["intent"].as_str().unwrap_or("supplement");
    let response = json!({"question_id":question_id,"subject":subject,"input":answer["input"],"materials":[],"intent":intent});
    let row = ticket(source, root, id)?;
    let t = &row.value;
    if t["change_request"] == response && t["status"] == "cancelled" {
        return Ok(true);
    }
    if t["last_answer"] == response {
        return Ok(true);
    }
    require(
        t["question"]["id"] == question_id
            && t["rejected_answer"] != response
            && ledger::within_deadline(t, now()),
        "当前追问已变化或已拒绝该答复",
    )?;
    if intent == "change_requirements" {
        require(
            t["source_basis"]["confirmation_id"].is_string()
                && protocol::of_ticket(t).is_some_and(|p| p.allows_requirement_change()),
            "口径修改必须绑定当前正式服务及原 H1",
        )?;
        if t["status"] == "waiting_input" {
            ledger::update(
                source,
                &row,
                "cancelling",
                json!({"operator":subject,"change_request":response,
                "reason":"业务口径已变化，请回到原接入事项重新签署","answer":null}),
            )?;
        } else {
            require(
                t["status"] == "cancelling" && t["change_request"] == response,
                "原委托不接受本次口径修改",
            )?;
        }
        advance(w, source, id)?;
        return Ok(ticket(source, root, id)?.value["status"] == "cancelled");
    }
    if t["status"] == "waiting_input" {
        if let Some(protocol) = protocol::of_ticket(t) {
            protocol.check_answer(source, t, &answer["input"])?;
        }
        ledger::update(source, &row, "answer_pending", json!({"answer":response}))?;
    } else {
        require(
            t["status"] == "answer_pending" && t["answer"] == response,
            "答复与已提交命令冲突",
        )?;
    }
    advance(w, source, id)?;
    let current = ticket(source, root, id)?;
    require(
        current.value["rejected_answer"] != response,
        "原问题拒绝了该答复",
    )?;
    Ok(current.value["last_answer"] == response)
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
