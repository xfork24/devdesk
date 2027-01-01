//! What one step of a request changes. Entity revision, service continuation and receipt share
//! the commit of the worker that holds the request.
use super::*;
use kernel::completion::{self, Write};
use std::result::Result;

/// What an entity of a service is filed under.
fn scope_of(r: &Value, ty: &str, key: &str) -> String {
    hash(&(&r["service"], ty, key))
}

/// 办结时一起提交的写入。先锁定并核对全部对象，再写入：任何一项的修订已变化就一项都不写，
/// 返回变化的各项。所在事务随后还要核对租约，没有通过时连同办结一起回滚。
fn entities(
    c: &Cluster,
    t: &mut Tx,
    r: &Value,
    writes: &[Write<'_>],
) -> Outcome<Result<Vec<u64>, Vec<usize>>> {
    let bundle = c.bundle(text(r, "digest")?).ok_or("missing_package")?;
    let mut places = Vec::new();
    for (at, write) in writes.iter().enumerate() {
        bundle
            .validate_state(write.type_ref, write.data)
            .map_err(|error| error.code)?;
        places.push((scope_of(r, write.type_ref, write.key), at));
    }
    // 所有办结按同一个顺序加锁，写相同几项的两个请求不会互相等待。
    places.sort();
    let mut missed = Vec::new();
    for (scope, at) in &places {
        let held = t.get("entity", scope)?["revision"].as_u64().unwrap_or(0);
        if held != writes[*at].expected {
            missed.push(*at);
        }
    }
    if !missed.is_empty() {
        missed.sort();
        return Ok(Err(missed));
    }
    for (scope, at) in &places {
        let write = &writes[*at];
        let revision = write.expected.checked_add(1).ok_or("revision_exhausted")?;
        let body = json!({"revision":revision,"data":write.data});
        t.put("entity", scope, &body, None)?;
    }
    Ok(Ok(writes.iter().map(|write| write.expected + 1).collect()))
}

/// 业务状态、交付文件、结果和办结在工作进程的同一个提交里生效。
fn complete(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    effect: &Value,
) -> devdesk_domain::Result<kernel::Next> {
    nested::finish(r)?;
    if let Some(schema) = r["contract"].get("output_schema") {
        DomainPackages::validate_service(schema, &effect["result"])?;
    }
    let contract = r["contract"].clone();
    let writes = completion::writes(&contract, effect)?;
    if !writes.is_empty() {
        match entities(c, t, r, &writes).map_err(coded)? {
            Ok(revisions) => {
                completion::remember(r, &writes, &revisions);
                r["receipt"] = completion::written(&writes, &revisions);
            }
            Err(missed) => {
                let missed: Vec<_> = missed.into_iter().map(|at| writes[at]).collect();
                r["receipt"] = completion::conflicted(effect, &missed)?;
                return Ok(kernel::Next::Progress);
            }
        }
    }
    kernel::complete(r, effect)?;
    Ok(kernel::Next::Suspended("request.completed", None))
}

fn entity(c: &Cluster, t: &mut Tx, r: &Value, e: &Value) -> Outcome<Value> {
    let rule = &r["contract"]["operations"][text(e, "operation")?];
    let key = e["key"]
        .as_str()
        .filter(|k| !k.trim().is_empty() && k.chars().count() <= 128)
        .ok_or("invalid_params")?;
    let ty = text(&rule["fixed"], "type_ref")?;
    let scope = scope_of(r, ty, key);
    let old = t.get("entity", &scope)?;
    let revision = old["revision"].as_u64().unwrap_or(0);
    match text(rule, "effect")? {
        "state_get" => Ok(json!({"key":key,"revision":revision,"data":old["data"]})),
        "state_put" => {
            let expected = e["expected_revision"].as_u64().ok_or("invalid_params")?;
            checked(e["data"].is_object(), "invalid_data")?;
            c.bundle(text(r, "digest")?)
                .ok_or("missing_package")?
                .validate_state(ty, &e["data"])
                .map_err(|error| error.code)?;
            if expected != revision {
                checked(e["on_conflict"] == "receipt", "revision_conflict")?;
                return Ok(json!({"key":key,"conflict":true}));
            }
            let revision = revision.checked_add(1).ok_or("revision_exhausted")?;
            t.put(
                "entity",
                &scope,
                &json!({"revision":revision,"data":e["data"]}),
                None,
            )?;
            Ok(json!({"key":key,"revision":revision}))
        }
        _ => Err("unsupported_operation".into()),
    }
}
pub(super) fn advance(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    next: &Value,
    receipt: &Value,
) -> devdesk_domain::Result<(&'static str, Option<u64>)> {
    use devdesk_domain::ServiceOperation as Op;
    use kernel::{ExecutionScope, Facts, Next};
    kernel::capability::production_effect(&r["contract"], &next["effect"])?;
    let scope = ExecutionScope::bind(r)?;
    let facts = Facts::of(receipt.clone());
    let decision = kernel::reduce(&scope, r, next, facts, t.now, |row, op, effect| {
        let mut apply = || -> devdesk_domain::Result<Next> {
            let suspended = |(event, due)| Next::Suspended(event, due);
            match op {
                Op::Call | Op::Observe | Op::Forward | Op::Adopt | Op::CancelCall => {
                    nested::apply(c, t, row, effect).map(suspended)
                }
                Op::Workflow => {
                    agent::prepare(c, row, effect).map_err(coded)?;
                    Ok(Next::Suspended("agent.required", None))
                }
                Op::Business => {
                    row["receipt"] = entity(c, t, row, effect).map_err(coded)?;
                    Ok(Next::Progress)
                }
                Op::Transaction => transaction_effect(c, t, row, effect)
                    .map(suspended)
                    .map_err(coded),
                Op::Interaction => {
                    let revision = row["revision"].as_u64().unwrap_or(0) + 1;
                    kernel::ask(row, effect, &id(), revision, t.now);
                    Ok(Next::Suspended("interaction.required", None))
                }
                Op::Complete => complete(c, t, row, effect),
                _ => Err(coded("unsupported_effect")),
            }
        };
        apply()
    })?;
    let event = kernel::stands(r, &decision);
    match decision {
        Next::Suspended(_, due) => Ok((event, due)),
        Next::Wake(wake) => Ok((event, Some(wake))),
        Next::Progress | Next::File => {
            r["until"] = json!(t.now + c.ttl);
            Ok((event, Some(t.now + c.ttl)))
        }
    }
}
pub(super) fn file(
    c: &Cluster,
    r: &Value,
    e: &Value,
    pending: &mut Option<object_generation::Stage>,
) -> Outcome<Value> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let name = text(e, "name")?;
    checked(
        !name.contains(['/', '\\']) && !name.chars().any(char::is_control),
        "invalid_filename",
    )?;
    let bytes = if let Some(raw) = e["content"].as_str() {
        raw.as_bytes().to_vec()
    } else {
        STANDARD
            .decode(e["content_base64"].as_str().ok_or("invalid_file")?)
            .map_err(|_| "invalid_file")?
    };
    checked(bytes.len() <= 16 * 1024 * 1024, "file_limit")?;
    *pending = Some(c.stage(&bytes)?);
    let digest = &pending.as_ref().ok_or("missing_stage")?.digest;
    let id = hash(&(&r["id"], &r["step"], &digest));
    Ok(
        json!({"file_id":id,"output":{"name":name,"filename":name,"file_id":id,"size":bytes.len(),"sha256":digest,"media_type":e["media_type"],"revision":1}}),
    )
}
