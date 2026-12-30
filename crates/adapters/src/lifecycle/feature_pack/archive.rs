use super::*;

pub(super) fn ownership(
    conn: &Connection,
    feature: &str,
    roots: &[String],
    seed: Option<&Path>,
) -> Result<()> {
    conn.execute_batch(OWNERSHIP).map_err(storage)?;
    for root in roots {
        conn.execute("INSERT INTO feature_roots VALUES(?1)", [root])
            .map_err(storage)?;
    }
    conn.execute("INSERT INTO feature_owners VALUES(?1)", [feature])
        .map_err(storage)?;
    if let Some(seed) = seed {
        conn.execute(
            "ATTACH DATABASE ?1 AS previous_feature",
            [seed.to_string_lossy().as_ref()],
        )
        .map_err(storage)?;
        let seeded = conn.execute_batch("
           INSERT OR IGNORE INTO feature_workflows SELECT id FROM previous_feature.governance_records WHERE type='workflow_instance';
           INSERT OR IGNORE INTO feature_owners SELECT json_extract(data,'$.owner_id')
              FROM previous_feature.governance_records WHERE type='workflow_instance' AND json_type(data,'$.owner_id')='text';
           INSERT OR IGNORE INTO feature_sessions SELECT id FROM previous_feature.sessions;
           INSERT OR IGNORE INTO feature_operations SELECT id FROM previous_feature.operations;
           INSERT OR IGNORE INTO feature_records SELECT id FROM previous_feature.governance_records;
           INSERT OR IGNORE INTO feature_steps SELECT execution_id FROM previous_feature.workflow_display_steps;
           INSERT OR IGNORE INTO feature_snapshots SELECT id FROM previous_feature.snapshots;
           INSERT OR IGNORE INTO feature_artifacts SELECT id FROM previous_feature.artifacts;
           INSERT OR IGNORE INTO feature_seed
             SELECT id FROM previous_feature.turns UNION SELECT id FROM previous_feature.executions
             UNION SELECT id FROM previous_feature.conversation_events;
        ").map_err(storage);
        let detach = conn
            .execute_batch("DETACH DATABASE previous_feature")
            .map_err(storage);
        seeded.and(detach)?;
    }
    conn.execute_batch("
        INSERT OR IGNORE INTO feature_workflows
        SELECT id FROM governance_records WHERE type='workflow_instance'
            AND json_extract(data,'$.root_instance_id') IN (SELECT id FROM feature_roots);
        INSERT OR IGNORE INTO feature_owners
        SELECT json_extract(data,'$.owner_id') FROM governance_records
         WHERE id IN (SELECT id FROM feature_workflows) AND json_type(data,'$.owner_id')='text';
        INSERT OR IGNORE INTO feature_sessions SELECT id FROM sessions WHERE owner_id IN (SELECT id FROM feature_owners);
        INSERT OR IGNORE INTO feature_sessions
        SELECT origin.definition_id FROM governance_records origin WHERE origin.type='configured_session'
           AND json_extract(origin.data,'$.instance_id') IN (SELECT id FROM feature_workflows);
        INSERT OR IGNORE INTO feature_sessions
        SELECT origin.definition_id FROM governance_records origin JOIN governance_records controller
          ON controller.id=json_extract(origin.data,'$.controller_id')
          WHERE origin.type='controller_session' AND controller.type='workflow_controller'
             AND json_extract(controller.data,'$.root_instance_id') IN (SELECT id FROM feature_roots);
        INSERT OR IGNORE INTO feature_steps SELECT execution_id FROM workflow_display_steps
          WHERE instance_id IN (SELECT id FROM feature_workflows);
        INSERT OR IGNORE INTO feature_operations SELECT operation_id FROM executions
          WHERE session_id IN (SELECT id FROM feature_sessions);
        INSERT OR IGNORE INTO feature_extension_operations
          SELECT extension_id,project_id,id FROM extension_operations
             WHERE owner_id IN (SELECT id FROM feature_owners)
          UNION ALL
          SELECT extension_id,project_id,operation_id FROM extension_resources
             WHERE owner_id IN (SELECT id FROM feature_owners) AND operation_id IS NOT NULL;
        INSERT OR IGNORE INTO feature_versions
          SELECT 'extension_operation',json_array(extension_id,project_id,id) FROM feature_extension_operations
          UNION ALL
          SELECT 'extension_state',json_array(extension_id,key) FROM extension_state
             WHERE owner_id IN (SELECT id FROM feature_owners)
          UNION ALL
          SELECT 'extension_resource',json_array(extension_id,project_id,id) FROM extension_resources
             WHERE owner_id IN (SELECT id FROM feature_owners);
        INSERT OR IGNORE INTO feature_records SELECT id FROM governance_records
          WHERE id IN (SELECT id FROM feature_workflows)
            OR definition_id IN (SELECT id FROM feature_owners UNION SELECT id FROM feature_workflows
                 UNION SELECT id FROM feature_sessions UNION SELECT id FROM feature_steps
                 UNION SELECT id FROM feature_operations UNION SELECT id FROM turns WHERE session_id IN (SELECT id FROM feature_sessions))
            OR json_extract(data,'$.root_instance_id') IN (SELECT id FROM feature_roots)
            OR json_extract(data,'$.instance_id') IN (SELECT id FROM feature_workflows)
            OR json_extract(data,'$.workflow_instance_id') IN (SELECT id FROM feature_workflows)
            OR json_extract(data,'$.execution_id') IN (SELECT id FROM feature_steps)
            OR json_extract(data,'$.session_id') IN (SELECT id FROM feature_sessions)
            OR json_extract(data,'$.payload.id') IN (SELECT id FROM feature_owners);
        INSERT OR IGNORE INTO feature_records
          SELECT id FROM governance_records WHERE definition_id IN (SELECT id FROM feature_records);
        INSERT OR IGNORE INTO feature_snapshots SELECT snapshot_id FROM sessions
          WHERE id IN (SELECT id FROM feature_sessions) AND snapshot_id IS NOT NULL;
        INSERT OR IGNORE INTO feature_snapshots SELECT input_snapshot FROM turns
          WHERE session_id IN (SELECT id FROM feature_sessions) AND input_snapshot IS NOT NULL;
        INSERT OR IGNORE INTO feature_snapshots
          SELECT s.id FROM snapshots s, json_each(s.capture,'$.sessions') session
            WHERE session.value IN (SELECT id FROM feature_sessions);
        INSERT OR IGNORE INTO feature_snapshots
          WITH RECURSIVE ancestry(id) AS (
              SELECT id FROM feature_snapshots
              UNION SELECT s.inherited_from FROM snapshots s JOIN ancestry a ON s.id=a.id
                WHERE s.inherited_from IS NOT NULL)
          SELECT id FROM ancestry;
        INSERT OR IGNORE INTO feature_artifacts SELECT protocol_artifact FROM executions
          WHERE session_id IN (SELECT id FROM feature_sessions) AND protocol_artifact IS NOT NULL;
        INSERT OR IGNORE INTO feature_artifacts SELECT artifact_id FROM conversation_events
          WHERE session_id IN (SELECT id FROM feature_sessions) AND artifact_id IS NOT NULL;
        INSERT OR IGNORE INTO feature_artifacts SELECT json_extract(data,'$.artifact_id') FROM governance_records
          WHERE id IN (SELECT id FROM feature_records) AND json_type(data,'$.artifact_id')='text';
        INSERT OR IGNORE INTO feature_artifacts SELECT json_extract(data,'$.artifact.id') FROM governance_records
          WHERE id IN (SELECT id FROM feature_records) AND json_type(data,'$.artifact.id')='text';
        INSERT OR IGNORE INTO feature_artifacts SELECT json_extract(data,'$.artifact_seal.artifact.id') FROM governance_records
          WHERE id IN (SELECT id FROM feature_records) AND json_type(data,'$.artifact_seal.artifact.id')='text';
    ").map_err(storage)?;
    include_linked_records(conn)
}

pub(super) fn include_linked_records(conn: &Connection) -> Result<()> {
    use crate::domain_work_purge::{ancestry, linked, operational};
    let mut identities: BTreeSet<String> = strings(conn,
        "SELECT id FROM feature_owners UNION SELECT id FROM feature_workflows
         UNION SELECT id FROM feature_sessions UNION SELECT id FROM feature_steps
         UNION SELECT id FROM feature_records UNION SELECT id FROM feature_operations
         UNION SELECT id FROM feature_snapshots UNION SELECT id FROM feature_artifacts UNION SELECT id FROM feature_seed
         UNION SELECT id FROM main.turns WHERE session_id IN (SELECT id FROM feature_sessions)
         UNION SELECT id FROM main.executions WHERE session_id IN (SELECT id FROM feature_sessions)
         UNION SELECT id FROM main.conversation_events WHERE session_id IN (SELECT id FROM feature_sessions)",
    )?.into_iter().collect();
    // A manager that takes over keeps the identity of its predecessor. What it and its sessions
    // recorded stays with them, whatever else those records name.
    let mut elsewhere: BTreeSet<String> = strings(
        conn,
        "SELECT id FROM main.sessions WHERE id NOT IN (SELECT id FROM feature_sessions)
         UNION SELECT id FROM main.governance_records WHERE type='workflow_controller'
           AND id NOT IN (SELECT id FROM feature_records)
           AND json_extract(data,'$.root_instance_id') NOT IN (SELECT id FROM feature_roots)",
    )?
    .into_iter()
    .collect();
    let mut query = conn
        .prepare(
            "SELECT id,type,definition_id,data FROM main.governance_records
          WHERE id NOT IN (SELECT id FROM feature_records)",
        )
        .map_err(storage)?;
    let mut pending = Vec::new();
    for row in query
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(storage)?
    {
        let (id, kind, definition, raw) = row.map_err(storage)?;
        // Project-wide deduplication must outlive any one of its contributing work items.
        if operational(&kind)
            && !matches!(
                kind.as_str(),
                "work_configuration" | "workflow_improvement_source" | "workflow_improvement_cause"
            )
        {
            let data: Value = serde_json::from_str(&raw).map_err(storage)?;
            pending.push((id, kind, definition, data));
        }
    }
    loop {
        let before = pending.len();
        pending.retain(|(id, _, definition, value)| {
            let mut in_use = linked(id, &elsewhere) || linked(definition, &elsewhere);
            if !in_use {
                ancestry(value, &mut |text| in_use |= linked(text, &elsewhere));
            }
            if in_use {
                elsewhere.insert(id.clone());
            }
            !in_use
        });
        if pending.len() == before {
            break;
        }
    }
    let mut records = conn
        .prepare("INSERT OR IGNORE INTO feature_records VALUES(?1)")
        .map_err(storage)?;
    let mut policy = conn
        .prepare("SELECT 1 FROM feature_roots WHERE id=?1")
        .map_err(storage)?;
    loop {
        let mut attached = 0;
        let mut retained = Vec::new();
        for (id, kind, definition, value) in pending {
            let foreign_root = value["root_instance_id"]
                .as_str()
                .map(|root| policy.exists([root]))
                .transpose()
                .map_err(storage)?
                == Some(false);
            if foreign_root {
                continue;
            }
            let mut belongs = linked(&id, &identities) || linked(&definition, &identities);
            if !belongs {
                ancestry(&value, &mut |text| belongs |= linked(text, &identities));
            }
            if belongs {
                records.execute([&id]).map_err(storage)?;
                identities.insert(id);
                if kind == "command_context" {
                    identities.insert(definition);
                }
                attached += 1;
            } else {
                retained.push((id, kind, definition, value));
            }
        }
        if attached == 0 {
            break;
        }
        pending = retained;
    }
    conn.execute_batch("
        INSERT OR IGNORE INTO feature_operations
          SELECT definition_id FROM main.governance_records WHERE type='command_context' AND id IN (SELECT id FROM feature_records);
        INSERT OR IGNORE INTO feature_operations SELECT operation.atom FROM main.governance_records g,
           json_each(json_array(json_extract(g.data,'$.operation_id'),json_extract(g.data,'$.request.operation_id'),
               json_extract(g.data,'$.invocation.operation_id'),json_extract(g.data,'$.receipt.operation_id'))) operation
           WHERE g.id IN (SELECT id FROM feature_records) AND operation.type='text';
        INSERT OR IGNORE INTO feature_artifacts SELECT json_extract(data,'$.artifact_id') FROM main.governance_records
          WHERE id IN (SELECT id FROM feature_records) AND json_type(data,'$.artifact_id')='text';
    ").map_err(storage)?;
    let mut versions = conn
        .prepare("SELECT kind,resource_id FROM main.resource_versions")
        .map_err(storage)?;
    let mut add_version = conn
        .prepare("INSERT OR IGNORE INTO feature_versions VALUES(?1,?2)")
        .map_err(storage)?;
    for row in versions
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?
    {
        let (kind, id) = row.map_err(storage)?;
        if linked(&id, &identities)
            && !matches!(
                kind.as_str(),
                "project"
                    | "source"
                    | "source_head"
                    | "extension_operation"
                    | "extension_resource"
                    | "extension_project_summary"
            )
        {
            add_version.execute(params![kind, id]).map_err(storage)?;
        }
    }
    let _history = history_archive::read_scope();
    let mut commands = conn.prepare(
        "SELECT o.id,o.result,e.id,e.detail FROM main.operations o LEFT JOIN main.events e
           ON e.id=o.cursor AND e.kind='resource.changed'
         WHERE o.id NOT LIKE 'domain-work-purge:%' AND o.id NOT IN (SELECT id FROM feature_operations)"
    ).map_err(storage)?;
    let mut add_command = conn
        .prepare("INSERT OR IGNORE INTO feature_operations VALUES(?1)")
        .map_err(storage)?;
    let mut rows = commands.query([]).map_err(storage)?;
    while let Some(row) = rows.next().map_err(storage)? {
        let id: String = row.get(0).map_err(storage)?;
        let raw: String = row.get(1).map_err(storage)?;
        let mut scoped = linked(&id, &identities);
        if !scoped {
            let result: Value = serde_json::from_str(&raw).map_err(storage)?;
            ancestry(&result, &mut |text| scoped |= linked(text, &identities));
        }
        if !scoped && let Some(event) = row.get::<_, Option<i64>>(2).map_err(storage)? {
            let detail = history_archive::text(
                conn,
                "events",
                Some(&event.to_string()),
                row.get(3).map_err(storage)?,
            )?;
            if let Ok(versions) = crate::store_changes::decode_versions(&detail) {
                scoped = !versions.is_empty()
                    && versions
                        .iter()
                        .all(|version| linked(&version.resource.id, &identities));
            }
        }
        if scoped {
            add_command.execute([id]).map_err(storage)?;
        }
    }
    Ok(())
}

pub(super) fn strings(conn: &Connection, sql: &str) -> Result<Vec<String>> {
    conn.prepare(sql)
        .map_err(storage)?
        .query_map([], |r| r.get(0))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

pub(super) fn snapshot(
    conn: &Connection,
    path: &Path,
    feature: &str,
    project: &str,
    roots: &[String],
    legacy: Option<(&[i64], &[String])>,
) -> Result<()> {
    drop(Connection::open(path).map_err(storage)?);
    conn.execute(
        "ATTACH DATABASE ?1 AS feature_snapshot",
        [path.to_string_lossy().as_ref()],
    )
    .map_err(storage)?;
    let build = (|| -> Result<()> {
        conn.execute_batch("
          CREATE TABLE feature_snapshot.feature(id TEXT PRIMARY KEY, project_id TEXT NOT NULL, roots JSON NOT NULL);
          CREATE TABLE feature_snapshot.history_blocks AS SELECT * FROM main.history_blocks WHERE 0;
          CREATE UNIQUE INDEX feature_snapshot.history_by_id ON history_blocks(id);
          CREATE TABLE feature_snapshot.payload_pack_objects AS SELECT * FROM main.payload_pack_objects WHERE 0;
          CREATE UNIQUE INDEX feature_snapshot.payload_by_sha ON payload_pack_objects(sha256);
          CREATE TABLE feature_snapshot.governance_records AS SELECT * FROM main.governance_records WHERE id IN (SELECT id FROM feature_records);
          CREATE UNIQUE INDEX feature_snapshot.governance_by_id ON governance_records(id);
          CREATE INDEX feature_snapshot.governance_by_type ON governance_records(type,definition_id);
          CREATE TABLE feature_snapshot.sessions AS SELECT * FROM main.sessions WHERE id IN (SELECT id FROM feature_sessions);
          CREATE UNIQUE INDEX feature_snapshot.sessions_by_id ON sessions(id);
          CREATE TABLE feature_snapshot.turns AS SELECT * FROM main.turns WHERE session_id IN (SELECT id FROM feature_sessions);
          CREATE TABLE feature_snapshot.interactions AS SELECT * FROM main.interactions WHERE session_id IN (SELECT id FROM feature_sessions);
          CREATE TABLE feature_snapshot.proposals AS SELECT * FROM main.proposals WHERE session_id IN (SELECT id FROM feature_sessions);
          CREATE TABLE feature_snapshot.resource_versions AS SELECT m.* FROM main.resource_versions m
              JOIN feature_versions v ON v.kind=m.kind AND v.resource_id=m.resource_id
              WHERE m.kind!='governance' OR NOT EXISTS(SELECT 1 FROM main.governance_records g
                 WHERE g.id=m.resource_id AND g.type='domain_entity');
          CREATE INDEX feature_snapshot.turns_by_session ON turns(session_id,id);
          CREATE TABLE feature_snapshot.executions AS SELECT * FROM main.executions WHERE session_id IN (SELECT id FROM feature_sessions);
          CREATE INDEX feature_snapshot.executions_by_session ON executions(session_id,id);
          CREATE TABLE feature_snapshot.conversation_events AS SELECT * FROM main.conversation_events WHERE session_id IN (SELECT id FROM feature_sessions);
          CREATE INDEX feature_snapshot.chat_by_session ON conversation_events(session_id,sequence);
          CREATE TABLE feature_snapshot.workflow_display_headers AS SELECT * FROM main.workflow_display_headers WHERE instance_id IN (SELECT id FROM feature_workflows);
          CREATE TABLE feature_snapshot.workflow_display_steps AS SELECT * FROM main.workflow_display_steps WHERE instance_id IN (SELECT id FROM feature_workflows);
          CREATE TABLE feature_snapshot.snapshots AS SELECT * FROM main.snapshots WHERE id IN (SELECT id FROM feature_snapshots);
          CREATE UNIQUE INDEX feature_snapshot.snapshots_by_id ON snapshots(id);
          CREATE TABLE feature_snapshot.extension_operations AS SELECT o.* FROM main.extension_operations o
            JOIN temp.feature_extension_operations a USING(extension_id,project_id,id);
          CREATE TABLE feature_snapshot.extension_resources AS SELECT * FROM main.extension_resources
            WHERE owner_id IN (SELECT id FROM feature_owners);
          CREATE TABLE feature_snapshot.extension_state AS SELECT * FROM main.extension_state
            WHERE owner_id IN (SELECT id FROM feature_owners);
          CREATE TABLE feature_snapshot.source_definitions AS SELECT * FROM main.source_definitions WHERE 0;
          CREATE UNIQUE INDEX feature_snapshot.frozen_sources_by_ref ON source_definitions(reference);

          CREATE TABLE feature_snapshot.artifacts AS SELECT * FROM main.artifacts WHERE id IN (SELECT id FROM feature_artifacts);
          CREATE UNIQUE INDEX feature_snapshot.artifacts_by_id ON artifacts(id);
          CREATE TABLE feature_snapshot.operations AS SELECT * FROM main.operations WHERE 0;
          CREATE UNIQUE INDEX feature_snapshot.operations_by_id ON operations(id);
          CREATE TABLE feature_snapshot.events AS SELECT * FROM main.events WHERE 0;
          CREATE UNIQUE INDEX feature_snapshot.events_by_id ON events(id);
        ").map_err(storage)?;
        sources::freeze(conn)?;
        conn.execute(
            "INSERT INTO feature_snapshot.feature VALUES(?1,?2,?3)",
            params![feature, project, json!(roots).to_string()],
        )
        .map_err(storage)?;
        let (history_ids, packs) = legacy.unwrap_or_default();
        let ids = json!(history_ids).to_string();
        conn.execute("INSERT INTO feature_snapshot.history_blocks SELECT * FROM main.history_blocks WHERE id IN (SELECT value FROM json_each(?1))", [&ids]).map_err(storage)?;
        conn.execute("INSERT INTO feature_snapshot.payload_pack_objects SELECT * FROM main.payload_pack_objects WHERE pack IN (SELECT value FROM json_each(?1))", [json!(packs).to_string()]).map_err(storage)?;
        let legacy = i64::from(legacy.is_some());
        conn.execute("INSERT INTO feature_snapshot.operations
          WITH receipts AS (SELECT *,json_extract(result,'$.\"$devdesk_history_v1\"') marker FROM main.operations)
          SELECT id,fingerprint,result,versions,cursor FROM receipts
          WHERE CAST(substr(marker,instr(substr(marker,4),':')+4) AS INTEGER) IN
              (SELECT value FROM json_each(?1))
            OR id IN (SELECT definition_id FROM main.governance_records WHERE type='command_context'
                         AND id IN (SELECT id FROM feature_records))
            OR id IN (SELECT id FROM feature_operations)
            OR (?2 AND id LIKE 'archive-formal-sessions:%')", params![ids,legacy]).map_err(storage)?;
        conn.execute("INSERT INTO feature_snapshot.events
          SELECT * FROM main.events WHERE id IN (SELECT cursor FROM feature_snapshot.operations)
            OR target IN (SELECT id FROM feature_workflows UNION SELECT id FROM feature_owners UNION SELECT id FROM feature_sessions)
            OR json_extract(CASE WHEN kind='workflow.runtime' AND json_valid(detail) THEN detail ELSE '{}' END,
                       '$.root_instance_id') IN (SELECT id FROM feature_roots)
            OR (substr(detail,1,3)=char(29)||'h:' AND
                CAST(substr(detail,instr(substr(detail,4),':')+4) AS INTEGER)
                   IN (SELECT value FROM json_each(?1)))", [&ids]).map_err(storage)?;
        Ok(())
    })();
    let detached = conn
        .execute_batch("DETACH DATABASE feature_snapshot")
        .map_err(storage);
    build.and(detached)?;
    let copy = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(storage)?;
    let integrity: String = copy
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(storage)?;
    require(integrity == "ok", "工作项 数据库完整性检查失败")
}

pub(super) struct Member {
    pub(super) name: String,
    pub(super) source: PathBuf,
    pub(super) compress: bool,
}

pub(super) fn collected(dir: &Path, prefix: &str, members: &mut Vec<Member>) -> Result<()> {
    reject_symlink(dir)?;
    if !dir.is_dir() {
        return Ok(());
    }
    for item in fs::read_dir(dir).map_err(storage)? {
        let item = item.map_err(storage)?;
        let path = item.path();
        let name = item.file_name();
        let name = name
            .to_str()
            .filter(|name| !name.contains('\\'))
            .ok_or_else(|| err("storage", "工作项 运行文件名无效"))?;
        if name.starts_with('.') || matches!(name, "auth.json" | "credentials.json") {
            continue;
        }
        let kind = item.file_type().map_err(storage)?;
        let member = format!("{prefix}/{name}");
        if kind.is_dir() {
            collected(&path, &member, members)?;
        } else if kind.is_file() {
            members.push(Member {
                name: member,
                source: path,
                compress: true,
            });
        }
    }
    Ok(())
}

pub(super) fn verify_members(path: &Path, hashes: &BTreeMap<String, (u64, String)>) -> Result<()> {
    let mut packed = ZipArchive::new(File::open(path).map_err(storage)?).map_err(storage)?;
    for (name, (bytes, digest)) in hashes {
        let mut member = packed.by_name(name).map_err(storage)?;
        require(
            member.size() == *bytes && digest_reader(&mut member)? == *digest,
            "工作项包成员核对失败",
        )?;
    }
    Ok(())
}

pub(super) fn digest_reader(reader: &mut impl Read) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(reader, &mut hash).map_err(storage)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn package(
    conn: &mut Connection,
    root: &Path,
    project: &str,
    feature: &str,
    roots: &[String],
    legacy: bool,
) -> Result<Value> {
    let destination = pack_path(root, feature)?;
    if let Some(digest) = conn
        .query_row(
            "SELECT digest FROM feature_archives WHERE feature_id=?1",
            [&feature],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(storage)?
    {
        require(
            digest_reader(&mut File::open(&destination).map_err(storage)?)? == digest,
            "已发布 工作项包校验失败",
        )?;
        return Ok(json!({"feature_id":feature,"pack":destination,"changed":false}));
    }

    ownership(conn, feature, roots, None)?;
    let all_sessions = strings(conn, "SELECT id FROM sessions ORDER BY id")?;
    let sessions = strings(conn, "SELECT id FROM feature_sessions ORDER BY id")?;
    require(
        !legacy || all_sessions == sessions,
        "项目包含其他会话，旧包无法整包迁入单个 工作项",
    )?;
    let history = {
        let mut q = conn
            .prepare("SELECT id,digest FROM history_blocks WHERE ?1 ORDER BY id")
            .map_err(storage)?;
        q.query_map([legacy], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?
    };
    let packs = if legacy {
        strings(
            conn,
            "SELECT DISTINCT pack FROM payload_pack_objects ORDER BY pack",
        )?
    } else {
        Vec::new()
    };
    let stage = tempfile::tempdir_in(root).map_err(storage)?;
    let database = stage.path().join("feature.sqlite3");
    let history_ids = history.iter().map(|(id, _)| *id).collect::<Vec<_>>();
    snapshot(
        conn,
        &database,
        feature,
        project,
        roots,
        legacy.then_some((&history_ids, &packs)),
    )?;

    let mut members = vec![Member {
        name: "feature.sqlite3".into(),
        source: database.clone(),
        compress: true,
    }];
    for (_, digest) in &history {
        require(
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "历史块摘要无效",
        )?;
        let name = format!("{digest}.json.gz");
        members.push(Member {
            source: root.join("history").join(&name),
            name: format!("history/{name}"),
            compress: false,
        });
    }
    for pack in &packs {
        require(
            uuid::Uuid::parse_str(pack.strip_prefix("gzip-").unwrap_or(pack)).is_ok(),
            "旧正文包身份无效",
        )?;
        let name = format!("{pack}.pack");
        members.push(Member {
            source: root.join("payloads/packs").join(&name),
            name: format!("payloads/{name}"),
            compress: false,
        });
    }
    for session in &sessions {
        require(uuid::Uuid::parse_str(session).is_ok(), "会话身份无效")?;
        collected(
            &root.join("execution/sessions").join(session),
            &format!("execution/sessions/{session}"),
            &mut members,
        )?;
    }
    if legacy {
        for name in ["git-operations", "tests"] {
            collected(
                &root.join("execution").join(name),
                &format!("execution/{name}"),
                &mut members,
            )?;
        }
    } else {
        let operations: BTreeSet<String> = strings(conn, "SELECT id FROM feature_operations")?
            .into_iter()
            .collect();
        let owners = strings(
            conn,
            "SELECT id FROM feature_owners UNION SELECT id FROM feature_workflows",
        )?;
        let owners = owners.iter().map(String::as_str).collect();
        let active_owners = strings(
            conn,
            "SELECT DISTINCT json_extract(data,'$.owner_id') FROM main.governance_records
             WHERE type='workflow_instance' AND json_type(data,'$.owner_id')='text'
               AND json_extract(data,'$.status') NOT IN ('completed','failed','cancelled')
               AND json_extract(data,'$.owner_id') NOT IN (SELECT id FROM feature_owners)",
        )?;
        let active_owners: BTreeSet<&str> = active_owners.iter().map(String::as_str).collect();
        let journal = root.join("execution/git-operations");
        reject_symlink(&root.join("execution"))?;
        reject_symlink(&journal)?;
        if journal.is_dir() {
            for entry in fs::read_dir(&journal).map_err(storage)? {
                let entry = entry.map_err(storage)?;
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                let Some((kind, operation)) = split_journal(name) else {
                    continue;
                };
                if entry.file_type().map_err(storage)?.is_file()
                    && (operations.contains(operation)
                        || owned_extension_journal(&entry, kind, &owners)?)
                    && (active_owners.is_empty()
                        || !owned_extension_journal(&entry, kind, &active_owners)?)
                {
                    members.push(Member {
                        name: format!("execution/git-operations/{name}"),
                        source: entry.path(),
                        compress: true,
                    });
                }
            }
        }
        for operation in operations {
            if uuid::Uuid::parse_str(&operation).is_ok() {
                collected(
                    &root.join("execution/tests").join(&operation),
                    &format!("execution/tests/{operation}"),
                    &mut members,
                )?;
            }
        }
    }
    let (objects, blocks) = if legacy {
        (Vec::new(), Vec::new())
    } else {
        let feature_db = Connection::open(&database).map_err(storage)?;
        let archived_history =
            history_archive::copy_feature_blocks(conn, &feature_db, stage.path())?;
        members.extend(archived_history.into_iter().map(|(name, source)| Member {
            name,
            source,
            compress: false,
        }));
        let objects = payload_store::stage_feature_objects(conn, &feature_db, root, stage.path())?;
        members.extend(objects.iter().map(|(sha, source)| Member {
            name: format!("objects/{sha}"),
            source: source.clone(),
            compress: true,
        }));
        let blocks = strings(
            &feature_db,
            "SELECT CAST(id AS TEXT) FROM history_blocks ORDER BY id",
        )?;
        (objects, blocks)
    };

    let parent = destination.parent().unwrap();
    fs::create_dir_all(parent).map_err(storage)?;
    let mut pending = tempfile::NamedTempFile::new_in(parent).map_err(storage)?;
    let mut writer = ZipWriter::new(pending.as_file_mut());
    let mut hashes = BTreeMap::new();
    for member in members {
        reject_symlink(&member.source)?;
        let mut file = File::open(&member.source).map_err(storage)?;
        let bytes = file.metadata().map_err(storage)?.len();
        let digest = digest_reader(&mut File::open(&member.source).map_err(storage)?)?;
        writer
            .start_file(
                &member.name,
                SimpleFileOptions::default().compression_method(if member.compress {
                    CompressionMethod::Deflated
                } else {
                    CompressionMethod::Stored
                }),
            )
            .map_err(storage)?;
        std::io::copy(&mut file, &mut writer).map_err(storage)?;
        hashes.insert(member.name, (bytes, digest));
    }
    writer
        .start_file("feature.json", SimpleFileOptions::default())
        .map_err(storage)?;
    serde_json::to_writer(
        &mut writer,
        &json!({"format":FORMAT,"feature_id":feature,
        "project_id":project,"roots":roots,"members":hashes}),
    )
    .map_err(storage)?;
    writer.finish().map_err(storage)?;
    pending.as_file().sync_all().map_err(storage)?;
    verify_members(pending.path(), &hashes)?;
    let digest = digest_reader(&mut File::open(pending.path()).map_err(storage)?)?;
    let bytes = pending.as_file().metadata().map_err(storage)?.len();
    pending.persist(&destination).map_err(storage)?;
    File::open(parent)
        .and_then(|p| p.sync_all())
        .map_err(storage)?;
    File::open(root)
        .and_then(|p| p.sync_all())
        .map_err(storage)?;
    let tx = conn.transaction().map_err(storage)?;
    tx.execute(
        "INSERT INTO feature_archives VALUES(?1,?2,?3,?4,?5)",
        params![
            feature,
            format!("{feature}.pack"),
            project,
            json!(roots).to_string(),
            digest
        ],
    )
    .map_err(storage)?;
    for (id, _) in &history {
        tx.execute(
            "INSERT INTO feature_pack_members VALUES('history',?1,?2)",
            params![id.to_string(), feature],
        )
        .map_err(storage)?;
    }
    for pack in &packs {
        tx.execute(
            "INSERT INTO feature_pack_members VALUES('payload',?1,?2)",
            params![pack, feature],
        )
        .map_err(storage)?;
    }
    for (sha, _) in &objects {
        tx.execute(
            "INSERT INTO feature_pack_objects VALUES(?1,?2)",
            params![sha, feature],
        )
        .map_err(storage)?;
    }
    for id in blocks {
        tx.execute(
            "INSERT INTO feature_pack_history VALUES(?1,?2)",
            params![id, feature],
        )
        .map_err(storage)?;
    }
    tx.execute(
        "INSERT OR IGNORE INTO feature_pack_members
        SELECT 'owner',id,?1 FROM feature_owners",
        [feature],
    )
    .map_err(storage)?;
    if legacy {
        tx.execute("UPDATE dataset_layout SET contract=?1 WHERE id=1", [LAYOUT])
            .map_err(storage)?;
    }
    tx.commit().map_err(storage)?;
    Ok(
        json!({"feature_id":feature,"pack":destination,"bytes":bytes,"history_blocks":history.len(),
        "legacy_payload_packs":packs.len(),"archived_sessions":sessions.len(),"changed":true}),
    )
}

pub(super) fn split_journal(name: &str) -> Option<(&str, &str)> {
    let stem = name.strip_suffix(".json")?;
    let (kind, suffix) = stem.split_at_checked(stem.len().checked_sub(37)?)?;
    let operation = suffix.strip_prefix('-')?;
    uuid::Uuid::parse_str(operation).ok()?;
    Some((kind, operation))
}

/// Only the selected owner and descendants must be quiescent. Other work
/// can keep running and never participates in its SQLite snapshot.
pub(crate) fn archive_ready(
    conn: &mut Connection,
    store: &SqliteStore,
    runtime_idle: bool,
) -> Result<(usize, bool)> {
    let root = &store.root;
    let project = store
        .project_id
        .as_deref()
        .ok_or_else(|| err("storage", "项目身份缺失"))?;
    initialize(conn)?;
    feature_projection::initialize(conn)?;
    register_old_owners(conn, root)?;
    let candidates: Vec<(String, String)> = {
        let mut query = conn
            .prepare(
                "SELECT id, json_extract(data,'$.owner_id') FROM main.governance_records root
             WHERE type='workflow_instance' AND id=json_extract(data,'$.root_instance_id')
               AND json_type(data,'$.owner_id')='text' ORDER BY id",
            )
            .map_err(storage)?;
        query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(storage)?
            .collect::<rusqlite::Result<_>>()
            .map_err(storage)?
    };
    let mut groups = BTreeMap::<String, Vec<String>>::new();
    for (id, owner) in candidates {
        if owner != project && uuid::Uuid::parse_str(&owner).is_ok() {
            groups.entry(owner).or_default().push(id);
        }
    }
    let mut archived = 0;
    let mut deferred = false;
    for (owner, roots) in groups {
        let already_cut = conn
            .prepare_cached("SELECT 1 FROM feature_cuts WHERE feature_id=?1")
            .map_err(storage)?
            .exists([&owner])
            .map_err(storage)?;
        if already_cut {
            continue;
        }
        // A failed root can still be retried under its original identity.
        // Keep its write-side revisions until the root completes or is cancelled.
        if conn.prepare_cached(
            "SELECT 1 FROM main.governance_records WHERE id IN (SELECT value FROM json_each(?1))
               AND type='workflow_instance' AND json_extract(data,'$.status')='failed' LIMIT 1"
        ).map_err(storage)?.exists([json!(roots).to_string()]).map_err(storage)? {
            continue;
        }
        if !ready(conn, &roots)? {
            continue;
        }
        ownership(conn, &owner, &roots, None)?;
        if feature_records_busy(conn)? {
            continue;
        }
        package(conn, root, project, &owner, &roots, false)?;
        conn.execute(
            "INSERT OR IGNORE INTO feature_archive_cleanup VALUES(?1)",
            [&owner],
        )
        .map_err(storage)?;
        if let Some(_publication) = store.connection.archive_publication()? {
            feature_projection::cut(conn, root, &owner)?;
            archived += 1;
        } else {
            deferred = true;
        }
    }
    deferred |= !clean_archived_project(conn, store, runtime_idle)?;
    Ok((archived, deferred))
}

pub(super) fn feature_records_busy(conn: &Connection) -> Result<bool> {
    // A work item can finish before the linked improvement receives its feedback.
    let mut query = conn
        .prepare_cached(
            "SELECT 1 FROM main.executions
               WHERE session_id IN (SELECT id FROM temp.feature_sessions) AND writer_revoked=0
             UNION ALL SELECT 1 FROM main.turns WHERE session_id IN (SELECT id FROM temp.feature_sessions)
               AND status NOT IN ('completed','cancelled','failed')
             UNION ALL SELECT 1 FROM main.extension_operations
               JOIN temp.feature_extension_operations USING(extension_id,project_id,id) WHERE blocking=1
             UNION ALL SELECT 1 FROM main.governance_records WHERE id IN (SELECT id FROM temp.feature_records) AND (
                (type IN ('provider_poll_pending','provider_tool_intent','conversation_capture_intent',
                    'captured_experience_intent','sealed_command_intent','workflow_intent','worker_cleanup_intent')
                    AND json_extract(data,'$.status') IN ('prepared','capturing','captured'))
                OR (type IN ('platform_call','platform_test_cleanup','agent_context_call')
                    AND json_extract(data,'$.status') IN ('prepared','running'))
                OR (type IN ('worker_cleanup_work','controller_reply_work','platform_reply_work')
                    AND json_extract(data,'$.status')='pending')
                OR (type IN ('workflow_reconciliation','tool_call','workflow_change')
                    AND json_extract(data,'$.status') IN ('prepared','inspecting','retry_ready',
                       'dispatched','needs_reconciliation','waiting_quiescence'))
                OR (type='workflow_improvement_request'
                    AND json_extract(data,'$.lifecycle.archivable') IS NOT 1)
             ) LIMIT 1",
        )
        .map_err(storage)?;
    query.exists([]).map_err(storage)
}

pub(crate) fn ready(conn: &Connection, roots: &[String]) -> Result<bool> {
    let active = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM main.governance_records WHERE type='workflow_instance'
           AND json_extract(data,'$.root_instance_id') IN (SELECT value FROM json_each(?1))
           AND coalesce(json_extract(data,'$.status'),'') NOT IN ('completed','cancelled','failed'))
          OR EXISTS(SELECT 1 FROM main.governance_records WHERE type='workflow_controller'
           AND json_extract(data,'$.root_instance_id') IN (SELECT value FROM json_each(?1))
           AND coalesce(json_extract(data,'$.status'),'')!='closed')",
            [json!(roots).to_string()],
            |row| row.get::<_, bool>(0),
        )
        .map_err(storage)?;
    Ok(!active)
}

pub(super) fn manifest(root: &Path, feature: &str) -> Result<Value> {
    let mut archive = archive(root, feature)?;
    let file = archive.by_name("feature.json").map_err(storage)?;
    let result: Value = serde_json::from_reader(file).map_err(storage)?;
    require(
        result["format"] == FORMAT && result["feature_id"] == feature,
        "工作项 归档清单身份不符",
    )?;
    Ok(result)
}

pub(crate) fn recover_replacements(conn: &Connection, root: &Path) -> Result<()> {
    for (feature, digest) in archives(conn)? {
        let installed = pack_path(root, &feature)?;
        let previous = installed.with_extension("previous");
        reject_symlink(&previous)?;
        if previous.is_file() {
            let matches = |p: &Path| -> Result<bool> {
                Ok(p.is_file() && digest_reader(&mut File::open(p).map_err(storage)?)? == digest)
            };
            if matches(&installed)? {
                fs::remove_file(&previous).map_err(storage)?;
            } else {
                require(matches(&previous)?, "工作项包替换校验失败")?;
                fs::rename(&previous, &installed).map_err(storage)?;
            }
            File::open(installed.parent().unwrap())
                .and_then(|dir| dir.sync_all())
                .map_err(storage)?;
        }
    }
    Ok(())
}
