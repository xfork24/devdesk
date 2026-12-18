//! A project-local, human-requested purge of a domain object's owned work.
use super::*;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const RECEIPT: &str = "domain-work-purge:";
const NO_DELETE_TRIGGERS: &[&str] = &[
    "governance_no_delete",
    "conversation_event_no_delete",
    "interaction_no_delete",
    "session_no_delete",
    "turn_no_delete",
    "extension_resource_guard_delete",
    "execution_no_delete",
    "snapshot_no_delete",
    "document_no_delete",
];

fn uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|id| id.to_string() == value)
}

fn receipt_key(project: &str, id: &str) -> String {
    format!(
        "{RECEIPT}{}",
        devdesk_domain::configuration_hash(&(project, id))
    )
}

pub(super) fn guard_entity_write(conn: &Connection, record: &Value) -> Result<()> {
    if record["type"] == "domain_entity"
        && let Some(payload) = record["data"]["payload"].as_str()
    {
        let entity: Value = serde_json::from_str(payload).map_err(storage)?;
        if let (Some(project), Some(id)) = (entity["project_id"].as_str(), entity["id"].as_str()) {
            guard_work_owner(conn, project, id)?;
        }
    }
    Ok(())
}

pub(super) fn guard_work_owner(conn: &Connection, project: &str, id: &str) -> Result<()> {
    let retired: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM operations WHERE id=?)",
            [receipt_key(project, id)],
            |row| row.get(0),
        )
        .map_err(storage)?;
    if retired {
        return Err(err("not_found", "永久删除的领域对象身份不能再次使用"));
    }
    Ok(())
}

fn rows(conn: &Connection, query: &str, args: impl rusqlite::Params) -> Result<Vec<String>> {
    conn.prepare(query)
        .map_err(storage)?
        .query_map(args, |row| row.get(0))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

fn identifiers(value: &str) -> impl Iterator<Item = &str> {
    std::iter::once(value).chain(
        value
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .filter(|part| part.len() >= 32),
    )
}

fn visit_strings(value: &Value, visit: &mut impl FnMut(&str)) {
    match value {
        Value::String(value) => visit(value),
        Value::Array(values) => values.iter().for_each(|value| visit_strings(value, visit)),
        Value::Object(values) => values
            .values()
            .for_each(|value| visit_strings(value, visit)),
        _ => {}
    }
}

pub(super) fn linked(value: &str, ids: &BTreeSet<String>) -> bool {
    identifiers(value).any(|part| ids.contains(part))
}

pub(super) fn direct_link(value: &Value, ids: &BTreeSet<String>) -> bool {
    let mut matched = false;
    visit_strings(value, &mut |text| matched |= linked(text, ids));
    matched
}

/// Use structured pointers for ownership. Do not use arbitrary requirements,
/// notes, evidence text, or references to shared catalog revisions as edges.
pub(super) fn ancestry(value: &Value, visit: &mut impl FnMut(&str)) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if matches!(
                    key.as_str(),
                    "value"
                        | "content"
                        | "rendered_input"
                        | "user_request"
                        | "initial_requirement"
                        | "reason"
                        | "summary"
                        | "input"
                        | "instructions"
                        | "body"
                        | "title"
                        | "output"
                        | "result"
                        | "outputs"
                        | "refs"
                        | "references"
                ) {
                    continue;
                }
                match value {
                    Value::String(text)
                        if matches!(
                            key.as_str(),
                            "id" | "target"
                                | "root"
                                | "owner"
                                | "work_owner"
                                | "session"
                                | "turn"
                                | "head_branch"
                                | "branch"
                                | "namespace"
                                | "resource_id"
                        ) || key.ends_with("_id") =>
                    {
                        visit(text)
                    }
                    Value::Array(_) | Value::Object(_) => ancestry(value, visit),
                    _ => {}
                }
            }
        }
        Value::Array(values) => values.iter().for_each(|value| ancestry(value, visit)),
        _ => {}
    }
}

struct Governance {
    id: String,
    kind: String,
    definition: String,
    revision: u64,
    data: Value,
}

fn governance(conn: &Connection, project: &str) -> Result<Vec<Governance>> {
    let _history = history_archive::read_scope();
    conn.prepare(
        "SELECT id,type,definition_id,revision,data FROM governance_records WHERE owner_project=?",
    )
    .map_err(storage)?
    .query_map([project], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get::<_, String>(4)?,
        ))
    })
    .map_err(storage)?
    .map(|row| {
        let (id, kind, definition, revision, data) = row.map_err(storage)?;
        let mut data: Value = serde_json::from_str(&data).map_err(storage)?;
        history_archive::json_body(conn, "governance_records", Some(&id), &mut data)?;
        if kind == "domain_entity"
            && let Some(payload) = data["payload"].as_str()
        {
            data["payload"] = serde_json::from_str(payload).map_err(storage)?;
        }
        Ok(Governance {
            id,
            kind,
            definition,
            revision,
            data,
        })
    })
    .collect()
}

pub(super) fn operational(kind: &str) -> bool {
    kind == "work_configuration"
        || !devdesk_core::catalog_kind(kind)
            && ([
                "workflow_",
                "platform_",
                "controller_",
                "conversation_",
                "provider_",
                "worker_",
                "configured_",
                "sealed_command_",
                "repository_effect_",
            ]
            .iter()
            .any(|prefix| kind.starts_with(prefix))
                || matches!(
                    kind,
                    "agent_session"
                        | "agent_platform_request"
                        | "formal_session_preparation"
                        | "captured_experience_intent"
                        | "workspace_continuation_checkpoint"
                        | "command_context"
                        | "typed_material"
                        | "experience"
                        | "permission_switch"
                        | "domain_workflow_binding"
                        | "domain_workflow_submission"
                        | "tool_call"
                        | "discussion_deleted"
                ))
}

fn payload_hashes(value: &Value, hashes: &mut BTreeSet<String>) {
    visit_strings(value, &mut |text| {
        for word in identifiers(text) {
            if word.len() == 64
                && word
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                hashes.insert(word.to_owned());
            }
        }
    });
}

fn temp_insert(conn: &Connection, kind: &str, ids: &BTreeSet<String>) -> Result<()> {
    let mut insert = conn
        .prepare("INSERT OR IGNORE INTO purge_work_ids(kind,id) VALUES (?1,?2)")
        .map_err(storage)?;
    for id in ids {
        insert.execute(params![kind, id]).map_err(storage)?;
    }
    Ok(())
}

fn set(conn: &Connection, query: &str) -> Result<BTreeSet<String>> {
    Ok(rows(conn, query, [])?.into_iter().collect())
}

fn purge_busy(project: &str, entity: &str, message: String, mut blocker: Value) -> Error {
    blocker["project_id"] = json!(project);
    blocker["entity_id"] = json!(entity);
    err("domain_entity_busy", message).with_context("domain.entity.purge", blocker)
}

fn select_extension_work(conn: &Connection, project: &str, entity: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO purge_work_ids
         SELECT 'extension_resource',json_array(extension_id,project_id,id) FROM extension_resources
         WHERE project_id=?1 AND owner_id IN (SELECT id FROM purge_work_ids WHERE kind='owner')",
        [project],
    )
    .map_err(storage)?;
    conn.execute(
        "INSERT INTO purge_work_ids SELECT 'extension_state',json_array(extension_id,key) FROM extension_state
         WHERE project_id=?1 AND owner_id IN (SELECT id FROM purge_work_ids WHERE kind='owner')",
        [project],
    ).map_err(storage)?;
    let owned = "(o.owner_id IN (SELECT id FROM purge_work_ids WHERE kind='owner') OR EXISTS(
        SELECT 1 FROM extension_resources r
        WHERE (r.extension_id,r.project_id,r.operation_id)=(o.extension_id,o.project_id,o.id)
          AND r.owner_id IN (SELECT id FROM purge_work_ids WHERE kind='owner')))";
    let busy = conn.query_row(
        &format!("SELECT extension_id,id,kind,status FROM extension_operations o
                  WHERE project_id=?1 AND (blocking OR review_required) AND {owned} ORDER BY extension_id,id LIMIT 1"),
        [project],
        |row| Ok(json!({
            "kind":"extension_operation","extension_id":row.get::<_, String>(0)?,
            "operation_id":row.get::<_, String>(1)?,"operation_name":row.get::<_, String>(2)?,
            "status":row.get::<_, String>(3)?
        })),
    ).optional().map_err(storage)?;
    if let Some(blocker) = busy {
        return Err(purge_busy(
            project,
            entity,
            format!(
                "领域扩展操作「{}」（{}）尚未收尾，当前状态为 {}。请核对后重试。",
                blocker["operation_name"].as_str().unwrap_or_default(),
                blocker["operation_id"].as_str().unwrap_or_default(),
                blocker["status"].as_str().unwrap_or_default()
            ),
            blocker,
        ));
    }
    conn.execute(
        &format!("INSERT INTO purge_work_ids
          SELECT 'extension_operation',json_array(o.extension_id,o.project_id,o.id) FROM extension_operations o
          WHERE o.project_id=?1 AND {owned} AND NOT EXISTS(
              SELECT 1 FROM extension_resources r
              WHERE (r.extension_id,r.project_id,r.operation_id)=(o.extension_id,o.project_id,o.id)
                AND r.owner_id NOT IN (SELECT id FROM purge_work_ids WHERE kind='owner'))"),
        [project],
    ).map_err(storage)?;
    Ok(())
}

fn require_quiescent_work(conn: &Connection, project: &str, entity: &str) -> Result<()> {
    // Keep the guard on physical writers, steps and dispatched effects. A workflow
    // header can remain running throughout a human approval.
    let writer = conn
        .query_row(
            "SELECT id,session_id,operation_id,status FROM executions WHERE writer_revoked=0
             AND session_id IN (SELECT id FROM purge_work_ids WHERE kind='session')
             ORDER BY id LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()
        .map_err(storage)?;
    if let Some((id, session, operation, status)) = writer {
        return Err(purge_busy(
            project,
            entity,
            format!(
                "执行 {id} 的写入权限尚未撤销（会话 {session}，状态 {status}）。请等待该执行释放写入权限后重试。"
            ),
            json!({"kind":"execution","execution_id":id,"session_id":session,"operation_id":operation,"status":status,"writer_revoked":false}),
        ));
    }

    let step = conn
        .query_row(
            "SELECT s.instance_id,s.execution_id,json_extract(s.data,'$.step'),
                (SELECT substr(json_extract(d.value,'$.name'),1,128)
                 FROM workflow_display_headers h
                 LEFT JOIN source_definitions w ON w.type='workflow'
                    AND w.reference=coalesce(json_extract(h.record,'$.data.plan.workflow_ref'),
                                             json_extract(h.record,'$.data.workflow_ref'))
                 JOIN json_each(coalesce(json_extract(h.record,'$.data.plan.document'),w.data),'$.steps') d
                 WHERE h.instance_id=s.instance_id AND json_extract(d.value,'$.key')=json_extract(s.data,'$.step'))
             FROM workflow_display_steps s
             WHERE s.instance_id IN (SELECT id FROM purge_work_ids WHERE kind='workflow')
               AND json_extract(s.data,'$.status')='running'
               AND NOT EXISTS(SELECT 1 FROM governance_records g WHERE g.type='workflow_instance'
                   AND json_extract(g.data,'$.parent_execution_id')=s.execution_id)
             ORDER BY s.instance_id,s.execution_id LIMIT 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?)),
        )
        .optional()
        .map_err(storage)?;
    if let Some((instance, execution, step, name)) = step {
        let label = name.as_deref().or(step.as_deref()).unwrap_or(&execution);
        return Err(purge_busy(
            project,
            entity,
            format!(
                "工作流 {instance} 的步骤「{label}」（执行 {execution}）仍标记为运行中。请等待该步骤停止后重试。"
            ),
            json!({"kind":"workflow_step","workflow_instance_id":instance,"execution_id":execution,"step":step,"step_name":label,"status":"running"}),
        ));
    }

    let platform = conn
        .query_row(
            "SELECT id,type,substr(coalesce(json_extract(data,'$.handler'),name),1,128),
                    json_extract(data,'$.status'),json_extract(data,'$.request.instance_id'),
                    json_extract(data,'$.root_instance_id')
             FROM governance_records WHERE id IN (SELECT id FROM purge_work_ids WHERE kind='governance')
               AND type IN ('platform_call','platform_publish_stage','platform_effect_intent','sealed_command_intent')
               AND json_extract(data,'$.status') IN ('prepared','dispatched','running')
             ORDER BY id LIMIT 1",
            [],
            |r| Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
            )),
        )
        .optional()
        .map_err(storage)?;
    if let Some((id, record_type, name, status, instance, root)) = platform {
        return Err(purge_busy(
            project,
            entity,
            format!(
                "平台操作「{name}」（{id}）尚未收尾，当前状态为 {status}。请等待该操作结束后重试。"
            ),
            json!({"kind":"platform_operation","operation_id":id,"record_type":record_type,"operation_name":name,
                "status":status,"workflow_instance_id":instance,"root_instance_id":root}),
        ));
    }
    Ok(())
}

fn detach_incoming(
    conn: &Connection,
    record: &Governance,
    owners: &BTreeSet<String>,
    rules: &Value,
) -> Result<()> {
    let mut entity = record.data["payload"].clone();
    let type_ref = entity["type_ref"].as_str().unwrap_or_default().to_owned();
    let allowed = &rules[&type_ref];
    let Some(relations) = entity["relations"].as_object_mut() else {
        return Ok(());
    };
    for (name, targets) in relations {
        if !direct_link(targets, owners) {
            continue;
        }
        if !strings(allowed).any(|rule| rule == name) {
            return Err(err(
                "domain_entity_in_use",
                "该对象仍是其他工作必需的关联项",
            ));
        }
        if let Some(targets) = targets.as_array_mut() {
            targets.retain(|target| target.as_str().is_none_or(|id| !owners.contains(id)));
        }
    }
    let revision = record
        .revision
        .checked_add(1)
        .ok_or_else(|| err("storage", "对象修订已用尽"))?;
    entity["revision"] = json!(revision);
    let mut data = record.data.clone();
    data["payload"] = json!(entity.to_string());
    let refs: String = conn
        .query_row(
            "SELECT refs FROM governance_records WHERE id=?",
            [&record.id],
            |row| row.get(0),
        )
        .map_err(storage)?;
    let refs: References = serde_json::from_str(&refs).map_err(storage)?;
    let hash = content_digest(&refs, &data);
    require(
        conn.execute(
            "UPDATE governance_records SET revision=?1,version=?1,data=?2,content_hash=?3
        WHERE id=?4 AND type='domain_entity' AND immutable=0",
            params![revision, data.to_string(), hash, record.id],
        )
        .map_err(storage)?
            == 1,
        "无法解除已冻结对象的关联",
    )
}

// The delegation ledger stores local tickets separately from entity-owned
// extension state. A peer's own project and its accepted work remain intact.
fn select_delegations(conn: &Connection, root: &str, ids: &mut BTreeSet<String>) -> Result<()> {
    let namespace = devdesk_core::workflow_delegation::NAMESPACE;
    let mut stmt = conn
        .prepare(
            "SELECT key,value->>'$.status' FROM extension_state WHERE extension_id=?1
        AND ((key LIKE 'out:%' AND value->>'$.root'=?2) OR
             (key LIKE 'in:%' AND value->>'$.target_root'=?2))",
        )
        .map_err(storage)?;
    let mut keys = vec![format!("root:{root}")];
    for item in stmt
        .query_map(params![namespace, root], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(storage)?
    {
        let (key, status) = item.map_err(storage)?;
        if !matches!(
            status.as_str(),
            "completed" | "accepted" | "cancelled" | "rejected" | "expired" | "failed"
        ) {
            return Err(err(
                "domain_entity_busy",
                "此工作还有未结束的委托，请先处理委托",
            ));
        }
        if let Some(id) = key.strip_prefix("out:") {
            ids.insert(id.to_owned());
            keys.push(format!("job:{id}"));
        } else if let Some(id) = key.strip_prefix("in:") {
            ids.insert(id.to_owned());
            keys.push(format!("package:{id}"));
            conn.execute("INSERT OR IGNORE INTO purge_work_ids SELECT 'extension_state',json_array(extension_id,key)
                FROM extension_state WHERE extension_id=?1 AND key LIKE 'parent:%' AND value->>'$.id'=?2", params![namespace,id]).map_err(storage)?;
        }
        keys.push(key);
    }
    for key in keys {
        conn.execute("INSERT OR IGNORE INTO purge_work_ids SELECT 'extension_state',json_array(extension_id,key)
           FROM extension_state WHERE extension_id=?1 AND key=?2", params![namespace,key]).map_err(storage)?;
    }
    Ok(())
}

// A single sealed archive may contain several runs of the same matter. Bring
// only that verified archive back into this transaction before computing the
// deletion closure. The online rows win, exactly as in the read projection.
// Replaying historic rows must not fire live workflow/dispatch triggers.
fn restore_root_pack(
    conn: &Connection,
    root: &Path,
    project: &str,
    id: &str,
) -> Result<Option<String>> {
    let pack: Option<(String, String)> = conn
        .query_row(
            "SELECT feature_id,digest FROM feature_archives WHERE project_id=?1 AND EXISTS
           (SELECT 1 FROM json_each(roots) WHERE value=?2)",
            params![project, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((owner, digest)) = pack else {
        return Ok(None);
    };
    let cut = conn
        .prepare("SELECT 1 FROM feature_cuts WHERE feature_id=?1")
        .map_err(storage)?
        .exists([&owner])
        .map_err(storage)?;
    if cut {
        let triggers = rows(
            conn,
            "SELECT json_array(name,sql,tbl_name) FROM sqlite_schema WHERE type='trigger'",
            [],
        )?;
        let mut restore = Vec::new();
        for row in triggers {
            let (name, sql, table): (String, String, String) =
                serde_json::from_str(&row).map_err(storage)?;
            if feature_projection::TABLES
                .iter()
                .any(|(name, _)| *name == table)
            {
                conn.execute_batch(&format!("DROP TRIGGER \"{}\"", name.replace('"', "\"\"")))
                    .map_err(storage)?;
                restore.push(sql);
            }
        }
        conn.execute_batch("PRAGMA defer_foreign_keys=ON")
            .map_err(storage)?;
        feature_pack::with_database(root, &owner, &digest, |archive| {
            feature_cache::merge(conn, archive, true)
        })?;
        for sql in restore {
            conn.execute_batch(&sql).map_err(storage)?;
        }
    }
    Ok(Some(owner))
}

// Keep the substring semantics of SQLite instr(), but scan each surviving
// record once instead of once per artifact or snapshot in a large archive.
fn preserve_references(
    conn: &Connection,
    candidates: &BTreeSet<String>,
    kind: &str,
    sql: &str,
) -> Result<()> {
    if candidates.is_empty() {
        return Ok(());
    }
    let patterns = candidates.iter().collect::<Vec<_>>();
    let matcher = aho_corasick::AhoCorasick::new(&patterns).map_err(storage)?;
    let mut query = conn.prepare(sql).map_err(storage)?;
    let mut rows = query.query([]).map_err(storage)?;
    let mut kept = BTreeSet::new();
    while let Some(row) = rows.next().map_err(storage)? {
        let bytes = row
            .get_ref(0)
            .map_err(storage)?
            .as_bytes()
            .map_err(storage)?;
        for found in matcher.find_overlapping_iter(bytes) {
            kept.insert(found.pattern().as_usize());
        }
    }
    drop(rows);
    let mut remove = conn
        .prepare_cached("DELETE FROM purge_work_ids WHERE kind=?1 AND id=?2")
        .map_err(storage)?;
    for i in kept {
        remove
            .execute(params![kind, patterns[i]])
            .map_err(storage)?;
    }
    Ok(())
}

fn prepare(conn: &Connection, project: &str, request: &Value) -> Result<Value> {
    require(
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=? AND execution_mode='live')",
            [project],
            |r| r.get(0),
        )
        .map_err(storage)?,
        "历史项目只读",
    )?;
    let id = request["id"].as_str().unwrap_or_default();
    let revision = request["revision"].as_u64().unwrap_or_default();
    let parent = request["type_ref"].as_str().unwrap_or_default();
    let child = request["child_type_ref"].as_str().unwrap_or_default();
    let relation = request["child_relation"].as_str().unwrap_or_default();
    let records = governance(conn, project)?;
    let entity_id = |record: &Governance| record.data["payload"]["id"].as_str().map(str::to_owned);
    let mut owners = BTreeSet::new();
    let mut selected = BTreeSet::new();
    let mut workflow_ids = BTreeSet::new();
    if request["by_root"] == true {
        let root = records
            .iter()
            .find(|r| {
                r.id == id
                    && r.kind == "workflow_instance"
                    && r.data["root_instance_id"] == id
                    && r.data["parent_execution_id"].is_null()
            })
            .ok_or_else(|| err("not_found", "项目中找不到此主流程，可能已经删除"))?;
        if root.revision != revision {
            return Err(err("revision_conflict", "工作进度已变化，请刷新后重试"));
        }
        if !matches!(
            root.data["status"].as_str(),
            Some("completed" | "cancelled" | "failed")
        ) {
            return Err(err(
                "domain_entity_busy",
                "请先停止流程，确认执行已结束后再删除",
            ));
        }
        workflow_ids.insert(id.to_owned());
        // A root and its subflows can belong to different entities. Delete
        // only entities exclusive to this run. A new run may also have a
        // sibling in an older archive that is not mounted in this transaction.
        let mut owned = BTreeSet::new();
        let mut shared = BTreeSet::new();
        for row in &records {
            if row.kind == "workflow_instance"
                && let Some(owner) = row.data["owner_id"].as_str()
            {
                if row.data["root_instance_id"] == id {
                    owned.insert(owner);
                } else {
                    shared.insert(owner);
                }
            }
        }
        let mut archived_elsewhere = conn.prepare_cached(
            "SELECT 1 FROM feature_pack_members m JOIN feature_archives a USING(feature_id)
             WHERE m.kind='owner' AND m.identity=?1 AND NOT EXISTS (SELECT 1 FROM json_each(a.roots) WHERE value=?2)"
        ).map_err(storage)?;
        for row in &records {
            if row.kind != "domain_entity" {
                continue;
            }
            let Some(owner) = row.data["payload"]["id"].as_str() else {
                continue;
            };
            let payload = &row.data["payload"];
            let tracking = owner == id && payload["data"]["execution"] == id;
            // An explicit grant is owned by its root and keyed by the
            // confirmation. Never infer ownership from the project alone.
            let grant = payload["data"]["kind"] == "workflow.delegation.authorization"
                && payload["data"]["root"] == id
                && payload["data"]["confirmation"] == owner
                && records
                    .iter()
                    .any(|r| r.kind == "workflow_confirmation" && r.id == owner);
            if owner != project
                && uuid(owner)
                && (tracking || grant || owned.contains(owner))
                && !shared.contains(owner)
                && !archived_elsewhere
                    .exists(params![owner, id])
                    .map_err(storage)?
            {
                owners.insert(owner.to_owned());
            }
        }
    } else {
        let target = records
            .iter()
            .find(|record| record.kind == "domain_entity" && record.data["payload"]["id"] == id)
            .ok_or_else(|| err("not_found", "领域对象不存在或已删除"))?;
        require(
            target.data["payload"]["type_ref"] == parent,
            "待删除对象的类型与请求不符",
        )?;
        if target.revision != revision {
            return Err(err("revision_conflict", "领域对象修订已变化，请刷新后重试"));
        }
        owners.insert(id.to_owned());
        for row in &records {
            if row.kind == "domain_entity"
                && row.data["payload"]["type_ref"] == child
                && row.data["payload"]["relations"][relation] == json!([id])
                && let Some(id) = entity_id(row)
            {
                owners.insert(id);
            }
        }
        for row in &records {
            if row.kind == "workflow_instance"
                && row.data["owner_id"]
                    .as_str()
                    .is_some_and(|owner| owners.contains(owner))
            {
                workflow_ids.insert(row.id.clone());
            }
        }
    }
    // Include children by the frozen root identity even if the workflow was
    // bound to another generated object.
    for row in &records {
        if row.kind == "workflow_instance"
            && row.data["root_instance_id"]
                .as_str()
                .is_some_and(|root| workflow_ids.contains(root))
        {
            workflow_ids.insert(row.id.clone());
        }
    }
    conn.execute_batch(
        "CREATE TEMP TABLE purge_work_ids(kind TEXT,id TEXT,PRIMARY KEY(kind,id)) WITHOUT ROWID",
    )
    .map_err(storage)?;
    temp_insert(conn, "owner", &owners)?;
    temp_insert(conn, "workflow", &workflow_ids)?;

    let mut ids = owners.clone();
    ids.extend(workflow_ids.iter().cloned());
    ids.extend(set(conn,"SELECT id FROM contexts WHERE owner_id IN (SELECT id FROM purge_work_ids WHERE kind='owner')")?);
    ids.extend(set(
        conn,
        "SELECT execution_id FROM workflow_display_steps WHERE instance_id IN
        (SELECT id FROM purge_work_ids WHERE kind='workflow')",
    )?);

    // A link in an input, a retry or a controller message is not proof of
    // ownership. Sibling runs of a shared entity can reference the deleted
    // run. Keep their direct execution and conversation identities outside
    // the reverse-link traversal, including when a pack was just restored.
    let mut retained = BTreeSet::new();
    for row in &records {
        if row.kind == "workflow_instance" && workflow_ids.contains(&row.id) {
            // Restoring an older pack may not restore the display index.
            ids.extend(
                row.data["steps"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|step| step["id"].as_str())
                    .map(str::to_owned),
            );
        } else if row.kind == "workflow_instance" {
            retained.insert(row.id.clone());
            for step in row.data["steps"].as_array().into_iter().flatten() {
                for field in ["id", "session_id", "turn_id"] {
                    if let Some(value) = step[field].as_str() {
                        retained.insert(value.to_owned());
                    }
                }
                if let Some(outputs) = step["outputs"].as_object() {
                    retained.extend(
                        outputs
                            .values()
                            .filter_map(Value::as_str)
                            .map(str::to_owned),
                    );
                }
            }
        }
    }
    for row in &records {
        if matches!(
            row.kind.as_str(),
            "workflow_controller" | "workflow_execution_history"
        ) && ["root_instance_id", "workflow_instance_id"]
            .iter()
            .any(|key| {
                row.data[*key]
                    .as_str()
                    .is_some_and(|id| retained.contains(id))
            })
        {
            retained.insert(row.id.clone());
            if row.kind == "workflow_execution_history" {
                retained.insert(row.definition.clone());
            }
        }
    }
    for row in &records {
        if matches!(
            row.kind.as_str(),
            "configured_session" | "controller_session"
        ) && ["instance_id", "controller_id"].iter().any(|key| {
            row.data[*key]
                .as_str()
                .is_some_and(|id| retained.contains(id))
        }) {
            retained.insert(row.definition.clone());
        }
    }
    let mut reverse = BTreeMap::<String, Vec<usize>>::new();
    for (index, row) in records.iter().enumerate() {
        if row.kind == "workflow_instance" {
            if workflow_ids.contains(&row.id) {
                selected.insert(index);
            }
            continue;
        }
        if row.kind == "domain_entity" {
            if entity_id(row).is_some_and(|id| owners.contains(&id)) {
                selected.insert(index);
            } else if let Some(origin) = row.data["payload"].get("origin") {
                ancestry(origin, &mut |text| {
                    for key in identifiers(text) {
                        reverse.entry(key.into()).or_default().push(index);
                    }
                });
            }
            continue;
        }
        if !operational(&row.kind)
            || retained.contains(&row.id)
            || retained.contains(&row.definition)
            || [
                "instance_id",
                "execution_id",
                "step_execution_id",
                "session_id",
                "turn_id",
            ]
            .iter()
            .any(|key| {
                row.data[*key]
                    .as_str()
                    .is_some_and(|id| retained.contains(id))
            })
            || row.data["root_instance_id"]
                .as_str()
                .is_some_and(|root| !workflow_ids.contains(root))
            || row.data["workflow_instance_id"]
                .as_str()
                .is_some_and(|root| !workflow_ids.contains(root))
        {
            continue;
        }
        let mut link = |text: &str| {
            for key in identifiers(text) {
                if key != project && !key.is_empty() {
                    reverse.entry(key.into()).or_default().push(index);
                }
            }
        };
        link(&row.definition);
        link(&row.id);
        ancestry(&row.data, &mut link);
    }

    let mut sessions = set(
        conn,
        "SELECT id FROM sessions WHERE owner_id IN
        (SELECT id FROM purge_work_ids WHERE kind='owner')",
    )?;
    let mut queue = VecDeque::from_iter(ids.iter().cloned());
    // Known ownership edges to sessions and turns let records with only a
    // conversation identity join the same closure.
    for index in &selected {
        queue.push_back(records[*index].id.clone());
    }
    let mut visited = BTreeSet::new();
    loop {
        sessions.retain(|sid| !retained.contains(sid));
        for session in &sessions {
            if ids.insert(session.clone()) {
                queue.push_back(session.clone());
            }
        }
        temp_insert(conn, "session", &sessions)?;
        for turn in rows(
            conn,
            "SELECT id FROM turns WHERE session_id IN
            (SELECT id FROM purge_work_ids WHERE kind='session')",
            [],
        )? {
            if ids.insert(turn.clone()) {
                queue.push_back(turn);
            }
        }
        let before = sessions.len();
        while let Some(key) = queue.pop_front() {
            if !visited.insert(key.clone()) {
                continue;
            }
            let Some(indices) = reverse.remove(&key) else {
                continue;
            };
            for index in indices {
                if !selected.insert(index) {
                    continue;
                }
                let row = &records[index];
                ids.insert(row.id.clone());
                queue.push_back(row.id.clone());
                if row.kind == "command_context" && ids.insert(row.definition.clone()) {
                    queue.push_back(row.definition.clone());
                }
                if row.kind == "domain_entity"
                    && let Some(entity) = entity_id(row)
                {
                    owners.insert(entity.clone());
                    ids.insert(entity.clone());
                    queue.push_back(entity);
                }
                if matches!(
                    row.kind.as_str(),
                    "agent_session" | "configured_session" | "controller_session"
                ) && uuid(&row.definition)
                {
                    sessions.insert(row.definition.clone());
                }
                if matches!(
                    row.kind.as_str(),
                    "workflow_controller"
                        | "workflow_execution_history"
                        | "conversation_open_intent"
                        | "formal_session_preparation"
                        | "configured_execution_task"
                        | "workflow_reconciliation_attempt"
                ) && let Some(session) = row.data["session_id"].as_str()
                {
                    sessions.insert(session.into());
                }
            }
        }
        if sessions.len() == before {
            break;
        }
    }
    temp_insert(conn, "owner", &owners)?;
    let governance_ids: BTreeSet<_> = selected
        .iter()
        .map(|index| records[*index].id.clone())
        .collect();
    temp_insert(conn, "governance", &governance_ids)?;
    select_extension_work(conn, project, id)?;
    if request["by_root"] == true {
        select_delegations(conn, id, &mut ids)?;
    }
    temp_insert(conn, "identity", &ids)?;
    require_quiescent_work(conn, project, id)?;
    for (index, row) in records.iter().enumerate() {
        if row.kind == "domain_entity"
            && !selected.contains(&index)
            && direct_link(&row.data["payload"]["relations"], &owners)
        {
            detach_incoming(conn, row, &owners, &request["optional_relations"])?;
        }
    }

    let mut snapshots = set(
        conn,
        "SELECT snapshot_id FROM sessions WHERE id IN
        (SELECT id FROM purge_work_ids WHERE kind='session') AND snapshot_id IS NOT NULL
        UNION SELECT input_snapshot FROM turns WHERE session_id IN
        (SELECT id FROM purge_work_ids WHERE kind='session') AND input_snapshot IS NOT NULL",
    )?;
    let mut operations = set(
        conn,
        "SELECT operation_id FROM executions WHERE session_id IN
        (SELECT id FROM purge_work_ids WHERE kind='session')
        UNION SELECT json_extract(id,'$[2]') FROM purge_work_ids WHERE kind='extension_operation'",
    )?;
    let mut artifacts = set(conn, "SELECT protocol_artifact FROM executions WHERE protocol_artifact IS NOT NULL AND session_id IN
        (SELECT id FROM purge_work_ids WHERE kind='session')
        UNION SELECT artifact_id FROM conversation_events WHERE artifact_id IS NOT NULL AND session_id IN
        (SELECT id FROM purge_work_ids WHERE kind='session')
        UNION SELECT artifact_id FROM proposals WHERE artifact_id IS NOT NULL AND session_id IN
        (SELECT id FROM purge_work_ids WHERE kind='session')")?;
    let mut hashes = BTreeSet::new();
    let mut experiences = BTreeSet::new();
    let mut documents = BTreeSet::new();
    for index in &selected {
        let row = &records[*index];
        payload_hashes(&row.data, &mut hashes);
        if row.kind == "experience" {
            experiences.insert(row.id.clone());
        }
        if row.kind == "sealed_command_intent" {
            let mut data = row.data.clone();
            payload_store::restore_governance(conn, &row.kind, &mut data)?;
            for change in data["changes"].as_array().into_iter().flatten() {
                let Some(id) = change["resource"]["id"].as_str() else {
                    continue;
                };
                match change["resource"]["kind"].as_str() {
                    Some("snapshot") => {
                        snapshots.insert(id.to_owned());
                    }
                    Some("document") => {
                        documents.insert(id.to_owned());
                        if let Some(artifact) = change["value"]["artifact_id"].as_str() {
                            artifacts.insert(artifact.to_owned());
                        }
                    }
                    _ => {}
                }
            }
        }
        for key in ["artifact_id", "protocol_artifact"] {
            if let Some(artifact) = row.data[key].as_str() {
                artifacts.insert(artifact.into());
            }
        }
        if let Some(artifact) = row.data["artifact"]["id"].as_str() {
            artifacts.insert(artifact.into());
        }
        for key in ["snapshot_id", "specification_snapshot_id"] {
            if let Some(snapshot) = row.data[key].as_str() {
                snapshots.insert(snapshot.into());
            }
        }
        for key in [
            "operation_id",
            "worker_operation_id",
            "runtime_operation_id",
        ] {
            if let Some(operation) = row.data[key].as_str() {
                operations.insert(operation.into());
            }
        }
        if let Some(list) = row.data["operations"].as_array() {
            operations.extend(list.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        for path in [
            "/action/Repository/id",
            "/action/DeliverySync/operation",
            "/completion/sync/operation_id",
            "/result/Ok/operation_id",
            "/receipt/operation_id",
        ] {
            if let Some(operation) = row.data.pointer(path).and_then(Value::as_str) {
                operations.insert(operation.to_owned());
            }
        }
    }
    temp_insert(conn, "document", &documents)?;
    temp_insert(conn, "snapshot", &snapshots)?;
    // Foreign-key relationships and live governance links make some artifacts
    // or snapshots shared. They stay reachable through the remaining owners.
    let retained_governance = "SELECT g.data FROM governance_records g WHERE g.id NOT IN
         (SELECT id FROM purge_work_ids WHERE kind='governance')";
    preserve_references(conn, &snapshots, "snapshot", retained_governance)?;
    conn.execute_batch("DELETE FROM purge_work_ids WHERE kind='snapshot' AND id IN (
        SELECT snapshot_id FROM sessions WHERE id NOT IN (SELECT id FROM purge_work_ids WHERE kind='session')
        UNION ALL SELECT input_snapshot FROM turns WHERE session_id NOT IN (SELECT id FROM purge_work_ids WHERE kind='session'))").map_err(storage)?;
    // Retaining a derived snapshot also retains its ancestors.
    while conn
        .execute(
            "DELETE FROM purge_work_ids WHERE kind='snapshot' AND id IN (
        SELECT inherited_from FROM snapshots WHERE inherited_from IS NOT NULL
        AND id NOT IN (SELECT id FROM purge_work_ids WHERE kind='snapshot'))",
            [],
        )
        .map_err(storage)?
        > 0
    {}
    snapshots = set(conn, "SELECT id FROM purge_work_ids WHERE kind='snapshot'")?;
    // An independently kept revision or snapshot still owns any document it references.
    while conn.execute("DELETE FROM purge_work_ids WHERE kind='document' AND (
        EXISTS(SELECT 1 FROM documents d WHERE (d.supersedes=purge_work_ids.id OR
          EXISTS(SELECT 1 FROM json_each(d.input_refs) WHERE value=purge_work_ids.id))
          AND d.id NOT IN(SELECT id FROM purge_work_ids WHERE kind='document')) OR
        EXISTS(SELECT 1 FROM snapshots s WHERE EXISTS(SELECT 1 FROM json_each(s.documents)
          WHERE value=purge_work_ids.id) AND s.id NOT IN(SELECT id FROM purge_work_ids WHERE kind='snapshot')))",
        []).map_err(storage)? > 0 {}
    ids.extend(set(
        conn,
        "SELECT id FROM purge_work_ids WHERE kind='document'",
    )?);
    ids.extend(snapshots.iter().cloned());
    ids.extend(operations.iter().cloned());
    for raw in rows(
        conn,
        "SELECT content FROM conversation_events WHERE session_id IN
        (SELECT id FROM purge_work_ids WHERE kind='session')",
        [],
    )? {
        let body = history_archive::text(conn, "conversation_events", None, raw)?;
        payload_hashes(&Value::String(body), &mut hashes);
    }
    temp_insert(conn, "artifact", &artifacts)?;
    preserve_references(conn, &artifacts, "artifact", retained_governance)?;
    preserve_references(
        conn,
        &artifacts,
        "artifact",
        "SELECT content FROM snapshots WHERE content IS NOT NULL AND id NOT IN
        (SELECT id FROM purge_work_ids WHERE kind='snapshot')",
    )?;
    conn.execute_batch("DELETE FROM purge_work_ids WHERE kind='artifact' AND id IN (
        SELECT artifact_id FROM documents WHERE id NOT IN (SELECT id FROM purge_work_ids WHERE kind='document')
        UNION ALL SELECT protocol_artifact FROM executions WHERE session_id NOT IN (SELECT id FROM purge_work_ids WHERE kind='session')
        UNION ALL SELECT artifact_id FROM conversation_events WHERE session_id NOT IN (SELECT id FROM purge_work_ids WHERE kind='session')
        UNION ALL SELECT artifact_id FROM proposals WHERE session_id NOT IN (SELECT id FROM purge_work_ids WHERE kind='session'))").map_err(storage)?;
    let files = rows(
        conn,
        "SELECT relative_path FROM artifacts WHERE id IN
        (SELECT id FROM purge_work_ids WHERE kind='artifact')",
        [],
    )?;
    hashes.extend(set(
        conn,
        "SELECT sha256 FROM artifacts WHERE id IN (SELECT id FROM purge_work_ids WHERE kind='artifact')",
    )?);
    ids.extend(set(
        conn,
        "SELECT id FROM purge_work_ids WHERE kind='artifact'",
    )?);

    let mut commands = BTreeSet::new();
    for index in &selected {
        let row = &records[*index];
        if row.kind == "command_context" {
            commands.insert(row.definition.clone());
        }
        for command in [
            row.data["command_id"].as_str(),
            row.data["command"]["command_id"].as_str(),
        ]
        .into_iter()
        .flatten()
        {
            commands.insert(command.to_owned());
        }
    }
    for raw in rows(
        conn,
        "SELECT json_array(id,result,versions) FROM operations WHERE id NOT LIKE 'domain-work-purge:%'",
        [],
    )? {
        let mut data: Value = serde_json::from_str(&raw).map_err(storage)?;
        let command = data[0].as_str().unwrap_or_default().to_owned();
        let mut result: Value =
            serde_json::from_str(data[1].as_str().unwrap_or("null")).map_err(storage)?;
        let archived = result.get(history_archive::KEY).is_some();
        history_archive::json_body(conn, "operations", Some(&command), &mut result)?;
        if archived {
            data[1] = json!(result.to_string());
        }
        if commands.contains(&command)
            || linked(&command, &ids)
            || direct_link(&data[1], &ids)
            || direct_link(&data[2], &ids)
        {
            commands.insert(command);
            payload_hashes(&data[1], &mut hashes);
        }
    }
    temp_insert(conn, "command", &commands)?;
    for raw in rows(conn, "SELECT json_array(id,target,detail) FROM events", [])? {
        let mut data: Value = serde_json::from_str(&raw).map_err(storage)?;
        data[2] = json!(history_archive::text(
            conn,
            "events",
            Some(&data[0].to_string()),
            data[2].as_str().unwrap_or_default().to_owned()
        )?);
        if direct_link(&data[1], &ids)
            || direct_link(&data[2], &ids)
            || data[2]
                .as_str()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .is_some_and(|detail| direct_link(&detail, &ids))
        {
            conn.execute(
                "INSERT INTO purge_work_ids VALUES('event',?1)",
                [data[0].to_string()],
            )
            .map_err(storage)?;
        }
    }
    let mut versions = conn
        .prepare("SELECT kind,resource_id FROM resource_versions")
        .map_err(storage)?;
    let versions = versions
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(storage)?;
    let obsolete: Vec<_> = versions
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?
        .into_iter()
        .filter(|(kind, key)| {
            !matches!(
                kind.as_str(),
                "extension_operation"
                    | "extension_resource"
                    | "extension_project_summary"
                    | "extension_state"
            ) && linked(key, &ids)
        })
        .collect();
    for (kind, key) in obsolete {
        conn.execute(
            "DELETE FROM resource_versions WHERE kind=?1 AND resource_id=?2",
            params![kind, key],
        )
        .map_err(storage)?;
    }

    // The immutable history triggers remain in place for ordinary commands.
    // This guarded SQLite transaction is the only path allowed to remove
    // owned history. DDL rolls back together with the deletions.
    let mut triggers = Vec::new();
    for name in NO_DELETE_TRIGGERS {
        let sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE name=?1 AND type='trigger'",
                [name],
                |r| r.get(0),
            )
            .map_err(storage)?;
        triggers.push(sql);
        conn.execute_batch(&format!("DROP TRIGGER {name}"))
            .map_err(storage)?;
    }
    conn.execute_batch("
DELETE FROM events WHERE CAST(id AS TEXT) IN (SELECT id FROM purge_work_ids WHERE kind='event');
DELETE FROM operations WHERE id IN (SELECT id FROM purge_work_ids WHERE kind='command');
DELETE FROM contexts WHERE owner_id IN (SELECT id FROM purge_work_ids WHERE kind='owner');
DELETE FROM orchestration_wakeups WHERE controller_id IN (SELECT id FROM purge_work_ids WHERE kind='governance');
DELETE FROM orchestration_leases WHERE controller_id IN (SELECT id FROM purge_work_ids WHERE kind='governance')
    OR owner_id IN (SELECT id FROM purge_work_ids WHERE kind='owner');
DELETE FROM workflow_display_steps WHERE instance_id IN (SELECT id FROM purge_work_ids WHERE kind='workflow');
DELETE FROM workflow_display_headers WHERE instance_id IN (SELECT id FROM purge_work_ids WHERE kind='workflow');
DELETE FROM resource_versions WHERE kind IN ('extension_resource','extension_operation','extension_state')
    AND EXISTS(SELECT 1 FROM purge_work_ids p WHERE p.kind=resource_versions.kind AND p.id=resource_versions.resource_id);
DELETE FROM extension_resources WHERE (extension_id,project_id,id) IN (
    SELECT json_extract(id,'$[0]'),json_extract(id,'$[1]'),json_extract(id,'$[2]')
    FROM purge_work_ids WHERE kind='extension_resource');
DELETE FROM extension_state WHERE (extension_id,key) IN (
    SELECT json_extract(id,'$[0]'),json_extract(id,'$[1]') FROM purge_work_ids WHERE kind='extension_state');
DELETE FROM extension_operations WHERE (extension_id,project_id,id) IN (
    SELECT json_extract(id,'$[0]'),json_extract(id,'$[1]'),json_extract(id,'$[2]')
    FROM purge_work_ids WHERE kind='extension_operation');
DELETE FROM interactions WHERE session_id IN (SELECT id FROM purge_work_ids WHERE kind='session');
DELETE FROM conversation_events WHERE session_id IN (SELECT id FROM purge_work_ids WHERE kind='session');
DELETE FROM proposals WHERE session_id IN (SELECT id FROM purge_work_ids WHERE kind='session');
DELETE FROM executions WHERE session_id IN (SELECT id FROM purge_work_ids WHERE kind='session');
DELETE FROM turns WHERE session_id IN (SELECT id FROM purge_work_ids WHERE kind='session');
DELETE FROM sessions WHERE id IN (SELECT id FROM purge_work_ids WHERE kind='session');
DELETE FROM snapshots WHERE id IN (SELECT id FROM purge_work_ids WHERE kind='snapshot');
DELETE FROM documents WHERE id IN (SELECT id FROM purge_work_ids WHERE kind='document');
DELETE FROM governance_records WHERE id IN (SELECT id FROM purge_work_ids WHERE kind='governance');
DELETE FROM artifacts WHERE id IN (SELECT id FROM purge_work_ids WHERE kind='artifact');
DROP TABLE purge_work_ids;
    ").map_err(storage)?;
    for sql in triggers {
        conn.execute_batch(&sql).map_err(storage)?;
    }
    Ok(
        json!({"owners":owners,"workflows":workflow_ids,"sessions":sessions,
        "operations":operations,"artifacts":files,"hashes":hashes,"experiences":experiences}),
    )
}

pub(super) fn remove_path(root: &Path, relative: &Path, directory: bool) -> Result<()> {
    let mut path = root.to_owned();
    for part in relative.components() {
        let std::path::Component::Normal(part) = part else {
            return Err(err("storage", "删除记录包含越界路径"));
        };
        path.push(part);
        reject_symlink(&path)?;
    }
    match fs::symlink_metadata(&path) {
        Ok(meta) if directory && meta.is_dir() => fs::remove_dir_all(path).map_err(|error| {
            let denied = error.kind() == std::io::ErrorKind::PermissionDenied;
            storage(error)
                .with_context("remove work directory", json!({"permission_denied":denied}))
        }),
        Ok(meta) if !directory && meta.is_file() => fs::remove_file(path).map_err(storage),
        Ok(_) => Err(err("storage", "删除记录包含不受支持的文件类型")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(storage(error)),
    }
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

impl SqliteStore {
    pub(super) fn purge_work(
        &self,
        request: &Value,
        repository_cleanup: &dyn Fn(&Value) -> Result<()>,
    ) -> Result<Value> {
        let project = self
            .project_id
            .as_deref()
            .ok_or_else(|| err("invalid_scope", "永久删除需要项目库"))?;
        let id = request["id"]
            .as_str()
            .filter(|id| uuid(id))
            .ok_or_else(|| err("invalid_params", "对象 ID 无效"))?;
        let by_root = request["by_root"] == true;
        let key = if by_root {
            receipt_key(project, &format!("root:{id}"))
        } else {
            receipt_key(project, id)
        };
        let fingerprint = devdesk_domain::configuration_hash(request);
        // Drain the old mounted readers before unlinking a pack.
        let publication = self.connection.archive_removal()?;
        let mut conn = self.connection.lock()?;
        conn.execute_batch("PRAGMA secure_delete=ON")
            .map_err(storage)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let old: Option<(String, String)> = tx
            .query_row(
                "SELECT fingerprint,result FROM operations WHERE id=?",
                [&key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(storage)?;
        if let Some((previous, plan)) = old {
            require(previous == fingerprint, "永久删除请求与原确认不一致")?;
            tx.commit().map_err(storage)?;
            drop(conn);
            drop(publication);
            if plan != "true" {
                self.finish_purge(&key, repository_cleanup)?;
            }
            return Ok(json!({"id":id,"deleted":true}));
        }
        feature_pack::initialize(&tx)?;
        feature_projection::initialize(&tx)?;
        let cursor = crate::store_changes::cursor(&tx)?;
        let pack = if by_root {
            restore_root_pack(&tx, &self.root, project, id)?
        } else {
            Some(id.to_owned())
        };
        let mut plan = prepare(&tx, project, request)?;
        if !by_root {
            feature_pack::include_purge_members(&tx, &self.root, id, &mut plan)?;
        }
        if let Some(owner) = pack
            && feature_pack::detach(&tx, &self.root, &owner)?
        {
            plan["feature_pack"] = json!(owner);
        }
        for owner in strings(&plan["owners"]).filter(|owner| by_root || *owner != id) {
            tx.execute(
                "INSERT OR IGNORE INTO operations(id,fingerprint,result) VALUES(?1,'','true')",
                [receipt_key(project, owner)],
            )
            .map_err(storage)?;
        }
        tx.execute(
            "INSERT INTO operations(id,fingerprint,result) VALUES(?1,?2,?3)",
            params![key, fingerprint, plan.to_string()],
        )
        .map_err(storage)?;
        // Emit a new, content-free invalidation after removing historical events.
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        tx.execute("INSERT INTO events(id,target,kind,detail,time) VALUES(?1,?2,'domain.work.purged','{}',?3)",
            params![cursor + 1, project, time]).map_err(storage)?;
        tx.commit().map_err(storage)?;
        drop(conn);
        drop(publication);
        self.changes.notify();
        self.finish_purge(&key, repository_cleanup)?;
        Ok(json!({"id":id,"deleted":true}))
    }

    fn finish_purge(
        &self,
        key: &str,
        repository_cleanup: &dyn Fn(&Value) -> Result<()>,
    ) -> Result<()> {
        let _cleanup = self
            .work_purge_cleanup
            .lock()
            .map_err(|error| err("storage", error.to_string()))?;
        let raw: String = self
            .connection
            .read()?
            .query_row("SELECT result FROM operations WHERE id=?", [key], |r| {
                r.get(0)
            })
            .map_err(storage)?;
        let plan: Value = serde_json::from_str(&raw).map_err(storage)?;
        if plan == true {
            return Ok(());
        }
        repository_cleanup(&plan)?;
        if let Some(feature) = plan["feature_pack"].as_str() {
            feature_pack::remove_pack(&self.root, feature)?;
        }
        for session in strings(&plan["sessions"]).filter(|id| uuid(id)) {
            remove_path(
                &self.root,
                &Path::new("execution/sessions").join(session),
                true,
            )?;
        }
        for operation in strings(&plan["operations"]).filter(|id| uuid(id)) {
            remove_path(
                &self.root,
                &Path::new("execution/tests").join(operation),
                true,
            )?;
        }
        for artifact in strings(&plan["artifacts"]) {
            let relative = Path::new(artifact);
            let partition = format!("project-{}", self.project_id.as_deref().unwrap_or_default());
            require(
                relative.starts_with(Path::new("artifacts").join(partition))
                    && relative.components().count() >= 4
                    && relative.extension().is_some(),
                "Artifact 删除路径越界",
            )?;
            remove_path(&self.root, relative, false)?;
        }
        let mut conn = self.connection.lock()?;
        conn.execute_batch("PRAGMA secure_delete=ON")
            .map_err(storage)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        payload_store::purge_unreferenced(&tx, &self.root, strings(&plan["hashes"]))?;
        history_archive::prune(&tx)?;
        tx.execute("UPDATE operations SET result='true' WHERE id=?", [key])
            .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(())
    }

    pub(super) fn finish_work_purges(
        &self,
        repository_cleanup: &dyn Fn(&Value) -> Result<()>,
    ) -> Result<()> {
        let pending = rows(
            &*self.connection.read()?,
            "SELECT id FROM operations WHERE id LIKE 'domain-work-purge:%' AND result!='true'",
            [],
        )?;
        for key in pending {
            self.finish_purge(&key, repository_cleanup)?;
        }
        Ok(())
    }
}

impl GlobalStore {
    pub fn purge_work_experience(&self, project: &str, experiences: &Value) -> Result<()> {
        if experiences.as_array().is_none_or(Vec::is_empty) {
            return Ok(());
        }
        let mut conn = self.connection.lock()?;
        conn.execute_batch("PRAGMA secure_delete=ON")
            .map_err(storage)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let scope = json!(Scope::project(project)).to_string();
        let ids = rows(
            &tx,
            "SELECT id FROM governance_records WHERE type='experience_directory'
            AND scope=?1 AND json_extract(data,'$.source_id') IN (SELECT value FROM json_each(?2))",
            params![scope, experiences.to_string()],
        )?;
        if ids.is_empty() {
            return Ok(());
        }
        let cursor = crate::store_changes::cursor(&tx)?;
        let trigger: String = tx
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE name='governance_no_delete'",
                [],
                |r| r.get(0),
            )
            .map_err(storage)?;
        tx.execute_batch("DROP TRIGGER governance_no_delete")
            .map_err(storage)?;
        for id in ids {
            tx.execute("DELETE FROM governance_records WHERE type='experience_directory' AND scope=?1 AND id=?2", params![scope,id]).map_err(storage)?;
            tx.execute("DELETE FROM operations WHERE id LIKE 'experience-directory-publish:%' AND json_extract(result,'$.id')=?1", [&id]).map_err(storage)?;
            tx.execute("DELETE FROM events WHERE target=?1 OR (kind='resource.changed' AND instr(detail,?1)>0)", [&id]).map_err(storage)?;
            tx.execute(
                "DELETE FROM resource_versions WHERE kind='governance' AND resource_id=?1",
                [&id],
            )
            .map_err(storage)?;
        }
        tx.execute_batch(&trigger).map_err(storage)?;
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        tx.execute("INSERT INTO events(id,target,kind,detail,time) VALUES(?1,?2,'resource.changed','[]',?3)",
            params![cursor+1,project,time]).map_err(storage)?;
        tx.commit().map_err(storage)
    }
}
