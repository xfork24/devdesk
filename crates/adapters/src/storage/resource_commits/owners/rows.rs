//! Owner-local rows. Structural commands use the project checkpoint and
//! invalidate a local generation by advancing the native record revision.
use super::*;

fn synchronize(db: &Connection, source: &Connection, instance: &str, rev: u64) -> Result<()> {
    let current: Option<u64> = db
        .query_row("SELECT revision FROM instance", [], |r| r.get(0))
        .optional()
        .map_err(storage)?;
    if current == Some(rev) {
        return Ok(());
    }
    let data:String=source.query_row("SELECT data FROM governance_records WHERE id=? AND type='workflow_instance' AND immutable=0",[instance],|r|r.get(0)).map_err(storage)?;
    let mut header: Value = serde_json::from_str(&data).map_err(storage)?;
    let steps = header
        .as_object_mut()
        .and_then(|h| h.remove("steps"))
        .ok_or_else(|| err("storage", "实例缺少步骤"))?;
    let plan = header["active_plan_revision_id"]
        .as_str()
        .map(str::to_owned);
    if let Some(id) = &plan {
        let body = header["plan"].take().to_string();
        db.execute("INSERT OR IGNORE INTO plans VALUES(?,?)", params![id, body])
            .map_err(storage)?;
        require(
            db.query_row(
                "SELECT body=? FROM plans WHERE id=?",
                params![body, id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(storage)?,
            "计划标识不能复用",
        )?;
    }
    let mut metadata = value(source, &ResourceKey::new("governance", instance))?
        .ok_or_else(|| err("storage", "实例记录缺失"))?;
    metadata
        .as_object_mut()
        .ok_or_else(|| err("storage", "实例记录格式错误"))?
        .remove("data");
    let head_version = current_revision(source, &ResourceKey::new("workflow_header", instance))?;
    db.execute(
        "INSERT OR REPLACE INTO instance VALUES(1,?,?,?,?,?)",
        params![
            rev,
            header.to_string(),
            plan,
            metadata.to_string(),
            head_version
        ],
    )
    .map_err(storage)?;
    let mut remaining = db
        .prepare("SELECT id FROM steps")
        .map_err(storage)?
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(storage)?
        .collect::<rusqlite::Result<BTreeSet<_>>>()
        .map_err(storage)?;
    for (n, body) in steps
        .as_array()
        .ok_or_else(|| err("storage", "步骤格式错误"))?
        .iter()
        .enumerate()
    {
        let id = body["id"]
            .as_str()
            .ok_or_else(|| err("storage", "步骤身份缺失"))?;
        let key = json!([instance, id]).to_string();
        let version = current_revision(source, &ResourceKey::new("workflow_step", &key))?;
        let authority =
            current_revision(source, &ResourceKey::new("workflow_step_authority", &key))?;
        db.execute("INSERT INTO steps VALUES(?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET ordinal=excluded.ordinal,version=excluded.version,authority=excluded.authority,body=excluded.body WHERE steps.version!=excluded.version OR steps.ordinal!=excluded.ordinal OR steps.authority!=excluded.authority",params![id,n,version,authority,body.to_string()]).map_err(storage)?;
        remaining.remove(id);
    }
    for id in remaining {
        let v = current_revision(
            source,
            &ResourceKey::new("workflow_step", json!([instance, id]).to_string()),
        )?;
        db.execute(
            "INSERT OR IGNORE INTO history SELECT id,version,body FROM steps WHERE id=?",
            [&id],
        )
        .map_err(storage)?;
        db.execute(
            "INSERT OR REPLACE INTO tombstones VALUES(?,?)",
            params![id, v],
        )
        .map_err(storage)?;
        db.execute("DELETE FROM steps WHERE id=?", [id])
            .map_err(storage)?;
    }
    Ok(())
}

pub(super) fn apply(
    db: &Connection,
    source: &Connection,
    owner: &Owner,
    p: &PreparedChangeSet,
    writes: &[Option<SqlWrite>],
) -> Result<()> {
    for (c, write) in p.changes.iter().zip(writes) {
        let version = p.read_set.require(&c.resource)?;
        match (owner, c.resource.kind.as_str()) {
            (Owner::Material(id), "context") => {
                let previous: String = source
                    .query_row("SELECT owner_id FROM contexts WHERE id=?", [id], |r| {
                        r.get(0)
                    })
                    .map_err(storage)?;
                require(c.value["owner_id"] == previous, "背景归属不可改变")?;
                db.execute("INSERT INTO material VALUES(1,?,?) ON CONFLICT(singleton) DO UPDATE SET revision=excluded.revision,body=excluded.body",params![version+1,c.value.to_string()]).map_err(storage)?;
            }
            (Owner::Workflow(instance), "workflow_step") => {
                let revision:u64=source.query_row("SELECT revision FROM governance_records WHERE id=? AND type='workflow_instance' AND immutable=0",[instance],|r|r.get(0)).map_err(storage)?;
                synchronize(db, source, instance, revision)?;
                let id = c.value["id"].as_str().unwrap();
                let Some(SqlValue::Text(body)) = write.as_ref().and_then(|w| w.values.get(2))
                else {
                    return Err(err("storage", "步骤正文缺失"));
                };
                let previous: String = db
                    .query_row(
                        "SELECT body FROM steps WHERE id=? AND version=?",
                        params![id, version],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(storage)?
                    .ok_or_else(|| err("revision_conflict", "步骤已删除或被替换"))?;
                let old: Value = serde_json::from_str(&previous).map_err(storage)?;
                let new: Value = serde_json::from_str(body).map_err(storage)?;
                if old == new {
                    return Err(err("revision_conflict", "步骤未按原版本推进"));
                }
                let change = [
                    "status",
                    "plan_revision_id",
                    "input_digest",
                    "contract_digest",
                    "node_id",
                    "session_id",
                ]
                .into_iter()
                .any(|k| old[k] != new[k]);
                let n=db.execute("UPDATE steps SET version=version+1,authority=authority+?,body=? WHERE id=? AND version=? AND authority<=9223372036854775807-?",params![change,body,id,version,change]).map_err(storage)?;
                require(n == 1, "步骤版本耗尽")?;
                db.execute("UPDATE instance SET revision=revision+1", [])
                    .map_err(storage)?;
            }
            _ => {}
        }
    }
    Ok(())
}

// Compatibility for WorkflowHeaderFacts and WorkflowResources. Use a single
// owner snapshot, including the exact frozen plan. A concurrently advanced
// checkpoint or structural edit invalidates this shortcut, never its witnesses.
impl Owners {
    pub(crate) fn workflow(
        &self,
        pool: &ConnectionPool,
        keys: &[ResourceKey],
    ) -> Result<Option<Vec<ResourceSnapshot>>> {
        let [record, head, rest @ ..] = keys else {
            return Ok(None);
        };
        if record.kind != "governance"
            || head.kind != "workflow_header"
            || head.id != record.id
            || rest.len() > 1
        {
            return Ok(None);
        }
        let owner = Owner::Workflow(record.id.clone());
        let cursor = {
            let state = self.state.lock().map_err(storage)?;
            healthy(&state)?;
            let Some((&cursor, _)) = state
                .pending
                .iter()
                .rev()
                .find(|(_, e)| e.as_ref().is_some_and(|e| e.owner == owner))
            else {
                return Ok(None);
            };
            cursor
        };
        let selected = if let [step] = rest {
            if step.kind != "workflow_step" {
                return Ok(None);
            }
            let (id, execution): (String, String) =
                serde_json::from_str(&step.id).map_err(storage)?;
            if id != record.id {
                return Ok(None);
            }
            Some(execution)
        } else {
            None
        };
        let local = self.database(&owner)?;
        let db = local.read()?;
        db.execute_batch("BEGIN").map_err(storage)?;
        let latest: u64 = db
            .query_row("SELECT max(cursor) FROM outbox", [], |r| r.get(0))
            .map_err(storage)?;
        if latest != cursor {
            return Ok(None);
        }
        let source = pool.raw_read()?;
        let (revision,header,plan,meta,head_version):(u64,String,Option<String>,String,u64)=db.query_row(
            "SELECT revision,header,plans.body,metadata,head_version FROM instance LEFT JOIN plans ON plans.id=instance.plan",[],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).map_err(storage)?;
        let mut header: Value = serde_json::from_str(&header).map_err(storage)?;
        if let Some(plan) = plan {
            header["plan"] = serde_json::from_str(&plan).map_err(storage)?
        }
        let mut data = header.clone();
        let mut steps = Vec::new();
        let mut item = None;
        let mut stmt = db
            .prepare_cached("SELECT id,version,body FROM steps ORDER BY ordinal")
            .map_err(storage)?;
        let mut rows = stmt.query([]).map_err(storage)?;
        while let Some(row) = rows.next().map_err(storage)? {
            let body: String = row.get(2).map_err(storage)?;
            let value: Value = serde_json::from_str(&body).map_err(storage)?;
            if selected.as_ref() == Some(&row.get::<_, String>(0).map_err(storage)?) {
                item = Some((row.get::<_, u64>(1).map_err(storage)?, value.clone()));
            }
            steps.push(value);
        }
        drop(rows);
        drop(stmt);
        db.execute_batch("COMMIT").map_err(storage)?;
        data["steps"] = Value::Array(steps);
        let mut record_body: Value = serde_json::from_str(&meta).map_err(storage)?;
        let refs: References =
            serde_json::from_value(record_body["refs"].clone()).map_err(storage)?;
        record_body["revision"] = json!(revision);
        record_body["content_hash"] = json!(content_digest(&refs, &data));
        payload_store::restore_governance(&source, "workflow_instance", &mut data)?;
        payload_store::restore_step(&source, &mut header)?;
        record_body["data"] = data;
        let mut result = vec![
            ResourceSnapshot {
                resource: record.clone(),
                revision,
                value: Some(record_body),
            },
            ResourceSnapshot {
                resource: head.clone(),
                revision: head_version,
                value: Some(header),
            },
        ];
        if let [step] = rest {
            let Some((revision, mut value)) = item else {
                return Ok(None);
            };
            payload_store::restore_step(&source, &mut value)?;
            result.push(ResourceSnapshot {
                resource: step.clone(),
                revision,
                value: Some(value),
            });
        }
        Ok(Some(result))
    }
}
