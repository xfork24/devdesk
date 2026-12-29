//! Read only immutable counts, rates and attribution. Do not expose conversation
//! text, credentials or the full runtime binding in the accounting projection.
use super::*;
use sha2::{Digest, Sha256};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    through: i64,
    after: String,
    proof: String,
}

// The source codec keeps the frozen agent revision, not the expanded route.
// Resolve each used revision once, exactly as the agent_execution decoder does.
// A model family can be served by different Harness-specific providers.
fn packed_providers(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    project: &str,
    through: i64,
) -> Result<String> {
    let mut statement = conn
        .prepare_cached(
            "SELECT DISTINCT json_extract(runtime_binding,'$.agent_configuration.agent_ref')
             FROM sessions s WHERE project_id=?1 AND scope='project'
             AND EXISTS(SELECT 1 FROM turns t WHERE t.session_id=s.id AND t.project_id=?1 AND t.rowid<=?2)
             AND json_extract(runtime_binding,'$.agent_configuration.$source')='agent_execution'",
        )
        .map_err(storage)?;
    let references = statement
        .query_map(params![project, through], |row| row.get::<_, String>(0))
        .map_err(storage)?;
    let state = &catalog.state;
    let mut providers = std::collections::BTreeMap::new();
    for reference in references {
        let reference = reference.map_err(storage)?;
        let agent = state.resolve_agent(&reference)?;
        let model: ModelDefinition = state.configuration(&agent.model_ref)?.decode()?;
        let harness = state.configuration(&agent.harness_ref)?;
        let route = state.model_provider_for_harness(harness, &model.provider)?;
        providers.insert(reference, route.id);
    }
    serde_json::to_string(&providers).map_err(storage)
}

/// Restrict request associations to Host-written fields. One Turn remains
/// one row even when an improvement retains multiple references to a run. Every
/// joined record names its type: archives are views without a planner estimate,
/// and an untyped join reads all of them.
pub(crate) const TURNS: &str = r#"
        WITH runs AS (
            SELECT t.rowid AS serial,t.id,t.status,t.started,t.finished,t.session_id,t.external_turn,
                s.owner_id,s.agent,coalesce((SELECT json_extract(o.data,'$.turn_thread') FROM governance_records o
                    WHERE o.type='conversation_open_intent' AND o.definition_id=t.id LIMIT 1),
                    s.external_session) AS external_session,s.harness,
                json_extract(a.refs,'$.role_ref') AS role,
                coalesce(json_extract(s.runtime_binding,'$.agent_configuration.instance_ref'),
                         json_extract(s.runtime_binding,'$.agent_configuration.agent_instance_id')) AS agent_instance,
                json_extract(s.runtime_binding,'$.agent_configuration.model_revision_id') AS model_ref,
                json_extract(s.runtime_binding,'$.model') AS model,
                coalesce(json_extract(s.runtime_binding,'$.agent_configuration.model_provider'),
                         ?10 ->> json_extract(s.runtime_binding,'$.agent_configuration.agent_ref')) AS provider,
                json_extract(src.data,'$.instance_id') AS instance,
                json_extract(src.data,'$.execution_id') AS execution,
                json_extract(src.data,'$.plan_revision_id') AS plan,
                json_extract(src.data,'$.step') AS step,
                coalesce(json_extract(w.data,'$.root_instance_id'),json_extract(src.data,'$.instance_id')) AS root
            FROM turns t JOIN sessions s ON s.id=t.session_id AND s.project_id=t.project_id
            LEFT JOIN source_definitions a ON a.reference=s.agent
            LEFT JOIN governance_records src ON src.type IN ('configured_session','controller_session')
                AND src.id='formal-session-source:'||s.id AND src.immutable=1
            LEFT JOIN governance_records w ON w.type IN ('workflow_instance','workflow_controller')
                AND w.id=coalesce(json_extract(src.data,'$.instance_id'),json_extract(src.data,'$.controller_id'))
            WHERE s.scope='project' AND t.project_id=?1 AND (?2 IS NULL OR s.id=?2)
              AND (?3 IS NULL OR s.agent=?3) AND t.rowid<=?9
        ), requests AS (
            SELECT id,data FROM governance_records WHERE type='workflow_improvement_request' AND owner_project=?1
        ), rounds AS (
            SELECT id,data FROM requests UNION ALL
            SELECT req.id,r.value FROM requests req,json_each(req.data,'$.rounds') r WHERE r.type='object'
        ), request_runs AS MATERIALIZED (
            SELECT req.id,field.value AS root FROM requests req,json_each(req.data) field
                WHERE field.key IN ('delivery_execution_id','verification_execution_id','baseline_execution_id',
                                    'use_execution_id','recheck_execution_id','feedback_execution_id','review_execution_id')
            UNION ALL SELECT id,json_extract(data,'$.last_feedback.run_id') FROM requests
            UNION ALL SELECT id,json_extract(data,'$.use_receipt.run_id') FROM requests
            UNION ALL SELECT id,json_extract(data,'$.proposal_execution_id') FROM rounds
            UNION ALL SELECT id,json_extract(data,'$.independent_review.run_id') FROM rounds
            UNION ALL SELECT id,json_extract(data,'$.rejection.run_id') FROM rounds
            UNION ALL SELECT r.id,json_extract(v.value,'$.run_id') FROM rounds r,json_each(r.data,'$.verification') v
                WHERE v.type='object'
            UNION ALL SELECT r.id,json_extract(v.value,'$.run_id') FROM rounds r,json_each(r.data,'$.baseline_verification') v
                WHERE v.type='object'
        ), attributed AS (
            SELECT *,(
                SELECT json_group_array(id ORDER BY id) FROM (
                    SELECT id FROM governance_records WHERE type='workflow_improvement_request'
                        AND owner_project=?1 AND id='workflow_improvement_request:'||runs.id
                    UNION
                    SELECT item.value FROM governance_records feedback, json_each(feedback.data,'$.requests') item
                        WHERE feedback.id='workflow_improvement_feedback:'||runs.id
                          AND feedback.type='workflow_improvement_feedback' AND feedback.immutable=1
                          AND feedback.owner_project=?1 AND item.type='text'
                    UNION
                    SELECT id FROM request_runs WHERE root=runs.root
                )
            ) AS improvements FROM runs
        )
        SELECT json_object('turn_id',id,'session_id',session_id,'owner_id',owner_id,'status',status,'started',started,'finished',finished,
            'external_turn',external_turn,'external_session',external_session,'agent',agent,'harness',harness,'agent_instance_id',agent_instance,
            'role_ref',role,'instance_id',instance,'root_instance_id',root,'step_execution_id',execution,'step',step,
            'plan_revision_id',plan,'improvement_request_id',coalesce(?7,json_extract(improvements,'$[0]')),
            'improvement_request_ids',json(improvements),'model_revision_id',model_ref,'model',model,'provider',provider)
        FROM attributed WHERE (?4 IS NULL OR role=?4) AND (?5 IS NULL OR root=?5)
          AND (?6 IS NULL OR execution=?6) AND (?8 IS NULL OR agent_instance=?8)
        ORDER BY session_id,serial,id
"#;

pub(crate) fn page(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    method: &str,
    p: &Value,
    limit: u64,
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
    let filters = [
        "role_ref",
        "root_instance_id",
        "step_execution_id",
        "improvement_request_id",
        "agent",
        "agent_instance_id",
    ];
    for field in filters {
        require(
            p[field].is_null() || p[field].as_str().is_some_and(|s| !s.is_empty()),
            "核算范围无效",
        )?;
    }
    require(
        p["offset"].is_null() || p["offset"] == 0,
        "核算续页必须使用上页游标",
    )?;
    let cursor: Option<Cursor> = serde_json::from_value(p["cursor"].clone())
        .map_err(|_| err("invalid_params", "核算游标无效"))?;
    // Use the same read transaction as the detail scan. A later insert can
    // sort anywhere by UUID, but can't precede this append boundary. Changes
    // to an existing Turn or an archive reordering invalidate the proof.
    let through = match &cursor {
        Some(c) => c.through,
        None => conn
            .query_row(
                "SELECT coalesce(max(rowid),0) FROM turns WHERE project_id=?1",
                [project],
                |r| r.get(0),
            )
            .map_err(storage)?,
    };
    let mut digest = Sha256::new();
    digest.update(configuration_hash(&(
        project,
        sid,
        through,
        filters.map(|key| p[key].as_str()),
    )));
    let providers = packed_providers(conn, catalog, project, through)?;
    let mut query = conn.prepare_cached(TURNS).map_err(storage)?;
    let rows = query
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
                through,
                providers
            ],
            |r| r.get::<_, String>(0),
        )
        .map_err(storage)?;
    let mut page_totals = Totals::default();
    let mut scope_totals = Totals::default();
    let mut turns = vec![];
    let mut start = cursor.is_none();
    let mut more = false;
    let mut session = String::new();
    let mut session_round = 0usize;
    // Select a single owner before applying session, role or request filters.
    // A replay in a different session must not create another billable call.
    let mut replays = conn.prepare_cached(
        "SELECT id FROM (
            SELECT e.id, row_number() OVER (
                PARTITION BY coalesce(json_extract(s.runtime_binding,'$.agent_configuration.model_provider'),
                                      ?3 ->> json_extract(s.runtime_binding,'$.agent_configuration.agent_ref')),
                             e.provider_item
                ORDER BY e.time,e.id
            ) AS occurrence
            FROM sessions s JOIN turns t ON t.session_id=s.id AND t.project_id=s.project_id
            JOIN conversation_events e ON e.turn_id=t.id AND e.session_id=s.id
            WHERE s.project_id=?1 AND s.scope='project' AND t.rowid<=?2
              AND e.kind='usage' AND (e.provider_item GLOB 'pi:usage:*' OR e.provider_item GLOB 'dsh:usage:*'
                OR e.provider_item GLOB 'opencode:usage:*' OR e.provider_item GLOB 'zcode:usage:*'
                OR e.provider_item GLOB 'claude:usage:*')
        ) WHERE occurrence>1"
    ).map_err(storage)?;
    let mut counters = Counters {
        replays: replays
            .query_map(params![project, through, providers], |row| row.get(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<_>>()
            .map_err(storage)?,
        previous: None,
    };
    for raw in rows {
        let mut row: Value = serde_json::from_str(&raw.map_err(storage)?).map_err(storage)?;
        if row["session_id"] != session {
            session = row["session_id"].as_str().unwrap().into();
            session_round = 0;
            counters.previous = None;
        }
        session_round += 1;
        if row["model_revision_id"].is_null()
            && let Ok(agent) = catalog
                .state
                .resolve_agent(row["agent"].as_str().unwrap_or(""))
        {
            row["model_revision_id"] = json!(agent.model_ref);
        }
        let definition = row["model_revision_id"]
            .as_str()
            .and_then(|id| catalog.record(id))
            .and_then(|record| record.decode::<ModelDefinition>().ok());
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
            .filter(|m| row["model"] == m.model && row["provider"] == m.provider)
            .and_then(|m| m.pricing.as_ref());
        row["pricing"] = json!(pricing);
        let mut totals = Totals::default();
        project_turn(conn, &mut row, pricing, &mut totals, &mut counters)?;
        // Apply a per-Turn association only after visiting the session's prior
        // counters. All other filters bind to the entire session.
        if !p["improvement_request_id"].is_null()
            && !row["improvement_request_ids"]
                .as_array()
                .unwrap()
                .contains(&p["improvement_request_id"])
        {
            continue;
        }
        let include = start && turns.len() < limit as usize;
        more |= start && !include;
        start |= cursor.as_ref().is_some_and(|c| row["turn_id"] == c.after);
        scope_totals.add_turn(&totals)?;
        digest.update(serde_json::to_vec(&row).map_err(storage)?);
        if include {
            page_totals.add_turn(&totals)?;
            // Use exactly the same accepted deltas as the ledger, even for
            // providers without a price. Never sum cumulative counters in web.
            totals.turn_count = 1;
            row["totals"] = json!(totals);
            row["session_round"] = json!(session_round);
            row["agent_name"] = json!(
                row["agent"]
                    .as_str()
                    .and_then(|id| catalog.record(id))
                    .map(|a| &a.name)
            );
            row["timing"] = timing(conn, row["turn_id"].as_str().unwrap(), &session)?;
            row["interaction_wait_ms"] = json!(interaction_wait(conn, &row)?);
            turns.push(row);
        }
    }
    let snapshot = format!("{:x}", digest.finalize());
    let proof = |id: &str| configuration_hash(&(&snapshot, id));
    if !start || cursor.is_some_and(|c| c.proof != proof(&c.after)) {
        return Err(err(
            "usage_snapshot_changed",
            "核算范围或历史记录已变更，请从第一页重新核对",
        ));
    }
    let next = more.then(|| {
        let after = turns.last().unwrap()["turn_id"].as_str().unwrap();
        json!({"through":through,"after":after,"proof":proof(after)})
    });
    let complete = scope_totals.turn_count > 0 && scope_totals.unknown_cost_turns == 0;
    Ok(
        json!({"project_id":project,"turns":turns,"next_cursor":next,
        "page_totals":page_totals,"scope_totals":scope_totals,"complete":complete,
        "cost_micros_by_currency":complete.then_some(&scope_totals.known_micros_by_currency),
        "actual_bill":null}),
    )
}

#[derive(Default, serde::Serialize)]
struct Totals {
    turn_count: usize,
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

impl Totals {
    fn add_turn(&mut self, turn: &Self) -> Result<()> {
        self.turn_count += 1;
        self.observed_calls += turn.observed_calls;
        self.unknown_usage_turns += turn.unknown_usage_turns;
        self.unknown_cost_turns += turn.unknown_cost_turns;
        checked_add(&mut self.known_tokens, turn.known_tokens)?;
        checked_add(&mut self.input_tokens, turn.input_tokens)?;
        checked_add(&mut self.cached_input_tokens, turn.cached_input_tokens)?;
        checked_add(
            &mut self.cache_write_input_tokens,
            turn.cache_write_input_tokens,
        )?;
        checked_add(&mut self.output_tokens, turn.output_tokens)?;
        for (currency, n) in &turn.known_micros_by_currency {
            checked_add(
                self.known_micros_by_currency
                    .entry(currency.clone())
                    .or_default(),
                *n,
            )?;
        }
        Ok(())
    }
}

struct Counters {
    replays: std::collections::HashSet<String>,
    previous: Option<TokenCounts>,
}

fn project_turn(
    conn: &Connection,
    row: &mut Value,
    pricing: Option<&ModelPricing>,
    totals: &mut Totals,
    counters: &mut Counters,
) -> Result<()> {
    let turn = row["turn_id"].as_str().unwrap();
    let session = row["session_id"].as_str().unwrap();
    let mut stmt=conn.prepare_cached("SELECT id,time,provider_item,content FROM conversation_events WHERE session_id=?1 AND turn_id=?2 AND kind='usage' ORDER BY sequence").map_err(storage)?;
    let mut samples = stmt
        .query_map(params![session, turn], |e| {
            Ok((
                e.get::<_, String>(0)?,
                e.get::<_, u64>(1)?,
                e.get::<_, Option<String>>(2)?,
                e.get::<_, String>(3)?,
            ))
        })
        .map_err(storage)?
        .map(|entry| {
            let (id, time, key, raw) = entry.map_err(storage)?;
            Ok((id, time, key, serde_json::from_str::<ModelUsage>(&raw).ok()))
        })
        .collect::<Result<Vec<_>>>()?;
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
    for (event, time, key, sample) in samples {
        let mut cost = None;
        let delta_source = key.as_deref().and_then(|v| match v.split_once(":usage:")? {
            ("pi", _) => Some("pi.message_end"),
            ("dsh", _) => Some("dsh.assistant/message"),
            ("opencode", _) => Some("opencode.session/prompt"),
            ("zcode", _) => Some("zcode.model_io"),
            ("claude", _) => Some("claude.stream_event"),
            _ => None,
        });
        let delta = delta_source.is_some();
        let unique = key.as_ref().is_some_and(|k| {
            if delta {
                !counters.replays.contains(&event)
            } else {
                k.starts_with("codex:usage:") && sample.as_ref().is_some_and(|s| s.total.is_some())
            }
        });
        let valid = unique
            && sample.as_ref().is_some_and(|s| {
                s.last.valid()
                    && s.last.total_tokens > 0
                    && s.total
                        .as_ref()
                        .is_none_or(|t| t.continues(counters.previous.as_ref(), &s.last))
            });
        if let Some(usage) = &sample {
            if unique
                && let Some(total) = &usage.total
                && total.valid()
                && counters
                    .previous
                    .as_ref()
                    .is_none_or(|p| p.total_tokens < total.total_tokens)
            {
                counters.previous = Some(total.clone());
            }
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
            missing = Some(if delta && !unique {
                "duplicate_provider_response"
            } else {
                "invalid_or_incomplete_usage"
            });
        }
        unpriced |= cost.is_none();
        let source = delta_source.unwrap_or("thread/tokenUsage/updated");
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
    row["calls"] = json!(calls);
    Ok(())
}

fn checked_add(value: &mut u64, n: u64) -> Result<()> {
    *value = value
        .checked_add(n)
        .ok_or_else(|| err("usage_overflow", "用量或费用合计超限"))?;
    Ok(())
}

#[test]
fn acp_terminal_and_journal_counts_are_metered_once() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE conversation_events(id TEXT,time INTEGER,provider_item TEXT,content TEXT,
            session_id TEXT,turn_id TEXT,kind TEXT,sequence INTEGER);",
    )
    .unwrap();
    let raw=json!({"last":{"inputTokens":15,"cachedInputTokens":3,"cacheWriteInputTokens":0,"outputTokens":5,"totalTokens":20},"total":null}).to_string();
    for (index, key) in [
        "opencode:usage:prompt",
        "zcode:usage:a",
        "zcode:usage:b",
        "zcode:usage:a",
    ]
    .iter()
    .enumerate()
    {
        conn.execute(
            "INSERT INTO conversation_events VALUES(?1,10,?2,?3,'s','t','usage',?4)",
            params![format!("e{index}"), key, raw, index],
        )
        .unwrap();
    }
    let mut row = json!({"turn_id":"t","session_id":"s","status":"completed"});
    let mut totals = Totals::default();
    let mut counters = Counters {
        replays: ["e3".to_owned()].into_iter().collect(),
        previous: None,
    };
    project_turn(&conn, &mut row, None, &mut totals, &mut counters).unwrap();
    assert_eq!(totals.observed_calls, 3);
    assert_eq!(totals.known_tokens, 60);
    assert_eq!(totals.unknown_usage_turns, 1);
    assert_eq!(row["calls"][0]["source"], "opencode.session/prompt");
    assert_eq!(row["calls"][1]["source"], "zcode.model_io");
    assert_eq!(row["unknown_reason"], "duplicate_provider_response");
}

#[test]
fn duplicate_codex_counters_with_different_call_ids_block_complete_metering() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE conversation_events(id TEXT,time INTEGER,provider_item TEXT,content TEXT,
            session_id TEXT,turn_id TEXT,kind TEXT,sequence INTEGER);",
    )
    .unwrap();
    let counts = json!({"inputTokens":15,"cachedInputTokens":3,"cacheWriteInputTokens":0,
        "outputTokens":5,"reasoningOutputTokens":0,"totalTokens":20});
    let raw = json!({"last":counts,"total":counts}).to_string();
    for index in 0..2 {
        conn.execute(
            "INSERT INTO conversation_events VALUES(?1,10,?2,?3,'s','t','usage',?4)",
            params![
                format!("e{index}"),
                format!("codex:usage:{index}"),
                raw,
                index
            ],
        )
        .unwrap();
    }
    let mut row = json!({"turn_id":"t","session_id":"s","status":"completed"});
    let mut totals = Totals::default();
    let mut counters = Counters {
        replays: Default::default(),
        previous: None,
    };
    project_turn(&conn, &mut row, None, &mut totals, &mut counters).unwrap();
    assert_eq!(totals.observed_calls, 1);
    assert_eq!(totals.known_tokens, 20);
    assert_eq!(totals.unknown_usage_turns, 1);
    assert_eq!(row["unknown_reason"], "invalid_or_incomplete_usage");
    assert_eq!(row["calls"][1]["valid"], false);
}

// Same Host clock and non-overlapping interval partition as workflow_costs.py.
// The residual covers transport and polling too. Pure inference is unobservable.
// Host interactions are timed independently of provider polling. A missing
// tool observation must not erase an otherwise complete request/answer span.
fn interaction_wait(conn: &Connection, turn: &Value) -> Result<Option<u64>> {
    let (Some(started), Some(finished)) = (turn["started"].as_u64(), turn["finished"].as_u64())
    else {
        return Ok(None);
    };
    if finished < started {
        return Ok(None);
    }
    let mut q = conn
        .prepare_cached(
            "SELECT created_at,answered_at FROM interactions
        WHERE session_id=?1 AND turn_id=?2 ORDER BY created_at",
        )
        .map_err(storage)?;
    let mut rows = q
        .query(params![
            turn["session_id"].as_str(),
            turn["turn_id"].as_str()
        ])
        .map_err(storage)?;
    let mut end = started;
    let mut ms = 0;
    while let Some(row) = rows.next().map_err(storage)? {
        let (Some(a), Some(b)) = (
            row.get::<_, Option<u64>>(0).map_err(storage)?,
            row.get::<_, Option<u64>>(1).map_err(storage)?,
        ) else {
            return Ok(None);
        };
        if a < started || b < a || b > finished {
            return Ok(None);
        }
        ms += b.saturating_sub(end.max(a));
        end = end.max(b);
    }
    Ok(Some(ms))
}

const TIMING: &str = r#"
      WITH obs AS (
        SELECT json_extract(value,'$[0]') AS at, json_extract(value,'$[1]') AS kind, value AS item
        FROM json_each(?3)
      ), native AS (
        SELECT min(at) FILTER(WHERE kind='admitted') AS a,max(at) FILTER(WHERE kind='terminal') AS b FROM obs
      ), tools AS (
        SELECT at,replace(replace(json_extract(item,'$[2]'),':tool_execution_start',''),':tool_execution_end','') AS id,
          (json_extract(item,'$[3]') LIKE '%:started' OR json_extract(item,'$[3]') LIKE '%:tool_execution_start') AS started
        FROM obs WHERE kind='tool'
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
        'observed_tool_calls',(SELECT count(*) FROM spans WHERE kind='tool'),
        'tool_ms',(SELECT coalesce(sum(duration),0) FROM categories WHERE category='tool'),
        'wait_ms',(SELECT coalesce(sum(duration),0) FROM categories WHERE category='wait'),
        'provider_excluding_tools_and_wait_ms',(SELECT coalesce(sum(duration),0) FROM categories WHERE category='residual')) END
      FROM native
"#;

fn timing(conn: &Connection, turn: &str, session: &str) -> Result<Value> {
    // A history entry can itself contain an external poll value. Resolve both
    // layers, but never fetch the frozen session, turn or authority bodies.
    let _blocks = history_archive::read_scope();
    let mut polls = conn
        .prepare_cached(
            "SELECT id,created_at,data FROM governance_records
             WHERE type='provider_poll_observation' AND definition_id=?1 AND immutable=1
               AND json_extract(data,'$.basis.session_id')=?2",
        )
        .map_err(storage)?;
    let mut rows = polls.query(params![turn, session]).map_err(storage)?;
    let mut events = Vec::new();
    while let Some(row) = rows.next().map_err(storage)? {
        let id: String = row.get(0).map_err(storage)?;
        let at: u64 = row.get(1).map_err(storage)?;
        let mut data: Value =
            serde_json::from_str(&row.get::<_, String>(2).map_err(storage)?).map_err(storage)?;
        if history_archive::json_body(conn, "governance_records", Some(&id), &mut data).is_err()
            || data["basis"]["session_id"] != session
        {
            return Ok(Value::Null);
        }
        if payload_store::is_external_reference(&data["value"]) {
            let mut poll = json!({});
            poll["value"] = data["value"].take();
            if payload_store::restore_governance(conn, "provider_poll_observation", &mut poll)
                .is_err()
            {
                return Ok(Value::Null);
            }
            data = poll;
        }
        let Some(observations) = data["value"]["observations"].as_array() else {
            if data["value"].get("error").is_some() {
                continue;
            }
            return Ok(Value::Null);
        };
        for item in observations.iter().filter(|o| o["turn"] == turn) {
            match item["type"].as_str() {
                Some("admitted" | "terminal") => events.push(json!([at, item["type"]])),
                Some("message") if item["kind"] == "tool" => {
                    let (Some(id), Some(key)) = (item["item"].as_str(), item["key"].as_str())
                    else {
                        return Ok(Value::Null);
                    };
                    events.push(json!([at, "tool", id, key]));
                }
                _ => {}
            }
        }
    }
    let events = serde_json::to_string(&events).map_err(storage)?;
    // One page asks this for each of its turns.
    let raw: String = conn
        .prepare_cached(TIMING)
        .map_err(storage)?
        .query_row(params![turn, session, events], |row| row.get(0))
        .map_err(storage)?;
    serde_json::from_str(&raw).map_err(storage)
}

#[test]
fn timing_restores_large_and_archived_tool_observations() {
    let expected = json!({"provider_observed_ms":80,"model_inference_ms":null,
        "observed_tool_calls":1,"tool_ms":20,"wait_ms":20,"provider_excluding_tools_and_wait_ms":40});
    fn insert(conn: &Connection, id: &str, kind: &str, definition: &str, at: i64, data: Value) {
        conn.execute(r#"INSERT INTO governance_records(id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at)
            VALUES(?1,?2,?3,'"project:p"',?1,1,'hash','{}',?4,?2!='provider_poll_pending',1,?5)"#,
            params![id,kind,definition,data.to_string(),at]).unwrap();
    }
    let catalog = ConfigurationCatalogSnapshot::new(Default::default(), 0, false).unwrap();
    let read = |conn: &Connection| {
        let query = json!({"project_id":"p","id":"s","view":"usage"});
        let ledger = page(conn, &catalog, "query.session", &query, 1).unwrap();
        assert_eq!(ledger["scope_totals"]["known_tokens"], 20);
        assert_eq!(ledger["turns"][0]["interaction_wait_ms"], 20);
        assert!(!ledger.to_string().contains("xxxxx"));
        ledger["turns"][0]["timing"].clone()
    };
    for large_until in [0, 20, 60] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        drop(SqliteStore::open(&root).unwrap());
        let db = root.join("project.sqlite3");
        let mut conn = Connection::open(&db).unwrap();
        conn.execute_batch(r#"
            INSERT INTO projects VALUES ('p','p','/fixture','local',1,1,NULL,NULL);
            INSERT INTO source_definitions VALUES ('agent',1,'agent','agent','"project:p"','{}','{}');
            INSERT INTO sessions(id,owner_id,agent,harness,sandbox,origin,project_id,runtime_binding,scope)
                VALUES ('s','p','agent:1','fixture','fixture','external','p','{}','project');
            INSERT INTO turns(id,project_id,session_id,client_message_id,input,input_digest,status,consumed,started,finished,revision)
                VALUES ('t','p','s','message','fixture','hash','completed',1,10,90,1);
            INSERT INTO interactions VALUES ('wait','p','s','t','request','input','answered','[]',NULL,'','{}',30,50,1);
            INSERT INTO conversation_events(id,session_id,turn_id,sequence,deduplication_key,kind,time,provider_item,content)
                VALUES ('event','s','t',1,'key','usage',85,'pi:usage:sample',
                '{"last":{"inputTokens":15,"cachedInputTokens":3,"cacheWriteInputTokens":2,"outputTokens":5,"totalTokens":20}}');
        "#).unwrap();
        insert(
            &conn,
            "root",
            "workflow_instance",
            "workflow",
            1,
            json!({"root_instance_id":"root","status":"completed"}),
        );
        insert(
            &conn,
            "formal-session-source:s",
            "configured_session",
            "s",
            2,
            json!({"instance_id":"root"}),
        );
        for (at, kind) in [
            (10, "admitted"),
            (20, "started"),
            (60, "complete"),
            (90, "terminal"),
        ] {
            let large = matches!(at, 20 | 60) && at <= large_until;
            let obs = if matches!(at, 20 | 60) {
                let (item, key) = if large_until == 60 {
                    let event = if at == 20 {
                        "tool_execution_start"
                    } else {
                        "tool_execution_end"
                    };
                    let item = format!("t:pi-tool:x:{event}");
                    (item.clone(), item)
                } else {
                    ("x".to_owned(), format!("t:x:{kind}"))
                };
                json!({"turn":"t","type":"message","kind":"tool","item":item,"key":key,
                    "content":"x".repeat(if large {5000} else {1})})
            } else {
                json!({"turn":"t","type":kind})
            };
            let mut data = json!({"basis":{"session_id":"s"},"value":{"observations":[obs]}});
            payload_store::governance(&root, "provider_poll_observation", &mut data, None).unwrap();
            assert_eq!(
                data["value"].get("$devdesk_project_payload_v1").is_some(),
                large
            );
            insert(
                &conn,
                &format!("provider-poll:{at}"),
                "provider_poll_observation",
                "t",
                at,
                data,
            );
        }
        assert_eq!(read(&conn), expected, "large through {large_until}");
        for at in [20, 60, 10, 90] {
            insert(
                &conn,
                &format!("provider-poll-pending:{at}"),
                "provider_poll_pending",
                &format!("provider-poll:{at}"),
                at,
                json!({"status":"completed"}),
            );
            assert_eq!(history_archive::archive(&mut conn).unwrap(), 2);
            drop(conn);
            conn = Connection::open(&db).unwrap();
            assert_eq!(
                read(&conn),
                expected,
                "large through {large_until}, archived through {at}"
            );
        }
        // A missing payload or another row's marker cannot stand in for a poll.
        let missing = if large_until == 0 {
            json!({"basis":{"session_id":"s"},"value":{"$devdesk_project_payload_v1":{"bytes":5000,"sha256":"a".repeat(64)}}})
        } else {
            let marker: String = conn
                .query_row(
                    "SELECT data FROM governance_records WHERE id='provider-poll:20'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            serde_json::from_str(&marker).unwrap()
        };
        insert(
            &conn,
            "provider-poll:wrong",
            "provider_poll_observation",
            "t",
            25,
            missing,
        );
        assert_eq!(read(&conn), Value::Null);
    }
}

#[cfg(test)]
#[path = "model_usage/packed.rs"]
mod packed;
