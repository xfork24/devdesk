//! What people and processes decided and changed, in one form, and the one call that reads it. A
//! row is written in the transaction of what it tells about, so that neither exists alone.
use super::*;
use devdesk_adapters::service_cluster::Audits;

pub(super) const METHOD: &str = "service.audit";

/// What a row can be about. `refused` is written by `refusals`.
#[derive(Clone, Copy)]
pub(super) enum Kind {
    /// The service takes new requests, or does not.
    Admission,
    /// The rules in force and their proposals.
    Policy,
    Release,
    Access,
    Provider,
    /// An answer to a question of a request, an approval, and what an operator decides about one.
    Decision,
    /// A message that is sent again or given up.
    Delivery,
}
/// In the order of `Kind`.
const KINDS: [&str; 8] = [
    "admission",
    "policy",
    "release",
    "access",
    "provider",
    "decision",
    "delivery",
    "refused",
];
const KNOWN: [&str; 10] = [
    "project_id",
    "service",
    "version",
    "since",
    "until",
    "kind",
    "actor",
    "request_id",
    "cursor",
    "limit",
];
impl Kind {
    fn name(self) -> &'static str {
        KINDS[self as usize]
    }
}

/// `about`: `request_id`, `reason` and `detail`, where there is one. A detail holds names, digests
/// and numbers, never what a request or an answer says.
pub(super) fn note(
    t: &mut Tx,
    kind: Kind,
    action: &str,
    actor: &Value,
    about: Value,
) -> Outcome<()> {
    let mut row = json!({"at":t.now,"kind":kind.name(),"action":action,"actor":actor["principal"]});
    if !actor["role"].is_null() {
        row["role"] = actor["role"].clone();
    }
    for (name, value) in about.as_object().into_iter().flatten() {
        if !value.is_null() {
            row[name] = value.clone();
        }
    }
    t.put("audit", &id(), &row, None)
}

/// An answer to a question of a request. What the one who asked for the work says himself is no
/// decision about it.
pub(super) fn answer(t: &mut Tx, a: &Value, r: &Value, p: &Value) -> Outcome<()> {
    if a["role"] == "requester" {
        return Ok(());
    }
    let about = json!({"request_id":r["id"],"detail":{"interaction_id":p["interaction_id"],
        "answer_digest":hash(&p["answer"]), "question_digest": hash(&r["interaction"]),
        "revision": r["revision"], "release_digest":r["digest"]}});
    note(t, Kind::Decision, text(p, "action")?, a, about)
}

/// What a person did to an operation at a target. The steps of services and adapters are events.
pub(super) fn transaction(
    t: &mut Tx,
    a: &Value,
    request: &str,
    body: &Value,
    result: &Value,
) -> Outcome<()> {
    if !matches!(
        a["role"].as_str(),
        Some("admin" | "approver" | "compensator")
    ) {
        return Ok(());
    }
    let command = &body["command"];
    let action = match body["op"].as_str() {
        None | Some("command") => text(command, "kind")?,
        Some(op) => op,
    };
    let about = json!({"request_id":request,"reason":command["reason"],
        "detail":{"key":command["key"],"stage":result["stage"],"command_id":body["command_id"]}});
    note(t, Kind::Decision, action, a, about)
}

/// `at.key` of the last row of a page.
fn position(p: &Value) -> Outcome<Option<(i64, &str)>> {
    let Some(cursor) = p.get("cursor").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let parts = cursor.as_str().and_then(|text| text.split_once('.'));
    let parts = parts.and_then(|(at, key)| Some((at.parse().ok()?, key)));
    parts.map(Some).ok_or_else(|| "invalid_cursor".into())
}

fn asked(p: &Value) -> Outcome<Audits<'_>> {
    let fields = p.as_object().ok_or("invalid_params")?;
    // A misspelt condition must not look like an answer to it.
    checked(
        fields.keys().all(|key| KNOWN.contains(&key.as_str())),
        "invalid_params",
    )?;
    let time = |name: &str| match &p[name] {
        Value::Null => Ok(None),
        n => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("invalid_{name}")),
    };
    let word = |name: &str| match &p[name] {
        Value::Null => Ok(None),
        _ => text(p, name).map(Some),
    };
    let kind = word("kind")?;
    checked(
        kind.is_none_or(|kind| KINDS.contains(&kind)),
        "invalid_kind",
    )?;
    Ok(Audits {
        since: time("since")?,
        until: time("until")?,
        kind,
        actor: word("actor")?,
        request: word("request_id")?,
        before: position(p)?,
        limit: desk::size(p)? as i64,
    })
}

pub(super) fn handle(c: &Cluster, a: &Value, p: &Value) -> Outcome<Value> {
    checked(a["role"] == "admin", "denied")?;
    let mut asked = asked(p)?;
    let page = asked.limit as usize;
    asked.limit += 1;
    c.viewed(a, |t| {
        let rows = t.audits(&asked)?;
        let last = (rows.len() > page).then(|| &rows[page - 1]);
        let next = last.map(|(key, row)| format!("{}.{key}", row["at"]));
        let shown = |(key, row): &(String, Value)| {
            let mut row = row.clone();
            row["audit_id"] = json!(key);
            row
        };
        let items: Vec<_> = rows.iter().take(page).map(shown).collect();
        Ok(json!({"items":items,"next_cursor":next,"at":t.now}))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_that_cannot_be_understood_is_refused() {
        let with = |more: Value| {
            let mut p = json!({"project_id":"p","service":"s","version":1});
            let more = more.as_object().unwrap().clone();
            p.as_object_mut().unwrap().extend(more);
            asked(&p).err()
        };
        let whole = json!({"kind":"policy","since":1,"cursor":"12.key","limit":100});
        assert_eq!(with(whole), None);
        for (wrong, code) in [
            (json!({"principal":"x"}), "invalid_params"),
            (json!({"kind":"policies"}), "invalid_kind"),
            (json!({"since":"yesterday"}), "invalid_since"),
            (json!({"cursor":"key"}), "invalid_cursor"),
            (json!({"limit":0}), "invalid_limit"),
            (json!({"actor":""}), "invalid_actor"),
        ] {
            assert_eq!(with(wrong).as_deref(), Some(code));
        }
        assert_eq!(Kind::Delivery.name(), "delivery");
        assert_eq!(Kind::Admission.name(), "admission");
    }
}
