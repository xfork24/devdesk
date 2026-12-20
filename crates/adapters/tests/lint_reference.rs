//! A long step result can be submitted by reference to a value the same
//! session validated with spec.lint; nothing else resolves.
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
use devdesk_adapters::{FileArtifacts, SqliteStore};
use devdesk_core::extension_runtime::{remember_linted, resolve_linted_outputs};
use devdesk_core::*;
use devdesk_domain::*;
use serde_json::json;
use std::sync::Arc;

#[test]
fn an_output_port_resolves_only_to_a_value_this_session_linted() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(
        Arc::new(SqliteStore::open_fixture(dir.path()).unwrap()),
        Arc::new(FileArtifacts::new(dir.path().into())),
        runtime::adapters(),
    );
    engine.bootstrap().unwrap();
    let value = json!({"contract":{"version":2},"open":[]});
    let digest = configuration_hash(&value);
    let arguments = json!({"delivery_ref":"pkg.definition:4","value":value});
    let invalid = json!({"value_digest":digest,"structure_valid":false});
    remember_linted(&engine, "s1", &arguments, &invalid).unwrap();
    let reference = json!({"status":"completed","summary":"s","outputs":{"result":{"spec_lint_digest":digest}}});
    assert!(resolve_linted_outputs(&engine, "s1", &mut reference.clone()).is_err());

    let valid = json!({"value_digest":digest,"structure_valid":true});
    remember_linted(&engine, "s1", &arguments, &valid).unwrap();
    let mut output = reference.clone();
    resolve_linted_outputs(&engine, "s1", &mut output).unwrap();
    assert_eq!(output["outputs"]["result"], value);

    let error = resolve_linted_outputs(&engine, "s2", &mut reference.clone()).unwrap_err();
    assert_eq!(error.code, "output_invalid");

    let mut inline = json!({"outputs":{"result":{"spec_lint_digest":digest,"other":1}}});
    resolve_linted_outputs(&engine, "s1", &mut inline).unwrap();
    assert_eq!(inline["outputs"]["result"]["other"], 1);
}
