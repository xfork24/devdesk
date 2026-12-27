//! SQL selects the page before any source restoration or call-body decoding.
use crate::{connection_pool::ConnectionPool, *};
use rusqlite::{OptionalExtension, params_from_iter};

#[path = "operations.rs"]
pub(crate) mod operations;

pub(super) fn ensure_history_index(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_history_calls_time ON governance_records(created_at DESC,id DESC)
         WHERE type IN ('tool_call','platform_call','agent_context_call');",
    ).map_err(storage)
}

fn page(p: &Value) -> Result<(u64, u64)> {
    let offset = p["offset"].as_u64().unwrap_or(0);
    Ok((offset, p["limit"].as_u64().unwrap_or(50).clamp(1, 100)))
}

fn call_filter(p: &Value, project: Option<&str>, engineering: bool) -> (String, Vec<SqlValue>) {
    let mut predicate = "r.type IN ('tool_call','platform_call','agent_context_call')".to_owned();
    let mut values = vec![];
    let mut equals = |expression: &str, value: &str| {
        predicate.push_str(&format!(" AND {expression}=?{}", values.len() + 1));
        values.push(SqlValue::Text(value.into()));
    };
    if let Some(project) = project {
        equals("coalesce(r.owner_project,?1)", project);
    }
    if let Some(id) = p["id"].as_str().or_else(|| p["target"].as_str()) {
        equals("r.id", id);
    }
    for key in [
        "session_id",
        "turn_id",
        "feature_id",
        "task_id",
        "agent_instance_id",
    ] {
        if let Some(value) = p[key].as_str() {
            let expression = if !engineering {
                format!("json_extract(r.data,'$.invocation.{key}')")
            } else {
                match key {
                "session_id" | "turn_id" => format!("coalesce(json_extract(r.data,'$.invocation.{key}'),json_extract(r.data,'$.request.caller.{key}'))"),
                "task_id" | "feature_id" => format!("json_extract(r.data,'$.invocation.{key}')"),
                _ => "coalesce(json_extract(r.data,'$.invocation.agent_instance_id'),(SELECT json_extract(runtime_binding,'$.agent_configuration.agent_instance_id') FROM sessions WHERE id=json_extract(r.data,'$.request.caller.session_id')))".into(),
            }
            };
            equals(&expression, value);
        }
    }
    if let Some(value) = p["tool_ref"].as_str() {
        equals(
            "coalesce(json_extract(r.data,'$.invocation.tool.revision_id'),json_extract(r.data,'$.invocation.tool.tool_ref'),json_extract(r.data,'$.request.caller.tool_ref'),json_extract(r.data,'$.request.definition.ref'))",
            value,
        );
    }
    if let Some(value) = p["integration_ref"].as_str() {
        equals(
            "coalesce(json_extract(r.data,'$.invocation.tool.definition.integration_ref'),json_extract(r.data,'$.request.definition.integration_ref'),(SELECT coalesce(json_extract(refs,'$.integration_ref'),json_extract(data,'$.integration_ref')) FROM source_definitions WHERE reference=json_extract(r.data,'$.request.definition.ref')))",
            value,
        );
    }
    if p["include_history"] != true {
        predicate.push_str(" AND (r.type='tool_call' OR NOT EXISTS(SELECT 1 FROM governance_records n WHERE n.type=r.type AND n.definition_id=r.definition_id AND (n.version>r.version OR (n.version=r.version AND n.rowid>r.rowid))))");
    }
    (predicate, values)
}

fn call_summary(conn: &Connection, id: &str) -> Result<Value> {
    conn.query_row("SELECT json_object('id',id,'type',type,'name',substr(name,1,128),'revision',revision,'created_at',created_at,'metadata_only',json('true'),'data',json_object('status',json_extract(data,'$.status'),'remote_effect',json_extract(data,'$.remote_effect'),'invocation',json_object('session_id',coalesce(json_extract(data,'$.invocation.session_id'),json_extract(data,'$.request.caller.session_id')),'agent_instance_id',json_extract(data,'$.invocation.agent_instance_id')))) FROM governance_records WHERE id=?1",[id],|r|r.get::<_,String>(0)).map_err(storage).and_then(|s|serde_json::from_str(&s).map_err(storage))
}

fn call(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    id: &str,
    engineering: bool,
) -> Result<Value> {
    let raw = resource_commits::read_on(conn, &[concurrency::ResourceKey::new("governance", id)])?
        .remove(0);
    let mut record = ConfigurationRecord::from_storage(
        raw.value.ok_or_else(|| err("not_found", "调用不存在"))?,
    )?;
    record.data = source_views::restore(&catalog.state, &record.data)?;
    if record.r#type == "agent_context_call"
        && devdesk_core::is_agent_message_tool(&record.data["invocation"]["tool"]["definition"])
    {
        return call_summary(conn, id);
    }
    if record.r#type == "platform_call" {
        let request = &record.data["request"];
        let caller = &request["caller"];
        let instance = if engineering {
            conn.query_row("SELECT json_extract(runtime_binding,'$.agent_configuration.agent_instance_id') FROM sessions WHERE id=?1",[caller["session_id"].as_str().unwrap_or("")],|r|r.get::<_,Option<String>>(0)).optional().map_err(storage)?.flatten()
        } else {
            None
        };
        let reference = caller["tool_ref"].as_str().map(str::to_owned).or_else(|| {
            catalog
                .state
                .governance
                .iter()
                .find(|r| r.r#type == "tool" && r.data == request["definition"])
                .map(|r| r.id.clone())
        });
        let invocation = json!({"id":record.id,"project_id":request["project_id"],"owner_id":request["owner_id"],"agent_instance_id":instance,"session_id":caller["session_id"],"turn_id":caller["turn_id"],"operation_id":caller["operation_id"].as_str().unwrap_or(&record.id),"tool":{"revision_id":reference,"definition":request["definition"]},"arguments":request["arguments"],"input_hash":configuration_hash(&request["arguments"])});
        let reply = load_table_filtered_params::<ConfigurationRecord>(conn,"governance_records","id IN (SELECT id FROM governance_records WHERE type='platform_tool_reply' AND definition_id=?1 ORDER BY rowid DESC LIMIT 1)",&[&id])?.pop();
        let receipt=reply.map(|r|source_views::restore(&catalog.state,&r.data).map(|v|v["receipt"].clone())).transpose()?.unwrap_or_else(||json!({"success":record.data["status"]=="succeeded","structured_content":record.data["receipt"],"error":record.data["error"]}));
        record.data["platform_receipt"] = record.data["receipt"].clone();
        record.data["receipt"] = receipt;
        record.data["invocation"] = invocation;
    }
    if record.r#type == "tool_call" {
        let pointers: Vec<String> = serde_json::from_value(
            record.data["invocation"]["tool"]["definition"]["sensitive_parameters"].clone(),
        )
        .unwrap_or_default();
        for pointer in pointers {
            if let Some(value) = record.data["invocation"]["arguments"].pointer_mut(&pointer) {
                *value = json!("[redacted]");
            }
        }
    }
    Ok(json!(record))
}

fn project_workflow_summary(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    p: &Value,
) -> Result<Value> {
    let Some(scope) = p
        .get("scope")
        .map_or(Some(None), |value| value.as_str().map(Some))
    else {
        return Ok(json!({"records":[],"total":0}));
    };
    if p["view"] == "usage" {
        let project = p["project_id"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "请选择项目"))?;
        // Same owner and root boundary as the execution list. Aggregate inside
        // one snapshot and avoid loading any delivery or conversation bodies.
        let mut query = conn
            .prepare_cached(
                "SELECT data->>'$.workflow_ref',count(DISTINCT id),max(created_at)
          FROM governance_records WHERE type='workflow_instance' AND owner_project=?1
          AND data->>'$.root_instance_id'=id AND data->>'$.parent_execution_id' IS NULL
          GROUP BY data->>'$.workflow_ref'",
            )
            .map_err(storage)?;
        let mut usage = json!({});
        let mut missing = 0;
        let mut page = query.query([project]).map_err(storage)?;
        while let Some(row) = page.next().map_err(storage)? {
            let count = row.get::<_, u64>(1).map_err(storage)?;
            if let Some(key) = row.get::<_, Option<String>>(0).map_err(storage)? {
                usage[key] = json!({"count":count,"latest":row.get::<_,u64>(2).map_err(storage)?});
            } else {
                missing += count;
            }
        }
        return Ok(json!({"usage":usage,"missing":missing}));
    }
    let project_scope = p["project_id"].as_str().map(Scope::project).map(|s| s.0);
    let offset = p["offset"].as_u64().unwrap_or(0).min(i64::MAX as u64);
    let limit = p["limit"].as_u64().unwrap_or(50).clamp(1, 100);
    let predicate = format!(
        "
        i.type='workflow_instance' AND json_extract(i.data,'$.parent_execution_id') IS NULL
        AND (?1 IS NULL OR json_extract(i.scope,'$') IN ('global',?1))
        AND (?2 IS NULL OR json_extract(i.scope,'$')=?2)
        AND (?3 OR NOT EXISTS(SELECT 1 FROM governance_records n
            WHERE n.type=i.type AND n.definition_id=i.definition_id AND n.version>i.version))
        AND (?4 OR NOT EXISTS(SELECT 1 FROM governance_records t
            WHERE t.type IN ('agent_instance_retirement','role_retirement')
            AND t.definition_id=i.definition_id)) AND (?5 IS NULL OR {}=?5)",
        operations::EVALUATION
    );
    let filters: [&dyn rusqlite::ToSql; 5] = [
        &project_scope,
        &scope,
        &(p["include_history"] == true),
        &(p["include_deleted"] == true),
        &operations::work_filter(p)?,
    ];
    let total = conn
        .query_row(
            &format!("SELECT count(*) FROM governance_records i WHERE {predicate}"),
            filters,
            |row| row.get::<_, u64>(0),
        )
        .map_err(storage)?;
    let selected = format!(
        "id IN (SELECT i.id FROM governance_records i WHERE {predicate}
         ORDER BY i.rowid DESC LIMIT ?6 OFFSET ?7)"
    );
    let mut records = load_table_filtered_params::<Value>(
        conn,
        "governance_records",
        &selected,
        &[
            filters[0], filters[1], filters[2], filters[3], filters[4], &limit, &offset,
        ],
    )?
    .into_iter()
    .map(ConfigurationRecord::from_storage)
    .collect::<Result<Vec<_>>>()?;
    let mut memo = Default::default();
    // The execution list shows one row per root: status, owner and timestamps. The frozen plan
    // and the step table are hundreds of kilobytes each and are served by
    // query.workflow_instance, so never restore them for the list.
    let listing = p["view"] == "execution";
    for record in &mut records {
        if listing && let Some(data) = record.data.as_object_mut() {
            data.remove("plan");
            data.remove("steps");
        }
        record.data = source_views::restore_with(&catalog.state, &record.data, &mut memo)?;
        record.content_hash = content_digest(&record.refs, &record.data);
    }
    records.reverse();
    if p["view"] == "execution"
        && let Some(project) = p["project_id"].as_str()
    {
        let info = operations::execution_info(conn, project, &records)?;
        return Ok(json!({"records":records,"total":total,"execution_info":info}));
    }
    Ok(json!({"records":records,"total":total}))
}

pub(super) fn read(
    pool: &ConnectionPool,
    cache: &configuration_cache::CatalogCache,
    project: Option<&str>,
    method: &str,
    p: &Value,
) -> Result<Value> {
    let _span = performance::Span::new("read_model.operational_page");
    if method == "query.runtimes" {
        let catalog = cache.read(|| pool.read(), project.is_some())?;
        return Ok(
            json!({"harnesses":catalog.state.harnesses,"sandboxes":catalog.state.sandboxes}),
        );
    }
    if method == "query.workflow_improvement" {
        let project = project
            .filter(|id| p["project_id"] == *id)
            .ok_or_else(|| err("project_required", "改进执行需要当前项目"))?;
        let conn = pool.read()?;
        let tx = crate::connection_pool::read_transaction(&conn).map_err(storage)?;
        let result = operations::improvement::read(&tx, project, p)?;
        tx.commit().map_err(storage)?;
        return Ok(result);
    }
    if method == "query.project_workflow_summary" {
        let conn = pool.read()?;
        let tx = crate::connection_pool::read_transaction(&conn).map_err(storage)?;
        let catalog = &*cache.read_in_snapshot(&tx, project.is_some())?;
        let result = if p["view"] == "operations" {
            operations::page(&tx, catalog, project, p)?
        } else {
            if p["view"] == "usage"
                && !project.is_some_and(|id| p["project_id"] == id && p["scope"].is_null())
            {
                return Err(err("project_required", "使用次数需要当前项目"));
            }
            project_workflow_summary(&tx, catalog, p)?
        };
        tx.commit().map_err(storage)?;
        return Ok(result);
    }
    let (offset, limit) = page(p)?;
    // Owner commands never change tool/platform calls, their replies or sessions.
    let conn = if method == "query.tool_calls" {
        pool.raw_read()?
    } else {
        pool.history_read()?
    };
    let tx = crate::connection_pool::read_transaction(&conn).map_err(storage)?;
    let result = {
        let combined = method == "query.history" && p["include_tool_calls"] == true;
        let events = method == "query.history";
        let calls = !events || combined;
        let engineering: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sessions')",
                [],
                |r| r.get(0),
            )
            .map_err(storage)?;
        let (filter, mut values) = if calls {
            call_filter(p, project, engineering)
        } else {
            (String::new(), vec![])
        };
        let mut pieces = vec![];
        if calls {
            pieces.push((
                "'tool_call' AS kind,r.created_at AS time,1 AS rank,0 AS event_order,r.id AS call_order,r.rowid AS position",
                format!("FROM governance_records r WHERE {filter}"),
                if events { "r.created_at DESC,r.id DESC" } else { "r.rowid DESC" },
            ));
        }
        if events {
            let predicate = if let Some(target) = p["target"].as_str() {
                values.push(SqlValue::Text(target.into()));
                format!("WHERE target=?{}", values.len())
            } else {
                String::new()
            };
            let predicate = if let Some(identity) = p.get("event_id") {
                let identity = identity
                    .as_u64()
                    .filter(|n| *n > 0 && *n <= i64::MAX as u64)
                    .ok_or_else(|| err("invalid_params", "无效事件标识"))?;
                values.push(SqlValue::Integer(identity as i64));
                format!(
                    "{predicate} {} id=?{}",
                    if predicate.is_empty() { "WHERE" } else { "AND" },
                    values.len()
                )
            } else {
                predicate
            };
            pieces.push((
                "'event' AS kind,time,0 AS rank,id AS event_order,'' AS call_order,id AS position",
                format!("FROM events {predicate}"),
                "time DESC,id DESC",
            ));
        }
        let count = pieces
            .iter()
            .map(|(_, from, _)| format!("(SELECT count(*) {from})"))
            .collect::<Vec<_>>()
            .join(" + ");
        let total: u64 = tx
            .query_row(
                &format!("SELECT {count}"),
                params_from_iter(values.iter()),
                |r| r.get(0),
            )
            .map_err(storage)?;
        values.push(SqlValue::Integer((offset + limit) as i64));
        let window = values.len();
        let selection = pieces
            .iter()
            .map(|(select, from, order)| {
                format!("SELECT * FROM (SELECT {select} {from} ORDER BY {order} LIMIT ?{window})")
            })
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        values.push(SqlValue::Integer(limit as i64));
        values.push(SqlValue::Integer(offset as i64));
        let order = if events {
            "time DESC,rank,event_order DESC,call_order DESC"
        } else {
            "position DESC"
        };
        // The archive side of the UNION view has no column affinity. Reuse
        // the typed ordering keys so an integer event ID stays an integer.
        let mut q=tx.prepare_cached(&format!("SELECT kind,event_order,call_order,time FROM ({selection}) ORDER BY {order} LIMIT ?{} OFFSET ?{}",values.len()-1,values.len())).map_err(storage)?;
        let selected = q
            .query_map(params_from_iter(values.iter()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, u64>(3)?,
                ))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        let mut rows = vec![];
        let mut catalog = None;
        for (kind, event_id, call_id, time) in selected {
            if kind == "event" {
                let mut event = tx
                    .query_row(
                        if p["view"] == "summary" {"SELECT id,target,kind,CASE WHEN kind='resource.changed' THEN detail ELSE substr(detail,1,513) END,time FROM events WHERE id=?1"} else {"SELECT id,target,kind,detail,time FROM events WHERE id=?1"},
                        [event_id],
                        |r| {
                            Ok(Event {
                                id: r.get(0)?,
                                target: r.get(1)?,
                                kind: r.get(2)?,
                                detail: r.get(3)?,
                                time: r.get(4)?,
                            })
                        },
                    )
                    .map_err(storage)?;
                event = store_changes::event_detail(&tx, event)?;
                // Fetch one extra character to distinguish a complete short
                // event from a truncated excerpt without loading its full body.
                let truncated = p["view"] == "summary" && event.detail.chars().count() > 512;
                if truncated {
                    event.detail = event.detail.chars().take(512).collect();
                }
                let mut event = json!(event);
                if p["view"] == "summary" {
                    event["metadata_only"] = json!(truncated);
                }
                rows.push(if combined {
                    json!({"type":"event","time":time,"event":event})
                } else {
                    event
                });
            } else {
                let value = if p["view"] == "summary" {
                    call_summary(&tx, &call_id)?
                } else {
                    // Only selected call bodies need source restoration and redaction.
                    let view = match &catalog {
                        Some(view) => view,
                        None => catalog.insert(cache.read_in_snapshot(&tx, project.is_some())?),
                    };
                    call(&tx, view, &call_id, engineering)?
                };
                rows.push(if combined {
                    json!({"type":"tool_call","time":time,"call":value})
                } else {
                    value
                });
            }
        }
        if events && !combined {
            json!({"events":rows,"total":total})
        } else {
            json!({"records":rows,"total":total})
        }
    };
    tx.commit().map_err(storage)?;
    Ok(result)
}
