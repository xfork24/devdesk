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
        let mut params = json!({"scope":"global","target":"global",
            "payload":{"agent":agent,"force_new":force_new}});
        workspace
            .authorize_domain_discussion(
                "software-development",
                epoch.unwrap(),
                "session.open",
                &mut params,
            )
            .unwrap();
        engine
            .open_prepared_session(
                &resources,
                Command {
                    command_id: id(),
                    target: Some("global".into()),
                    expected_revision: Some(0),
                    payload: params["payload"].take(),
                },
            )
            .unwrap()
    };
    let first = open(false);
    assert_eq!(open(false)["id"], first["id"]);
    let next = open(true);
    assert_ne!(first["id"], next["id"]);
    let mut request = json!({"scope":"global","workflow_session_id":first["id"]});
    workspace
        .authorize_domain_discussion(
            "software-development",
            epoch.unwrap(),
            "query.sessions",
            &mut request,
        )
        .unwrap();
    assert_eq!(request["agent"], agent);
    let sessions = workspace
        .global_conversation_dispatch("query.sessions", request, epoch, RequestOrigin::Fixture)
        .unwrap();
    assert_eq!(sessions["total"], 2);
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

#[cfg(feature = "builtin-engineering")]
#[test]
fn discussion_materials_are_bound_to_the_original_turn_and_reach_the_provider() {
    use devdesk_domain::MaterialRef;
    #[derive(Default)]
    struct Capture(Mutex<Vec<ports::TurnDispatch>>);
    impl ports::Harness for Capture {
        fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
            ports::Harness::open_session(&crate::test_runtime::IdleHarness, r)
        }
        fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
            self.0.lock().unwrap().push(r.clone());
            Ok(())
        }
        fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
            Ok(vec![])
        }
    }
    let root = tempfile::tempdir().unwrap();
    let capture = Arc::new(Capture::default());
    let mut adapters = crate::test_runtime::adapters();
    adapters.harness = capture.clone();
    adapters.set_service(Arc::new(ports::MaterialInspector(|e, _, p| {
        let batch: Vec<MaterialRef> = serde_json::from_value(p["materials"].clone()).unwrap();
        assert!((1..=8).contains(&batch.len()));
        let mut views = vec![];
        for file in batch {
            let text = String::from_utf8(e.read_material(&file)?).unwrap();
            if text == "unreadable" {
                return Err(devdesk_domain::err("invalid_params", "请重新上传")
                    .with_context("material.process", json!({"code":"invalid_material"})));
            }
            views.push(json!({"name":file.name,"sha256":file.sha256,"text":text}));
        }
        Ok(json!({"materials":views}))
    })));
    let w = Workspace::open_with_adapters(root.path(), adapters).unwrap();
    w.install_software_domain();
    let engine = w.initialize_global_discussion().unwrap();
    let epoch = w.domain_packages().unwrap().active_epoch().unwrap();
    let (catalog, _, _) = w.configuration_bundle(epoch).unwrap();
    let agent = default_configured_agent_id("analyst");
    engine
        .import_discussion_agent_revision(&catalog, &agent)
        .unwrap();
    let session = engine
        .open_prepared_session(
            &crate::test_runtime::ResourceFixture {
                store: engine.store.as_ref(),
            },
            Command {
                command_id: id(),
                target: Some("global".into()),
                expected_revision: Some(0),
                payload: json!({"agent":agent}),
            },
        )
        .unwrap();
    let sid = session["id"].as_str().unwrap();
    let facts = engine
        .query("query.session", &json!({"id":sid}), 1)
        .unwrap();
    let actor = RequestOrigin::Fixture.context(None).unwrap();
    let client = id();
    let send = |files: Value| {
        engine.execute_in_context(
            "conversation.send",
            Command {
                target: Some(sid.to_owned()),
                expected_revision: facts["session"]["revision"].as_u64(),
                command_id: id(),
                payload: json!({"input":"请核对","materials":files,"client_message_id":client}),
            },
            &actor,
        )
    };
    let other = engine
        .seal_material(
            GLOBAL_DISCUSSION_NAMESPACE,
            "sample.txt",
            "discussion:other",
            b"A",
        )
        .unwrap();
    assert!(send(json!([other])).is_err());
    let file = engine
        .seal_material(
            GLOBAL_DISCUSSION_NAMESPACE,
            "sample.txt",
            &format!("discussion:{sid}"),
            b"column A",
        )
        .unwrap();
    let mut files = vec![file];
    for i in 1..9 {
        files.push(
            engine
                .seal_material(
                    GLOBAL_DISCUSSION_NAMESPACE,
                    &format!("sample-{i}.txt"),
                    &format!("discussion:{sid}"),
                    if i == 1 { b"unreadable" } else { b"valid" },
                )
                .unwrap(),
        );
    }
    let turn = send(json!(files)).unwrap();
    assert!(send(json!([])).is_err());
    assert_eq!(send(json!(files)).unwrap()["id"], turn["id"]);
    let detail = engine
        .query("query.session", &json!({"id":sid}), 1)
        .unwrap();
    assert_eq!(detail["turns"][0]["materials"], json!(files));
    for _ in 0..8 {
        engine.tick(1).unwrap();
        if !capture.0.lock().unwrap().is_empty() {
            break;
        }
    }
    let dispatched = capture.0.lock().unwrap();
    assert_eq!(dispatched.len(), 1);
    assert_eq!(dispatched[0].turn.input, "请核对");
    let preview = dispatched[0].material_inspection.as_ref().unwrap();
    assert_eq!(preview["materials"], json!(files));
    assert_eq!(preview["inspection"][0]["text"], "column A");
    assert_eq!(preview["inspection"][1]["partial"], true);
    assert_eq!(preview["inspection"][1]["error"], "请重新上传");
    assert_eq!(preview["inspection"][8]["text"], "valid");
}
