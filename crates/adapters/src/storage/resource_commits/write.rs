use super::*;

#[derive(Clone)]
pub(super) struct SqlWrite {
    pub(super) sql: String,
    pub(super) values: Vec<SqlValue>,
    /// Set when `sql` selects the patched record of this workflow instance instead of
    /// writing it; `write_instance` then writes it together with its digest.
    pub(super) instance: Option<String>,
}

/// A collision can also be a harmless import of the same immutable source.
/// Compare decoded JSON (older catalogs may use a different field order).
pub(super) fn check_source_replay(conn: &Connection, value: &Value) -> Result<()> {
    let source: SourceDefinition = serde_json::from_value(value.clone()).map_err(storage)?;
    let stored=conn.query_row(
        "SELECT type,name,scope,refs,data FROM source_definitions WHERE identity=? AND revision=?",
        rusqlite::params![source.identity,source.revision],
        |row|Ok([row.get::<_,String>(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?])
    ).map_err(storage)?;
    if stored[0] != source.r#type
        || stored[1] != source.name
        || serde_json::from_str::<Value>(&stored[2]).map_err(storage)? != json!(source.scope)
        || serde_json::from_str::<Value>(&stored[3]).map_err(storage)? != json!(source.refs)
        || serde_json::from_str::<Value>(&stored[4]).map_err(storage)? != source.data
    {
        return Err(err(
            "source_revision_conflict",
            format!(
                "{}:{} 内容已冻结，请发布新修订",
                source.identity, source.revision
            ),
        ));
    }
    Ok(())
}

/// A patch of one workflow instance: the SQL expression for its new `data` and the
/// condition under which the patch applies.
fn instance_patch(
    instance: String,
    data: &str,
    condition: &str,
    values: Vec<SqlValue>,
) -> SqlWrite {
    SqlWrite {
        sql: format!("SELECT refs,{data} FROM governance_records WHERE {condition}"),
        values,
        instance: Some(instance),
    }
}

/// Applies a patch with one row update. The instance triggers compare every step on each
/// update, so the digest is computed from the patched data first: setting `content_hash`
/// in a second update would run them again, inside the write lock.
pub(super) fn write_instance(conn: &Connection, instance: &str, patch: &SqlWrite) -> Result<()> {
    let patched: Option<(String, String)> = conn
        .prepare_cached(&patch.sql)
        .map_err(sqlite_error)?
        .query_row(rusqlite::params_from_iter(&patch.values), |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()
        .map_err(sqlite_error)?;
    let Some((refs, data)) = patched else {
        // The patch does not apply; the caller's revision check reports the conflict.
        return conn
            .query_row(
                "SELECT 1 FROM governance_records WHERE id=?1",
                [instance],
                |_| Ok(()),
            )
            .map_err(sqlite_error);
    };
    // Hash only this selected native record, after applying its field patch inside the
    // short SQL commit. No source compilation, whole project comparison, or replacement
    // of concurrent sibling steps.
    let span = performance::Span::new("resource.instance_digest");
    let digest = content_digest(
        &serde_json::from_str::<References>(&refs).map_err(storage)?,
        &serde_json::from_str::<Value>(&data).map_err(storage)?,
    );
    workflow_projection::advance_header(conn, instance, &digest)?;
    drop(span);
    conn.prepare_cached(
        "UPDATE governance_records SET data=?2,revision=revision+1,content_hash=?3 WHERE id=?1",
    )
    .map_err(sqlite_error)?
    .execute(rusqlite::params![instance, data, digest])
    .map_err(sqlite_error)?;
    Ok(())
}

pub(super) type ColumnSpecs = std::collections::BTreeMap<&'static str, Vec<(String, String)>>;

pub(crate) fn encode_column(value: &Value, kind: &str) -> Result<SqlValue> {
    if value.is_null() {
        return Ok(SqlValue::Null);
    }
    if kind == "JSON" {
        return Ok(SqlValue::Text(value.to_string()));
    }
    match value {
        Value::Bool(value) => Ok(SqlValue::Integer(i64::from(*value))),
        Value::Number(value) => value
            .as_i64()
            .map(SqlValue::Integer)
            .ok_or_else(|| err("invalid_params", "整数值超出 SQLite 存储范围")),
        Value::String(value) => Ok(SqlValue::Text(value.clone())),
        _ => Err(err("invalid_params", "结构化值需要 JSON 列")),
    }
}

pub(super) fn prepare_write(
    change: &ResourceChange,
    specs: &ColumnSpecs,
) -> Result<Option<SqlWrite>> {
    if matches!(
        change.resource.kind.as_str(),
        "configuration_reset" | "extension_state"
    ) {
        return Ok(None);
    }
    if matches!(
        change.resource.kind.as_str(),
        "workflow_step"
            | "workflow_step_replace"
            | "workflow_step_restore"
            | "workflow_step_delete"
            | "workflow_step_create"
    ) {
        let (instance, execution): (String, String) =
            serde_json::from_str(&change.resource.id).map_err(storage)?;
        let create = change.resource.kind == "workflow_step_create";
        let delete = change.resource.kind == "workflow_step_delete";
        if !delete {
            require(
                change.value["workflow_instance_id"] == instance && change.value["id"].is_string(),
                "步骤写入缺少实际归属或执行身份",
            )?;
        }
        if matches!(
            change.resource.kind.as_str(),
            "workflow_step" | "workflow_step_create"
        ) {
            require(
                change.value["id"] == execution,
                "步骤更新不能替换原执行身份",
            )?;
        }
        let values = vec![
            SqlValue::Text(instance.clone()),
            SqlValue::Text(execution),
            SqlValue::Text(change.value.to_string()),
        ];
        let (data, condition) = if create {
            (
                "json_insert(data,'$.steps[#]',json(?3))",
                "id=?1 AND type='workflow_instance' AND NOT EXISTS(SELECT 1 FROM json_each(data,'$.steps') s WHERE json_extract(s.value,'$.id')=?2)",
            )
        } else if delete {
            (
                "json_remove(data,(SELECT '$.steps['||s.key||']' FROM json_each(data,'$.steps') s WHERE json_extract(s.value,'$.id')=?2))",
                "id=?1 AND type='workflow_instance' AND EXISTS(SELECT 1 FROM json_each(data,'$.steps') s WHERE json_extract(s.value,'$.id')=?2) AND ?3='null'",
            )
        } else {
            (
                "json_set(data,(SELECT '$.steps['||s.key||']' FROM json_each(data,'$.steps') s WHERE json_extract(s.value,'$.id')=?2),json(?3))",
                "id=?1 AND type='workflow_instance' AND EXISTS(SELECT 1 FROM json_each(data,'$.steps') s WHERE json_extract(s.value,'$.id')=?2) AND (json_extract(?3,'$.id')=?2 OR NOT EXISTS(SELECT 1 FROM json_each(data,'$.steps') s WHERE json_extract(s.value,'$.id')=json_extract(?3,'$.id')))",
            )
        };
        return Ok(Some(instance_patch(instance, data, condition, values)));
    }
    if change.resource.kind == "workflow_header" {
        require(
            change.value.is_object() && change.value.get("steps").is_none(),
            "流程头写入不能覆盖步骤",
        )?;
        return Ok(Some(instance_patch(
            change.resource.id.clone(),
            "json_set(json(?2),'$.steps',json_extract(data,'$.steps'))",
            "id=?1 AND type='workflow_instance' AND json_extract(data,'$.owner_id')=json_extract(?2,'$.owner_id') AND json_extract(data,'$.project_id')=json_extract(?2,'$.project_id') AND json_extract(data,'$.root_instance_id')=json_extract(?2,'$.root_instance_id') AND json_extract(data,'$.parent_execution_id') IS json_extract(?2,'$.parent_execution_id')",
            vec![
                SqlValue::Text(change.resource.id.clone()),
                SqlValue::Text(change.value.to_string()),
            ],
        )));
    }
    if change.resource.kind == "event_entry" {
        return Ok(Some(SqlWrite {
            sql: "INSERT INTO events(target,kind,detail,time) VALUES(?1,?2,?3,?4)".into(),
            values: vec![
                encode_column(&change.value["target"], "TEXT")?,
                encode_column(&change.value["kind"], "TEXT")?,
                encode_column(&change.value["detail"], "TEXT")?,
                encode_column(&change.value["time"], "INTEGER")?,
            ],
            instance: None,
        }));
    }
    if change.resource.kind == "source_head" {
        return Ok(None);
    }
    if change.resource.kind == "setting" {
        return Ok(Some(SqlWrite {
            sql: "INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value".into(),
            values: vec![SqlValue::Text(change.resource.id.clone()), SqlValue::Text(change.value.to_string())],
            instance: None,
        }));
    }
    if change.resource.kind == "source" {
        let source: SourceDefinition =
            serde_json::from_value(change.value.clone()).map_err(storage)?;
        require(
            source.revision <= i64::MAX as u64,
            "源修订超出 SQLite 存储范围",
        )?;
        require(
            source.clone().into_record()?.id == change.resource.id,
            "源身份与提交目标不一致",
        )?;
        return Ok(Some(SqlWrite {
            sql: "INSERT INTO source_definitions(identity,revision,type,name,scope,refs,data) VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(identity,revision) DO NOTHING".into(),
            values: vec![
                SqlValue::Text(source.identity), SqlValue::Integer(source.revision as i64),
                SqlValue::Text(source.r#type), SqlValue::Text(source.name),
                SqlValue::Text(serde_json::to_string(&source.scope).map_err(storage)?),
                SqlValue::Text(serde_json::to_string(&source.refs).map_err(storage)?),
                SqlValue::Text(source.data.to_string()),
            ],
            instance: None,
        }));
    }
    let extension = extension_ledger::record_table(&change.resource.kind).is_some();
    if extension {
        let (extension_id, project, id): (String, String, String) =
            extension_ledger::decode_key(&change.resource)?;
        require(
            !extension_id.trim().is_empty()
                && !project.trim().is_empty()
                && !id.trim().is_empty()
                && change.value["extension_id"] == extension_id
                && change.value["project_id"] == project
                && change.value["id"] == id,
            "扩展记录的命名空间、项目或身份与提交目标不一致",
        )?;
    } else {
        require(
            change.value["id"].as_str() == Some(&change.resource.id),
            "对象身份与提交目标不一致",
        )?;
    }
    let table = table(&change.resource.kind)?;
    let cols = &specs[table];
    let names: Vec<_> = cols.iter().map(|(name, _)| format!("\"{name}\"")).collect();
    let placeholders: Vec<_> = cols.iter().enumerate().map(|(index, (name, _))| {
        if change.resource.kind == "conversation_event" && name == "sequence" {
            let session = cols.iter().position(|(n, _)| n == "session_id").unwrap() + 1;
            format!("(SELECT coalesce(max(sequence),0)+1 FROM conversation_events WHERE session_id=?{session})")
        } else {
            format!("?{}", index + 1)
        }
    }).collect();
    let updates: Vec<_> = names
        .iter()
        .filter(|name| {
            name.as_str() != "\"id\""
                && !(extension && matches!(name.as_str(), "\"extension_id\"" | "\"project_id\""))
        })
        .map(|name| format!("{name}=excluded.{name}"))
        .collect();
    let sql = if change.resource.kind == "conversation_event" {
        format!(
            "INSERT INTO {table} ({}) VALUES ({})",
            names.join(","),
            placeholders.join(",")
        )
    } else {
        let conflict = if extension {
            "extension_id,project_id,id"
        } else {
            "id"
        };
        let guard = if extension {
            format!(" WHERE {table}.owner_id IS excluded.owner_id")
        } else {
            String::new()
        };
        format!(
            "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT({conflict}) DO UPDATE SET {}{guard}",
            names.join(","),
            placeholders.join(","),
            updates.join(",")
        )
    };
    let values = cols
        .iter()
        .map(|(name, kind)| {
            if table == "projects" && name == "workspace_metadata" {
                return encode_column(&change.value["workspace_definition"], kind);
            }
            if table == "extension_operations"
                && name == "review_required"
                && change.value.get(name).is_none()
            {
                return Ok(SqlValue::Integer(0));
            }
            encode_column(&change.value[name], kind)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(SqlWrite {
        sql,
        values,
        instance: None,
    }))
}

pub(super) fn prepare_writes(
    pool: &ConnectionPool,
    prepared: &PreparedChangeSet,
) -> Result<(Vec<Option<SqlWrite>>, String, bool, bool)> {
    let changed: std::collections::BTreeSet<_> = prepared
        .changes
        .iter()
        .map(|change| &change.resource)
        .collect();
    for change in &prepared.changes {
        if change.resource.kind == "configuration_reset" {
            prepared
                .read_set
                .require(&ResourceKey::new("catalog_clock", "configuration"))?;
        }
        if matches!(
            change.resource.kind.as_str(),
            "workflow_step"
                | "workflow_step_replace"
                | "workflow_step_restore"
                | "workflow_step_delete"
                | "workflow_header"
        ) {
            require(
                prepared.read_set.require(&change.resource)? > 0,
                "流程头和步骤仅能更新实际已存在资源",
            )?;
        }
        if change.resource.kind == "workflow_step_create" {
            require(
                prepared.read_set.require(&change.resource)? == 0,
                "新执行必须验证不存在",
            )?;
        }
        if matches!(
            change.resource.kind.as_str(),
            "workflow_step_replace" | "workflow_step_restore"
        ) {
            let (instance, _): (String, String) =
                serde_json::from_str(&change.resource.id).map_err(storage)?;
            let key = ResourceKey::new(
                "workflow_step",
                serde_json::to_string(&(
                    instance,
                    change.value["id"]
                        .as_str()
                        .ok_or_else(|| err("invalid_params", "替换执行缺少新身份"))?,
                ))
                .map_err(storage)?,
            );
            let target = prepared.read_set.require(&key)?;
            require(
                if change.resource.kind == "workflow_step_restore" {
                    target > 0
                } else {
                    target == 0
                },
                "替换或恢复执行的原身份版本不符",
            )?;
        }
        if change.resource.kind == "event_entry" {
            require(
                prepared.read_set.require(&change.resource)? == 0,
                "领域事件只允许追加",
            )?;
        }
        if change.resource.kind == "conversation_event" {
            require(
                prepared.read_set.require(&change.resource)? == 0 && change.value["sequence"] == 0,
                "会话事件仅允许追加，序号由数据库分配",
            )?;
        }
        if matches!(
            change.resource.kind.as_str(),
            "session"
                | "turn"
                | "interaction"
                | "governance"
                | "project"
                | "context"
                | "proposal"
                | "extension_operation"
                | "extension_resource"
        ) {
            require(
                change.value["revision"].as_u64()
                    == Some(prepared.read_set.require(&change.resource)? + 1),
                format!(
                    "{} {} 必须按原版本 {} 推进一次，提交 revision={}",
                    change.resource.kind,
                    change.resource.id,
                    prepared.read_set.require(&change.resource)?,
                    change.value["revision"]
                ),
            )?;
        }
        if change.resource.kind == "runtime_installation" {
            if prepared.read_set.require(&change.resource)? > 0 {
                require(
                    prepared
                        .read_set
                        .require(&ResourceKey::new("runtime_presence", &change.resource.id))?
                        == 0,
                    "恢复安装必须验证记录确实缺失",
                )?;
                require(
                    prepared.read_set.require(&ResourceKey::new(
                        "setting",
                        format!("runtime.seal.{}", change.resource.id),
                    ))? > 0,
                    "恢复安装需要原始内容封存",
                )?;
            }
            let key: RuntimeKey = serde_json::from_value(json!({"provider":change.value["provider"],"version":change.value["version"],"os":change.value["os"],"arch":change.value["arch"]})).map_err(storage)?;
            require(
                change.resource.id
                    == devdesk_core::runtime_registry::installation_id(
                        &key,
                        change.value["recipe_digest"].as_str(),
                    ),
                "安装记录与版本/平台身份不一致",
            )?;
        }
        if change.resource.kind == "source" {
            let identity = change.value["identity"]
                .as_str()
                .ok_or_else(|| err("invalid_params", "缺少源身份"))?;
            let head = ResourceKey::new("source_head", identity);
            let original = prepared.read_set.require(&head)?;
            // Rewriting an existing reference cannot move the head; only a new
            // revision must be published together with its head.
            let is_new = prepared.read_set.require(&change.resource)? == 0;
            if is_new
                && !changed.contains(&head)
                && change.value["revision"]
                    .as_u64()
                    .is_none_or(|revision| revision > original)
            {
                return Err(err(
                    "precondition_required",
                    "源发布必须同时提交 head 的版本变化",
                ));
            }
        }
    }
    let mut specs = ColumnSpecs::new();
    let columns_for_write;
    let root;
    let external;
    let indexed;
    if let Some(o) = pool.owners()
        && prepared.changes.iter().all(|c| {
            matches!(
                c.resource.kind.as_str(),
                "context" | "workflow_step" | "event_entry" | "governance"
            )
        })
    {
        root = pool.project_root().map(Path::to_owned);
        external = o.external;
        indexed = o.indexed;
        columns_for_write = &o.columns;
    } else {
        let conn = pool.raw_read()?;
        root = project_storage::connection_root(&conn);
        external = payload_store::enabled(&conn)?;
        indexed = source_dependencies::enabled(&conn)?;
        for change in &prepared.changes {
            if !matches!(
                change.resource.kind.as_str(),
                "setting"
                    | "configuration_reset"
                    | "extension_state"
                    | "source"
                    | "source_head"
                    | "event_entry"
                    | "workflow_step"
                    | "workflow_step_replace"
                    | "workflow_step_restore"
                    | "workflow_step_delete"
                    | "workflow_step_create"
                    | "workflow_header"
            ) {
                let table = table(&change.resource.kind)?;
                if !specs.contains_key(table) {
                    specs.insert(table, columns(&conn, table)?);
                }
            }
        }
        columns_for_write = &specs;
    }
    let artifact_index = project_storage::prepared_snapshots(root.as_deref(), &prepared.changes)?;
    let output_artifacts = if external {
        prepared
            .changes
            .iter()
            .filter(|change| change.resource.kind == "artifact")
            .map(|change| serde_json::from_value::<Artifact>(change.value.clone()).map_err(storage))
            .collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let writes = prepared
        .changes
        .iter()
        .map(|change| {
            if change.resource.kind == "configuration_reset" {
                return Ok(None);
            }
            if change.resource.kind == "snapshot"
                && let Some(content) = artifact_index.reference(&change.value)?
            {
                let mut stored = change.clone();
                stored.value["content"] = json!(content);
                return prepare_write(&stored, columns_for_write);
            }
            if let Some(root) = root.as_deref().filter(|_| external) {
                let mut value = change.value.clone();
                match change.resource.kind.as_str() {
                    "governance" => {
                        if let Some(kind) = value["type"].as_str().map(str::to_owned) {
                            let artifact = output_artifacts
                                .iter()
                                .find(|a| value["data"]["artifact_id"] == a.id);
                            payload_store::governance(root, &kind, &mut value["data"], artifact)?;
                        }
                    }
                    "workflow_step"
                    | "workflow_step_replace"
                    | "workflow_step_restore"
                    | "workflow_step_create" => {
                        payload_store::step(root, &mut value)?;
                    }
                    "workflow_header" => {
                        payload_store::governance(root, "workflow_instance", &mut value, None)?
                    }
                    "conversation_event"
                        if matches!(
                            value["kind"].as_str(),
                            Some("user" | "tool" | "reasoning")
                        ) || value["content"]
                            .as_str()
                            .is_some_and(history_archive::is_archived_text) =>
                    {
                        if let Some(text) = value["content"].as_str() {
                            value["content"] = json!(payload_store::pack_text(root, text)?);
                        }
                    }
                    _ => return prepare_write(change, columns_for_write),
                }
                return prepare_write(
                    &ResourceChange {
                        resource: change.resource.clone(),
                        value,
                    },
                    columns_for_write,
                );
            }
            prepare_write(change, columns_for_write)
        })
        .collect::<Result<_>>()?;
    let mut result = prepared.result.clone();
    if let Some(root) = root.as_deref().filter(|_| external) {
        payload_store::result(root, &mut result)?;
    }
    Ok((writes, result.to_string(), external, indexed))
}

pub(crate) fn verify_read_set(conn: &Connection, read_set: &ReadSet) -> Result<()> {
    verify_with(conn, read_set, |_| None)
}
pub(super) fn verify_with(
    conn: &Connection,
    read_set: &ReadSet,
    override_revision: impl Fn(&ResourceKey) -> Option<u64>,
) -> Result<()> {
    read_set.validate()?;
    for expected in read_set.versions() {
        let actual = match override_revision(&expected.resource) {
            Some(revision) => revision,
            None => current_revision(conn, &expected.resource)?,
        };
        if expected.revision != actual {
            return Err(err(
                "revision_conflict",
                format!(
                    "{} {} 的版本已变化：预期 {}，当前 {}",
                    expected.resource.kind, expected.resource.id, expected.revision, actual
                ),
            ).technical_not_applied().with_context("verify_read_set",json!({"resource":expected.resource,"expected_revision":expected.revision,"actual_revision":actual})));
        }
    }
    Ok(())
}

#[test]
fn source_collision_is_equal_or_an_error_without_overwriting_the_first_row() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE source_definitions(identity TEXT, revision INTEGER, type TEXT, name TEXT, scope TEXT, refs TEXT, data TEXT, PRIMARY KEY(identity, revision));").unwrap();
    let insert = |name: &str| -> Result<()> {
        let value = json!({"type":"spec","identity":"terms","revision":1,"name":name,"scope":"global","data":{"body":"existing"}});
        let key = ResourceKey::new("source", "terms:1");
        let w = prepare_write(
            &ResourceChange {
                resource: key,
                value: value.clone(),
            },
            &ColumnSpecs::new(),
        )?
        .unwrap();
        let count = conn
            .execute(&w.sql, rusqlite::params_from_iter(&w.values))
            .unwrap();
        if count == 0 {
            check_source_replay(&conn, &value)?;
        }
        Ok(())
    };
    insert("initial").unwrap();
    insert("initial").unwrap();
    assert_eq!(
        insert("replacement").unwrap_err().code,
        "source_revision_conflict"
    );
    assert_eq!(
        conn.query_row("SELECT name FROM source_definitions", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "initial"
    );
}
