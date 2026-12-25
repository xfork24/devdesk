//! A data set initialised by an older kernel is opened by a newer one.
use devdesk_adapters::{
    FileArtifacts, GlobalStore, noop_execution_adapters, permission_profiles::permission_contract,
};
use devdesk_core::{CatalogStore, Engine, resolve_configuration_defaults};
use devdesk_domain::{PermissionTargetKind, active_permission_binding, permission_target};
use std::{path::Path, sync::Arc};

const TOOL: &str = "builtin-tool-workflow-decision-accept:1";
const SANDBOX: &str = "builtin-sandbox-docker:4";
const OLDER_SANDBOX: &str = "builtin-sandbox-docker:3";

fn open(root: &Path) -> Arc<GlobalStore> {
    let global = Arc::new(GlobalStore::open(root).unwrap());
    let engine = Engine::new(
        global.clone(),
        Arc::new(FileArtifacts::new(root.into())),
        noop_execution_adapters(root).unwrap(),
    );
    engine.bootstrap().unwrap();
    engine
        .ensure_default_permissions(&permission_contract)
        .unwrap();
    global
}

/// Leave the data set as a kernel without this tool would have written it.
fn forget(root: &Path, identity: &str) {
    let db = rusqlite::Connection::open(root.join("global.sqlite3")).unwrap();
    db.execute_batch(
        "DROP TRIGGER IF EXISTS source_no_delete;
         DROP TRIGGER IF EXISTS governance_no_delete;",
    )
    .unwrap();
    let removed = db
        .execute(
            "DELETE FROM source_definitions WHERE identity=?1",
            [identity],
        )
        .unwrap();
    assert_eq!(removed, 1, "the fixture must remove the stored source");
    db.execute(
        "DELETE FROM governance_records WHERE type='template_catalog_member' AND instr(definition_id, ?1)>0",
        [identity],
    )
    .unwrap();
}

#[test]
fn opening_an_older_data_set_publishes_kernel_tools_added_since() {
    let root = tempfile::tempdir().unwrap();
    let first = open(root.path());
    let before = first.configuration_snapshot().unwrap();
    assert!(before.state.configuration(TOOL).is_ok());
    let count = before.state.governance.len();
    drop(before);
    drop(first);
    forget(root.path(), "builtin-tool-workflow-decision-accept");

    let upgraded = open(root.path()).configuration_snapshot().unwrap();

    assert!(upgraded.state.configuration(TOOL).is_ok());
    assert_eq!(upgraded.state.governance.len(), count);
}

/// Leave the data set as a kernel whose newest sandbox was the previous revision wrote it.
fn age_sandbox(root: &Path) {
    let db = rusqlite::Connection::open(root.join("global.sqlite3")).unwrap();
    db.execute_batch(
        "DROP TRIGGER IF EXISTS governance_no_delete;
         DROP TRIGGER IF EXISTS governance_identity_update;
         DROP TRIGGER IF EXISTS governance_immutable_update;
         DELETE FROM governance_records WHERE type IN ('permission_binding','permission_assignment');",
    )
    .unwrap();
    let aged = db
        .execute(
            "UPDATE source_definitions SET revision=3 WHERE reference=?1",
            [SANDBOX],
        )
        .unwrap();
    assert_eq!(aged, 1, "the fixture must age the stored source");
    db.execute(
        "UPDATE governance_records SET definition_id=replace(definition_id,?1,?2), data=replace(data,?1,?2)
         WHERE type IN ('template_catalog_member','template_catalog_state')",
        [SANDBOX, OLDER_SANDBOX],
    )
    .unwrap();
}

/// Engineering tools and package defaults name the sandbox by exact revision, and a
/// project resolves the permissions of that revision before it shows its settings.
#[test]
fn opening_an_older_data_set_publishes_the_sandbox_packages_name() {
    let root = tempfile::tempdir().unwrap();
    drop(open(root.path()));
    age_sandbox(root.path());

    let upgraded = open(root.path()).configuration_snapshot().unwrap();
    let state = upgraded.state.as_ref();

    assert!(state.configuration(OLDER_SANDBOX).is_ok(), "history stays");
    let target = permission_target(state, PermissionTargetKind::Sandbox, SANDBOX).unwrap();
    assert!(active_permission_binding(state, &target).is_some());
    let defaults =
        resolve_configuration_defaults(state, &serde_json::json!({"sandbox_ref": SANDBOX}), None);
    assert_eq!(defaults["sandbox_ref"], SANDBOX);
}

/// The capabilities of a newer kernel arrive with the model they name. Without it every agent
/// on them would fail, although the pages list the agent.
#[test]
fn opening_an_older_data_set_publishes_the_model_a_new_capability_names() {
    let root = tempfile::tempdir().unwrap();
    let count = open(root.path())
        .configuration_snapshot()
        .unwrap()
        .state
        .governance
        .len();
    forget(root.path(), "builtin-model-gpt-6-3-astra-high");
    forget(root.path(), "builtin-capability-agent-improvement");

    let upgraded = open(root.path()).configuration_snapshot().unwrap();

    let state = &upgraded.state;
    assert_eq!(state.governance.len(), count);
    let named = state
        .governance
        .iter()
        .filter(|row| row.r#type == "capability")
        .map(|row| (row, row.refs["model_ref"].as_str().unwrap()))
        .collect::<Vec<_>>();
    assert!(
        named
            .iter()
            .any(|(_, model)| model.starts_with("builtin-model-gpt-6-3-astra-high:"))
    );
    for (capability, model) in named {
        assert!(state.configuration(model).is_ok(), "{}", capability.id);
    }
}
