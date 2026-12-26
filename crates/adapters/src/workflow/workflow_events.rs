//! Runtime notifications are committed with the exact changed resources. This
//! reads only affected instances; it never restores an ProjectState.
use crate::*;
use devdesk_core::concurrency::PreparedChangeSet;
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Observed {
    instances: BTreeMap<String, Value>,
    records: BTreeMap<String, Option<Value>>,
    stopped: BTreeMap<String, (String, String, Value)>,
}
fn row(conn: &Connection, id: &str) -> Result<Option<Value>> {
    Ok(load_table_filtered_params::<Value>(conn, "governance_records", "id=?1", &[&id])?.pop())
}
fn session_instances(conn: &Connection, session: &str) -> Result<Vec<String>> {
    let mut q=conn.prepare_cached("SELECT DISTINCT i.id FROM governance_records i,json_each(i.data,'$.steps') s WHERE i.type='workflow_instance' AND json_extract(s.value,'$.session_id')=?1").map_err(storage)?;
    q.query_map([session], |r| r.get(0))
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)
}
fn record_instance(conn: &Connection, record: &Value) -> Result<Option<String>> {
    match record["type"].as_str() {
        Some("workflow_instance") => Ok(record["id"].as_str().map(str::to_owned)),
        Some("workflow_pending_decision" | "workflow_segment" | "workflow_change" | "workflow_agent_output_repair" | "workflow_agent_output_format_repair") => Ok(record["definition_id"].as_str().map(str::to_owned)),
        Some("workflow_reconciliation") => Ok(record["data"]["instance_id"].as_str().map(str::to_owned)),
        Some("typed_material")
            if record["data"]["root_instance_id"] == record["definition_id"] => {
                Ok(record["definition_id"].as_str().map(str::to_owned))
            }
        Some("workflow_confirmation") => conn.query_row("SELECT i.id FROM governance_records i,json_each(i.data,'$.steps') s WHERE i.type='workflow_instance' AND json_extract(s.value,'$.id')=?1 LIMIT 1",[record["definition_id"].as_str().unwrap_or("")],|r|r.get(0)).optional().map_err(storage),
        _=>Ok(None),
    }
}
pub(super) fn capture(conn: &Connection, prepared: &PreparedChangeSet) -> Result<Observed> {
    let mut seen = Observed::default();
    let mut ids = BTreeSet::new();
    for change in &prepared.changes {
        let key = &change.resource;
        match key.kind.as_str() {
            "workflow_header" => {
                ids.insert(key.id.clone());
            }
            kind if kind.starts_with("workflow_step") => {
                let (id, _): (String, String) = serde_json::from_str(&key.id).map_err(storage)?;
                ids.insert(id);
            }
            "governance"
                if matches!(
                    change.value["type"].as_str(),
                    Some(
                        "workflow_instance"
                            | "workflow_pending_decision"
                            | "workflow_confirmation"
                            | "workflow_segment"
                            | "workflow_reconciliation"
                            | "workflow_agent_output_repair"
                            | "workflow_agent_output_format_repair"
                            | "workflow_change"
                            | "typed_material"
                    )
                ) =>
            {
                seen.records.insert(key.id.clone(), row(conn, &key.id)?);
                if let Some(id) = record_instance(conn, &change.value)? {
                    ids.insert(id);
                }
            }
            "execution" if change.value["writer_revoked"] == true => {
                let previous =
                    load_table_filtered_params::<Value>(conn, "executions", "id=?1", &[&key.id])?
                        .pop();
                if previous.is_some_and(|r| r["writer_revoked"] == false) {
                    let session = change.value["session_id"].as_str().unwrap_or("");
                    let turn = prepared
                        .changes
                        .iter()
                        .find(|c| {
                            c.value["type"] == "worker_stop_intent"
                                && c.value["data"]["worker_operation_id"]
                                    == change.value["operation_id"]
                                && c.value["data"]["session_id"] == session
                        })
                        .map(|c| c.value["data"]["turn_id"].clone())
                        .unwrap_or(Value::Null);
                    for id in session_instances(conn, session)? {
                        ids.insert(id.clone());
                        seen.stopped.insert(
                            id,
                            (
                                session.into(),
                                change.value["operation_id"].as_str().unwrap_or("").into(),
                                turn.clone(),
                            ),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    for id in ids {
        if let Some(value) = row(conn, &id)? {
            seen.instances.insert(id, value);
        }
    }
    Ok(seen)
}
fn step(value: &Value) -> Value {
    let mut step = json!({"execution_id":value["id"],"step":value["step"],"status":value["status"],"outputs":value["outputs"],"input_digest":value["input_digest"],"session_id":value["session_id"],"turn_id":value["turn_id"],"reason":value["reason"].as_str().map(|v|v.chars().take(512).collect::<String>())});
    if let Some(code) = value["failure"]["code"].as_str() {
        step["failure_code"] = json!(code.chars().take(128).collect::<String>());
        step["failure_effect"] = value["failure"]["effect"].clone();
    }
    step
}
fn metadata_only(previous: &Value, current: &Value) -> bool {
    if previous["status"] != "running" || current["status"] != "running" {
        return false;
    }
    let mut previous = step(previous);
    let mut current = step(current);
    for key in ["session_id", "turn_id"] {
        previous.as_object_mut().unwrap().remove(key);
        current.as_object_mut().unwrap().remove(key);
    }
    previous == current
}

// Advisory notification scope, sampled inside the event's transaction. The
// original event remains available to SSE/audit; this never authorizes a step.
fn delegated_progress(conn: &Connection, instance: &Value) -> Result<BTreeMap<String, Value>> {
    let grants = load_table_filtered_params::<Value>(
        conn,
        "governance_records",
        "id IN (SELECT id FROM governance_records WHERE type='workflow_segment' AND definition_id=?1 AND json_extract(data,'$.status')='active' ORDER BY id LIMIT 65)",
        &[&instance["id"].as_str().unwrap_or("")],
    )?;
    if grants.is_empty()
        || grants.len() > 64
        || instance["data"]["paused"] == true
        || instance["data"]["cancel_requested"] == true
    {
        return Ok(BTreeMap::new());
    }
    // Only the frozen graph is needed, never the expanded source closure.
    let graph: Option<String> = conn.query_row(
        "SELECT coalesce(json_extract(i.data,'$.plan.document.steps'),json_extract(w.data,'$.steps')) FROM governance_records i LEFT JOIN source_definitions w ON w.reference=coalesce(json_extract(i.data,'$.plan.workflow_ref'),json_extract(i.data,'$.plan.workflow_revision_id')) AND w.type='workflow' WHERE i.id=?1",
        [instance["id"].as_str().unwrap_or("")], |r|r.get(0)).map_err(storage)?;
    let Some(graph) = graph else {
        return Ok(BTreeMap::new());
    };
    let graph: Vec<Value> = serde_json::from_str(&graph).map_err(storage)?;
    let mut hints = BTreeMap::new();
    for grant in grants {
        let data = &grant["data"];
        if data["actor"]["kind"] != "controller"
            || data["plan_revision_id"] != instance["data"]["active_plan_revision_id"]
        {
            continue;
        }
        let controller = row(conn, data["actor"]["controller_id"].as_str().unwrap_or(""))?;
        let driver = row(conn, data["driver_id"].as_str().unwrap_or(""))?;
        if !controller.as_ref().is_some_and(|c| {
            c["type"] == "workflow_controller"
                && c["data"]["status"] == "active"
                && c["data"]["epoch"] == data["actor"]["epoch"]
        }) || !driver.as_ref().is_some_and(|d| {
            d["type"] == "workflow_driver"
                && d["definition_id"] == instance["data"]["root_instance_id"]
                && d["data"]["mode"] == data["driver_mode"]
                && d["data"]["epoch"] == data["driver_epoch"]
        }) || data["operations"].as_u64().unwrap_or(u64::MAX)
            >= data["max_operations"].as_u64().unwrap_or(0)
        {
            continue;
        }
        let nodes = data["node_ids"].as_array().cloned().unwrap_or_default();
        let covered: BTreeSet<_> = instance["data"]["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| nodes.contains(&e["node_id"]))
            .filter_map(|e| e["step"].as_str())
            .collect();
        for execution in instance["data"]["steps"].as_array().into_iter().flatten() {
            if (data["include_human"] == true
                || !graph
                    .iter()
                    .any(|s| s["key"] == execution["step"] && s["confirmation"] == "human"))
                && (delegated_execution_progress(execution, &graph, &covered)
                    || (execution["status"] == "waiting_confirmation"
                        && data["prepare_human_requests"] == true))
                && nodes.contains(&execution["node_id"])
            {
                hints.insert(execution["id"].as_str().unwrap_or("").to_owned(),
                    json!({"segment_id":grant["id"],"controller_id":data["actor"]["controller_id"],"epoch":data["actor"]["epoch"],"prepare_human_requests":data["prepare_human_requests"]==true}));
            }
        }
    }
    Ok(hints)
}

fn delegated_execution_progress(
    execution: &Value,
    graph: &[Value],
    covered: &BTreeSet<&str>,
) -> bool {
    let Some(key) = execution["step"]
        .as_str()
        .filter(|key| covered.contains(key))
    else {
        return false;
    };
    if !graph.iter().any(|s| s["key"] == key) {
        return false;
    }
    match execution["status"].as_str() {
        Some("running" | "awaiting_acceptance") => true,
        // An ungranted successor (including a Human step) needs the manager.
        Some("completed") => !graph.iter().any(|s| {
            !covered.contains(s["key"].as_str().unwrap_or(""))
                && s["dependencies"]
                    .as_array()
                    .is_some_and(|deps| deps.iter().any(|d| d == key))
        }),
        _ => false,
    }
}

#[cfg(test)]
#[test]
fn delegation_batches_only_success_within_the_exact_granted_graph() {
    let graph = vec![
        json!({"key":"one"}),
        json!({"key":"two","dependencies":["one"]}),
        json!({"key":"human","confirmation":"human","dependencies":["two"]}),
    ];
    let covered = BTreeSet::from(["one", "two"]);
    for status in ["running", "awaiting_acceptance", "completed"] {
        assert!(delegated_execution_progress(
            &json!({"step":"one","status":status}),
            &graph,
            &covered
        ));
    }
    assert!(!delegated_execution_progress(
        &json!({"step":"two","status":"completed"}),
        &graph,
        &covered
    ));
    assert!(!delegated_execution_progress(
        &json!({"step":"one","status":"completed"}),
        &graph,
        &BTreeSet::from(["one"])
    ));
    assert!(!delegated_execution_progress(
        &json!({"step":"unknown","status":"running"}),
        &graph,
        &BTreeSet::from(["unknown"])
    ));
    assert!(delegated_execution_progress(
        &json!({"step":"human","status":"running"}),
        &graph,
        &BTreeSet::from(["human"])
    ));
    assert!(!delegated_execution_progress(
        &json!({"step":"human","status":"waiting_confirmation"}),
        &graph,
        &BTreeSet::from(["human"])
    ));
    for status in [
        "failed",
        "waiting_input",
        "waiting_confirmation",
        "cancelled",
        "needs_reconciliation",
    ] {
        assert!(!delegated_execution_progress(
            &json!({"step":"one","status":status}),
            &graph,
            &covered
        ));
    }
}

#[cfg(test)]
#[test]
fn only_running_session_links_are_metadata_not_business_progress() {
    let before = json!({"id":"execution","step":"work","status":"running","outputs":{},"input_digest":"original","reason":"","session_id":null,"turn_id":null});
    let mut linked = before.clone();
    linked["session_id"] = json!("session");
    linked["turn_id"] = json!("turn");
    assert!(metadata_only(&before, &linked));
    for (key, value) in [
        ("status", json!("waiting_confirmation")),
        ("status", json!("failed")),
        ("reason", json!("permission required")),
        ("outputs", json!({"result":"output"})),
        ("input_digest", json!("changed")),
    ] {
        let mut changed = linked.clone();
        changed[key] = value;
        assert!(!metadata_only(&before, &changed), "{key}");
    }
    let mut queued = before.clone();
    queued["status"] = json!("queued");
    assert!(!metadata_only(&queued, &linked));
}
pub(super) fn dialogue_source(conn: &Connection, root: &str, event: u64) -> Result<Option<Value>> {
    // The operation cursor points to its transaction's closing resource event.
    // Select the user submission from that same commit, not a nearby timestamp.
    conn.query_row(
        "SELECT source.time, input.time, json_extract(CASE WHEN json_valid(input.detail) THEN input.detail END,'$.command_id')
           FROM events source
           LEFT JOIN events input ON input.id=(
             SELECT command.id FROM events command
             JOIN operations receipt ON receipt.id=json_extract(CASE WHEN json_valid(command.detail) THEN command.detail END,'$.command_id')
             WHERE command.kind='workflow.step.input' AND command.target=source.target
               AND json_extract(CASE WHEN json_valid(command.detail) THEN command.detail END,'$.actor.kind')='human'
               AND command.id<source.id
               AND command.id>coalesce((SELECT max(id) FROM events WHERE kind='resource.changed' AND id<source.id),0)
               AND receipt.cursor=(SELECT min(id) FROM events WHERE kind='resource.changed' AND id>source.id)
             ORDER BY command.id DESC LIMIT 1)
           WHERE source.id=?1 AND source.kind='workflow.runtime'
             AND json_extract(CASE WHEN json_valid(source.detail) THEN source.detail END,'$.root_instance_id')=?2",
        params![event, root],
        |row| Ok(json!({"time":row.get::<_,u64>(0)?,"submitted_at":row.get::<_,Option<u64>>(1)?,"human_input_command_id":row.get::<_,Option<String>>(2)?})),
    )
    .optional()
    .map_err(storage)
}

#[test]
fn dialogue_reply_must_share_the_workflow_event_commit() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        r#"CREATE TABLE events(id INTEGER PRIMARY KEY, target TEXT, kind TEXT, detail TEXT, time INTEGER);
           CREATE TABLE operations(id TEXT PRIMARY KEY, cursor INTEGER);
           INSERT INTO events VALUES
             (1,'instance','workflow.step.input','{"actor":{"kind":"human"},"command_id":"user"}',10),
             (2,'instance','workflow.runtime','{"root_instance_id":"root"}',11),
             (3,'instance','resource.changed','[]',11),
             (4,'instance','workflow.runtime','{"root_instance_id":"root"}',11),
             (5,'instance','resource.changed','[]',11),
             (6,'instance','workflow.step.input','{"actor":{"kind":"controller"},"command_id":"agent"}',12),
             (7,'instance','workflow.runtime','{"root_instance_id":"root"}',12),
             (8,'instance','resource.changed','[]',12);
           INSERT INTO operations VALUES ('user',3),('agent',8);"#,
    )
    .unwrap();
    assert_eq!(
        dialogue_source(&conn, "root", 2).unwrap().unwrap(),
        json!({"time":11,"submitted_at":10,"human_input_command_id":"user"})
    );
    for event in [4, 7] {
        let source = dialogue_source(&conn, "root", event).unwrap().unwrap();
        assert!(source["human_input_command_id"].is_null());
    }
    assert!(dialogue_source(&conn, "other-root", 2).unwrap().is_none());
}

pub(super) fn append(
    conn: &Connection,
    prepared: &PreparedChangeSet,
    before: Observed,
) -> Result<()> {
    let context = prepared
        .changes
        .iter()
        .find(|c| c.value["type"] == "command_context");
    let actor = context
        .map(|c| c.value["data"]["context"]["actor"].clone())
        .unwrap_or(Value::Null);
    let cause = context
        .and_then(|c| c.value["definition_id"].as_str())
        .and_then(|id| id.strip_suffix(":action"));
    let mut ids: BTreeSet<_> = before.instances.keys().cloned().collect();
    for change in &prepared.changes {
        if change.resource.kind == "governance" && change.value["type"] == "workflow_instance" {
            ids.insert(change.resource.id.clone());
        }
    }
    let mut changes = Vec::new();
    for id in ids {
        let Some(current) = row(conn, &id)? else {
            continue;
        };
        let previous = before.instances.get(&id);
        let mut facts = Vec::new();
        for field in [
            "status",
            "paused",
            "cancel_requested",
            "active_plan_revision_id",
            "control_version",
        ] {
            if previous.is_none_or(|old| old["data"][field] != current["data"][field]) {
                facts.push(json!({"kind":field,"value":current["data"][field]}));
            }
        }
        let grant = &current["data"]["approval_grant"];
        if grant.is_object() && previous.is_none_or(|old| old["data"]["approval_grant"] != *grant) {
            let mode = if grant["revoked_at"].is_null() {
                "silent"
            } else {
                "interactive"
            };
            facts.push(json!({"kind":"approval_mode","value":mode}));
        }
        let old: BTreeMap<_, _> = previous
            .into_iter()
            .flat_map(|r| r["data"]["steps"].as_array().into_iter().flatten())
            .filter_map(|s| s["id"].as_str().map(|id| (id, s)))
            .collect();
        let delegated = delegated_progress(conn, &current)?;
        for execution in current["data"]["steps"].as_array().into_iter().flatten() {
            if old
                .get(execution["id"].as_str().unwrap_or(""))
                .is_none_or(|s| step(s) != step(execution))
            {
                let mut fact = step(execution);
                let resource = json!([id, execution["id"]]).to_string();
                let revision:u64=conn.query_row("SELECT revision FROM resource_versions WHERE kind='workflow_step' AND resource_id=?1",[resource],|r|r.get(0)).map_err(storage)?;
                fact["step_revision"] = json!(revision);
                let mut change = json!({"kind":"execution","execution":fact,"metadata_only":old.get(execution["id"].as_str().unwrap_or("")).is_some_and(|previous|metadata_only(previous,execution))});
                if let Some(hint) = delegated.get(execution["id"].as_str().unwrap_or("")) {
                    change["delegated_progress"] = hint.clone();
                }
                facts.push(change);
            }
        }
        for batch in facts.chunks(16) {
            let mut fact = json!({"kind":"workflow.changed","changes":batch});
            if actor["kind"] == "segment"
                && current["data"]["status"] == "completed"
                && current["id"] == current["data"]["root_instance_id"]
            {
                let grant = row(conn, actor["authorization_id"].as_str().unwrap_or(""))?;
                if let Some(grant) = grant.filter(|g| {
                    g["type"] == "workflow_segment"
                        && g["definition_id"] == id
                        && g["data"]["complete_instance"] == true
                        && g["data"]["actor"]["kind"] == "controller"
                }) {
                    fact["delegated_completion"] = json!({"controller_id":grant["data"]["actor"]["controller_id"],"epoch":grant["data"]["actor"]["epoch"]});
                }
            }
            changes.push((current.clone(), fact));
        }
        if let Some((session, operation, turn)) = before.stopped.get(&id) {
            let mut fact = json!({"kind":"execution.stopped","session_id":session,"operation_id":operation,"turn_id":turn});
            if let Some(hint) = crate::workflow_stop_events::normal_stop_hint(
                conn, &current, prepared, &delegated, session, operation, turn,
            )? {
                fact["delegated_progress"] = hint;
            }
            changes.push((current, fact));
        }
    }
    for change in &prepared.changes {
        if change.resource.kind != "governance" {
            continue;
        }
        let next = &change.value;
        let kind = next["type"].as_str().unwrap_or("");
        let old = before
            .records
            .get(&change.resource.id)
            .and_then(Option::as_ref);
        let fact = if kind == "workflow_pending_decision"
            && old.is_none_or(|r| r["data"]["status"] != next["data"]["status"])
        {
            let mut fact = json!({"kind":"decision.changed","decision_id":next["id"],"status":next["data"]["status"],"decision_ref":next["data"]["decision_ref"]});
            if let Some(reference) = next["data"].get("material_input_ref") {
                fact["material_input_ref"] = reference.clone();
            }
            Some(fact)
        } else if kind == "workflow_reconciliation"
            && old.is_none_or(|r| r["data"]["status"] != next["data"]["status"])
        {
            Some(
                json!({"kind":"execution.reconciled","reconciliation_id":next["id"],"execution_id":next["data"]["execution_id"],"status":next["data"]["status"],"resolution":next["data"]["resolution"],"error":next["data"]["error"]}),
            )
        } else if kind == "typed_material" && old.is_none() && next["immutable"] == true {
            Some(json!({"kind":"material.available","output_id":next["id"],
                "delivery_ref":next["data"]["delivery_ref"],"value_digest":next["data"]["value_digest"],
                "read_tool":"workflow.outputs.read","pointer":""}))
        } else if kind == "workflow_confirmation"
            && old.is_none()
            && next["data"]["actor"]["kind"] == "delegate"
        {
            Some(
                json!({"kind":"decision.delegated","execution_id":next["definition_id"],"confirmation_ref":next["id"],
                    "actor":{"kind":"delegate","agent":next["data"]["actor"]["agent_instance"],
                        "on_behalf_of":next["data"]["actor"]["on_behalf_of"]["subject_id"]}}),
            )
        } else if kind == "workflow_confirmation" && old.is_none() {
            Some(
                json!({"kind":"human.confirmed","execution_id":next["definition_id"],"confirmation_ref":next["id"]}),
            )
        } else if kind == "workflow_agent_output_repair"
            && old.is_none()
            && next["data"]["available"] == true
        {
            Some(json!({"kind":"execution.output_repair_available",
                "execution_id":next["data"]["execution_id"],"turn_id":next["data"]["turn_id"]}))
        } else if kind == "workflow_agent_output_format_repair" && old.is_none() {
            Some(
                json!({"kind":"execution.output_format_repaired","repair_id":next["id"],
                "execution_id":next["data"]["execution_id"],"turn_id":next["data"]["turn_id"],
                "session_id":next["data"]["session_id"],"original_reply_digest":next["data"]["original_reply_digest"],
                "edits":next["data"]["edits"]}),
            )
        } else if kind == "workflow_segment"
            && old.is_none_or(|r| r["data"]["status"] != next["data"]["status"])
        {
            Some(
                json!({"kind":"segment.changed","segment_id":next["id"],"status":next["data"]["status"],"reason":next["data"]["reason"],"blocked_execution_id":next["data"]["blocked_execution_id"],"plan_revision_id":next["data"]["plan_revision_id"],"operations":next["data"]["operations"],"max_operations":next["data"]["max_operations"]}),
            )
        } else if kind == "workflow_change"
            && old.is_none_or(|r| r["data"]["status"] != next["data"]["status"])
        {
            Some(
                json!({"kind":"plan.change","change_id":next["id"],"status":next["data"]["status"],"error":next["data"]["error"],"new_plan_revision_id":next["data"]["new_plan_revision_id"]}),
            )
        } else {
            None
        };
        if let Some(mut fact) = fact
            && let Some(id) = record_instance(conn, next)?
            && let Some(instance) = row(conn, &id)?
        {
            if kind == "typed_material"
                && (instance["type"] != "workflow_instance"
                    || next["scope"] != instance["scope"]
                    || next["data"]["project_id"] != instance["data"]["project_id"]
                    || next["data"]["root_instance_id"] != instance["data"]["root_instance_id"])
            {
                continue;
            }
            let execution = if kind == "workflow_confirmation"
                && next["data"]["actor"]["kind"] == "human"
                && next["data"]["override_completion"] != true
                && next["data"]["manual_approval"] != true
                && next["data"]["exception_scope"].is_null()
            {
                next["definition_id"].as_str()
            } else if kind == "workflow_pending_decision"
                && next["data"]["actor"]["kind"] == "segment"
                && next["data"]["request"]["operation"] == "workflow.step.confirm"
                && matches!(
                    next["data"]["status"].as_str(),
                    Some("pending" | "approved")
                )
            {
                next["data"]["request"]["arguments"]["execution_id"].as_str()
            } else {
                None
            };
            if let Some(execution) = execution {
                let hints = delegated_progress(conn, &instance)?;
                if let Some(hint) = hints
                    .get(execution)
                    .filter(|h| h["prepare_human_requests"] == true)
                {
                    fact["delegated_progress"] = hint.clone();
                }
            }
            if kind == "workflow_segment"
                && next["data"]["status"] == "completed"
                && next["data"]["complete_instance"] == true
                && instance["data"]["status"] == "completed"
                && instance["id"] == instance["data"]["root_instance_id"]
                && next["data"]["actor"]["kind"] == "controller"
            {
                fact["delegated_completion"] = json!({"controller_id":next["data"]["actor"]["controller_id"],"epoch":next["data"]["actor"]["epoch"]});
            }
            changes.push((instance, fact));
        }
    }
    for (instance, change) in changes {
        let detail = json!({"root_instance_id":instance["data"]["root_instance_id"],"instance_id":instance["id"],"source_revision":instance["revision"],"origin_turn_id":actor["turn_id"],"cause_call_id":cause,"change":change});
        conn.execute(
            "INSERT INTO events(target,kind,detail,time) VALUES(?1,'workflow.runtime',?2,?3)",
            params![
                instance["id"].as_str().unwrap_or(""),
                detail.to_string(),
                prepared.time
            ],
        )
        .map_err(storage)?;
    }
    Ok(())
}

/// A routed update has exactly one existing execution, no control changes
/// and no native side effects. Freeze the same runtime fact as append().
pub(crate) fn owner_event(
    conn: &Connection,
    id: &str,
    p: &PreparedChangeSet,
    before: &Value,
    after: &Value,
    version: u64,
    revision: u64,
) -> Result<Option<String>> {
    if step(before) == step(after) {
        return Ok(None);
    }
    let context = p
        .changes
        .iter()
        .find(|c| c.value["type"] == "command_context");
    let actor = context
        .map(|c| &c.value["data"]["context"]["actor"])
        .unwrap_or(&Value::Null);
    let cause = context
        .and_then(|c| c.value["definition_id"].as_str())
        .and_then(|x| x.strip_suffix(":action"));
    let mut fact = step(after);
    fact["step_revision"] = json!(version);
    let mut execution =
        json!({"kind":"execution","execution":fact,"metadata_only":metadata_only(before,after)});
    let (root,grants):(Option<String>,bool)=conn.cached_row("SELECT data->>'$.root_instance_id', EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_segment' AND definition_id=?1 AND data->>'$.status'='active') FROM governance_records WHERE id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?))).map_err(storage)?;
    let mut change = json!({"kind":"workflow.changed"});
    if grants || actor["kind"] == "segment" {
        let mut current = row(conn, id)?.ok_or_else(|| err("storage", "委托实例缺失"))?;
        let steps = current["data"]["steps"]
            .as_array_mut()
            .ok_or_else(|| err("storage", "步骤缺失"))?;
        let item = steps
            .iter_mut()
            .find(|s| s["id"] == after["id"])
            .ok_or_else(|| err("storage", "执行缺失"))?;
        *item = after.clone();
        if let Some(hint) =
            delegated_progress(conn, &current)?.get(after["id"].as_str().unwrap_or(""))
        {
            execution["delegated_progress"] = hint.clone();
        }
        if actor["kind"] == "segment"
            && current["data"]["status"] == "completed"
            && current["id"] == current["data"]["root_instance_id"]
            && let Some(g) = row(conn, actor["authorization_id"].as_str().unwrap_or(""))?
            && g["type"] == "workflow_segment"
            && g["definition_id"] == id
            && g["data"]["complete_instance"] == true
            && g["data"]["actor"]["kind"] == "controller"
        {
            change["delegated_completion"] = json!({"controller_id":g["data"]["actor"]["controller_id"],"epoch":g["data"]["actor"]["epoch"]});
        }
    }
    change["changes"] = json!([execution]);
    Ok(Some(json!({"root_instance_id":root,"instance_id":id,"source_revision":revision,"origin_turn_id":actor["turn_id"],"cause_call_id":cause,"change":change}).to_string()))
}
