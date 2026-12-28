//! Finds requests by what a person has in hand: an id, a key, a time, or whose turn it is.
use super::*;

/// How many requests one call reads to find those that wait for a certain party. The page may
/// come back short and goes on from its cursor.
const READ: i64 = 200;
const BATCHES: usize = 10;

pub(super) fn list(c: &Cluster, t: &mut Tx, a: &Value, p: &Value) -> Outcome<Value> {
    let role = text(a, "role")?;
    let principal = text(a, "principal")?;
    let owner = match role {
        "admin" => optional(p, "owner")?,
        "requester" => Some(principal),
        _ => return Err("denied".into()),
    };
    let ids = named(c, t, p, owner)?;
    let statuses = names(p, "status")?;
    let turns = names(p, "responsible")?;
    checked(
        turns
            .iter()
            .flatten()
            .all(|who| kernel::handling::TURNS.contains(&who.as_str())),
        "invalid_responsible",
    )?;
    let by = Search {
        ids: ids.as_deref(),
        owner,
        statuses: statuses.as_deref(),
        open: turns.is_some(),
        since: moment(p, "since")?,
        until: moment(p, "until")?,
    };
    let wanted = size(p)?;
    let batch = if turns.is_some() { READ } else { wanted as i64 };
    let mut last = position(p)?;
    let mut items = vec![];
    for _ in 0..BATCHES {
        let found = t.search(&by, borrowed(&last), batch)?;
        for r in &found {
            last = after(r);
            let who = kernel::handling::turn(r);
            if turns
                .as_ref()
                .is_some_and(|turns| !turns.iter().any(|t| Some(t.as_str()) == who))
            {
                continue;
            }
            items.push(summary(r, who, role));
            if items.len() >= wanted {
                return Ok(json!({"items":items,"next_cursor":cursor(&last)}));
            }
        }
        if (found.len() as i64) < batch {
            return Ok(json!({"items":items,"next_cursor":null}));
        }
    }
    Ok(json!({"items":items,"next_cursor":cursor(&last)}))
}

fn optional<'a>(p: &'a Value, key: &str) -> Outcome<Option<&'a str>> {
    if p[key].is_null() {
        return Ok(None);
    }
    text(p, key).map(Some)
}

fn moment(p: &Value, key: &str) -> Outcome<Option<i64>> {
    match &p[key] {
        Value::Null => Ok(None),
        at => at
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("invalid_{key}")),
    }
}

/// One name or a list of them.
fn names(p: &Value, key: &str) -> Outcome<Option<Vec<String>>> {
    let invalid = || format!("invalid_{key}");
    let list = match &p[key] {
        Value::Null => return Ok(None),
        one @ Value::String(_) => std::slice::from_ref(one),
        Value::Array(list) => list,
        _ => return Err(invalid()),
    };
    let names = list.iter().map(|v| v.as_str().map(str::to_owned));
    names
        .collect::<Option<Vec<_>>>()
        .map(Some)
        .ok_or_else(invalid)
}

/// The requests an id or a key can mean. A key belongs to the requester who chose it, so without
/// an `owner` it is looked up for every requester of this deployment.
fn named(c: &Cluster, t: &mut Tx, p: &Value, owner: Option<&str>) -> Outcome<Option<Vec<String>>> {
    let id = optional(p, "request_id")?;
    let Some(key) = optional(p, "request_key")? else {
        return Ok(id.map(|id| vec![id.to_owned()]));
    };
    let policy = t.policy.clone();
    // Whoever lost a token still has requests.
    let kept = ["access", "withdrawn"].map(|part| &policy.rules[part]);
    let lists = match kept {
        [Value::Null, _] => vec![&c.cfg["tokens"]],
        _ => kept.to_vec(),
    };
    let known = lists.into_iter().filter_map(Value::as_object).flatten();
    let requesters: std::collections::BTreeSet<_> = match owner {
        Some(owner) => [owner].into(),
        None => known
            .filter(|(_, actor)| actor["role"] == "requester")
            .filter_map(|(_, actor)| actor["principal"].as_str())
            .collect(),
    };
    let mut found = vec![];
    for principal in requesters {
        let entry = t.get("submission", &hash(&(principal, key)))?;
        let request = entry["receipt"]["request_id"].as_str();
        found.extend(
            request
                .filter(|r| id.is_none_or(|id| id == *r))
                .map(str::to_owned),
        );
    }
    Ok(Some(found))
}

/// One line about a request. A requester does not learn on which node it runs.
pub(super) fn summary(r: &Value, turn: Option<&str>, role: &str) -> Value {
    let handling = kernel::handling::shown(r, false);
    let next = if r["status"] == "queued" {
        &r["scheduled_for"]
    } else {
        &r["saga_next"]["due"]
    };
    let mut line = json!({"request_id":r["id"],"owner":r["owner"],"service":r["service"],
        "version":r["version"],"status":r["status"],"revision":r["revision"],
        "created_at":r["created_at"],"since":r["progress_at"],"responsible":turn,
        "code":handling["code"],"message":handling["message"],"retrying":handling["retrying"],
        "operation":handling["operation"],"attempts":r["deferrals"],"next_attempt_at":next,
        "disputed":r["tx_discrepancy"] == true || r["posting_conflict"].is_string()});
    if role == "admin" {
        line["node"] = r["node"].clone();
    }
    line
}
