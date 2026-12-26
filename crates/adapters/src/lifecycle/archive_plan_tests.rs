//! Finished work is read through `UNION ALL` views over an archive that keeps
//! every provider poll. A join that does not name its record type, or a
//! correlated event lookup, materializes all of it before finding one row.
use rusqlite::{Connection, types::Null};

const TABLES: [(&str, &str, &str); 5] = [
    (
        "governance_records",
        "id TEXT PRIMARY KEY,type,definition_id,version,name,revision,created_at,owner_project,immutable,refs,data",
        "type,definition_id,version",
    ),
    ("events", "id INTEGER PRIMARY KEY,target,time", "target,id"),
    (
        "sessions",
        "id TEXT PRIMARY KEY,project_id,scope,owner_id,agent,harness,external_session,runtime_binding",
        "project_id",
    ),
    (
        "turns",
        "id TEXT PRIMARY KEY,session_id,project_id,status,started,finished,external_turn",
        "session_id,id",
    ),
    (
        "workflow_display_steps",
        "id TEXT PRIMARY KEY,instance_id,execution_id,data",
        "instance_id,execution_id",
    ),
];

fn archived_views() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "ATTACH ':memory:' AS feature_read;
         CREATE TABLE main.source_definitions(reference TEXT PRIMARY KEY,refs);",
    )
    .unwrap();
    for (table, columns, index) in TABLES {
        let names = columns
            .split(',')
            .map(|column| column.split(' ').next().unwrap())
            .collect::<Vec<_>>()
            .join(",");
        conn.execute_batch(&format!(
            "CREATE TABLE main.{table}({columns});
             CREATE TABLE feature_read.{table}(_source_order,{columns});
             CREATE INDEX main.hot_{table}_key ON {table}({index});
             CREATE INDEX feature_read.cold_{table}_key ON {table}({index});
             CREATE TEMP VIEW {table} AS SELECT 1000000000+rowid AS rowid,{names} FROM main.{table} AS hot_{table}
               UNION ALL SELECT _source_order,{names} FROM feature_read.{table} AS cold_{table}
               WHERE NOT EXISTS(SELECT 1 FROM main.{table} AS h WHERE h.id=cold_{table}.id)"
        ))
        .unwrap();
    }
    conn
}

/// The two tables that grow with every poll. The rest hold a few rows per turn.
fn full_reads(conn: &Connection, sql: &str) -> Vec<String> {
    let mut query = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    let bound = vec![Null; query.parameter_count()];
    query
        .query_map(rusqlite::params_from_iter(bound), |row| {
            row.get::<_, String>(3)
        })
        .unwrap()
        .map(|step| step.unwrap())
        .filter(|step| {
            ["governance_records", "events"].iter().any(|table| {
                step.starts_with(&format!("SCAN hot_{table}"))
                    || step.starts_with(&format!("SCAN cold_{table}"))
            })
        })
        .collect()
}

#[test]
fn the_worklist_does_not_read_the_whole_archive() {
    let conn = archived_views();
    for sql in [
        crate::operational_reads::operations::ROOTS,
        crate::operational_reads::operations::improvement::COUNTS,
        crate::operational_reads::operations::improvement::EXECUTIONS,
        crate::operational_reads::operations::LAST_EVENT,
    ] {
        assert_eq!(full_reads(&conn, sql), Vec::<String>::new(), "{sql}");
    }
}

#[test]
fn turn_accounting_does_not_read_the_whole_archive() {
    let conn = archived_views();
    let reads = full_reads(&conn, crate::conversation_queries::model_usage::TURNS);
    assert_eq!(reads, Vec::<String>::new());
}

#[test]
fn history_pages_keep_integer_keys_across_the_archive_view() {
    use crate::{ConfigurationCatalogSnapshot, connection_pool::ConnectionPool, operational_reads};
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.sqlite3");
    let db = Connection::open(&path).unwrap();
    // feature_projection builds the archive without declared column types.
    db.execute_batch(
        "CREATE TABLE live(id INTEGER PRIMARY KEY,target,kind,detail,time);
         CREATE TABLE archived(id PRIMARY KEY,target,kind,detail,time);
         INSERT INTO live VALUES(42,'work','changed','live',20);
         INSERT INTO archived VALUES(41,'work','changed','cold',10);
         CREATE VIEW events AS SELECT * FROM live UNION ALL SELECT * FROM archived;",
    )
    .unwrap();
    let pool = ConnectionPool::read_only(&path).unwrap();
    let catalog = ConfigurationCatalogSnapshot::new(Default::default(), 0, false).unwrap();
    for params in [
        json!({"view":"summary","limit":2}),
        json!({"target":"work","event_id":41}),
    ] {
        let page =
            operational_reads::read(&pool, &catalog, None, "query.history", &params).unwrap();
        let events = page["events"].as_array().unwrap();
        if params.get("limit").is_some() {
            assert_eq!(events[0]["detail"], "live");
            assert_eq!(events.len(), 2);
        } else {
            assert_eq!(events.len(), 1);
        }
        let event = events.last().unwrap();
        assert_eq!(event["id"], 41);
        assert_eq!(event["detail"], "cold");
    }
}
