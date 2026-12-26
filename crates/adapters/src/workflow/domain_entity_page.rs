//! One page of a project's domain entities with the workflow state of each owner.
//! Rows are filtered and ordered in SQL; the kernel decodes what it reads.
use crate::{connection_pool::ConnectionPool, *};
use devdesk_core::read_models::{DomainEntityPage, DomainEntityQuery, DomainEntityRow};
use rusqlite::params;

pub(crate) fn ensure_entity_index(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS domain_entity_index (
            entity_key TEXT NOT NULL REFERENCES governance_records(id) ON DELETE CASCADE,
            project_id TEXT NOT NULL,
            type_ref TEXT NOT NULL,
            field TEXT NOT NULL,
            text_value TEXT,
            num_value REAL,
            PRIMARY KEY(entity_key, field)
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS idx_domain_entity_index_text
            ON domain_entity_index(project_id, type_ref, field, text_value, entity_key)
            WHERE text_value IS NOT NULL;
        CREATE INDEX IF NOT EXISTS idx_domain_entity_index_num
            ON domain_entity_index(project_id, type_ref, field, num_value, entity_key)
            WHERE num_value IS NOT NULL;",
    )
    .map_err(storage)?;
    // Like the scalar index, this is a rebuildable projection, never an authority.
    // Keep edges in the same transaction as the record, including direct restores.
    if conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='domain_entity_relations')",
            [],
            |r| r.get::<_, bool>(0),
        )
        .map_err(storage)?
    {
        return Ok(());
    }
    let edges = "INSERT INTO domain_entity_relations(project_id,target,entity_key,field)
        SELECT DISTINCT e.owner_project, v.value, e.id, r.key FROM governance_records e
        JOIN json_each(json_extract(e.data,'$.payload'),'$.relations') r
        JOIN json_each(r.value) v
        WHERE e.type='domain_entity' AND e.owner_project IS NOT NULL
        AND coalesce(json_extract(e.data,'$.deleted'),0)=0";
    let tx = conn.unchecked_transaction().map_err(storage)?;
    tx.execute_batch(&format!(
        "
        CREATE TABLE domain_entity_relations(
            project_id TEXT NOT NULL, target TEXT NOT NULL,
            entity_key TEXT NOT NULL REFERENCES governance_records(id) ON DELETE CASCADE,
            field TEXT NOT NULL, PRIMARY KEY(project_id,target,field,entity_key)
        ) WITHOUT ROWID;
        CREATE INDEX relation_source ON domain_entity_relations(entity_key);
        {edges};
        CREATE TRIGGER entity_edges_insert AFTER INSERT ON governance_records
        WHEN NEW.type='domain_entity' BEGIN {edges} AND e.id=NEW.id; END;
        CREATE TRIGGER entity_edges_update AFTER UPDATE OF data ON governance_records
        WHEN NEW.type='domain_entity' BEGIN
          DELETE FROM domain_entity_relations WHERE entity_key=OLD.id;
          {edges} AND e.id=NEW.id;
        END;
    "
    ))
    .map_err(storage)?;
    tx.commit().map_err(storage)
}

pub(crate) fn sync_entity_index(conn: &Connection, record: &Value) -> Result<()> {
    let Some(entity_key) = record["id"].as_str() else {
        return Ok(());
    };
    conn.execute(
        "DELETE FROM domain_entity_index WHERE entity_key=?1",
        [entity_key],
    )
    .map_err(storage)?;
    if record["data"]["deleted"] == true {
        return Ok(());
    }
    let Some(entries) = record["data"]["index"].as_object() else {
        return Ok(());
    };
    if entries.is_empty() {
        return Ok(());
    }
    let Some(payload_raw) = record["data"]["payload"].as_str() else {
        return Ok(());
    };
    let entity: Value = serde_json::from_str(payload_raw).map_err(storage)?;
    let (Some(project_id), Some(type_ref)) =
        (entity["project_id"].as_str(), entity["type_ref"].as_str())
    else {
        return Ok(());
    };
    let mut stmt = conn
        .prepare_cached(
            "INSERT INTO domain_entity_index(entity_key, project_id, type_ref, field, text_value, num_value)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .map_err(storage)?;
    for (field, value) in entries {
        match value {
            Value::String(text) => {
                stmt.execute(params![
                    entity_key,
                    project_id,
                    type_ref,
                    field,
                    Some(text.as_str()),
                    Option::<f64>::None
                ])
                .map_err(storage)?;
            }
            Value::Number(num) => {
                if let Some(n) = num.as_f64() {
                    stmt.execute(params![
                        entity_key,
                        project_id,
                        type_ref,
                        field,
                        Option::<&str>::None,
                        Some(n)
                    ])
                    .map_err(storage)?;
                }
            }
            Value::Bool(flag) => {
                stmt.execute(params![
                    entity_key,
                    project_id,
                    type_ref,
                    field,
                    Option::<&str>::None,
                    Some(if *flag { 1.0 } else { 0.0 })
                ])
                .map_err(storage)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Root workflow instances of `owner` that have not reached a terminal status.
/// `owner` is a SQL expression for the owner id.
pub(crate) fn active_root_workflows(owner: &str, project: Option<&str>) -> String {
    let project = project.map_or_else(String::new, |project| {
        format!(" AND owner_project={project}")
    });
    format!(
        "EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_instance'{project} AND json_extract(data,'$.owner_id')={owner} AND json_extract(data,'$.parent_execution_id') IS NULL AND (owner_project IS NOT json_extract(data,'$.owner_id') OR json_extract(refs,'$.improvement_evaluation') IS NULL) AND json_extract(data,'$.status') NOT IN ('completed','cancelled'))"
    )
}

pub(super) fn page(
    pool: &ConnectionPool,
    project: Option<&str>,
    query: &DomainEntityQuery,
) -> Result<DomainEntityPage> {
    let project = project.ok_or_else(|| err("invalid_scope", "领域对象分页需要项目库"))?;
    let _span = performance::Span::new("read_model.domain_entity_page");
    let conn = pool.read()?;
    let tx = crate::connection_pool::read_transaction(&conn).map_err(storage)?;
    let cursor = crate::store_changes::cursor(&tx)?;
    let types = json!(query.types).to_string();
    let search = query.filter.search.as_ref();
    let fields = search.map(|search| json!(search.fields).to_string());
    let keys: Vec<_> = query
        .filter
        .ids
        .iter()
        .map(|id| devdesk_domain::domain_entity_key(project, id))
        .collect();
    let related =
        json!({"keys":keys, "targets":query.filter.related_to, "field":query.filter.relation})
            .to_string();
    // Drive point and edge lookups from their keys. Starting at the project
    // index would still decode every payload before testing membership.
    let mut source = "governance_records e";
    let mut order = "e.id";
    let mut relation = "";
    if !keys.is_empty() {
        source = "(SELECT DISTINCT value AS entity_key FROM json_each(?7,'$.keys')) wanted
            CROSS JOIN governance_records e ON e.id=wanted.entity_key";
    }
    if !query.filter.related_to.is_empty() {
        if keys.is_empty() && query.filter.related_to.len() == 1 && query.filter.relation.is_some()
        {
            source =
                "domain_entity_relations r CROSS JOIN governance_records e ON e.id=r.entity_key";
            relation = "AND r.project_id=?1 AND r.target=json_extract(?7,'$.targets[0]')
                        AND r.field=json_extract(?7,'$.field') AND r.entity_key>?3";
            order = "r.entity_key";
        } else {
            relation = "AND e.id IN (SELECT entity_key FROM domain_entity_relations
                WHERE project_id=?1 AND target IN (SELECT value FROM json_each(?7,'$.targets'))
                AND entity_key>?3 AND (json_extract(?7,'$.field') IS NULL OR field=json_extract(?7,'$.field')))";
        }
    }
    // The entity is inside the row as a JSON string; its id and type are read from there.
    let payload = "json_extract(e.data,'$.payload')";
    let owner = format!("json_extract({payload},'$.id')");
    let step_matches = |states: &str| {
        format!(
            "EXISTS(SELECT 1 FROM workflow_display_headers h
             JOIN workflow_display_steps s ON s.instance_id=h.instance_id
             WHERE json_extract(h.record,'$.data.root_instance_id')=i.id
             AND json_extract(h.record,'$.data.status') NOT IN ('completed','cancelled')
             AND json_extract(s.data,'$.status') IN ({states}))"
        )
    };
    let waiting = step_matches("'waiting_confirmation'");
    let blocked = step_matches("'failed','needs_reconciliation'");
    // rowid is the start order of the instances, which their updates do not change.
    let latest = format!(
        "SELECT json_patch(
           json_patch(json_object('id',i.id,'status',json_extract(i.data,'$.status'),'workflow_ref',coalesce(json_extract(i.data,'$.workflow_ref'),json_extract(i.data,'$.plan.workflow_ref'))),CASE WHEN {waiting} THEN '{{\"waiting_confirmation\":true}}' ELSE '{{}}' END),
           CASE WHEN {blocked} THEN '{{\"blocked\":true}}' ELSE '{{}}' END)
         FROM governance_records i WHERE i.type='workflow_instance' AND i.owner_project=?1
         AND json_extract(i.data,'$.owner_id')={owner}
         AND json_extract(i.data,'$.parent_execution_id') IS NULL ORDER BY i.rowid DESC LIMIT 1"
    );
    let index_join = query
        .filter
        .index
        .as_ref()
        .map(|index| {
            format!(
                "JOIN domain_entity_index x ON x.entity_key=e.id AND x.project_id=?1 AND x.type_ref IN (SELECT value FROM json_each(?2)) AND {}",
                index.predicate()
            )
        })
        .unwrap_or_default();
    let select = format!(
        "SELECT e.revision,{payload} AS payload,{} AS active,({latest}) AS last,e.rowid AS creation_order
         FROM {source} {index_join} WHERE e.type='domain_entity' AND e.owner_project=?1
         AND json_extract({payload},'$.type_ref') IN (SELECT value FROM json_each(?2)) AND e.id>?3
         AND (?5 IS NULL OR EXISTS (
           SELECT 1 FROM json_each({payload},'$.data') field
           WHERE field.key IN (SELECT value FROM json_each(?6)) AND field.type='text'
           AND instr(lower(field.value), lower(?5))>0))
         {relation} AND ?7 IS NOT NULL",
        active_root_workflows(&owner, Some("?1"))
    );
    let limit = i64::try_from(query.limit + 1)
        .map_err(|_| err("invalid_params", "领域对象分页超出限制"))?;
    let search = search.map(|search| search.text.trim());
    if let Some(window) = &query.filter.window {
        // The list and its counters refer to the same committed snapshot.
        let facts = format!(
            "WITH owners AS ({select}),
                  states AS (
                      SELECT *, coalesce(json_extract(last,'$.waiting_confirmation'),0) AS waiting,
                             coalesce(json_extract(last,'$.blocked'),0)
                                OR (NOT coalesce(json_extract(last,'$.waiting_confirmation'),0)
                                    AND coalesce(json_extract(last,'$.status') IN ('failed','interrupted','blocked','needs_reconciliation'),0)) AS blocked
                      FROM owners
                  )"
        );
        let matching = "CASE ?8 WHEN 'running' THEN active WHEN 'waiting_confirmation' THEN waiting WHEN 'blocked' THEN blocked ELSE 1 END";
        let counters = format!(
            "{facts}
             SELECT json_object('total',count(*),'running',coalesce(sum(active),0),
                                'waiting_confirmation',coalesce(sum(waiting),0),
                                'blocked',coalesce(sum(blocked),0),
                                'matching',coalesce(sum({matching}),0))
             FROM states WHERE ?4>0"
        );
        let args = params![
            project,
            types,
            "",
            limit,
            search,
            fields,
            related,
            window.activity
        ];
        let summary: String = tx
            .query_row(&counters, args, |row| row.get(0))
            .map_err(storage)?;
        let page_sql = format!(
            "{facts}
             SELECT revision,payload,active,last,creation_order FROM states
             WHERE {matching} ORDER BY creation_order DESC LIMIT ?4 OFFSET ?9"
        );
        let rows = {
            let mut statement = tx.prepare_cached(&page_sql).map_err(storage)?;
            read_rows(
                &mut statement,
                params![
                    project,
                    types,
                    "",
                    limit,
                    search,
                    fields,
                    related,
                    window.activity,
                    window.offset
                ],
            )?
        };
        tx.commit().map_err(storage)?;
        return Ok(finish_page(
            rows,
            query.limit,
            Some(serde_json::from_str(&summary).map_err(storage)?),
            cursor,
        ));
    }
    let mut statement = tx
        .prepare_cached(&format!("{select} ORDER BY {order} LIMIT ?4"))
        .map_err(storage)?;
    let rows = read_rows(
        &mut statement,
        params![
            project,
            types,
            query.after.as_deref().unwrap_or(""),
            limit,
            search,
            fields,
            related,
        ],
    )?;
    drop(statement);
    tx.commit().map_err(storage)?;
    Ok(finish_page(rows, query.limit, None, cursor))
}

fn read_rows(
    statement: &mut rusqlite::Statement<'_>,
    args: impl rusqlite::Params,
) -> Result<Vec<DomainEntityRow>> {
    statement
        .query_map(args, |row| {
            Ok(DomainEntityRow {
                revision: row.get(0)?,
                payload: row.get(1)?,
                active: row.get(2)?,
                last: row.get(3)?,
                creation_order: row.get(4)?,
            })
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)
}

fn finish_page(
    mut records: Vec<DomainEntityRow>,
    limit: usize,
    summary: Option<Value>,
    cursor: u64,
) -> DomainEntityPage {
    let more = records.len() > limit;
    records.truncate(limit);
    DomainEntityPage {
        records,
        more,
        summary,
        cursor,
    }
}
