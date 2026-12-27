//! A bounded chain of same-bundle, explicitly granted private dependencies. Child transitions
//! live inside the parent's checkpoint. Thus only one lease and cancellation
//! authority can execute the chain, and no external API addresses the child.
use super::*;

type Transition = Outcome<(&'static str, Option<u64>)>;
type Settled = devdesk_domain::Result<(&'static str, Option<u64>)>;

pub(super) fn active(r: &Value) -> bool {
    r["child"]["status"] == "running"
}

fn authorize(c: &Cluster, r: &Value) -> Outcome<()> {
    let child = &r["child"];
    let grant = &c.cfg["internal_services"][text(child, "service")?];
    checked(
        grant["version"] == child["version"]
            && child["grant"] == hash(grant)
            && child["parent_request_id"] == r["id"]
            && child["digest"] == r["digest"]
            && child["project_id"] == r["project_id"],
        "nested_denied",
    )
}

pub(super) fn dispatch(
    c: &Cluster,
    bundle: &ServiceBundle,
    r: &Value,
) -> devdesk_domain::Result<Value> {
    authorize(c, r).map_err(coded)?;
    let child = &r["child"];
    checked(
        active(r) && child["step"].as_u64().is_some_and(|n| n < 64),
        "nested_limit",
    )
    .map_err(coded)?;
    kernel::decision::restore(child)?;
    if active(child) {
        return dispatch(c, bundle, child);
    }
    let next = bundle.advance_internal_from(&r["contract"], child)?;
    // Enforce this before any outer material, file or tool dispatch.
    checked(
        matches!(
            next["effect"]["kind"].as_str(),
            Some(
                "interaction"
                    | "complete"
                    | "continue"
                    | "wait"
                    | "call"
                    | "observe"
                    | "forward"
                    | "adopt"
            )
        ),
        "nested_effect_denied",
    )
    .map_err(coded)?;
    Ok(next)
}

fn observation(child: &Value) -> Value {
    json!({"status":child["status"],"call_key":child["call_key"],"call_revision":child["call_revision"],
        "interaction":child["interaction"]})
}

fn running(c: &Cluster, t: &Tx, r: &mut Value, event: &'static str) -> Transition {
    r["until"] = json!(t.now + c.ttl);
    Ok((event, Some(t.now + c.ttl)))
}

/// Commit a child step under the worker's existing lease fence, leaving the
/// parent's suspended state untouched until it observes or adopts the result.
pub(super) fn settle(c: &Cluster, t: &mut Tx, r: &mut Value, next: &Value) -> Settled {
    authorize(c, r).map_err(coded)?;
    let child = &mut r["child"];
    if active(child) {
        let (event, due) = settle(c, t, child, next)?;
        if event == "child.waiting" {
            child["status"] = json!("running");
            r["status"] = json!("queued");
            return Ok((event, due));
        }
        return running(c, t, r, event).map_err(coded);
    }
    let step = child["step"]
        .as_u64()
        .ok_or_else(|| coded("invalid_step"))?;
    checked(step < 64, "nested_limit").map_err(coded)?;
    use devdesk_domain::ServiceOperation as Op;
    use kernel::Next;
    let scope = kernel::ExecutionScope::bind(child)?;
    let grant = &c.cfg["internal_services"][text(child, "service").map_err(coded)?];
    let mut action = next.clone();
    if action["effect"]["kind"] == "wait" {
        action["effect"]["seconds"] = json!(
            action["effect"]["seconds"]
                .as_u64()
                .unwrap_or(1)
                .clamp(1, 60)
        );
    }
    let result = kernel::reduce(
        &scope,
        child,
        &action,
        kernel::Facts::default(),
        t.now,
        |row, op, e| {
            row["receipt"] = Value::Null;
            match op {
                Op::Interaction => {
                    let mut prompt = e.clone();
                    let role = prompt["role"].as_str().unwrap_or_default();
                    if prompt["relay"] != true
                        || !matches!(role, "reviewer" | "requester")
                        || !grant["relay"]
                            .as_array()
                            .is_some_and(|items| items.iter().any(|v| v == role))
                        || ["quorum", "publish_key", "allow_supervisor"]
                            .iter()
                            .any(|k| prompt.get(*k).is_some())
                    {
                        return Err(devdesk_domain::err("relay_denied", "未授权转交该交互"));
                    }
                    kernel::stamp_question(&mut prompt, t.now);
                    prompt["interaction_id"] = json!(id());
                    prompt["revision"] = json!(step + 1);
                    row["interaction"] = prompt;
                    row["status"] = json!("waiting_interaction");
                    Ok(Next::Suspended("child.question", None))
                }
                Op::Call | Op::Observe | Op::Adopt | Op::Forward => {
                    if op == Op::Call
                        && c.cfg["internal_services"][e["service"].as_str().unwrap_or("")].is_null()
                    {
                        return Err(devdesk_domain::err(
                            "nested_denied",
                            "多层内部调用仅允许同包服务",
                        ));
                    }
                    let (event, _) = apply(c, t, row, e).map_err(coded)?;
                    if row["status"] == "waiting_interaction" {
                        Ok(Next::Suspended(event, None))
                    } else {
                        Ok(Next::Progress)
                    }
                }
                Op::Complete => {
                    finish(row).map_err(coded)?;
                    if e.get("publish_key").is_some()
                        || !kernel::outputs(row, e).is_ok_and(|files| files.is_empty())
                    {
                        return Err(devdesk_domain::err(
                            "nested_output_denied",
                            "内部服务不能发布文件",
                        ));
                    }
                    if let Some(schema) = row["contract"].get("output_schema") {
                        DomainPackages::validate_service(schema, &e["result"])?;
                    }
                    kernel::complete(row, e)?;
                    Ok(Next::Suspended("child.completed", None))
                }
                _ => Err(devdesk_domain::err(
                    "nested_effect_denied",
                    "内部服务操作未授权",
                )),
            }
        },
    )?;
    let event = match result {
        Next::Progress => "child.progress",
        Next::Wake(due) => {
            r["status"] = json!("queued");
            return Ok(("child.waiting", Some(due)));
        }
        Next::Suspended(event, _) => {
            r["receipt"] = observation(child);
            event
        }
        Next::File => return Err(coded("nested_effect_denied")),
    };
    running(c, t, r, event).map_err(coded)
}

fn start(c: &Cluster, r: &mut Value, e: &Value) -> Outcome<()> {
    let service = text(e, "service")?;
    let version = e["version"].as_u64().ok_or("invalid_version")?;
    let grant = &c.cfg["internal_services"][service];
    let mode = text(e, "interaction_mode")?;
    checked(
        grant["version"] == version
            && e["budget"] == 1
            && e["call_revision"] == 1
            && e.get("files")
                .is_none_or(|f| f.as_array().is_some_and(Vec::is_empty))
            && (mode == "none" || (mode == "interactive" && r["interaction_mode"] == mode)),
        "nested_denied",
    )?;
    let bundle = c.bundle(text(r, "digest")?).ok_or("missing_package")?;
    let contract = bundle
        .internal_contract_from(&r["contract"], service, version)
        .map_err(|e| e.code)?;
    checked(
        contract["modes"]
            .as_array()
            .is_some_and(|m| m.iter().any(|v| v == mode))
            && contract["min_files"].as_u64().unwrap_or(0) == 0,
        "nested_contract",
    )?;
    DomainPackages::validate_service(&contract["input_schema"], &e["input"]).map_err(|e| e.code)?;
    let key = text(e, "call_key")?;
    let depth = r["depth"].as_u64().unwrap_or(0);
    checked(depth < 7, "nested_limit")?;
    let id = hash(&(&r["id"], key, &e["call_revision"]));
    r["child"] = json!({"id":id,"parent_request_id":r["id"],"project_id":r["project_id"],"depth":depth+1,"dependencies_digest":r["dependencies_digest"],
        "call_key":key,"call_revision":1,"signature":hash(e),"grant":hash(grant),
        "service":service,"version":version,"digest":r["digest"],"contract":contract,
        "interaction_mode":mode,"input":e["input"],"files":[],"status":"running","step":0});
    r["receipt"] = Value::Null;
    Ok(())
}

pub(super) fn apply(c: &Cluster, t: &mut Tx, r: &mut Value, e: &Value) -> Transition {
    let kind = text(e, "kind")?;
    if kind == "call"
        && e["service"]
            .as_str()
            .is_some_and(|name| c.peers.contains_key(name))
    {
        let declared = kernel::capability::declaration(&r["contract"]);
        checked(
            !declared.is_null()
                && r["parent_request_id"].is_null()
                && e["version"].is_u64()
                && declared["external_services"][text(e, "service")?] == e["version"],
            "delegation_denied",
        )?;
        return delegation::begin(c, t, r, e);
    }
    if kind == "call" && r["child"].is_null() {
        start(c, r, e)?;
        return running(c, t, r, "child.accepted");
    }
    authorize(c, r)?;
    let child = &r["child"];
    checked(
        child["call_key"] == e["call_key"] && child["call_revision"] == e["call_revision"],
        "nested_conflict",
    )?;
    match kind {
        "call" | "observe" => {
            checked(
                kind == "observe" || child["signature"] == hash(e),
                "nested_conflict",
            )?;
            r["receipt"] = observation(child);
            running(c, t, r, "child.observed")
        }
        "forward" => {
            let q = &child["interaction"];
            checked(
                r["interaction_mode"] == "interactive"
                    && child["status"] == "waiting_interaction"
                    && q["interaction_id"] == e["interaction_id"]
                    && q["revision"] == e["revision"]
                    && q["relay"] == true,
                "relay_denied",
            )?;
            let mut public = q.clone();
            public["interaction_id"] = json!(id());
            public["revision"] = json!(
                r["revision"]
                    .as_u64()
                    .or_else(|| r["step"].as_u64())
                    .ok_or("invalid_revision")?
                    + 1
            );
            r["relay"] = json!({"child_id":child["id"],"child_question":q["interaction_id"],"child_revision":q["revision"],
                "public_question":public["interaction_id"]});
            r["interaction"] = public;
            r["status"] = json!("waiting_interaction");
            Ok(("interaction.required", None))
        }
        "adopt" => {
            checked(
                kernel::decision::adoptable(child, child).is_ok()
                    && e["files"].as_array().is_some_and(Vec::is_empty),
                "adoption_denied",
            )?;
            let mut receipt = observation(child);
            receipt["result"] = child["result"].clone();
            r["receipt"] = receipt;
            r["child"]["adopted"] = json!(true);
            running(c, t, r, "child.adopted")
        }
        _ => Err("unsupported_effect".into()),
    }
}

pub(super) fn respond(r: &mut Value) -> Outcome<()> {
    let route = &r["relay"];
    if route.is_null() {
        return Ok(());
    }
    let child = &r["child"];
    let question = &child["interaction"];
    let mut answer = r["receipt"].clone();
    checked(
        child["status"] == "waiting_interaction"
            && route["child_id"] == child["id"]
            && route["public_question"] == answer["interaction_id"]
            && route["child_question"] == question["interaction_id"]
            && route["child_revision"] == question["revision"]
            && question["role"] == answer["role"]
            && question["actions"]
                .as_array()
                .is_some_and(|v| v.contains(&answer["action"])),
        "relay_denied",
    )?;
    DomainPackages::validate_service(&question["schema"], &answer["answer"]).map_err(|e| e.code)?;
    answer["interaction_id"] = question["interaction_id"].clone();
    r["child"]["receipt"] = answer;
    respond(&mut r["child"])?;
    r["child"]["interaction"] = Value::Null;
    r["child"]["status"] = json!("running");
    r["receipt"] = Value::Null;
    r["relay"] = Value::Null;
    Ok(())
}

pub(super) fn finish(r: &Value) -> Outcome<()> {
    checked(
        r["child"].is_null()
            || (r["child"]["status"] == "completed" && r["child"]["adopted"] == true),
        "child_unsettled",
    )
}

pub(super) fn cancel(r: &mut Value) {
    if r["child"].is_object() && !terminal(&r["child"]) {
        cancel(&mut r["child"]);
        r["child"]["status"] = json!("cancelled");
        r["child"]["interaction"] = Value::Null;
        r["relay"] = Value::Null;
    }
}
