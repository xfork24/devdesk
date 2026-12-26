use super::*;

/// Install only in the creation transaction of a fresh v68 project. Keep the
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
            "NOT EXISTS(SELECT 1 FROM owner_step_patch WHERE instance=NEW.id) AND NOT EXISTS(SELECT 1 FROM owner_merge WHERE instance=NEW.id) AND ",
        );
    }
    db.execute_batch(&schema).map_err(storage)?;
    db.execute_batch(include_str!("projection.sql"))
        .map_err(storage)?;
    Ok(())
}

pub(super) type Patches = BTreeMap<String, BTreeMap<u64, (u64, String)>>;
pub(super) fn patches(db: &Connection, selected: Option<&str>) -> Result<Patches> {
    let mut out = Patches::new();
    let mut q = db
        .prepare_cached(if selected.is_some() {
            "SELECT instance,ordinal,revision,body FROM main.owner_step_index WHERE instance=?"
        } else {
            "SELECT instance,ordinal,revision,body FROM main.owner_step_index"
        })
        .map_err(storage)?;
    let mut rows = q
        .query(rusqlite::params_from_iter(selected))
        .map_err(storage)?;
    while let Some(r) = rows.next().map_err(storage)? {
        out.entry(r.get(0).map_err(storage)?).or_default().insert(
            r.get(1).map_err(storage)?,
            (r.get(2).map_err(storage)?, r.get(3).map_err(storage)?),
        );
    }
    Ok(out)
}
// The structural digest fixes the plan, refs and original step order. Under
// the owner lease a given instance revision identifies exactly one delta.
pub(super) type Memo = BTreeMap<String, Arc<Assembled>>;
pub(super) struct Assembled {
    pub data: String,
    pub digest: String,
    pub revision: u64,
    pub base: String,
}
impl Owners {
    pub(super) fn resolved(
        &self,
        db: &Connection,
        id: &str,
        rows: BTreeMap<u64, (u64, String)>,
    ) -> Result<Arc<Assembled>> {
        let revision = rows
            .values()
            .map(|(rev, _)| *rev)
            .max()
            .ok_or_else(|| err("storage", "缺少步骤版本"))?;
        let base: String = db
            .cached_row(
                "SELECT content_hash FROM main.governance_records WHERE id=?",
                [id],
                |r| r.get(0),
            )
            .map_err(storage)?;
        if let Some(item) = self
            .memo
            .lock()
            .map_err(storage)?
            .get(id)
            .filter(|v| v.revision == revision && v.base == base)
            .cloned()
        {
            return Ok(item);
        }
        let (data, revision, digest) = assemble(db, id, rows)?;
        let item = Arc::new(Assembled {
            data,
            revision,
            digest,
            base,
        });
        if item.data.len() <= 8 * 1024 * 1024 {
            let mut memo = self.memo.lock().map_err(storage)?;
            memo.remove(id);
            let mut size = memo.values().map(|v| v.data.len()).sum::<usize>() + item.data.len();
            while (memo.len() >= 64 || size > 16 * 1024 * 1024)
                && let Some((_, old)) = memo.pop_first()
            {
                size -= old.data.len();
            }
            memo.insert(id.into(), item.clone());
        }
        Ok(item)
    }
}
fn assemble(
    db: &Connection,
    id: &str,
    rows: BTreeMap<u64, (u64, String)>,
) -> Result<(String, u64, String)> {
    let _span = performance::Span::new("owner.assemble");
    let (raw,refs,mut revision):(String,String,u64)=db.cached_row("SELECT data,refs,revision FROM main.governance_records WHERE id=? AND type='workflow_instance' AND immutable=0",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(storage)?;
    let mut data: Value = serde_json::from_str(&raw).map_err(storage)?;
    for (n, (rev, body)) in rows {
        let step: Value = serde_json::from_str(&body).map_err(storage)?;
        let old = &mut data["steps"][n as usize];
        require(
            old["id"].is_string() && old["id"] == step["id"],
            "步骤身份已改变",
        )?;
        *old = step;
        revision = revision.max(rev);
    }
    let _digest = performance::Span::new("owner.digest");
    let hash = content_digest(&serde_json::from_str(&refs).map_err(storage)?, &data);
    Ok((data.to_string(), revision, hash))
}
pub(crate) fn compact(pool: &ConnectionPool) -> Result<()> {
    let mut c = pool.raw_writer()?;
    if !c
        .cached_row("SELECT EXISTS(SELECT 1 FROM owner_step_index)", [], |r| {
            r.get::<_, bool>(0)
        })
        .map_err(storage)?
    {
        return Ok(());
    }
    let _span = performance::Span::new("owner.native_fold");
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    for (id, rows) in patches(&tx, None)? {
        let item = pool
            .owners()
            .ok_or_else(|| err("storage", "写入库已关闭"))?
            .resolved(&tx, &id, rows)?;
        let (data, rev, hash) = (&item.data, item.revision, item.digest.as_str());
        tx.execute("INSERT INTO owner_merge VALUES(?)", [&id])
            .map_err(storage)?;
        workflow_projection::advance_header(&tx, &id, hash)?;
        tx.execute(
            "UPDATE governance_records SET data=?,revision=?,content_hash=? WHERE id=?",
            params![data, rev, hash, id],
        )
        .map_err(storage)?;
        tx.execute("UPDATE workflow_display_headers SET record=json_set(record,'$.revision',?) WHERE instance_id=?",params![rev,id]).map_err(storage)?;
    }
    tx.execute_batch("DELETE FROM owner_merge; DELETE FROM owner_step_index")
        .map_err(storage)?;
    tx.commit().map_err(storage)
}
