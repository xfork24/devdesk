//! The workspace summary counts owners from remembered step facts; the counts must be those of
//! the step rows at every moment.
use super::*;
use crate::execution_read::activity_counts;

const PROJECT: &str = "project";

fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(include_str!("../../../../sql/project/schema.sql"))
        .unwrap();
    conn.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    conn
}

/// Writes one workflow, its header and its single step, all at the revision `hash`.
fn write(conn: &Connection, id: &str, root: &str, owner: &str, step: &Value, hash: &str) {
    let parent = (id != root).then_some("parent-step");
    let scalars = json!({"status":"running","project_id":PROJECT,"owner_id":owner,
        "root_instance_id":root,"parent_execution_id":parent});
    let mut data = scalars.clone();
    data["steps"] = json!([step]);
    conn.execute(
        "INSERT INTO governance_records(id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at)
         VALUES(?1,'workflow_instance',?2,'{}',?1,1,?3,'{}',?4,0,1,0)
         ON CONFLICT(id) DO UPDATE SET data=excluded.data,content_hash=excluded.content_hash",
        [id, owner, hash, &data.to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO workflow_display_headers(instance_id,record) VALUES(?1,?2)",
        [id, &json!({"content_hash":hash,"data":scalars}).to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO workflow_display_steps(instance_id,execution_id,data,step_revision) VALUES(?1,?2,?3,1)",
        [id, &format!("{id}-step"), &step.to_string()],
    )
    .unwrap();
}

#[test]
fn owner_activity_counts_each_owner_once_and_follows_commits() {
    let conn = database();
    let memo = StepFactsMemo::default();
    let step = |status: &str| json!({"id":"s","status":status});
    let counts = || activity_counts(&conn, PROJECT, &memo).unwrap();
    assert_eq!(counts(), (0, 0, 0));

    let waits = json!({"id":"s","status":"running","provider_wait":{"state":"waiting"}});
    write(&conn, "one", "one", "alice", &waits, "1");
    write(&conn, "child", "one", "someone", &step("failed"), "1");
    write(&conn, "two", "two", "alice", &step("running"), "1");
    write(
        &conn,
        "three",
        "three",
        "bob",
        &step("waiting_confirmation"),
        "1",
    );
    write(&conn, "four", "four", "carol", &step("queued"), "1");
    // A child counts for the owner of its root, and an owner counts once per state.
    assert_eq!(counts(), (1, 1, 1));
    assert_eq!(counts(), (1, 1, 1));

    write(&conn, "three", "three", "bob", &step("waiting_input"), "2");
    write(&conn, "four", "four", "carol", &step("running"), "2");
    assert_eq!(counts(), (2, 0, 2));

    // The record moved on without its header: the rows are read again although it is unchanged.
    write(&conn, "four", "four", "carol", &step("queued"), "3");
    conn.execute(
        "UPDATE workflow_display_headers SET record=json_set(record,'$.content_hash','2') WHERE instance_id='four'",
        [],
    )
    .unwrap();
    assert_eq!(counts(), (1, 0, 2));

    conn.execute(
        "UPDATE workflow_display_headers SET record=json_set(record,'$.data.status','completed') WHERE instance_id IN ('one','two')",
        [],
    )
    .unwrap();
    assert_eq!(counts(), (0, 0, 1));
}
