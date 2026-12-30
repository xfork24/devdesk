//! Metadata pages and exact records in one project. No aggregate state restore.
use crate::{connection_pool::ConnectionPool, *};
use rusqlite::params;
const KINDS: &[&str] = &[
    "projects",
    "documents",
    "sessions",
    "contexts",
    "snapshots",
    "artifacts",
    "events",
    "turns",
    "conversation_events",
    "interactions",
    "proposals",
    "executions",
    "extension_operations",
    "extension_resources",
    "governance",
    "orchestration_leases",
    "orchestration_wakeups",
];
fn table(kind: &str) -> Result<&str> {
    require(
        KINDS.contains(&kind),
        format!(
            "未知项目记录类型 {kind}。kind 只能是 {}。流程、配置和平台凭证都在 governance 中，按具体类型筛选时用 kind=governance 并把类型写进 type",
            KINDS.join("、")
        ),
    )?;
    Ok(if kind == "governance" {
        "governance_records"
    } else {
        kind
    })
}

pub(super) fn scoped_extension_page(
    conn: &Connection,
    table: &str,
    extension: &str,
    project: &str,
    resource_type: Option<&str>,
    offset: u64,
    limit: u64,
) -> Result<Value> {
    require(
        offset <= 1_000_000 && (1..=100).contains(&limit),
        "原始记录分页超出预算",
    )?;
    let filter = if table == "extension_resources" {
        "extension_id=?1 AND project_id=?2 AND (?3 IS NULL OR resource_type=?3)"
    } else {
        "extension_id=?1 AND project_id=?2 AND ?3 IS NULL"
    };
    let mut rows = load_table_filtered_params::<Value>(
        conn,
        table,
        &format!(
            "rowid IN (SELECT rowid FROM {table} WHERE {filter} ORDER BY rowid DESC LIMIT ?4 OFFSET ?5)"
        ),
        &[&extension, &project, &resource_type, &limit, &offset],
    )?;
    rows.reverse();
    let total: u64 = conn
        .query_row(
            &format!("SELECT count(*) FROM {table} WHERE {filter}"),
            params![extension, project, resource_type],
            |row| row.get(0),
        )
        .map_err(storage)?;
    Ok(json!({"records": rows, "total": total}))
}
fn extension_records(table: &str) -> bool {
    matches!(table, "extension_operations" | "extension_resources")
}

fn metadata(conn: &Connection, kind: &str) -> Result<String> {
    let table = table(kind)?;
    let columns = columns(conn, table)?;
    let has = |key: &str| columns.iter().any(|(name, _)| name == key);
    let col = |key: &str| {
        if has(key) {
            format!("\"{key}\"")
        } else {
            "NULL".into()
        }
    };
    let identity = if extension_records(table) {
        "json_array(extension_id,project_id,id)"
    } else {
        "id"
    };
    Ok(format!(
        "SELECT {identity} AS id,{} AS type,coalesce({},{}) AS name,coalesce({},{}) AS revision,{} AS status,{} AS content_hash FROM {table}",
        col("type"),
        col("name"),
        col("title"),
        col("revision"),
        col("version"),
        if has("status") {
            col("status")
        } else if has("data") {
            "json_extract(data,'$.status')".into()
        } else {
            "NULL".into()
        },
        col("content_hash")
    ))
}
pub(super) fn read(
    pool: &ConnectionPool,
    catalog: &ConfigurationCatalogSnapshot,
    method: &str,
    p: &Value,
) -> Result<Value> {
    let conn = pool.read()?;
    conn.execute_batch("SAVEPOINT read_snapshot;")
        .map_err(storage)?;
    if configuration_cache::revision(&conn)? > catalog.revision {
        return Err(err("catalog_refresh_required", "项目读取需要当前源目录"));
    }
    let result = if method == "project.overview" {
        let projects = load_table::<Project>(&conn, "projects")?;
        require(projects.len() == 1, "项目资料需要唯一实际 Project")?;
        let mut counts = serde_json::Map::new();
        for kind in KINDS {
            let count: u64 = conn
                .query_row(&format!("SELECT count(*) FROM {}", table(kind)?), [], |r| {
                    r.get(0)
                })
                .map_err(storage)?;
            counts.insert(
                (*kind).into(),
                json!(
                    count
                        + if *kind == "governance" {
                            catalog
                                .state
                                .governance
                                .iter()
                                .filter(|r| r.is_definition())
                                .count() as u64
                        } else {
                            0
                        }
                ),
            );
        }
        json!({"project":projects[0],"counts":counts,"record_kinds":KINDS,"overview_only":true,"continuation":{"list":"project.records.list","read":"project.record.read","artifact":"project.artifact.read"},"snapshot_digest":configuration_hash(&counts)})
    } else {
        let kind = p["kind"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "需要记录类型"))?;
        let table = table(kind)?;
        if method == "project.record.read" {
            let id = p["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| err("invalid_params", "需要原记录 ID"))?;
            let raw = if kind == "governance" {
                catalog.record(id).map(|r| json!(r))
            } else {
                None
            };
            let raw = match raw {
                Some(raw) => raw,
                None => load_table_filtered_params::<Value>(
                    &conn,
                    table,
                    if extension_records(table) {
                        "json_array(extension_id,project_id,id)=?1"
                    } else {
                        "id=?1"
                    },
                    &[&id],
                )?
                .pop()
                .ok_or_else(|| err("not_found", "原项目记录不存在"))?,
            };
            // A project-reader tool is not a participant. Check the complete
            // record *before* applying a JSON pointer, including raw journals
            // and archived files that carry the same private discussion.
            let snapshot = kind == "artifacts"
                && raw["relative_path"]
                    .as_str()
                    .is_some_and(|v| v.contains("/snapshots/"));
            let sealed = raw["type"] == "sealed_command_intent";
            let private=conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM governance_records p WHERE p.type='agent_peer'
                 AND (instr(?1,p.definition_id)>0 OR
                      (?2 AND EXISTS(SELECT 1 FROM executions x WHERE x.session_id=p.definition_id AND x.protocol_artifact=?3))
                      OR ((?2 OR ?5) AND EXISTS(
                        SELECT 1 FROM conversation_events e WHERE e.session_id=p.definition_id AND
                        (e.artifact_id=?3 OR (?4 AND EXISTS(
                            SELECT 1 FROM governance_records g WHERE g.type='sealed_command_intent'
                            AND json_extract(g.data,'$.seals[0].artifact.id')=e.artifact_id
                            AND json_extract(g.data,'$.seals[1].artifact.id')=?3)))
                      ))))",params![if sealed{String::new()}else{raw.to_string()},kind=="artifacts",if sealed{raw["data"]["seals"][0]["artifact"]["id"].as_str().unwrap_or("")}else{id},snapshot,sealed],|r|r.get::<_,bool>(0)).map_err(storage)?;
            if private {
                return Err(err("permission_denied", "项目读取工具无权查看会话通信记录"));
            }
            // Formal task bodies use the authenticated original user ledger.
            let task = if matches!(
                raw["type"].as_str(),
                Some("configured_execution_task" | "archived_configured_execution_task")
            ) {
                Some(
                    raw["definition_id"]
                        .as_str()
                        .ok_or_else(|| err("storage", "原任务轮次缺失"))?
                        .to_owned(),
                )
            } else {
                None
            };
            let cursor = conn
                .query_row(crate::store_changes::CURSOR, [], |r| r.get::<_, u64>(0))
                .map_err(storage)?;
            conn.execute_batch("RELEASE read_snapshot;")
                .map_err(storage)?;
            drop(conn);
            let value = if let Some(turn) = task {
                let mut row = raw;
                row["data"] = workflow_details::task(
                    pool,
                    catalog,
                    catalog
                        .state
                        .projects
                        .first()
                        .ok_or_else(|| err("storage", "任务缺少项目"))?
                        .id
                        .as_str(),
                    &turn,
                )?
                .ok_or_else(|| err("not_found", "原任务缺失"))?["task"]
                    .clone();
                row
            } else {
                source_views::restore(&catalog.state, &raw)?
            };
            return Ok(json!({"record":value,"cursor":cursor}));
        }
        require(method == "project.records.list", "未知原生项目资料读取")?;
        let offset = p["offset"].as_u64().unwrap_or(0).min(1_000_000);
        let limit = p["limit"].as_u64().unwrap_or(32).clamp(1, 100);
        let family = p["type"].as_str();
        let search = p["search"].as_str();
        let supplied = p["snapshot_digest"].as_str();
        let seek = supplied.is_some_and(|s| s == "seek" || s.starts_with("seek:"));
        require(
            !seek || (offset == 0 && search.is_none() && family.is_none()),
            "游标分页支持无搜索和类型过滤的列表",
        )?;
        let mut sql = metadata(&conn, kind)?;
        if kind == "governance" {
            sql.push_str(" UNION ALL SELECT reference AS id,type,name,revision,NULL AS status,NULL AS content_hash FROM source_definitions");
        }
        let filter = "(?1 IS NULL OR type=?1) AND (?2 IS NULL OR instr(coalesce(name,'')||' '||CAST(id AS TEXT),?2)>0)";
        let clock = resource_commits::read_on(
            &conn,
            &[devdesk_core::concurrency::ResourceKey::new(
                "collection",
                format!("record-summary:{kind}"),
            )],
        )?
        .remove(0)
        .revision;
        let digest = configuration_hash(&(
            kind,
            clock,
            if kind == "governance" {
                catalog.revision
            } else {
                0
            },
            family,
            search,
        ));
        let seek_prefix = format!("seek:{digest}:");
        let after = if seek && supplied != Some("seek") {
            let id = supplied
                .and_then(|s| s.strip_prefix(&seek_prefix))
                .ok_or_else(|| err("invalid_params", "列表摘要已变化，请重新分页"))?;
            require(!id.is_empty() && id.len() <= 1024, "无效列表游标")?;
            id
        } else {
            ""
        };
        require(
            seek || supplied.is_none_or(|v| v == digest),
            "列表摘要已变化，请重新分页",
        )?;
        let total: Option<u64> = if seek {
            None
        } else {
            Some(
                conn.query_row(
                    &format!("SELECT count(*) FROM ({sql}) WHERE {filter}"),
                    params![family, search],
                    |r| r.get(0),
                )
                .map_err(storage)?,
            )
        };
        let selection = "json_object('id',id,'type',type,'name',name,'revision',revision,'status',status,'content_hash',content_hash)";
        let (listing, args) = if seek {
            let identity = if kind == "events" {
                SqlValue::Integer(if after.is_empty() {
                    0
                } else {
                    after.parse().map_err(storage)?
                })
            } else {
                SqlValue::Text(after.to_owned())
            };
            (
                format!("SELECT {selection} FROM ({sql}) WHERE id>?1 ORDER BY id LIMIT ?2"),
                vec![identity, SqlValue::Integer((limit + 1) as i64)],
            )
        } else {
            (
                format!(
                    "SELECT {selection} FROM ({sql}) WHERE {filter} ORDER BY CAST(id AS TEXT) LIMIT ?3 OFFSET ?4"
                ),
                vec![
                    family.map_or(SqlValue::Null, |s| SqlValue::Text(s.into())),
                    search.map_or(SqlValue::Null, |s| SqlValue::Text(s.into())),
                    SqlValue::Integer(limit as i64),
                    SqlValue::Integer(offset as i64),
                ],
            )
        };
        let mut q = conn.prepare_cached(&listing).map_err(storage)?;
        let mut rows = q
            .query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?
            .into_iter()
            .map(|s| serde_json::from_str::<Value>(&s).map_err(storage))
            .collect::<Result<Vec<_>>>()?;
        if kind == "governance" {
            for row in &mut rows {
                if let Some(source) = row["id"].as_str().and_then(|id| catalog.record(id)) {
                    row["content_hash"] = json!(source.content_hash);
                }
            }
        }
        let more = total.map_or(rows.len() > limit as usize, |n| offset + limit < n);
        rows.truncate(limit as usize);
        if seek {
            let next = more.then(|| {
                let id = &rows.last().unwrap()["id"];
                format!(
                    "{seek_prefix}{}",
                    id.as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| id.to_string())
                )
            });
            json!({"kind":kind,"records":rows,"next_cursor":next,"snapshot_digest":digest,"complete":!more})
        } else {
            json!({"kind":kind,"records":rows,"total":total,"offset":offset,"next_offset":more.then_some(offset+limit),"snapshot_digest":digest,"complete":!more})
        }
    };
    conn.execute_batch("RELEASE read_snapshot;")
        .map_err(storage)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_kind_lists_the_kinds_the_newest_tool_offers() {
        let refused = table("publication_strategy").unwrap_err();
        assert_eq!(refused.code, "blocked");
        assert!(refused.message.contains("publication_strategy"));
        assert!(KINDS.iter().all(|kind| refused.message.contains(kind)));
        let tool: Value = serde_json::from_str(include_str!(
            "../../../../kernel/core/tools/builtin-tool-project-records-list-v3.json"
        ))
        .unwrap();
        assert_eq!(
            tool["data"]["input_schema"]["properties"]["kind"]["enum"],
            json!(KINDS)
        );
    }

    #[test]
    fn seek_pages_keep_a_bounded_window_and_reject_a_stale_cursor() {
        let temp = tempfile::tempdir().unwrap();
        let store = SqliteStore::open(temp.path()).unwrap();
        let conn = Connection::open(temp.path().join("project.sqlite3")).unwrap();
        for id in [2u64, 9, 10] {
            conn.execute(
                "INSERT INTO events(id,target,kind,detail,time) VALUES(?1,'owner','test','',1)",
                [id],
            )
            .unwrap();
        }
        let page = |cursor: &str| {
            store.project_records(
                "project.records.list",
                &json!({"kind":"events","limit":2,"snapshot_digest":cursor}),
            )
        };
        let first = page("seek").unwrap();
        assert_eq!(first["records"][0]["id"], 2);
        assert_eq!(first["records"][1]["id"], 9);
        assert!(first.get("total").is_none());
        let cursor = first["next_cursor"].as_str().unwrap();
        let next = page(cursor).unwrap();
        assert_eq!(next["records"][0]["id"], 10);
        assert_eq!(next["complete"], true);
        conn.execute(
            "INSERT INTO events(target,kind,detail,time) VALUES('owner','test','',2)",
            [],
        )
        .unwrap();
        assert!(page(cursor).is_err());
    }
}
