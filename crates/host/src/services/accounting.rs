//! Read-only administrator projection of existing usage. Billing is not inferred
//! from a customer's identity, a progress event or a parent's receipt.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, serde::Serialize)]
struct Usage {
    known_tokens: u64,
    // Already included in the provider's input. Never add to known_tokens.
    known_cached_input_tokens: u64,
    unknown_usage: u64,
    unknown_cost: u64,
    known_micros_by_currency: BTreeMap<String, u64>,
}

impl Usage {
    fn add(&mut self, v: &Self) -> Result<()> {
        fn plus(n: &mut u64, more: u64) -> Result<()> {
            *n = n.checked_add(more).ok_or_else(invalid)?;
            Ok(())
        }
        plus(&mut self.known_tokens, v.known_tokens)?;
        plus(
            &mut self.known_cached_input_tokens,
            v.known_cached_input_tokens,
        )?;
        plus(&mut self.unknown_usage, v.unknown_usage)?;
        plus(&mut self.unknown_cost, v.unknown_cost)?;
        for (currency, n) in &v.known_micros_by_currency {
            plus(
                self.known_micros_by_currency
                    .entry(currency.clone())
                    .or_default(),
                *n,
            )?;
        }
        Ok(())
    }
    fn observe(&mut self, seen: &mut BTreeSet<String>, key: String, v: &Value) -> Result<()> {
        if !seen.insert(key) {
            return Ok(());
        }
        self.add(&Self {
            known_tokens: v["known_tokens"].as_u64().unwrap_or_default(),
            known_cached_input_tokens: v["cached_input_tokens"].as_u64().unwrap_or_default(),
            unknown_usage: v["unknown_usage_turns"].as_u64().unwrap_or(1),
            unknown_cost: v["unknown_cost_turns"].as_u64().unwrap_or(1),
            known_micros_by_currency: serde_json::from_value(v["known_micros_by_currency"].clone())
                .unwrap_or_default(),
        })
    }
}

// scope_totals already covers every page. Never sum it per page, or present
// a partial participant list as complete when a later read fails.
fn read_usage(
    mut query: Value,
    mut load: impl FnMut(&Value) -> Result<Value>,
    mut visit: impl FnMut(&Value),
) -> std::result::Result<Value, (&'static str, usize)> {
    let mut cursors = BTreeSet::new();
    let mut totals = None;
    let mut turns = BTreeSet::new();
    loop {
        let page = cursors.len() + 1;
        let data = load(&query).map_err(|e| {
            let reason = if e.code == "usage_snapshot_changed" {
                "usage_changed"
            } else {
                "usage_read_failed"
            };
            (reason, page)
        })?;
        let current = &data["scope_totals"];
        let (Some(expected), Some(rows)) =
            (current["turn_count"].as_u64(), data["turns"].as_array())
        else {
            return Err(("usage_incomplete", page));
        };
        if totals.as_ref().is_some_and(|previous| previous != current) {
            return Err(("usage_changed", page));
        }
        let more = !data["next_cursor"].is_null();
        if more && !cursors.insert(data["next_cursor"].to_string()) {
            return Err(("usage_cursor_repeated", page));
        }
        for row in rows {
            let (Some(session), Some(turn)) = (row["session_id"].as_str(), row["turn_id"].as_str())
            else {
                return Err(("usage_incomplete", page));
            };
            if !turns.insert((session.to_owned(), turn.to_owned())) {
                return Err(("usage_turn_repeated", page));
            }
        }
        let observed = turns.len() as u64;
        if observed > expected
            || (more && (rows.is_empty() || observed == expected))
            || (!more && observed != expected)
        {
            return Err(("usage_incomplete", page));
        }
        for row in rows {
            visit(row);
        }
        if !more {
            return Ok(current.clone());
        }
        totals = Some(current.clone());
        query["cursor"] = data["next_cursor"].clone();
    }
}

fn walk(
    tx: &Tx<'_>,
    w: &Workspace,
    r: &Value,
    seen: &mut BTreeSet<String>,
) -> Result<(Value, Usage)> {
    let project = text(r, "project_id")?;
    let mut own = Usage::default();
    let mut gaps = vec![];
    let mut participants = BTreeMap::new();
    let mut improvements = BTreeSet::new();
    for root in r["workflows"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(r.get("target_root"))
        .filter(|v| v.is_string())
    {
        let query =
            json!({"project_id":project,"view":"usage","limit":100,"root_instance_id":root});
        let read = read_usage(
            query,
            |q| {
                w.project_engine(Some(project))
                    .and_then(|engine| engine.query("query.sessions", q, 100))
            },
            |row| {
                let key = hash(&(
                    project,
                    root,
                    &row["agent_instance_id"],
                    &row["agent"],
                    &row["step_execution_id"],
                ));
                participants.insert(key,json!({"root":root,"agent":row["agent"],"role":row["role_ref"],"instance":row["agent_instance_id"],"step":row["step_execution_id"],"plan":row["plan_revision_id"],"model":row["model_revision_id"]}));
                for id in row["improvement_request_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    improvements.insert(id.to_owned());
                }
            },
        );
        let totals = match read {
            Err((code, page)) => {
                gaps.push(
                    json!({"root":root,"reason":code,"project_id":project,"page":page,"responsible":"host_operator"}),
                );
                Value::Null
            }
            Ok(v) if v["turn_count"] == 0 => {
                gaps.push(
                    json!({"root":root,"project_id":project,"reason":"no_turns","responsible":"project_operator"}),
                );
                Value::Null
            }
            Ok(v) => {
                for (field, reason) in [
                    ("unknown_usage_turns", "usage_missing"),
                    ("unknown_cost_turns", "cost_missing"),
                ] {
                    if v[field].as_u64() != Some(0) {
                        gaps.push(json!({"root":root,"project_id":project,"reason":reason,"turns":v[field],"responsible":"model_operator"}));
                    }
                }
                v
            }
        };
        own.observe(seen, hash(&("workflow", project, root)), &totals)?;
    }
    for e in r["effects"].as_array().into_iter().flatten() {
        let usage = &e["usage"];
        let tokens = usage["total_tokens"].as_u64();
        gaps.push(json!({"command_id":e["command_id"],"reason":if tokens.is_none() {"material_usage_and_cost_missing"} else {"material_cost_missing"},"responsible":"material_operator"}));
        own.observe(
            seen,
            hash(&("material", project, &e["command_id"])),
            &json!({"known_tokens":tokens,"unknown_usage_turns":u64::from(tokens.is_none())}),
        )?;
    }
    if r["ticket"].is_object() && r["target_root"].is_null() {
        gaps.push(json!({"project_id":project,"reason":"delegation_unbound","responsible":"project_operator"}));
        own.unknown_usage += 1;
        own.unknown_cost += 1
    }
    let mut total = Usage::default();
    total.add(&own)?;
    let mut children = vec![];
    for edge in calls::edges(r) {
        let c = calls::child(tx, r, edge)?;
        let (child, usage) = walk(tx, w, &c, seen)?;
        total.add(&usage)?;
        children.push(json!({"call_id":edge["call_id"],"key":edge["call_key"],"revision":edge["call_revision"],"binding_id":edge["binding_id"],
            "cursor":edge["cursor"],"budget":edge["budget"],"adopted":edge["adopted"]==true,"request":child}));
    }
    Ok((
        json!({"request_id":r["id"],"service":r["service"],"version":r["version"],"digest":r["digest"],"organization":r["organization"],
        "project_id":project,"status":r["status"],"ticket":r["ticket"],"workflows":r["workflows"],"target_root":r["target_root"],
        "decisions":r["decisions"],"participants":participants,"improvement_requests":improvements,"feedback":r["feedback"],"direct":own,"subtree":total,"usage_gaps":gaps,"accounting":"diagnostic","payer":"unassigned","billable":false,"children":children}),
        total,
    ))
}
pub(super) fn trace(tx: &Tx<'_>, w: &Workspace, r: &Value) -> Result<Value> {
    walk(tx, w, r, &mut BTreeSet::new()).map(|(t, _)| t)
}

#[test]
fn rerouting_retry_cancellation_and_unknowns() {
    let mut seen = BTreeSet::new();
    let mut total = Usage::default();
    for (id, n, expected) in [
        ("A", 100, 100),
        ("B", 40, 140),
        ("C", 10, 150),
        ("C", 10, 150),
        ("C2", 6, 156),
    ] {
        total
            .observe(
                &mut seen,
                id.into(),
                &json!({"known_tokens":n,"cached_input_tokens":n/2,"unknown_usage_turns":0}),
            )
            .unwrap();
        assert_eq!(total.known_tokens, expected);
        assert_eq!(total.known_cached_input_tokens, expected / 2);
    }
    total
        .observe(&mut seen, "missing".into(), &Value::Null)
        .unwrap();
    assert_eq!(
        (total.known_tokens, total.unknown_usage, total.unknown_cost),
        (156, 1, 5)
    );
}

#[test]
fn partial_usage_never_becomes_verified_zero() {
    let first = json!({"scope_totals":{"turn_count":2,"known_tokens":42},"turns":[{"session_id":"s","turn_id":"first"}],"next_cursor":"two"});
    let mut rows = vec![];
    let result = read_usage(
        json!({}),
        |q| {
            if q["cursor"].is_null() {
                Ok(first.clone())
            } else {
                Err(invalid())
            }
        },
        |row| rows.push(row.clone()),
    );
    assert_eq!(rows, vec![first["turns"][0].clone()]);
    assert_eq!(result, Err(("usage_read_failed", 2)));
    assert_eq!(
        read_usage(json!({}), |_| Ok(first.clone()), |_| {}),
        Err(("usage_cursor_repeated", 2))
    );
    let total = read_usage(
        json!({}),
        |q| {
            let mut page = first.clone();
            if q["cursor"] == "two" {
                page["next_cursor"] = Value::Null;
                page["turns"][0]["turn_id"] = json!("second");
            }
            Ok(page)
        },
        |_| {},
    )
    .unwrap();
    assert_eq!(total["known_tokens"], 42);
}

#[test]
fn a_missing_page_and_a_snapshot_change_are_distinguishable() {
    let first = json!({"scope_totals":{"turn_count":2},"turns":[{"session_id":"s","turn_id":"first"}],"next_cursor":"next"});
    for (turns, reason) in [
        (json!([]), "usage_incomplete"),
        (
            json!([{"session_id":"s","turn_id":"second"},{"session_id":"s","turn_id":"third"}]),
            "usage_incomplete",
        ),
        (first["turns"].clone(), "usage_turn_repeated"),
    ] {
        let last = json!({"scope_totals":{"turn_count":2},"turns":turns,"next_cursor":null});
        assert_eq!(
            read_usage(
                json!({}),
                |q| Ok(if q["cursor"].is_null() {
                    first.clone()
                } else {
                    last.clone()
                }),
                |_| {}
            ),
            Err((reason, 2))
        );
    }
    assert_eq!(
        read_usage(
            json!({}),
            |_| Err(err("usage_snapshot_changed", "fresh cursor required")),
            |_| {}
        ),
        Err(("usage_changed", 1))
    );
    assert_eq!(
        read_usage(
            json!({}),
            |_| Ok(json!({"scope_totals":{"turn_count":0},"turns":[]})),
            |_| {}
        )
        .unwrap()["turn_count"],
        0
    );
}
