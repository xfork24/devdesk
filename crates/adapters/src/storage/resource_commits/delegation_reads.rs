use super::*;

#[test]
fn delegation_wait_selects_the_latest_delivered_projection_in_its_own_turn() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE governance_records(
            id TEXT PRIMARY KEY, type TEXT NOT NULL, definition_id TEXT NOT NULL, data TEXT NOT NULL
        )",
    )
    .unwrap();
    let insert = |id: &str, owner: &str, turn: &str, ticket: &str, status: &str| {
        let call = json!({"turn_id":turn,"method":"query.workflow_delegation",
            "status":"succeeded","arguments":{"delegation_id":ticket}});
        let delivery = json!({"status":status});
        db.execute(
            "INSERT INTO governance_records VALUES(?1,'controller_tool_call',?2,?3)",
            rusqlite::params![id, owner, call.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO governance_records VALUES('controller-tool-reply:'||?1,'controller_tool_reply',?1,?2)",
            rusqlite::params![id, delivery.to_string()],
        ).unwrap();
    };
    let key = ResourceKey::new("controller_delegation_reads", json!(["m", "t"]).to_string());
    assert_eq!(current_revision(&db, &key).unwrap(), 0);
    insert("old", "m", "t", "a", "delivered");
    insert("second", "m", "t", "b", "delivered");
    let before = current_revision(&db, &key).unwrap();
    insert("latest", "m", "t", "a", "delivered");
    let now = current_revision(&db, &key).unwrap();
    assert!(now > before);
    insert("miss", "m", "t", "a", "worker_unavailable");
    insert("other", "neighbor", "t", "a", "delivered");
    insert("later", "m", "t2", "a", "delivered");
    // A project with archived work reads through a view that shifts row IDs
    // for display ordering. The witness still has to match the writer.
    db.execute_batch(
        "CREATE TEMP VIEW governance_records AS
            SELECT rowid+1000000000 AS rowid, * FROM main.governance_records",
    )
    .unwrap();
    let selected = snapshot(&db, &key).unwrap();
    assert_eq!(selected.revision, now);
    let rows = selected.value.unwrap();
    let rows = rows["items"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.contains(&json!({"id":"a","reply":"controller-tool-reply:latest"})));
    assert!(rows.contains(&json!({"id":"b","reply":"controller-tool-reply:second"})));
}
