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
    if change["place"] != place {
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
