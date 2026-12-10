use super::*;
#[cfg(feature = "builtin-engineering")]
#[test]
fn discussion_open_resolves_an_instance_from_the_agent_definition() {
    let root = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    workspace.install_software_domain();
    let engine = workspace.initialize_global_discussion().unwrap();
    let epoch = workspace.domain_packages().unwrap().active_epoch().unwrap();
    let (catalog, _, _) = workspace.configuration_bundle(epoch).unwrap();
    let agent = default_configured_agent_id("analyst");
    engine
        .import_discussion_agent_revision(&catalog, &agent)
        .unwrap();
    let resources = crate::test_runtime::ResourceFixture {
        store: engine.store.as_ref(),
    };
    let open = |force_new: bool| {
        engine
            .open_prepared_session(
                &resources,
                Command {
                    command_id: id(),
                    target: Some("global".into()),
                    expected_revision: Some(0),
                    payload: json!({"agent":agent,"force_new":force_new}),
                },
            )
            .unwrap()
    };
    let first = open(false);
    assert_eq!(open(false)["id"], first["id"]);
    let next = open(true);
    assert_ne!(first["id"], next["id"]);
    let before = engine
        .query("query.session", &json!({"id":first["id"]}), 1)
        .unwrap();
    let after = engine
        .query("query.session", &json!({"id":next["id"]}), 1)
        .unwrap();
    assert_eq!(before["session"]["agent"], agent);
    let instance = &before["agent_instance_id"];
    assert!(instance.is_string());
    assert_eq!(after["agent_instance_id"], *instance);
}

#[test]
fn dataset_discussions_are_separate_from_project_selection_and_require_an_unambiguous_scope() {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let empty = w
        .dispatch(
            "query.sessions",
            json!({"scope":"global","owner_id":"global"}),
        )
        .unwrap();
    assert_eq!(empty["total"], 0);
    assert!(w.project_engine(None).is_err());
    assert!(
        SqliteStore::read_global_discussion_snapshot(root.path())
            .unwrap()
            .projects
            .is_empty()
    );
    let project = w
        .dispatch(
            "project.create",
            json!({"command_id":id(),"payload":{"title":"Separate selection"}}),
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    w.dispatch("query.sessions", json!({"scope":"global"}))
        .unwrap();
    assert_eq!(
        w.project_engine(Some(&project)).unwrap().store.project_id(),
        Some(project.clone())
    );
    assert!(
        w.dispatch(
            "query.sessions",
            json!({"scope":"global","project_id":project})
        )
        .is_err()
    );
}
