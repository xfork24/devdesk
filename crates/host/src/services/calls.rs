//! Child acceptance and its parent receipt are committed by one Host writer.
//! Only the logical dependency is supplied by a reducer.
use super::*;
use crate::domains::delegation;
use devdesk_core::service_runtime::{children, completion, transition};

/// Marks an error of the call that hands a delegation to its recipient's service.
const HANDOVER: &str = "service.handover";

/// Puts the reason such a call failed on the delegation itself, where the manager waiting for
/// the recipient sees it. A failure to do so only costs that notice, never the retry.
pub(super) fn report_handover(w: &Workspace, r: &Value, error: &Error) {
    let Some(call) = error.context.iter().find(|c| c.operation == HANDOVER) else {
        return;
    };
    let told = (|| {
        let source = w.project_engine(Some(text(r, "project_id")?))?;
        delegation::report_held_up(
            &source,
            text(&call.details, "workflow_id")?,
            text(&call.details, "delegation_id")?,
            error,
        )
    })();
    if let Err(e) = told {
        eprintln!(
            "service {} handover notice: {} {}",
            r["id"], e.code, e.message
        );
    }
}

pub(super) fn edges(r: &Value) -> impl Iterator<Item = &Value> {
    r["calls"].as_array().into_iter().flatten()
}
fn current(r: &Value, e: &Value) -> Result<usize> {
    let key = text(e, "call_key")?;
    let (index, edge) = edges(r)
        .enumerate()
        .filter(|(_, c)| c["call_key"] == key)
        .last()
        .ok_or_else(denied)?;
    require(
        edge["call_revision"] == e["call_revision"],
        "调用修订已变化",
    )?;
    Ok(index)
}
pub(super) fn child(tx: &Tx<'_>, r: &Value, edge: &Value) -> Result<Value> {
    let c = tx.load(text(edge, "child")?)?;
    require(
        c["parent_request_id"] == r["id"]
            && c["call_id"] == edge["call_id"]
            && c["organization"] == r["organization"]
            && c["root_request_id"] == r["root_request_id"],
        "调用归属不符",
    )?;
    Ok(c)
}
pub(super) fn authorize(tx: &Tx<'_>, w: &Workspace, r: &Value, edge: &Value) -> Result<()> {
    let (b, _) = registry::binding(tx, w, r, edge)?;
    if b["binding_id"] == edge["binding_id"] {
        return Ok(());
    }
    // A re-authorization after the target package was reinstalled replaces the
    // binding but names the same project, service and version as the call, so
    // it cannot redirect the call; any other replacement still stops it.
    let c = child(tx, r, edge)?;
    require(same_target(&b, &c, edge), "内部调用授权已被替换")
}

/// Whether a replacement binding still names the project that runs the call's
/// child request, and the call's service and version.
fn same_target(binding: &Value, child: &Value, edge: &Value) -> bool {
    let target = &binding["target"];
    !target["project_id"].is_null()
        && target["project_id"] == child["project_id"]
        && target["service"] == edge["service"]
        && target["version"] == edge["version"]
}

pub(super) fn active(tx: &Tx<'_>, w: &Workspace, r: &Value) -> Result<()> {
    if let Some(id) = r["parent_request_id"].as_str() {
        let parent = tx.load(id)?;
        let edge = edges(&parent)
            .find(|c| c["child"] == r["id"])
            .ok_or_else(denied)?;
        require(
            !terminal(&parent)
                && !deadline::expired(tx, &parent)?
                && parent["status"] != "cancelling"
                && parent["organization"] == r["organization"],
            "上级请求已停止",
        )?;
        authorize(tx, w, &parent, edge)?;
        active(tx, w, &parent)?;
    }
    Ok(())
}

pub(super) fn copy_file(
    w: &Workspace,
    from: &Value,
    to: &str,
    id: &Value,
    kind: &str,
) -> Result<Value> {
    let f = requests::find(from, id)?;
    let reference: MaterialRef =
        serde_json::from_value(f["reference"].clone()).map_err(|_| invalid())?;
    require(
        reference.project_id == text(from, "project_id")?
            && (kind == "input" || f["kind"] != "input"),
        "文件用途不符",
    )?;
    let source = w.project_engine(Some(&reference.project_id))?;
    let destination = w.project_engine(Some(to))?;
    let grant = hash(&(
        "service.file/v1",
        &from["root_request_id"],
        &from["id"],
        &from["step"],
        id,
        to,
        kind,
    ));
    let target = source.forward_service_file(
        &destination,
        &reference,
        &grant,
        if kind == "input" { "input" } else { "result" },
    )?;
    let mut copy = requests::file(json!(target), kind)?;
    copy["origin"] = json!({"request_id":from["id"],"file_id":id,"sha256":reference.sha256});
    Ok(copy)
}

pub(super) fn limits(r: &Value, e: &Value, target: &Value) -> Result<(u64, Option<u64>)> {
    let chain = r["chain"].as_array().ok_or_else(denied)?;
    let budget = e
        .get("budget")
        .map(|v| v.as_u64().ok_or_else(invalid))
        .transpose()?
        .unwrap_or(1);
    let remaining = r["remaining_budget"].as_u64().unwrap_or_default();
    // Work without a stated deadline passes none on.
    let limit = r["deadline"].as_u64();
    let deadline = e
        .get("deadline")
        .map(|v| v.as_u64().ok_or_else(invalid))
        .transpose()?
        .or(limit);
    runner::allowed(
        chain.len() < 8
            && !chain.contains(&target["project_id"])
            && budget > 0
            && budget <= remaining
            && deadline.is_none_or(|at| at > now() && limit.is_none_or(|limit| at <= limit)),
        "调用环、深度、预算或期限超限",
    )?;
    Ok((budget, deadline))
}
fn start(tx: &Tx<'_>, w: &Workspace, r: &mut Value, e: &Value) -> Result<()> {
    let key = text(e, "call_key")?;
    let rev = e["call_revision"].as_u64().ok_or_else(invalid)?;
    let (b, def) = registry::binding(tx, w, r, e)?;
    let target = &b["target"];
    let project = text(target, "project_id")?;
    let signature = hash(e);
    let old = edges(r).filter(|c| c["call_key"] == key).last();
    if let Some(old) = old.filter(|old| old["call_revision"] == rev) {
        runner::allowed(old["signature"] == signature, "同一调用修订的输入不一致")?;
        return authorize(tx, w, r, old);
    }
    let prior = match old {
        Some(old) => Some((old, terminal(&child(tx, r, old)?))),
        None => None,
    };
    children::revises(prior, &e["call_revision"])?;
    let (budget, deadline) = limits(r, e, target)?;
    let remaining = r["remaining_budget"].as_u64().ok_or_else(denied)?;
    let mut chain = r["chain"].as_array().ok_or_else(denied)?.clone();
    chain.push(target["project_id"].clone());
    let call = uid();
    let access = Access {
        subject: text(r, "subject")?.to_owned(),
        source: text(r, "source")?.to_owned(),
        organization: r["organization"].as_str().map(str::to_owned),
        scope: scope(target)?,
        role: "requester".into(),
        local: false,
        owner: hash(&(&r["owner"], &call)),
    };
    let mut submission = target.clone();
    submission["input"] = e["input"].clone();
    submission["request_key"] = json!(call);
    submission["interaction_mode"] = e
        .get("interaction_mode")
        .unwrap_or(&r["interaction_mode"])
        .clone();
    let mut ids = vec![];
    for id in e["files"].as_array().into_iter().flatten() {
        let f = copy_file(w, r, project, id, "input")?;
        tx.put("upload", &hash(&(&access.owner, &f["file_id"])), &f)?;
        ids.push(f["file_id"].clone());
    }
    submission["files"] = json!(ids);
    let receipt = requests::submit(tx, w, &access, &submission, text(&b, "digest")?, &def)?;
    let mut c = tx.load(text(&receipt, "request_id")?)?;
    if def["delegation_entry"].is_string() {
        require(
            e["workflow_id"].is_string()
                && r["workflows"]
                    .as_array()
                    .is_some_and(|v| v.contains(&e["workflow_id"])),
            "委托不属于本请求",
        )?;
        let ticket = text(e, "delegation_id")?;
        let k = hash(&(&r["project_id"], ticket));
        let source = w.project_engine(Some(text(r, "project_id")?))?;
        delegation::check_service_ticket(
            &source,
            text(e, "workflow_id")?,
            ticket,
            project,
            text(&def, "delegation_entry")?,
            text(e, "service")?,
            &e["input"],
        )?;
        require(tx.get("ticket", &k)?.is_none(), "该委托已被其他调用占用")?;
        tx.put("ticket", &k, &json!({"call_id":call,"child":c["id"]}))?;
        c["ticket"] =
            json!({"source":r["project_id"],"workflow_id":e["workflow_id"],"delegation_id":ticket});
    } else if !e["delegation_id"].is_null() {
        return Err(denied());
    }
    c["parent_request_id"] = r["id"].clone();
    c["root_request_id"] = r["root_request_id"].clone();
    c["call_id"] = json!(call);
    c["chain"] = json!(chain);
    c["remaining_budget"] = json!(budget - 1);
    c["deadline"] = json!(deadline);
    tx.save(&mut c, "call.accepted", json!({"call_id":call}))?;
    r["remaining_budget"] = json!(remaining - budget);
    let edge = json!({"call_id":call,"call_key":key,"call_revision":rev,"service":e["service"],"version":e["version"],
        "binding_id":b["binding_id"],"signature":signature,"child":c["id"],"budget":budget,"cursor":0,"required":e["required"]!=false});
    r["calls"].as_array_mut().ok_or_else(invalid)?.push(edge);
    Ok(())
}

/// Accepts one child, or finds it when it has already been accepted.
fn accept(tx: &Tx<'_>, w: &Workspace, r: &mut Value, e: &Value) -> Result<()> {
    start(tx, w, r, e).map_err(|error| match e["delegation_id"].as_str() {
        Some(id) => error.with_context(
            HANDOVER,
            json!({"workflow_id":e["workflow_id"],"delegation_id":id}),
        ),
        None => error,
    })
}

/// What a parent learns about a child without taking its result.
fn view(edge: &Value, c: &Value) -> Value {
    let mut view = json!({"call_key":edge["call_key"],"call_revision":edge["call_revision"],"status":c["status"],"revision":c["revision"],"report_digest":c["report_digest"],
        "progress":devdesk_core::service_runtime::progress(c),"interaction":c["interaction"],"result":c["result"],"error_code":c["error"]["code"],
        "files":c["files"].as_array().into_iter().flatten().filter(|f|f["kind"]=="final").map(requests::metadata).collect::<Vec<_>>()});
    children::reason(&mut view, &c["error"]);
    view
}

#[cfg(test)]
pub(super) fn told(tx: &Tx<'_>, r: &Value, index: usize) -> Result<Value> {
    let edge = &r["calls"][index];
    Ok(view(edge, &child(tx, r, edge)?))
}

/// What this request may see of the calls it has not adopted. The receipt its handler just
/// read stands for that call, so an update after the receipt still differs from it. A child's
/// own bookkeeping moves its revision, not what is seen here.
pub(super) fn observed(tx: &Tx<'_>, r: &Value) -> Result<Value> {
    edges(r)
        .filter(|edge| edge["adopted"] != true)
        .map(|edge| {
            let told = &r["receipt"];
            let read = told["call_key"] == edge["call_key"]
                && told["call_revision"] == edge["call_revision"];
            let mut seen = if read {
                told.clone()
            } else {
                view(edge, &child(tx, r, edge)?)
            };
            if let Some(fields) = seen.as_object_mut() {
                fields.remove("revision");
            }
            Ok(seen)
        })
        .collect()
}

/// The receipt of a request that waits for several children, once what it waits for has
/// happened. It takes no step of its own before.
pub(super) fn joined(tx: &Tx<'_>, w: &Workspace, r: &mut Value) -> Result<Option<Value>> {
    let mut views = vec![];
    for call in r["join"]["calls"].as_array().ok_or_else(invalid)? {
        let edge = &r["calls"][current(r, call)?];
        authorize(tx, w, r, edge)?;
        views.push(view(edge, &child(tx, r, edge)?));
    }
    let statuses: Vec<_> = views.iter().map(|v| v["status"].clone()).collect();
    let done = children::satisfied(&r["join"], &statuses);
    if done {
        r["join"] = Value::Null;
    }
    project(tx, r)?;
    Ok(done.then(|| json!({"calls":views.iter().map(children::listed).collect::<Vec<_>>()})))
}

pub(super) fn execute(tx: &Tx<'_>, w: &Workspace, r: &mut Value, e: &Value) -> Result<Value> {
    let kind = text(e, "kind")?;
    if let Some(group) = children::group(e)? {
        for one in group.calls.iter().filter(|_| kind == "call") {
            accept(tx, w, r, one)?;
        }
        r["join"] = children::waits(&group.calls, group.until, false);
        return Ok(joined(tx, w, r)?.unwrap_or(Value::Null));
    }
    if kind == "call" {
        accept(tx, w, r, e)?
    }
    let index = current(r, e)?;
    let edge = &r["calls"][index].clone();
    let mut c = child(tx, r, edge)?;
    if kind != "cancel_call" {
        authorize(tx, w, r, edge)?
    }
    let mut copied = vec![];
    match kind {
        "cancel_call" => {
            cancel(tx, &mut c, "supervisor", &e["reason"])?;
            r["calls"][index]["withdrawn"] = json!(true);
        }
        "adopt" => {
            devdesk_core::service_runtime::decision::adoptable(&c, edge)?;
            offers::review(tx, w, r, &c, edge, e)?;
            if edge["adopted"] == true {
                require(edge["adoption"] == hash(e), "采纳命令不一致")?;
                return Ok(edge["receipt"].clone());
            }
            for id in e["files"].as_array().into_iter().flatten() {
                require(
                    requests::find(&c, id)?["kind"] == "final",
                    "只能采纳正式交付件",
                )?;
                let f = copy_file(w, &c, text(r, "project_id")?, id, "intermediate")?;
                copied.push(requests::metadata(&f));
                r["files"].as_array_mut().unwrap().push(f);
            }
            r["calls"][index]["adopted"] = json!(true);
            r["calls"][index]["adoption"] = json!(hash(e));
        }
        "forward" | "answer" => routing::route(tx, w, r, &mut c, e, edge)?,
        "observe" | "call" => (),
        _ => return Err(invalid()),
    }
    let mut view = view(edge, &c);
    if kind == "adopt" {
        view["files"] = json!(copied);
        r["calls"][index]["receipt"] = view.clone();
    }
    project(tx, r)?;
    Ok(view)
}

/// The durable child event log is authoritative. Never advance a cursor over
/// a gap. One parent event can carry a contiguous range of child updates.
pub(super) fn project(tx: &Tx<'_>, r: &mut Value) -> Result<()> {
    for index in 0..edges(r).count() {
        let edge = r["calls"][index].clone();
        let id = text(&edge, "child")?;
        let mut cursor = edge["cursor"].as_u64().unwrap_or_default();
        let branch = hash(&(&r["id"], &edge["call_id"]));
        loop {
            let events = tx.events(id, cursor)?;
            if events.is_empty() {
                break;
            }
            let first = cursor + 1;
            let mut changes = vec![];
            let mut status = Value::Null;
            for event in &events {
                require(event["seq"] == cursor + 1, "子事件不连续")?;
                cursor += 1;
                status = event["status"].clone();
                if event["type"] == "progress" {
                    let detail = &event["detail"];
                    let mut summary = json!({});
                    for k in ["stage", "completed", "total", "percent"] {
                        if let Some(v) = detail.get(k).filter(|v| {
                            v.is_number()
                                || v.as_str().is_some_and(|s| {
                                    s.len() <= 256 && !s.contains('/') && !s.contains("ds_")
                                })
                        }) {
                            summary[k] = v.clone();
                        }
                    }
                    if r["branches"][&branch]["progress"] != summary {
                        r["branches"][&branch]["progress"] = summary.clone();
                        changes.push(json!({"seq":cursor,"progress":summary}));
                    }
                }
            }
            r["branches"][&branch]["status"] = status.clone();
            r["branches"][&branch]["cursor"] = json!(cursor);
            r["calls"][index]["cursor"] = json!(cursor);
            r["calls"][index]["status"] = status.clone();
            tx.save(r,"call.progress",json!({"branch":branch,"from":first,"revision":cursor,"status":status,"changes":changes}))?;
            if events.len() < 128 {
                break;
            }
        }
    }
    Ok(())
}

pub(super) fn settled(tx: &Tx<'_>, r: &Value, complete: bool) -> Result<bool> {
    let mut calls = vec![];
    for edge in edges(r) {
        calls.push((edge, terminal(&child(tx, r, edge)?)));
    }
    Ok(if complete {
        children::concluded(&calls)
    } else {
        calls.iter().all(|(_, ended)| *ended)
    })
}
pub(super) fn cancel(tx: &Tx<'_>, r: &mut Value, subject: &str, reason: &Value) -> Result<()> {
    if completion::committing(r) {
        // 办结的写入可能已经生效。先登记，由执行者核清后决定是办结还是取消。
        return if completion::postpone(r, subject, reason) {
            tx.save(r, "message", json!({"cancel":"after_commit"}))
        } else {
            Ok(())
        };
    }
    match transition::cancel(r, subject)? {
        Some(question) => wind_down(tx, r, subject, &question, reason),
        None => Ok(()),
    }
}
/// Stops everything below a request that is stopping. `question` is what it was waiting for.
pub(super) fn wind_down(
    tx: &Tx<'_>,
    r: &mut Value,
    subject: &str,
    question: &Value,
    reason: &Value,
) -> Result<()> {
    operations::cancel(tx, r)?;
    if r["local_group"].is_object() {
        r["local_group"]["settled"] = json!(false);
    }
    for edge in edges(r) {
        cancel(tx, &mut child(tx, r, edge)?, subject, reason)?;
    }
    tx.save(
        r,
        "request.cancelling",
        json!({"interaction_id":question["interaction_id"],"reason":reason}),
    )
}
pub(super) fn stop(w: &Workspace, r: &Value) -> Result<bool> {
    let t = &r["ticket"];
    if t.is_null() {
        return Ok(true);
    }
    let source = w.project_engine(Some(text(t, "source")?))?;
    delegation::service_stop(
        w,
        &source,
        text(t, "workflow_id")?,
        text(t, "delegation_id")?,
        r["error"]["message"].as_str(),
    )
}

/// Reuse the input already granted by this exact service edge. The delegation
/// worker may run before the call commits, or resume after a Host restart.
/// Legacy tickets contain only a call id and confer no additional rights.
pub(crate) fn ticket_inputs(w: &Workspace, ticket: &Value) -> Result<Vec<Value>> {
    let key = hash(&(&ticket["source"], &ticket["id"]));
    let db = Ledger::open(w)?;
    let tx = db.read();
    let Some(index) = tx.get("ticket", &key)? else {
        return Ok(vec![]);
    };
    let Some(child) = index["child"].as_str() else {
        return Ok(vec![]);
    };
    let c = tx.load(child)?;
    require(
        c["call_id"] == index["call_id"]
            && c["ticket"]["source"] == ticket["source"]
            && c["ticket"]["workflow_id"] == ticket["root"]
            && c["ticket"]["delegation_id"] == ticket["id"]
            && c["project_id"] == ticket["request"]["destination"]
            && c["contract"]["delegation_entry"] == ticket["request"]["entry"]
            && !matches!(
                c["status"].as_str(),
                Some("cancelled" | "failed" | "cancelling")
            ),
        "委托文件的调用授权不匹配",
    )?;
    Ok(c["files"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .filter(|f| f["kind"] == "input" && f["origin"]["request_id"] == c["parent_request_id"])
        .cloned()
        .collect())
}

pub(super) fn ticket(w: &Workspace, r: &Value) -> Result<Option<Value>> {
    let t = &r["ticket"];
    if t.is_null() {
        return Ok(Some(Value::Null));
    }
    #[cfg(test)]
    workflow::probe::hit();
    let source = w.project_engine(Some(text(t, "source")?))?;
    let root = text(t, "workflow_id")?;
    let id = text(t, "delegation_id")?;
    let status = || {
        delegation::service_binding(
            w,
            &source,
            root,
            id,
            text(r, "project_id")?,
            text(&r["contract"], "delegation_entry")?,
            text(r, "service")?,
            &r["input"],
        )
    };
    // Do not run a handler or relay an answer while the source is paused or
    // repairing its own delivery. The scheduler will recheck the same ticket.
    let Some(v) = delegation::when_source_ready(status())? else {
        return Ok(None);
    };
    let decision = &r["receipt"];
    if let Some(q) = decision["question_id"].as_str() {
        if !delegation::service_answer(
            w,
            &source,
            root,
            id,
            q,
            text(decision, "subject")?,
            &decision["answer"],
        )? {
            return Ok(None);
        }
        return delegation::when_source_ready(status());
    }
    Ok(Some(v))
}

#[cfg(test)]
mod rebinding_tests {
    use super::*;

    #[test]
    fn a_re_authorization_to_the_same_target_keeps_the_call_and_any_other_does_not() {
        let edge = json!({"service":"sw.change","version":1,"binding_id":"old"});
        let child = json!({"project_id":"p2"});
        let same = json!({"binding_id":"new","target":{"project_id":"p2","service":"sw.change","version":1}});
        assert!(same_target(&same, &child, &edge));
        for (key, value) in [
            ("project_id", json!("p3")),
            ("service", json!("sw.other")),
            ("version", json!(2)),
        ] {
            let mut other = same.clone();
            other["target"][key] = value;
            assert!(!same_target(&other, &child, &edge), "{key}");
        }
        assert!(!same_target(&json!({"target":{}}), &json!({}), &json!({})));
    }
}
