//! Re-read both project grants and the source for each delivery. No shared snapshot cache.
use super::*;
use devdesk_core::ports::AgentContextReader;

pub(super) fn preferences(conn: &rusqlite::Connection, project: &str) -> Result<RsiPreferences> {
    let row = load_table_filtered_params::<Value>(
        conn,
        "governance_records",
        "type='rsi_preferences' AND id=?1",
        &[&format!("rsi_preferences:{project}")],
    )?
    .pop()
    .map(ConfigurationRecord::from_storage)
    .transpose()?;
    let Some(row) = row else {
        return Ok(RsiPreferences::default());
    };
    require(
        row.scope == Scope::project(project)
            && row.content_hash == content_digest(&row.refs, &row.data),
        "项目授权无效",
    )?;
    row.decode()
}

fn candidates(root: &Path, pid: &str, subject: &str) -> Result<Vec<ConfigurationRecord>> {
    let path = SqliteStore::project_path(root, pid)?;
    let conn = connection_pool::ManagedConnection::read_only(&path.join("project.sqlite3"))?;
    if !preferences(&conn, pid)?.provide {
        return Ok(vec![]);
    }
    load_table_filtered_params(&conn,"governance_records",
        "id IN (SELECT id FROM governance_records WHERE type='rsi_observations' AND json_extract(data,'$.subject')=?1 AND json_extract(data,'$.classification')='general'
        ORDER BY created_at DESC,id LIMIT 32)",&[&subject])?.into_iter().map(ConfigurationRecord::from_storage).collect()
}

fn verify(reader: &Reader, pid: &str, row: &ConfigurationRecord) -> Result<Vec<Observation>> {
    let d = &row.data;
    require(
        row.scope == Scope::project(pid)
            && row.content_hash == content_digest(&row.refs, d)
            && d["project_id"] == pid
            && row.definition_id == d["snapshot_id"],
        "经验授权无效",
    )?;
    let fact = reader.role_experience_reference(
        pid,
        d["role"].as_str().unwrap_or_default(),
        &row.definition_id,
    )?;
    require(
        fact["integrity"] == "verified"
            && fact["content_digest"] == d["source_digest"]
            && fact["entry"]["agent_revision_id"] == d["agent_revision_id"]
            && fact["entry"]["agent_instance_id"] == d["agent_instance_id"]
            && fact["entry"]["restorable"] != false,
        "经验来源已撤回",
    )?;
    let state = SqliteStore::read_project_catalog(&reader.root, pid)?;
    let agent = state
        .state
        .configuration(d["agent_revision_id"].as_str().unwrap_or_default())?;
    require(
        !devdesk_core::configuration_retired(&state.state, agent)
            && state
                .state
                .validate_agent_rsi(&agent.data, &agent.refs, &agent.scope)?
                != AgentRsi::Disabled,
        "来源 Agent 已失效",
    )?;
    serde_json::from_value(d["observations"].clone()).map_err(storage)
}

pub(super) fn references(
    reader: &Reader,
    project: &str,
    subject: &str,
    task: &str,
) -> Result<Vec<ExperienceReference>> {
    let root = &reader.root;
    let path = SqliteStore::project_path(root, project)?;
    let conn = connection_pool::ManagedConnection::read_only(&path.join("project.sqlite3"))?;
    let prefs = preferences(&conn, project)?;
    if !prefs.receive || task.trim().is_empty() {
        return Ok(vec![]);
    }
    let (domains, enabled) = domain_packages::experience_domains(root)?;
    let domain = domains.get(project);
    if domain.is_some_and(|d| !enabled.contains(d)) {
        return Ok(vec![]);
    }
    let projects = project_sources(root, false)?;
    if !projects.iter().any(|p| p.id == project) {
        return Ok(vec![]);
    }
    let mut seen = prefs.blocked;
    let mut refs = Vec::new();
    for p in projects
        .iter()
        .filter(|p| p.id != project && domains.get(&p.id) == domain)
    {
        let Ok(rows) = candidates(root, &p.id, subject) else {
            continue;
        };
        for row in rows {
            let Ok(observations) = verify(reader, &p.id, &row) else {
                continue;
            };
            for observation in observations {
                if !seen.contains(&observation) && observation.relevant(task) {
                    seen.insert(observation.clone());
                    let digest = configuration_hash(&(
                        "rsi-reference/v1",
                        subject,
                        &p.id,
                        &row.content_hash,
                        row.revision,
                        &observation,
                    ));
                    refs.push(ExperienceReference {
                        observation,
                        revision: row.revision,
                        digest,
                    });
                    if refs.len() == 3 {
                        return Ok(refs);
                    }
                }
            }
        }
    }
    Ok(refs)
}

// Publication lives entirely in the source database. A reader only sees a committed
// revision. Installed methods retain local ownership after an ordinary withdrawal.
pub(super) fn methods(
    reader: &Reader,
    project: &str,
    subject: &str,
    installed: bool,
) -> Result<Vec<Value>> {
    let root = &reader.root;
    let (domains, enabled) = domain_packages::experience_domains(root)?;
    let domain = domains.get(project);
    let projects = project_sources(root, false)?;
    if domain.is_some_and(|d| !enabled.contains(d)) || !projects.iter().any(|p| p.id == project) {
        return Ok(vec![]);
    }
    let open = |id: &str| {
        let path = SqliteStore::project_path(root, id)?;
        connection_pool::ManagedConnection::read_only(&path.join("project.sqlite3"))
    };
    if !installed && !preferences(&*open(project)?, project)?.receive {
        return Ok(vec![]);
    }
    let mut result = Vec::new();
    for p in projects
        .iter()
        .filter(|p| p.id != project && domains.get(&p.id) == domain)
    {
        let Ok(conn) = open(&p.id) else { continue };
        if !installed && !preferences(&conn, &p.id).is_ok_and(|pref| pref.provide) {
            continue;
        }
        let Ok(rows) = load_table_filtered_params::<Value>(
            &conn,
            "governance_records",
            "type='rsi_publication' AND json_extract(data,'$.subject')=?1 AND json_extract(data,'$.status') IN ('published','withdrawn')",
            &[&subject],
        ) else {
            continue;
        };
        for row in rows
            .into_iter()
            .filter_map(|v| ConfigurationRecord::from_storage(v).ok())
        {
            let d = &row.data;
            if row.scope != Scope::project(&p.id)
                || row.content_hash != content_digest(&row.refs, d)
                || d["digest"]
                    != configuration_hash(&(
                        "rsi-method/v1",
                        &p.id,
                        &row.definition_id,
                        &d["candidate_digest"],
                        subject,
                        &d["body"],
                        &d["applies_when"],
                    ))
            {
                continue;
            }
            if !installed {
                if d["status"] != "published"
                    || !load_table_filtered_params::<Value>(
                        &conn,
                        "governance_records",
                        "id=?1",
                        &[&d["rollback_id"].as_str().unwrap_or_default()],
                    )
                    .is_ok_and(|v| v.is_empty())
                {
                    continue;
                }
                let Ok(catalog) = SqliteStore::read_project_catalog(root, &p.id) else {
                    continue;
                };
                let Ok(agent) = catalog
                    .state
                    .configuration(d["agent_ref"].as_str().unwrap_or_default())
                else {
                    continue;
                };
                if devdesk_core::configuration_retired(&catalog.state, agent)
                    || !catalog
                        .state
                        .validate_agent_rsi(&agent.data, &agent.refs, &agent.scope)
                        .is_ok_and(|r| r != AgentRsi::Disabled)
                {
                    continue;
                }
            }
            result.push(if installed {
                json!({"digest":d["digest"],"status":d["status"]})
            } else {
                json!({"digest":d["digest"],"body":d["body"],"applies_when":d["applies_when"]})
            });
        }
    }
    Ok(result)
}
