//! Read only immutable counts, rates and attribution. Do not expose conversation
//! text, credentials or the full runtime binding in the accounting projection.
use super::*;

pub(super) fn page(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    method: &str,
    p: &Value,
    limit: u64,
    offset: u64,
) -> Result<Value> {
    let project = p["project_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err("invalid_params", "核算需要项目"))?;
    require(
        p["scope"] != "global" && p["owner_id"].as_str().is_none_or(|id| id == project),
        "核算需要项目范围",
    )?;
    let sid = if method == "query.session" {
        let id = p["id"]
            .as_str()
            .or_else(|| p["session_id"].as_str())
            .ok_or_else(|| err("invalid_params", "缺少会话 ID"))?;
        require(conn.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE project_id=?1 AND scope='project' AND id=?2)",params![project,id],|r|r.get(0)).map_err(storage)?,"会话不属于此项目")?;
        Some(id)
    } else {
        None
    };
    for field in [
        "role_ref",
        "root_instance_id",
        "step_execution_id",
        "improvement_request_id",
        "agent",
        "agent_instance_id",
    ] {
        require(
            p[field].is_null() || p[field].as_str().is_some_and(|s| !s.is_empty()),
            "核算范围无效",
        )?;
    }
    // Restrict request associations to Host-written fields. One Turn remains
    // one row even when an improvement retains multiple references to a run.
    let mut query=conn.prepare_cached(r#"
        WITH runs AS (
            SELECT t.id,t.status,t.started,t.finished,t.session_id,t.external_turn,
                s.agent,s.external_session,
                json_extract(a.refs,'$.role_ref') AS role,
                coalesce(json_extract(s.runtime_binding,'$.agent_configuration.instance_ref'),
                         json_extract(s.runtime_binding,'$.agent_configuration.agent_instance_id')) AS agent_instance,
                json_extract(s.runtime_binding,'$.agent_configuration.model_revision_id') AS model_ref,
                json_extract(s.runtime_binding,'$.model') AS model,
                json_extract(s.runtime_binding,'$.agent_configuration.model_provider') AS provider,
                json_extract(src.data,'$.instance_id') AS instance,
                json_extract(src.data,'$.execution_id') AS execution,
                json_extract(src.data,'$.plan_revision_id') AS plan,
                json_extract(src.data,'$.step') AS step,
                coalesce(json_extract(w.data,'$.root_instance_id'),json_extract(src.data,'$.instance_id')) AS root
            FROM turns t JOIN sessions s ON s.id=t.session_id AND s.project_id=t.project_id
            LEFT JOIN source_definitions a ON a.reference=s.agent
            LEFT JOIN governance_records src ON src.id='formal-session-source:'||s.id AND src.immutable=1
            LEFT JOIN governance_records w ON w.id=coalesce(json_extract(src.data,'$.instance_id'),json_extract(src.data,'$.controller_id'))
            WHERE s.scope='project' AND t.project_id=?1 AND (?2 IS NULL OR s.id=?2)
              AND (?3 IS NULL OR s.agent=?3)
        ), attributed AS (
            SELECT *,coalesce(
                (SELECT id FROM governance_records WHERE id='workflow_improvement_request:'||runs.id AND type='workflow_improvement_request'),
                (SELECT req.id FROM governance_records req WHERE req.type='workflow_improvement_request' AND req.owner_project=?1
                 AND runs.root IS NOT NULL AND EXISTS(
                    SELECT 1 FROM json_tree(req.data) r WHERE r.value=runs.root AND
                    ((r.path='$' AND r.key IN ('proposal_execution_id','delivery_execution_id','verification_execution_id',
                     'baseline_execution_id','use_execution_id','feedback_execution_id'))
                     OR (r.key='proposal_execution_id' AND r.path GLOB '$.rounds*')
                     OR (r.key='run_id' AND r.path LIKE '%verification%')))
                 ORDER BY req.id LIMIT 1)
            ) AS improvement FROM runs
        )
        SELECT json_object('turn_id',id,'session_id',session_id,'status',status,'started',started,'finished',finished,
            'external_turn',external_turn,'external_session',external_session,'agent',agent,'agent_instance_id',agent_instance,
            'role_ref',role,'instance_id',instance,'root_instance_id',root,'step_execution_id',execution,'step',step,
            'plan_revision_id',plan,'improvement_request_id',improvement,'model_revision_id',model_ref,'model',model,'provider',provider)
        FROM attributed WHERE (?4 IS NULL OR role=?4) AND (?5 IS NULL OR root=?5)
          AND (?6 IS NULL OR execution=?6) AND (?7 IS NULL OR improvement=?7) AND (?8 IS NULL OR agent_instance=?8)
        ORDER BY id LIMIT ?9 OFFSET ?10
    "#).map_err(storage)?;
    let mut rows = query
        .query_map(
            params![
                project,
                sid,
                p["agent"].as_str(),
                p["role_ref"].as_str(),
                p["root_instance_id"].as_str(),
                p["step_execution_id"].as_str(),
                p["improvement_request_id"].as_str(),
                p["agent_instance_id"].as_str(),
                limit + 1,
                offset
            ],
            |r| r.get::<_, String>(0),
        )
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    let more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    let mut totals = Totals::default();
    let mut turns = vec![];
    for raw in rows {
        let mut row: Value = serde_json::from_str(&raw).map_err(storage)?;
        let agent = catalog
            .state
            .resolve_agent(row["agent"].as_str().unwrap_or(""))
            .ok();
        let reference = row["model_revision_id"]
            .as_str()
            .or_else(|| agent.as_ref().map(|a| a.model_ref.as_str()));
        let definition = reference
            .and_then(|id| catalog.record(id))
            .and_then(|record| record.decode::<ModelDefinition>().ok());
        let revision = json!(reference);
        row["model_revision_id"] = revision;
        if let Some(m) = &definition {
            if row["model"].is_null() {
                row["model"] = json!(m.model);
            }
            if row["provider"].is_null() {
                row["provider"] = json!(m.provider);
            }
        }
        let pricing = definition
            .as_ref()
            .filter(|m| row["model"] == m.model)
            .and_then(|m| m.pricing.as_ref());
        row["pricing"] = json!(pricing);
        project_turn(conn, &mut row, pricing, &mut totals)?;
        turns.push(row);
    }
    let complete = !turns.is_empty() && !more && offset == 0 && totals.unknown_cost_turns == 0;
    Ok(
        json!({"project_id":project,"turns":turns,"next_offset":more.then_some(offset+limit),
        "page_totals":totals,"complete":complete,"cost_micros_by_currency":complete.then_some(&totals.known_micros_by_currency),
        "actual_bill":null}),
    )
}

#[derive(Default, serde::Serialize)]
struct Totals {
    observed_calls: usize,
    known_tokens: u64,
    input_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: u64,
    output_tokens: u64,
    unknown_usage_turns: usize,
    unknown_cost_turns: usize,
    known_micros_by_currency: BTreeMap<String, u64>,
}

fn project_turn(
    conn: &Connection,
    row: &mut Value,
    pricing: Option<&ModelPricing>,
    totals: &mut Totals,
) -> Result<()> {
    let turn = row["turn_id"].as_str().unwrap();
    let session = row["session_id"].as_str().unwrap();
    let timing = timing(conn, turn, session)?;
    let mut stmt=conn.prepare_cached("SELECT id,time,provider_item,content,sequence FROM conversation_events WHERE session_id=?1 AND turn_id=?2 AND kind='usage' ORDER BY sequence LIMIT 1025").map_err(storage)?;
    let mut samples = stmt
        .query_map(params![session, turn], |e| {
            Ok((
                e.get::<_, String>(0)?,
                e.get::<_, u64>(1)?,
                e.get::<_, Option<String>>(2)?,
                e.get::<_, String>(3)?,
                e.get::<_, u64>(4)?,
            ))
        })
        .map_err(storage)?
        .map(|entry| {
            let (id, time, key, raw, sequence) = entry.map_err(storage)?;
            Ok((
                id,
                time,
                key,
                serde_json::from_str::<ModelUsage>(&raw).ok(),
                sequence,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    require(samples.len() <= 1024, "单轮调用过多，无法完整核算")?;
    let mut previous = None;
    if let Some(first) = samples.first() {
        let raw=conn.query_row("SELECT content FROM conversation_events WHERE session_id=?1 AND kind='usage' AND sequence<?2 ORDER BY sequence DESC LIMIT 1",params![session,first.4],|e|e.get::<_,String>(0)).optional().map_err(storage)?;
        previous = raw.and_then(|raw| serde_json::from_str::<ModelUsage>(&raw).ok()?.total);
    }
    samples.sort_by_key(|s| {
        s.3.as_ref()
            .and_then(|v| v.total.as_ref())
            .map(|t| t.total_tokens)
    });
    let mut calls = vec![];
    let mut missing = if samples.is_empty() {
        Some("usage_unreported")
    } else if row["status"] != "completed" {
        Some("unconfirmed_terminal_usage")
    } else {
        None
    };
    let mut unpriced = pricing.is_none();
    for (event, time, key, sample, _) in samples {
        let mut cost = None;
        let valid = sample.as_ref().is_some_and(|s| {
            s.last.valid()
                && s.last.total_tokens > 0
                && s.total
                    .as_ref()
                    .is_none_or(|t| t.continues(previous.as_ref(), &s.last))
        });
        if let Some(usage) = &sample {
            previous = usage.total.clone();
            if valid {
                totals.observed_calls += 1;
                checked_add(&mut totals.known_tokens, usage.last.total_tokens)?;
                checked_add(&mut totals.input_tokens, usage.last.input_tokens)?;
                checked_add(
                    &mut totals.cached_input_tokens,
                    usage.last.cached_input_tokens,
                )?;
                checked_add(
                    &mut totals.cache_write_input_tokens,
                    usage.last.cache_write_input_tokens,
                )?;
                checked_add(&mut totals.output_tokens, usage.last.output_tokens)?;
                if let Some(rate) = pricing {
                    cost = rate.cost_micros(&usage.last);
                    if let Some(amount) = cost {
                        checked_add(
                            totals
                                .known_micros_by_currency
                                .entry(rate.currency.clone())
                                .or_default(),
                            amount,
                        )?;
                    }
                }
            }
        }
        if !valid {
            missing = Some("invalid_or_incomplete_usage");
        }
        unpriced |= cost.is_none();
        let source = if key.as_deref().is_some_and(|v| v.starts_with("pi:usage:")) {
            "pi.message_end"
        } else {
            "thread/tokenUsage/updated"
        };
        calls.push(
            json!({"event_id":event,"observed_at":time,"call_id":key,"usage":sample,
            "source":source,"cost_micros":cost,"valid":valid}),
        );
    }
    totals.unknown_usage_turns += usize::from(missing.is_some());
    totals.unknown_cost_turns += usize::from(missing.is_some() || unpriced);
    row["unknown_reason"] = json!(missing.or_else(|| unpriced.then_some(if pricing.is_none() {
        "price_unavailable"
    } else {
        "unpriced_counter"
    })));
    row["timing"] = timing;
    row["calls"] = json!(calls);
    Ok(())
}

fn checked_add(value: &mut u64, n: u64) -> Result<()> {
    *value = value
        .checked_add(n)
        .ok_or_else(|| err("usage_overflow", "用量或费用合计超限"))?;
    Ok(())
}

// Same Host clock and non-overlapping interval partition as workflow_costs.py.
// The residual covers transport and polling too. Pure inference is unobservable.
fn timing(conn: &Connection, turn: &str, session: &str) -> Result<Value> {
    let raw:String=conn.query_row(r#"
      WITH obs AS (
        SELECT g.created_at AS at, o.value AS item, json_extract(o.value,'$.type') AS kind
        FROM governance_records g,json_each(g.data,'$.value.observations') o
        WHERE g.type='provider_poll_observation' AND g.definition_id=?1 AND g.immutable=1
          AND json_extract(g.data,'$.basis.session_id')=?2 AND json_extract(o.value,'$.turn')=?1
      ), native AS (
        SELECT min(at) FILTER(WHERE kind='admitted') AS a,max(at) FILTER(WHERE kind='terminal') AS b FROM obs
      ), tools AS (
        SELECT at,replace(replace(json_extract(item,'$.item'),':tool_execution_start',''),':tool_execution_end','') AS id,
          (json_extract(item,'$.key') LIKE '%:started' OR json_extract(item,'$.key') LIKE '%:tool_execution_start') AS started
        FROM obs WHERE kind='message' AND json_extract(item,'$.kind')='tool'
      ), spans AS (
        SELECT 'tool' AS kind,min(at) FILTER(WHERE started) AS x,max(at) FILTER(WHERE NOT started) AS y FROM tools GROUP BY id
        UNION ALL SELECT 'wait',created_at,answered_at FROM interactions WHERE session_id=?2 AND turn_id=?1
      ), points AS (
        SELECT a AS t FROM native UNION SELECT b FROM native UNION SELECT x FROM spans UNION SELECT y FROM spans
      ), slices AS (
        SELECT t,lead(t) OVER(ORDER BY t)-t AS duration FROM points
      ), categories AS (
        SELECT duration, CASE
          WHEN EXISTS(SELECT 1 FROM spans WHERE kind='wait' AND x<=t AND y>t) THEN 'wait'
          WHEN EXISTS(SELECT 1 FROM spans WHERE kind='tool' AND x<=t AND y>t) THEN 'tool'
          ELSE 'residual' END AS category
        FROM slices,native WHERE a<=t AND t<b
      )
      SELECT CASE WHEN a IS NULL OR b IS NULL OR b<a OR EXISTS(
        SELECT 1 FROM spans WHERE x IS NULL OR y IS NULL OR y<x OR x<a OR y>b)
        THEN 'null' ELSE json_object('provider_observed_ms',b-a,'model_inference_ms',NULL,
        'tool_ms',(SELECT coalesce(sum(duration),0) FROM categories WHERE category='tool'),
        'wait_ms',(SELECT coalesce(sum(duration),0) FROM categories WHERE category='wait'),
        'provider_excluding_tools_and_wait_ms',(SELECT coalesce(sum(duration),0) FROM categories WHERE category='residual')) END
      FROM native
    "#,params![turn,session],|r|r.get(0)).map_err(storage)?;
    serde_json::from_str(&raw).map_err(storage)
}
