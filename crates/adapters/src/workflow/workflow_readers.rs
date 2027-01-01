//! Paged workflow readers select actual scoped rows and exact immutable sources.
//! They never construct ProjectState or compile a runtime permission view.
use crate::{connection_pool::ConnectionPool, *};
use devdesk_core::{concurrency::ResourceKey, read_models::*};
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet};

// The selected instance precedes its JSON steps, history and associations in
// the loop order. On mixed histories SQLite otherwise materializes whole
// project slices before filtering them down to the selected work. Preview rows
// are optional, tied to the committed header hash and execution revision in
// the same snapshot. Exact execution details use the canonical entry.
// Unary plus removes the outer column affinity for JSON expression index
// lookups. Both sides of these comparisons store text identities.
const SCOPE: &str = "WITH RECURSIVE owners(id,kind,title) AS MATERIALIZED (
 SELECT id,'project',title FROM projects WHERE id=?1 AND id=?2
 UNION ALL SELECT json_extract(json_extract(data,'$.payload'),'$.id'),'domain_entity',
   coalesce(json_extract(json_extract(data,'$.payload'),'$.data.title'),
            json_extract(json_extract(data,'$.payload'),'$.data.name'),
            json_extract(json_extract(data,'$.payload'),'$.id'))
 FROM governance_records
 WHERE type='domain_entity' AND owner_project=?2
   AND (?1=?2 OR json_extract(json_extract(data,'$.payload'),'$.id')=?1
        OR json_extract(json_extract(data,'$.payload'),'$.origin.owner_id')=?1)
), roots(id) AS MATERIALIZED (
 SELECT i.id FROM owners o CROSS JOIN governance_records i ON json_extract(i.data,'$.owner_id')=+o.id
 WHERE i.type='workflow_instance' AND i.owner_project=?2
 AND (json_extract(i.data,'$.parent_execution_id') IS NULL OR EXISTS(SELECT 1 FROM governance_records v WHERE v.type='workflow_invocation' AND v.owner_project=?2 AND json_extract(v.data,'$.child_instance_id')=+i.id AND json_extract(v.data,'$.member_identity')=+o.id))

), selected(id) AS (
 SELECT id FROM roots
 UNION SELECT c.id FROM selected x JOIN governance_records p ON p.id=x.id CROSS JOIN json_each(p.data,'$.steps') e CROSS JOIN governance_records c ON c.type='workflow_instance' AND json_extract(c.data,'$.parent_execution_id')=json_extract(e.value,'$.id') AND c.owner_project=?2 JOIN owners o ON o.id=json_extract(c.data,'$.owner_id')
), entries(instance_id,instance_name,owner_id,owner_kind,owner_title,workflow_ref,execution,display_execution,historical,ordering,position) AS (
 SELECT i.id,i.name,o.id,o.kind,o.title,json_extract(i.data,'$.workflow_ref'),e.value,
 CASE WHEN projected.step_revision=(
     SELECT revision FROM resource_versions WHERE kind='workflow_step'
     AND resource_id=json_array(i.id,json_extract(e.value,'$.id')))
     AND json_extract(projected.data,'$.id')=json_extract(e.value,'$.id')
     AND json_extract(projected.data,'$.plan_revision_id') IS json_extract(e.value,'$.plan_revision_id')
     AND json_extract(projected.data,'$.round') IS json_extract(e.value,'$.round')
 THEN json_set(projected.data,'$.reason',json_extract(e.value,'$.reason'),'$.display_verified',1)
 ELSE e.value END,
 CASE WHEN EXISTS(
     SELECT 1 FROM governance_records newer
     WHERE newer.type='workflow_instance' AND newer.owner_project=?2
     AND json_extract(newer.data,'$.owner_id')=+o.id AND newer.rowid>i.rowid
     AND json_extract(newer.data,'$.parent_execution_id') IS NULL
 ) THEN 1 ELSE 0 END,i.rowid,CAST(e.key AS INTEGER)
 FROM selected x CROSS JOIN governance_records i ON i.id=x.id
 JOIN owners o ON o.id=json_extract(i.data,'$.owner_id')
 CROSS JOIN json_each(i.data,'$.steps') e
 LEFT JOIN workflow_display_headers header ON header.instance_id=i.id
     AND json_extract(header.record,'$.content_hash')=i.content_hash
 LEFT JOIN workflow_display_steps projected ON projected.instance_id=header.instance_id
     AND projected.execution_id=json_extract(e.value,'$.id')
 UNION ALL
 SELECT i.id,i.name,o.id,o.kind,o.title,json_extract(i.data,'$.workflow_ref'),h.data,h.data,1,h.rowid,0
 FROM selected x CROSS JOIN governance_records i ON i.id=x.id
 JOIN owners o ON o.id=json_extract(i.data,'$.owner_id')
 CROSS JOIN governance_records h
     ON h.type='workflow_execution_history' AND h.owner_project=?2
     AND json_extract(h.data,'$.workflow_instance_id')=+x.id
)";

fn optional<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p[key].as_str().filter(|value| !value.is_empty())
}
fn identifier(p: &Value, key: &str) -> Result<String> {
    devdesk_core::read_models::identifier(p, key)
}
fn observe_display_source(execution: &Value) {
    performance::record(
        if execution["display_verified"] == 1 {
            "workflow.display_projection_row"
        } else {
            "workflow.display_canonical_row"
        },
        0.0,
    );
}
pub(super) fn record(conn: &Connection, id: &str) -> Result<ConfigurationRecord> {
    let row = resource_commits::read_on(conn, &[ResourceKey::new("governance", id)])?.remove(0);
    ConfigurationRecord::from_storage(
        row.value
            .ok_or_else(|| err("not_found", "所选流程记录缺失"))?,
    )
}
fn restored(
    catalog: &ConfigurationCatalogSnapshot,
    mut row: ConfigurationRecord,
) -> Result<ConfigurationRecord> {
    row.data = source_views::restore(&catalog.state, &row.data)?;
    row.content_hash = content_digest(&row.refs, &row.data);
    Ok(row)
}
pub(super) fn source_document(
    catalog: &ConfigurationCatalogSnapshot,
    plan: &ConfigurationRecord,
) -> Result<Value> {
    let descriptor = &plan.data["plan"];
    let reference = descriptor["workflow_ref"]
        .as_str()
        .or_else(|| descriptor["workflow_revision_id"].as_str())
        .ok_or_else(|| err("storage", "原计划缺少确切工作流引用"))?;
    let mut document: WorkflowDefinition = if descriptor["document"].is_object() {
        serde_json::from_value(source_views::restore(
            &catalog.state,
            &descriptor["document"],
        )?)
        .map_err(storage)?
    } else {
        catalog.state.configuration(reference)?.decode()?
    };
    document.assign_node_ids(reference);
    Ok(json!(document))
}
pub(super) fn step_source<'a>(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    project: &str,
    instance: &str,
    e: &Value,
    cache: &'a mut BTreeMap<String, Value>,
) -> Result<&'a Value> {
    let plan = e["plan_revision_id"]
        .as_str()
        .ok_or_else(|| err("storage", "执行缺少原始计划"))?;
    let key = json!([instance, plan]).to_string();
    if !cache.contains_key(&key) {
        let row = record(conn, plan)?;
        require(
            row.r#type == "workflow_plan_revision"
                && row.scope.project_id() == Some(project)
                && row.data["instance_id"] == instance,
            "原执行计划不属于所选流程",
        )?;
        cache.insert(key.clone(), source_document(catalog, &row)?);
    }
    let document = &cache[&key];
    document["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["node_id"] == e["node_id"])
        .ok_or_else(|| err("not_found", "原执行步骤合同缺失"))
}
fn ancestor_stage(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    project: &str,
    root: Option<&str>,
    parent: &str,
    plans: &mut BTreeMap<String, Value>,
) -> Result<Option<String>> {
    let mut parent = parent.to_owned();
    let mut visited = BTreeSet::new();
    loop {
        require(visited.insert(parent.clone()), "审批流程祖先循环")?;
        let entry = conn.query_row(
            "SELECT i.id,json_extract(i.data,'$.parent_execution_id'),coalesce(
                (SELECT s.value FROM json_each(i.data,'$.steps') s WHERE json_extract(s.value,'$.id')=?1),
                (SELECT h.data FROM governance_records h
                 WHERE h.type='workflow_execution_history' AND h.owner_project=?2
                 AND json_extract(h.data,'$.workflow_instance_id')=+i.id AND h.definition_id=?1
                 ORDER BY h.rowid DESC LIMIT 1))
             FROM resource_versions v JOIN governance_records i ON i.id=json_extract(v.resource_id,'$[0]')
             WHERE v.kind='workflow_step_authority' AND json_extract(v.resource_id,'$[1]')=?1
             AND i.type='workflow_instance' AND i.owner_project=?2
             AND (?3 IS NULL OR coalesce(json_extract(i.data,'$.root_instance_id'),i.id)=?3)",
            params![parent, project, root],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, Option<String>>(2)?)),
        ).optional().map_err(storage)?;
        let Some((instance, next, raw)) = entry else {
            return Ok(None);
        };
        if let Some(next) = next {
            parent = next;
        } else if let Some(raw) = raw {
            let execution: Value = serde_json::from_str(&raw).map_err(storage)?;
            let step = step_source(conn, catalog, project, &instance, &execution, plans)?;
            return Ok(optional(step, "stage").map(str::to_owned));
        } else {
            return Ok(None);
        }
    }
}
fn actor(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    project: &str,
    e: &Value,
    step: &Value,
) -> Result<Value> {
    if let Some(session) = e["session_id"].as_str() {
        let actual=conn.query_row("SELECT agent,coalesce(json_extract(runtime_binding,'$.agent_configuration.instance_ref'),json_extract(runtime_binding,'$.agent_configuration.agent_instance_id')) FROM sessions WHERE id=?1 AND project_id=?2",params![session,project],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?))).optional().map_err(storage)?;
        if let Some((reference, instance)) = actual {
            let agent = catalog.state.configuration(&reference)?;
            return Ok(
                json!({"kind":"agent","name":agent.name,"agent_revision_id":reference,"agent_instance_id":instance,"session_id":session,"role_ref":agent.refs.get("role_ref")}),
            );
        }
    }
    let kind = step["executor"]["type"].as_str().unwrap_or("unknown");
    let assigned_agent_name = e["agent_revision_id"]
        .as_str()
        .and_then(|id| catalog.state.configuration(id).ok())
        .map(|r| format!("{}（尚未启动）", r.name));
    let name: String = match kind {
        "agent" => assigned_agent_name.unwrap_or_else(|| "Agent 尚未启动".into()),
        "workflow" => "子流程".into(),
        "control" => "流程控制".into(),
        "tool" => step["executor"]["tool_ref"]
            .as_str()
            .and_then(|id| catalog.state.configuration(id).ok())
            .map(|r| r.name.clone())
            .unwrap_or_else(|| "工具".into()),
        _ => "未记录执行方式".into(),
    };
    Ok(
        json!({"kind":kind,"name":name,"assigned_agent_ref":e["agent_revision_id"],"role_ref":step["executor"]["role_ref"]}),
    )
}

pub(super) fn responsible_role(
    catalog: &ConfigurationCatalogSnapshot,
    role: Option<&str>,
) -> Value {
    role.and_then(|reference| catalog.state.configuration(reference).ok())
        .map(|record| json!({"id":record.definition_id,"reference":record.id,"name":record.name}))
        .unwrap_or(Value::Null)
}
fn page(p: &Value) -> Result<(u64, usize)> {
    let offset = p
        .get("offset")
        .map(|v| {
            v.as_u64()
                .filter(|n| *n <= 1_000_000)
                .ok_or_else(|| err("invalid_params", "无效的读取偏移"))
        })
        .transpose()?
        .unwrap_or(0);
    let limit = p
        .get("limit")
        .map(|v| {
            v.as_u64()
                .filter(|n| *n > 0 && *n <= 100)
                .ok_or_else(|| err("invalid_params", "读取页大小必须为 1–100"))
        })
        .transpose()?
        .unwrap_or(20) as usize;
    Ok((offset, limit))
}
pub(super) fn read(
    pool: &ConnectionPool,
    catalog: &ConfigurationCatalogSnapshot,
    project: &str,
    view: WorkflowReadingView,
    p: &Value,
) -> Result<Value> {
    if p["project_id"].as_str().is_some_and(|id| id != project) {
        return Err(err("scope_violation", "流程读取跨项目"));
    }
    let owner = identifier(p, "owner_id")?;
    // This selector touches only immutable membership and the requested
    // context. Capture the pending body before opening the SQL snapshot.
    // A newer row already materialized by that snapshot takes precedence.
    let single_context = matches!(view, WorkflowReadingView::Contexts)
        .then(|| optional(p, "context_id"))
        .flatten();
    let pending = match (pool.owners(), single_context) {
        (Some(owners), Some(id)) => owners.direct(&ResourceKey::new("context", id))?,
        _ => None,
    };
    let conn = if single_context.is_some() {
        pool.raw_read()?
    } else {
        pool.read()?
    };
    conn.execute_batch("SAVEPOINT read_snapshot;")
        .map_err(storage)?;
    if configuration_cache::revision(&conn)? > catalog.revision {
        return Err(err("catalog_refresh_required", "流程读取需要更新源目录"));
    }
    let found: bool = conn
        .query_row(
            &format!("{SCOPE} SELECT EXISTS(SELECT 1 FROM owners WHERE id=?1)"),
            params![owner, project],
            |r| r.get(0),
        )
        .map_err(storage)?;
    require(found, "工作归属不属于当前项目")?;
    let _span = performance::Span::new(match view {
        WorkflowReadingView::Materials => "read_model.workflow_materials",
        WorkflowReadingView::Executions => "read_model.workflow_executions",
        WorkflowReadingView::Record => "read_model.workflow_record",
        WorkflowReadingView::Contexts => "read_model.workflow_contexts",
    });
    let mut value = match view {
        WorkflowReadingView::Materials => materials(&conn, catalog, project, &owner, p)?,
        WorkflowReadingView::Executions => executions(&conn, catalog, project, &owner, p)?,
        WorkflowReadingView::Record => read_record(&conn, catalog, project, &owner, p)?,
        WorkflowReadingView::Contexts => contexts(&conn, catalog, project, &owner, p)?,
    };
    conn.execute_batch("RELEASE read_snapshot;")
        .map_err(storage)?;
    if let Some(snapshot) = pending
        && let Some(next) = snapshot.value
        && value["context"]["revision"]
            .as_u64()
            .is_some_and(|v| v < snapshot.revision)
    {
        let row: Context = serde_json::from_value(next).map_err(storage)?;
        require(
            value["context"]["id"] == row.id && value["context"]["owner_id"] == row.owner_id,
            "背景归属已变化",
        )?;
        value["context"] = json!(row);
    }
    Ok(value)
}

fn public_record(row: &ConfigurationRecord) -> Value {
    if matches!(row.r#type.as_str(), "platform_call" | "tool_call") {
        json!({"id":row.id,"type":row.r#type,"name":row.name,"created_at":row.created_at,"data":{"status":row.data["status"],"receipt":row.data["receipt"],"error":row.data["error"]}})
    } else if row.r#type == "workflow_intent" && row.data["method"] == "conversation.send" {
        let mut value = json!(row);
        value["metadata_only"] = json!(true);
        value["data"]["command"]["payload"]
            .as_object_mut()
            .map(|p| p.remove("input"));
        value
    } else {
        json!(row)
    }
}
const RELATED: &str = "((r.type='workflow_decision' AND json_extract(r.data,'$.instance_id')=e.instance_id AND json_extract(r.data,'$.execution_id')=json_extract(e.execution,'$.id')) OR (r.type IN ('workflow_confirmation','workflow_dispatch','workflow_intent') AND r.definition_id=json_extract(e.execution,'$.id')) OR (r.type IN ('platform_call','tool_call') AND (r.id=json_extract(e.execution,'$.tool_call_id') OR (json_extract(r.data,'$.request.instance_id')=e.instance_id AND json_extract(r.data,'$.request.caller.execution_id')=json_extract(e.execution,'$.id')))))";
fn read_record(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    project: &str,
    owner: &str,
    p: &Value,
) -> Result<Value> {
    let id = identifier(p, "record_id")?;
    let sql = format!(
        "{SCOPE} SELECT EXISTS(SELECT 1 FROM governance_records r WHERE r.id=?3 AND r.owner_project=?2 AND (
            (r.type='workflow_plan_revision' AND json_extract(r.data,'$.instance_id') IN (SELECT id FROM selected))
            OR (r.type='workflow_change' AND r.definition_id IN (SELECT id FROM selected))
            OR (r.type='workflow_segment' AND json_type(r.data,'$.scope')='object' AND r.definition_id IN (SELECT id FROM selected))
            OR EXISTS(SELECT 1 FROM entries e WHERE {RELATED} OR (
                r.type='workflow_retry_draft' AND r.immutable=1
                AND r.definition_id=json_extract(e.execution,'$.id')
                AND json_extract(r.data,'$.instance_id')=e.instance_id
                AND json_extract(r.data,'$.node_id')=json_extract(e.execution,'$.node_id')
                AND json_extract(r.data,'$.previous_execution_id')=json_extract(e.execution,'$.retry_of')
            ))))"
    );
    let allowed: bool = conn
        .query_row(&sql, params![owner, project, id], |r| r.get(0))
        .map_err(storage)?;
    require(allowed, "记录不属于当前工作流程")?;
    let raw = record(conn, &id)?;
    // Strip raw platform requests before source decoding: a public receipt
    // never reconstructs private native credentials or execution permissions.
    if matches!(raw.r#type.as_str(), "platform_call" | "tool_call") {
        let visible = source_views::restore(&catalog.state, &public_record(&raw))?;
        return Ok(json!({"representation":"public_execution_receipt","record":visible}));
    }
    let mut raw = raw;
    if raw.r#type == "workflow_intent"
        && let Some(descriptor) =
            source_views::task_descriptor(&raw.data["command"]["payload"]["input"])?
    {
        let task = workflow_intents::task_facts(conn, &raw, descriptor)?;
        raw.data["command"]["payload"]
            .as_object_mut()
            .ok_or_else(|| err("storage", "任务意图缺少正文"))?
            .remove("input");
        let mut raw = restored(catalog, raw)?;
        raw.data["command"]["payload"]["input"] = json!(workflow_intents::restore_task(
            catalog,
            task,
            &mut BTreeMap::new()
        )?);
        raw.content_hash = content_digest(&raw.refs, &raw.data);
        return Ok(json!({"record":raw}));
    }
    Ok(json!({"record":restored(catalog,raw)?}))
}

type RetryHistory = BTreeMap<String, (String, u64, Option<String>)>;

fn read_retry_history(conn: &Connection, project: &str, instance: &str) -> Result<RetryHistory> {
    let mut query = conn.prepare_cached(
        "SELECT definition_id,json_extract(data,'$.step'),json_extract(data,'$.round'),json_extract(data,'$.retry_of')
         FROM governance_records
         WHERE type='workflow_execution_history' AND owner_project=?1
         AND json_extract(data,'$.workflow_instance_id')=?2 AND immutable=1",
    ).map_err(storage)?;
    query
        .query_map(params![project, instance], |row| {
            Ok((row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?)))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

fn execution_attempt(
    history: &RetryHistory,
    execution: &Value,
    predecessor: &str,
) -> Option<usize> {
    let step = execution["step"].as_str()?;
    let round = execution["round"].as_u64()?;
    let mut previous = predecessor;
    // Retry replaces the preceding execution. Rework starts a new chain.
    // Bound the walk by the available history so a malformed cycle can't loop.
    for attempt in 2..=history.len() + 1 {
        let (old_step, old_round, retry_of) = history.get(previous)?;
        if old_step != step || *old_round != round {
            return None;
        }
        let Some(older) = retry_of else {
            return Some(attempt);
        };
        previous = older;
    }
    None
}

pub(super) fn execution_outcome(conn: &Connection, project: &str, e: &Value) -> Result<Value> {
    let Some(output) = e["outputs"]["result"].as_str() else {
        return Ok(Value::Null);
    };
    let raw: Option<(String, bool)> = conn
        .query_row(
            "SELECT json_object('status',json_extract(data,'$.value.status'),
             'skipped',json_extract(data,'$.value.skipped'),
             'expected_failure',json_extract(data,'$.value.expected_failure'),
             'reason',substr(json_extract(data,'$.value.reason'),1,128),
             'counts',json_extract(data,'$.value.counts'),
             'revision',json_extract(data,'$.value.revision'),
             'approve',json_extract(data,'$.value.approve')),
             coalesce(json_extract(data,'$.value.$devdesk_project_payload_v1.bytes') <= 524288
               AND (json_extract(data,'$.delivery_ref') LIKE '%.delivery-independent-test-report:%'
                 OR json_extract(data,'$.delivery_ref') LIKE '%.delivery-regression-test-receipt:%'
                 OR json_extract(data,'$.delivery_ref') LIKE '%.delivery-review:%'),0)
         FROM governance_records WHERE id=?1 AND owner_project=?2 AND type='workflow_output'
             AND json_extract(data,'$.execution_id')=?3",
            params![output, project, e["id"].as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((raw, packed_receipt)) = raw else {
        return Ok(Value::Null);
    };
    if packed_receipt {
        let output = record(conn, output)?;
        let value = &output.data["value"];
        return Ok(
            json!({"status":value["status"],"skipped":value["skipped"],"expected_failure":value["expected_failure"],
            "reason":value["reason"].as_str().map(|reason| reason.chars().take(128).collect::<String>()),"counts":value["counts"],"revision":value["revision"],"approve":value["approve"]}),
        );
    }
    serde_json::from_str(&raw).map_err(storage)
}

fn test_failure_summary(value: &Value) -> Option<Value> {
    let report = value["execution"]["stdout"].as_str()?;
    let mut assertions = 0;
    let mut environment = 0;
    let mut examples = Vec::new();
    for event in report
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
    {
        if event["devdesk_test_report"] != 1 || event["event"] != "fail" {
            continue;
        }
        match event["classification"].as_str() {
            Some("assertion") => assertions += 1,
            Some("environment") => {
                environment += 1;
                if examples.len() < 2
                    && let Some(name) = event["diagnostic"]["name"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                {
                    examples.push(name.chars().take(160).collect::<String>());
                }
            }
            _ => {}
        }
    }
    Some(json!({
        "assertions": assertions,
        "environment": environment,
        "examples": examples,
        "failure_type": value["failure_type"],
    }))
}

// The public directory is a projection of the exact dispatched context.
// It never exposes prompts, credentials, supplemental messages or tool payloads.
fn step_history(execution: &Value) -> Value {
    let prior = &execution["runtime_context"]["step_session"]["prior_rounds"];
    Value::Array(prior.as_array().into_iter().flatten().map(|row|{
        let failure=row["failure"].as_object().map(|_|json!({
            "code":row["failure"]["code"],"message":row["failure"]["message"],"effect":row["failure"]["effect"]
        }));
        let feedback=row["feedback"].as_array().into_iter().flatten().map(|entry|json!({
            "id":entry["id"],"operation":entry["operation"],"reason":entry["reason"]
        })).collect::<Vec<_>>();
        json!({"execution_id":row["execution_id"],"round":row["round"],"status":row["status"],"failure":failure,"feedback":feedback})
    }).collect())
}

fn executions(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    project: &str,
    owner: &str,
    p: &Value,
) -> Result<Value> {
    let (offset, limit) = page(p)?;
    let instance = optional(p, "instance_id");
    let execution = optional(p, "execution_id");
    if p["view"] == "owners" && instance.is_none() && execution.is_none() {
        let sql = format!(
            "{SCOPE} SELECT DISTINCT json_extract(record.data,'$.owner_id') AS owner
             FROM selected CROSS JOIN governance_records record ON record.id=selected.id
             ORDER BY owner"
        );
        let mut statement = conn.prepare_cached(&sql).map_err(storage)?;
        let owners = statement
            .query_map(params![owner, project], |row| row.get::<_, Id>(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        return Ok(json!({"owners": owners}));
    }
    let source = if execution.is_some() {
        "execution"
    } else {
        "display_execution"
    };
    let directory = p["view"] == "directory" && execution.is_none();
    let projection = if execution.is_some() {
        "execution".to_owned()
    } else {
        let reason = if directory {
            "NULL"
        } else {
            "json_extract(execution,'$.reason')"
        };
        format!(
            "json_object('id',json_extract(execution,'$.id'),'node_id',json_extract(execution,'$.node_id'),'plan_revision_id',json_extract(execution,'$.plan_revision_id'),'step',json_extract(execution,'$.step'),'round',json_extract(execution,'$.round'),'step_session_id',json_extract(execution,'$.step_session_id'),'session_round',json_extract(execution,'$.session_round'),'previous_execution_id',json_extract(execution,'$.previous_execution_id'),'sequence',json_extract(execution,'$.sequence'),'status',json_extract(execution,'$.status'),'reason',{reason},'display_verified',json_extract(execution,'$.display_verified'),'started',json_extract(execution,'$.started'),'finished',json_extract(execution,'$.finished'),'session_id',json_extract(execution,'$.session_id'),'turn_id',json_extract(execution,'$.turn_id'),'agent_revision_id',json_extract(execution,'$.agent_revision_id'),'outputs',json_extract(execution,'$.outputs'))"
        )
    };
    let sql = format!(
        "{SCOPE}, page AS MATERIALIZED (
            SELECT instance_id,instance_name,owner_id,owner_title,{source} AS execution,historical,ordering,position,
                json_extract(entries.execution,'$.retry_of') AS retry_of
            FROM entries WHERE (?3 IS NULL OR instance_id=?3)
            AND (?4 IS NULL OR json_extract(entries.execution,'$.id')=?4)
            ORDER BY historical,ordering,position LIMIT ?5 OFFSET ?6
         )
         SELECT instance_id,instance_name,owner_id,owner_title,{projection},historical,retry_of
         FROM page ORDER BY historical,ordering,position"
    );
    let sql_span = performance::Span::new("workflow.list_sql");
    let mut statement = conn.prepare_cached(&sql).map_err(storage)?;
    let mut rows = statement
        .query_map(
            params![owner, project, instance, execution, limit + 1, offset],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, bool>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    drop(sql_span);
    let more = rows.len() > limit;
    rows.truncate(limit);
    let mut records = Vec::new();
    let mut plans = BTreeMap::new();
    let mut exact = None;
    let mut instance_metadata = BTreeMap::<String, Value>::new();
    let mut ancestor_stages = BTreeMap::new();
    let mut retry_history = BTreeMap::new();
    for (instance, name, owner, title, raw, historical, retry_of) in rows {
        let e: Value =
            source_views::restore(&catalog.state, &payload_store::decode_step(conn, &raw)?)?;
        if execution.is_none() {
            observe_display_source(&e);
        }
        let step = step_source(conn, catalog, project, &instance, &e, &mut plans)?;
        let outputs=e["outputs"].as_object().into_iter().flatten().map(|(port,id)|{
            let reference=step["outputs"][port]["delivery_ref"].as_str().unwrap_or("");
            json!({"id":id,"port":port,"turn_id":e["turn_id"],"name":catalog.state.configuration(reference).ok().map(|r|&r.name)})
        }).collect::<Vec<_>>();
        if !instance_metadata.contains_key(&instance) {
            let raw:String=conn.query_row("SELECT json_object('parent_execution_id',json_extract(data,'$.parent_execution_id'),'root_instance_id',json_extract(data,'$.root_instance_id')) FROM governance_records WHERE id=?1 AND type='workflow_instance'",[&instance],|r|r.get(0)).map_err(storage)?;
            instance_metadata.insert(
                instance.clone(),
                serde_json::from_str(&raw).map_err(storage)?,
            );
        }
        let header = &instance_metadata[&instance];
        let step_name = step["name"].clone();
        let stage = step["stage"].clone();
        let responsible = responsible_role(catalog, step["responsible_role_ref"].as_str());
        let mut actor = actor(conn, catalog, project, &e, step)?;
        if let Some(role) = optional(&actor, "role_ref")
            .and_then(|reference| catalog.state.configuration(reference).ok())
        {
            actor["role_id"] = json!(role.definition_id);
            actor["role_name"] = json!(role.name);
        }
        let root_stage = if let Some(parent) = optional(header, "parent_execution_id") {
            let root = optional(header, "root_instance_id");
            let key = (root.map(str::to_owned), parent.to_owned());
            let stored = match ancestor_stages.entry(key) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => entry.insert(ancestor_stage(
                    conn, catalog, project, root, parent, &mut plans,
                )?),
            };
            stored.as_deref().or(stage.as_str())
        } else {
            stage.as_str()
        };
        let attempt = if let Some(predecessor) = retry_of.as_deref() {
            let history = match retry_history.entry(instance.clone()) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(read_retry_history(conn, project, &instance)?)
                }
            };
            execution_attempt(history, &e, predecessor)
        } else {
            Some(1)
        };
        let outcome = if directory {
            Value::Null
        } else {
            execution_outcome(conn, project, &e)?
        };
        let metadata = json!({"parent_execution_id":header["parent_execution_id"],"root_instance_id":header["root_instance_id"],"context_available":e["status"]!="queued","execution_available":e["status"]!="queued","id":e["id"],"instance_id":instance,"instance_name":name,"owner_id":owner,"owner_title":title,
            "step_name":step_name,"stage":stage,"root_stage":root_stage,"step_session_id":e["step_session_id"],"session_round":e["session_round"],"previous_execution_id":e["previous_execution_id"],"sequence":e["sequence"],"round":e["round"],"attempt":attempt,"retry_of":retry_of,"status":e["status"],"reason":e["reason"],"started":e["started"],"finished":e["finished"],"historical":historical,
            "session_id":e["session_id"],"turn_id":e["turn_id"],"actor":actor,"outputs":outputs,"outcome":outcome,"responsible_role":responsible});
        if execution.is_some() {
            exact = Some((metadata.clone(), e));
        }
        records.push(metadata);
    }
    if let Some(id) = execution {
        let (mut metadata, e) = exact.ok_or_else(|| err("not_found", "执行不属于当前工作范围"))?;
        if let Some(drafts) = e["runtime_context"].get("retry_drafts") {
            metadata["retry_drafts"] = drafts.clone();
        }
        metadata["step_history"] = step_history(&e);
        metadata["input_materials"] = json!(input_materials(
            conn,
            project,
            &identifier(&metadata, "instance_id")?,
            id,
            &format!("workflow-inputs:{id}")
        )?);
        if p["view"] == "material_references" {
            return Ok(json!({"record":metadata}));
        }
        if metadata["outcome"]["counts"]["failed"]
            .as_u64()
            .is_some_and(|n| n > 0)
            && let Some(output_id) = e["outputs"]["result"].as_str()
        {
            let output = record(conn, output_id)?;
            if let Some(summary) = test_failure_summary(&output.data["value"]) {
                metadata["outcome"]["test_failures"] = summary;
            }
        }
        if p["view"] == "without_facts" {
            return Ok(json!({"record":metadata,"execution":e}));
        }
        // The execution was already resolved in this transaction and checked
        // against the owner. Seek each kind of fact from that exact record.
        let sql = "SELECT id FROM (
            SELECT rowid, id FROM governance_records
              WHERE type='workflow_decision' AND owner_project=?1
                AND json_extract(data,'$.instance_id')=?2 AND json_extract(data,'$.execution_id')=?3
            UNION
            SELECT rowid, id FROM governance_records
              WHERE type IN ('workflow_confirmation','workflow_dispatch','workflow_intent')
                AND owner_project=?1 AND definition_id=?3
            UNION
            SELECT rowid, id FROM governance_records
              WHERE id=?4 AND owner_project=?1 AND type IN ('platform_call','tool_call')
            UNION
            SELECT rowid, id FROM governance_records
              WHERE type='platform_call' AND owner_project=?1
                AND coalesce(json_extract(data,'$.request.caller.execution_id'),definition_id)=?3
                AND json_extract(data,'$.request.caller.execution_id')=?3
                AND json_extract(data,'$.request.instance_id')=?2
            UNION
            SELECT rowid, id FROM governance_records
              WHERE type='tool_call' AND owner_project=?1
                AND json_extract(data,'$.request.caller.execution_id')=?3
                AND json_extract(data,'$.request.instance_id')=?2
        ) ORDER BY rowid LIMIT 101 OFFSET ?5";
        let _facts = performance::Span::new("workflow.execution_facts");
        let fact_offset = p
            .get("fact_offset")
            .map(|v| {
                v.as_u64()
                    .filter(|n| *n <= 1_000_000)
                    .ok_or_else(|| err("invalid_params", "无效的事实分页"))
            })
            .transpose()?
            .unwrap_or(0);
        let mut statement = conn.prepare_cached(sql).map_err(storage)?;
        let mut ids = statement
            .query_map(
                params![
                    project,
                    metadata["instance_id"].as_str(),
                    id,
                    e["tool_call_id"].as_str(),
                    fact_offset
                ],
                |r| r.get::<_, String>(0),
            )
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        let more = ids.len() > 100;
        ids.truncate(100);
        let facts = ids
            .iter()
            .map(|id| {
                let raw = record(conn, id)?;
                source_views::restore(&catalog.state, &public_record(&raw))
            })
            .collect::<Result<Vec<_>>>()?;
        return Ok(
            json!({"record":metadata,"execution":e,"facts":facts,"facts_more":more,"next_fact_offset":more.then_some(fact_offset+100)}),
        );
    }
    let mut result = json!({"records":records,"offset":offset,"limit":limit,"more":more,"next_offset":more.then_some(offset+limit as u64)});
    if p["include_default"] == true {
        let available = records
            .iter()
            .filter(|row| row["execution_available"] == true);
        let current = available.clone().filter(|row| row["historical"] == false);
        let default = current
            .clone()
            .find(|row| {
                matches!(
                    row["status"].as_str(),
                    Some("running" | "failed" | "needs_reconciliation" | "waiting_confirmation")
                )
            })
            .or_else(|| current.into_iter().next())
            .or_else(|| available.into_iter().next());
        if let Some(default) = default
            && let Ok(detail) = executions(
                conn,
                catalog,
                project,
                owner,
                &json!({
                    "execution_id": default["id"],
                    "instance_id": default["instance_id"],
                    "view": "without_facts",
                }),
            )
        {
            result["selected"] = detail;
        }
        // An unreadable default leaves the directory usable. The exact reader
        // can still report the error for that record independently.
    }
    Ok(result)
}

fn input_materials(
    conn: &Connection,
    project: &str,
    instance: &str,
    execution: &str,
    manifest: &str,
) -> Result<Vec<Value>> {
    let mut sources = conn.prepare_cached(
        "WITH manifest AS (
            SELECT data FROM governance_records
            WHERE id=?1 AND definition_id=?2 AND type='workflow_input_manifest' AND owner_project=?3
         ), inputs AS (
            SELECT 0 AS group_order,t.key,t.value FROM manifest,json_each(manifest.data,'$.targets') t
            UNION ALL
            SELECT 1,t.key,t.value FROM manifest,json_each(manifest.data,'$.executor_inputs') t
         )
         SELECT json_extract(t.value,'$.input'),o.id,coalesce(d.name,json_extract(o.data,'$.delivery_ref')),
            CASE WHEN o.type='typed_material' THEN json_extract(material_root.data,'$.owner_id')
                 WHEN json_extract(t.value,'$.binding.source.step')='$input' THEN json_extract(origin.value,'$.owner_id')
                 ELSE json_extract(consumer.data,'$.owner_id') END
         FROM inputs t
         JOIN governance_records consumer ON consumer.id=?4 AND consumer.type='workflow_instance' AND consumer.owner_project=?3
         JOIN governance_records o ON o.id=json_extract(t.value,'$.origin_ref') AND o.owner_project=?3
         LEFT JOIN json_each(consumer.data,'$.input_origins') origin
             ON json_extract(t.value,'$.binding.source.step')='$input'
             AND origin.key=json_extract(t.value,'$.binding.source.port') AND json_extract(origin.value,'$.output_id')=o.id
         LEFT JOIN governance_records material_root ON o.type='typed_material'
             AND material_root.id=json_extract(o.data,'$.root_instance_id')
             AND material_root.type='workflow_instance' AND material_root.owner_project=?3
         LEFT JOIN source_definitions d ON d.reference=json_extract(o.data,'$.delivery_ref') AND d.type='delivery_type'
         WHERE o.type IN ('workflow_output','typed_material') ORDER BY t.group_order,t.key LIMIT 40",
    ).map_err(storage)?;
    sources.query_map(params![manifest,execution,project,instance],|source| {
        Ok(json!({"port":source.get::<_,String>(0)?,"id":source.get::<_,String>(1)?,"name":source.get::<_,Option<String>>(2)?,"owner_id":source.get::<_,Option<String>>(3)?}))
    }).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)
}

fn materials(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    project: &str,
    owner: &str,
    p: &Value,
) -> Result<Value> {
    if let Some(id) = optional(p, "output_id") {
        let sql = format!("{SCOPE} SELECT d.id FROM documents d WHERE d.id=?3 AND d.project_id=?2");
        if let Some(id) = conn
            .query_row(&sql, params![owner, project, id], |r| r.get::<_, String>(0))
            .optional()
            .map_err(storage)?
        {
            let document =
                load_table_filtered_params::<Document>(conn, "documents", "id=?1", &[&id])?
                    .remove(0);
            return Ok(json!({"document":document}));
        }
        let sql = format!(
            "{SCOPE} SELECT m.id,owners.title FROM governance_records m
             JOIN selected s ON s.id=json_extract(m.data,'$.root_instance_id')
             JOIN governance_records root ON root.id=s.id
             JOIN owners ON owners.id=json_extract(root.data,'$.owner_id')
             WHERE m.id=?3 AND m.type='typed_material' AND m.immutable=1 AND m.owner_project=?2"
        );
        if let Some((id, title)) = conn
            .query_row(&sql, params![owner, project, id], |r| {
                Ok((r.get::<_, Id>(0)?, r.get::<_, String>(1)?))
            })
            .optional()
            .map_err(storage)?
        {
            let material = restored(catalog, record(conn, &id)?)?;
            let reference = identifier(&material.data, "delivery_ref")?;
            let mut definitions = BTreeMap::new();
            let delivery = catalog.state.configuration(&reference).ok();
            if let Some(delivery) = delivery.filter(|row| row.r#type == "delivery_type") {
                for spec in delivery
                    .refs
                    .get("spec_refs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if let Ok(row) = catalog.state.configuration(spec)
                        && row.r#type == "spec"
                    {
                        definitions.insert(spec.to_owned(), row);
                    }
                }
                definitions.insert(reference.clone(), delivery);
            }
            return Ok(json!({
                "record":{"id":id,"delivery_name":delivery.map_or(&reference, |row| &row.name),
                    "owner_title":title,"step_name":"手工导入","status":"已导入"},
                "output":material.data,"definitions":definitions
            }));
        }
    }
    let (offset, limit) = page(p)?;
    let output = optional(p, "output_id");
    let execution = optional(p, "execution_id");
    let directory = p["view"] == "directory" && output.is_none();
    let group = optional(p, "group_id");
    let target = optional(p, "selected_output_id");
    let output_execution = if let Some(id) = output {
        // Narrow the material join using the output's producing execution.
        // The scoped entries and port join still establish access to it.
        let producing_execution: Option<String> = conn
            .prepare_cached(
                "SELECT json_extract(data,'$.execution_id') FROM governance_records
                 WHERE id=?1 AND owner_project=?2 AND type='workflow_output'",
            )
            .map_err(storage)?
            .query_row(params![id, project], |row| row.get(0))
            .optional()
            .map_err(storage)?
            .flatten();
        let producing_execution = producing_execution
            .filter(|producing| execution.is_none_or(|requested| requested == producing))
            .ok_or_else(|| err("not_found", "产物不属于当前工作流程"))?;
        Some(producing_execution)
    } else {
        None
    };
    let execution = output_execution.as_deref().or(execution);
    let producing_instance = if directory || output.is_some() {
        None
    } else {
        group.and_then(|group| {
            let key: [Value; 3] = serde_json::from_str(group).ok()?;
            key[0].as_str().map(str::to_owned)
        })
    };
    let search = p["search"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(200)
        .collect::<String>()
        .to_lowercase();
    // A carried-forward execution can also exist in history. Its immutable
    // outputs still have one identity, including in totals and group pages.
    let mut cte = format!(
        "{SCOPE}, material_entries AS MATERIALIZED (
            SELECT instance_id,instance_name,owner_id,owner_kind,owner_title,workflow_ref,
                display_execution AS execution,historical,ordering
            FROM entries WHERE (?4 IS NULL OR json_extract(entries.execution,'$.id')=?4)
                AND (?9 IS NULL OR instance_id=?9)
        ), output_keys AS (
            SELECT e.instance_id,e.instance_name,e.owner_id,e.owner_kind,e.owner_title,e.workflow_ref,
                e.execution,e.historical,o.id,o.created_at,ports.key AS port,p.id AS plan_id,
                row_number() OVER (PARTITION BY o.id ORDER BY e.historical,e.ordering DESC) AS material_position,
                json_extract(o.data,'$.delivery_ref') AS delivery_ref
            FROM material_entries e JOIN json_each(e.execution,'$.outputs') ports
            JOIN governance_records o ON o.id=ports.value AND o.type='workflow_output' AND o.owner_project=?2
                AND json_extract(o.data,'$.execution_id')=json_extract(e.execution,'$.id')
            JOIN governance_records p ON p.id=json_extract(e.execution,'$.plan_revision_id')
                AND p.type='workflow_plan_revision' AND p.owner_project=?2 AND json_extract(p.data,'$.instance_id')=e.instance_id
            WHERE (?3 IS NULL OR o.id=?3)
        ), material_keys AS MATERIALIZED (
            SELECT *,json_array(instance_id,coalesce(nullif(json_extract(execution,'$.node_id'),''),json_extract(execution,'$.step')),
                CASE WHEN instr(delivery_ref,':')>0 THEN substr(delivery_ref,1,instr(delivery_ref,':')-1)
                ELSE delivery_ref END) AS group_id
            FROM output_keys WHERE material_position=1
        )"
    );
    // Names are needed before ranking only for search. For ordinary pages,
    // resolve frozen definitions and outcome metadata for the selected rows.
    let indexed_steps = feature_cache::connection_feature(conn).is_some();
    let material_details = |source| {
        let (step, stage, position, plan_steps) = if indexed_steps {
            (
                "CASE WHEN by_node.position<=by_key.position OR by_key.position IS NULL THEN by_node.step ELSE by_key.step END",
                "CASE WHEN by_node.position<=by_key.position OR by_key.position IS NULL THEN by_node.stage ELSE by_key.stage END",
                "1",
                "LEFT JOIN feature_cache_plan_steps by_node
                    ON by_node.plan_id=p.id AND by_node.match_kind=1
                    AND by_node.match_key=json_extract(k.execution,'$.node_id')
                LEFT JOIN feature_cache_plan_steps by_key
                    ON by_key.plan_id=p.id AND by_key.match_kind=0
                    AND by_key.match_key=json_extract(k.execution,'$.step')",
            )
        } else {
            (
                "s.value",
                "st.value",
                "row_number() OVER (PARTITION BY k.id ORDER BY s.key,st.key)",
                "LEFT JOIN source_definitions w ON w.reference=coalesce(json_extract(p.data,'$.plan.workflow_ref'),json_extract(p.data,'$.plan.workflow_revision_id')) AND w.type='workflow'
                LEFT JOIN json_each(coalesce(json_extract(p.data,'$.plan.document'),w.data),'$.steps') s
                    ON json_extract(s.value,'$.node_id')=json_extract(k.execution,'$.node_id')
                        OR (coalesce(json_extract(s.value,'$.node_id'),'')='' AND json_extract(s.value,'$.key')=json_extract(k.execution,'$.step'))
                LEFT JOIN json_each(coalesce(json_extract(p.data,'$.plan.document'),w.data),'$.stages') st
                    ON json_extract(st.value,'$.key')=json_extract(s.value,'$.stage')",
            )
        };
        format!(
            "SELECT k.*,{step} AS step,{stage} AS stage,
                d.name AS current_name,json_extract(d.data,'$.format') AS current_format,
                json_object('status',json_extract(o.data,'$.value.status'),
                    'skipped',json_extract(o.data,'$.value.skipped'),
                    'expected_failure',json_extract(o.data,'$.value.expected_failure'),
                    'reason',substr(json_extract(o.data,'$.value.reason'),1,128),
                    'counts',json_extract(o.data,'$.value.counts'),
                    'base_revision',json_extract(o.data,'$.provenance.base_revision'),
                    'revision',coalesce(json_extract(o.data,'$.provenance.revision'),json_extract(o.data,'$.value.revision')),
                    'comparison',json_extract(o.data,'$.provenance.comparison'),
                    'approve',json_extract(o.data,'$.value.approve')) AS outcome,
                json_extract(o.data,'$.input_manifest_ref') AS input_manifest_ref,
                json_extract(p.data,'$.plan.definitions.' || json_quote(k.delivery_ref)) AS frozen_delivery,
                {position} AS detail_position
            FROM {source} k
            CROSS JOIN governance_records o ON o.id=k.id
            CROSS JOIN governance_records p ON p.id=k.plan_id
            {plan_steps}
            LEFT JOIN source_definitions d ON d.reference=k.delivery_ref AND d.type='delivery_type'"
        )
    };
    const MATERIAL_LABELS: &str =
        "coalesce(current_name,json_extract(frozen_delivery,'$.name'),delivery_ref) AS delivery_name,
         coalesce(current_format,json_extract(frozen_delivery,'$.data.format')) AS format";
    if search.is_empty() {
        cte.push_str(", material_rows AS (SELECT * FROM material_keys WHERE ?5='')");
    } else {
        cte.push_str(&format!(
            ", material_details AS ({}), material_rows AS MATERIALIZED (
                SELECT *,{MATERIAL_LABELS} FROM material_details WHERE detail_position=1
                AND instr(lower(coalesce(current_name,json_extract(frozen_delivery,'$.name'),delivery_ref)
                    ||' '||coalesce(json_extract(step,'$.name'),'')||' '||coalesce(json_extract(stage,'$.name'),'')||' '||owner_title||' '||port),?5)>0
            )",
            material_details("material_keys")
        ));
    }
    let sql_span = performance::Span::new("workflow.list_sql");
    let page_rows = if directory {
        // The directory returns one representative per producing step and delivery
        // type. An exact link can also open its group outside the current page.
        ", ranked AS (
            SELECT *,row_number() OVER member_order AS member_number,
                count(*) OVER (PARTITION BY group_id) AS group_size
            FROM material_rows
            WINDOW member_order AS (PARTITION BY group_id ORDER BY created_at,id)
        ), with_target AS (
            SELECT *,max(CASE WHEN id=?6 THEN member_number END) OVER (PARTITION BY group_id) AS selected_position
            FROM ranked
        ), group_heads AS (
            SELECT *,count(*) OVER () AS group_count,sum(group_size) OVER () AS total,
                row_number() OVER (ORDER BY created_at,id) AS group_number
            FROM with_target WHERE member_number=1
        ), page_rows AS (
            SELECT * FROM group_heads WHERE group_number BETWEEN ?8+1 AND ?8+?7 OR selected_position IS NOT NULL
        )"
    } else {
        ", page_rows AS (
            SELECT *,count(*) OVER () AS total,1 AS group_size,NULL AS selected_position,0 AS group_count
            FROM material_rows WHERE (?6 IS NULL OR group_id=?6)
            ORDER BY created_at,id LIMIT ?7 OFFSET ?8
        )"
    };
    let page_details = if search.is_empty() {
        format!(
            ", page_details AS ({}), details AS (
                SELECT *,{MATERIAL_LABELS} FROM page_details WHERE detail_position=1
            )",
            material_details("page_rows")
        )
    } else {
        ", details AS (SELECT * FROM page_rows)".into()
    };
    let mut statement=conn.prepare_cached(&format!("{cte}{page_rows}{page_details} SELECT instance_id,instance_name,owner_id,owner_kind,owner_title,workflow_ref,json_object('id',json_extract(execution,'$.id'),'step',json_extract(execution,'$.step'),'path',json_extract(execution,'$.path'),'status',json_extract(execution,'$.status'),'round',json_extract(execution,'$.round'),'step_session_id',json_extract(execution,'$.step_session_id'),'session_round',json_extract(execution,'$.session_round'),'previous_execution_id',json_extract(execution,'$.previous_execution_id'),'sequence',json_extract(execution,'$.sequence'),'plan_revision_id',json_extract(execution,'$.plan_revision_id'),'turn_id',json_extract(execution,'$.turn_id'),'session_id',json_extract(execution,'$.session_id'),'historical',json(CASE historical WHEN 0 THEN 'false' ELSE 'true' END),'display_verified',json_extract(execution,'$.display_verified')),id,created_at,port,delivery_name,format,step,stage,delivery_ref,total,outcome,input_manifest_ref,group_id,group_size,selected_position,group_count FROM details ORDER BY created_at,id")).map_err(storage)?;
    let rows=statement.query_map(params![owner,project,output,execution,search,if directory {target}else{group},if output.is_some(){1}else{limit},offset,producing_instance],|r|{
        let _decode = performance::Span::new("workflow.row_decode");
        let e:Value=serde_json::from_str(&r.get::<_,String>(6)?).map_err(|e|rusqlite::Error::FromSqlConversionFailure(6,rusqlite::types::Type::Text,Box::new(e)))?;
        observe_display_source(&e);
        let parse = |column| -> rusqlite::Result<Value> {
            r.get::<_,Option<String>>(column)?.map(|raw| serde_json::from_str(&raw).map_err(|error|rusqlite::Error::FromSqlConversionFailure(column,rusqlite::types::Type::Text,Box::new(error)))).transpose().map(Option::unwrap_or_default)
        };
        let step = parse(12)?;
        let stage = parse(13)?;
        Ok((r.get::<_,u64>(15)?,r.get::<_,u64>(21)?,json!({"instance_id":r.get::<_,String>(0)?,"workflow_name":r.get::<_,String>(1)?,"owner_id":r.get::<_,String>(2)?,"owner_kind":r.get::<_,String>(3)?,"owner_title":r.get::<_,String>(4)?,"workflow_ref":r.get::<_,String>(5)?,"execution_id":e["id"],"turn_id":e["turn_id"],"session_id":e["session_id"],"historical":e["historical"],"status":e["status"],"step_session_id":e["step_session_id"],"session_round":e["session_round"],"previous_execution_id":e["previous_execution_id"],"sequence":e["sequence"],"round":e["round"],"path":e["path"],"step":e["step"],"step_name":step["name"].as_str().or_else(||e["step"].as_str()),"stage_name":stage["name"],"plan_revision_id":e["plan_revision_id"],"id":r.get::<_,String>(7)?,"created_at":r.get::<_,u64>(8)?,"port":r.get::<_,String>(9)?,"delivery_ref":r.get::<_,String>(14)?,"delivery_name":r.get::<_,String>(10)?,"format":r.get::<_,Option<String>>(11)?,"outcome":parse(16)?,"input_manifest_ref":r.get::<_,Option<String>>(17)?,"group_id":r.get::<_,String>(18)?,"group_size":r.get::<_,u64>(19)?,"selected_position":r.get::<_,Option<u64>>(20)?})))
    }).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;
    let (total, group_count) = match rows.first() {
        Some((total, group_count, _)) => (*total, *group_count),
        None if offset == 0 => (0, 0),
        None => conn
            .query_row(
                &format!("{cte} SELECT count(*),count(DISTINCT group_id) FROM material_rows WHERE (?6 IS NULL OR group_id=?6)"),
                params![owner, project, output, execution, search, group, limit, offset, producing_instance],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(storage)?,
    };
    drop(sql_span);
    let mut rows = rows
        .into_iter()
        .map(|(_, _, v)| source_views::restore(&catalog.state, &v))
        .collect::<Result<Vec<_>>>()?;
    let default = if directory && target.is_none() && p["include_default"] == true {
        rows.first().and_then(|row| {
            default_material_detail(conn, catalog, project, row)
                .ok()
                .flatten()
        })
    } else {
        None
    };
    for row in &mut rows {
        material_metadata(conn, project, row, output.is_some())?;
    }
    if output.is_some() {
        let metadata = rows
            .pop()
            .ok_or_else(|| err("not_found", "产物不属于当前工作流程"))?;
        return material_detail(conn, catalog, metadata);
    }
    if directory {
        let mut result = json!({"groups":rows,"total":total,"group_count":group_count});
        if let Some(detail) = default {
            result["selected"] = detail;
        }
        return Ok(result);
    }
    Ok(json!({"records":rows,"total":total,"offset":offset,"limit":limit}))
}

fn material_metadata(conn: &Connection, project: &str, row: &mut Value, exact: bool) -> Result<()> {
    if (exact || row["group_size"] == 1)
        && matches!(
            row["delivery_name"].as_str(),
            Some("Test Report" | "Regression Test Receipt" | "Review Report")
        )
    {
        row["outcome"] = execution_outcome(
            conn,
            project,
            &json!({"id":row["execution_id"],"outputs":{"result":row["id"]}}),
        )?;
    }
    let manifest = row
        .as_object_mut()
        .and_then(|fields| fields.remove("input_manifest_ref"))
        .and_then(|value| value.as_str().map(str::to_owned));
    if (exact || row["delivery_name"] == "Review Report")
        && let (Some(manifest), Some(instance), Some(execution)) = (
            manifest,
            row["instance_id"].as_str(),
            row["execution_id"].as_str(),
        )
    {
        row["input_materials"] = json!(input_materials(
            conn, project, instance, execution, &manifest
        )?);
    }
    Ok(())
}

fn default_material_detail(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    project: &str,
    row: &Value,
) -> Result<Option<Value>> {
    // The directory already established ownership of this exact output. Keep
    // large bodies on the separate detail path so they do not delay the list.
    let bytes: u64 = conn
        .query_row(
            "SELECT coalesce(json_extract(data,'$.value.$devdesk_project_payload_v1.bytes'),json_extract(data,'$.history_value_bytes'),
               length(CAST(json_extract(data,'$.value') AS BLOB)),0)
             FROM governance_records WHERE id=?1 AND owner_project=?2 AND type='workflow_output'",
            params![row["id"].as_str(), project],
            |value| value.get(0),
        )
        .map_err(storage)?;
    if bytes > 64 * 1024 {
        return Ok(None);
    }
    let mut metadata = row.clone();
    metadata["group_size"] = json!(1);
    metadata["selected_position"] = Value::Null;
    material_metadata(conn, project, &mut metadata, true)?;
    material_detail(conn, catalog, metadata).map(Some)
}

fn material_detail(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    mut metadata: Value,
) -> Result<Value> {
    let id = identifier(&metadata, "id")?;
    let output = restored(catalog, record(conn, &id)?)?;
    let reference = output.data["delivery_ref"]
        .as_str()
        .ok_or_else(|| err("storage", "交付引用缺失"))?;
    let mut archived = None;
    let mut definition = |reference: &str, kind: &str| -> Result<Option<ConfigurationRecord>> {
        let record = match catalog.state.configuration(reference) {
            Ok(record) => Some(record.clone()),
            Err(error) if error.code == "not_found" => {
                if archived.is_none() {
                    // The list query already verified the plan belongs to this execution and project.
                    let plan = record(conn, &identifier(&metadata, "plan_revision_id")?)?;
                    archived = Some(plan.data);
                }
                archived
                    .as_ref()
                    .and_then(|plan| plan["plan"]["definitions"].get(reference))
                    .map(|source| ConfigurationRecord::from_storage(source.clone()))
                    .transpose()?
            }
            Err(error) => return Err(error),
        };
        if let Some(record) = &record {
            require(
                record.r#type == kind && record.id == reference,
                "冻结交付定义身份无效",
            )?;
        }
        Ok(record)
    };
    let mut definitions = BTreeMap::new();
    if let Some(delivery) = definition(reference, "delivery_type")? {
        for spec in delivery
            .refs
            .get("spec_refs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if let Some(spec) = definition(spec, "spec")? {
                definitions.insert(spec.id.clone(), spec);
            }
        }
        definitions.insert(reference.to_owned(), delivery);
    }
    metadata["delivery_ref"] = json!(reference);
    Ok(json!({"record":metadata,"output":output.data,"definitions":definitions}))
}

fn controller_trigger(raw: &str) -> Value {
    let Ok(input) = serde_json::from_str::<Value>(raw) else {
        return Value::Null;
    };
    let mut seen = std::collections::BTreeSet::new();
    let events = input["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|event| {
            let change = &event["source"]["change"];
            let kind = change["kind"].as_str()?;
            let changes = change["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| match item["kind"].as_str()? {
                    "execution" => {
                        let execution = &item["execution"];
                        Some(json!({"execution_id":execution["execution_id"],"step":execution["step"],"status":execution["status"]}))
                    }
                    "status" => Some(json!({"status":item["value"]})),
                    _ => None,
                })
                .take(6)
                .collect::<Vec<_>>();
            let event = json!({
                "id":event["id"],"kind":kind,"status":change["status"],"changes":changes,
                "instance_id":event["source"]["instance_id"],"execution_id":change["execution_id"],
                "output_id":change["output_id"],"confirmation_ref":change["confirmation_ref"],
                "decision_ref":change["decision_ref"],
            });
            seen.insert(event.to_string()).then_some(event)
        })
        .take(32)
        .collect::<Vec<_>>();
    let bootstrap = input["bootstrap"] == true;
    let resumed = bootstrap
        && (input["epoch"].as_u64().is_some_and(|epoch| epoch > 1)
            || !input["checkpoint"].is_null());
    let direct = input["user_messages"]
        .as_array()
        .is_some_and(|rows| !rows.is_empty());
    let review = input["signed_review_feedback"]
        .as_array()
        .is_some_and(|rows| !rows.is_empty());
    let deadline = input["deadline_reached"] == true;
    let recovery = !input["recovery_reminder"].is_null();
    let source = if direct {
        "human_input"
    } else if review
        || events.iter().any(|event| {
            matches!(
                event["kind"].as_str(),
                Some("human.confirmed" | "human.rejected")
            ) || (event["kind"] == "decision.changed"
                && event["decision_ref"].is_string()
                && matches!(event["status"].as_str(), Some("approved" | "rejected")))
        })
    {
        "human_event"
    } else if !events.is_empty() || deadline || recovery {
        "automatic"
    } else if bootstrap {
        "bootstrap"
    } else {
        "unknown"
    };
    json!({
        "source":source,"bootstrap":bootstrap,"resumed":resumed,"deadline_reached":deadline,
        "has_user_input":direct,"has_review_feedback":review,"has_recovery_reminder":recovery,
        "events":events,
    })
}

fn controller_actions(
    conn: &Connection,
    project: &str,
    turns: &Value,
) -> Result<BTreeMap<String, Vec<Value>>> {
    let mut statement = conn
        .prepare_cached(
            "SELECT ids.value,json_extract(r.data,'$.method'),json_extract(r.data,'$.status'),
                json_extract(r.data,'$.arguments.step'),count(*)
         FROM json_each(?2) ids CROSS JOIN governance_records r
         ON json_extract(r.data,'$.turn_id')=ids.value
         WHERE r.type='controller_tool_call' AND r.owner_project=?1
         GROUP BY 1,2,3,4 ORDER BY min(r.rowid)",
        )
        .map_err(storage)?;
    let rows = statement
        .query_map(params![project, turns.to_string()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                json!({
                    "method":r.get::<_, Option<String>>(1)?,
                    "status":r.get::<_, Option<String>>(2)?,
                    "step":r.get::<_, Option<String>>(3)?,
                    "count":r.get::<_, u64>(4)?,
                }),
            ))
        })
        .map_err(storage)?;
    let mut actions = BTreeMap::<String, Vec<Value>>::new();
    for row in rows {
        let (turn, action) = row.map_err(storage)?;
        actions.entry(turn).or_default().push(action);
    }
    Ok(actions)
}

fn contexts(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    project: &str,
    owner: &str,
    p: &Value,
) -> Result<Value> {
    if let Some(id) = optional(p, "context_id") {
        let sql = format!(
            "{SCOPE} SELECT c.id FROM contexts c WHERE c.id=?3 AND c.owner_id IN (SELECT id FROM owners)"
        );
        let id = conn
            .query_row(&sql, params![owner, project, id], |r| r.get::<_, String>(0))
            .optional()
            .map_err(storage)?
            .ok_or_else(|| err("not_found", "手工背景不属于当前工作范围"))?;
        let context =
            load_table_filtered_params::<Context>(conn, "contexts", "id=?1", &[&id])?.remove(0);
        return Ok(json!({"context":context,"source":"current_manual_context"}));
    }
    // The canonical step value is part of the legacy UNION identity. Keep it
    // for deduplication and tie ordering while seeking session links by ID.
    let cte = format!(
        "{SCOPE}, context_entries AS MATERIALIZED (
            SELECT instance_id,instance_name,owner_title,execution,historical,
                json_extract(execution,'$.id') AS execution_id,
                json_extract(display_execution,'$.session_id') AS session_id
            FROM entries WHERE (?3 IS NULL OR instance_id=?3) AND (?10 IS NULL OR ?10='step')
        ), step_sessions AS (
            SELECT instance_id,instance_name,owner_title,execution,historical,session_id
            FROM context_entries WHERE session_id IS NOT NULL
            UNION
            SELECT e.instance_id,e.instance_name,e.owner_title,e.execution,e.historical,b.definition_id
            FROM context_entries e CROSS JOIN governance_records b ON json_extract(b.data,'$.execution_id')=e.execution_id
            WHERE b.type='configured_session' AND b.owner_project=?2
        ), scoped_controllers AS MATERIALIZED (
            SELECT c.id,root.id AS instance_id,root.name AS instance_name,o.title AS owner_title,
                json_extract(c.data,'$.session_id') AS current_session
            FROM governance_records c
            JOIN governance_records root ON root.id=json_extract(c.data,'$.root_instance_id')
            JOIN owners o ON o.id=json_extract(root.data,'$.owner_id')
            WHERE c.type='workflow_controller' AND c.owner_project=?2
                AND root.id IN (SELECT id FROM selected)
                AND (?3 IS NULL OR root.id=?3) AND (?10 IS NULL OR ?10='controller')
        ), controller_sessions AS (
            SELECT c.id,c.instance_id,c.instance_name,c.owner_title,c.current_session AS session_id,0 AS historical
            FROM scoped_controllers c WHERE c.current_session IS NOT NULL
            UNION
            SELECT c.id,c.instance_id,c.instance_name,c.owner_title,link.definition_id,
                link.definition_id IS NOT c.current_session
            FROM scoped_controllers c
            JOIN governance_records link ON json_extract(link.data,'$.controller_id')=c.id
            WHERE link.type='controller_session' AND link.owner_project=?2
        ), scoped_sessions AS MATERIALIZED (
            SELECT e.instance_id,e.instance_name,e.owner_title,e.execution,e.historical,'step' AS kind,
                s.id AS session_id,s.owner_id,s.snapshot_id,s.agent,s.runtime_binding
            FROM step_sessions e JOIN sessions s ON s.id=e.session_id AND s.project_id=?2 AND s.scope IS NOT NULL
            UNION ALL
            SELECT c.instance_id,c.instance_name,c.owner_title,json_object('id',c.id),c.historical,
                'controller',s.id,s.owner_id,s.snapshot_id,s.agent,s.runtime_binding
            FROM controller_sessions c JOIN sessions s ON s.id=c.session_id AND s.project_id=?2 AND s.scope IS NOT NULL
        )"
    );
    if let Some(snapshot) = optional(p, "snapshot_id") {
        let session = identifier(p, "session_id")?;
        let allowed:bool=conn.query_row(&format!("{cte} SELECT EXISTS(SELECT 1 FROM scoped_sessions WHERE session_id=?4 AND snapshot_id=?5)"),params![owner,project,optional(p, "instance_id"),session,snapshot,rusqlite::types::Null,rusqlite::types::Null,rusqlite::types::Null,rusqlite::types::Null,rusqlite::types::Null],|r|r.get(0)).map_err(storage)?;
        require(allowed, "快照不属于当前 Agent 上下文")?;
        let value = resource_commits::read_on(conn, &[ResourceKey::new("snapshot", snapshot)])?
            .remove(0)
            .value
            .ok_or_else(|| err("not_found", "原会话快照缺失"))?;
        return Ok(json!({"snapshot":source_views::restore(&catalog.state,&value)?}));
    }
    let (offset, limit) = page(p)?;
    let kind = optional(p, "kind");
    require(
        kind.is_none_or(|value| matches!(value, "step" | "controller")),
        "未知的上下文类型",
    )?;
    let include_activity = kind == Some("controller") || optional(p, "turn_id").is_some();
    let sql = format!(
        "{cte} SELECT x.instance_id,x.instance_name,x.owner_title,json_object('id',json_extract(x.execution,'$.id'),'node_id',json_extract(x.execution,'$.node_id'),'plan_revision_id',json_extract(x.execution,'$.plan_revision_id'),'step',json_extract(x.execution,'$.step'),'turn_id',json_extract(x.execution,'$.turn_id'),'round',json_extract(x.execution,'$.round'),'step_session_id',json_extract(x.execution,'$.step_session_id'),'session_round',json_extract(x.execution,'$.session_round'),'previous_execution_id',json_extract(x.execution,'$.previous_execution_id'),'sequence',json_extract(x.execution,'$.sequence')),x.kind,x.session_id,x.owner_id,x.snapshot_id,x.agent,coalesce(json_extract(x.runtime_binding,'$.agent_configuration.instance_ref'),json_extract(x.runtime_binding,'$.agent_configuration.agent_instance_id')),t.id,t.status,t.started,EXISTS(SELECT 1 FROM governance_records q WHERE q.type IN ('configured_execution_task','archived_configured_execution_task') AND q.definition_id=t.id AND q.owner_project=?2),EXISTS(SELECT 1 FROM governance_records q WHERE q.type='archived_configured_execution_task' AND q.definition_id=t.id AND q.owner_project=?2),t.id=(SELECT n.id FROM turns n WHERE n.session_id=x.session_id ORDER BY n.rowid DESC LIMIT 1),x.historical,t.finished,CASE WHEN x.kind='controller' AND ?11 THEN t.input END FROM scoped_sessions x CROSS JOIN turns t ON t.session_id=x.session_id WHERE (?8 IS NULL OR t.id=?8) AND (?9 IS NULL OR json_extract(x.execution,'$.id')=?9) AND (?4 IS NULL OR coalesce(json_extract(x.runtime_binding,'$.agent_configuration.instance_ref'),json_extract(x.runtime_binding,'$.agent_configuration.agent_instance_id'),'session:'||x.session_id)=?4) AND (?5 IS NULL OR x.session_id=?5) ORDER BY t.started DESC,t.id LIMIT ?6 OFFSET ?7"
    );
    let sql_span = performance::Span::new("workflow.list_sql");
    let mut statement = conn.prepare_cached(&sql).map_err(storage)?;
    let mut rows=statement.query_map(params![owner,project,optional(p, "instance_id"),optional(p, "agent_instance_id"),optional(p, "session_id"),limit+1,offset,optional(p, "turn_id"),optional(p, "execution_id"),kind,include_activity],|r|{
        let _decode = performance::Span::new("workflow.row_decode");
        let e:Value=serde_json::from_str(&r.get::<_,String>(3)?).map_err(|e|rusqlite::Error::FromSqlConversionFailure(3,rusqlite::types::Type::Text,Box::new(e)))?;
        let kind:String=r.get(4)?;let turn:String=r.get(10)?;let latest:bool=r.get(15)?;
        Ok((r.get::<_,String>(8)?,r.get::<_,Option<String>>(9)?,json!({"kind":kind,"instance_id":r.get::<_,String>(0)?,"instance_name":r.get::<_,String>(1)?,"owner_title":r.get::<_,String>(2)?,"execution_id":e["id"],"step":e["step"],"node_id":e["node_id"],"plan_revision_id":e["plan_revision_id"],"step_session_id":e["step_session_id"],"session_round":e["session_round"],"previous_execution_id":e["previous_execution_id"],"sequence":e["sequence"],"round":e["round"].as_u64().unwrap_or(0),"session_id":r.get::<_,String>(5)?,"owner_id":r.get::<_,String>(6)?,"snapshot_id":r.get::<_,Option<String>>(7)?,"turn_id":turn,"status":r.get::<_,String>(11)?,"started":r.get::<_,Option<u64>>(12)?,"task_available":r.get::<_,bool>(13)?,"archived":r.get::<_,bool>(14)?,"historical":if kind=="controller"{r.get::<_,bool>(16)? || !latest}else{r.get::<_,bool>(16)? || e["turn_id"]!=turn},"finished":r.get::<_,Option<u64>>(17)?}),r.get::<_,Option<String>>(18)?))
    }).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;
    drop(sql_span);
    let more = rows.len() > limit;
    rows.truncate(limit);
    let controller_turns = rows
        .iter()
        .filter(|(_, _, entry, _)| include_activity && entry["kind"] == "controller")
        .map(|(_, _, entry, _)| entry["turn_id"].clone())
        .collect::<Vec<_>>();
    let mut actions = if controller_turns.is_empty() {
        BTreeMap::new()
    } else {
        controller_actions(conn, project, &json!(controller_turns))?
    };
    let mut groups = BTreeMap::<String, Value>::new();
    let mut plans = BTreeMap::new();
    for (reference, instance, mut entry, controller_input) in rows {
        let agent = catalog.state.configuration(&reference)?;
        let actor = json!({"agent_revision_id":reference,"agent_instance_id":instance,"name":agent.name,"role_ref":agent.refs.get("role_ref"),"session_id":entry["session_id"]});
        let key = instance
            .unwrap_or_else(|| format!("session:{}", entry["session_id"].as_str().unwrap_or("")));
        if entry["kind"] == "step" {
            let step = step_source(
                conn,
                catalog,
                project,
                entry["instance_id"].as_str().unwrap(),
                &entry,
                &mut plans,
            )?;
            entry["step_name"] = step["name"].clone();
        } else {
            entry["step_name"] = json!("编排控制");
            if include_activity {
                entry["trigger"] = controller_input
                    .as_deref()
                    .map(controller_trigger)
                    .unwrap_or(Value::Null);
                entry["actions"] = json!(
                    actions
                        .remove(entry["turn_id"].as_str().unwrap())
                        .unwrap_or_default()
                );
            }
        }
        entry["actor"] = actor.clone();
        let group = groups
            .entry(key.clone())
            .or_insert_with(|| json!({"id":key,"actor":actor,"entries":[]}));
        group["entries"].as_array_mut().unwrap().push(entry);
    }
    Ok(
        json!({"agents":groups.into_values().collect::<Vec<_>>(),"offset":offset,"limit":limit,"more":more,"next_offset":more.then_some(offset+limit as u64)}),
    )
}

#[cfg(test)]
mod input_material_tests {
    use super::*;

    #[test]
    fn input_links_use_the_producing_work_scope() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE governance_records(id TEXT PRIMARY KEY,definition_id TEXT,type TEXT,owner_project TEXT,data TEXT);
             CREATE TABLE source_definitions(reference TEXT,type TEXT,name TEXT);",
        )
        .unwrap();
        let insert = |id: &str, definition_id: &str, kind: &str, data: Value| {
            conn.execute(
                "INSERT INTO governance_records VALUES(?1,?2,?3,'project',?4)",
                params![id, definition_id, kind, data.to_string()],
            )
            .unwrap();
        };
        insert(
            "task-instance",
            "task",
            "workflow_instance",
            json!({"owner_id":"task","input_origins":{"design":{"owner_id":"feature","output_id":"design-doc"}}}),
        );
        insert("design-doc", "design-step", "workflow_output", json!({}));
        insert("test-design", "tests-step", "workflow_output", json!({}));
        insert(
            "manifest",
            "implementation",
            "workflow_input_manifest",
            json!({"targets":[
                {"input":"design","origin_ref":"design-doc","binding":{"source":{"step":"$input","port":"design"}}},
                {"input":"recipe","origin_ref":"test-design","binding":{"source":{"step":"tests","port":"result"}}}
            ]}),
        );

        let sources = input_materials(
            &conn,
            "project",
            "task-instance",
            "implementation",
            "manifest",
        )
        .unwrap();
        assert_eq!(
            json!(sources),
            json!([
                {"port":"design","id":"design-doc","name":null,"owner_id":"feature"},
                {"port":"recipe","id":"test-design","name":null,"owner_id":"task"}
            ])
        );
    }
}
