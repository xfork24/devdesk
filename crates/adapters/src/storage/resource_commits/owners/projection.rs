use super::*;

/// Install only in the creation transaction of a fresh v67 project. Keep the
/// exact v66 rules for native edits and structural changes. Never synthesize
/// executable SQL from a database supplied by a user.
pub(crate) fn install(db: &Connection) -> Result<()> {
    let baseline = include_str!("../../../../../../sql/project/schema.sql");
    let mut schema = baseline
        .trim_end()
        .strip_suffix("PRAGMA user_version=66;\nCOMMIT;")
        .ok_or_else(|| err("storage", "项目库结构版本已变化"))?
        .to_owned();
    for name in [
        "workflow_unique_steps_update",
        "workflow_step_version",
        "workflow_step_authority_update",
        "workflow_capacity_update",
    ] {
        let prefix = format!("CREATE TRIGGER {name} ");
        let start = schema
            .find(&prefix)
            .ok_or_else(|| err("storage", "流程触发器基线缺失"))?;
        let line = schema[start..].lines().next().unwrap();
        let offset = line
            .find(" WHEN NEW.type='workflow_instance'")
            .ok_or_else(|| err("storage", "流程触发条件已变化"))?;
        schema.insert_str(
            start + offset + " WHEN ".len(),
            "NOT EXISTS(SELECT 1 FROM owner_step_patch WHERE instance=NEW.id) AND ",
        );
    }
    db.execute_batch(&schema).map_err(storage)?;
    db.execute_batch(include_str!("projection.sql"))
        .map_err(storage)?;
    Ok(())
}

/// The ordinal is a lookup hint. Only the proof trigger can establish that
/// all other executions and header fields are unchanged.
pub(in crate::resource_commits) fn apply(
    db: &Connection,
    instance: &str,
    write: &SqlWrite,
) -> Result<()> {
    let [SqlValue::Text(_), SqlValue::Text(execution), body] = write.values.as_slice() else {
        return Err(err("storage", "无效步骤补丁"));
    };
    let ordinal:i64=db.prepare_cached("SELECT s.key FROM governance_records i,json_each(i.data,'$.steps') s WHERE i.id=?1 AND i.type='workflow_instance' AND json_extract(s.value,'$.id')=?2 LIMIT 1").map_err(storage)?
        .query_row(params![instance,execution],|r|r.get(0)).map_err(storage)?;
    db.execute(
        "INSERT INTO owner_step_patch(instance,execution,ordinal) VALUES(?,?,?)",
        params![instance, execution, ordinal],
    )
    .map_err(storage)?;
    let step=SqlWrite{sql:"SELECT refs,json_set(data,?2,json(?3)) FROM governance_records WHERE id=?1 AND type='workflow_instance'".into(),values:vec![SqlValue::Text(instance.to_owned()),SqlValue::Text(format!("$.steps[{ordinal}]")),body.clone()],instance:None};
    write_instance(db, instance, &step)?;
    db.execute("DELETE FROM owner_step_patch WHERE instance=?", [instance])
        .map_err(storage)?;
    Ok(())
}
