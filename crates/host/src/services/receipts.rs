//! What a handler receives after a step that wrote or read business records.
//! Package tests replay such receipts without a Host, against the shapes in
//! `sdk/domain/lib/receipt-shapes.json`. The tests here and beside each other
//! source of a receipt hold the real ones to the same file.
use super::*;

/// A created item or a tracking record.
pub(super) fn entity(written: &Value) -> Value {
    json!({"entity_id":written["id"],"revision":written["revision"]})
}

pub(super) fn started(result: &Value, entity: &str) -> Value {
    json!({"execution_id":result["execution_id"],"entity_id":entity,"planning":result["planning"]})
}

/// The state under a key; revision 0 without data when nothing was written.
pub(super) fn state(key: &str, found: Option<&Value>) -> Value {
    match found {
        Some(found) => json!({"key":key,"revision":found["revision"],"data":found["data"]}),
        None => json!({"key":key,"revision":0,"data":null}),
    }
}

/// A missed compare-and-set needs a fresh read, not a replay of the stale
/// write. Only a handler that explicitly handles a conflict receives one.
pub(super) fn state_written(key: &str, effect: &Value, result: Result<Value>) -> Result<Value> {
    match result {
        Ok(written) => Ok(json!({"key":key,"revision":written["revision"]})),
        Err(e) if effect["on_conflict"] == "receipt" && e.code == "revision_conflict" => {
            Ok(json!({"key":key,"conflict":true}))
        }
        Err(e) => Err(e),
    }
}

/// Where a receipt differs from the shape package tests are held to. Unlike a
/// test fixture, a real receipt also carries every field listed in `always`.
#[cfg(test)]
pub(crate) fn misfits(group: &str, name: &str, receipt: &Value, always: &[&str]) -> Vec<String> {
    let shapes: Value = serde_json::from_str(include_str!(
        "../../../../sdk/domain/lib/receipt-shapes.json"
    ))
    .unwrap();
    let shape = &shapes[group][name];
    assert!(!shape.is_null(), "{group} {name} has no shape");
    let mut found = Vec::new();
    compare(&shapes["parts"], shape, receipt, "receipt", &mut found);
    found.extend(
        always
            .iter()
            .filter(|field| receipt.get(**field).is_none())
            .map(|field| format!("receipt has no {field}")),
    );
    found
}

#[cfg(test)]
fn compare(parts: &Value, shape: &Value, value: &Value, at: &str, found: &mut Vec<String>) {
    match shape {
        Value::String(name) if name.starts_with('#') => {
            compare(parts, &parts[&name[1..]], value, at, found);
        }
        Value::String(name) => {
            let kind = name.trim_end_matches('?');
            let fits = match kind {
                "any" => true,
                "text" => value.is_string(),
                "number" => value.is_number(),
                "boolean" => value.is_boolean(),
                "object" => value.is_object(),
                "null" => value.is_null(),
                other => panic!("unknown kind {other}"),
            };
            if !fits && !(kind != name && value.is_null()) {
                found.push(format!("{at} is not {name}: {value}"));
            }
        }
        Value::Array(items) => {
            let Some(values) = value.as_array() else {
                return found.push(format!("{at} is not a list"));
            };
            for (i, item) in values.iter().enumerate() {
                let shape = if items.len() > 1 {
                    &items[i]
                } else {
                    &items[0]
                };
                compare(parts, shape, item, &format!("{at}[{i}]"), found);
            }
        }
        Value::Object(fields) => {
            let Some(values) = value.as_object() else {
                return found.push(format!("{at} is not an object"));
            };
            for (key, item) in values {
                match fields.get(key).filter(|_| key != "$open") {
                    Some(shape) => compare(parts, shape, item, &format!("{at}.{key}"), found),
                    None if fields.contains_key("$open") => (),
                    None => found.push(format!("{at}.{key} is not in the shape")),
                }
            }
        }
        _ => panic!("invalid shape"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FITS: Vec<String> = Vec::new();

    #[test]
    fn business_receipts_have_the_shape_package_tests_are_held_to() {
        let written = json!({"id":"e","revision":1,"data":{"n":1},"type_ref":"p.item:1"});
        for name in ["intake", "track"] {
            let all = ["entity_id", "revision"];
            assert_eq!(misfits("business", name, &entity(&written), &all), FITS);
        }
        let run = json!({"execution_id":"x","planning":null,"owner_id":"e"});
        let all = ["execution_id", "entity_id", "planning"];
        assert_eq!(
            misfits("business", "start", &started(&run, "e"), &all),
            FITS
        );
        let all = ["key", "revision", "data"];
        for found in [None, Some(&written)] {
            assert_eq!(
                misfits("business", "state_get", &state("k", found), &all),
                FITS
            );
        }
        let effect = json!({"on_conflict":"receipt"});
        let conflict = || Err(err("revision_conflict", "write failed"));
        for result in [Ok(written.clone()), conflict()] {
            let receipt = state_written("k", &effect, result).unwrap();
            assert_eq!(misfits("business", "state_put", &receipt, &["key"]), FITS);
        }
        assert!(!misfits("business", "state_get", &json!({"value":1}), &all).is_empty());
    }

    #[test]
    fn conflict_receipts_are_opt_in_and_never_report_a_write() {
        let effect = json!({"on_conflict":"receipt"});
        let failed = |code| Err(err(code, "write failed"));
        assert_eq!(
            state_written("k", &effect, failed("revision_conflict")).unwrap(),
            json!({"key":"k","conflict":true})
        );
        assert!(state_written("k", &Value::Null, failed("revision_conflict")).is_err());
        for code in ["permission_denied", "storage_busy", "receipt_unknown"] {
            assert!(state_written("k", &effect, failed(code)).is_err());
        }
        assert_eq!(
            state_written("k", &effect, Ok(json!({"revision":3}))).unwrap(),
            json!({"key":"k","revision":3})
        );
    }

    #[test]
    fn a_file_and_a_call_have_the_shape_package_tests_are_held_to() -> Result<()> {
        let bytes = b"a";
        let sealed = MaterialRef {
            project_id: "p".into(),
            material_id: "m".into(),
            revision: 1,
            sha256: MaterialRef::digest(bytes),
            name: "a.txt".into(),
            size: 1,
            media_type: "text/plain".into(),
            purpose: "result".into(),
        };
        let file = requests::file(json!(sealed), "final")?;
        let all = ["file_id", "name", "sha256", "size"];
        assert_eq!(
            misfits("effects", "file", &runner::exposed(&file), &all),
            FITS
        );

        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut db = Ledger::open(&w)?;
        let request = |id: &str| {
            json!({"id":id,"scope":"svc","owner":"user","status":"completed","revision":0,"root_request_id":"a",
                "files":[],"calls":[],"decisions":[],"workflows":[]})
        };
        let (mut parent, mut child) = (request("a"), request("b"));
        child["parent_request_id"] = json!("a");
        child["call_id"] = json!("c");
        child["result"] = json!({"n":1});
        child["files"] = json!([file]);
        parent["calls"] = json!([{"call_id":"c","call_key":"k","call_revision":1,"child":"b"}]);
        let receipt = db.write(|tx| {
            tx.save(&mut parent, "request.started", json!({}))?;
            tx.save(&mut child, "request.completed", json!({}))?;
            let withdraw = json!({"kind":"cancel_call","call_key":"k","call_revision":1});
            calls::execute(tx, &w, &mut parent, &withdraw)
        })?;
        let all = [
            "call_key",
            "call_revision",
            "status",
            "revision",
            "result",
            "files",
        ];
        assert_eq!(misfits("effects", "call", &receipt, &all), FITS);
        assert_eq!(receipt["files"].as_array().unwrap().len(), 1);
        Ok(())
    }
}
