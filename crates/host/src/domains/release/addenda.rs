//! Clarifications and hold-out scenarios collected while a signed definition
//! is being delivered, numbered in the order they arose. They explain signed
//! clauses and add no rule. The implementer and the reviewer read the same
//! numbered text, so nobody relays it.
use super::*;
use devdesk_core::workflow_delegation as ledger;

fn key(proof: &str) -> String {
    format!("addenda:{}", configuration_hash(&proof))
}

fn stored(engine: &Engine, proof: &str) -> Result<(u64, Vec<Value>)> {
    Ok(match engine.store.extension_state_get(NS, &key(proof))? {
        None => (0, Vec::new()),
        Some(row) => (
            row.revision,
            row.value
                .as_array()
                .ok_or_else(|| storage("判据附录损坏"))?
                .clone(),
        ),
    })
}

/// The questions a delegation asked and the answers it got, from its thread.
/// An answer that changes the signed requirements is a new signature instead.
fn answered(ticket: &Value) -> Vec<Value> {
    let messages = ticket["thread"]["messages"].as_array();
    let all = || messages.into_iter().flatten();
    all()
        .filter(|m| m["from"] == "source" && m["intent"] != "change_requirements")
        .filter_map(|answer| {
            let question = all()
                .find(|q| q["from"] == "target" && q["question_id"] == answer["question_id"])?;
            let chosen = question["body"]["options"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|o| !o["id"].is_null() && o["id"] == answer["body"]["choice"])
                .and_then(|o| o["label"].as_str());
            let text = answer["body"]["text"].as_str().unwrap_or_default();
            let reply = match chosen {
                Some(label) if text.trim().is_empty() || text == label => label.to_owned(),
                Some(label) => format!("{label}：{text}"),
                None => text.to_owned(),
            };
            Some(
                json!({"kind":"clarification","question":question["body"]["text"],"answer":reply,
                "request_revision":ticket["request"]["revision"],"at":answer["at"]}),
            )
        })
        .collect()
}

/// Number the entries in the order they arose. Entries are only ever added
/// with a later time, so a number keeps its text.
fn numbered(mut entries: Vec<Value>) -> Vec<Value> {
    entries.sort_by_key(|e| e["at"].as_u64().unwrap_or(0));
    for (index, entry) in entries.iter_mut().enumerate() {
        entry["version"] = json!(index + 1);
        if let Some(object) = entry.as_object_mut() {
            // The build that found it is an internal identifier.
            object.remove("build");
        }
    }
    entries
}

/// Every addendum of this signature so far: what earlier delegations of the
/// same root clarified and what hold-out runs found.
pub(super) fn collected(engine: &Engine, root: &str, proof: &str) -> Result<Vec<Value>> {
    let mut entries = stored(engine, proof)?.1;
    let latest = ledger::get(engine, &format!("root:{root}"))?
        .map(|row| row.value["latest_by_key"].clone())
        .unwrap_or_default();
    let project = engine.store.project_id().unwrap_or_default();
    for (request, entry) in latest.as_object().into_iter().flatten() {
        let Some(id) = entry["id"].as_str() else {
            continue;
        };
        let last = ledger::item(engine, &format!("out:{id}"))?.value;
        for revision in 1..=last["request"]["revision"].as_u64().unwrap_or(0) {
            let id = ledger::ticket_id(&project, root, request, revision);
            if let Some(row) = ledger::get(engine, &format!("out:{id}"))?
                && row.value["source_basis"]["confirmation_id"] == proof
            {
                entries.extend(answered(&row.value));
            }
        }
    }
    Ok(numbered(entries))
}

/// The addenda of one delegation as they stand now: what its criteria carried
/// when it was requested, then what was clarified while it ran.
pub(in crate::domains) fn current(ticket: &Value) -> Vec<Value> {
    let mut entries = ticket["source_basis"]["acceptance_criteria"]["addenda"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let next = entries.len();
    entries.extend(
        numbered(answered(ticket))
            .into_iter()
            .enumerate()
            .map(|(index, mut entry)| {
                entry["version"] = json!(next + index + 1);
                entry
            }),
    );
    entries
}

/// Record what a hold-out run found, once per build, and return its number.
pub(super) fn record(
    engine: &Engine,
    root: &str,
    proof: &str,
    build: &str,
    scenario: Value,
) -> Result<u64> {
    let (revision, mut entries) = stored(engine, proof)?;
    let at = match entries.iter().find(|e| e["build"] == build) {
        Some(known) => known["at"].clone(),
        None => {
            let mut entry = scenario;
            entry["build"] = json!(build);
            entry["at"] = json!(now());
            let at = entry["at"].clone();
            entries.push(entry);
            engine
                .store
                .extension_state_put(NS, &key(proof), Some(revision), &json!(entries))?;
            at
        }
    };
    collected(engine, root, proof)?
        .iter()
        .find(|e| e["kind"] == "holdout_scenario" && e["at"] == at)
        .and_then(|e| e["version"].as_u64())
        .ok_or_else(|| storage("判据附录没有保存"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;

    fn ticket(revision: u64, at: u64) -> Value {
        json!({"request":{"revision":revision},"source_basis":{"confirmation_id":"signed"},
            "thread":{"messages":[
                {"from":"target","question_id":"q","body":{"text":"单位按哪种？","options":[{"id":"k","label":"千克"}]},"at":at},
                {"from":"source","question_id":"q","intent":"supplement","body":{"text":"按清单抬头","choice":"k"},"at":at + 1},
                {"from":"target","question_id":"open","body":{"text":"还没答"},"at":at + 2}]}})
    }

    #[test]
    fn a_running_delegation_reads_its_stored_addenda_then_its_own_answers() {
        let mut t = ticket(2, 50);
        t["source_basis"]["acceptance_criteria"] =
            json!({"addenda":[{"version":1,"kind":"holdout_scenario"}]});
        let now = current(&t);
        assert_eq!(now.len(), 2);
        assert_eq!(
            (&now[1]["version"], &now[1]["answer"]),
            (&json!(2), &json!("千克：按清单抬头"))
        );
        // A changed requirement is signed again, not appended.
        t["thread"]["messages"][1]["intent"] = json!("change_requirements");
        assert_eq!(current(&t).len(), 1);
    }

    #[test]
    fn addenda_are_numbered_across_delegations_and_builds_and_never_renumbered() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let project = w
            .dispatch(
                "project.create",
                json!({"command_id":devdesk_core::id(),"payload":{"title":"addenda"}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let engine = w.project_engine(Some(&project)).unwrap();
        let put = |key: &str, value: Value| {
            let old = ledger::get(&engine, key).unwrap().map_or(0, |r| r.revision);
            engine
                .store
                .extension_state_put(ledger::NAMESPACE, key, Some(old), &value)
                .unwrap();
        };
        let id = |revision| ledger::ticket_id(&project, "flow", "demo", revision);
        put(&format!("out:{}", id(1)), ticket(1, 10));
        put("root:flow", json!({"latest_by_key":{"demo":{"id":id(1)}}}));
        let scenario = json!({"kind":"holdout_scenario","clause":"outputs","cases":[]});
        assert_eq!(
            record(&engine, "flow", "signed", "build-1", scenario.clone()).unwrap(),
            2
        );
        // Building the same step again finds the entry it already wrote.
        assert_eq!(
            record(&engine, "flow", "signed", "build-1", scenario).unwrap(),
            2
        );

        // The repair's own question comes after both.
        put(&format!("out:{}", id(2)), ticket(2, now() + 60_000));
        put("root:flow", json!({"latest_by_key":{"demo":{"id":id(2)}}}));
        let all = collected(&engine, "flow", "signed").unwrap();
        let shape: Vec<_> = all
            .iter()
            .map(|e| (e["version"].as_u64().unwrap(), e["kind"].as_str().unwrap()))
            .collect();
        assert_eq!(
            shape,
            [
                (1, "clarification"),
                (2, "holdout_scenario"),
                (3, "clarification")
            ]
        );
        assert!(!json!(all).to_string().contains("build-1"));
        // Another signature starts its own list.
        assert!(collected(&engine, "flow", "other").unwrap().is_empty());
    }
}
