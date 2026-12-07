//! Read experience metadata and immutable snapshot text without rebuilding execution history.
use super::*;
use rusqlite::OptionalExtension;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn ensure_role_index(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_experience_agent_revision
         ON governance_records(json_extract(data,'$.agent_revision_id')) WHERE type='experience';",
    )
    .map_err(storage)
}

pub(super) fn source_path(root: &Path, project: &str) -> Result<PathBuf> {
    if project == GLOBAL_DISCUSSION_NAMESPACE {
        SqliteStore::global_discussion_path(root)
    } else {
        SqliteStore::project_path(root, project)
    }
}

#[derive(Default)]
pub(super) struct DeletedExperiences {
    snapshots: BTreeSet<(Id, Id, Id)>,
    turns: BTreeSet<(Id, Id, Id, Id)>,
}

impl DeletedExperiences {
    pub(super) fn contains(&self, row: &Value) -> bool {
        let (Some(agent), Some(project), Some(snapshot)) = (
            row["agent_instance_id"].as_str(),
            row["project_id"].as_str(),
            row["snapshot_id"].as_str(),
        ) else {
            return false;
        };
        self.snapshots
            .contains(&(agent.into(), project.into(), snapshot.into()))
            || devdesk_core::experience_directory::discussion_turn(row).is_some_and(
                |(session, turn)| {
                    self.turns.contains(&(
                        agent.into(),
                        project.into(),
                        session.into(),
                        turn.into(),
                    ))
                },
            )
    }
}

pub(super) fn deleted(root: &Path, agent: Option<&str>) -> Result<DeletedExperiences> {
    let conn = connection_pool::ManagedConnection::read_only(&root.join("global.sqlite3"))?;
    let mut query = conn.prepare(
        "SELECT definition_id,json_extract(data,'$.source_project_id'),json_extract(data,'$.snapshot_id'),
                json_extract(data,'$.session_id'),json_extract(data,'$.turn_id')
         FROM governance_records WHERE type='experience_deleted' AND (?1 IS NULL OR definition_id=?1)",
    ).map_err(storage)?;
    let rows = query
        .query_map([agent], |r| {
            Ok((
                r.get::<_, Id>(0)?,
                r.get::<_, Id>(1)?,
                r.get::<_, Id>(2)?,
                r.get::<_, Option<Id>>(3)?,
                r.get::<_, Option<Id>>(4)?,
            ))
        })
        .map_err(storage)?;
    let mut deleted = DeletedExperiences::default();
    for row in rows {
        let (agent, project, snapshot, session, turn) = row.map_err(storage)?;
        if let (Some(session), Some(turn)) = (session, turn) {
            deleted
                .turns
                .insert((agent.clone(), project.clone(), session, turn));
        }
        deleted.snapshots.insert((agent, project, snapshot));
    }
    Ok(deleted)
}

fn entity_display(
    conn: &rusqlite::Connection,
    project: &str,
    owner: &str,
    name_relation: Option<&str>,
) -> Result<Value> {
    let mut query = conn
        .prepare_cached(
            "SELECT json_extract(data,'$.payload') FROM governance_records
             WHERE id=?1 AND type='domain_entity' AND owner_project=?2",
        )
        .map_err(storage)?;
    let mut payload = |id: &str| -> Result<Option<Value>> {
        query
            .query_row([domain_entity_key(project, id).as_str(), project], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .map_err(storage)?
            .map(|raw| serde_json::from_str(&raw).map_err(storage))
            .transpose()
    };
    let Some(entity) = payload(owner)? else {
        return Ok(Value::Null);
    };
    let mut display = json!({
        "name": entity["data"]["title"].as_str(),
        "owner_type": entity["type_ref"]
    });
    // A domain may ask to show the title of one related object. Use only
    // the stored relationship and resolve it in the same project.
    if let Some(relation) = name_relation
        && let Some([related]) = entity["relations"][relation].as_array().map(Vec::as_slice)
        && let Some(id) = related.as_str()
        && let Some(target) = payload(id)?
    {
        display["name_owner"] = json!({"id": id, "type_ref": target["type_ref"]});
        if let Some(name) = target["data"]["title"].as_str() {
            display["name"] = json!(name);
        }
    }
    Ok(display)
}

pub(super) fn entries(
    root: &Path,
    project: Option<&str>,
    agent: Option<&str>,
    role: Option<&str>,
    snapshot: Option<&str>,
    name_relation: Option<&str>,
    summary_only: bool,
) -> Result<Vec<Value>> {
    let path = match project {
        None => root.join("global.sqlite3"),
        Some(id) => source_path(root, id)?.join("engineering.sqlite3"),
    };
    configuration_cache::read_only_snapshot(&path, |conn, catalog| {
        source_entries(
            conn,
            catalog,
            project,
            agent,
            role,
            snapshot,
            (name_relation, summary_only),
        )
    })
}

fn role_agent_names(conn: &rusqlite::Connection, role: &str) -> Result<BTreeMap<Id, String>> {
    let mut statement = conn
        .prepare_cached(
            "SELECT agent.reference,agent.name FROM source_definitions agent
             JOIN source_definitions role ON role.reference=json_extract(agent.refs,'$.role_ref')
             WHERE agent.type='agent' AND role.type='role' AND role.identity=?1",
        )
        .map_err(storage)?;
    statement
        .query_map([role], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

fn instance_metadata(conn: &rusqlite::Connection, id: &str) -> Result<Option<(Scope, bool)>> {
    let result = conn
        .prepare_cached(
            "SELECT instance.scope,NOT (
                EXISTS(SELECT 1 FROM governance_records t
                       WHERE t.type IN ('agent_instance_retirement','role_retirement')
                         AND t.definition_id=instance.definition_id)
                OR EXISTS(SELECT 1 FROM governance_records t
                          JOIN governance_records source ON source.id=t.definition_id
                          WHERE t.type='configuration_retirement' AND source.type='agent_instance'
                            AND source.definition_id=instance.definition_id)
             ) FROM governance_records instance WHERE instance.id=?1 AND instance.type='agent_instance'",
        )
        .map_err(storage)?
        .query_row([id], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))
        .optional()
        .map_err(storage)?;
    result
        .map(|(scope, restorable)| {
            let scope = serde_json::from_str(&scope).map_err(storage)?;
            Ok((scope, restorable))
        })
        .transpose()
}

fn source_entries(
    conn: &rusqlite::Transaction<'_>,
    catalog: &configuration_cache::CatalogCache,
    project: Option<&str>,
    agent: Option<&str>,
    role: Option<&str>,
    snapshot: Option<&str>,
    (name_relation, summary_only): (Option<&str>, bool),
) -> Result<Vec<Value>> {
    let summary_agents = role
        .filter(|_| project.is_some() && summary_only)
        .map(|role| role_agent_names(conn, role))
        .transpose()?;
    if summary_agents.as_ref().is_some_and(BTreeMap::is_empty) {
        return Ok(Vec::new());
    }
    let agent_refs = summary_agents
        .as_ref()
        .map(|agents| json!(agents).to_string());
    let sql = if project.is_none() {
        "SELECT data FROM governance_records WHERE type='experience' AND json_extract(data,'$.agent_instance_id')=?1 UNION ALL SELECT json_extract(data,'$.value') FROM governance_records WHERE type='experience_directory' AND definition_id=?1 AND json_extract(data,'$.value.agent_instance_id')=?1"
    } else if summary_agents.is_some() {
        "SELECT data FROM governance_records WHERE type='experience'
         AND json_extract(data,'$.agent_revision_id') IN (SELECT key FROM json_each(?3))
         AND (?1 IS NULL OR json_extract(data,'$.agent_instance_id')=?1) ORDER BY rowid"
    } else if agent.is_some() {
        "SELECT data FROM governance_records WHERE type='experience' AND json_extract(data,'$.agent_instance_id')=?1 ORDER BY rowid"
    } else {
        "SELECT data FROM governance_records WHERE type='experience' AND ?1 IS NULL ORDER BY rowid"
    };
    let sql = format!(
        "WITH entries(data) AS ({sql})
         SELECT json_remove(json_set(data,'$.history_count',coalesce(json_extract(data,'$.history_count'),json_array_length(data,'$.history'),0)),'$.history') FROM entries
         WHERE ?2 IS NULL OR json_extract(data,'$.snapshot_id')=?2
         UNION ALL
         SELECT h.value FROM entries,json_each(entries.data,'$.history') h
         WHERE ?2 IS NOT NULL AND json_extract(h.value,'$.snapshot_id')=?2"
    );
    let mut query = conn.prepare_cached(&sql).map_err(storage)?;
    let mut params: Vec<&dyn rusqlite::ToSql> = vec![&agent, &snapshot];
    if let Some(refs) = &agent_refs {
        params.push(refs);
    }
    let rows = query
        .query_map(params.as_slice(), |r| r.get::<_, String>(0))
        .map_err(storage)?
        .map(|v| serde_json::from_str::<Value>(&v.map_err(storage)?).map_err(storage))
        .collect::<Result<Vec<_>>>()?;
    let Some(project) = project else {
        return Ok(rows);
    };
    if rows.is_empty() {
        return Ok(rows);
    }
    // Match the historical role before rebuilding any execution binding.
    // Both role membership and reconstruction use this source read transaction.
    let complete_catalog = role.is_none() || summary_agents.is_none();
    let mut source_catalog = complete_catalog
        .then(|| catalog.read_in_snapshot(conn, true))
        .transpose()?;
    let mut instances = BTreeMap::new();
    let mut memo = Default::default();
    let mut bindings = std::collections::BTreeMap::<String, Value>::new();
    let mut work_names = std::collections::BTreeMap::new();
    let mut selected = Vec::new();
    for mut row in rows {
        let role_agent = if let (Some(role), true) = (role, complete_catalog) {
            let catalog = source_catalog.as_ref().expect("full experience catalog");
            let Some(agent) = row["agent_revision_id"]
                .as_str()
                .and_then(|id| catalog.record(id))
                .filter(|agent| agent.r#type == "agent")
            else {
                continue;
            };
            let matches = agent
                .refs
                .get("role_ref")
                .and_then(Value::as_str)
                .and_then(|id| catalog.record(id))
                .is_some_and(|source| source.r#type == "role" && source.definition_id == role);
            if !matches {
                continue;
            }
            Some(agent.name.clone())
        } else {
            None
        };
        if summary_only && let Some(object) = row.as_object_mut() {
            object.remove("binding");
        }
        let binding =
            (row["binding"]["$source"] == "runtime_binding").then(|| row["binding"].take());
        if source_catalog.is_none() && source_views::uses_source_codec(&row) {
            source_catalog = Some(catalog.read_in_snapshot(conn, true)?);
        }
        let fallback = EngineeringState::default();
        let state = source_catalog
            .as_ref()
            .map_or(&fallback, |source| &source.state);
        row = source_views::restore_with(state, &row, &mut memo)?;
        if let Some(binding) = binding {
            // Captures from the same runtime share identical frozen bindings.
            // Keep this cache local to a source snapshot and bound its size.
            let key = binding.to_string();
            row["binding"] = if let Some(restored) = bindings.get(&key) {
                restored.clone()
            } else {
                let restored = source_views::restore_with(state, &binding, &mut memo)?;
                if bindings.len() < 64 {
                    bindings.insert(key, restored.clone());
                }
                restored
            };
        }
        if let Some(agent_name) = role_agent {
            let catalog = source_catalog.as_ref().expect("full experience catalog");
            let instance = row["agent_instance_id"]
                .as_str()
                .and_then(|id| catalog.record(id))
                .filter(|instance| instance.r#type == "agent_instance");
            row["restorable"] = json!(
                instance
                    .is_some_and(|instance| !devdesk_core::configuration_retired(state, instance))
            );
            row["agent_name"] = json!(agent_name);
            if project == GLOBAL_DISCUSSION_NAMESPACE {
                row["origin_project_id"] =
                    json!(instance.and_then(|instance| instance.scope.project_id()));
            }
        } else if let Some(agents) = &summary_agents {
            let name = row["agent_revision_id"]
                .as_str()
                .and_then(|id| agents.get(id));
            let id = row["agent_instance_id"].as_str().unwrap_or("");
            let instance = match instances.entry(id.to_owned()) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(instance_metadata(conn, id)?)
                }
            };
            row["restorable"] = json!(instance.as_ref().is_some_and(|(_, restorable)| *restorable));
            row["agent_name"] = json!(name);
            if project == GLOBAL_DISCUSSION_NAMESPACE {
                row["origin_project_id"] =
                    json!(instance.as_ref().and_then(|(scope, _)| scope.project_id()));
            }
        }
        selected.push(row);
    }
    for row in &mut selected {
        row["availability"] = json!("available");
        if row["turn_id"].is_null() && !row["feature_id"].is_string() {
            // Some older entries predate turn metadata. The source store
            // still has the exact input link or completed capture receipt.
            let sql = match row["kind"].as_str() {
                Some("conversation_input") => Some(
                    "SELECT id FROM turns WHERE session_id=?1 AND input_snapshot=?2",
                ),
                Some("conversation_completed") => Some(
                    "SELECT json_extract(data,'$.turn_id') FROM governance_records
                     WHERE type='conversation_capture_intent' AND definition_id=?1
                     AND json_extract(data,'$.snapshot.id')=?2 AND json_type(data,'$.turn_id')='text'",
                ),
                _ => None,
            };
            if let (Some(sql), Some(session), Some(snapshot)) =
                (sql, row["session_id"].as_str(), row["snapshot_id"].as_str())
                && let Some(turn) = conn
                    .query_row(sql, [session, snapshot], |r| r.get::<_, Id>(0))
                    .optional()
                    .map_err(storage)?
            {
                row["turn_id"] = json!(turn);
            }
        }
        if project == GLOBAL_DISCUSSION_NAMESPACE {
            continue;
        }
        // The current display name is separate from the sealed experience and
        // its grouping key (one work item can have several discussion turns).
        let owner = &row["work_owner"];
        if owner["kind"] == "entity"
            && owner["project"] == project
            && let Some(id) = owner["id"].as_str()
        {
            let display = match work_names.entry(id.to_owned()) {
                std::collections::btree_map::Entry::Occupied(value) => value.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(entity_display(conn, project, id, name_relation)?)
                }
            };
            row["work_name"] = display["name"].clone();
            row["work_owner_type"] = display["owner_type"].clone();
            row["work_name_owner"] = display["name_owner"].clone();
        }
        let session = row["session_id"].as_str().unwrap_or("");
        let source:Option<String>=conn.query_row("SELECT data FROM governance_records WHERE type='configured_session' AND definition_id=?1 ORDER BY rowid LIMIT 1",[session],|r|r.get(0)).optional().map_err(storage)?;
        if let Some(source) = source {
            let source: Value = serde_json::from_str(&source).map_err(storage)?;
            for (target, field) in [
                ("workflow_instance_id", "instance_id"),
                ("step_execution_id", "execution_id"),
                ("plan_revision_id", "plan_revision_id"),
            ] {
                if row[target].is_null() {
                    row[target] = source[field].clone();
                }
            }
            let instance = row["workflow_instance_id"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            let needs_plan = row["plan_revision_id"].is_null();
            let workflow: Option<(String, Option<String>)> = conn
                .query_row(
                    "SELECT name,CASE WHEN ?2 THEN data END FROM governance_records WHERE id=?1",
                    rusqlite::params![instance, needs_plan],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(storage)?;
            let mut plans = std::collections::BTreeSet::new();
            if let Some((name, data)) = workflow {
                row["workflow_name"] = json!(name);
                if let Some(data) = data {
                    let data: Value = serde_json::from_str(&data).map_err(storage)?;
                    for step in data["steps"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|step| step["id"] == row["step_execution_id"])
                    {
                        if let Some(plan) = step["plan_revision_id"].as_str() {
                            plans.insert(plan.to_owned());
                        }
                    }
                }
            }
            if needs_plan {
                let mut query=conn.prepare("SELECT json_extract(data,'$.plan_revision_id') FROM governance_records WHERE type='workflow_execution_history' AND json_extract(data,'$.workflow_instance_id')=?1 AND json_extract(data,'$.id')=?2").map_err(storage)?;
                for plan in query
                    .query_map(
                        rusqlite::params![
                            instance,
                            row["step_execution_id"].as_str().unwrap_or("")
                        ],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .map_err(storage)?
                {
                    if let Some(plan) = plan.map_err(storage)? {
                        plans.insert(plan);
                    }
                }
                if plans.len() == 1 {
                    row["plan_revision_id"] = json!(plans.first());
                }
            }
        }
        if let Some((_, prefix)) =
            project_storage::snapshot_excerpt(conn, row["snapshot_id"].as_str().unwrap_or(""), 320)?
        {
            row["summary"] = json!(prefix);
        }
        // content_digest is already sealed in the immutable experience fact. Detail reads still verify the manifest.
    }
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_display_resolves_the_requested_relationship_in_the_source_project() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE governance_records (
                id TEXT PRIMARY KEY, type TEXT, owner_project TEXT, data TEXT
            );",
        )
        .unwrap();
        let insert = |project: &str, id: &str, payload: Value| {
            conn.execute(
                "INSERT INTO governance_records VALUES (?1, 'domain_entity', ?2, ?3)",
                [
                    domain_entity_key(project, id),
                    project.into(),
                    json!({"payload": payload}).to_string(),
                ],
            )
            .unwrap();
        };
        let child_type = "sample.check:1";
        let parent_type = "sample.order:1";
        insert(
            "project",
            "owner",
            json!({
                "type_ref": child_type,
                "data": {"title": "Inspect package"},
                "relations": {
                    "order": ["parent"],
                    "ambiguous": ["parent", "other"],
                    "foreign": ["outside"]
                }
            }),
        );
        insert(
            "project",
            "parent",
            json!({"type_ref": parent_type, "data": {"title": "Renamed order"}}),
        );
        insert(
            "other-project",
            "outside",
            json!({"type_ref": parent_type, "data": {"title": "Foreign order"}}),
        );

        assert_eq!(
            entity_display(&conn, "project", "owner", Some("order")).unwrap(),
            json!({
                "name": "Renamed order",
                "owner_type": child_type,
                "name_owner": {"id": "parent", "type_ref": parent_type}
            })
        );
        for relation in [None, Some("ambiguous"), Some("foreign"), Some("unknown")] {
            let display = entity_display(&conn, "project", "owner", relation).unwrap();
            assert_eq!(display["name"], "Inspect package");
            assert!(display["name_owner"].is_null());
        }
        assert!(
            entity_display(&conn, "other-project", "owner", Some("order"))
                .unwrap()
                .is_null()
        );
    }
}
