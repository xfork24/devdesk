use super::*;

pub(super) fn commit_once(
    conn: &mut Connection,
    prepared: &PreparedChangeSet,
    writes: &[Option<SqlWrite>],
    stored_result: &str,
    compact_versions: bool,
    dependencies: &[(usize, Option<std::collections::BTreeSet<String>>)],
    mut timing: Option<&mut performance::TransactionTiming>,
) -> Result<(CommitReceipt, bool)> {
    if let Some(receipt) = replay_on(conn, &prepared.command_id, &prepared.fingerprint)? {
        return Ok((receipt, false));
    }
    if let Some(timing) = timing.as_mut() {
        timing.beginning();
    }
    let transaction = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    if let Some(timing) = timing.as_mut() {
        timing.began();
    }
    let _span = performance::Span::new("resource.sql_transaction");
    let result = (|| -> Result<(CommitReceipt, bool)> {
        if let Some(receipt) = replay_on(&transaction, &prepared.command_id, &prepared.fingerprint)?
        {
            return Ok((receipt, false));
        }
        verify_read_set(&transaction, &prepared.read_set)?;
        let runtime_events = workflow_events::capture(&transaction, prepared)?;
        let mut versions = Vec::with_capacity(prepared.changes.len());
        for (change, write) in prepared.changes.iter().zip(writes) {
            let expected = prepared.read_set.require(&change.resource)?;
            if change.resource.kind == "governance" && change.value["type"] == "domain_entity" {
                crate::domain_work_purge::guard_entity_write(&transaction, &change.value)?;
            }
            if expected == 0
                && extension_ledger::record_table(&change.resource.kind).is_some()
                && let (Some(project), Some(owner)) = (
                    change.value["project_id"].as_str(),
                    change.value["owner_id"].as_str(),
                )
            {
                crate::domain_work_purge::guard_work_owner(&transaction, project, owner)?;
            }
            if change.resource.kind == "extension_state" {
                let (extension_id, key) = extension_state::identity(&change.resource)?;
                if change.value.is_null() {
                    require(
                        extension_state::remove(&transaction, &extension_id, &key)?,
                        "删除需要实际存在的扩展状态",
                    )?;
                } else {
                    let payload = change
                        .value
                        .get("value")
                        .ok_or_else(|| err("invalid_params", "扩展状态写入缺少 value"))?;
                    extension_state::write(
                        &transaction,
                        &extension_id,
                        &key,
                        payload,
                        prepared.time,
                    )?;
                    if change.value.get("owner_id").is_some()
                        || change.value.get("project_id").is_some()
                    {
                        let project = change.value["project_id"]
                            .as_str()
                            .filter(|value| !value.is_empty())
                            .ok_or_else(|| err("invalid_params", "归属状态缺少项目"))?;
                        let owner = change.value["owner_id"]
                            .as_str()
                            .filter(|value| !value.is_empty())
                            .ok_or_else(|| err("invalid_params", "归属状态缺少对象"))?;
                        domain_work_purge::guard_work_owner(&transaction, project, owner)?;
                        extension_state::bind_owner(
                            &transaction,
                            &extension_id,
                            &key,
                            project,
                            owner,
                        )?;
                    }
                }
                let revision = current_revision(&transaction, &change.resource)?;
                require(revision == expected + 1, "扩展状态未按原版本推进")?;
                versions.push(ResourceVersion {
                    resource: change.resource.clone(),
                    revision,
                });
                continue;
            }
            // Execution epochs also cover transitional writers. Their table
            // triggers advance exactly once for either kind of write.
            if !matches!(
                change.resource.kind.as_str(),
                "execution"
                    | "extension_operation"
                    | "extension_resource"
                    | "orchestration_lease"
                    | "orchestration_wakeup"
                    | "workflow_step"
                    | "workflow_step_replace"
                    | "workflow_step_restore"
                    | "workflow_step_delete"
                    | "workflow_step_create"
                    | "workflow_header"
            ) {
                if matches!(
                    change.resource.kind.as_str(),
                    "session"
                        | "turn"
                        | "interaction"
                        | "governance"
                        | "project"
                        | "context"
                        | "proposal"
                ) {
                    // Mixed-writer metadata is aligned only after the authoritative
                    // native epoch has been verified in this same SQL transaction.
                    transaction.execute("INSERT INTO resource_versions(kind,resource_id,revision) VALUES(?1,?2,?3) ON CONFLICT(kind,resource_id) DO UPDATE SET revision=excluded.revision",rusqlite::params![change.resource.kind,change.resource.id,expected]).map_err(sqlite_error)?;
                }
                transaction.execute("INSERT OR IGNORE INTO resource_versions(kind,resource_id,revision) VALUES(?1,?2,?3)",rusqlite::params![change.resource.kind,change.resource.id,expected]).map_err(sqlite_error)?;
                let updated = transaction.execute("UPDATE resource_versions SET revision=revision+1 WHERE kind=?1 AND resource_id=?2 AND revision=?3",rusqlite::params![change.resource.kind,change.resource.id,expected]).map_err(sqlite_error)?;
                if updated != 1 {
                    return Err(err("revision_conflict", "提交时资源版本已变化"));
                }
            }
            if let Some(write) = write {
                // Workbench directory reads use the configuration catalog version.
                if change.resource.kind == "setting"
                    && change
                        .resource
                        .id
                        .starts_with(catalog::REMOVED_PROJECT_PREFIX)
                    && (catalog::setting(&transaction, &change.resource.id)?
                        == Some(Value::Bool(true)))
                        != (change.value == Value::Bool(true))
                {
                    transaction
                        .execute(
                            "UPDATE catalog_clock SET revision=revision+1 WHERE id=1",
                            [],
                        )
                        .map_err(sqlite_error)?;
                }
                transaction
                    .prepare_cached(&write.sql)
                    .map_err(sqlite_error)?
                    .execute(rusqlite::params_from_iter(&write.values))
                    .map_err(sqlite_error)?;
            }
            if change.resource.kind == "governance" && change.value["type"] == "domain_entity" {
                crate::domain_entity_page::sync_entity_index(&transaction, &change.value)?;
            }
            if change.resource.kind == "configuration_reset" {
                crate::configuration_reset::apply(&transaction, &change.value)?;
            }
            if matches!(
                change.resource.kind.as_str(),
                "workflow_step"
                    | "workflow_step_replace"
                    | "workflow_step_restore"
                    | "workflow_step_delete"
                    | "workflow_step_create"
                    | "workflow_header"
            ) {
                let parent = if change.resource.kind == "workflow_header" {
                    change.resource.id.clone()
                } else {
                    serde_json::from_str::<(String, String)>(&change.resource.id)
                        .map_err(storage)?
                        .0
                };
                // Hash only this selected native record, after applying its field
                // patch inside the short SQL commit. No source compilation, whole
                // project comparison, or replacement of concurrent sibling steps.
                let (refs, data): (String, String) = transaction
                    .query_row(
                        "SELECT refs,data FROM governance_records WHERE id=?1",
                        [&parent],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(sqlite_error)?;
                let refs: References = serde_json::from_str(&refs).map_err(storage)?;
                let data: Value = serde_json::from_str(&data).map_err(storage)?;
                let digest = content_digest(&refs, &data);
                workflow_projection::advance_header(&transaction, &parent, &digest)?;
                transaction
                    .execute(
                        "UPDATE governance_records SET content_hash=?2 WHERE id=?1",
                        rusqlite::params![parent, digest],
                    )
                    .map_err(sqlite_error)?;
            }
            if matches!(
                change.resource.kind.as_str(),
                "execution"
                    | "extension_operation"
                    | "extension_resource"
                    | "orchestration_lease"
                    | "orchestration_wakeup"
                    | "workflow_step"
                    | "workflow_step_replace"
                    | "workflow_step_restore"
                    | "workflow_step_delete"
                    | "workflow_step_create"
                    | "workflow_header"
            ) && current_revision(&transaction, &change.resource)? != expected + 1
            {
                return Err(err("revision_conflict", "运行或代码事实未按原版本推进"));
            }
            versions.push(ResourceVersion {
                resource: change.resource.clone(),
                revision: if change.resource.kind == "source_head" {
                    current_revision(&transaction, &change.resource)?
                } else {
                    expected + 1
                },
            });
        }
        workflow_projection::commit(&transaction, prepared)?;
        workflow_events::append(&transaction, prepared, runtime_events)?;
        let encoded_versions = store_changes::encode_versions(&versions, compact_versions)?;
        for change in &prepared.changes {
            if change.resource.kind == "source_head" {
                let actual = value(&transaction, &change.resource)?;
                require(
                    actual
                        .as_ref()
                        .is_some_and(|actual| actual["reference"] == change.value["reference"]),
                    "源 head 与实际修订不一致",
                )?;
            }
        }
        transaction
            .execute(
                "INSERT INTO events(target,kind,detail,time) VALUES(?1,'resource.changed',?2,?3)",
                rusqlite::params![
                    prepared.changes[0].resource.id,
                    encoded_versions,
                    prepared.time
                ],
            )
            .map_err(sqlite_error)?;
        for (index, references) in dependencies {
            let change = &prepared.changes[*index];
            let digest = change.value["content_hash"]
                .as_str()
                .ok_or_else(|| err("storage", "治理记录缺少内容摘要"))?;
            source_dependencies::write(
                &transaction,
                &change.resource.id,
                digest,
                references.as_ref(),
            )?;
        }
        let cursor = transaction.last_insert_rowid() as u64;
        transaction
        .execute(
            "INSERT INTO operations(id,fingerprint,result,versions,cursor) VALUES(?1,?2,?3,?4,?5)",
            rusqlite::params![
                prepared.command_id,
                project_storage::stored_fingerprint(&prepared.fingerprint),
                stored_result,
                project_storage::EVENT_VERSIONS,
                cursor
            ],
        )
        .map_err(sqlite_error)?;
        Ok((
            CommitReceipt {
                result: prepared.result.clone(),
                versions,
                cursor,
            },
            true,
        ))
    })();
    match result {
        Ok((receipt, true)) => {
            if let Some(timing) = timing.as_mut() {
                timing.committing();
            }
            let committed = transaction.commit().map_err(sqlite_error);
            if let Some(timing) = timing.as_mut() {
                timing.commit_returned(committed.is_ok());
            }
            committed.map(|()| (receipt, true))
        }
        result => {
            // Observe the explicit rollback result without replacing the original
            // error or receipt. A failed rollback still returns through the pool's
            // existing autocommit/reuse checks, and is not reported as successful.
            if let Some(timing) = timing.as_mut() {
                timing.rolling_back();
            }
            let rolled_back = transaction.rollback();
            if let Some(timing) = timing.as_mut() {
                timing.rollback_returned(rolled_back.is_ok());
            }
            result
        }
    }
}

pub(crate) fn commit(
    pool: &ConnectionPool,
    prepared: &PreparedChangeSet,
) -> Result<(CommitReceipt, bool)> {
    resource_read_scope::invalidate(pool);
    prepared.validate()?;
    require(prepared.changes.len() <= 4096, "一次提交的资源过多")?;
    let _span = performance::Span::new("resource.commit");
    match replay(pool, &prepared.command_id, &prepared.fingerprint) {
        Ok(None) => {}
        outcome => {
            let result = outcome.map(|receipt| (receipt.unwrap(), false));
            if let Some(mut timing) =
                performance::TransactionTiming::new(pool.observation_id(), prepared, 0)
            {
                timing.finished(&result);
            }
            return result;
        }
    }
    // External bodies must stay reachable from preparation through SQLite commit.
    let _payload_writer = pool.payload_writer()?;
    let mut reset = None;
    if let Some(root) = pool.project_root()
        && prepared
            .changes
            .iter()
            .any(|change| change.resource.kind == "configuration_reset")
        && payload_store::enabled(&*pool.read()?)?
    {
        let mut packed = prepared.clone();
        for change in &mut packed.changes {
            if change.resource.kind == "configuration_reset" {
                configuration_reset::pack_evidence(root, &mut change.value)?;
            }
        }
        reset = Some(packed);
    }
    let prepared = reset.as_ref().unwrap_or(prepared);
    let (writes, stored_result, compact_versions, indexed) = prepare_writes(pool, prepared)?;
    let dependencies: Vec<_> = if indexed {
        prepared
            .changes
            .iter()
            .enumerate()
            .filter(|(_, change)| change.resource.kind == "governance")
            .map(|(index, change)| (index, source_dependencies::classify(&change.value["data"])))
            .collect()
    } else {
        Vec::new()
    };
    let checkout_deadline = Instant::now() + Duration::from_secs(2);
    let mut technical_spent = Duration::ZERO;
    for attempt in 0..16 {
        // Return the submit connection before backing off. A busy caller must
        // not occupy one of the bounded handles while other independent
        // commits wait for it; every attempt retains the original read set.
        let result = {
            let mut timing =
                performance::TransactionTiming::new(pool.observation_id(), prepared, attempt);
            let waiting = performance::Span::new("resource.submit_pool_wait");
            let connection = pool.lock_until(checkout_deadline);
            if let Err(error) = &connection
                && let Some(timing) = timing.as_mut()
            {
                timing.finished(&Err(error.clone()));
            }
            let mut conn = connection?;
            drop(waiting);
            if let Some(timing) = timing.as_mut() {
                timing.pool_acquired();
            }
            let started = Instant::now();
            let result = commit_once(
                &mut conn,
                prepared,
                &writes,
                &stored_result,
                compact_versions,
                &dependencies,
                timing.as_mut(),
            );
            if let Some(timing) = timing.as_mut() {
                timing.finished(&result);
            }
            technical_spent += started.elapsed();
            result
        };
        match result {
            Err(error)
                if error.code == "storage_busy"
                    && attempt < 15
                    && technical_spent < Duration::from_millis(500) =>
            {
                performance::record("resource.busy_retry", 0.0);
                let jitter = prepared
                    .command_id
                    .bytes()
                    .take(16)
                    .map(u64::from)
                    .sum::<u64>()
                    % 5;
                let backoff = Duration::from_millis(2 + attempt + jitter);
                std::thread::sleep(backoff);
                technical_spent += backoff;
            }
            result => return result,
        }
    }
    unreachable!("bounded transaction retry")
}
