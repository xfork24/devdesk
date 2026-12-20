//! The delegating side writes the acceptance criteria of a package delivery
//! into the delegation contract, once, from the signed H1 definition (with the
//! public re-test examples already returned), when the delivery is requested.
//! They are stored with the request and never recomputed or changed. The
//! implementing side only reads the delegation contract
//! (`schemas/delegation-acceptance-criteria.schema.json`); it never sees H1.
//! Rules: `docs/design/service-package-acceptance.md`.
use serde_json::{Value, json};

fn count(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// The service fields the package must carry. Only what the contract signs is
/// stated: an empty list or an absent object is left out, so the developer has
/// nothing to copy that the SDK manifest would refuse (it refuses `[]`).
fn service_block(id: Value, version: Value, modes: &Value, schema: &Value) -> Value {
    let mut block = json!({"id": id, "version": version, "handler": "string", "internal": false,
        "modes": modes, "input_schema": schema["input_schema"], "output_schema": schema["output_schema"]});
    for list in ["materials", "dependencies"] {
        if schema[list]
            .as_array()
            .is_some_and(|items| !items.is_empty())
        {
            block[list] = schema[list].clone();
        }
    }
    // The interaction protocol: who is asked, with which actions, and what an
    // answer looks like. Test cases answer through it, so it is signed too.
    if schema["interactions"]
        .as_array()
        .is_some_and(|items| !items.is_empty())
    {
        block["interactions"] = schema["interactions"].clone();
    }
    for object in ["operations", "resources"] {
        if !schema[object].is_null() {
            block[object] = schema[object].clone();
        }
    }
    for limit in ["min_files", "max_files"] {
        if count(&schema[limit]) > 0 {
            block[limit] = json!(count(&schema[limit]));
        }
    }
    block
}

/// The criteria for the signed definition, or `None` when it signs no service.
pub(in crate::domains) fn state(h1: &Value) -> Option<Value> {
    let signed = h1.get("contract")?;
    let plan = &h1["verification"];
    let field = |name: &str| {
        if signed[name].is_null() {
            plan[name].clone()
        } else {
            signed[name].clone()
        }
    };
    let schema = &signed["service_schema"];
    let page = matches!(signed["frontend"].as_str(), Some("internal" | "workbench"));
    let mut out = json!({
        "package_id": h1["blueprint"]["domain"],
        "business": {"id": field("business_id"), "entry": if page { "required" } else { "none" }},
        "service": service_block(field("service"), field("version"), &signed["delivery_modes"], schema),
        "requires_rpc": signed["requires_rpc"].as_array().cloned().unwrap_or_default(),
    });
    if h1.get("extension").is_none() {
        out["first_package"] = json!({"businesses": 1, "has_ui": page});
    }
    // The acceptance tests: every signed case except the hold-out ones, which
    // stay with the delegating side and never decide whether a delivery is
    // accepted. The pilot audience is not part of a test.
    let mut tests = h1["verification"].clone();
    if tests["kind"] == "service" {
        if let Some(object) = tests.as_object_mut() {
            object.remove("pilot");
        }
        if let Some(cases) = tests["cases"].as_array_mut() {
            cases.retain(|case| case["kind"] != "holdout");
        }
        out["verification"] = tests;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tests_are_every_signed_case_but_the_hold_out_and_carry_no_pilot_audience() {
        let h1 = json!({"blueprint":{"domain":"demo"},
            "contract":{"service":"demo.s","version":1,"business_id":"b","frontend":"headless","delivery_modes":["none"]},
            "verification":{"kind":"service","service":"demo.s","version":1,"business_id":"b",
                "pilot":{"source":"customer","subject":"someone"},
                "cases":[{"kind":"positive","input":{},"expected":{}},{"kind":"negative","input":{},"expected":{},"reason":"拒绝"},
                    {"kind":"holdout","input":{"secret":1},"expected":{"answer":2}}]}});
        let stated = state(&h1).unwrap();
        let kinds: Vec<_> = stated["verification"]["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["kind"].clone())
            .collect();
        assert_eq!(kinds, vec![json!("positive"), json!("negative")]);
        assert!(stated["verification"].get("pilot").is_none());
        assert!(!stated.to_string().contains("secret"));
        // Nothing signed is stated as an empty list the SDK manifest would refuse.
        assert!(stated["service"].get("dependencies").is_none());
        assert!(stated["service"].get("materials").is_none());
    }
}
