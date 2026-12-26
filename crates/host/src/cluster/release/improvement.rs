//! Promotion of an improvement remains a separate administrator decision.
//! An observation is neither authority to deploy nor evidence that a repair held.
use super::*;

/// These are references to the approved build and offline replay records.
/// The release id binds them, the exact revision, and the deployment scope.
/// Trust in those records belongs to the approving operator.
pub(super) fn track(s: &mut Value, m: &Value, id: &str) -> Result<()> {
    let Some(change) = m.get("improvement") else {
        return Ok(());
    };
    if change.as_object().is_none_or(|o| o.len() != 4)
        || !["evidence_id", "build_receipt", "replay_receipt"]
            .iter()
            .all(|k| digest(&change[*k]))
        || change["build_receipt"] == change["replay_receipt"]
    {
        return Err("missing_improvement_receipt".into());
    }
    if s["improvements"].get(id).is_some() {
        return Ok(());
    }
    let event_id = text(change, "evidence_id")?;
    let fact = s["evidence_ids"][event_id]
        .as_u64()
        .and_then(|pos| s["evidence"].get(pos as usize))
        .ok_or("unknown_evidence")?;
    if fact["release"] != s["active"] || fact["kind"] == "completed" {
        return Err("improvement_baseline_mismatch".into());
    }
    let old = &s["manifests"][text(fact, "release")?];
    let binding = match change["channel"].as_str() {
        Some("workflow") => "workflow",
        Some("agent") if m["bindings"]["skill"].is_string() => "skill",
        Some("agent") => "experience",
        Some("platform") => "build",
        _ => return Err("invalid_improvement_channel".into()),
    };
    if !digest(&m["bindings"][binding]) || old["bindings"][binding] == m["bindings"][binding] {
        return Err("unchanged_improvement".into());
    }
    s["improvements"][id] = json!({"source":s["source"],"change":change,"baseline":fact["release"],
        "place":fact["place"],"kind":fact["kind"],"binding":binding,"digest":m["bindings"][binding],
        "uses":0,"recurrences":0});
    Ok(())
}

pub(super) fn watch(s: &mut Value, release: &str, event_id: &str, place: &str, kind: &str) {
    let Some(change) = s["improvements"].get_mut(release) else {
        return;
    };
    if change["last_usage"]["used"] == false
        || (change["place"] != place && change["binding"] != "build")
    {
        return;
    }
    let field = if kind == "completed" {
        "uses"
    } else if change["kind"] == kind {
        "recurrences"
    } else {
        return;
    };
    change[field] = json!(change[field].as_u64().unwrap_or(0) + 1);
    change["latest"] = json!(event_id);
}

use crate::cluster::{Cluster, checked};

/// Content-addressed, role-specific instructions. Credentials and model
/// selection stay in the deployment, outside the change request.
pub(in crate::cluster) fn skill(cfg: &Value, m: &Value) -> Result<Option<Value>> {
    let Some(id) = m["bindings"]["skill"].as_str() else {
        return Ok(None);
    };
    let entry = &cfg["role_skills"][id];
    let role = text(entry, "role")?;
    let instructions = entry["instructions"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 8192)
        .ok_or("invalid_skill")?;
    let bytes = serde_json::to_vec(&(role, instructions)).map_err(|_| "invalid_skill")?;
    checked(
        devdesk_domain::MaterialRef::digest(&bytes) == id && cfg["agents"][role].is_object(),
        "skill_scope_mismatch",
    )?;
    Ok(Some(
        json!({"role":role,"instructions":instructions,"digest":id}),
    ))
}
pub(in crate::cluster) fn supported(cfg: &Value, m: &Value, build: &str) -> bool {
    m["bindings"].get("build").is_none_or(|id| id == build) && skill(cfg, m).is_ok()
}

fn approval_key(s: &Value, m: &Value, action: &str) -> String {
    hash(&(
        "runtime-improvement/v1",
        &s["source"],
        &s["active"],
        m,
        action,
    ))
}

/// Authorize one exact proposal. The release manager performs a second decision
/// for activation or rollback. Neither import nor a replay can mint this grant.
pub(in crate::cluster) fn authorize(
    c: &Cluster,
    actor: &Value,
    s: &mut Value,
    cmd: &Value,
    now: u64,
) -> Result<Value> {
    let op = text(cmd, "action")?;
    let m = &cmd["manifest"];
    let change = &m["improvement"];
    let who = text(actor, "principal")?;
    checked(
        actor["role"] == "admin"
            && matches!(op, "build" | "restart")
            && c.cfg.get("release_approvers").is_none_or(|roles| {
                roles[op]
                    .as_array()
                    .is_some_and(|v| v.contains(&actor["principal"]))
            }),
        "approval_scope_denied",
    )?;
    checked(
        c.matches_manifest(m)
            && m.get("verified").is_none()
            && change.is_object()
            && digest(&change["build_receipt"])
            && digest(&change["replay_receipt"])
            && cmd["source"] == s["source"]
            && cmd["baseline"] == s["active"]
            && s["active"].is_string(),
        "approval_scope_mismatch",
    )?;
    let id = approval_key(s, m, op);
    let reference = text(cmd, "approval")?;
    let key = hash(&(&s["source"], reference));
    if let Some(prior) = s["improvement_commands"].get(&key) {
        checked(
            prior["id"] == id && prior["operator"] == who,
            "approval_already_used",
        )?;
        return Ok(prior.clone());
    }
    let grant = json!({"id":id,"action":op,"source":s["source"],"baseline":s["active"],"operator":who,"at_ms":now,"receipt":reference});
    s["improvement_commands"][key] = grant.clone();
    s["improvement_grants"][id] = grant.clone();
    Ok(grant)
}
pub(in crate::cluster) fn check(c: &Cluster, s: &Value, cmd: &Value) -> Result<()> {
    if cmd["op"] != "stage" {
        return Ok(());
    }
    let mut m = cmd["manifest"].clone();
    let fields = m.as_object_mut().ok_or("invalid_manifest")?;
    fields.remove("verified");
    let Some(change) = m.get("improvement") else {
        return Ok(());
    };
    let restart = match change["channel"].as_str() {
        Some("workflow") => {
            checked(
                m["bindings"]["workflow"] == m["package_digest"],
                "unbound_workflow",
            )?;
            false
        }
        Some("agent") => {
            checked(skill(&c.cfg, &m)?.is_some(), "missing_skill")?;
            false
        }
        Some("platform") => {
            checked(digest(&m["bindings"]["build"]), "missing_build")?;
            true
        }
        _ => return Err("invalid_improvement_channel".into()),
    };
    for action in if restart {
        &["build", "restart"][..]
    } else {
        &["build"][..]
    } {
        checked(
            s["improvement_grants"][approval_key(s, &m, action)].is_object(),
            &format!("missing_{action}_approval"),
        )?;
    }
    Ok(())
}

/// Record only the binding actually used by this invocation. Do not count a
/// staged candidate, a matching version string, or an unrelated role.
pub(in crate::cluster) fn usage(s: &mut Value, r: &Value) -> Result<()> {
    let id = text(r, "release_id")?;
    let Some(change) = s["improvements"].get(id) else {
        return Ok(());
    };
    let node = r["node"].as_str().unwrap_or_default().to_owned();
    let actual = match text(change, "binding")? {
        "workflow" => &r["digest"],
        "skill" => &r["round"]["skill"]["digest"],
        "build" => &s["nodes"][&node]["build_digest"],
        _ => return Err("unbound_improvement".into()),
    };
    let applied = actual == &change["digest"];
    let result = json!({"digest":actual,"node":node,"used":applied,"status":r["status"]});
    let entry = &mut s["improvements"][id];
    entry["last_usage"] = result;
    if applied {
        entry["actual_uses"] = json!(entry["actual_uses"].as_u64().unwrap_or_default() + 1);
    }
    Ok(())
}
