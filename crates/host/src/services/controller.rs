//! Existing workflow roots have no public submission. Each controller intent
//! owns one private caller receipt; its provider runs as an ordinary child in
//! the service ledger. Only the original project outbox may drive this receipt.
use super::*;
use devdesk_core::{
    Engine, ExtensionRecord,
    extension_runtime::WorkflowHeaderFacts,
    service_runtime::{decision, transition},
    workflow_delegation as ledger,
};
use devdesk_domain::StepExecutionStatus;

fn permitted(dep: &Value, workflow: &str, base: Option<&str>) -> bool {
    dep["workflows"].as_array().is_some_and(|refs| {
        refs.iter()
            .any(|id| id == workflow || base.is_some_and(|b| id == b))
    })
}

fn materials(w: &Workspace, root: &WorkflowHeaderFacts, args: &Value) -> Result<Vec<Value>> {
    let mut items = vec![];
    let workflow = &root.instance;
    for id in args["files"].as_array().into_iter().flatten() {
        // Use only the explicit material lists of this root's frozen input
        // ports. Never resolve an arbitrary project reference from model data.
        let v = workflow
            .inputs
            .values()
            .chain([&workflow.user_request])
            .flat_map(|v| v["materials"].as_array().into_iter().flatten())
            .find(|r| r["material_id"] == *id)
            .ok_or_else(denied)?;
        let reference: MaterialRef = serde_json::from_value(v.clone()).map_err(|_| invalid())?;
        require(
            reference.project_id == workflow.project_id
                && !reference.purpose.starts_with("holdout:")
                && !reference.purpose.starts_with("discussion:"),
            "材料不属于可分享的原始输入",
        )?;
        w.project_engine(Some(&workflow.project_id))?
            .validate_material(&reference)?;
        items.push(json!(reference));
    }
    Ok(items)
}

pub(crate) fn catalog(w: &Workspace, root: &WorkflowHeaderFacts, args: &Value) -> Result<Value> {
    let project = &root.instance.project_id;
    let (digest, _, services) = w.domain_packages()?.service_catalog(project)?;
    Ledger::open(w)?.snapshot(|tx| resolve(tx, w, root, args, &digest, services))
}

fn resolve(
    tx: &Tx<'_>,
    w: &Workspace,
    root: &WorkflowHeaderFacts,
    args: &Value,
    digest: &str,
    services: Vec<Value>,
) -> Result<Value> {
    let project = &root.instance.project_id;
    let call = args["action"] == "call";
    if tx
        .get("workflow_owner", &hash(&(project, &root.record.id)))?
        .is_some()
    {
        if call {
            return Err(denied());
        }
        return Ok(json!({"items":[],"route":"parent"}));
    }
    let mut items = vec![];
    let mut selected = None;
    for service in services {
        let mut source = json!({"project_id":project,"service":service["id"],"version":service["version"],
                "digest":digest,"source":"workflow","contract":service});
        source["scope"] = json!(scope(&source)?);
        for dep in service["dependencies"].as_array().into_iter().flatten() {
            if !permitted(
                dep,
                &root.instance.workflow_ref,
                root.instance.plan.base_workflow_ref.as_deref(),
            ) || (call
                && (dep["service"] != args["service"] || dep["version"] != args["version"]))
            {
                continue;
            }
            let (b, def) = match registry::binding(tx, w, &source, dep) {
                Ok(v) => v,
                Err(e)
                    if e.code == "permission_denied"
                        || (!call && !matches!(e.code.as_str(), "storage" | "storage_busy")) =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            };
            // An entry service wraps a pre-existing signed ticket. It
            // cannot be requested as a free-standing controller action.
            if def["delegation_entry"].is_string() {
                continue;
            }
            if !call {
                items.push(public_contract(def));
                continue;
            }
            require(
                selected.is_none(),
                "此逻辑能力有多个授权入口，请核对项目绑定",
            )?;
            DomainPackages::validate_service(&def["input_schema"], &args["input"])?;
            let refs = materials(w, root, args)?;
            require(
                (def["min_files"].as_u64().unwrap_or(0)..=def["max_files"].as_u64().unwrap_or(0))
                    .contains(&(refs.len() as u64)),
                "材料数量超出服务约定",
            )?;
            let interactive = def["modes"]
                .as_array()
                .is_some_and(|a| a.contains(&json!("interactive")));
            selected = Some(
                json!({"destination":b["target"]["project_id"],"materials":refs,
                    "origin":{"consumer":service["id"],"consumer_version":service["version"],
                    "service":dep["service"],"version":dep["version"],"digest":digest,
                    "mode":if interactive{"interactive"}else{"none"},"binding_id":b["binding_id"]}}),
            );
        }
    }
    if call {
        selected.ok_or_else(denied)
    } else {
        Ok(json!({"items":items}))
    }
}

fn anchor(tx: &Tx<'_>, w: &Workspace, o: &Value) -> Result<Value> {
    let origin = &o["service_origin"];
    let id = text(o, "id")?;
    let project = text(o, "source")?;
    let mut parent = json!({"id":id,"root_request_id":id,"scope":null,"owner":hash(&("controller",id)),
        "service":origin["consumer"],"version":origin["consumer_version"],"source":"workflow",
        "subject":format!("workflow:{}",text(o,"root")?),"project_id":project,"digest":origin["digest"],
        "remaining_budget":o["remaining"].as_u64().ok_or_else(invalid)?+1,"deadline":o["deadline"],
        "chain":o["chain"],"status":"waiting_controller","controller_ticket":o["digest"],
        "created_at":o["created_at"],"step":0,"interaction_mode":origin["mode"],"calls":[],
        "files":[],"decisions":[],"workflows":[],"effects":[],"jobs":[],"revision":0});
    parent["scope"] = json!(scope(&parent)?);
    let (digest, contract) = definition(w, &parent)?;
    // The consumer's package may have been upgraded since this offer. The signed request
    // stays as it was and goes on under the installed version of the same service; the
    // binding below decides whether that version may still call.
    parent["digest"] = json!(digest);
    parent["contract"] = contract;
    let (b, def) = registry::binding(tx, w, &parent, origin)?;
    require(
        // Renewing the authorization after an upgrade gives the binding a new id. What
        // was agreed is the caller, the service and where the work goes.
        b["target"]["service"] == origin["service"]
            && b["target"]["version"] == origin["version"]
            && b["target"]["project_id"] == o["request"]["destination"]
            && def["delegation_entry"].is_null(),
        "服务的目标或授权已更改",
    )?;
    let data = &o["request"]["data"];
    for v in data["materials"].as_array().into_iter().flatten() {
        parent["files"]
            .as_array_mut()
            .unwrap()
            .push(requests::file(v.clone(), "input")?);
    }
    let files = parent["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| &f["file_id"])
        .collect::<Vec<_>>();
    let effect = json!({"kind":"call","call_key":id,"call_revision":1,"budget":parent["remaining_budget"],
        "service":origin["service"],"version":origin["version"],"input":data["input"],"files":files});
    calls::execute(tx, w, &mut parent, &effect)?;
    tx.save(&mut parent, "controller.accepted", json!({"ticket":id}))?;
    tx.put("controller", id, &o["digest"])?;
    Ok(parent)
}

fn prompt(i: &Value) -> Result<Value> {
    require(
        i["role"] == "requester"
            && i["relay"] == true
            && i["attachments"] != true
            && i["quorum"].as_u64().unwrap_or(1) == 1
            && i["actions"]
                .as_array()
                .is_some_and(|a| a.contains(&json!("answer")))
            && i["schema"]["properties"]["input"]["type"] == "string",
        "此待办不能沿原票转交，请在原受理端处理",
    )?;
    let question = i["data"]["question"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(invalid)?;
    Ok(
        json!({"id":text(i,"interaction_id")?,"revision":i["revision"],"text":question,"allow_supervisor":i["allow_supervisor"]==true}),
    )
}

fn relay(tx: &Tx<'_>, w: &Workspace, parent: &mut Value, c: &mut Value, o: &Value) -> Result<()> {
    let q = prompt(&c["interaction"])?;
    let a = &o["answer"];
    require(
        q == o["question"]
            && q["id"] == a["question_id"]
            && a["materials"].as_array().is_none_or(Vec::is_empty),
        "答复不对应当前原问题",
    )?;
    let mut effect = json!({"kind":"answer","action":"answer","call_key":o["id"],"call_revision":1,
        "interaction_id":q["id"],"revision":q["revision"],"answer":{"input":a["input"]}});
    if a["evidence"].is_string() {
        effect["evidence"] = a["evidence"].clone();
        calls::execute(tx, w, parent, &effect)?;
    } else {
        let human = Access {
            organization: None,
            role: "requester".into(),
            local: false,
            subject: text(a, "subject")?.to_owned(),
            scope: text(c, "scope")?.to_owned(),
            source: "workflow".into(),
            owner: text(c, "owner")?.to_owned(),
        };
        routing::respond(tx, w, c, &human, &effect)?;
    }
    Ok(())
}

fn report(o: &Value, c: &Value, files: &Value) -> Result<Value> {
    require(
        c["status"] == "completed"
            && c["service"] == o["service_origin"]["service"]
            && c["version"] == o["service_origin"]["version"]
            && c["parent_request_id"] == o["id"],
        "服务回报与委托不匹配",
    )?;
    Ok(
        json!({"kind":"domain.service","status":"completed","root":c["id"],"request_id":c["id"],
        "service":c["service"],"version":c["version"],"revision":c["revision"],"result":c["result"],
        "result_digest":hash(&c["result"]),"files":files}),
    )
}

fn remove_job(source: &Engine, row: &ExtensionRecord) -> Result<()> {
    if let Some(job) = ledger::get(source, &format!("job:{}", text(&row.value, "id")?))?
        && ledger::item(source, &row.key)?.revision == row.revision
    {
        source
            .store
            .extension_state_delete(ledger::NAMESPACE, &job.key, Some(job.revision))?;
    }
    Ok(())
}

pub(crate) fn drive(w: &Workspace, source: &Engine, row: &ExtensionRecord) -> Result<()> {
    let o = &row.value;
    let state = text(o, "status")?;
    if matches!(state, "accepted" | "cancelled") {
        return remove_job(source, row);
    }
    let root = WorkflowHeaderFacts::read(source, text(o, "root")?)?;
    let stop = state == "cancelling"
        || root.instance.cancel_requested
        || root.instance.status == StepExecutionStatus::Cancelled
        || !devdesk_core::workflow_delegation::issuer_alive(&root.instance, o)
        || (state != "waiting_input" && o["deadline"].as_u64().is_some_and(|t| t <= now()));
    if state == "failed"
        && ledger::get(source, &format!("root:{}", root.record.id))?.is_some_and(|gate| {
            gate.value["pending"]
                .as_array()
                .is_some_and(|ids| !ids.contains(&o["id"]))
        })
    {
        return remove_job(source, row);
    }
    if !stop && (state == "reported" || state == "failed" || root.instance.paused) {
        return Ok(());
    }
    let update = Ledger::open(w)?.write(|tx| project_ticket(tx, w, source, row, stop));
    // An invalid answer must roll back the entire child transaction before
    // returning the still-live question to the caller. A lost acknowledgement
    // reuses answer_digest and cannot submit the decision again.
    let (status, patch) = match update {
        Ok(result) => result,
        Err(error)
            if state == "answer_pending"
                && !stop
                && !error.retryable_conflict()
                && !matches!(error.code.as_str(), "storage" | "storage_busy") =>
        {
            (
                "waiting_input",
                json!({"diagnostic":error.code,"answer":null,"rejected_answer":o["answer"]}),
            )
        }
        Err(error) => return Err(error),
    };
    if status == "cancelled" {
        return ledger::finish_service_stop(source, row, patch);
    }
    ledger::update(source, row, status, patch)?;
    Ok(())
}

/// Ends the anchor of a ticket because its child has ended without a delivery.
fn ended(parent: &mut Value, child: &Value, stopped: bool) -> Option<decision::Verdict> {
    let end = transition::Delegate {
        stopped,
        service: &child["service"],
        status: &child["status"],
        cause: &child["error"],
    };
    transition::delegate_ended(parent, &end, now())
}

fn project_ticket(
    tx: &Tx<'_>,
    w: &Workspace,
    source: &Engine,
    row: &ExtensionRecord,
    stop: bool,
) -> Result<(&'static str, Value)> {
    let o = &row.value;
    let id = text(o, "id")?;
    let state = text(o, "status")?;
    let current = ledger::item(source, &row.key)?;
    require(
        row.revision == current.revision && current.value == *o,
        "原委托已变化，请重读",
    )?;
    let mut parent = if let Some(digest) = tx.get("controller", id)? {
        require(digest == o["digest"], "服务受理摘要不匹配")?;
        tx.load(id)?
    } else if stop {
        return Ok((
            "cancelled",
            json!({"stopped":true,"delivery":"not_started"}),
        ));
    } else {
        anchor(tx, w, o)?
    };
    let edge = parent["calls"][0].clone();
    let mut child = calls::child(tx, &parent, &edge)?;
    if stop {
        if !terminal(&child) {
            calls::cancel(tx, &mut child, "workflow", &o["reason"])?;
            return Ok(("cancelling", json!({"target_root":child["id"]})));
        }
        let proof = json!({"stopped":true,"request_id":child["id"],"status":child["status"],
                "revision":child["revision"],"result_digest":hash(&child["result"])});
        if !terminal(&parent) {
            calls::project(tx, &mut parent)?;
            if let Some(end) = ended(&mut parent, &child, true) {
                tx.save(&mut parent, &end.event, proof.clone())?;
            }
        }
        return Ok(("cancelled", proof));
    }
    calls::authorize(tx, w, &parent, &edge)?;
    calls::project(tx, &mut parent)?;
    let branch = hash(&(&parent["id"], &edge["call_id"]));
    let mut attrs = json!({"target_root":child["id"],"progress":parent["branches"][&branch]["progress"],"question":null,
            "diagnostic":child["error"]["code"]});
    if state == "answer_pending" {
        let answer = &o["answer"];
        if parent["answer_digest"] != hash(answer)
            && child["interaction"]["interaction_id"] == answer["question_id"]
        {
            relay(tx, w, &mut parent, &mut child, o)?;
            parent["answer_digest"] = json!(hash(answer));
            tx.save(
                &mut parent,
                "controller.answered",
                json!({"question":answer["question_id"]}),
            )?;
        }
        attrs["answer"] = Value::Null;
        if parent["answer_digest"] == hash(answer) {
            attrs["last_answer"] = answer.clone();
        }
        return Ok(("running", attrs));
    }
    let status = match child["status"].as_str() {
        Some("waiting_interaction") => {
            attrs["question"] = prompt(&child["interaction"])?;
            "waiting_input"
        }
        Some("completed") => {
            if !terminal(&parent) {
                let ids = child["files"]
                    .as_array()
                    .ok_or_else(invalid)?
                    .iter()
                    .filter(|f| f["kind"] == "final")
                    .map(|f| &f["file_id"])
                    .collect::<Vec<_>>();
                let receipt = calls::execute(
                    tx,
                    w,
                    &mut parent,
                    &json!({"kind":"adopt","call_key":id,"call_revision":1,"files":ids}),
                )?;
                // Return references granted to the consumer project, never
                // the provider's file handles or internal upload records.
                let files = receipt["files"]
                    .as_array()
                    .ok_or_else(invalid)?
                    .iter()
                    .map(|f| Ok(requests::find(&parent, &f["file_id"])?["reference"].clone()))
                    .collect::<Result<Vec<_>>>()?;
                parent["result"] = report(o, &child, &json!(files))?;
                parent["status"] = json!("completed");
                tx.save(&mut parent, "controller.delivered", json!({"ticket":id}))?;
            }
            attrs["report"] = parent["result"].clone();
            attrs["report_digest"] = json!(hash(&attrs["report"]));
            "reported"
        }
        Some("cancelled" | "failed") => {
            if !terminal(&parent)
                && let Some(end) = ended(&mut parent, &child, false)
            {
                let detail = json!({"ticket":id,"status":child["status"]});
                tx.save(&mut parent, &end.event, detail)?;
            }
            "failed"
        }
        Some("blocked") => "blocked",
        _ => "running",
    };
    Ok((status, attrs))
}

#[cfg(test)]
mod tests;
