//! A data set initialised by an older kernel is opened by a newer one.
use devdesk_adapters::{FileArtifacts, GlobalStore, noop_execution_adapters};
use devdesk_core::{CatalogStore, Engine};
use std::{path::Path, sync::Arc};

const TOOL: &str = "builtin-tool-workflow-decision-accept:1";

fn open(root: &Path) -> Arc<GlobalStore> {
    let global = Arc::new(GlobalStore::open(root).unwrap());
    Engine::new(
        global.clone(),
        Arc::new(FileArtifacts::new(root.into())),
        noop_execution_adapters(root).unwrap(),
    )
    .bootstrap()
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
