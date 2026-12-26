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
    require(current.is_none_or(|v| v < rev), "拒绝以较旧的结构覆盖实例")?;
    let mut header: Value = serde_json::from_str(&data).map_err(storage)?;
    let steps = header
        .as_object_mut()
        .and_then(|h| h.remove("steps"))
        .ok_or_else(|| err("storage", "实例缺少步骤"))?;
    let _span = performance::Span::new("owner.initial_fill");
    // Structural revisions replace the frozen graph. Rebuild counters from
    // these exact rows after replacing the stage map, including tombstones.
    let graph:Option<String> = source.query_row(
        "SELECT coalesce(data->'$.plan.document.steps',(SELECT data->'$.steps' FROM source_definitions WHERE type='workflow' AND reference=coalesce(i.data->>'$.plan.workflow_ref',i.data->>'$.workflow_ref'))) FROM governance_records i WHERE id=?",
        [instance],|r| r.get(0)).map_err(storage)?;
    db.execute_batch(
        "INSERT INTO refreshing VALUES(1); DELETE FROM stage_map;DELETE FROM step_counts;",
    )
    .map_err(storage)?;
    db.execute("INSERT OR IGNORE INTO stage_map SELECT value->>'$.key',coalesce(value->>'$.stage','') FROM json_each(?) WHERE value->>'$.key' IS NOT NULL", [graph]).map_err(storage)?;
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
    let mut step_versions = source.prepare_cached(
        "SELECT resource_id,kind,revision FROM resource_versions WHERE kind IN ('workflow_step','workflow_step_authority') AND resource_id IN (SELECT json_array(?1,value->>'$.id') FROM json_each(?2))"
    ).map_err(storage)?.query_map(params![instance,steps.to_string()], |r| Ok(((r.get::<_,String>(0)?,r.get::<_,String>(1)?),r.get::<_,u64>(2)?))).map_err(storage)?
    .collect::<rusqlite::Result<BTreeMap<_,_>>>().map_err(storage)?;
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
        let version = step_versions
            .remove(&(key.clone(), "workflow_step".into()))
            .unwrap_or_default();
        let authority = step_versions
            .remove(&(key, "workflow_step_authority".into()))
            .unwrap_or_default();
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
    db.execute_batch("DELETE FROM refreshing; DELETE FROM step_counts;
        INSERT INTO step_counts SELECT coalesce(m.stage,''),coalesce(s.status,''),coalesce(s.body->>'$.provider_wait.state'='waiting',0),count(*) FROM steps s LEFT JOIN stage_map m ON m.step=s.body->>'$.step' GROUP BY 1,2,3;").map_err(storage)?;
    Ok(())
}

pub(super) fn apply(
    db: &Connection,
    source: &Connection,
    owner: &Owner,
    p: &PreparedChangeSet,
    writes: &[Option<SqlWrite>],
    instance_revision: Option<u64>,
) -> Result<Delta> {
    let mut delta = Delta::default();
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
                let revision = match instance_revision {
                    Some(rev) => rev,
                    None => current_revision(source, &ResourceKey::new("governance", instance))?,
                };
                require(revision > 0 && revision < i64::MAX as u64, "实例版本不可用")?;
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
                let (ordinal, authority): (u64, u64) = db
                    .query_row(
                        "SELECT ordinal,authority FROM steps WHERE id=?",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(storage)?;
                delta.step = Some(StepDelta {
                    instance: instance.clone(),
                    ordinal,
                    revision: revision + 1,
                    authority: authority + u64::from(change),
                    status_changed: old["status"] != new["status"],
                    body: body.clone(),
                    counts: String::new(),
                    display: workflow_projection::step_metadata(&c.value).to_string(),
                });
                delta.runtime = workflow_events::owner_event(
                    source,
                    instance,
                    p,
                    &old,
                    &new,
                    version + 1,
                    revision + 1,
                )?;
                let n=db.execute("UPDATE steps SET version=version+1,authority=authority+?,body=? WHERE id=? AND version=? AND authority<=9223372036854775807-?",params![change,body,id,version,change]).map_err(storage)?;
                require(n == 1, "步骤版本耗尽")?;
                delta.step.as_mut().unwrap().counts = rollup::local(db)?;
                db.execute("UPDATE instance SET revision=revision+1", [])
                    .map_err(storage)?;
            }
            _ => {}
        }
    }
    Ok(delta)
}
