//! What a service actually did, for the operator to hold against what it promises
//! (`slo` in the contract). Read from the request events, so it needs no counters
//! of its own. A purged request took its events with it and is not counted.
use super::*;

/// Requests of one service version in one project, accepted since `since`.
const ACCEPTED: &str = "SELECT id, status, json_extract(body,'$.interaction_mode') FROM requests \
    WHERE scope=?1 AND json_extract(body,'$.created_at')>=?2";
const EVENTS: &str = "SELECT json_extract(body,'$.type'), json_extract(body,'$.time_ms') \
    FROM events WHERE request=?1 ORDER BY seq";

#[derive(Default)]
struct Sample {
    completed: u64,
    failed: u64,
    cancelled: u64,
    open: u64,
    /// Milliseconds of each completed request: the whole time, and the part of it
    /// spent waiting for an answer.
    spent: Vec<(u64, u64)>,
}

/// From acceptance to completion, and how much of that an interaction was open.
fn timing(events: &[(String, u64)]) -> Option<(u64, u64)> {
    let start = events.first()?.1;
    let mut asked = None;
    let mut waiting = 0;
    for (kind, at) in events {
        match kind.as_str() {
            // A prompt that is reissued keeps the wait that already runs.
            "interaction.required" => asked = asked.or(Some(*at)),
            "interaction.resolved" | "interaction.closed" => {
                waiting += asked.take().map_or(0, |since| at.saturating_sub(since));
            }
            "request.completed" => {
                waiting += asked.take().map_or(0, |since| at.saturating_sub(since));
                return Some((at.saturating_sub(start), waiting));
            }
            _ => {}
        }
    }
    None
}

/// Nearest rank: the smallest value that covers `share` of the sorted sample.
fn percentile(sorted: &[u64], share: f64) -> Value {
    if sorted.is_empty() {
        return Value::Null;
    }
    let rank = (share * sorted.len() as f64).ceil() as usize;
    json!(sorted[rank.clamp(1, sorted.len()) - 1] as f64 / 1000.0)
}

impl Sample {
    fn report(&self) -> Value {
        let sorted = |part: fn(&(u64, u64)) -> u64| {
            let mut values: Vec<_> = self.spent.iter().map(part).collect();
            values.sort_unstable();
            values
        };
        let working = sorted(|(total, waiting)| total.saturating_sub(*waiting));
        let waiting = sorted(|(_, waiting)| *waiting);
        let finished = self.completed + self.failed;
        json!({
            "completed": self.completed, "failed": self.failed,
            "cancelled": self.cancelled, "open": self.open,
            "success_rate": (finished > 0).then(|| self.completed as f64 / finished as f64),
            "completion_p50": percentile(&working, 0.5),
            "completion_p95": percentile(&working, 0.95),
            "waiting_p50": percentile(&waiting, 0.5),
            "waiting_p95": percentile(&waiting, 0.95),
        })
    }
}

fn collect(tx: &Tx<'_>, scope: &str, since: u64, modes: &mut [(&str, Sample)]) -> Result<()> {
    let mut requests = tx.0.prepare(ACCEPTED).map_err(store::db_error)?;
    let rows = requests
        .query_map(rusqlite::params![scope, since], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(store::db_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(store::db_error)?;
    let mut events = tx.0.prepare(EVENTS).map_err(store::db_error)?;
    for (id, status, mode) in rows {
        let mode = mode.unwrap_or_else(|| "none".into());
        let spent = if status == "completed" {
            let seen = events
                .query_map([&id], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(store::db_error)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(store::db_error)?;
            timing(&seen)
        } else {
            None
        };
        for (_, sample) in modes.iter_mut().filter(|(name, _)| *name == mode) {
            match status.as_str() {
                "completed" => sample.completed += 1,
                "failed" => sample.failed += 1,
                "cancelled" => sample.cancelled += 1,
                _ => sample.open += 1,
            }
            sample.spent.extend(spent);
        }
    }
    Ok(())
}

/// The history of one service version over all `projects` that offer it, one
/// report for each way of calling it.
pub(crate) fn stats(
    w: &Workspace,
    projects: &[String],
    service: &str,
    version: u64,
    window_days: u64,
) -> Result<Value> {
    let since = now().saturating_sub(window_days.saturating_mul(86_400_000));
    let mut modes = [
        ("none", Sample::default()),
        ("interactive", Sample::default()),
    ];
    Ledger::open(w)?.snapshot(|tx| {
        for project in projects {
            let scope = scope(&json!({"project_id":project,"service":service,"version":version}))?;
            collect(tx, &scope, since, &mut modes)?;
        }
        Ok(())
    })?;
    let [(_, none), (_, interactive)] = modes;
    Ok(
        json!({"service":service,"version":version,"window_days":window_days,
        "modes":{"none":none.report(),"interactive":interactive.report()}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(kind: &str, seconds: u64) -> (String, u64) {
        (kind.into(), 1_000_000 + seconds * 1000)
    }

    #[test]
    fn waiting_for_an_answer_is_not_the_service_working() {
        let events = [
            at("request.accepted", 0),
            at("request.started", 2),
            at("interaction.required", 10),
            // Reissued after its time ran out: still one wait.
            at("interaction.required", 40),
            at("interaction.resolved", 70),
            at("interaction.required", 80),
            at("interaction.closed", 85),
            at("request.completed", 100),
            at("file.acknowledged", 5000),
        ];
        assert_eq!(timing(&events), Some((100_000, 65_000)));
        assert_eq!(timing(&events[..5]), None);
    }

    #[test]
    fn percentiles_take_a_value_that_occurred() {
        let sorted: Vec<u64> = (1..=20).map(|n| n * 1000).collect();
        assert_eq!(percentile(&sorted, 0.5), json!(10.0));
        assert_eq!(percentile(&sorted, 0.95), json!(19.0));
        assert_eq!(percentile(&[7000], 0.95), json!(7.0));
        assert_eq!(percentile(&[], 0.5), Value::Null);
    }

    #[test]
    fn each_way_of_calling_has_its_own_history_within_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let today = now();
        let mut n = 0;
        let mut add = |project: &str, mode: &str, status: &str, age_days: u64, seconds: u64| {
            n += 1;
            let start = today - age_days * 86_400_000;
            let scope =
                scope(&json!({"project_id":project,"service":"demo.report","version":1})).unwrap();
            let body = json!({"interaction_mode":mode,"created_at":start});
            let id = format!("r{n}");
            Ledger::open(&w)
                .unwrap()
                .write(|tx| {
                    tx.0.execute(
                        "INSERT INTO requests VALUES(?,?,?,?,?,?)",
                        rusqlite::params![id, scope, "me", status, start, body.to_string()],
                    )
                    .map_err(store::db_error)?;
                    for (seq, kind, time) in [
                        (1, "request.accepted", start),
                        (2, "request.completed", start + seconds * 1000),
                    ] {
                        let event = json!({"type":kind,"time_ms":time});
                        tx.0.execute(
                            "INSERT INTO events(request,seq,body) VALUES(?,?,?)",
                            rusqlite::params![id, seq, event.to_string()],
                        )
                        .map_err(store::db_error)?;
                    }
                    Ok(())
                })
                .unwrap();
        };
        for seconds in [10, 20, 30] {
            add("a", "none", "completed", 1, seconds);
        }
        add("b", "none", "failed", 1, 1);
        add("a", "none", "cancelled", 1, 1);
        add("a", "none", "running", 0, 1);
        add("a", "none", "completed", 40, 9999);
        add("other", "none", "completed", 1, 9999);
        let report = stats(&w, &["a".into(), "b".into()], "demo.report", 1, 30).unwrap();
        assert_eq!(
            report["modes"]["none"],
            json!({"completed":3,"failed":1,"cancelled":1,"open":1,"success_rate":0.75,
                "completion_p50":20.0,"completion_p95":30.0,"waiting_p50":0.0,"waiting_p95":0.0})
        );
        assert_eq!(report["modes"]["interactive"]["success_rate"], Value::Null);
        assert_eq!(report["modes"]["interactive"]["completed"], 0);
    }
}
