use super::*;

/// The same GLM family uses distinct credential and transport routes under
/// different Harnesses. A provider replay id only identifies a call on its route.
#[test]
fn packed_agent_providers_match_the_frozen_route_and_isolate_replays() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    drop(SqliteStore::open(&root).unwrap());
    let conn = Connection::open(root.join("project.sqlite3")).unwrap();
    conn.execute(
        "INSERT INTO projects VALUES ('p','p','/fixture','local',1,1,NULL,NULL)",
        [],
    )
    .unwrap();
    let mut state = ProjectState::default();
    seed_factory_configuration(&mut state);
    for kind in ["opencode", "pi"] {
        let mut cap = state
            .configuration("builtin-devdesk-capability-administrator:3")
            .unwrap()
            .source();
        cap.identity = format!("meter.cap-{kind}");
        cap.revision = 1;
        cap.refs
            .insert("model_ref".into(), json!("builtin-model-glm-5-3-flash:1"));
        cap.refs.insert(
            "harness_ref".into(),
            json!(format!("builtin-harness-{kind}-managed:2")),
        );
        cap.refs.insert("tools".into(), json!([]));
        let mut agent = state
            .configuration("builtin-devdesk-agent-administrator:3")
            .unwrap()
            .source();
        agent.identity = format!("meter.role-{kind}");
        conn.execute(
            r#"INSERT INTO source_definitions VALUES (?1,1,'agent',?1,'"project:p"','{}','{}')"#,
            [&agent.identity],
        )
        .unwrap();
        agent.revision = 1;
        agent.refs.insert(
            "capability_ref".into(),
            json!(format!("{}:1", cap.identity)),
        );
        state
            .governance
            .extend([cap.into_record().unwrap(), agent.into_record().unwrap()]);
    }
    let catalog = ConfigurationCatalogSnapshot::new(state, 1, false).unwrap();
    for (ordinal, (id, kind)) in [("s1", "opencode"), ("s2", "pi"), ("s3", "opencode")]
        .into_iter()
        .enumerate()
    {
        let agent = format!("meter.role-{kind}:1");
        let configuration = if id == "s3" {
            // Old expanded sessions and packed sessions on the same route
            // must still recognize a duplicate event.
            json!({"agent_revision_id":agent,"model_provider":"opencode-zai-coding-cn"})
        } else {
            json!({"$source":"agent_execution","agent_ref":agent})
        };
        let runtime = json!({"$source":"runtime_binding","agent_configuration":configuration});
        conn.execute(
            "INSERT INTO sessions(id,owner_id,agent,harness,sandbox,origin,project_id,runtime_binding,scope)
                 VALUES (?1,'p',?2,'fixture','fixture','external','p',?3,'project')",
            params![id,agent,runtime.to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO turns(id,project_id,session_id,client_message_id,input,input_digest,status,consumed,started,finished,revision)
                VALUES (?1,'p',?1,?1,'fixture','hash','completed',1,10,90,1)",
            [id],
        ).unwrap();
        conn.execute(
            r#"INSERT INTO conversation_events(id,session_id,turn_id,sequence,deduplication_key,kind,time,provider_item,content)
                VALUES (?1,?1,?1,1,?1,'usage',?2,'opencode:usage:test-collision',
                '{"last":{"inputTokens":15,"cachedInputTokens":3,"cacheWriteInputTokens":2,"outputTokens":5,"totalTokens":20}}')"#,
            params![id,50+ordinal],
        ).unwrap();
    }
    let query = json!({"project_id":"p","view":"usage"});
    let ledger = page(&conn, &catalog, "query.sessions", &query, 10).unwrap();
    let turns = &ledger["turns"];
    assert_eq!(turns[0]["provider"], "opencode-zai-coding-cn");
    assert_eq!(turns[1]["provider"], "pi-zai-coding-cn");
    assert_eq!(turns[2]["provider"], turns[0]["provider"]);
    assert_eq!(
        turns[0]["model_revision_id"],
        "builtin-model-glm-5-3-flash:1"
    );
    assert_eq!(ledger["scope_totals"]["known_tokens"], 40);
    assert_eq!(turns[0]["totals"]["known_tokens"], 20);
    assert_eq!(turns[0]["totals"]["cached_input_tokens"], 3);
    assert_eq!(turns[0]["session_round"], 1);
    assert_eq!(turns[2]["totals"]["known_tokens"], 0);
    assert_eq!(turns[2]["totals"]["unknown_usage_turns"], 1);
    assert_eq!(ledger["scope_totals"]["observed_calls"], 2);
    assert_eq!(turns[2]["calls"][0]["valid"], false);
}
