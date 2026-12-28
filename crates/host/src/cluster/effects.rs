//! What one step of a request changes. Entity revision, service continuation and receipt share
//! the commit of the worker that holds the request.
use super::*;

fn entity(c: &Cluster, t: &mut Tx, r: &Value, e: &Value) -> Outcome<Value> {
    let rule = &r["contract"]["operations"][text(e, "operation")?];
    let key = e["key"]
        .as_str()
        .filter(|k| !k.trim().is_empty() && k.chars().count() <= 128)
        .ok_or("invalid_params")?;
    let ty = text(&rule["fixed"], "type_ref")?;
    let scope = hash(&(&r["service"], ty, key));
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
    if nested::active(r) {
        return nested::settle(c, t, r, next);
    }
    let scope = ExecutionScope::bind(r)?;
    let file = receipt.get("output").map(
        |output| json!({"file_id":output["file_id"],"kind":"intermediate","reference":output}),
    );
    let facts = Facts {
        receipt: receipt.clone(),
        file,
    };
    let decision = kernel::reduce(&scope, r, next, facts, t.now, |row, op, effect| {
        let mut apply = || -> devdesk_domain::Result<Next> {
            let suspended = |(event, due)| Next::Suspended(event, due);
            match op {
                Op::Call | Op::Observe | Op::Forward | Op::Adopt => {
                    nested::apply(c, t, row, effect)
                        .map(suspended)
                        .map_err(coded)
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
                    checked(
                        (matches!(effect["role"].as_str(), Some("requester" | "reviewer"))
                            && effect.get("quorum").is_none()
                            || effect["role"] == "approver"
                                && effect["quorum"]
                                    .as_u64()
                                    .is_some_and(|n| (1..=25).contains(&n))
                                && !kernel::capability::declaration(&row["contract"]).is_null())
                            && effect.get("publish_key").is_none(),
                        "unsupported_gate",
                    )
                    .map_err(coded)?;
                    let mut prompt = effect.clone();
                    kernel::stamp_question(&mut prompt, t.now);
                    prompt["interaction_id"] = json!(id());
                    prompt["revision"] = json!(row["revision"].as_u64().unwrap_or(0) + 1);
                    row["status"] = json!("waiting_interaction");
                    row["interaction"] = prompt;
                    Ok(Next::Suspended("interaction.required", None))
                }
                Op::Complete => {
                    nested::finish(row).map_err(coded)?;
                    checked(effect.get("publish_key").is_none(), "unsupported_gate")
                        .map_err(coded)?;
                    if let Some(schema) = row["contract"].get("output_schema") {
                        DomainPackages::validate_service(schema, &effect["result"])?;
                    }
                    kernel::complete(row, effect)?;
                    Ok(Next::Suspended("request.completed", None))
                }
                _ => Err(coded("unsupported_effect")),
            }
        };
        apply()
    })?;
    match decision {
        Next::Suspended(event, due) => Ok((event, due)),
        Next::Wake(wake) => {
            r["status"] = json!("queued");
            Ok(("request.progress", Some(wake)))
        }
        Next::Progress | Next::File => {
            r["until"] = json!(t.now + c.ttl);
            Ok((
                if decision == Next::File {
                    "file.available"
                } else {
                    "request.progress"
                },
                Some(t.now + c.ttl),
            ))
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
