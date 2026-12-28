//! Ordinary imports of an identity and revision are idempotent only for identical content.
#[path = "../../../tests/support/runtime.rs"]
mod runtime;

use devdesk_adapters::{FileArtifacts, SqliteStore, integrations::NativeTools};
use devdesk_core::{Command, Engine};
use devdesk_domain::{ConfigurationRecord, References, Scope, SourceDefinition};
use serde_json::json;
use std::sync::Arc;

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn spec(identity: &str, revision: u64, body: &str) -> ConfigurationRecord {
    SourceDefinition {
        r#type: "spec".into(),
        identity: identity.into(),
        revision,
        name: format!("{identity} spec"),
        scope: Scope::global(),
        refs: References::new(),
        data: json!({
            "schema_version": 3,
            "body": body,
            "checks": [{
                "key": "present",
                "name": "Present",
                "instructions": "Must be present.",
                "evidence_required": true
            }]
        }),
    }
    .into_record()
    .unwrap()
}

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let project_id = id();
    let store = Arc::new(SqliteStore::open_project(dir.path(), &project_id).unwrap());
    let engine = Engine::new(
        store,
        Arc::new(FileArtifacts::new(dir.path().into())),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(NativeTools::new(dir.path()).unwrap()));
    engine.bootstrap().unwrap();
    engine
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({ "title": "Source revision identity" }),
            },
        )
        .unwrap();
    (dir, engine)
}

#[test]
fn readopting_identical_sources_with_several_revisions_succeeds() {
    let (_dir, engine) = engine();
    let first = spec("test-spec", 1, "# one\n");
    let second = spec("test-spec", 2, "# two\n");
    engine
        .adopt_domain_sources(std::slice::from_ref(&first))
        .unwrap();
    engine
        .adopt_domain_sources(&[first.clone(), second.clone()])
        .unwrap();
    // The project now holds two revisions of one identity; the same package
    // must still be adoptable any number of times.
    engine
        .adopt_domain_sources(&[first.clone(), second.clone()])
        .unwrap();
    engine.adopt_domain_sources(&[second]).unwrap();
}

#[test]
fn readopting_the_same_revision_with_different_content_is_refused() {
    let (_dir, engine) = engine();
    let original = spec("test-spec", 1, "# original\n");
    engine
        .adopt_domain_sources(std::slice::from_ref(&original))
        .unwrap();
    let error = engine
        .adopt_domain_sources(&[spec("test-spec", 1, "# edited without a bump\n")])
        .unwrap_err();
    assert_eq!(error.code, "source_revision_conflict");
    engine
        .adopt_domain_sources(&[original, spec("test-spec", 2, "# edited\n")])
        .unwrap();
}

#[test]
fn a_collision_on_either_revision_rejects_the_whole_import() {
    let (_dir, engine) = engine();
    let original = [
        spec("test-spec", 1, "# one\n"),
        spec("test-spec", 2, "# two\n"),
    ];
    engine.adopt_domain_sources(&original).unwrap();
    for revision in [1, 2] {
        let error = engine
            .adopt_domain_sources(&[
                spec("test-spec", 3, "# must not leak\n"),
                spec("test-spec", revision, "# conflicting edit\n"),
            ])
            .unwrap_err();
        assert_eq!(error.code, "source_revision_conflict");
    }
    // A partial write would conflict with this distinct body for revision 3.
    engine.adopt_domain_sources(&original).unwrap();
    engine
        .adopt_domain_sources(&[spec("test-spec", 3, "# three\n")])
        .unwrap();
}
