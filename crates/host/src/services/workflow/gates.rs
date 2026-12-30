//! Service interactions are offers of an existing workflow decision. A caller
//! supplies neither a workflow id nor an operator identity or execution version.
use super::*;
mod authority;
pub(crate) use authority::delegated_service;
mod notify;

pub(super) fn manager(w: &Workspace, r: &Value) -> Result<Value> {
    authority::controller(w, r)
}

fn release(w: &Workspace, r: &Value) -> Result<Value> {
    let root = r["workflows"]
        .as_array()
        .filter(|v| v.len() == 1)
        .and_then(|v| v[0].as_str())
        .ok_or_else(denied)?;
    domains::release::query(w, &json!({"project_id":text(r,"project_id")?,"root":root}))
}
fn active(d: &Value) -> bool {
    d["withdrawn"] != true
        && d["invalidated"] != true
        && (d["status"] == "waiting_confirmation"
            || (d["signed"] == true && d["confirmation_id"].is_string()))
}
fn proof(d: &Value) -> String {
    hash(&(
        &d["instance_id"],
        &d["execution_id"],
        &d["input_digest"],
        &d["outputs"],
        &d["confirmation_id"],
        &d["data"],
    ))
}
fn document(d: &Value, role: &str) -> Value {
    let data = &d["data"];
    let mut visible = json!({});
    // Never expose build paths, source code, the private holdout answers,
    // internal owners or temporary environment credentials to a service client.
    for k in [
        "summary",
        "title",
        "contract",
        "model_revision",
        "changes",
        "complete",
        "open",
        "acceptance",
        "checks",
        "passed",
        "archive_sha256",
        "sample_sha256",
        "review_digest",
        "impact",
        "rollback",
        "risks",
        "scope",
        "notes",
    ] {
        if let Some(v) = data.get(k) {
            visible[k] = v.clone();
        }
    }
    if data["extension"].is_object() {
        for k in [
            "intent",
            "business",
            "retained",
            "added",
            "changed",
            "regression",
        ] {
            visible["extension"][k] = data["extension"][k].clone();
        }
    }
    if let Some(cases) = data["verification"]["cases"].as_array() {
        visible["cases"] = json!(
            cases
                .iter()
                .filter(|c| c["kind"] != "holdout")
                .map(|c| json!({"kind":c["kind"],"expected":c["expected"],"reason":c["reason"],"reason_exact":c["reason_exact"]}))
                .collect::<Vec<_>>()
        );
    }
    json!({"decision":d["kind"],"proof":proof(d),"role":role,"content":visible})
}
fn definition<'a>(view: &'a Value, d: &'a Value) -> Option<&'a Value> {
    if d["kind"] == "definition" {
        return Some(d);
    }
    view["decisions"]
        .as_array()?
        .iter()
        .find(|row| row["kind"] == "definition" && active(row) && row["signed"] == true)
}
fn pilot_matches(r: &Value, d: &Value) -> bool {
    let plan = &d["data"]["verification"];
    plan["kind"] != "service"
        || crate::services::release::pilot_mismatch(r, &plan["pilot"]).is_none()
}
fn review(view: &Value, d: &Value, role: &str) -> Value {
    let mut doc = document(d, role);
    if let Some(h1) = definition(view, d) {
        let data = &h1["data"];
        let plan = &data["verification"];
        if plan["kind"] == "service" {
            doc["content"]["definition_proof"] = json!(proof(h1));
            match role {
                "developer_authorizer" => {
                    doc["content"]["transfer"] = json!({"scope":"synthetic_only","environment":"managed",
                        "service":data["contract"]["service"],"version":data["contract"]["version"]});
                }
                _ if d["kind"] == "definition" || d["kind"] == "release" => {
                    if let Some(scope) = d.get("development").filter(|s| s.is_object()) {
                        // Accepting H1 grants exactly this scope, so the
                        // signature covers its text.
                        doc["content"]["development"] = scope.clone();
                    }
                    let pilot = &plan["pilot"];
                    doc["content"]["pilot"] = json!({"service":plan["service"],"version":plan["version"],
                        "subject":pilot["subject"],"source":pilot["source"],"organization":pilot["organization"],
                        "ttl_seconds":pilot["ttl_seconds"],"rollback_on_failure":plan["rollback_on_failure"]==true});
                }
                _ => (),
            }
        }
    }
    doc
}

fn review_for(r: &Value, view: &Value, d: &Value, role: &str) -> Value {
    let mut doc = review(view, d, role);
    if matches!(d["kind"].as_str(), Some("acceptance" | "release")) {
        public_review::project(&mut doc["content"], view, d);
    }
    if role == "approver"
        && d["kind"] == "definition"
        && r["contract"]["operations"].as_object().is_some_and(|ops| {
            ops.values().any(|op| {
                let fixed = &op["fixed"];
                op["effect"] == "workflow"
                    && op["target"] == "workflow.step.confirm"
                    && fixed["binding"] == "decide"
                    && fixed["decision"] == d["kind"]
                    && fixed["role"] == role
                    && fixed["include_resolutions"] == true
            })
        })
        && let Some(rows) = d["data"]["resolutions"].as_array()
    {
        let visible = rows
            .iter()
            .filter_map(|row| {
                Some(
                    json!({"id":row["id"].as_str()?,"topic":row["topic"].as_str()?,
                "resolution":row["resolution"].as_str()?}),
                )
            })
            .collect::<Vec<_>>();
        doc["content"]["resolutions"] = json!(visible);
    }
    if d["opinion"].is_object() {
        doc["content"]["opinion"] = domains::release::opinion::public(&d["opinion"]);
    }
    doc
}
// A previously issued decision may still be pending on upgrade. Compare the
// exact old digest only for a saved prompt/receipt. Never issue that document.
fn matches_review(r: &Value, view: &Value, d: &Value, role: &str, digest: &Value) -> bool {
    let current = review_for(r, view, d, role);
    if *digest == hash(&current) {
        return true;
    }
    if d["opinion"].is_object() {
        // A prompt issued before opinions existed shows none. One that showed
        // another opinion is outdated.
        let mut bare = d.clone();
        for key in ["opinion", "development"] {
            bare[key] = Value::Null;
        }
        return matches_review(r, view, &bare, role, digest);
    }
    if !matches!(d["kind"].as_str(), Some("acceptance" | "release")) {
        return false;
    }
    let mut prior = review(view, d, role);
    if *digest == hash(&prior) {
        return true;
    }
    // The first public projection counted only inline cases. Reproduce
    // that exact document for already-issued prompts spanning an upgrade.
    if current["content"]["trial"]["cases"]["holdout"]["group_passed"].is_boolean() {
        public_review::project_counts(&mut prior["content"], view, d, false);
        return *digest == hash(&prior);
    }
    false
}
// Only the immutable package may choose a return port. Resolve it against
// the frozen workflow, never against a step name from a handler or browser.
// A return may name where it goes (`answer.target`); the package then declares that
// route under `kind:target`. Without a target, or one the package does not route, the
// return stays at the gate's own step.
fn return_target<'a>(
    runtime: &'a Value,
    gate: &'a Value,
    fixed: &Value,
    answer: &Value,
) -> Result<&'a str> {
    let kind = text(gate, "kind")?;
    let route = match answer["target"].as_str() {
        None | Some("implementation") => kind.to_owned(),
        Some(target) => format!("{kind}:{target}"),
    };
    let Some(port) = fixed["return_inputs"].get(&route) else {
        require(
            answer["target"].is_null() || answer["target"] == "implementation",
            "本审批不支持退回到该目标",
        )?;
        return text(gate, "execution_id");
    };
    let steps = runtime["steps"].as_array().ok_or_else(denied)?;
    let current = steps
        .iter()
        .find(|s| {
            s["step"] == gate["step"]
                && s["id"] == gate["execution_id"]
                && s["status"] == "waiting_confirmation"
        })
        .ok_or_else(denied)?;
    let def = runtime["plan"]["document"]["steps"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["key"] == current["step"]))
        .ok_or_else(denied)?;
    let edge = &def["inputs"][port.as_str().ok_or_else(denied)?];
    let source = &edge["source"];
    if edge["type"] != "source" || source["step"] == current["step"] {
        return Err(denied());
    }
    let target = steps
        .iter()
        .find(|s| s["step"] == source["step"] && s["status"] == "completed")
        .ok_or_else(denied)?;
    if !target["outputs"][text(source, "port")?].is_string() {
        return Err(denied());
    }
    text(target, "id")
}
fn open<'a>(view: &'a Value, token: &Value) -> Result<&'a Value> {
    view["decisions"]
        .as_array()
        .and_then(|ds| ds.iter().find(|d| active(d) && token == &proof(d)))
        .ok_or_else(|| err("interaction_closed", "原始审批依据已变化，请刷新"))
}
/// The decision an answer was given for, or nothing once another path has taken it.
fn undecided<'a>(view: &'a Value, token: &Value, binding: &str) -> Result<Option<&'a Value>> {
    let gate = match open(view, token) {
        Err(e) if e.code == "interaction_closed" => return Ok(None),
        found => found?,
    };
    let taken = gate["signed"] == true || gate["status"] != "waiting_confirmation";
    Ok((binding == "authorize" || !taken).then_some(gate))
}
fn question<'a>(view: &'a Value, token: &Value) -> Result<&'a Value> {
    view["questions"]
        .as_array()
        .and_then(|qs| {
            qs.iter()
                .find(|q| token == &hash(&(&q["execution_id"], &q["turn_id"], &q["text"])))
        })
        .ok_or_else(|| err("interaction_closed", "原始问题已变化，请刷新"))
}
// Only a package-declared prefix at the beginning of the frozen question
// selects the service respondent. Never interpret quoted text as authority.
fn service_question(fixed: &Value, question: &str) -> bool {
    let question = question.trim_start();
    let Some(tag) = fixed.get("internal_question_prefix") else {
        // Previously published handlers reserved this exact spelling.
        return question.starts_with("@study ");
    };
    let Some(prefix) = tag.as_str().filter(|s| {
        s.starts_with('@')
            && s.len() > 1
            && s.len() <= 64
            && s[1..]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    }) else {
        return false;
    };
    question.strip_prefix(prefix).is_some_and(|tail| {
        tail.is_empty() || tail.starts_with('{') || tail.starts_with(char::is_whitespace)
    })
}
fn role<'a>(r: &'a Value, d: &Value, binding: &str) -> Result<&'a str> {
    let fixed = r["contract"]["operations"]
        .as_object()
        .and_then(|ops| {
            ops.values().find(|op| {
                op["effect"] == "workflow"
                    && op["fixed"]["binding"] == binding
                    && op["fixed"]["decision"] == d["kind"]
            })
        })
        .ok_or_else(denied)?;
    let value = text(&fixed["fixed"], "role")?;
    require(
        matches!(
            value,
            "approver" | "developer_authorizer" | "release_approver"
        ),
        "工作流决定需要专用签署角色",
    )?;
    Ok(value)
}

pub(super) fn validate_response(w: &Workspace, r: &Value, prompt: &Value) -> Result<()> {
    let data = &prompt["data"];
    match data["binding"].as_str() {
        Some("decide" | "authorize") => {
            let view = decided(w, r)?;
            let d = open(&view, &data["proof"])?;
            let binding = text(data, "binding")?;
            let signer = role(r, d, binding)?;
            offered(d, binding)?;
            if !matches_review(r, &view, d, signer, &data["sha256"]) {
                return Err(err(
                    "interaction_closed",
                    "验收意见或审批稿已变化，请按最新内容决定",
                ));
            }
            require(
                prompt["role"] == signer
                    && if binding == "authorize" {
                        d["signed"] == true && d["authorization"].is_null()
                    } else {
                        d["status"] == "waiting_confirmation" && d["signed"] != true
                    },
                "当前待办、签署身份或审批稿与原决定不一致",
            )?;
        }
        Some("respond") => {
            question(&release(w, r)?, &data["proof"])?;
        }
        _ => (),
    }
    Ok(())
}

pub(super) fn validate_retest(
    w: &Workspace,
    r: &Value,
    prompt: &Value,
    response: &Value,
) -> Result<()> {
    let view = release(w, r)?;
    let gate = open(&view, &prompt["data"]["proof"])?;
    let root = r["workflows"][0].as_str().ok_or_else(denied)?;
    require(
        response["action"] == "return" && prompt["data"]["binding"] == "decide",
        "复测只适用于退回修改",
    )?;
    require(
        response["answer"]["target"] != "model",
        "退回到业务建模时不带复测用例，请在意见里写明模型哪里不对",
    )?;
    let engine = w.project_engine(Some(text(r, "project_id")?))?;
    domains::release::retests::prepare_return(&engine, root, gate, &response["answer"], None)?;
    Ok(())
}

fn repair_target<'a>(runtime: &'a Value, gate: &Value) -> Result<&'a str> {
    let steps = runtime["steps"].as_array().ok_or_else(denied)?;
    require(
        steps.iter().any(|s| {
            s["id"] == gate["execution_id"]
                && s["step"] == gate["step"]
                && s["status"] == "waiting_confirmation"
                && s["inputs"]["candidate"]["build_id"] == gate["data"]["build_id"]
                && gate["data"]["build_id"].is_string()
        }),
        "审批与原候选不符",
    )?;
    let defs = runtime["plan"]["document"]["steps"]
        .as_array()
        .ok_or_else(denied)?;
    let mut producers = defs.iter().filter(|d| {
        d["tags"]
            .as_array()
            .is_some_and(|a| a.iter().any(|t| t == "decision-source:current-definition"))
    });
    let producer = producers.next().ok_or_else(denied)?;
    require(producers.next().is_none(), "修订步骤不唯一")?;
    let target = steps
        .iter()
        .find(|s| {
            s["step"] == producer["key"]
                && s["status"] == "completed"
                && s["outputs"]["result"].is_string()
        })
        .ok_or_else(denied)?;
    text(target, "id")
}

/// The release view with the development scope an H1 acceptance would grant.
fn decided(w: &Workspace, r: &Value) -> Result<Value> {
    let mut view = release(w, r)?;
    for d in view["decisions"].as_array_mut().into_iter().flatten() {
        if d["kind"] == "definition" && d["data"]["delivery_route"] == "delegated" {
            d["development"] = authority::development(w, r, d)?;
            if d["signed"] == true && d["authorization"].is_null() && !authority::granted(r, d) {
                d["opinion"] = authority::opinion(d);
            }
        }
    }
    Ok(view)
}

/// Whether anyone may be asked. A rejected output goes back to the manager, and
/// a decision that somebody else has already taken is not offered again.
fn offered(d: &Value, binding: &str) -> Result<()> {
    let closed = |message: &str| Err(err("interaction_closed", message));
    if binding == "authorize" {
        return if d["authorization"].is_object() {
            closed("研发授权已经给出")
        } else {
            Ok(())
        };
    }
    if d["signed"] == true {
        return closed("本项已经有决定");
    }
    if let Some(reason) = d["opinion_error"].as_str() {
        return Err(err(
            "storage_busy",
            format!("验收意见暂时无法核对：{reason}"),
        ));
    }
    if domains::release::opinion::rejects(&d["opinion"]) {
        return closed("验收意见已变为不接纳，由主管安排返工");
    }
    Ok(())
}

/// Why a waiting decision is with the manager instead of a person. The opinion says that
/// it is; the manager's own list says who moves next.
fn withheld(d: &Value, manager: &Value) -> Option<Value> {
    let kind = &d["kind"];
    if let Some(error) = d["opinion_error"].as_str() {
        return Some(json!({"kind":kind,"reason":error,"items":[]}));
    }
    let opinion = &d["opinion"];
    domains::release::opinion::rejects(opinion).then(|| {
        let shown = domains::release::opinion::public(opinion);
        let (by, next) = next_move(&d["execution_id"], manager);
        json!({"kind":kind,"reason":format!("验收意见为不接纳，{next}"),"by":by,"items":shown["blocking"]})
    })
}

/// Who has to move for one execution, in the words of the manager's list.
fn next_move(execution: &Value, manager: &Value) -> (&'static str, String) {
    let rows = |key: &str| manager[key].as_array().into_iter().flatten();
    let about = |row: &&Value| {
        row["execution_id"] == *execution || row["blocked_execution_id"] == *execution
    };
    if rows("next").any(|row| row["optional"] != true && about(&row)) {
        return ("manager", "主管正在安排返工".into());
    }
    if manager["run_state"] == "needs_attention"
        || manager["status"].as_str().is_some_and(|s| s != "active")
    {
        let reason = manager["reason"].as_str().unwrap_or_default();
        return (
            "person",
            format!("主管已停下，请在主管页恢复。停因：{reason}"),
        );
    }
    match rows("waiting").find(about) {
        Some(row) => (
            "others",
            format!("正在等{}", row["missing"].as_str().unwrap_or("流程事件")),
        ),
        None => ("manager", "主管正在安排返工".into()),
    }
}

fn snapshot(w: &Workspace, r: &Value) -> Result<Value> {
    let root = r["workflows"][0].as_str().ok_or_else(denied)?;
    super::super::approval::ensure(w, r, root)?;
    let unattended = super::super::approval::unattended(w, r, root)?;
    let mut v = decided(w, r)?;
    if v["progress"].is_null() {
        let root = r["workflows"][0].as_str().ok_or_else(denied)?;
        let engine = w.project_engine(Some(text(r, "project_id")?))?;
        let waiting = engine.planning_requires_recovery(planning_owner(r, root)?, root)?;
        v["progress"] = json!({"status":"planning","waiting_recovery":waiting});
    }
    let questions=v["questions"].as_array().ok_or_else(invalid)?.iter().map(|q|
        json!({"text":q["text"],"proof":hash(&(&q["execution_id"],&q["turn_id"],&q["text"]))})).collect::<Vec<_>>();
    let manager = authority::controller(w, r)?;
    let mut held = Vec::new();
    let mut decisions = Vec::new();
    for d in v["decisions"].as_array().ok_or_else(invalid)? {
        if !active(d) {
            continue;
        }
        let mut row = json!({"kind":d["kind"],"proof":proof(d),"signed":d["signed"],"authorized":d["authorization"].is_object(),
            "confirmation_id":d["confirmation_id"],"status":d["status"],"contract":d["data"]["contract"],"model_revision":d["data"]["model_revision"],
            "mode":d["data"]["delivery_route"],"domain":d["data"]["blueprint"]["domain"],
            "decided_by":d["decided_by"]});
        if d["signed"] != true {
            // Rejected output never reaches a person, whether or not the
            // manager already has a rework running.
            if let Some(reason) = withheld(d, &manager) {
                held.push(reason);
                continue;
            }
            if unattended {
                held.push(json!({"kind":d["kind"],"silent":true,"items":[],
                    "reason":"提交时已选择静默，由主管依据验收意见决定"}));
                continue;
            }
            row["opinion"] = domains::release::opinion::public(&d["opinion"]);
            let signer = role(r, d, "decide")?;
            row["audit_ready"] = d["audit"]["ready"].clone();
            // The exact refusal, so the coordinator and the signer act on the
            // real cause instead of guessing at the design.
            if d["audit"]["ready"] == false {
                row["audit_reason"] = d["audit"]["reason"].clone();
            }
            row["document"] = review_for(r, &v, d, signer);
            row["scope_valid"] = json!(definition(&v, d).is_some_and(|h1| pilot_matches(r, h1)));
        } else if d["authorization"].is_null()
            && let Ok(signer) = role(r, d, "authorize")
        {
            row["development_granted"] = json!(authority::granted(r, d));
            row["document"] = review_for(r, &v, d, signer);
        }
        decisions.push(row);
    }
    let jobs=v["items"].as_array().ok_or_else(invalid)?.iter().map(|entry|{
        let job=&entry["value"];
        json!({"state":job["state"],"release_id":job["release_id"],"version":job["candidate"]["manifest"]["domain"]["version"],
                    "digest":job["installed_digest"],"first":job["first"]["root"],"sha256":job["first"]["sha256"],
                    "service":job["candidate"]["plan"]["service"], "service_version":job["candidate"]["plan"]["version"]})
    }).collect::<Vec<_>>();
    let bindings = r["contract"]["dependencies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| {
            let svc = d["service"].as_str()?;
            super::super::registry::destination(w, r, svc, d["version"].as_u64()?)
                .ok()
                .map(|_| svc)
        })
        .collect::<Vec<_>>();
    // Bindings that exist but name a package that was since reinstalled.
    let stale = super::super::binding_status(
        w,
        text(r, "project_id")?,
        text(r, "service")?,
        r["version"].as_u64().ok_or_else(invalid)?,
    )
    .map(|deps| {
        deps.into_iter()
            .filter(|d| d["status"] == "stale")
            .filter_map(|d| d["service"].as_str().map(str::to_owned))
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    Ok(
        json!({"bindings":bindings,"stale_bindings":stale,"progress":v["progress"],"questions":questions,"decisions":decisions,"held":held,"jobs":jobs,
            "controller":manager}),
    )
}
/// A private consultation may return only an explicitly exported, completed
/// port of its own workflow. The package cannot select an arbitrary step,
/// unsent draft or project record, or use this operation as approval evidence.
fn result_port(w: &Workspace, r: &Value, fixed: &Value) -> Result<Value> {
    use devdesk_core::extension_runtime::{WorkflowHeaderFacts, one, restored};
    use devdesk_domain::StepExecutionStatus;
    require(
        r["contract"]["internal"] == true && r["parent_request_id"].is_string(),
        "需要受托内部服务",
    )?;
    let engine = w.project_engine(Some(text(r, "project_id")?))?;
    let root = r["workflows"][0].as_str().ok_or_else(denied)?;
    let h = WorkflowHeaderFacts::read(&engine, root)?;
    require(
        h.instance.status == StepExecutionStatus::Completed
            && h.instance.owner_id == r["id"]
            && !h.instance.cancel_requested
            && h.instance.root_instance_id == root,
        "原受托流程尚未完成",
    )?;
    let binding = h
        .instance
        .plan
        .document
        .outputs
        .get(text(fixed, "port")?)
        .ok_or_else(denied)?;
    let step = h
        .instance
        .steps
        .iter()
        .find(|s| s.step == binding.step && s.status == StepExecutionStatus::Completed)
        .ok_or_else(denied)?;
    let id = step.outputs.get(&binding.port).ok_or_else(denied)?;
    let doc = restored(&engine, &one(engine.store.as_ref(), "governance", id)?)?;
    let data = &doc.data;
    let proof = &data["provenance"];
    require(
        doc.immutable
            && doc.r#type == "workflow_output"
            && doc.definition_id == step.id
            && data["execution_id"] == step.id
            && data["input_digest"] == step.input_digest
            && data["port"] == binding.port
            && data["delivery_ref"] == fixed["delivery_ref"]
            && proof["spec_refs"].as_array().is_some_and(|a| !a.is_empty())
            && proof["value_digest"] == hash(&data["value"]),
        "服务输出与冻结交付依据不符",
    )?;
    Ok(
        json!({"delivery":{"workflow_id":root,"execution_id":step.id,"output_id":id,"input_digest":step.input_digest,
        "delivery_ref":data["delivery_ref"],"spec_refs":proof["spec_refs"],"value_digest":proof["value_digest"]},
        "value":data["value"]}),
    )
}

fn principal(app: &App, r: &Value, subject: &str) -> Result<sessions::Principal> {
    if app.sessions.private_policy_active()? || r["status"] != "running" {
        return Err(denied());
    }
    Ok(sessions::Principal {
        channel: None,
        subject: subject.into(),
        source: "domain_service",
        operator: true,
        grant: None,
        membership: None,
        reviewers: None,
    })
}
/// The receipt of an operation whose card is no longer open.
fn closed_elsewhere(binding: &str) -> Value {
    let done = if binding == "respond" {
        "answered"
    } else {
        "applied"
    };
    json!({"closed":true,(done):false})
}
pub(super) fn execute(
    app: &App,
    r: &mut Value,
    target: &str,
    fixed: &Value,
    p: &Value,
) -> Result<Value> {
    let w = app.workspace()?;
    let project = text(r, "project_id")?;
    let root = r["workflows"][0].clone();
    if !owned(r, &root) || r["workflows"].as_array().is_none_or(|v| v.len() != 1) {
        return Err(denied());
    }
    let binding = text(fixed, "binding")?;
    match (binding, target) {
        ("snapshot", "query.workflow_release") => return snapshot(&w, r),
        ("result", "query.workflow_instance") => return result_port(&w, r, fixed),
        ("tickets", "query.workflow_delegation") => {
            let result = invoke(app, r, target, json!({"root":root}))?;
            let items=result["items"].as_array().ok_or_else(invalid)?.iter().map(|row|{
                let v=&row["value"];let q=&v["request"];
                json!({"delegation_id":v["id"],"status":v["status"],"entry":q["entry"],
                    "definition":v["source_basis"]["confirmation_id"],"request_key":q["request_key"],
                    "request_revision":q["revision"],"service":q["data"]["service"]})
            }).collect::<Vec<_>>();
            return Ok(json!({"items":items}));
        }
        ("respond", "workflow.step.input") => {
            let view = release(&w, r)?;
            let q = match question(&view, &p["proof"]) {
                // Answered in the workbench meanwhile.
                Err(e) if e.code == "interaction_closed" => {
                    return Ok(closed_elsewhere(binding));
                }
                found => found?,
            };
            let mut body = json!({"plan_revision_id":q["plan_revision_id"],"control_version":q["control_version"],
                "expected_step_revision":q["step_revision"],"step":q["step"],"execution_id":q["execution_id"],"input":p["input"].as_str().filter(|v|!v.trim().is_empty() && v.len()<=65536).ok_or_else(invalid)?});
            if let Some(files) = p["files"].as_array() {
                let refs = files
                    .iter()
                    .map(|id| {
                        let file = requests::find(r, id)?;
                        if file["kind"] != "input" {
                            return Err(denied());
                        }
                        Ok(file["reference"].clone())
                    })
                    .collect::<Result<Vec<_>>>()?;
                if !refs.is_empty() {
                    body["materials"] = json!(refs);
                }
            }
            // Bind the relay to the actual respondent, or to this service for
            // the bounded analytical job. Neither identity may sign a decision.
            let actor = if q["text"]
                .as_str()
                .is_some_and(|v| service_question(fixed, v))
            {
                format!("service:{}", text(r, "service")?)
            } else {
                let decision = r["decisions"]
                    .as_array()
                    .and_then(|a| a.last())
                    .ok_or_else(denied)?;
                if decision["role"] != "requester"
                    || decision["action"] != "answer"
                    || decision["answer_digest"] != hash(&r["receipt"]["answer"])
                    || r["receipt"]["answer"]["input"] != body["input"]
                {
                    return Err(denied());
                }
                text(decision, "subject")?.to_owned()
            };
            if let Some(note) = r["receipt"]["answer"]["suggestion"]
                .as_str()
                .filter(|v| !v.trim().is_empty())
            {
                body["input"] = json!(format!(
                    "{}\n\n独立改进建议，未经评审不得纳入本次业务规则或视为批准。\n{}",
                    body["input"].as_str().unwrap_or_default(),
                    note
                ));
            }
            let sender = principal(app, r, &actor)?;
            let (_, epoch) = w
                .domain_packages()?
                .project_binding(project)?
                .ok_or_else(denied)?;
            w.dispatch_http_rpc(target,json!({"project_id":project,"domain_epoch":epoch,"target":root,
                "command_id":super::super::runner::command(r,target)?,"expected_revision":q["revision"],"payload":body}),
                RequestOrigin::Operator(&sender))?;
            return Ok(json!({"answered":true}));
        }
        ("authorize", "domain.entity.put")
        | ("decide", "workflow.step.confirm")
        | ("rework", "workflow.step.rework") => (),
        ("notify", "orchestration.input") => return notify::execute(app, r, target, p),
        _ => return Err(denied()),
    }
    let view = decided(&w, r)?;
    // Somebody may have decided the same card in the workbench since the answer was taken.
    // After a crash it may also be this very answer, applied but not yet recorded. In both
    // cases nothing is dispatched now, and the package reads the workflow again.
    let Some(gate) = undecided(&view, &p["proof"], binding)? else {
        return Ok(closed_elsewhere(binding));
    };
    if binding == "authorize" && authority::granted(r, gate) {
        // The person who accepted H1 granted the default scope with it.
        let signer = authority::signer(r, gate)?;
        return authority::authorize(app, r, target, fixed, p, gate, &signer);
    }
    let approval = r["decisions"]
        .as_array()
        .and_then(|a| a.last())
        .cloned()
        .ok_or_else(denied)?;
    let signer = role(
        r,
        gate,
        if binding == "authorize" {
            "authorize"
        } else {
            "decide"
        },
    )?;
    if binding == "decide" {
        // A resumed execution must apply the same check to its stored receipt.
        approval::independent(
            r,
            text(&approval, "subject")?,
            &approval["asserted_subject"],
        )?;
    }
    if approval["role"] != signer
        || !matches_review(r, &view, gate, signer, &approval["sha256"])
        || r["signed"] == approval["interaction_id"]
        || (binding != "rework"
            && (approval["action"] != "approve"
                || gate["kind"] != fixed["decision"]
                || fixed["role"] != signer))
    {
        return Err(denied());
    }
    // The output may have been rejected between the answer and now. No dispatch
    // has happened: close this offer instead of retrying an impossible approval.
    if binding == "decide"
        && gate["status"] == "waiting_confirmation"
        && gate["signed"] != true
        && (gate["audit"]["ready"] == false || domains::release::opinion::rejects(&gate["opinion"]))
    {
        return Ok(closed_elsewhere(binding));
    }
    if binding != "rework" {
        require(
            gate["audit"]["ready"] != false,
            "当前审批稿尚未通过独立核对，请退回重审",
        )?;
        require(
            definition(&view, gate).is_some_and(|d| pilot_matches(r, d)),
            "当前业务定义的试点来源或组织与原申请不符，请退回重审",
        )?;
    }
    let actor = principal(app, r, text(&approval, "subject")?)?;
    let command = super::super::runner::command(r, target)?;
    let origin = RequestOrigin::Operator(&actor);
    let (_, epoch) = w
        .domain_packages()?
        .project_binding(project)?
        .ok_or_else(denied)?;
    if binding == "authorize" {
        let subject = text(&approval, "subject")?.to_owned();
        authority::authorize(app, r, target, fixed, p, gate, &subject)?;
    } else {
        let payload = if binding == "rework" {
            // An answer to the open question of a `needs_decision` opinion goes
            // back to the step that asked, like a return.
            if !matches!(approval["action"].as_str(), Some("return" | "answer"))
                || approval["answer_digest"] != hash(&r["receipt"]["answer"])
            {
                return Err(denied());
            }
            let instance = invoke(app, r, "query.workflow_instance", json!({"id":root}))?;
            let answer = &r["receipt"]["answer"];
            let (step, reason) = if answer.get("retest").is_some()
                && gate["kind"] == "acceptance"
                && answer["target"] != "model"
            {
                let step = repair_target(&instance["runtime"], gate)?;
                let engine = w.project_engine(Some(project))?;
                let reason = domains::release::retests::prepare_return(
                    &engine,
                    root.as_str().ok_or_else(denied)?,
                    gate,
                    answer,
                    Some(&approval),
                )?;
                (step, reason)
            } else {
                let step = return_target(&instance["runtime"], gate, fixed, answer)?;
                let reason = answer["reason"]
                    .as_str()
                    .filter(|str| !str.trim().is_empty())
                    .unwrap_or("退回当前审批稿，补充依据后重审");
                (step, reason.to_owned())
            };
            json!({"execution_id":step,"reason":reason,
                "plan_revision_id":instance["runtime"]["active_plan_revision_id"],
                "control_version":instance["runtime"]["control_version"],
                "expected_step_revision":instance["step_revisions"][step]})
        } else {
            json!({"step":gate["step"],"execution_id":gate["execution_id"],"input_digest":gate["input_digest"],
                "outputs":gate["outputs"],"accept_result":gate["accept_result"],"reason":gate["name"]})
        };
        w.dispatch_http_rpc(
            target,
            json!({"project_id":project,"domain_epoch":epoch,"target":root,
            "expected_revision":gate["revision"],"command_id":command,"payload":payload}),
            origin,
        )?;
        if binding == "decide" {
            // Only a signature on a document that showed the scope grants it.
            let shown = approval["sha256"] == hash(&review_for(r, &view, gate, signer));
            if shown {
                authority::record(r, gate, text(&approval, "subject")?);
            }
        }
    }
    r["signed"] = approval["interaction_id"].clone();
    Ok(json!({"applied":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_responses_only_match_declared_question_prefixes() {
        let binding = json!({"internal_question_prefix":"@probe"});
        for text in ["@probe {}", " @probe{}", "@probe\n{}"] {
            assert!(service_question(&binding, text));
        }
        for text in ["请问 @probe 是什么", "@probe_x {}", "@study {}"] {
            assert!(!service_question(&binding, text));
        }
        assert!(service_question(&json!({}), "@study {}"));
        assert!(!service_question(
            &json!({"internal_question_prefix":null}),
            "@study {}"
        ));
    }
    #[test]
    fn a_structured_return_finds_the_original_producer_only() {
        let gate = json!({"step":"judge","execution_id":"a","data":{"build_id":"b"}});
        let mut runtime = json!({"plan":{"document":{"steps":[{"key":"source","tags":["decision-source:current-definition"]}]}},
            "steps":[{"step":"judge","id":"a","status":"waiting_confirmation","inputs":{"candidate":{"build_id":"b"}}},
                {"step":"source","id":"run","status":"completed","outputs":{"result":"result"}}]});
        assert_eq!(repair_target(&runtime, &gate).unwrap(), "run");
        runtime["steps"][0]["inputs"]["candidate"]["build_id"] = json!("stale");
        assert!(repair_target(&runtime, &gate).is_err());
    }
    #[test]
    fn a_return_may_go_to_the_model_only_where_the_package_routes_it() -> Result<()> {
        let gate = json!({"kind":"acceptance","execution_id":"acc2","step":"acceptance"});
        let fixed = json!({"return_inputs":{"acceptance:model":"draft"}});
        let rt = json!({"steps":[{"id":"outline2","step":"outline","outputs":{"result":"sealed"},"status":"completed"},
            {"id":"acc2","step":"acceptance","status":"waiting_confirmation"}],
            "plan":{"document":{"steps":[{"key":"acceptance","inputs":{"draft":{"type":"source","source":{"step":"outline","port":"result"}}}}]}}});
        let model = json!({"target":"model"});
        assert_eq!(return_target(&rt, &gate, &fixed, &model)?, "outline2");
        // No target, or the implementation, stays at the gate's own step.
        assert_eq!(return_target(&rt, &gate, &fixed, &json!({}))?, "acc2");
        assert_eq!(
            return_target(&rt, &gate, &fixed, &json!({"target":"implementation"}))?,
            "acc2"
        );
        // A package that does not route the model refuses rather than guessing.
        assert!(return_target(&rt, &gate, &json!({}), &model).is_err());
        assert!(return_target(&rt, &gate, &fixed, &json!({"target":"elsewhere"})).is_err());
        Ok(())
    }
    #[test]
    fn return_resolves_only_the_declared_upstream_output() -> Result<()> {
        let gate = json!({"kind":"definition","execution_id":"check2","step":"check"});
        let fixed = json!({"return_inputs":{"definition":"draft"}});
        let mut rt = json!({"steps":[{"id":"author2","step":"author","outputs":{"result":"sealed"},"status":"completed"},
            {"id":"check2","step":"check","status":"waiting_confirmation"}],
            "plan":{"document":{"steps":[{"key":"check","inputs":{"draft":{"type":"source","source":{"step":"author","port":"result"}}}}]}}});
        assert_eq!(return_target(&rt, &gate, &fixed, &json!({}))?, "author2");
        assert_eq!(return_target(&rt, &gate, &json!({}), &json!({}))?, "check2");
        assert!(
            return_target(
                &rt,
                &gate,
                &json!({"return_inputs":{"definition":"author"}}),
                &json!({})
            )
            .is_err()
        );
        rt["steps"][0]["status"] = json!("running");
        assert!(return_target(&rt, &gate, &fixed, &json!({})).is_err());
        rt["steps"][0]["status"] = json!("completed");
        rt["steps"][1]["id"] = json!("check3");
        assert!(return_target(&rt, &gate, &fixed, &json!({})).is_err());
        Ok(())
    }
    #[test]
    fn pilot_scope_is_bound_to_the_owner_and_signed_on_release() {
        let d = json!({"kind":"definition","signed":true,"confirmation_id":"c",
            "data":{"verification":{"kind":"service","service":"example","version":1,"rollback_on_failure":true,
            "pilot":{"source":"site","organization":"customer","subject":"person","ttl_seconds":1800}}}});
        let release = json!({"kind":"release"});
        let view = json!({"decisions":[d]});
        let doc = review(&view, &release, "release_approver");
        assert_eq!(doc["content"]["pilot"]["rollback_on_failure"], true);
        assert_eq!(doc["content"]["pilot"]["source"], "site");
        assert!(!pilot_matches(
            &json!({"source":"site","organization":"other"}),
            &d
        ));
        assert!(!pilot_matches(
            &json!({"source":"other","organization":"customer"}),
            &d
        ));
        assert!(pilot_matches(
            &json!({"source":"site","organization":"customer"}),
            &d
        ));
    }

    /// The gate decides by the rule that was applied before anyone was asked to sign.
    #[test]
    fn an_outside_request_may_leave_its_first_order_to_the_local_operator() {
        let definition = |pilot: Value| json!({"kind":"definition","data":{"verification":{"kind":"service","pilot":pilot}}});
        let request = json!({"source":"site","subject":"applicant","organization":null});
        assert!(pilot_matches(
            &request,
            &definition(json!({"source":"host","subject":"local-owner"}))
        ));
        for pilot in [
            json!({"source":"host","subject":"somebody"}),
            json!({"source":"host","subject":"local-owner","organization":"customer"}),
            json!({"source":"elsewhere","subject":"person"}),
        ] {
            assert!(!pilot_matches(&request, &definition(pilot)));
        }
    }

    #[test]
    fn signed_clarifications_are_opt_in_and_exclude_internal_evidence() {
        let d = json!({"kind":"definition","data":{"resolutions":[{"id":"M4","topic":"exceptions",
            "resolution":"Reject missing values","evidence":"not for distribution","source":"private"}]}});
        let r = json!({"contract":{"operations":{"confirm":{"effect":"workflow","target":"workflow.step.confirm",
            "fixed":{"binding":"decide","role":"approver","decision":"definition","include_resolutions":true}}}}});
        let view = json!({});
        let doc = review_for(&r, &view, &d, "approver");
        assert_eq!(
            doc["content"]["resolutions"][0],
            json!({"id":"M4","topic":"exceptions","resolution":"Reject missing values"})
        );
        assert_eq!(
            review_for(&json!({}), &view, &d, "approver"),
            review(&view, &d, "approver")
        );
        assert!(
            review_for(&r, &view, &d, "developer_authorizer")["content"]["resolutions"].is_null()
        );
    }

    #[test]
    fn a_pending_inline_summary_still_requires_the_same_role_and_build() {
        let sha = "a".repeat(64);
        let view = json!({"builds":[{"value":{"build_id":"b","archive":{"sha256":sha},
            "sample":{"sha256":sha}, "plan":{"kind":"service","cases":[{"kind":"holdout"}]},
            "holdout_cases":{"passed":true},"trial":{"archive_sha256":sha,"cases":[]}}}]});
        let mut gate = json!({"kind":"acceptance","input_digest":"first",
            "data":{"build_id":"b","archive_sha256":sha,"sample_sha256":sha,"passed":true}});
        let r = json!({});
        let mut old = review_for(&r, &view, &gate, "approver");
        assert_eq!(old["content"]["trial"]["cases"]["holdout"]["passed"], 1);
        old["content"]["trial"]["cases"]["holdout"] = json!({"passed":0,"total":0});
        let saved = json!(hash(&old));
        assert!(matches_review(&r, &view, &gate, "approver", &saved));
        assert!(!matches_review(
            &r,
            &view,
            &gate,
            "release_approver",
            &saved
        ));
        gate["data"]["archive_sha256"] = json!("b".repeat(64));
        assert!(!matches_review(&r, &view, &gate, "approver", &saved));
    }

    #[test]
    fn new_documents_hide_private_review_text_but_existing_receipts_remain_bound() {
        let r = json!({});
        let view = json!({});
        let mut gate = json!({"kind":"acceptance","input_digest":"first",
            "data":{"summary":"private trial","checks":["private answer"],"passed":true}});
        let old = json!(hash(&review(&view, &gate, "approver")));
        let doc = review_for(&r, &view, &gate, "approver");
        assert_eq!(doc["content"], json!({"passed":true}));
        assert!(!doc.to_string().contains("private"));
        assert!(matches_review(&r, &view, &gate, "approver", &old));
        assert!(!matches_review(&r, &view, &gate, "release_approver", &old));
        let now = json!(hash(&doc));
        assert_ne!(old, now);
        assert!(matches_review(&r, &view, &gate, "approver", &now));
        gate["data"]["checks"] = json!(["changed"]);
        for digest in [old, now] {
            assert!(!matches_review(&r, &view, &gate, "approver", &digest));
        }
    }

    #[test]
    fn a_signature_binds_the_real_output_and_distinct_authority() {
        let d = json!({"kind":"d","instance_id":"i","execution_id":"e","input_digest":"a","outputs":{"result":"o"},
            "data":{"summary":"example","verification":{"cases":[{"kind":"holdout","expected":"sealed"}]}}});
        let a = document(&d, "approver");
        assert!(!a.to_string().contains("sealed"));
        assert_ne!(hash(&a), hash(&document(&d, "developer_authorizer")));
        let mut stale = d;
        stale["input_digest"] = json!("new");
        assert_ne!(hash(&a), hash(&document(&stale, "approver")));
    }

    fn judged(conclusion: &str, reason: &str) -> Value {
        let blocking = if conclusion == "reject" {
            json!([{"id":"E3","reason":reason,"responsible_step":"implement"}])
        } else {
            json!([])
        };
        json!({"schema_version":1,"decision_point":"acceptance","subject":{},"criteria":[],
            "blocking":blocking,"deferred":[],"conclusion":conclusion,"reasons":[reason],
            "reviewers":[],"computed_at":1})
    }

    #[test]
    fn a_rejected_output_is_never_offered_and_an_open_offer_is_withdrawn() {
        let manager = json!({"status":"active","run_state":"running","next":[{"execution_id":"run"}],"waiting":[]});
        let mut d = json!({"kind":"acceptance","signed":false,"opinion":judged("accept","通过")});
        assert!(withheld(&d, &manager).is_none());
        offered(&d, "decide").unwrap();
        d["opinion"] = judged("reject", "留验未达标");
        // Whether a rework is already running is not even asked.
        let held = withheld(&d, &manager).unwrap();
        assert_eq!(held["items"][0]["responsible_step"], "implement");
        assert_eq!(
            offered(&d, "decide").unwrap_err().code,
            "interaction_closed"
        );
        // An open question is asked, not withheld.
        d["opinion"] = judged("needs_decision", "是否含税");
        assert!(withheld(&d, &manager).is_none());
        // Unreadable now: nobody is asked, and an open offer is kept.
        d["opinion"] = Value::Null;
        d["opinion_error"] = json!("存储忙");
        assert!(withheld(&d, &manager).is_some());
        assert_eq!(offered(&d, "decide").unwrap_err().code, "storage_busy");
        // Somebody else decided meanwhile.
        d["signed"] = json!(true);
        assert_eq!(
            offered(&d, "decide").unwrap_err().code,
            "interaction_closed"
        );
        d["authorization"] = json!({"destination":"p"});
        assert_eq!(
            offered(&d, "authorize").unwrap_err().code,
            "interaction_closed"
        );
    }

    /// The approver signs on the service page while an operator confirms the same card in the
    /// workbench. The answer has nothing left to decide, and retrying it could never succeed.
    #[test]
    fn an_answer_whose_card_was_decided_elsewhere_has_nothing_left_to_decide() {
        let card = json!({"kind":"release","instance_id":"i","execution_id":"e","input_digest":"a",
            "outputs":{"result":"o"},"confirmation_id":null,"signed":false,"status":"waiting_confirmation"});
        let token = json!(proof(&card));
        let view = json!({"decisions":[card.clone()]});
        for binding in ["decide", "rework", "authorize"] {
            assert_eq!(undecided(&view, &token, binding).unwrap(), Some(&card));
        }
        let mut confirmed = card.clone();
        confirmed["signed"] = json!(true);
        confirmed["status"] = json!("completed");
        confirmed["confirmation_id"] = json!("by-the-operator");
        let view = json!({"decisions":[confirmed]});
        for binding in ["decide", "rework", "authorize"] {
            assert_eq!(undecided(&view, &token, binding).unwrap(), None);
        }
        // The step left the gate without a new confirmation record.
        let mut accepted = card;
        accepted["signed"] = json!(true);
        let view = json!({"decisions":[accepted.clone()]});
        assert_eq!(undecided(&view, &token, "decide").unwrap(), None);
        // The scope of an accepted definition is authorized after it was signed.
        accepted["confirmation_id"] = json!("mine");
        let token = json!(proof(&accepted));
        let view = json!({"decisions":[accepted.clone()]});
        assert_eq!(
            undecided(&view, &token, "authorize").unwrap(),
            Some(&accepted)
        );
    }

    #[test]
    fn a_closed_card_answers_with_a_receipt_packages_can_be_tested_with() {
        for (binding, done) in [
            ("respond", "answered"),
            ("decide", "applied"),
            ("rework", "applied"),
            ("authorize", "applied"),
        ] {
            let receipt = closed_elsewhere(binding);
            assert_eq!(receipt[done], false);
            let wrong = crate::services::receipts::misfits(
                "workflow",
                binding,
                &receipt,
                &["closed", done],
            );
            assert!(wrong.is_empty(), "{binding}: {wrong:?}");
        }
    }

    #[test]
    fn a_withheld_decision_says_who_moves_next_from_the_managers_list() {
        let run = json!("run");
        let manager = |next: Value, waiting: Value| json!({"status":"active","run_state":"waiting","next":next,"waiting":waiting});
        let rework = manager(json!([{"blocked_execution_id":"run"}]), json!([]));
        assert_eq!(next_move(&run, &rework).0, "manager");
        let held = manager(
            json!([{"execution_id":"run","optional":true}]),
            json!([{"execution_id":"run","missing":"人工签核"}]),
        );
        assert_eq!(next_move(&run, &held), ("others", "正在等人工签核".into()));
        let mut stopped = manager(json!([]), json!([]));
        stopped["run_state"] = json!("needs_attention");
        stopped["reason"] = json!("状态没有变化");
        let (by, text) = next_move(&run, &stopped);
        assert!(by == "person" && text.contains("状态没有变化"));
    }

    #[test]
    fn a_decision_is_bound_to_the_opinion_it_was_made_on() {
        let (r, view) = (json!({}), json!({}));
        let mut d = json!({"kind":"definition","input_digest":"a","data":{"summary":"s"},
            "opinion":judged("accept","通过"),"development":{"included":true,"team":"internal"}});
        let shown = json!(hash(&review_for(&r, &view, &d, "approver")));
        assert!(matches_review(&r, &view, &d, "approver", &shown));
        // Computed again later with the same findings: the same document.
        d["opinion"]["computed_at"] = json!(2);
        assert!(matches_review(&r, &view, &d, "approver", &shown));
        d["opinion"]["reasons"] = json!(["又多了一项说明"]);
        assert!(!matches_review(&r, &view, &d, "approver", &shown));
        // A prompt issued before opinions existed is still answered.
        let mut older = d.clone();
        older["opinion"] = Value::Null;
        older["development"] = Value::Null;
        let old = json!(hash(&review_for(&r, &view, &older, "approver")));
        assert!(matches_review(&r, &view, &d, "approver", &old));
    }
}
