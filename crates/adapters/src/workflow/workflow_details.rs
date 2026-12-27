//! Indexed, committed reads of one actual workflow and its referenced facts.
use crate::{connection_pool::ConnectionPool, *};
use devdesk_core::read_models::*;
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet};

/// Refreshing a disposable read view never changes a command's original basis.
pub(super) fn with_catalog<T>(
    store: &SqliteStore,
    mut read: impl FnMut(&ConfigurationCatalogSnapshot) -> Result<T>,
) -> Result<T> {
    for attempt in 0..3 {
        let catalog = store.configuration_snapshot()?;
        match read(&catalog) {
            Err(error) if error.code == "catalog_refresh_required" && attempt < 2 => continue,
            result => return result,
        }
    }
    Err(err(
        "catalog_refresh_required",
        "配置目录正在发布，请重新读取",
    ))
}

fn records(
    conn: &Connection,
    predicate: &str,
    parameters: &[&dyn rusqlite::ToSql],
) -> Result<Vec<ConfigurationRecord>> {
    let selected =
        format!("id IN (SELECT id FROM governance_records WHERE {predicate} ORDER BY rowid)");
    let rows =
        load_table_filtered_params::<Value>(conn, "governance_records", &selected, parameters)?;
    rows.into_iter()
        .map(ConfigurationRecord::from_storage)
        .collect()
}
fn decode_record(
    catalog: &ConfigurationCatalogSnapshot,
    raw: &ConfigurationRecord,
    memo: &mut BTreeMap<String, Value>,
) -> Result<ConfigurationRecord> {
    let mut row = raw.clone();
    row.data = source_views::restore_with(&catalog.state, &row.data, memo)?;
    row.content_hash = content_digest(&row.refs, &row.data);
    Ok(row)
}
fn compact_step(step: &Value) -> Value {
    let mut selected = serde_json::Map::new();
    for field in [
        "id",
        "node_id",
        "plan_revision_id",
        "step",
        "path",
        "round",
        "status",
        "input_digest",
        "outputs",
        "agent_revision_id",
        "step_session_id",
        "session_round",
        "previous_execution_id",
        "sequence",
        "session_id",
        "turn_id",
        "started",
        "finished",
        "reason",
    ] {
        selected.insert(field.into(), step[field].clone());
    }
    if step["provider_wait"].is_object() {
        selected.insert("provider_wait".into(), step["provider_wait"].clone());
    }
    Value::Object(selected)
}
fn compact_instance(row: &mut ConfigurationRecord) {
    let mut selected = serde_json::Map::new();
    for field in [
        "active_plan_revision_id",
        "control_version",
        "schema_version",
        "owner_id",
        "workflow_ref",
        "project_id",
        "status",
        "paused",
        "cancel_requested",
        "parent_execution_id",
        "root_instance_id",
        "inputs",
    ] {
        selected.insert(field.into(), row.data[field].clone());
    }
    selected.insert(
        "steps".into(),
        json!(
            row.data["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .map(compact_step)
                .collect::<Vec<_>>()
        ),
    );
    // Retain the exact plan source descriptor for decoding without compilation.
    selected.insert("plan".into(), row.data["plan"].clone());
    row.data = Value::Object(selected);
}

pub(super) fn detail(
    pool: &ConnectionPool,
    cache: &configuration_cache::CatalogCache,
    project: &str,
    query: &WorkflowDetailQuery,
) -> Result<Option<WorkflowDetailFacts>> {
    let _span = performance::Span::new("read_model.workflow_detail");
    let conn = if let Some(id) = query.id.as_deref() {
        pool.scoped_read(crate::resource_commits::owners::ReadScope::Tree(id))?
    } else {
        pool.read()?
    };
    conn.execute_batch("SAVEPOINT read_snapshot;")
        .map_err(storage)?;
    let id = if let Some(id) = &query.id {
        Some(id.clone())
    } else {
        conn.query_row("SELECT i.id FROM governance_records i WHERE i.type='workflow_instance' AND i.owner_project=?1 AND json_extract(i.data,'$.owner_id')=?2 AND (json_extract(i.data,'$.parent_execution_id') IS NULL OR EXISTS(SELECT 1 FROM governance_records v WHERE v.type='workflow_invocation' AND v.owner_project=?1 AND json_extract(v.data,'$.child_instance_id')=i.id AND json_extract(v.data,'$.member_identity')=?2)) ORDER BY i.rowid DESC LIMIT 1",params![project,query.owner_id],|r|r.get::<_,String>(0)).optional().map_err(storage)?
    };
    let Some(id) = id else {
        conn.execute_batch("RELEASE read_snapshot;")
            .map_err(storage)?;
        return Ok(None);
    };
    if query.view == WorkflowDetailView::Status {
        let mut focused = query.clone();
        let mut focus = json!({});
        if let (Some(target), Some(execution)) =
            (&query.focus_instance_id, &query.focus_execution_id)
        {
            let mut cursor = target.clone();
            let mut selected_execution = execution.clone();
            let mut branch = None;
            let mut visited = BTreeSet::new();
            loop {
                if !visited.insert(cursor.clone()) {
                    break;
                }
                if cursor == id {
                    let offset: u64 = conn.query_row("SELECT count(*) FROM workflow_display_steps WHERE instance_id=?1 AND execution_id<?2",params![id,selected_execution],|r|r.get(0)).map_err(storage)?;
                    focused.step_offset = offset / focused.step_limit * focused.step_limit;
                    if let Some(child) = &branch {
                        let offset: u64 = conn.query_row("SELECT count(*) FROM workflow_display_headers WHERE json_extract(record,'$.data.parent_execution_id') IN (SELECT execution_id FROM workflow_display_steps WHERE instance_id=?1) AND instance_id<?2",params![id,child],|r|r.get(0)).map_err(storage)?;
                        focused.child_offset = offset / 100 * 100;
                    }
                    focus = json!({"child_id":branch,"execution_id":selected_execution});
                    break;
                }
                let parent: Option<String> = conn.query_row("SELECT json_extract(record,'$.data.parent_execution_id') FROM workflow_display_headers WHERE instance_id=?1 AND json_extract(record,'$.data.project_id')=?2",params![cursor,project],|r|r.get(0)).optional().map_err(storage)?.flatten();
                let Some(parent) = parent else { break };
                let owner: Option<String> = conn.query_row("SELECT s.instance_id FROM workflow_display_steps s JOIN workflow_display_headers h ON h.instance_id=s.instance_id WHERE s.execution_id=?1 AND json_extract(h.record,'$.data.project_id')=?2",params![parent,project],|r|r.get(0)).optional().map_err(storage)?;
                let Some(owner) = owner else { break };
                branch = Some(cursor);
                cursor = owner;
                selected_execution = parent;
            }
        }
        let mut result = status(&conn, cache, project, &id, &focused)?;
        result.focus = focus;
        conn.execute_batch("RELEASE read_snapshot;")
            .map_err(storage)?;
        return Ok(Some(result));
    }
    let snapshot = cache.read_in_snapshot(&conn, true)?;
    let catalog = snapshot.as_ref();
    let mut row = records(
        &conn,
        "id=?1 AND type='workflow_instance' AND owner_project=?2",
        &[&id, &project],
    )?
    .into_iter()
    .next()
    .ok_or_else(|| err("not_found", "工作流不属于本次请求的项目"))?;
    require(
        row.scope.project_id() == Some(project)
            && query
                .owner_id
                .as_deref()
                .is_none_or(|owner| row.data["owner_id"] == owner),
        "工作流与请求范围不符",
    )?;
    let steps = row.data["steps"]
        .as_array()
        .ok_or_else(|| err("storage", "流程步骤结构无效"))?;
    let executions = steps
        .iter()
        .filter_map(|e| e["id"].as_str())
        .collect::<BTreeSet<_>>();
    let execution_ids = json!(executions).to_string();
    let output_ids = json!(
        steps
            .iter()
            .flat_map(|e| e["outputs"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(_, v)| v.as_str()))
            .collect::<BTreeSet<_>>()
    )
    .to_string();
    let outputs = if query.view == WorkflowDetailView::Detail {
        records(
            &conn,
            "type='workflow_output' AND owner_project=?1 AND id IN (SELECT value FROM json_each(?2))",
            &[&project, &output_ids],
        )?
    } else {
        vec![]
    };
    let confirmations = if query.view != WorkflowDetailView::History {
        records(
            &conn,
            "type='workflow_confirmation' AND owner_project=?1 AND definition_id IN (SELECT value FROM json_each(?2)) AND EXISTS(SELECT 1 FROM governance_records i,json_each(i.data,'$.steps') s WHERE i.id=?3 AND json_extract(s.value,'$.id')=governance_records.definition_id AND json_extract(s.value,'$.input_digest')=json_extract(governance_records.data,'$.input_digest') AND json_extract(s.value,'$.outputs')=json_extract(governance_records.data,'$.outputs'))",
            &[&project, &execution_ids, &id],
        )?
    } else {
        vec![]
    };
    let plan_id = row.data["active_plan_revision_id"].as_str().unwrap_or("");
    let waivers = if query.view != WorkflowDetailView::History {
        records(
            &conn,
            "type='workflow_waiver' AND owner_project=?1 AND json_extract(data,'$.plan_revision_id')=?2",
            &[&project, &plan_id],
        )?
    } else {
        vec![]
    };
    let root = row.data["root_instance_id"].as_str().unwrap_or(&id);
    let materials = if query.view == WorkflowDetailView::Detail {
        records(
            &conn,
            "type='typed_material' AND owner_project=?1 AND json_extract(data,'$.project_id')=?1 AND json_extract(data,'$.root_instance_id')=?2",
            &[&project, &root],
        )?
    } else {
        vec![]
    };
    let mut actors = BTreeMap::new();
    if query.view != WorkflowDetailView::History {
        let sessions = json!(
            steps
                .iter()
                .filter_map(|e| e["session_id"].as_str())
                .collect::<BTreeSet<_>>()
        )
        .to_string();
        let mut statement=conn.prepare_cached("SELECT id,agent,json_extract(runtime_binding,'$.agent_configuration.instance_ref'),json_extract(runtime_binding,'$.agent_configuration.agent_instance_id') FROM sessions WHERE id IN (SELECT value FROM json_each(?1)) AND project_id=?2").map_err(storage)?;
        let values = statement
            .query_map(params![sessions, project], |r| {
                Ok(WorkflowSessionActor {
                    session_id: r.get(0)?,
                    agent_ref: r.get(1)?,
                    agent_instance_id: r.get::<_, Option<String>>(2)?.or(r.get(3)?),
                })
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        for value in values {
            actors.insert(value.session_id.clone(), value);
        }
    }
    let (children, children_more) = if query.view != WorkflowDetailView::History {
        let mut statement=conn.prepare_cached("SELECT id,substr(name,1,256),revision,json_extract(data,'$.owner_id'),json_extract(data,'$.parent_execution_id'),json_extract(data,'$.status') FROM governance_records WHERE type='workflow_instance' AND owner_project=?1 AND json_extract(data,'$.parent_execution_id') IN (SELECT value FROM json_each(?2)) ORDER BY rowid LIMIT 101 OFFSET ?3").map_err(storage)?;
        let mut rows=statement.query_map(params![project,execution_ids,query.child_offset],|r|Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"revision":r.get::<_,u64>(2)?,"metadata_only":true,"data":{"owner_id":r.get::<_,String>(3)?,"parent_execution_id":r.get::<_,String>(4)?,"status":r.get::<_,String>(5)?}}))).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;
        let more = rows.len() > 100;
        rows.truncate(100);
        (rows, more)
    } else {
        (vec![], false)
    };
    let mut history = Vec::new();
    let mut next_history_before = None;
    if query.view != WorkflowDetailView::Status {
        let mut statement=conn.prepare_cached("SELECT rowid,id,type,name,CASE type WHEN 'workflow_plan_revision' THEN json_object('parent_revision_id',json_extract(data,'$.parent_revision_id'),'reason',json_extract(data,'$.reason')) WHEN 'workflow_change' THEN json_object('status',json_extract(data,'$.status'),'reason',json_extract(data,'$.changeset.reason'),'new_plan_revision_id',json_extract(data,'$.new_plan_revision_id'),'affected',json_extract(data,'$.preview.affected'),'bypassed',json_extract(data,'$.preview.bypassed')) ELSE json_object('id',json_extract(data,'$.id'),'node_id',json_extract(data,'$.node_id'),'plan_revision_id',json_extract(data,'$.plan_revision_id'),'status',json_extract(data,'$.status'),'step',json_extract(data,'$.step'),'round',json_extract(data,'$.round'),'reason',json_extract(data,'$.reason'),'finished',json_extract(data,'$.finished')) END FROM governance_records WHERE owner_project=?1 AND (?3 IS NULL OR rowid<?3) AND ((type='workflow_plan_revision' AND json_extract(data,'$.instance_id')=?2) OR (type='workflow_execution_history' AND json_extract(data,'$.workflow_instance_id')=?2) OR (type='workflow_change' AND definition_id=?2)) ORDER BY rowid DESC LIMIT 101").map_err(storage)?;
        let mut rows=statement.query_map(params![project,id,query.history_before],|r|Ok((r.get::<_,u64>(0)?,json!({"id":r.get::<_,String>(1)?,"type":r.get::<_,String>(2)?,"name":r.get::<_,String>(3)?,"data":serde_json::from_str::<Value>(&r.get::<_,String>(4)?).map_err(|e|rusqlite::Error::FromSqlConversionFailure(4,rusqlite::types::Type::Text,Box::new(e)))?})))).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;
        let more = rows.len() > 100;
        rows.truncate(100);
        next_history_before = more.then(|| rows.last().unwrap().0);
        history = rows.into_iter().map(|(_, v)| v).collect();
    }
    let rule_hints = BTreeMap::new();
    let mut epochs=conn.prepare_cached("SELECT json_extract(resource_id,'$[1]'),revision FROM resource_versions WHERE kind='workflow_step' AND json_extract(resource_id,'$[0]')=?1").map_err(storage)?;
    let step_revisions = epochs
        .query_map([&id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?)))
        .map_err(storage)?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()
        .map_err(storage)?;
    drop(epochs);
    let cursor = conn
        .query_row("SELECT coalesce(max(id),0) FROM events", [], |r| {
            r.get::<_, u64>(0)
        })
        .map_err(storage)?;
    conn.execute_batch("RELEASE read_snapshot;")
        .map_err(storage)?;
    drop(conn);
    let mut memo = Default::default();
    let plan_document = if query.view == WorkflowDetailView::History {
        Value::Null
    } else {
        row = decode_record(catalog, &row, &mut memo)?;
        row.data["plan"]["document"].clone()
    };
    let restore = |rows: Vec<ConfigurationRecord>, memo: &mut BTreeMap<String, Value>| {
        rows.iter()
            .map(|r| decode_record(catalog, r, memo))
            .collect::<Result<Vec<_>>>()
    };
    let outputs = restore(outputs, &mut memo)?;
    let confirmations = restore(confirmations, &mut memo)?;
    let materials = restore(materials, &mut memo)?;
    let waivers = restore(waivers, &mut memo)?;
    let names = if query.view == WorkflowDetailView::History && !history.is_empty() {
        let document = if row.data["plan"]["document"].is_object() {
            source_views::restore_with(&catalog.state, &row.data["plan"]["document"], &mut memo)?
        } else {
            row.data["plan"]["workflow_ref"]
                .as_str()
                .or_else(|| row.data["workflow_ref"].as_str())
                .and_then(|reference| catalog.state.configuration(reference).ok())
                .map_or(Value::Null, |source| source.data.clone())
        };
        step_names(&document)
    } else {
        step_names(&row.data["plan"]["document"])
    };
    let history = history
        .into_iter()
        .map(|v| source_views::restore_with(&catalog.state, &v, &mut memo))
        .map(|v| v.map(|v| with_step_names(v, &names)))
        .collect::<Result<Vec<_>>>()?;
    if query.view == WorkflowDetailView::History {
        compact_instance(&mut row);
        row.data.as_object_mut().unwrap().remove("plan");
    }
    Ok(Some(WorkflowDetailFacts {
        display: WorkflowDisplay::Catalog(snapshot),
        step_offset: query.step_offset,
        child_offset: query.child_offset,
        focus: Value::Null,
        cursor,
        step_total: row.data["steps"].as_array().map_or(0, |s| s.len()) as u64,
        next_step_offset: None,
        record: row,
        plan_document,
        step_revisions,
        rule_hints,
        outputs,
        confirmations,
        waivers,
        materials,
        actors,
        children,
        children_more,
        next_child_offset: children_more.then_some(query.child_offset + 100),
        history,
        next_history_before,
    }))
}

fn step_names(document: &Value) -> BTreeMap<String, String> {
    document["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|step| {
            Some((
                step["key"].as_str()?.to_owned(),
                step["name"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

/// A reader knows steps by name. A step the present plan no longer has keeps its key.
fn with_step_names(mut entry: Value, names: &BTreeMap<String, String>) -> Value {
    let name = |key: &Value| {
        key.as_str()
            .map(|key| names.get(key).map_or(key, String::as_str).to_owned())
    };
    let step = name(&entry["data"]["step"]);
    let all = |keys: &Value| {
        keys.as_array()
            .map(|keys| keys.iter().filter_map(name).collect::<Vec<_>>())
    };
    let affected = all(&entry["data"]["affected"]);
    let bypassed = all(&entry["data"]["bypassed"]);
    if let Some(step) = step {
        entry["data"]["step_name"] = json!(step);
    }
    if let Some(affected) = affected {
        entry["data"]["affected_names"] = json!(affected);
    }
    if let Some(bypassed) = bypassed {
        entry["data"]["bypassed_names"] = json!(bypassed);
    }
    entry
}

/// One indexed batch for labels referenced by the visible page only.
fn status_labels(
    conn: &Connection,
    document: &WorkflowDefinition,
    executions: &[Value],
    actors: &BTreeMap<String, WorkflowSessionActor>,
) -> Result<Option<BTreeMap<String, WorkflowLabel>>> {
    let _span = performance::Span::new("display.source_labels");
    let mut refs = BTreeSet::new();
    refs.extend(actors.values().map(|a| a.agent_ref.clone()));
    refs.extend(
        executions
            .iter()
            .filter_map(|e| e["agent_revision_id"].as_str().map(str::to_owned)),
    );
    for step in &document.steps {
        if let Some(id) = document.responsible_role(step) {
            refs.insert(id.to_owned());
        }
        if let StepExecutor::Tool { tool_ref, .. } = &step.executor {
            refs.insert(tool_ref.clone());
        }
        refs.extend(step.outputs.values().map(|d| d.delivery_ref.clone()));
    }
    if refs.is_empty() {
        return Ok(Some(BTreeMap::new()));
    }
    let mut q=conn.prepare_cached(
        "SELECT reference,type,identity,name,refs FROM source_definitions WHERE reference IN (SELECT value FROM json_each(?1))"
    ).map_err(storage)?;
    let mut labels = BTreeMap::new();
    let mut rows = q.query([json!(refs).to_string()]).map_err(storage)?;
    while let Some(r) = rows.next().map_err(storage)? {
        let refs: BTreeMap<String, Value> =
            serde_json::from_str(&r.get::<_, String>(4).map_err(storage)?).map_err(storage)?;
        labels.insert(
            r.get(0).map_err(storage)?,
            WorkflowLabel {
                kind: r.get(1).map_err(storage)?,
                identity: r.get(2).map_err(storage)?,
                name: r.get(3).map_err(storage)?,
                role: refs.get("role_ref").cloned(),
            },
        );
    }
    Ok((labels.len() == refs.len()).then_some(labels))
}

fn status(
    conn: &Connection,
    cache: &configuration_cache::CatalogCache,
    project: &str,
    id: &str,
    query: &WorkflowDetailQuery,
) -> Result<WorkflowDetailFacts> {
    let raw = conn
        .query_row(
            "SELECT record FROM workflow_display_headers WHERE instance_id=?1",
            [id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(storage)?
        .ok_or_else(|| err("read_projection_pending", "该流程状态投影尚未接纳"))?;
    let mut row = ConfigurationRecord::from_storage(serde_json::from_str(&raw).map_err(storage)?)?;
    require(
        row.scope.project_id() == Some(project)
            && query
                .owner_id
                .as_deref()
                .is_none_or(|owner| row.data["owner_id"] == owner),
        "流程状态跨归属",
    )?;
    let step_total: u64 = conn
        .query_row(
            "SELECT count(*) FROM workflow_display_steps WHERE instance_id=?1",
            [id],
            |r| r.get(0),
        )
        .map_err(storage)?;
    let mut q=conn.prepare_cached("SELECT data,step_revision FROM workflow_display_steps WHERE instance_id=?1 ORDER BY execution_id LIMIT ?2 OFFSET ?3").map_err(storage)?;
    let raw = q
        .query_map(params![id, query.step_limit, query.step_offset], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    let mut steps = vec![];
    let mut step_revisions = BTreeMap::new();
    for (body, version) in raw {
        let mut step: Value = serde_json::from_str(&body).map_err(storage)?;
        step["outcome"] = workflow_readers::execution_outcome(conn, project, &step)?;
        if step["reason"]
            .as_str()
            .is_some_and(source_views::is_encoded_text)
        {
            step["reason"] = json!("");
            step["reason_truncated"] = json!(true);
        }
        let needs_reconciliation = step["status"] == "needs_reconciliation";
        let queued_retry = step["status"] == "queued" && step["retry_of"].is_string();
        if needs_reconciliation
            || queued_retry
            || matches!(step["status"].as_str(), Some("failed" | "cancelled"))
        {
            let latest: Option<String> = conn.query_row(
                "WITH latest AS (
                    SELECT id,revision,data,coalesce(json_extract(data,'$.retry_error'),json_extract(data,'$.error')) AS error
                    FROM governance_records WHERE type='workflow_reconciliation' AND owner_project=?1
                        AND definition_id=?2 AND json_extract(data,'$.instance_id')=?3
                        AND (?5 IS NULL OR json_extract(data,'$.retry_execution_id')=?5)
                    ORDER BY rowid DESC LIMIT 1
                 ) SELECT json_object('id',id,'status',CASE WHEN json_type(data,'$.retry_error')='object'
                       THEN 'retry_failed' ELSE json_extract(data,'$.status') END,
                       'revision',revision,'resolution',json_extract(data,'$.resolution'),
                       'error',CASE WHEN json_type(error)='object' THEN json_object('code',json_extract(error,'$.code'),
                           'message',substr(json_extract(error,'$.message'),1,2048),
                           'message_truncated',length(json_extract(error,'$.message'))>2048) ELSE NULL END)
                 FROM latest WHERE ?4 OR json_extract(data,'$.status')='retry_ready' OR json_type(data,'$.retry_error')='object'",
                params![project, if queued_retry { step["retry_of"].as_str() } else { step["id"].as_str() },
                    id, needs_reconciliation || queued_retry, queued_retry.then(||step["id"].as_str()).flatten()],
                |r| r.get(0),
            ).optional().map_err(storage)?;
            if let Some(latest) = latest {
                step["reconciliation"] = serde_json::from_str(&latest).map_err(storage)?;
                let error = &mut step["reconciliation"]["error"];
                if error["message"]
                    .as_str()
                    .is_some_and(source_views::is_encoded_text)
                {
                    error["message"] = json!("");
                    error["message_truncated"] = json!(true);
                }
            }
        }
        step_revisions.insert(
            step["id"]
                .as_str()
                .ok_or_else(|| err("storage", "实际显示步骤缺少身份"))?
                .to_owned(),
            version,
        );
        steps.push(step);
    }
    let ids = json!(step_revisions.keys().collect::<Vec<_>>()).to_string();
    let reference = row.data["plan"]["workflow_ref"]
        .as_str()
        .or_else(|| row.data["workflow_ref"].as_str())
        .ok_or_else(|| err("storage", "流程显示缺少确切源引用"))?;
    let plan_revision = row.data["active_plan_revision_id"].as_str().unwrap_or("");
    // Direct source records store the actual workflow body. When only the
    // frozen plan exists, its packed definitions require the full resolver.
    let visible = |mut document: WorkflowDefinition| {
        document.assign_node_ids(reference);
        let nodes = steps
            .iter()
            .filter_map(|s| s["node_id"].as_str())
            .collect::<BTreeSet<_>>();
        let keys = steps
            .iter()
            .filter(|s| s["node_id"].as_str().is_none_or(str::is_empty))
            .filter_map(|s| s["step"].as_str())
            .collect::<BTreeSet<_>>();
        document
            .steps
            .retain(|s| nodes.contains(s.node_id.as_str()) || keys.contains(s.key.as_str()));
        document
    };
    let source = cache.display_page(conn, reference, &steps, || {
        let _span = performance::Span::new("display.exact_source");
        let raw: Option<String> = conn
            .prepare_cached(
                "SELECT data FROM source_definitions WHERE reference=?1 AND type='workflow'",
            )
            .map_err(storage)?
            .query_row([reference], |r| r.get(0))
            .optional()
            .map_err(storage)?;
        raw.map(|s| {
            serde_json::from_str(&s)
                .map(visible)
                .map_err(|e| err("invalid_configuration", format!("{reference}: {e}")))
        })
        .transpose()
    })?;
    let (document, fallback) = if let Some(page) = source {
        (page, None)
    } else {
        performance::counter("display.frozen_fallback", 1);
        let catalog = cache.read_in_snapshot(conn, true)?;
        let document: WorkflowDefinition = match catalog.state.configuration(reference) {
            Ok(source) => source.decode()?,
            Err(error) if error.code == "not_found" && !plan_revision.is_empty() => {
                let plan = workflow_readers::record(conn, plan_revision)?;
                require(
                    plan.r#type == "workflow_plan_revision"
                        && plan.scope.project_id() == Some(project)
                        && plan.data["instance_id"] == id
                        && plan.data["plan"]["workflow_ref"]
                            .as_str()
                            .or_else(|| plan.data["plan"]["workflow_revision_id"].as_str())
                            == Some(reference),
                    "冻结计划不属于所选流程版本",
                )?;
                serde_json::from_value(workflow_readers::source_document(&catalog, &plan)?)
                    .map_err(storage)?
            }
            Err(error) => return Err(error),
        };
        (visible(document), Some(catalog))
    };
    let sessions = json!(
        steps
            .iter()
            .filter_map(|s| s["session_id"].as_str())
            .collect::<Vec<_>>()
    )
    .to_string();
    let mut q=conn.prepare_cached("SELECT id,agent,coalesce(json_extract(runtime_binding,'$.agent_configuration.instance_ref'),json_extract(runtime_binding,'$.agent_configuration.agent_instance_id')) FROM sessions WHERE project_id=?1 AND id IN (SELECT value FROM json_each(?2))").map_err(storage)?;
    let actors: BTreeMap<_, _> = q
        .query_map(params![project, sessions], |r| {
            Ok(WorkflowSessionActor {
                session_id: r.get(0)?,
                agent_ref: r.get(1)?,
                agent_instance_id: r.get(2)?,
            })
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?
        .into_iter()
        .map(|a| (a.session_id.clone(), a))
        .collect();
    let display = match fallback {
        Some(snapshot) => WorkflowDisplay::Catalog(snapshot),
        None => match status_labels(conn, &document, &steps, &actors)? {
            Some(labels) => WorkflowDisplay::Labels(labels),
            None => {
                performance::counter("display.label_fallback", 1);
                WorkflowDisplay::Catalog(cache.read_in_snapshot(conn, true)?)
            }
        },
    };
    for execution in &mut steps {
        if let Some(step) = document
            .steps
            .iter()
            .find(|step| execution["node_id"] == step.node_id || execution["step"] == step.key)
        {
            execution["responsible_role"] = match &display {
                WorkflowDisplay::Catalog(c) => {
                    workflow_readers::responsible_role(c, document.responsible_role(step))
                }
                WorkflowDisplay::Labels(labels) => document
                    .responsible_role(step)
                    .and_then(|id| {
                        labels
                            .get(id)
                            .map(|r| json!({"id":r.identity,"reference":id,"name":r.name}))
                    })
                    .unwrap_or(Value::Null),
            };
        }
    }
    let plan_document = json!(document);
    row.data["plan"] = json!({"document":plan_document});
    row.data["steps"] = json!(steps);
    let confirmations = records(
        conn,
        "type='workflow_confirmation' AND owner_project=?1 AND definition_id IN (SELECT value FROM json_each(?2)) AND EXISTS(SELECT 1 FROM workflow_display_steps s WHERE s.instance_id=?3 AND s.execution_id=governance_records.definition_id AND json_extract(s.data,'$.input_digest')=json_extract(governance_records.data,'$.input_digest') AND json_extract(s.data,'$.outputs')=json_extract(governance_records.data,'$.outputs'))",
        &[&project, &ids, &id],
    )?;
    let plan = row.data["active_plan_revision_id"].as_str().unwrap_or("");
    let waivers = records(
        conn,
        "type='workflow_waiver' AND owner_project=?1 AND json_extract(data,'$.plan_revision_id')=?2",
        &[&project, &plan],
    )?;
    let mut rule_hints = BTreeMap::new();
    for hint in records(
        conn,
        "type='workflow_rule_hint' AND definition_id IN (SELECT value FROM json_each(?1))",
        &[&ids],
    )? {
        let basis: devdesk_core::concurrency::ReadSet =
            serde_json::from_value(hint.data["basis"].clone()).map_err(storage)?;
        let value = match resource_commits::verify_read_set(conn, &basis) {
            Ok(()) => hint.data["satisfied"].as_bool(),
            Err(e) if e.code == "revision_conflict" => None,
            Err(e) => return Err(e),
        };
        rule_hints.insert(hint.definition_id, value);
    }
    let root = row.data["root_instance_id"].as_str().unwrap_or(id);
    let mut q=conn.prepare_cached("SELECT json_object('id',instance_id,'name',substr(json_extract(record,'$.name'),1,256),'revision',json_extract(record,'$.revision'),'metadata_only',json('true'),'data',json_object('parent_execution_id',json_extract(record,'$.data.parent_execution_id'),'status',json_extract(record,'$.data.status'),'owner_id',json_extract(record,'$.data.owner_id'))) FROM workflow_display_headers WHERE json_extract(record,'$.data.root_instance_id')=?1 AND json_extract(record,'$.data.parent_execution_id') IN (SELECT execution_id FROM workflow_display_steps WHERE instance_id=?2) ORDER BY instance_id LIMIT 101 OFFSET ?3").map_err(storage)?;
    let mut children = q
        .query_map(params![root, id, query.child_offset], |r| {
            r.get::<_, String>(0)
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?
        .into_iter()
        .map(|s| serde_json::from_str::<Value>(&s).map_err(storage))
        .collect::<Result<Vec<_>>>()?;
    let more = children.len() > 100;
    children.truncate(100);
    let cursor = conn
        .query_row("SELECT coalesce(max(id),0) FROM events", [], |r| {
            r.get::<_, u64>(0)
        })
        .map_err(storage)?;
    Ok(WorkflowDetailFacts {
        display,
        step_offset: query.step_offset,
        child_offset: query.child_offset,
        focus: Value::Null,
        step_total,
        next_step_offset: (query.step_offset + query.step_limit < step_total)
            .then_some(query.step_offset + query.step_limit),
        cursor,
        record: row,
        plan_document,
        step_revisions,
        rule_hints,
        outputs: vec![],
        confirmations,
        waivers,
        materials: vec![],
        actors,
        children,
        children_more: more,
        next_child_offset: more.then_some(query.child_offset + 100),
        history: vec![],
        next_history_before: None,
    })
}

pub(super) fn task(
    pool: &ConnectionPool,
    catalog: &ConfigurationCatalogSnapshot,
    project: &str,
    turn: &str,
) -> Result<Option<Value>> {
    let _span = performance::Span::new("read_model.execution_task");
    let conn = pool.read()?;
    conn.execute_batch("SAVEPOINT read_snapshot;")
        .map_err(storage)?;
    if configuration_cache::revision(&conn)? > catalog.revision {
        return Err(err("catalog_refresh_required", "原任务读取需要更新源目录"));
    }
    let record=records(&conn,"type IN ('configured_execution_task','archived_configured_execution_task') AND definition_id=?1 AND owner_project=?2",&[&turn,&project])?.into_iter().next();
    let Some(record) = record else {
        conn.execute_batch("RELEASE read_snapshot;")
            .map_err(storage)?;
        return Ok(None);
    };
    let current_feature: Option<Value> = None;
    let descriptor = &record.data["task"];
    let facts = if descriptor["$source"] == "task" {
        let execution = descriptor["source"]["execution_id"]
            .as_str()
            .ok_or_else(|| err("storage", "原任务缺少执行引用"))?;
        let delivered=conn.query_row("SELECT content FROM conversation_events WHERE turn_id=?1 AND kind='user' AND EXISTS(SELECT 1 FROM sessions WHERE sessions.id=conversation_events.session_id AND sessions.project_id=?2) ORDER BY rowid LIMIT 1",params![turn,project],|r|r.get::<_,String>(0)).optional().map_err(storage)?;
        let delivered = delivered
            .map(|body| payload_store::unpack_text(&conn, body))
            .transpose()?;
        Some(workflow_intents::task_source_facts(
            &conn,
            &record.scope,
            execution,
            descriptor.clone(),
            delivered.map(|body| (body, record.data["digest"].as_str().unwrap_or("").into())),
        )?)
    } else {
        None
    };
    conn.execute_batch("RELEASE read_snapshot;")
        .map_err(storage)?;
    drop(conn);
    let mut data = record.data;
    if let Some(facts) = facts {
        let mut memo = Default::default();
        let body = workflow_intents::restore_task(catalog, facts, &mut memo)?;
        let fields = data
            .as_object_mut()
            .ok_or_else(|| err("storage", "原任务正文无效"))?;
        fields.remove("task");
        fields.remove("rendered_input");
        data = source_views::restore_with(&catalog.state, &data, &mut memo)?;
        data["task"] = serde_json::from_str(&body).map_err(storage)?;
        data["rendered_input"] = json!(body);
    }
    // Older databases sealed the complete task and rendered input together.
    // Read that immutable pair using the same digest and renderer checks.
    let task: ConfiguredAgentTask = serde_json::from_value(data.clone()).map_err(storage)?;
    task.validate()?;
    require(task.turn_id == turn, "原任务轮次不符")?;
    let input_ids = task.task["input_sources"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(_, source)| {
            source["source_output_id"]
                .as_str()
                .or_else(|| source["binding"]["material_ref"].as_str())
        })
        .collect::<Vec<_>>();
    let mut input_material_names = BTreeMap::new();
    if !input_ids.is_empty() {
        let conn = pool.read()?;
        let mut query = conn.prepare_cached("SELECT o.id,d.name FROM json_each(?1) ids JOIN governance_records o ON o.id=ids.value AND o.owner_project=?2 AND o.type IN ('workflow_output','typed_material') JOIN source_definitions d ON d.reference=json_extract(o.data,'$.delivery_ref') AND d.type='delivery_type'").map_err(storage)?;
        input_material_names = query
            .query_map(params![json!(input_ids).to_string(), project], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()
            .map_err(storage)?;
    }
    Ok(Some(
        json!({"configured":true,"archived":record.r#type=="archived_configured_execution_task","task":data,"turn_id":turn,"current_feature":current_feature,"input_material_names":input_material_names}),
    ))
}
