//! Narrow bindings from a package reducer to its own workflow tree.
mod gates;
pub(crate) use gates::delegated_service;
mod public_review;
use super::*;

/// Lets a test look around while the project's own store is at work.
#[cfg(test)]
pub(super) mod probe {
    type Look = Box<dyn Fn()>;
    thread_local!(static LOOK: std::cell::RefCell<Option<Look>> = const { std::cell::RefCell::new(None) });
    pub(crate) fn set(look: impl Fn() + 'static) {
        LOOK.with(|at| *at.borrow_mut() = Some(Box::new(look)));
    }
    pub(crate) fn hit() {
        LOOK.with(|at| {
            if let Some(look) = at.borrow().as_ref() {
                look();
            }
        });
    }
}

pub(super) fn validate_response(w: &Workspace, r: &Value, prompt: &Value) -> Result<()> {
    #[cfg(test)]
    probe::hit();
    gates::validate_response(w, r, prompt)
}
/// The manager of the request's own workflow, as the service may see it.
pub(super) fn manager(w: &Workspace, r: &Value) -> Result<Value> {
    #[cfg(test)]
    probe::hit();
    gates::manager(w, r)
}
pub(super) fn validate_retest(
    w: &Workspace,
    r: &Value,
    prompt: &Value,
    response: &Value,
) -> Result<()> {
    gates::validate_retest(w, r, prompt, response)
}
use crate::{domains, workspace::RequestOrigin};

fn owned(r: &Value, id: &Value) -> bool {
    id.is_string() && r["workflows"].as_array().is_some_and(|v| v.contains(id))
}
pub(super) fn invoke(app: &App, r: &Value, method: &str, mut p: Value) -> Result<Value> {
    let w = app.workspace()?;
    let project = text(r, "project_id")?;
    let (domain, epoch) = w
        .domain_packages()?
        .project_binding(project)?
        .ok_or_else(denied)?;
    let is_domain = domains::method(method);
    p["project_id"] = json!(project);
    p[if is_domain { "epoch" } else { "domain_epoch" }] = json!(epoch);
    if is_domain {
        p["domain_id"] = json!(domain);
    }
    if !method.starts_with("query.") {
        p["command_id"] = json!(super::runner::command(
            r,
            &format!("{}:{}", method, p["target"])
        )?);
    }
    for key in ["actor", "grant", "subject_id", "signer", "operator"] {
        if p.get(key).is_some() {
            return Err(denied());
        }
    }
    if p["payload"]
        .get("project_id")
        .is_some_and(|id| id != project)
    {
        return Err(denied());
    }
    let principal;
    let origin = if method == "workflow.cancel" {
        if !owned(r, &p["target"]) {
            return Err(denied());
        }
        let actor = r["cancelled_by"]
            .as_str()
            .or_else(|| r["decisions"].as_array()?.last()?["subject"].as_str())
            .ok_or_else(denied)?;
        principal = sessions::Principal {
            channel: None,
            subject: actor.to_owned(),
            source: "domain_service",
            operator: true,
            grant: None,
            membership: None,
            reviewers: None,
        };
        RequestOrigin::Operator(&principal)
    } else if matches!(method, "workflow.step.confirm" | "workflow.complete") {
        let d = r["decisions"]
            .as_array()
            .and_then(|v| v.last())
            .ok_or_else(denied)?;
        if d["role"] != "approver"
            || d["action"] != "approve"
            || d["sha256"].is_null()
            || (r["signed"] == d["interaction_id"]) != (method == "workflow.complete")
        {
            return Err(denied());
        }
        // A private project policy always takes precedence over a service grant.
        if app.sessions.private_policy_active()? {
            return Err(denied());
        }
        principal = sessions::Principal {
            channel: None,
            subject: text(d, "subject")?.into(),
            source: "domain_service",
            operator: true,
            grant: None,
            membership: None,
            reviewers: None,
        };
        RequestOrigin::Operator(&principal)
    } else {
        RequestOrigin::DomainFrame(&domain)
    };
    if is_domain {
        domains::dispatch(app, method, p, origin)
    } else {
        w.dispatch_http_rpc(method, p, origin).map(|o| o.value)
    }
}
pub(super) fn execute(app: &App, r: &mut Value, effect: &Value) -> Result<Value> {
    #[cfg(test)]
    probe::hit();
    let name = text(effect, "operation")?;
    let operations = r["contract"]["operations"]
        .as_object()
        .ok_or_else(invalid)?;
    let operation = operations.get(name).ok_or_else(denied)?;
    // Before dedicated workflow bindings, reducers used shared workbench
    // operations. Keep those contracts executable, including frozen requests.
    if operation["effect"] != "workflow"
        && (!operation["effect"].is_null()
            || operations.values().any(|op| op["effect"] == "workflow"))
    {
        return Err(denied());
    }
    let method = text(operation, "target")?.to_owned();
    let p = &effect["input"];
    if operation["effect"] == "workflow" && operation["fixed"]["binding"].is_string() {
        let fixed = operation["fixed"].clone();
        if matches!(
            fixed["binding"].as_str(),
            Some("delegate" | "delegate_start")
        ) {
            return super::offers::execute(app, r, &method, &fixed, p);
        }
        return gates::execute(app, r, &method, &fixed, p);
    }
    if operation["effect"] == "workflow" {
        if operation["fixed"]
            .as_object()
            .is_some_and(|fixed| fixed.iter().any(|(k, v)| p.get(k) != Some(v)))
        {
            return Err(denied());
        }
        if let Some(schema) = operation.get("input_schema") {
            DomainPackages::validate_service(schema, p)?;
        }
    }
    let jobs = r["jobs"].as_array().ok_or_else(invalid)?;
    let allowed = match method.as_str() {
        "domain.entity.put" => p["expected_revision"] == 0 && p["entity_id"].is_string(),
        "domain.workflow.start" => jobs.contains(&p["entity_id"]) && p["mode"] == "manual",
        "query.domain.workflow" => owned(r, &p["execution_id"]),
        "query.domain.entity" => r["certificates"]
            .as_array()
            .is_some_and(|ids| ids.contains(&p["entity_id"])),
        "query.domain.entities" => true,
        "query.workflow_instance" | "query.workflow_driver" => owned(r, &p["id"]),
        "query.workflow_materials" => jobs.contains(&p["owner_id"]),
        "workflow.step.dispatch"
        | "workflow.step.confirm"
        | "workflow.complete"
        | "workflow.cancel" => owned(r, &p["target"]),
        _ => false,
    };
    if !allowed {
        return Err(denied());
    }
    let result = invoke(app, r, &method, p.clone())?;
    match method.as_str() {
        "domain.entity.put" => r["jobs"]
            .as_array_mut()
            .unwrap()
            .push(p["entity_id"].clone()),
        "domain.workflow.start" => {
            require(
                result
                    .get("owner_id")
                    .is_none_or(|id| id == &p["entity_id"]),
                "所属对象不一致",
            )?;
            r["workflows"]
                .as_array_mut()
                .unwrap()
                .push(json!(text(&result, "execution_id")?));
            r["workflow_owners"][text(&result, "execution_id")?] = p["entity_id"].clone();
        }
        "workflow.step.confirm" => {
            r["signed"] =
                r["decisions"].as_array().unwrap().last().unwrap()["interaction_id"].clone();
        }
        "query.domain.workflow" => {
            if let Some(map) = result["domain_submission"]["entities"].as_object() {
                r["certificates"] =
                    json!(map.values().filter(|v| v.is_string()).collect::<Vec<_>>());
            }
        }
        _ => (),
    }
    Ok(result)
}
fn planning_owner<'a>(r: &'a Value, root: &str) -> Result<&'a str> {
    if let Some(owner) = r["workflow_owners"][root].as_str() {
        return Ok(owner);
    }
    // A business intake always uses its own request as the entity ID. For
    // older workflow operations only one unambiguous job can be recovered.
    match r["jobs"].as_array().ok_or_else(invalid)?.as_slice() {
        [] => text(r, "id"),
        [job] => job.as_str().ok_or_else(invalid),
        _ => Err(invalid()),
    }
}

#[test]
fn planning_owner_matches_the_original_start() {
    let mut r = json!({"id":"service-intake","jobs":[]});
    assert_eq!(planning_owner(&r, "reserved").unwrap(), "service-intake");
    r["jobs"] = json!(["a", "b"]);
    assert!(planning_owner(&r, "reserved").is_err());
    r["workflow_owners"] = json!({"reserved":"b"});
    assert_eq!(planning_owner(&r, "reserved").unwrap(), "b");
}

pub(super) fn stop(app: &App, r: &Value) -> Result<bool> {
    for id in r["workflows"].as_array().ok_or_else(invalid)? {
        let engine = app
            .workspace()?
            .project_engine(Some(text(r, "project_id")?))?;
        if !crate::domains::release::cancel_service(app, &engine, id.as_str().ok_or_else(invalid)?)?
        {
            return Ok(false);
        }
        let view = match invoke(
            app,
            r,
            "query.workflow_instance",
            json!({"id":id,"view":"status","step_offset":0}),
        ) {
            Err(error)
                if matches!(error.code.as_str(), "not_found" | "read_projection_pending") =>
            {
                let root = id.as_str().ok_or_else(invalid)?;
                let owner = planning_owner(r, root)?;
                let actor = r["cancelled_by"]
                    .as_str()
                    .or_else(|| r["decisions"].as_array()?.last()?["subject"].as_str())
                    .ok_or_else(denied)?;
                let context = devdesk_core::InvocationContext::operator(
                    Some(text(r, "project_id")?.into()),
                    actor.into(),
                    "domain_service",
                );
                if engine.stop_reserved_workflow(owner, root, &context)? {
                    continue;
                }
                return Ok(false);
            }
            other => other?,
        };
        let rt = &view["runtime"];
        if stopped(rt) {
            if matches!(rt["status"].as_str(), Some("cancelled" | "canceled"))
                && !engine.workflow_controller_stopped(id.as_str().ok_or_else(invalid)?)?
            {
                return Ok(false);
            }
            continue;
        }
        if rt["cancel_requested"] != true {
            invoke(
                app,
                r,
                "workflow.cancel",
                json!({"target":id,"expected_revision":view["record"]["revision"],
                "payload":{"control_version":rt["control_version"],"plan_revision_id":rt["active_plan_revision_id"],"reason":"服务请求已取消"}}),
            )?;
        }
        return Ok(false);
    }
    Ok(true)
}

fn stopped(rt: &Value) -> bool {
    // A manager can reopen a failed step. The root must still receive the
    // cancellation, even if its last execution returned an invalid delivery.
    matches!(
        rt["status"].as_str(),
        Some("cancelled" | "completed" | "canceled" | "terminated")
    )
}

#[test]
fn a_recoverable_failure_is_not_a_stop_receipt() {
    for status in ["failed", "running", "needs_reconciliation"] {
        for requested in [false, true] {
            assert!(!stopped(
                &json!({"status":status,"cancel_requested":requested})
            ));
        }
    }
    assert!(stopped(&json!({"status":"cancelled"})));
    assert!(stopped(&json!({"status":"completed"})));
}
