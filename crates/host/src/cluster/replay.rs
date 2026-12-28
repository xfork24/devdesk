//! `preflight --replay FILE`: decides a recorded request once more and compares it with history.
//! Reads that file and nothing else: no configuration, database, object store or package.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use devdesk_adapters::domain_packages::signature::ed25519_verify;
use devdesk_domain::MaterialRef;

/// `key`: whose signature the archive of a removed request has to carry.
pub(super) fn offline(path: &str, key: Option<&str>) -> Outcome<()> {
    let raw = std::fs::read(path).map_err(|_| "checkpoint_io")?;
    let given = serde_json::from_slice(&raw).map_err(|_| "invalid_checkpoint")?;
    let (report, result) = told(given, key)?;
    println!("{report}");
    result
}

fn told(given: Value, key: Option<&str>) -> Outcome<(Value, Outcome<()>)> {
    if given["contract"].is_object() {
        return Ok((alone(&given)?, Ok(())));
    }
    let (events, signer) = events(given, key)?;
    let mut report = kernel::replay::history(&events).map_err(|e| e.code)?;
    if !signer.is_null() {
        report["signed_by"] = signer;
        report["trusted"] = json!(key.is_some());
    }
    let result = match report["result"].as_str() {
        Some("equal") => Ok(()),
        Some("not_comparable") => Err("replay_not_comparable".into()),
        _ => Err("replay_differs".into()),
    };
    Ok((report, result))
}

/// One checkpoint shows whether its facts are intact and what follows from them, not how the
/// request got there.
fn alone(row: &Value) -> Outcome<Value> {
    let verdict =
        kernel::decision::replay(row, &row["receipt"], &row["interaction"], &row["files"])
            .map_err(|e| e.code)?;
    Ok(
        json!({"verdict":verdict,"step":row["step"],"request_id":row["id"],
        "result":"facts_only"}),
    )
}

/// The events in any form in which a deployment gives them away: the archived document, the
/// answers of `service.archive`, or the rows of `runtime_events`.
fn events(given: Value, key: Option<&str>) -> Outcome<(Vec<Value>, Value)> {
    let parts = match given {
        Value::Array(parts) => parts,
        one => vec![one],
    };
    let first = parts.first().ok_or("invalid_checkpoint")?;
    if first["content_base64"].is_string() {
        return archived(&parts, key);
    }
    checked(key.is_none(), "unsigned_archive")?;
    let events = match first["events"].as_array() {
        Some(events) => events.clone(),
        None => stored(&parts)?,
    };
    Ok((events, Value::Null))
}

/// The answers of `service.archive`, one for each segment. What a statement of the retention says
/// about the request has to be about these bytes.
fn archived(parts: &[Value], key: Option<&str>) -> Outcome<(Vec<Value>, Value)> {
    let entry = &parts[0];
    let mut bytes = Vec::new();
    for part in parts {
        let content = part["content_base64"].as_str().ok_or("invalid_archive")?;
        checked(part["sha256"] == entry["sha256"], "archive_differs")?;
        bytes.extend(STANDARD.decode(content).map_err(|_| "invalid_archive")?);
    }
    let digest = MaterialRef::digest(&bytes);
    checked(entry["sha256"] == digest.as_str(), "archive_differs")?;
    let document: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_archive")?;
    let events = document["events"].as_array().ok_or("invalid_archive")?;
    let signer = signed(&entry["compacted"], entry, events.len(), key)?;
    Ok((events.clone(), signer))
}

/// Who signed that this document replaces the request. Null while the request is still whole.
fn signed(gone: &Value, entry: &Value, events: usize, key: Option<&str>) -> Outcome<Value> {
    let Some(statement) = gone["statement"].as_str() else {
        checked(key.is_none(), "unsigned_archive")?;
        return Ok(Value::Null);
    };
    let said: Value = serde_json::from_str(statement).map_err(|_| "invalid_archive")?;
    checked(
        said["archive"] == entry["sha256"]
            && said["request"] == entry["id"]
            && said["events"] == events,
        "statement_differs",
    )?;
    checked(key.is_none_or(|key| said["key"] == key), "untrusted_key")?;
    let bytes = |v: &Value| STANDARD.decode(v.as_str().unwrap_or_default()).ok();
    let signer = bytes(&said["key"]).and_then(|v| v.try_into().ok());
    let proof = bytes(&gone["signature"]).and_then(|v| v.try_into().ok());
    let good = matches!((signer, proof), (Some(signer), Some(proof))
        if ed25519_verify(&signer, statement.as_bytes(), &proof));
    checked(good, "invalid_signature")?;
    Ok(said["key"].clone())
}

/// Rows of the table. A checkpoint with a `base` is a change against that event, which is whole.
fn stored(rows: &[Value]) -> Outcome<Vec<Value>> {
    let whole = |row: &Value| -> Outcome<Value> {
        if row["base"].is_null() {
            return Ok(row["checkpoint"].clone());
        }
        let base = rows.iter().find(|r| r["revision"] == row["base"]);
        let base = base.filter(|r| r["base"].is_null()).ok_or("missing_fact")?;
        Ok(applied(&base["checkpoint"], &row["checkpoint"]))
    };
    rows.iter()
        .map(|row| {
            // The view already joined the change.
            let mut event = match row["event"].is_object() {
                true => row["event"].clone(),
                false => row.clone(),
            };
            event["checkpoint"] = whole(row)?;
            Ok(event)
        })
        .collect()
}

/// `runtime_apply` of the schema: `s` set, `u` unset, `d` changed inside.
fn applied(old: &Value, change: &Value) -> Value {
    let gone = |key: &str| {
        let unset = change["u"].as_array().into_iter().flatten();
        unset.into_iter().any(|item| item == key)
    };
    let mut new: serde_json::Map<_, _> = old.as_object().cloned().unwrap_or_default();
    new.retain(|key, _| !gone(key));
    for (key, value) in change["s"].as_object().into_iter().flatten() {
        new.insert(key.clone(), value.clone());
    }
    for (key, inner) in change["d"].as_object().into_iter().flatten() {
        let value = applied(new.get(key).unwrap_or(&Value::Null), inner);
        new.insert(key.clone(), value);
    }
    Value::Object(new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use devdesk_adapters::service_cluster::Seal;

    fn accepted() -> Value {
        json!({"revision":1,"type":"request.accepted","status":"queued","step":0,
            "checkpoint":{"id":"r","revision":1,"status":"queued","step":0,"a":{"b":1,"c":2},"x":1}})
    }

    fn row(revision: u64, checkpoint: Value, base: Value) -> Value {
        json!({"revision":revision,"base":base,"checkpoint":checkpoint,
            "event":{"revision":revision,"type":"request.started","status":"running","step":0}})
    }

    #[test]
    fn a_stored_change_becomes_the_whole_checkpoint_again() {
        let first = json!({"revision":1,"base":null,"event":{"revision":1,"type":"request.accepted",
            "status":"queued","step":0},"checkpoint":accepted()["checkpoint"]});
        let change = json!({"s":{"revision":2,"status":"running"},"u":["x"],
            "d":{"a":{"s":{"c":3},"u":["b"],"d":{}}}});
        let found = stored(&[first.clone(), row(2, change.clone(), json!(1))]).unwrap();
        let expected = json!({"id":"r","revision":2,"status":"running","step":0,"a":{"c":3}});
        assert_eq!(found[1]["checkpoint"], expected);
        let report = told(json!([first, row(2, change.clone(), json!(1))]), None).unwrap();
        assert_eq!(report.0["result"], "equal", "{}", report.0);
        assert_eq!(
            stored(&[row(2, change, json!(1))]).unwrap_err(),
            "missing_fact"
        );
    }

    #[test]
    fn a_signed_archive_is_read_only_when_its_statement_is_about_it() {
        let seal = Seal::new(&STANDARD.encode([7; 32])).unwrap();
        let bytes = json!({"request_id":"r","events":[accepted()]}).to_string();
        let digest = MaterialRef::digest(bytes.as_bytes());
        let said = json!({"archive":digest,"request":"r","events":1,"key":seal.public_key()});
        let statement = said.to_string();
        let entry = json!({"id":"r","sha256":digest,"content_base64":STANDARD.encode(&bytes),
            "compacted":{"statement":statement,"signature":seal.sign(&statement)}});
        let key = seal.public_key();
        let read = |entry: &Value, key: Option<&str>| told(entry.clone(), key);
        let (report, result) = read(&entry, Some(&key)).unwrap();
        assert_eq!((&report["trusted"], result), (&json!(true), Ok(())));
        assert_eq!(read(&entry, None).unwrap().0["trusted"], false);
        assert_eq!(read(&entry, Some("other")).unwrap_err(), "untrusted_key");
        let changed = |path: &str, value: Value| {
            let mut other = entry.clone();
            *other.pointer_mut(path).unwrap() = value;
            read(&other, Some(&key)).unwrap_err()
        };
        let forged = statement.replace("\"events\":1", "\"events\":2");
        assert_eq!(
            changed("/compacted/statement", json!(forged)),
            "statement_differs"
        );
        let other = seal.sign("something else");
        assert_eq!(
            changed("/compacted/signature", json!(other)),
            "invalid_signature"
        );
        assert_eq!(
            changed("/content_base64", json!(STANDARD.encode("{}"))),
            "archive_differs"
        );
        assert_eq!(changed("/compacted", Value::Null), "unsigned_archive");
        let plain = json!({"request_id":"r","events":[accepted()]});
        assert_eq!(read(&plain, Some(&key)).unwrap_err(), "unsigned_archive");
        assert!(read(&plain, None).unwrap().0.get("signed_by").is_none());
    }
}
