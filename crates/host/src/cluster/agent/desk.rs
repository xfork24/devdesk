//! What an executor asks before it works and while it works, and what an operator sees of it.
//! Nothing here writes, and nothing shows the input of a request.
use super::*;
use devdesk_adapters::service_cluster::Caller;
use kernel::turn::{self, Standing};

/// As many rounds as `service.health` names. It counts the rest.
const NAMED: usize = 32;

/// The models a turn of this role may be given.
fn models(c: &Cluster, round: &Value) -> Value {
    let role = round["role"].as_str().unwrap_or_default();
    let candidates = &c.cfg["agent_providers"][role]["candidates"];
    match candidates.as_array().filter(|_| round["chosen"] == true) {
        Some(rows) => rows
            .iter()
            .filter(|row| row["authorized"] == true)
            .map(|row| row["model"].clone())
            .collect(),
        None => json!([round["binding"]["model"]]),
    }
}

/// `service.agent.waiting`: the rounds the caller may claim now, and when to look again if no
/// event comes before.
fn waiting(c: &Cluster, t: &mut Tx, a: &Value, p: &Value) -> Outcome<Value> {
    let limit = p["limit"].as_u64().unwrap_or(50).clamp(1, 200) as usize;
    let now = t.now;
    let mut items = vec![];
    let mut next: Option<u64> = None;
    let caller = Caller {
        principal: text(a, "principal")?,
        bindings: &c.cfg["agents"],
    };
    // Existing callers keep their previous full-queue wake time. An
    // executor pages by *examined* rounds, including those it cannot take.
    let paged = p["paged"] == true;
    let rows = if paged {
        let after = if p["after"].is_null() {
            None
        } else {
            Some((
                p["after"]["at"].as_i64().ok_or("invalid_cursor")?,
                text(&p["after"], "id")?,
            ))
        };
        t.round_page(caller, after, limit)?
    } else {
        t.rounds(Some(caller))?
    };
    let mut page = Value::Null;
    if paged
        && rows.len() == limit
        && let Some(last) = rows.last()
    {
        page = json!({"at":last["created_at"],"id":last["id"]});
    }
    for r in rows {
        let round = &r["round"];
        match turn::standing(round, now) {
            Standing::Open if items.len() < limit => items.push(json!({
                "request_id":r["id"],"round_id":round["id"],"role":round["role"],
                "turn":round["turn"],"models":models(c, round),"since":r["progress_at"]})),
            Standing::Until(at) => next = Some(next.map_or(at, |n| n.min(at))),
            _ => (),
        }
    }
    let mut response =
        json!({"items":items,"next_at":next,"at":now,"feed_cursor":t.feed_position()?});
    if paged {
        response["after"] = page;
    }
    Ok(response)
}

/// `service.agent.status`: whether a turn may go on.
fn status(c: &Cluster, t: &mut Tx, a: &Value, p: &Value) -> Outcome<Value> {
    let r = t.get("request", text(p, "request_id")?)?;
    let round = &r["round"];
    let held = round["actor"] == credential(a)
        && round["id"] == p["round_id"]
        && round["grant"] == hash(&text(p, "grant")?);
    let live = held
        && r["status"] == "waiting_agent"
        && round["generation"] == c.cfg["generation"]
        && round["until"].as_u64().is_some_and(|u| u > t.now)
        && c.cfg["agents"][text(round, "role").unwrap_or_default()] == round["binding"];
    Ok(json!({"live":live}))
}

pub(super) fn handle(c: &Cluster, a: &Value, method: &str, p: &Value) -> Outcome<Value> {
    checked(a["role"] == "agent", "denied")?;
    c.viewed(a, |t| match method {
        "service.agent.waiting" => waiting(c, t, a, p),
        _ => status(c, t, a, p),
    })
}

/// The part of `service.health` about agents.
pub(in crate::cluster) fn health(t: &mut Tx, health: &mut Value) -> Outcome<()> {
    let now = t.now;
    let (mut held, mut open, mut asking, mut oldest) = (0, 0, 0, 0);
    let (mut unresolved, mut set_back) = (vec![], vec![]);
    for r in t.rounds(None)? {
        let round = &r["round"];
        let about = |code: &Value| json!({"request_id":r["id"],"role":round["role"],"code":code});
        let back = &round["setback"];
        if back.is_object() {
            let mut row = about(&back["code"]);
            row["times"] = back["times"].clone();
            row["retry_at"] = back["retry_at"].clone();
            set_back.push(row);
        }
        match turn::standing(round, now) {
            Standing::Until(_) if round["grant"].is_string() => held += 1,
            Standing::Until(_) => (),
            Standing::Open => {
                open += 1;
                let since = r["progress_at"].as_u64().unwrap_or(now);
                oldest = oldest.max(now.saturating_sub(since));
            }
            Standing::Person if round["grant"].is_string() => {
                let why = turn::lost(round).err().map(|e| e.message);
                let mut row = about(&json!("agent_turn_unresolved"));
                row["message"] = json!(why);
                row["since"] = round["until"].clone();
                unresolved.push(row);
            }
            Standing::Person => asking += 1,
        }
    }
    // The rounds that have met an obstacle most often come first.
    let times = |row: &Value| row["times"].as_u64().unwrap_or(0);
    set_back.sort_by_key(|row| std::cmp::Reverse(times(row)));
    let alerts = health["alerts"].as_array_mut().ok_or("invalid_health")?;
    if !unresolved.is_empty() {
        alerts.push(json!("agent_turn_unresolved"));
    }
    if set_back.first().is_some_and(|row| times(row) > 2) {
        alerts.push(json!("agent_model_failing"));
    }
    let counts = (unresolved.len(), set_back.len());
    unresolved.truncate(NAMED);
    set_back.truncate(NAMED);
    health["agents"] = json!({"held":held,"waiting":open,"oldest_waiting_ms":oldest,
        "waiting_for_approval":asking,"unresolved":unresolved,"unresolved_total":counts.0,
        "set_back":set_back,"set_back_total":counts.1});
    Ok(())
}
