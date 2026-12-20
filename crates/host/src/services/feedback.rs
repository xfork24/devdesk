//! Feedback on a service request: the caller who made a request reports a
//! problem with it or asks for a change, and the report keeps exact references
//! to the request it is about (service version, package, status, input and
//! result digests, error). The operator's domain onboarding reads the reports
//! of a project, triages them and names the ones an adjustment answers
//! (`domain-onboarding.lifecycle` `feedback_ids`), so the adjustment, its
//! delegation and its deployment stay traceable to what the user reported.
use super::*;
use store::{Tx, db_error, decode};

/// What a report is about. `usage` and `data` are answered by the operator;
/// `defect`, `change` and `new` lead to an adjustment of the business.
pub(super) const CATEGORIES: &[&str] = &["usage", "data", "defect", "change", "new"];
const KIND: &str = "feedback";
const MAX_DESCRIPTION: usize = 4096;
const MAX_EXPECTED: usize = 2048;

fn invalid(message: impl Into<String>) -> devdesk_domain::Error {
    devdesk_domain::err("invalid_params", message)
}

/// The report, from the request it is about and the caller's words. Pure, so
/// what is recorded is exactly what was checked.
pub(super) fn record(r: &Value, subject: &Value, organization: &Value, p: &Value) -> Result<Value> {
    let category = p["category"].as_str().unwrap_or_default();
    if !CATEGORIES.contains(&category) {
        return Err(invalid(format!(
            "反馈类别必须是 {} 之一",
            CATEGORIES.join("、")
        )));
    }
    let description = p["description"].as_str().unwrap_or_default().trim();
    if description.is_empty() || description.chars().count() > MAX_DESCRIPTION {
        return Err(invalid(format!(
            "反馈描述必填，且不超过 {MAX_DESCRIPTION} 字"
        )));
    }
    let expected = p.get("expected").filter(|v| !v.is_null());
    if expected.is_some_and(|v| {
        v.as_str()
            .is_none_or(|s| s.trim().is_empty() || s.chars().count() > MAX_EXPECTED)
    }) {
        return Err(invalid(format!(
            "期望结果须为不超过 {MAX_EXPECTED} 字的文本"
        )));
    }
    let project = text(r, "project_id")?;
    let command = text(p, "command_id")?;
    let id = format!("{project}/{}", hash(&(text(r, "id")?, subject, command)));
    let digest = |value: &Value| (!value.is_null()).then(|| hash(value));
    Ok(json!({
        "id": id,
        "request_id": r["id"],
        "project_id": project,
        "service": r["service"],
        "version": r["version"],
        "digest": r["digest"],
        "organization": organization,
        "subject": subject,
        "category": category,
        "description": description,
        "expected": expected.and_then(Value::as_str).map(str::trim),
        "request": {
            "status": r["status"],
            "revision": r["revision"],
            "input_sha256": digest(&r["input"]),
            "result_sha256": digest(&r["result"]),
            "error": r["error"],
        },
        "command_id": command,
    }))
}

/// Keep a report on a request the caller may see. The same `command_id` from
/// the same caller returns the first report; a different report under it is
/// an idempotency conflict.
pub(super) fn submit(tx: &Tx<'_>, a: &Access, p: &Value) -> Result<Value> {
    let mut r = tx.load(text(p, "request_id")?)?;
    a.check(&r)?;
    a.requester()?;
    let mut report = record(&r, &json!(a.subject), &json!(a.organization), p)?;
    let id = text(&report, "id")?.to_owned();
    if let Some(old) = tx.get(KIND, &id)? {
        let comparable = |v: &Value| {
            let mut v = v.clone();
            if let Some(o) = v.as_object_mut() {
                o.remove("at");
                o.remove("request");
            }
            v
        };
        if comparable(&old) != comparable(&report) {
            return Err(devdesk_domain::err(
                "idempotency_conflict",
                "同一 command_id 已提交过不同的反馈",
            ));
        }
        return Ok(old);
    }
    report["at"] = json!(now());
    tx.put(KIND, &id, &report)?;
    tx.save(
        &mut r,
        "request.feedback",
        json!({"feedback_id": id, "category": report["category"]}),
    )?;
    Ok(report)
}

/// One report by its id (`<project>/<digest>`), for the operator.
pub(super) fn get(tx: &Tx<'_>, id: &str) -> Result<Option<Value>> {
    tx.get(KIND, id)
}

/// A project's reports, newest first, for the operator's triage.
pub(super) fn list(tx: &Tx<'_>, project: &str, limit: i64) -> Result<Vec<Value>> {
    // Keys are `<project>/<digest>`: the project's reports are the keys
    // from `<project>/` up to, not including, `<project>0` ('0' follows '/').
    let mut q =
        tx.0.prepare("SELECT v FROM entries WHERE kind=?1 AND k>=?2 AND k<?3")
            .map_err(db_error)?;
    let mut out: Vec<Value> = q
        .query_map(
            rusqlite::params![KIND, format!("{project}/"), format!("{project}0")],
            |row| row.get::<_, String>(0),
        )
        .map_err(db_error)?
        .map(|row| decode(row.map_err(db_error)?))
        .collect::<Result<_>>()?;
    out.sort_by(|a, b| b["at"].as_u64().cmp(&a["at"].as_u64()));
    out.truncate(limit.clamp(1, 200) as usize);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Value {
        json!({"id":"r1","project_id":"p","service":"demo.report","version":1,"digest":"d",
            "status":"completed","revision":7,"input":{"day":"d1"},"result":{"rows":[]}})
    }

    fn caller(owner: &str) -> Access {
        Access {
            organization: None,
            subject: owner.into(),
            owner: owner.into(),
            role: "requester".into(),
            scope: "s".into(),
            source: "demo".into(),
            local: false,
        }
    }

    /// Through the real ledger: a caller reports on its own request once per
    /// command, the request gets a `request.feedback` event, another caller
    /// cannot report on it, and the operator lists the project's reports.
    #[test]
    fn a_caller_reports_on_its_request_and_the_operator_lists_it() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut db = Ledger::open(&w)?;
        let mut r = json!({"id":"r1","project_id":"p","service":"demo.report","version":1,
            "digest":"d","source":"demo","scope":"s","organization":null,"status":"completed",
            "revision":0,"subject":"user","owner":"user","decisions":[],"files":[],"calls":[],
            "workflows":[],"input":{"day":"d1"},"result":{"rows":[]}});
        db.write(|tx| tx.save(&mut r, "request.completed", json!({})))?;
        let p = json!({"request_id":"r1","category":"defect","description":"桩号识别错误",
            "command_id":"c1"});
        let first = db.write(|tx| submit(tx, &caller("user"), &p))?;
        let again = db.write(|tx| submit(tx, &caller("user"), &p))?;
        assert_eq!(first, again);
        let mut changed = p.clone();
        changed["description"] = json!("别的问题");
        let conflict = db
            .write(|tx| submit(tx, &caller("user"), &changed))
            .unwrap_err();
        assert_eq!(conflict.code, "idempotency_conflict");
        assert!(db.write(|tx| submit(tx, &caller("stranger"), &p)).is_err());
        let events = db.read().events("r1", 0)?;
        let feedback: Vec<_> = events
            .iter()
            .filter(|e| e["type"] == "request.feedback")
            .collect();
        assert_eq!(feedback.len(), 1);
        assert_eq!(feedback[0]["detail"]["feedback_id"], first["id"]);
        let listed = list(&db.read(), "p", 10)?;
        assert_eq!(listed, vec![first.clone()]);
        assert!(list(&db.read(), "other", 10)?.is_empty());
        assert_eq!(get(&db.read(), text(&first, "id")?)?, Some(first));
        Ok(())
    }

    #[test]
    fn a_report_names_the_request_it_is_about_and_rejects_bad_input() {
        let p = json!({"category":"defect","description":" 桩号识别错误 ","expected":"桩号 12",
            "command_id":"c1"});
        let report = record(&request(), &json!("user"), &json!("org"), &p).unwrap();
        assert!(report["id"].as_str().unwrap().starts_with("p/"));
        assert_eq!(report["description"], "桩号识别错误");
        assert_eq!(
            report["request"]["input_sha256"],
            hash(&json!({"day":"d1"}))
        );
        assert!(report["request"]["error"].is_null());
        // The same caller and command name the same report; another caller does not.
        let again = record(&request(), &json!("user"), &json!("org"), &p).unwrap();
        let other = record(&request(), &json!("other"), &json!("org"), &p).unwrap();
        assert_eq!(report["id"], again["id"]);
        assert_ne!(report["id"], other["id"]);
        for (key, value) in [
            ("category", json!("praise")),
            ("description", json!("  ")),
            ("description", json!("x".repeat(MAX_DESCRIPTION + 1))),
            ("expected", json!("")),
        ] {
            let mut bad = p.clone();
            bad[key] = value;
            let error = record(&request(), &json!("user"), &json!("org"), &bad).unwrap_err();
            assert_eq!(error.code, "invalid_params", "{key}");
        }
    }
}
