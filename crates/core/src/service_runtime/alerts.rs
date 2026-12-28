//! When the state behind an alert begins and when it is over, so that somebody outside hears of
//! each of them once. Several Controls look at the same time and share the rows, and what one of
//! them does not see may be seen by another one.
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// A state has to last this long before anybody is told.
pub const CONFIRM_MS: u64 = 4_000;
/// How often a state that goes on is noted again.
pub const REFRESH_MS: u64 = 10_000;
/// A state that nobody has seen for this long is over.
pub const OVER_MS: u64 = 30_000;

/// What has to be written about one alert, and what has to be sent.
#[derive(Debug, PartialEq)]
pub struct Step {
    pub key: String,
    pub row: Value,
    pub notice: Option<Value>,
}

/// An alert about several things, such as nodes, has one state for each `subject`.
pub fn key(alert: &Value) -> String {
    let part = |name: &str| alert[name].as_str().unwrap_or_default();
    format!("{} {}", part("alert"), part("subject"))
        .trim_end()
        .to_owned()
}

fn at(row: &Value, field: &str) -> u64 {
    row[field].as_u64().unwrap_or(0)
}

fn notice(kind: &str, row: &Value) -> Value {
    let mut notice = row["last"].clone();
    notice["type"] = json!(kind);
    notice["started_at"] = row["started_at"].clone();
    if !row["ended_at"].is_null() {
        notice["ended_at"] = row["ended_at"].clone();
    }
    notice
}

fn seen(known: &Value, alert: &Value, now: u64) -> Option<(Value, Option<Value>)> {
    let lasting = known.is_object() && known["ended_at"].is_null();
    let told = known["told"] == true;
    // One that was seen only once, long ago, begins anew.
    if !lasting || !told && at(known, "seen_at") + OVER_MS <= now {
        let row = json!({"started_at":now,"seen_at":now,"told":false,"last":alert});
        return Some((row, None));
    }
    let mut row = known.clone();
    row["seen_at"] = json!(now);
    row["last"] = alert.clone();
    if !told && at(known, "started_at") + CONFIRM_MS <= now {
        row["told"] = json!(true);
        let notice = notice("alert.started", &row);
        return Some((row, Some(notice)));
    }
    (at(known, "seen_at") + REFRESH_MS <= now).then_some((row, None))
}

fn missing(known: &Value, now: u64) -> Option<(Value, Option<Value>)> {
    if !known["ended_at"].is_null() || at(known, "seen_at") + OVER_MS > now {
        return None;
    }
    let mut row = known.clone();
    row["ended_at"] = json!(now);
    let notice = (known["told"] == true).then(|| notice("alert.ended", &row));
    Some((row, notice))
}

/// `known`: the rows of the scope. `found`: the alerts one Control sees now.
pub fn track(known: &BTreeMap<String, Value>, found: &[Value], now: u64) -> Vec<Step> {
    let found: BTreeMap<_, _> = found.iter().map(|alert| (key(alert), alert)).collect();
    let step = |(key, change): (&String, Option<(Value, Option<Value>)>)| {
        let (row, notice) = change?;
        let key = key.clone();
        Some(Step { key, row, notice })
    };
    let active = found.iter().map(|(key, alert)| {
        let known = known.get(key).unwrap_or(&Value::Null);
        (key, seen(known, alert, now))
    });
    let gone = known
        .iter()
        .filter(|(key, _)| !found.contains_key(*key))
        .map(|(key, row)| (key, missing(row, now)));
    active.chain(gone).filter_map(step).collect()
}

/// Until the next attempt to deliver. Nobody gives up: the receiver may be down for days.
pub fn pause_ms(attempts: u64) -> u64 {
    (1_000u64 << attempts.saturating_sub(1).min(9)).min(300_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(reason: &str) -> Value {
        json!({"alert":"node_unusable","subject":"runtime-1","node":"runtime-1","reason":reason})
    }
    /// What two Controls that share the rows send while they look one after the other.
    fn run(looks: &[(u64, Option<&str>)]) -> Vec<(u64, String, Value)> {
        let mut rows = BTreeMap::new();
        let mut sent = vec![];
        for (now, reason) in looks {
            let found: Vec<_> = reason.iter().map(|reason| alert(reason)).collect();
            for step in track(&rows, &found, *now) {
                if let Some(notice) = step.notice {
                    let kind = notice["type"].as_str().unwrap().to_owned();
                    sent.push((*now, kind, notice));
                }
                rows.insert(step.key, step.row);
            }
        }
        sent
    }

    #[test]
    fn a_state_is_told_once_when_it_begins_and_once_when_it_is_over() {
        let mut looks: Vec<_> = (0..40)
            .map(|n| (100_000 + n * 2_500, Some("docker")))
            .collect();
        // The next to look does not see it any more.
        looks.extend((40..60).map(|n| (100_000 + n * 2_500, None)));
        let sent = run(&looks);
        let kinds: Vec<_> = sent.iter().map(|(_, kind, _)| kind.as_str()).collect();
        assert_eq!(kinds, ["alert.started", "alert.ended"]);
        assert_eq!(sent[0].0, 105_000);
        let (_, _, over) = &sent[1];
        assert_eq!(
            (&over["reason"], &over["started_at"]),
            (&json!("docker"), &json!(100_000))
        );
        assert!(over["ended_at"].as_u64().unwrap() <= 197_500 + OVER_MS + 2_500);
    }

    #[test]
    fn a_state_that_passes_at_once_or_comes_back_in_time_is_no_news() {
        assert!(run(&[(1_000, Some("x")), (6_000, None), (90_000, None)]).is_empty());
        // Seen twice, but with a long time between: these are two states.
        assert!(run(&[(1_000, Some("x")), (90_000, Some("x"))]).is_empty());
        let looks = [
            (1_000, Some("x")),
            (6_000, Some("x")),
            (9_000, None),
            (30_000, Some("x")),
        ];
        assert_eq!(run(&looks).len(), 1);
    }

    #[test]
    fn a_control_that_sees_less_does_not_end_what_another_one_sees() {
        let looks: Vec<_> = (0..60)
            .flat_map(|n| [(n * 5_000, Some("x")), (n * 5_000 + 100, None)])
            .collect();
        assert_eq!(run(&looks).len(), 1);
    }

    #[test]
    fn the_same_state_that_begins_again_is_told_again() {
        let looks = [
            (0, Some("x")),
            (5_000, Some("x")),
            (40_000, None),
            (41_000, Some("x")),
            (46_000, Some("x")),
        ];
        let sent = run(&looks);
        assert_eq!(sent.len(), 3);
        assert_ne!(sent[0].2["started_at"], sent[2].2["started_at"]);
    }

    #[test]
    fn an_attempt_waits_longer_each_time_and_never_ends() {
        assert_eq!(
            (pause_ms(1), pause_ms(3), pause_ms(5_000)),
            (1_000, 4_000, 300_000)
        );
    }
}
