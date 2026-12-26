//! The control plane exports facts, never message bodies, message subjects,
//! customer inputs, raw IDs, model responses, tracebacks or credentials.
use super::*;

fn signal(event: &Value) -> Option<&'static str> {
    match event["status"].as_str()? {
        "completed" => Some("completed"),
        "failed" | "blocked" => Some(match event["code"].as_str() {
            Some(
                "storage"
                | "storage_busy"
                | "runtime_unavailable"
                | "package_unavailable"
                | "platform_fault",
            ) => "platform_fault",
            Some("result_unknown" | "needs_reconciliation" | "effect_unknown") => "result_unknown",
            Some("delivery_rejected" | "invalid_delivery" | "delivery_invalid") => {
                "delivery_rejected"
            }
            _ => "step_failed",
        }),
        _ => None,
    }
}

/// Called from the same transaction that records the terminal fact, before
/// removing the pin. Readers can only see committed data, even across restart.
pub(in crate::cluster) fn observe(s: &mut Value, request_id: &str, event: &Value) -> Result<()> {
    let Some(kind) = signal(event) else {
        return Ok(());
    };
    let source = s["source"].as_str().ok_or("no_source")?;
    let seq = event["seq"].as_u64().ok_or("missing_sequence")?;
    let at = event["time_ms"].as_u64().ok_or("missing_time")?;
    if event["request_id"] != request_id || seq == 0 || at == 0 {
        return Err("invalid_evidence".into());
    }
    let id = hash(&("runtime-event/v1", source, request_id, seq));
    // A successful effect advances the stored step, a failed one does not.
    // Group the two outcomes by the step actually attempted.
    let step = event["step"].as_u64().map(|n| {
        if kind == "completed" {
            n.saturating_sub(1)
        } else {
            n
        }
    });
    let place = hash(&(source, &event["role"], step));
    if let Some(pos) = s["evidence_ids"][&id].as_u64() {
        let prior = &s["evidence"][pos as usize];
        if prior["kind"] == kind && prior["place"] == place && prior["at"] == at {
            return Ok(());
        }
        return Err("evidence_conflict".into());
    }
    let release = text(&s["pins"][request_id], "release_id")?.to_owned();
    let mut entry = json!({"id":id,"kind":kind,"place":place,"at":at,"release":release});
    // Independent chains keep the global cursor and omitted role activity
    // private. A service event with no role requires an explicit null grant.
    let position = hash(&("runtime-position/v1", source, &event["role"]));
    let mut item = entry.clone();
    let stream = &mut s["positions"][&position];
    if stream.is_null() {
        *stream = json!({"source":position,"evidence":[]});
    }
    let stream = stream["evidence"]
        .as_array_mut()
        .ok_or("invalid_position_feed")?;
    let prior = stream.last().map(|item| &item["chain"]);
    item["chain"] = json!(hash(&(prior, &item)));
    stream.push(item);
    let list = s
        .as_object_mut()
        .ok_or("missing_release_registry")?
        .entry("evidence")
        .or_insert(json!([]))
        .as_array_mut()
        .ok_or("invalid_evidence_feed")?;
    let pos = list.len();
    let previous = list.last().map(|item| &item["chain"]);
    entry["chain"] = json!(hash(&(previous, &entry)));
    list.push(entry);
    s["evidence_ids"][&id] = json!(pos);
    improvement::watch(s, &release, &id, &place, kind);
    Ok(())
}

pub(in crate::cluster) fn position_page(
    s: &Value,
    c: &Value,
    actor: &Value,
    cfg: &Value,
) -> Result<Value> {
    let role = actor.get("position").ok_or("denied")?;
    if actor["role"] != "evidence_reader"
        || c["op"] != "evidence"
        || !role.is_null() && role.as_str().is_none_or(|r| r.trim().is_empty())
        || ["tenant", "namespace", "project_id", "service"]
            .iter()
            .any(|key| !actor[*key].is_string() || actor[*key] != cfg[*key])
        || c.as_object().is_none_or(|obj| {
            obj.keys()
                .any(|key| !matches!(key.as_str(), "op" | "source" | "previous" | "after"))
        })
    {
        return Err("denied".into());
    }
    let source = hash(&("runtime-position/v1", text(s, "source")?, role));
    if let Some(feed) = s["positions"].get(&source) {
        page(feed, c)
    } else {
        page(&json!({"source":source,"evidence":[]}), c)
    }
}

pub(super) fn page(s: &Value, c: &Value) -> Result<Value> {
    let rows = s["evidence"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let after = match c.get("after") {
        Some(v) => v.as_u64().ok_or("invalid_cursor")? as usize,
        None => 0,
    };
    if after > rows.len() {
        return Err("invalid_cursor".into());
    }
    let previous = after.checked_sub(1).map(|p| &rows[p]["chain"]);
    // A stale cursor must never silently skip events when the timeline changes.
    if after != 0 && (previous != c.get("previous") || s["source"] != c["source"]) {
        return Err("resync_required".into());
    }
    let next = (after + 64).min(rows.len());
    let mut p = json!({"source":text(s,"source")?,"after":after,"previous":previous,"items":&rows[after..next],"next_cursor":next});
    p["page_digest"] = json!(hash(&p));
    Ok(p)
}

/// Explicit offline import. The administrator supplies both the approved
/// source and exact page digest separately from the untrusted JSON.
pub(crate) fn import(args: &[String]) -> Result<()> {
    let arg = |name: &str| -> Result<&str> {
        let mut values = args.windows(2).filter(|pair| pair[0] == name);
        let v = &values.next().ok_or_else(|| format!("missing {name}"))?[1];
        if v.is_empty() || values.next().is_some() {
            return Err(format!("invalid {name}"));
        }
        Ok(v)
    };
    let file = std::path::Path::new(arg("--evidence")?);
    let root = std::path::Path::new(arg("--data")?);
    let meta = file.symlink_metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > 128 * 1024 || !root.join("core/global.sqlite3").is_file() {
        return Err("expected a bounded evidence page and existing offline dataset".into());
    }
    let page: Value = serde_json::from_slice(&std::fs::read(file).map_err(|e| e.to_string())?)
        .map_err(|_| "invalid evidence JSON")?;
    let project = arg("--project-id")?;
    let source = arg("--source")?;
    let expected = arg("--page-digest")?;
    if page["source"] != source || page["page_digest"] != expected {
        return Err("unauthorized_scope".into());
    }
    // Take the normal catalog and project locks. Do not run development Host
    // startup recovery, bootstrap unrelated projects or start the scheduler.
    use devdesk_adapters::{
        FileArtifacts, GlobalStore, SqliteStore, core_data_root, noop_execution_adapters,
    };
    use devdesk_core::{Engine, ResourceCommitStore};
    use std::sync::Arc;
    let core = core_data_root(root).map_err(|e| e.message)?;
    let global = GlobalStore::open(&core).map_err(|e| e.message)?;
    if global.project_removed(project).map_err(|e| e.message)?
        || global.project(project).map_err(|e| e.message)?.is_none()
        || !SqliteStore::project_path(&core, project)
            .map_err(|e| e.message)?
            .join("project.sqlite3")
            .is_file()
    {
        return Err("project_unavailable".into());
    }
    let store = Arc::new(SqliteStore::open_project(&core, project).map_err(|e| e.message)?);
    let files = Arc::new(FileArtifacts::new(store.root().into()));
    let engine = Engine::new(
        store,
        files,
        noop_execution_adapters(&core).map_err(|e| e.message)?,
    );
    let receipt = engine
        .import_runtime_evidence(source, expected, &page)
        .map_err(|e| e.message)?;
    if args.iter().any(|v| v == "--proposal") {
        let path = std::path::Path::new(arg("--proposal")?);
        let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.len() > 16 * 1024 {
            return Err("invalid_proposal".into());
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let digest = arg("--proposal-sha256")?;
        if devdesk_domain::MaterialRef::digest(&bytes) != digest {
            return Err("proposal_digest_mismatch".into());
        }
        let proposal: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_proposal")?;
        if !page["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|v| v["id"] == proposal["evidence_id"]))
        {
            return Err("proposal_evidence_mismatch".into());
        }
        let ticket = engine
            .propose_runtime_change(source, &proposal, digest)
            .map_err(|e| e.message)?;
        println!("{ticket}");
    } else {
        println!("{receipt}");
    }
    Ok(())
}
