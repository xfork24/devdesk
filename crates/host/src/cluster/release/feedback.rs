//! The control plane exports facts, never message bodies, message subjects,
//! customer inputs, raw IDs, model responses, tracebacks or credentials.
use super::*;
use crate::cluster::{Cluster, Outcome, Tx};
use std::collections::BTreeMap;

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

/// The fact of a blocked or ended request, without a word about who asked for what. `None`: it is no
/// evidence, for example because it was cancelled.
pub(super) fn fact(
    source: &str,
    release: &str,
    request_id: &str,
    event: &Value,
) -> Result<Option<Value>> {
    let Some(kind) = signal(event) else {
        return Ok(None);
    };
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
    // Independent chains keep the global cursor and omitted role activity
    // private. A service event with no role requires an explicit null grant.
    let position = position(source, &event["role"]);
    Ok(Some(
        json!({"id":id,"kind":kind,"place":place,"at":at,"release":release,"position":position}),
    ))
}

pub(super) fn position(source: &str, role: &Value) -> String {
    hash(&("runtime-position/v1", source, role))
}

/// What a reader of a feed gets of a fact. The link is computed over the same fields.
fn shown(fact: &Value) -> Value {
    json!({"id":fact["id"],"kind":fact["kind"],"place":fact["place"],"at":fact["at"],"release":fact["release"]})
}

/// Gives a fact the next place in a feed. Returns the place and its link.
pub(super) fn link(feed: &mut Value, fact: &Value) -> (u64, String) {
    let previous = feed.get("chain").filter(|chain| chain.is_string());
    let chain = hash(&(previous, shown(fact)));
    let at = feed["count"].as_u64().unwrap_or(0) + 1;
    feed["count"] = json!(at);
    feed["chain"] = json!(chain);
    (at, chain)
}

/// Capture a block or terminal transition in the same transaction as its event.
/// Feed order is assigned later so concurrent requests need not wait for each other.
pub(in crate::cluster) fn observe(t: &mut Tx, r: &Value, event: &Value) -> Result<()> {
    let Some(release) = r["release_id"].as_str() else {
        return Ok(());
    };
    let request = text(r, "id")?;
    let source = scope(&r["manifest"]);
    let fact = fact(&source, release, request, event)?;
    let now = t.now;
    if let Some(fact) = &fact {
        let key = text(fact, "id")?;
        let prior = t.peek("release_evidence", key)?;
        if prior.is_null() {
            t.put("release_evidence", key, fact, Some(now))?;
        } else if shown(&prior) != shown(fact) {
            return Err("evidence_conflict".into());
        }
    }
    // A blocked request can still resume. Count usage only at its final outcome.
    if !super::super::terminal(r) {
        return Ok(());
    }
    let change = &t.peek("release", release)?["improvement"];
    if change.is_object() {
        let usage = improvement::usage(change, r)?;
        let row = json!({"release":release,"usage":usage,"fact":fact});
        t.put("release_use", request, &row, Some(now))?;
    }
    Ok(())
}

/// Gives committed facts their places. One transaction at a time does this, in the
/// order of the recorded events. Says whether there was something to do.
pub(in crate::cluster) fn settle(c: &Cluster) -> Outcome<bool> {
    let open = |t: &mut Tx| Ok(t.count("release_evidence")? + t.count("release_use")? > 0);
    if !c.db.read(open)? {
        return Ok(false);
    }
    c.db.shared(|t| {
        t.turn("evidence")?;
        let mut facts = t.pending("release_evidence")?;
        let mut feeds = BTreeMap::new();
        for (_, fact) in &mut facts {
            let own = text(fact, "position")?.to_owned();
            for (key, place, chain) in [
                ("all", "pos", "chain"),
                (own.as_str(), "position_pos", "position_chain"),
            ] {
                if !feeds.contains_key(key) {
                    feeds.insert(key.to_owned(), t.peek("release_feed", key)?);
                }
                let feed = feeds.get_mut(key).ok_or("missing_feed")?;
                let (at, link) = link(feed, fact);
                fact[place] = json!(at);
                fact[chain] = json!(link);
            }
        }
        t.settle("release_evidence", &facts)?;
        for (key, feed) in &feeds {
            t.put("release_feed", key, feed, None)?;
        }
        count(t)?;
        Ok(true)
    })
}

fn count(t: &mut Tx) -> Outcome<()> {
    let uses = t.pending("release_use")?;
    let mut releases = BTreeMap::new();
    for (_, row) in &uses {
        let id = text(row, "release")?;
        if !releases.contains_key(id) {
            releases.insert(id.to_owned(), t.peek("release", id)?);
        }
        let release = releases.get_mut(id).ok_or("missing_release")?;
        improvement::count(&mut release["improvement"], &row["usage"], &row["fact"]);
    }
    t.settle("release_use", &uses)?;
    for (id, release) in &releases {
        t.put("release", id, release, None)?;
    }
    Ok(())
}

pub(super) fn position_page(t: &mut Tx, c: &Value, actor: &Value, cfg: &Value) -> Result<Value> {
    let role = granted(c, actor, cfg)?;
    let source = position(text(&t.peek("meta", "release")?, "source")?, role);
    let (after, count) = asked(&t.peek("release_feed", &source)?, c)?;
    let rows = t.evidence(Some(&source), after as i64)?;
    cut(&source, (after, count), &rows, "position_chain", c)
}

/// The position whose evidence this reader may see.
pub(super) fn granted<'a>(c: &Value, actor: &'a Value, cfg: &Value) -> Result<&'a Value> {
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
    Ok(role)
}

pub(super) fn page(t: &mut Tx, c: &Value) -> Result<Value> {
    let head = t.peek("meta", "release")?;
    let source = text(&head, "source")?;
    let (after, count) = asked(&t.peek("release_feed", "all")?, c)?;
    let rows = t.evidence(None, after as i64)?;
    cut(source, (after, count), &rows, "chain", c)
}

pub(super) fn asked(feed: &Value, c: &Value) -> Result<(u64, u64)> {
    let count = feed["count"].as_u64().unwrap_or(0);
    let after = match c.get("after") {
        Some(v) => v.as_u64().ok_or("invalid_cursor")?,
        None => 0,
    };
    if after > count {
        return Err("invalid_cursor".into());
    }
    Ok((after, count))
}

/// `rows` begin with the entry at the cursor, if it is not the start.
pub(super) fn cut(
    source: &str,
    (after, count): (u64, u64),
    rows: &[Value],
    chain: &str,
    c: &Value,
) -> Result<Value> {
    let (known, rows) = rows.split_at(usize::from(after > 0).min(rows.len()));
    let previous = known.first().map(|row| &row[chain]);
    // A stale cursor must never silently skip events when the timeline changes.
    if after != 0 && (previous.is_none() || previous != c.get("previous") || c["source"] != source)
    {
        return Err("resync_required".into());
    }
    let next = (after + 64).min(count);
    let items: Vec<_> = rows
        .iter()
        .take((next - after) as usize)
        .map(|row| {
            let mut item = shown(row);
            item["chain"] = row[chain].clone();
            item
        })
        .collect();
    let mut p =
        json!({"source":source,"after":after,"previous":previous,"items":items,"next_cursor":next});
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
