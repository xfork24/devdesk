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

fn walk(
    tx: &Tx<'_>,
    w: &Workspace,
    r: &Value,
    seen: &mut BTreeSet<String>,
) -> Result<(Value, Usage)> {
    let project = text(r, "project_id")?;
    let mut own = Usage::default();
    let mut participants = BTreeMap::new();
    let mut improvements = BTreeSet::new();
    for root in r["workflows"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(r.get("target_root"))
        .filter(|v| v.is_string())
    {
        let mut query =
            json!({"project_id":project,"view":"usage","limit":100,"root_instance_id":root});
        let details = loop {
            let data = w
                .project_engine(Some(project))
                .and_then(|engine| engine.query("query.sessions", &query, 100))
                .unwrap_or_default();
            for row in data["turns"].as_array().into_iter().flatten() {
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
            }
            if data["next_cursor"].is_null() {
                break data;
            }
            query["cursor"] = data["next_cursor"].clone();
        };
        let totals = &details["scope_totals"];
        own.observe(
            seen,
            hash(&("workflow", project, root)),
            if totals["turn_count"] == 0 {
                &Value::Null
            } else {
                totals
            },
        )?;
    }
    for e in r["effects"].as_array().into_iter().flatten() {
        let usage = &e["usage"];
        let tokens = usage["total_tokens"].as_u64();
        own.observe(
            seen,
            hash(&("material", project, &e["command_id"])),
            &json!({"known_tokens":tokens,"unknown_usage_turns":u64::from(tokens.is_none())}),
        )?;
    }
    if r["ticket"].is_object() && r["target_root"].is_null() {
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
        "decisions":r["decisions"],"participants":participants,"improvement_requests":improvements,"feedback":r["feedback"],"direct":own,"subtree":total,"payer":"unassigned","children":children}),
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
