//! Same-bundle, explicitly granted private dependencies. The children of a request live inside
//! its checkpoint. Thus only one lease and cancellation authority can execute them, and no
//! external API addresses a child. `worker/children.rs` runs their handlers side by side.
use super::*;
use devdesk_domain::Result;
use kernel::children::{self, private, private::Path};

type Settled = Result<(&'static str, Option<u64>)>;

const DEPTH: u64 = 7;

fn checked(ok: bool, code: &str) -> Result<()> {
    if ok { Ok(()) } else { Err(coded(code)) }
}
fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    super::text(v, key).map_err(coded)
}

fn authorize(c: &Cluster, r: &Value, child: &Value) -> Result<()> {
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

/// What the handler of the child at `path` asks for. Nothing is stored here.
pub(super) fn dispatch(
    c: &Cluster,
    bundle: &ServiceBundle,
    r: &Value,
    path: &[usize],
) -> Result<Value> {
    let (slot, below) = path.split_first().ok_or_else(|| coded("missing_child"))?;
    let child = private::at(r, *slot);
    authorize(c, r, child)?;
    checked(path.len() as u64 <= DEPTH, "nested_limit")?;
    kernel::decision::restore(child)?;
    if !below.is_empty() {
        return dispatch(c, bundle, child, below);
    }
    let next = bundle.advance_internal_from(&r["contract"], child)?;
    checked(
        private::may(&next["effect"]["kind"]),
        "nested_effect_denied",
    )?;
    Ok(next)
}

fn running(c: &Cluster, t: &Tx, r: &mut Value, event: &'static str) -> Settled {
    r["until"] = json!(t.now + c.ttl);
    Ok((event, Some(t.now + c.ttl)))
}

/// Commits the step of the child at `path` under the worker's existing lease fence. Its parent
/// is left suspended until what it waits for has happened. `lone`: no other child is in the
/// middle of its step.
pub(super) fn settle(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    (path, answer): &(Path, Result<Value>),
    lone: bool,
) -> Settled {
    let event = descend(c, t, r, path, answer)?;
    if lone && let Some(at) = asleep(r, t.now) {
        r["status"] = json!("queued");
        return Ok((event, Some(at)));
    }
    running(c, t, r, event)
}

/// When to go on with a request that has nothing to do before.
pub(super) fn asleep(r: &Value, now: u64) -> Option<u64> {
    let due = private::due(r, now);
    due.at.filter(|_| private::active(r) && due.now.is_empty())
}

fn descend(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    path: &[usize],
    answer: &Result<Value>,
) -> Result<&'static str> {
    let (slot, below) = path.split_first().ok_or_else(|| coded("missing_child"))?;
    authorize(c, r, private::at(r, *slot))?;
    let child = private::at_mut(r, *slot).ok_or_else(|| coded("missing_child"))?;
    let done = match (below, answer) {
        ([], Ok(next)) => {
            // A step that is refused leaves nothing of itself on the child.
            let mut tried = child.clone();
            step(c, t, &mut tried, next).inspect(|_| *child = tried)
        }
        ([], Err(error)) => Err(error.clone()),
        _ => descend(c, t, child, below, answer),
    };
    let event = match done {
        Ok(event) => {
            kernel::failure::resolved(child);
            event
        }
        Err(error) if private::absorb(child, &error, t.now) => {
            if child["status"] == "running" {
                "child.waiting"
            } else {
                "child.completed"
            }
        }
        Err(error) => return Err(error),
    };
    if child["status"] != "running" {
        private::resume(r, *slot);
    }
    Ok(event)
}

/// A step of the child itself.
fn step(c: &Cluster, t: &mut Tx, child: &mut Value, next: &Value) -> Result<&'static str> {
    use devdesk_domain::ServiceOperation as Op;
    use kernel::Next;
    let scope = kernel::ExecutionScope::bind(child)?;
    let grant = &c.cfg["internal_services"][text(child, "service")?];
    let step = child["step"]
        .as_u64()
        .ok_or_else(|| coded("invalid_step"))?;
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
                    row["interaction"] = relayed(grant, e, step, t.now)?;
                    row["status"] = json!("waiting_interaction");
                    Ok(Next::Suspended("child.question", None))
                }
                Op::Call | Op::Observe | Op::Adopt | Op::Forward | Op::CancelCall => {
                    let (event, _) = apply(c, t, row, e)?;
                    if row["status"] == "waiting_interaction" {
                        Ok(Next::Suspended(event, None))
                    } else {
                        Ok(Next::Progress)
                    }
                }
                Op::Complete => {
                    finish(row)?;
                    if !kernel::completion::writes(&row["contract"], e)?.is_empty() {
                        return Err(devdesk_domain::err(
                            "nested_effect_denied",
                            "内部服务不能写业务状态，请由父服务办结时提交",
                        ));
                    }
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
    match result {
        Next::Progress => Ok("child.progress"),
        Next::Wake(_) => Ok("child.waiting"),
        Next::Suspended(event, _) => Ok(event),
        Next::File => Err(coded("nested_effect_denied")),
    }
}

/// The question of a child, as its parent may pass it on.
fn relayed(grant: &Value, e: &Value, step: u64, now: u64) -> Result<Value> {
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
    kernel::stamp_question(&mut prompt, now);
    prompt["interaction_id"] = json!(id());
    prompt["revision"] = json!(step + 1);
    Ok(prompt)
}

/// Adds a child, or finds the one that an earlier step started with the same words.
fn start(c: &Cluster, r: &mut Value, e: &Value, alone: bool) -> Result<bool> {
    let signature = hash(e);
    if let Some(slot) = private::named(r, e) {
        let known = private::at(r, slot);
        authorize(c, r, known)?;
        checked(known["signature"] == signature, "nested_conflict")?;
        return Ok(false);
    }
    let key = text(e, "call_key")?;
    children::revises(private::latest(r, &e["call_key"]), &e["call_revision"])?;
    let service = text(e, "service")?;
    let version = e["version"]
        .as_u64()
        .ok_or_else(|| coded("invalid_version"))?;
    let grant = &c.cfg["internal_services"][service];
    let mode = e.get("interaction_mode").unwrap_or(&r["interaction_mode"]);
    checked(
        grant["version"] == version
            && e.get("budget").is_none_or(|budget| *budget == 1)
            && (alone || e.get("deadline").is_none())
            && e.get("files")
                .is_none_or(|f| f.as_array().is_some_and(Vec::is_empty))
            && (mode == "none" || (mode == "interactive" && r["interaction_mode"] == *mode)),
        "nested_denied",
    )?;
    let bundle = c
        .bundle(text(r, "digest")?)
        .ok_or_else(|| coded("missing_package"))?;
    let contract = bundle.internal_contract_from(&r["contract"], service, version)?;
    checked(
        contract["modes"]
            .as_array()
            .is_some_and(|m| m.contains(mode))
            && contract["min_files"].as_u64().unwrap_or(0) == 0,
        "nested_contract",
    )?;
    DomainPackages::validate_service(&contract["input_schema"], &e["input"])?;
    let depth = r["depth"].as_u64().unwrap_or(0);
    checked(depth < DEPTH, "nested_limit")?;
    let id = hash(&(&r["id"], key, &e["call_revision"]));
    let mut child = json!({"id":id,"parent_request_id":r["id"],"project_id":r["project_id"],"depth":depth+1,"dependencies_digest":r["dependencies_digest"],
        "call_key":key,"call_revision":e["call_revision"],"signature":signature,"grant":hash(grant),
        "service":service,"version":version,"digest":r["digest"],"contract":contract,
        "interaction_mode":mode,"input":e["input"],"files":[],"status":"running","step":0,"told":true});
    if e["required"] == false {
        child["required"] = json!(false);
    }
    private::add(r, child, alone)?;
    Ok(true)
}

/// Another service of this deployment, not a child.
fn abroad(c: &Cluster, e: &Value) -> bool {
    let service = e["service"].as_str();
    service.is_some_and(|name| c.peers.contains_key(name))
}

/// A step that names several children. The request takes no step of its own until they rest.
fn gather(c: &Cluster, t: &mut Tx, r: &mut Value, e: &Value, group: &children::Group) -> Settled {
    let calls = e["kind"] == "call";
    for one in &group.calls {
        checked(!abroad(c, one), "delegation_denied")?;
        if calls {
            start(c, r, one, false)?;
        } else {
            let slot = private::named(r, one).ok_or_else(|| coded("nested_conflict"))?;
            authorize(c, r, private::at(r, slot))?;
        }
    }
    r["receipt"] = Value::Null;
    r["join"] = children::waits(&group.calls, group.until, false);
    private::resume(r, 0);
    let event = if calls {
        "child.accepted"
    } else {
        "child.observed"
    };
    running(c, t, r, event)
}

pub(super) fn apply(c: &Cluster, t: &mut Tx, r: &mut Value, e: &Value) -> Settled {
    if let Some(group) = children::group(e)? {
        return gather(c, t, r, e, &group);
    }
    let kind = text(e, "kind")?;
    if kind == "call" && abroad(c, e) {
        let declared = kernel::capability::declaration(&r["contract"]);
        checked(
            !declared.is_null()
                && r["parent_request_id"].is_null()
                && e["version"].is_u64()
                && declared["external_services"][text(e, "service")?] == e["version"],
            "delegation_denied",
        )?;
        return delegation::begin(c, t, r, e).map_err(coded);
    }
    if kind == "call" && start(c, r, e, true)? {
        r["receipt"] = Value::Null;
        let slot = private::named(r, e);
        if slot != Some(0) {
            let only = std::slice::from_ref(e);
            r["join"] = children::waits(only, children::Until::All, true);
        }
        return running(c, t, r, "child.accepted");
    }
    let slot = private::named(r, e).ok_or_else(|| coded("nested_conflict"))?;
    let child = private::at(r, slot);
    authorize(c, r, child)?;
    match kind {
        "call" | "observe" => {
            // It only goes on while its parent waits for it.
            let goes_on = child["status"] == "running";
            r["receipt"] = private::seen(child);
            if goes_on {
                let only = std::slice::from_ref(e);
                r["join"] = children::waits(only, children::Until::All, true);
            }
            running(c, t, r, "child.observed")
        }
        "cancel_call" => {
            let child = private::at_mut(r, slot).ok_or_else(|| coded("missing_child"))?;
            kernel::transition::withdraw(child);
            child["withdrawn"] = json!(true);
            r["receipt"] = private::seen(child);
            running(c, t, r, "child.observed")
        }
        "forward" => forward(r, slot, e),
        "adopt" => {
            kernel::decision::adoptable(child, child)?;
            let none = e["files"].as_array().is_some_and(Vec::is_empty);
            checked(none, "adoption_denied")?;
            let mut receipt = private::seen(child);
            receipt["result"] = child["result"].clone();
            r["receipt"] = receipt;
            let child = private::at_mut(r, slot).ok_or_else(|| coded("missing_child"))?;
            child["adopted"] = json!(true);
            running(c, t, r, "child.adopted")
        }
        _ => Err(coded("unsupported_effect")),
    }
}

/// Asks the person who may answer the question of a child. One question at a time.
fn forward(r: &mut Value, slot: usize, e: &Value) -> Settled {
    let child = private::at(r, slot);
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
    let revision = r["revision"].as_u64().or_else(|| r["step"].as_u64());
    let revision = revision.ok_or_else(|| coded("invalid_revision"))?;
    public["interaction_id"] = json!(id());
    public["revision"] = json!(revision + 1);
    r["relay"] = json!({"child_id":child["id"],"child_question":q["interaction_id"],"child_revision":q["revision"],
        "public_question":public["interaction_id"]});
    r["interaction"] = public;
    r["status"] = json!("waiting_interaction");
    Ok(("interaction.required", None))
}

/// The child whose question the request has passed on.
pub(super) fn asking(r: &mut Value) -> Option<&mut Value> {
    let slot = private::slots(r)
        .find(|(_, child)| child["id"] == r["relay"]["child_id"])
        .map(|(slot, _)| slot)?;
    private::at_mut(r, slot)
}

pub(super) fn respond(r: &mut Value) -> Result<()> {
    let route = r["relay"].clone();
    if route.is_null() {
        return Ok(());
    }
    let mut answer = r["receipt"].clone();
    let child = asking(r).ok_or_else(|| coded("relay_denied"))?;
    let question = &child["interaction"];
    checked(
        child["status"] == "waiting_interaction"
            && route["public_question"] == answer["interaction_id"]
            && route["child_question"] == question["interaction_id"]
            && route["child_revision"] == question["revision"]
            && question["role"] == answer["role"]
            && question["actions"]
                .as_array()
                .is_some_and(|v| v.contains(&answer["action"])),
        "relay_denied",
    )?;
    DomainPackages::validate_service(&question["schema"], &answer["answer"])?;
    answer["interaction_id"] = question["interaction_id"].clone();
    child["receipt"] = answer;
    respond(child)?;
    child["interaction"] = Value::Null;
    child["status"] = json!("running");
    let told = private::seen(child);
    r["receipt"] = if r["child"]["id"] == route["child_id"] {
        Value::Null
    } else {
        told
    };
    r["relay"] = Value::Null;
    Ok(())
}

pub(super) fn finish(r: &Value) -> Result<()> {
    checked(private::settled(r), "child_unsettled")
}
