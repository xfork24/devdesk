use super::*;

impl RuntimeQueueStore for SqliteStore {
    fn has_pending_tool_calls(&self) -> Result<bool> {
        store_changes::pending_tools(&*self.connection.raw_read()?)
    }
    fn provider_tool_intent_page(
        &self,
        after: Option<&str>,
    ) -> Result<devdesk_core::tool_calls::ToolCallPage> {
        tool_calls::provider_intents(&self.connection, after)
    }
    fn provider_poll_page(
        &self,
        after: Option<&str>,
    ) -> Result<devdesk_core::tool_calls::ToolCallPage> {
        tool_calls::provider_polls(&self.connection, after)
    }
    fn conversation_capture_page(
        &self,
        after: Option<&str>,
    ) -> Result<devdesk_core::tool_calls::ToolCallPage> {
        conversation_captures::page(&self.connection, after)
    }
    fn conversation_capture_facts(
        &self,
        session: &Session,
        turn: &str,
        terminal: &str,
        worker_boundary: u64,
    ) -> Result<devdesk_core::ConversationCaptureFacts> {
        conversation_captures::facts(&self.connection, session, turn, terminal, worker_boundary)
    }
    fn conversation_input_facts(
        &self,
        session: &Session,
        through_turn: Option<&str>,
    ) -> Result<devdesk_core::ConversationCaptureFacts> {
        conversation_captures::input(&self.connection, session, through_turn)
    }
    fn conversation_page(
        &self,
        queued: bool,
        after: Option<&str>,
    ) -> Result<devdesk_core::tool_calls::ToolCallPage> {
        conversation_reads::page(&self.connection, queued, after)
    }
    fn conversation_answers_pending(&self, turn: &str) -> Result<Vec<PendingInteraction>> {
        conversation_reads::answers(&self.connection, turn)
    }
    fn queued_conversations(
        &self,
        ids: &[Id],
    ) -> Result<Vec<devdesk_core::ports::QueuedConversation>> {
        conversation_reads::queued(&self.connection, ids)
    }
    fn conversation_runtime_facts(
        &self,
        turn: &str,
    ) -> Result<Option<devdesk_core::ConversationRuntimeFacts>> {
        for _ in 0..2 {
            let catalog = self.configuration_snapshot()?;
            match conversation_reads::runtime(&self.connection, &catalog, turn) {
                Err(error) if error.code == "catalog_refresh_required" => continue,
                result => return result,
            }
        }
        Err(err("revision_conflict", "会话引用的源目录持续变化，请重读"))
    }
    fn conversation_start_source(
        &self,
        turn: &str,
    ) -> Result<devdesk_core::ConversationStartSource> {
        for _ in 0..2 {
            let catalog = self.configuration_snapshot()?;
            match conversation_sources::source(&self.connection, &catalog, turn) {
                Err(error) if error.code == "catalog_refresh_required" => continue,
                result => return result,
            }
        }
        Err(err(
            "revision_conflict",
            "冻结派发引用的源目录持续变化，请重读",
        ))
    }
    fn context_call_page(
        &self,
        after: Option<&str>,
    ) -> Result<devdesk_core::tool_calls::ToolCallPage> {
        context_calls::page(&self.connection, after)
    }
    fn context_call_facts(&self, id: &str) -> Result<devdesk_core::ContextCallFacts> {
        for _ in 0..2 {
            let catalog = self.configuration_snapshot()?;
            match context_calls::facts(&self.connection, &catalog, id) {
                Err(error) if error.code == "catalog_refresh_required" => continue,
                result => return result,
            }
        }
        Err(err("revision_conflict", "上下文源目录持续变化，请重读"))
    }
    fn session_tool_use(&self, session: &str) -> Result<Vec<(String, u64, u64)>> {
        conversation_reads::tool_use(&self.connection, session)
    }
    fn runtime_record_page(
        &self,
        kind: &str,
        status: &str,
        after: Option<&str>,
    ) -> Result<devdesk_core::tool_calls::ToolCallPage> {
        if matches!(kind, "workflow_instance" | "workflow_controller") {
            return self.runtime_record_page_at(kind, status, after, &runtime_queries::utc_clock());
        }
        // Driver selection depends on native control fields only. A step
        // delta cannot replace a driver or change the header's control state.
        let native = kind == "workflow_driver" && self.connection.owners().is_some();
        let conn = if native {
            self.connection.raw_read()?
        } else {
            self.connection.read()?
        };
        let sql = if kind == "workflow_segment" && status == "stopped" {
            format!(
                "SELECT c.id FROM main.governance_records c INDEXED BY idx_runtime_work_seek WHERE c.type=?1 AND json_extract(c.data,'$.status')=?2 AND c.id>?3 AND {} ORDER BY c.id LIMIT 17",
                runtime_queries::SEGMENT_RECOVERABLE
            )
        } else if kind == "workflow_driver" {
            format!(
                "SELECT c.id FROM governance_records c WHERE c.type=?1 AND json_extract(c.data,'$.mode')=?2 AND c.id>?3 AND {} ORDER BY c.id LIMIT 17",
                runtime_queries::DRIVER_WORK_PENDING,
            )
        } else {
            "SELECT id FROM main.governance_records INDEXED BY idx_runtime_work_seek WHERE type=?1 AND json_extract(data,'$.status')=?2 AND id>?3 ORDER BY id LIMIT 17".into()
        };
        let sql = scheduling_read::source_sql(sql, native);
        let mut q = conn.prepare_cached(&sql).map_err(storage)?;
        let ids = q
            .query_map(rusqlite::params![kind, status, after.unwrap_or("")], |r| {
                r.get::<_, String>(0)
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        Ok(record_page(ids))
    }
    fn runtime_record_page_at(
        &self,
        kind: &str,
        status: &str,
        after: Option<&str>,
        clock: &ExecutionClockAnchor,
    ) -> Result<devdesk_core::tool_calls::ToolCallPage> {
        let ready = match (kind, status) {
            ("workflow_instance", _) => {
                let ids = runtime_queries::ready_workflows(
                    &*self.connection.read()?,
                    clock,
                    self.connection.step_facts(),
                    status,
                    after,
                )?;
                return Ok(record_page(ids));
            }
            ("workflow_controller", "budget_exhausted") => {
                runtime_queries::CONTROLLER_RECOVERABLE_BUDGET.to_owned()
            }
            ("workflow_controller", "failed") => format!(
                "({} OR {})",
                runtime_queries::CONTROLLER_TIMEOUT_RECOVERY_READY,
                runtime_queries::CONTROLLER_RATE_LIMIT_READY
            ),
            ("workflow_controller", "paused") => {
                runtime_queries::REPLACED_CONTROLLER_READY.to_owned()
            }
            ("workflow_controller", _) => runtime_queries::controller_ready("?1"),
            _ => return self.runtime_record_page(kind, status, after),
        };
        let conn = self.connection.read()?;
        let sql = format!(
            "SELECT c.id FROM main.governance_records c INDEXED BY idx_runtime_work_seek WHERE c.type=?4 AND json_extract(c.data,'$.status')=?5 AND c.id>?6 AND {ready} ORDER BY c.id LIMIT 17"
        );
        let mut query = conn.prepare_cached(&sql).map_err(storage)?;
        let ids = query
            .query_map(
                rusqlite::params![
                    clock.wall_ms,
                    clock.process_epoch,
                    clock.monotonic_ms,
                    kind,
                    status,
                    after.unwrap_or("")
                ],
                |r| r.get::<_, String>(0),
            )
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        Ok(record_page(ids))
    }
    fn tool_call_page(
        &self,
        after: Option<&str>,
    ) -> Result<devdesk_core::tool_calls::ToolCallPage> {
        tool_calls::page(&self.connection, after)
    }
    fn tool_call_facts(&self, id: &str) -> Result<devdesk_core::tool_calls::ToolCallFacts> {
        tool_calls::facts(
            &self.connection,
            self.configuration_snapshot()?.as_ref(),
            id,
        )
    }
    fn workflow_intent_page(
        &self,
        after: Option<&str>,
    ) -> Result<devdesk_core::WorkflowIntentPage> {
        workflow_intents::page(&self.connection, after)
    }
    fn workflow_intent_facts(
        &self,
        id: &str,
        runnable_only: bool,
    ) -> Result<Option<devdesk_core::WorkflowIntentFacts>> {
        workflow_intents::facts(
            &self.connection,
            self.configuration_snapshot()?.as_ref(),
            id,
            runnable_only,
            self.project_id.as_deref(),
        )
    }
    fn workflow_intent_active(&self, id: &str, revision: Option<u64>) -> Result<bool> {
        workflow_intents::active(&self.connection, id, revision, self.project_id.as_deref())
    }
    fn workflow_tool_facts(
        &self,
        authority: &devdesk_core::tool_calls::WorkflowToolAuthority,
        project: &str,
    ) -> Result<devdesk_core::tool_calls::WorkflowToolFacts> {
        require(
            self.project_id.as_deref().is_none_or(|id| id == project),
            "工具步骤跨项目",
        )?;
        tool_calls::workflow(&self.connection, authority, project)
    }
    fn native_platform_tool_prepared(&self, id: &str) -> Result<bool> {
        runtime_queries::native_prepared(&*self.connection.raw_read()?, id)
    }
    fn has_pending_work(&self) -> Result<bool> {
        scheduling_read::pending(&*self.connection.read()?)
    }
    fn confirmed_writers(&self) -> Option<usize> {
        self.connection.confirmed_writers()
    }
    fn active_conversation_count(&self) -> Result<usize> {
        self.connection.writer_fact()
    }
    fn scheduling_hints(&self) -> Result<devdesk_core::read_models::SchedulingHints> {
        self.scheduling_hints_at(&runtime_queries::utc_clock())
    }
    fn scheduling_hints_at(
        &self,
        clock: &ExecutionClockAnchor,
    ) -> Result<devdesk_core::read_models::SchedulingHints> {
        // Observed before the read: a commit during it is seen the next time.
        let work = self.changes.work();
        scheduling_read::hints_at(
            &self.connection,
            clock,
            self.connection.step_facts(),
            Some((self.connection.segments(), work)),
        )
    }
}

// Only retry admission to BEGIN IMMEDIATE. A version conflict, failed
// commit, or unknown effect must reach the caller. Release the connection
// between attempts and never repeat the operation producing the receipt.
fn extension_write<T>(mut attempt: impl FnMut() -> Result<T>) -> Result<T> {
    for delay in [5, 15, 40, 80, 160] {
        match attempt() {
            Err(e) if e.code == "storage_busy" && e.retryable_conflict() => {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            outcome => return outcome,
        }
    }
    attempt()
}

impl SqliteStore {
    /// A step or a manager that waits for a delegation reads its ledger. These rows are written
    /// past the commits, so they wake the scheduler here.
    fn ledger_moved(&self, extension_id: &str) {
        if extension_id == devdesk_core::workflow_delegation::NAMESPACE {
            self.changes.notify();
        }
    }
}
impl ExtensionStateStore for SqliteStore {
    fn extension_state_get(
        &self,
        extension_id: &str,
        key: &str,
    ) -> Result<Option<devdesk_core::ExtensionRecord>> {
        extension_state::get(&*self.connection.raw_read()?, extension_id, key)
    }
    fn extension_state_put(
        &self,
        extension_id: &str,
        key: &str,
        expected_revision: Option<u64>,
        value: &Value,
    ) -> Result<devdesk_core::ExtensionRecord> {
        resource_read_scope::invalidate(&self.connection);
        let written = extension_write(|| {
            let mut conn = self.connection.lock()?;
            extension_state::put(&mut conn, extension_id, key, expected_revision, value)
        })?;
        self.ledger_moved(extension_id);
        Ok(written)
    }
    fn extension_state_delete(
        &self,
        extension_id: &str,
        key: &str,
        expected_revision: Option<u64>,
    ) -> Result<bool> {
        resource_read_scope::invalidate(&self.connection);
        let removed = extension_write(|| {
            let mut conn = self.connection.lock()?;
            extension_state::delete(&mut conn, extension_id, key, expected_revision)
        })?;
        self.ledger_moved(extension_id);
        Ok(removed)
    }
    fn extension_state_recent(
        &self,
        extension_id: &str,
        prefix: Option<&str>,
        limit: usize,
    ) -> Result<Vec<devdesk_core::ExtensionRecord>> {
        extension_state::list_ordered(
            &*self.connection.raw_read()?,
            extension_id,
            prefix,
            limit,
            true,
        )
    }
    fn extension_state_list(
        &self,
        extension_id: &str,
        prefix: Option<&str>,
        limit: usize,
    ) -> Result<Vec<devdesk_core::ExtensionRecord>> {
        extension_state::list(&*self.connection.raw_read()?, extension_id, prefix, limit)
    }
}

/// A page of at most 16 ids from a read that asked for one more.
fn record_page(mut ids: Vec<String>) -> devdesk_core::tool_calls::ToolCallPage {
    let more = ids.len() > 16;
    ids.truncate(16);
    devdesk_core::tool_calls::ToolCallPage {
        next_after: more.then(|| ids[ids.len() - 1].clone()),
        ids,
    }
}
