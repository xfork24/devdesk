//! Trusted workbench entry and package-defined intake effects.
//!
//! An operation only selects capabilities declared by the installed package.
//! The resolved call still passes through ordinary session admission, bridge
//! authority, version checks, operator confirmation and command receipts.
use super::{
    App, DomainPackages, Error, Result, Value, Workspace, denied, invalid, json, receipts, require,
    text,
};
use crate::{domain_sandbox, domains, workspace::RequestOrigin};
use devdesk_core::rpc_contracts::{Access, contract};
pub(crate) mod state;

fn operation<'a>(catalog: &'a [Value], p: &Value, name: &str) -> Result<&'a Value> {
    catalog
        .iter()
        .find(|s| s["id"] == p["service"] && s["version"] == p["version"])
        .and_then(|s| s["operations"].get(name))
        .ok_or_else(denied)
}

fn bind(op: &Value, method: &str, p: &Value) -> Result<(String, Value)> {
    let target = text(op, "target")?;
    let expected = match contract(target).map(|c| c.access) {
        Some(Access::Read) => "query",
        Some(Access::Mutation) => "command",
        _ => return Err(denied()),
    };
    if !op["effect"].is_null()
        || op["kind"] != expected
        || method.strip_prefix("service.") != Some(expected)
        || target.starts_with("service.")
    {
        return Err(denied());
    }
    let mut input = p["input"].as_object().ok_or_else(invalid)?.clone();
    for key in ["project_id", "command_id", "expected_revision"] {
        if let Some(value) = p.get(key) {
            if input.get(key).is_some_and(|v| v != value) {
                return Err(denied());
            }
            input.insert(key.into(), value.clone());
        }
    }
    if let Some(project) = input
        .get("payload")
        .and_then(|payload| payload.get("project_id"))
        && !project.is_null()
        && project != &p["project_id"]
    {
        return Err(denied());
    }
    if let Some(fixed) = op["fixed"].as_object() {
        for (key, value) in fixed {
            if matches!(
                key.as_str(),
                "project_id"
                    | "command_id"
                    | "expected_revision"
                    | "domain_epoch"
                    | "epoch"
                    | "domain_id"
                    | "actor"
                    | "grant"
                    | "subject_id"
                    | "signer"
                    | "operator"
            ) || input.get(key).is_some_and(|v| v != value)
            {
                return Err(denied());
            }
            input.insert(key.clone(), value.clone());
        }
    }
    if let Some(key) = op.get("project_entity") {
        // A stable resource key, never an authentication or content digest.
        // Clients may compare revisions but cannot select a different entity.
        if target != "domain.entity.put" || input.contains_key("entity_id") {
            return Err(denied());
        }
        let namespace = uuid::Uuid::parse_str(text(key, "namespace")?).map_err(|_| invalid())?;
        let name = format!("{}{}", text(key, "name_prefix")?, text(p, "project_id")?);
        let id = uuid::Uuid::new_v5(&namespace, name.as_bytes());
        input.insert("entity_id".into(), json!(id.to_string()));
    }
    let input = Value::Object(input);
    if let Some(schema) = op.get("input_schema") {
        DomainPackages::validate_service(schema, &input)?;
    }
    Ok((target.into(), input))
}

pub(crate) fn resolve(
    app: &App,
    method: &str,
    p: &Value,
    bridge: Option<&Value>,
) -> Result<(String, Value)> {
    let (catalog, epoch) = if let Some(token) = bridge {
        (domain_sandbox::service_catalog(app, token)?, None)
    } else {
        let (_, epoch, catalog) = app
            .workspace()?
            .domain_packages()?
            .service_catalog(text(p, "project_id")?)?;
        (catalog, Some(epoch))
    };
    let op = operation(&catalog, p, text(p, "operation")?)?;
    let (target, mut input) = bind(op, method, p)?;
    if let Some(epoch) = epoch {
        let project = text(p, "project_id")?;
        let (domain, active_epoch) = app
            .workspace()?
            .domain_packages()?
            .project_binding(project)?
            .ok_or_else(denied)?;
        if active_epoch != epoch {
            return Err(denied());
        }
        for key in ["domain_epoch", "epoch"] {
            if input.get(key).is_some_and(|v| v != epoch) {
                return Err(devdesk_domain::err(
                    "stale_domain_epoch",
                    "领域已切换，请重新读取",
                ));
            }
        }
        input["domain_epoch"] = json!(epoch);
        input["domain_id"] = json!(domain);
        if target.starts_with("domain.") || target.starts_with("query.domain.") {
            input["epoch"] = json!(epoch);
        }
    }
    Ok((target, input))
}

/// Whether a configuration starts the package workflow `entry`. A project that replaced
/// the workflow keeps the one it replaced as `base_workflow_ref`.
fn uses_entry(configuration: &Value, entry: &str) -> bool {
    configuration["base_workflow_ref"]
        .as_str()
        .or_else(|| configuration["workflow_ref"].as_str())
        == Some(entry)
}

/// The package a project runs now, with the operations this request may use on it.
struct Bound {
    domain: String,
    epoch: u64,
    digest: String,
    catalog: Vec<Value>,
}

impl Bound {
    fn to(w: &Workspace, project: &str, request: &Value) -> Result<Self> {
        let packages = w.domain_packages()?;
        let (digest, epoch, catalog) = packages.service_catalog(project)?;
        require(request["project_id"] == project, "接单版本已变化")?;
        // Enabling another package version does not touch running requests. One that
        // started on an earlier package keeps that package's code (`service_step`) and
        // the operations it was accepted with. The Host still checks every write
        // against the types and workflows that are active now.
        let catalog = if request["digest"] == digest {
            catalog
        } else {
            vec![request["contract"].clone()]
        };
        let (domain, active_epoch) = packages.project_binding(project)?.ok_or_else(denied)?;
        if active_epoch != epoch {
            return Err(denied());
        }
        Ok(Self {
            domain,
            epoch,
            digest,
            catalog,
        })
    }
}

// A handler may create a new item of its declared type and start its own
// item's configured workflow. Neither the item identifier nor launch settings
// come from the website. Every effect reuses a stable command on recovery.
pub(crate) fn execute(app: &App, project: &str, request: &Value, effect: &Value) -> Result<Value> {
    let w = app.workspace()?;
    let packages = w.domain_packages()?;
    let Bound {
        domain,
        epoch,
        digest,
        catalog,
    } = Bound::to(&w, project, request)?;
    let name = text(effect, "operation")?;
    let op = operation(&catalog, request, name)?;
    let id = text(request, "id")?;
    let pilot = matches!(op["effect"].as_str(), Some("state_get" | "state_put"))
        && super::release::state_pilot(&w, request, &domain, epoch, &digest)?;
    packages.require_project_admission(project, pilot)?;
    let origin = RequestOrigin::DomainFrame(&domain);
    let mut params = json!({"domain_id":domain,"epoch":epoch,"domain_epoch":epoch,"project_id":project,
        "command_id":format!("service:{id}:{name}"),"entity_id":id});
    let target = text(op, "target")?;
    let command = format!("service:{id}:{name}");
    let submitted = domains::preflight::Request {
        project,
        id,
        command: &command,
        service: &request["contract"],
        input: &request["input"],
        files: request["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|file| file["kind"] == "input")
            .map(|file| file["reference"].clone())
            .collect(),
    };
    match (op["effect"].as_str(), target) {
        (Some("status"), domains::preflight::RPC) => {
            domains::preflight::run(&w, &domains::preflight::Local, &submitted)
        }
        (Some("intake"), "domain.entity.put") => {
            params["expected_revision"] = json!(0);
            params["type_ref"] = json!(text(&op["fixed"], "type_ref")?);
            params["data"] = effect["data"].clone();
            require(params["data"].is_object(), "接单需要业务内容")?;
            let entity = domains::dispatch(app, target, params, origin)?;
            Ok(receipts::entity(&entity))
        }
        (Some("start"), "domain.workflow.start") => {
            domains::preflight::admit(&w, &domains::preflight::Local, &submitted)?;
            params["expected_revision"] = json!(1);
            // A project may run this entry through its own Standard, or put another
            // workflow in its place. A project still on an earlier entry keeps its
            // settings: only the new item adopts the entry this package publishes.
            if let Some(workflow) = op["fixed"]["workflow_ref"].as_str() {
                let standard = text(&op["fixed"], "standard_ref")?;
                let engine = w.project_engine(Some(project))?;
                let selection = || {
                    engine.query(
                        "query.work_configuration",
                        &json!({"owner_id":id,"view":"start"}),
                        1,
                    )
                };
                let selected = selection()?;
                let selected = &selected["configuration"];
                require(selected.is_object(), "请先选择项目执行配置")?;
                if !uses_entry(&selected["data"], workflow) {
                    require(
                        selected["type"] != "work_configuration",
                        "事项已经选择其他执行配置",
                    )?;
                    // Only the freshly created item can adopt this package's
                    // published entry; never change project or operator settings.
                    if app.sessions.private_policy_active()? {
                        return Err(denied());
                    }
                    let principal = crate::sessions::Principal {
                        channel: None,
                        subject: format!("service:{}", text(request, "service")?),
                        source: "domain_service",
                        operator: true,
                        grant: None,
                        membership: None,
                        reviewers: None,
                    };
                    w.dispatch_http_rpc("work.configuration.update", json!({
                        "project_id":project,"domain_epoch":epoch,"target":id,
                        "command_id":format!("service:{id}:entry"),
                        "expected_revision":1,"payload":{"workflow_ref":workflow,"standard_ref":standard}
                    }),RequestOrigin::Operator(&principal))?;
                }
                let frozen = selection()?;
                let config = &frozen["configuration"];
                require(
                    uses_entry(&config["data"], workflow),
                    "未采用本服务指定的工作入口",
                )?;
                params["work_configuration_ref"] = json!(text(config, "id")?);
                params["expected_revision"] = engine.read_domain_entity(id)?["revision"].clone();
            }
            let result = domains::dispatch(app, target, params, origin)?;
            if let Some(root) = result["execution_id"].as_str() {
                super::approval::ensure(&w, request, root)?;
            }
            Ok(receipts::started(&result, id))
        }
        (Some("status"), "query.domain.extension_targets") => {
            let input = &request["input"];
            let digest = if request["contract"]["catalog"] == true {
                text(&input["target"], "baseline_ref")?
            } else {
                text(input, "target_digest")?
            };
            let baseline = packages.extension_targets(&domain, Some(digest))?;
            if request["contract"]["catalog"] == true {
                super::registry::check_target(&w, request, text(&baseline, "id")?)?;
                let business = text(&input["target"], "business_id")?;
                let exists = baseline["businesses"]
                    .as_array()
                    .ok_or_else(invalid)?
                    .iter()
                    .any(|row| row["id"] == business);
                require(
                    matches!(
                        (input["intent"].as_str(), exists),
                        (Some("add"), false) | (Some("modify"), true)
                    ),
                    "业务标识与变更意图不一致",
                )?;
            }
            require(
                baseline["active"] == true && baseline["digest"] == digest,
                "领域包基线已变化，请重新选择并确认",
            )?;
            let engine = w.project_engine(Some(project))?;
            domains::with_signed_cases(&engine, baseline)
        }
        (Some("status"), "query.workflow_instance") => {
            let execution = text(effect, "execution_id")?;
            require(
                request["workflows"]
                    .as_array()
                    .is_some_and(|rows| rows.contains(&json!(execution))),
                "执行不属于此请求",
            )?;
            let view = w.dispatch_http_rpc(
                target,
                json!({"domain_id":domain,"domain_epoch":epoch,"project_id":project,"id":execution}),
                origin,
            );
            match view {
                Ok(view) => {
                    let receipt = approved_output(&view.value, &op["fixed"])?;
                    let asked = w
                        .project_engine(Some(project))?
                        .workflow_open_questions(execution)?;
                    Ok(asking(receipt, asked))
                }
                Err(error) => unplanned(error, || {
                    w.project_engine(Some(project))?.planning(id, execution)
                }),
            }
        }
        (Some("track"), "domain.entity.put") => {
            let execution = text(effect, "execution_id")?;
            require(
                request["workflows"].as_array().is_some_and(|rows| {
                    rows.iter()
                        .any(|r| r == execution || r["execution_id"] == execution)
                }),
                "执行不属于此请求",
            )?;
            params["entity_id"] = json!(execution);
            params["expected_revision"] = json!(0);
            // One tracking record per execution: a second tracked execution of
            // the same request is a new write, not a replay of the first.
            params["command_id"] = json!(format!("service:{id}:{name}:{execution}"));
            params["type_ref"] = json!(text(&op["fixed"], "type_ref")?);
            params["data"] = effect["data"].clone();
            let entity = domains::dispatch(app, target, params, origin)?;
            Ok(receipts::entity(&entity))
        }
        // Cross-request service state: one entity of the package's own type per
        // service-chosen key, read and written with optimistic revisions.
        (Some("state_get"), "query.domain.entity") => {
            let (key, entity) = state_entity(&domain, request, effect)?;
            let engine = w.project_engine(Some(project))?;
            match engine.read_domain_entity(&entity) {
                Ok(found) => {
                    require(
                        found["type_ref"] == op["fixed"]["type_ref"],
                        "服务状态的对象类型与声明不符",
                    )?;
                    Ok(receipts::state(&key, Some(&found)))
                }
                Err(e) if e.code == "not_found" => Ok(receipts::state(&key, None)),
                Err(e) => Err(e),
            }
        }
        (Some("state_put"), "domain.entity.put") => {
            let (key, entity) = state_entity(&domain, request, effect)?;
            let expected = effect["expected_revision"].as_u64().ok_or_else(|| {
                super::err("invalid_params", "写入服务状态需要 expected_revision")
            })?;
            params["entity_id"] = json!(entity);
            params["expected_revision"] = json!(expected);
            params["command_id"] = json!(format!("service:{id}:{name}:{key}:{expected}"));
            params["type_ref"] = json!(text(&op["fixed"], "type_ref")?);
            params["data"] = effect["data"].clone();
            require(params["data"].is_object(), "服务状态需要对象内容")?;
            receipts::state_written(&key, effect, domains::dispatch(app, target, params, origin))
        }
        _ => Err(denied()),
    }
}

/// The entity that holds a service's state under `effect.key`: derived from
/// the domain, the service and the key, so services never share state.
pub(super) fn state_entity(
    domain: &str,
    request: &Value,
    effect: &Value,
) -> Result<(String, String)> {
    let key = effect["key"]
        .as_str()
        .filter(|k| !k.trim().is_empty() && k.chars().count() <= 128)
        .ok_or_else(|| super::err("invalid_params", "服务状态需要 1 至 128 个字符的 key"))?;
    let digest = super::hash(&("service-state", domain, &request["service"], key));
    let bytes: Vec<u8> = (0..16)
        .map(|i| u8::from_str_radix(&digest[2 * i..2 * i + 2], 16).unwrap_or(0))
        .collect();
    let uuid = uuid::Builder::from_slice(&bytes)
        .map_err(|_| invalid())?
        .with_version(uuid::Version::SortRand)
        .into_uuid();
    Ok((key.to_owned(), uuid.to_string()))
}

/// A manager plans before the workflow it reserved exists. Until then the step has nothing
/// to read, which is progress and not an error of the request.
fn unplanned(error: Error, planning: impl FnOnce() -> Result<Option<bool>>) -> Result<Value> {
    if !matches!(error.code.as_str(), "not_found" | "read_projection_pending") {
        return Err(error);
    }
    match planning()? {
        Some(stopped) => Ok(json!({"status":"planning","waiting_recovery":stopped})),
        None => Err(error),
    }
}

/// Adds what the run asks a person. A delivered result no longer depends on an answer.
fn asking(mut receipt: Value, questions: Vec<String>) -> Value {
    if receipt["delivery"].is_null() && !questions.is_empty() {
        receipt["questions"] = json!(questions);
    }
    receipt
}

// Only expose the selected port, never the workflow, private discussion or
// tool log. A human gate must refer to the exact current step and its outputs.
fn approved_output(view: &Value, fixed: &Value) -> Result<Value> {
    let runtime = &view["runtime"];
    let pending = json!({"status":runtime["status"]});
    let Some(steps) = runtime["steps"].as_array() else {
        return Ok(pending);
    };
    let current = |key: &Value| steps.iter().rev().find(|s| s["step"] == *key);
    let (Some(delivery), Some(gate)) = (current(&fixed["step"]), current(&fixed["approval"]))
    else {
        return Ok(pending);
    };
    let approval = &view["completion_status"][text(gate, "id")?]["confirmation"];
    if delivery["status"] != "completed"
        || gate["status"] != "completed"
        || !approval.is_object()
        || approval["outputs"] != gate["outputs"]
        || approval["input_digest"] != gate["input_digest"]
    {
        return Ok(pending);
    }
    let selected = text(&delivery["outputs"], text(fixed, "port")?)?;
    let output = &view["outputs"][selected];
    require(
        output["execution_id"] == delivery["id"] && !output["value"].is_null(),
        "交付来源与执行不一致",
    )?;
    Ok(
        json!({"status":runtime["status"],"delivery":output["value"],"approval_digest":super::hash(approval),"output_digest":super::hash(&output["value"])}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delivery_is_bound_to_the_current_signed_output() {
        let selector = json!({"step":"draft","approval":"gate","port":"result"});
        let mut view = json!({"runtime":{"status":"running","steps":[{"id":"a","step":"draft","status":"completed","outputs":{"result":"o"}},
            {"id":"b","step":"gate","status":"completed","outputs":{"result":"proof"},"input_digest":"digest"}]},
            "completion_status":{"b":{"confirmation":{"input_digest":"digest","outputs":{"result":"proof"}}}},
            "outputs":{"o":{"execution_id":"a","value":{"text":"signed"}}}});
        let approved = approved_output(&view, &selector).unwrap();
        assert_eq!(approved["delivery"]["text"], "signed");
        for receipt in [&approved, &json!({"status":"running"})] {
            let shape = "status query.workflow_instance";
            assert_eq!(
                receipts::misfits("business", shape, receipt, &["status"]),
                Vec::<String>::new()
            );
        }
        let asked = || vec!["以哪张表为准？".to_owned()];
        assert!(asking(approved, asked()).get("questions").is_none());
        view["completion_status"]["b"]["confirmation"]["input_digest"] = json!("stale");
        let pending = approved_output(&view, &selector).unwrap();
        assert!(pending["delivery"].is_null());
        assert!(asking(pending.clone(), vec![]).get("questions").is_none());
        let pending = asking(pending, asked());
        assert_eq!(pending["questions"], json!(["以哪张表为准？"]));
        assert_eq!(
            receipts::misfits(
                "business",
                "status query.workflow_instance",
                &pending,
                &["status"]
            ),
            Vec::<String>::new()
        );
    }
    #[test]
    fn a_workflow_its_manager_still_plans_is_progress() {
        let missing = |code: &str| super::super::err(code, "工作流不属于本次请求的项目");
        for stopped in [false, true] {
            let receipt = unplanned(missing("not_found"), || Ok(Some(stopped))).unwrap();
            assert_eq!(receipt["status"], "planning");
            assert_eq!(receipt["waiting_recovery"], stopped);
            let shape = "status query.workflow_instance";
            assert!(receipts::misfits("business", shape, &receipt, &["status"]).is_empty());
        }
        // Somebody else's workflow, and any other failure, stay what they are.
        let foreign = unplanned(missing("not_found"), || Ok(None)).unwrap_err();
        assert_eq!(foreign.code, "not_found");
        let denied = unplanned(missing("permission_denied"), || Ok(Some(false))).unwrap_err();
        assert_eq!(denied.code, "permission_denied");
    }
    #[test]
    fn project_singleton_has_a_stable_server_owned_key() {
        let op = json!({"target":"domain.entity.put","kind":"command",
            "fixed":{"type_ref":"sample.settings:1"},
            "project_entity":{"namespace":"6ba7b810-9dad-11d1-80b4-00c04fd430c8","name_prefix":"www."}});
        let mut p = json!({"project_id":"example.org", "input":{}});
        let id =
            |p: &Value| bind(&op, "service.command", p).map(|(_, args)| args["entity_id"].clone());
        let first = id(&p).unwrap();
        assert_eq!(first, "74738ff5-5367-5958-9aee-98fffdcd1876");
        p["project_id"] = json!("other");
        assert_ne!(id(&p).unwrap(), first);
        p["input"]["entity_id"] = first;
        assert!(id(&p).is_err());
    }

    #[test]
    fn short_operations_preserve_authority_and_reject_effects() {
        let op = json!({"target":"domain.entity.put","kind":"command","fixed":{"type_ref":"sample.item:1"}});
        let p =
            json!({"project_id":"p","command_id":"once","input":{"data":{},"expected_revision":0}});
        let (target, args) = bind(&op, "service.command", &p).unwrap();
        assert_eq!(target, "domain.entity.put");
        assert_eq!(args["command_id"], "once");
        assert_eq!(args["expected_revision"], 0);
        assert_eq!(args["type_ref"], "sample.item:1");
        for input in [
            json!({"type_ref":"sample.unrelated:1"}),
            json!({"project_id":"other"}),
            json!({"command_id":"other"}),
            json!({"payload":{"project_id":"other"}}),
        ] {
            let mut conflict = p.clone();
            conflict["input"] = input;
            assert!(bind(&op, "service.command", &conflict).is_err());
        }
        assert!(bind(&op, "service.query", &p).is_err());
        let mut effect = op;
        for kind in ["intake", "workflow"] {
            effect["effect"] = json!(kind);
            assert!(bind(&effect, "service.command", &p).is_err());
        }
    }
}

#[cfg(test)]
mod state_tests {
    use super::*;

    #[test]
    fn a_service_state_key_names_one_entity_per_domain_service_and_key() {
        let request = json!({"service":"pkg.daily"});
        let effect = json!({"key":"2026-10-27"});
        let (key, first) = state_entity("pkg", &request, &effect).unwrap();
        assert_eq!(key, "2026-10-27");
        assert_eq!(state_entity("pkg", &request, &effect).unwrap().1, first);
        assert!(uuid::Uuid::parse_str(&first).is_ok_and(|u| u.to_string() == first));
        let other = json!({"service":"pkg.other"});
        assert_ne!(state_entity("pkg", &other, &effect).unwrap().1, first);
        assert_ne!(
            state_entity("pkg", &request, &json!({"key":"2026-10-28"}))
                .unwrap()
                .1,
            first
        );
        assert!(state_entity("pkg", &request, &json!({"key":" "})).is_err());
    }
}

#[cfg(test)]
mod entry_tests {
    use super::*;

    #[test]
    fn a_project_choice_on_the_same_entry_is_kept() {
        let entry = "demo.flow:2";
        for (configuration, kept) in [
            (json!({"workflow_ref":"demo.flow:2"}), true),
            (
                json!({"workflow_ref":"mine.flow:1","base_workflow_ref":"demo.flow:2"}),
                true,
            ),
            (
                json!({"workflow_ref":"demo.flow:1","base_workflow_ref":"demo.flow:1"}),
                false,
            ),
            (
                json!({"workflow_ref":"demo.flow:2","base_workflow_ref":"demo.other:1"}),
                false,
            ),
            (json!({"workflow_ref":null}), false),
        ] {
            assert_eq!(uses_entry(&configuration, entry), kept, "{configuration}");
        }
    }
}
