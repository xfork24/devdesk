//! Legacy workspace shape over bounded committed rows. Source and runtime
//! history bodies are loaded only by their explicit readers.
use crate::*;
use devdesk_core::read_models::ExecutionWorkspaceQuery;
pub(super) fn read(store: &SqliteStore, p: &Value) -> Result<Value> {
    let _span = performance::Span::new("read_model.workspace_metadata");
    crate::connection_pool::snapshot(|| {
        let project = store
            .project_id
            .as_deref()
            .ok_or_else(|| err("project_required", "工作台需要明确项目"))?;
        let mut selected = p.clone();
        for key in ["detail_pages", "task_id", "project_document_offset"] {
            if let Some(fields) = selected.as_object_mut() {
                fields.remove(key);
            }
        }
        if let Some(offset) = p["detail_pages"]["tasks"].as_u64() {
            selected["task_offset"] = json!(offset * 50);
        }
        let query = ExecutionWorkspaceQuery::parse(&selected)?;
        let conn = store
            .connection
            .scoped_read(crate::resource_commits::owners::ReadScope::Directory)?;
        conn.execute_batch("SAVEPOINT read_snapshot;")
            .map_err(crate::sqlite_storage)?;
        let mut result = json!(execution_read::workspace_on(&conn, project, &query)?);
        result["kind"] = json!("workspace_metadata");
        // Headers only. Bodies are read on disclosure through query.workflow_contexts.
        if let Some(owner) = query.feature_id.as_deref() {
            let page = p["detail_pages"]["contexts"].as_u64().unwrap_or(0);
            let mut stmt = conn.prepare_cached(
            "SELECT c.id, c.revision FROM contexts c
             WHERE c.owner_id=?1 AND EXISTS(
               SELECT 1 FROM governance_records g WHERE g.owner_project=?2 AND g.type='domain_entity'
               AND json_extract(json_extract(g.data,'$.payload'),'$.id')=?1)
             ORDER BY c.rowid DESC LIMIT 50 OFFSET ?3"
        ).map_err(crate::sqlite_storage)?;
            let headers = stmt.query_map(rusqlite::params![owner, project, page * 50], |row| {
            Ok(json!({"id":row.get::<_,String>(0)?, "revision":row.get::<_,u64>(1)?, "metadata_only":true}))
        }).map_err(crate::sqlite_storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(crate::sqlite_storage)?;
            if !headers.is_empty() {
                result["detail"]["contexts"] = json!(headers);
            }
        }
        let (running, waiting, blocked) =
            execution_read::activity_counts(&conn, project, store.connection.step_facts())?;
        result["summary"] = json!({"features":0,"tasks":0,"running":running,"waiting_confirmation":waiting,"blocked":blocked});
        for (kind, key) in [
            ("delivery_type", "delivery_types"),
            ("agent", "definitions"),
        ] {
            let mut rows = conn.prepare_cached("SELECT s.reference,s.name,s.revision,r.identity FROM source_definitions s LEFT JOIN source_definitions r ON r.reference=json_extract(s.refs,'$.role_ref') WHERE s.type=?1 AND NOT EXISTS(SELECT 1 FROM source_definitions n WHERE n.identity=s.identity AND n.revision>s.revision) ORDER BY s.name,s.reference LIMIT 100").map_err(crate::sqlite_storage)?;
            let values = rows.query_map([kind],|row| {
            Ok(if kind=="agent" {
                json!({"id":row.get::<_,String>(0)?,"name":row.get::<_,String>(1)?,"version":row.get::<_,u64>(2)?,"family":"agent","metadata_only":true,"agent_profile":{"role":row.get::<_,Option<String>>(3)?}})
            } else {
                json!({"id":row.get::<_,String>(0)?,"name":row.get::<_,String>(1)?,"type":kind,"metadata_only":true})
            })
        }).map_err(crate::sqlite_storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(crate::sqlite_storage)?;
            result[key] = json!(values);
        }
        use rusqlite::OptionalExtension;
        let saved = conn.query_row("SELECT reference FROM source_definitions WHERE type='project_configuration' AND scope=?1 ORDER BY revision DESC LIMIT 1",[serde_json::to_string(&Scope::project(project)).map_err(storage)?],|r|r.get::<_,String>(0)).optional().map_err(crate::sqlite_storage)?;
        // Source publication validates the exact immutable graph. This metadata
        // reports the saved selection; explicit configuration readers can recheck
        // current defaults without making ordinary workspace reads compile plans.
        result["configuration_ready"] = json!(saved.is_some());
        result["configuration_status"] = json!({"ready":saved.is_some(),"reference":saved,"validation":"saved_configuration","issues":if saved.is_some(){vec![]}else{vec!["请选择 Workflow 并配置角色 Agent"]}});
        conn.execute_batch("RELEASE read_snapshot;")
            .map_err(crate::sqlite_storage)?;
        drop(conn);
        result["projects"] = json!([result["active_project"]]);
        result["total_projects"] = json!(1);
        result["data_root"] = json!(store.root());
        result["execution_mode"] = json!("live");
        result["harnesses"] = json!([]);
        result["sandboxes"] = json!([]);
        Ok(result)
    })
}
