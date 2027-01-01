use super::*;

/// What a change is to the scheduler. The order is that of `max`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Weight {
    /// A message of an Agent, or a record of its way from the provider.
    Said,
    /// A record of a call that an Agent makes and that has not ended.
    Call,
    /// Anything else. Unknown types belong here.
    Work,
}

fn weight(change: &concurrency::ResourceChange) -> Weight {
    if change.resource.kind == "conversation_event" {
        return Weight::Said;
    }
    if change.resource.kind != "governance" {
        return Weight::Work;
    }
    let data = &change.value["data"];
    match change.value["type"].as_str().unwrap_or_default() {
        "provider_poll_observation" | "provider_poll_pending" | "provider_observation_batch" => {
            Weight::Said
        }
        "agent_platform_request"
        | "command_context"
        | "platform_call_preparation"
        | "platform_effect_intent"
        | "platform_effect_observation"
        | "platform_reply_intent"
        | "platform_reply_work"
        | "platform_tool_reply"
        | "provider_tool_intent"
        | "workflow_intent_observation" => Weight::Call,
        // A step can itself be a tool. Its intent and its call have no Agent behind them.
        "workflow_intent" if data["provider_request_id"].is_string() => Weight::Call,
        "platform_call"
            if data["request"]["caller"].is_object()
                && matches!(data["status"].as_str(), Some("prepared" | "running")) =>
        {
            Weight::Call
        }
        _ => Weight::Work,
    }
}

impl ResourceCommitStore for SqliteStore {
    fn replay_commit(
        &self,
        command_id: &str,
        fingerprint: &str,
    ) -> Result<Option<concurrency::CommitReceipt>> {
        resource_commits::replay(&self.connection, command_id, fingerprint)
    }
    fn read_resources(
        &self,
        keys: &[concurrency::ResourceKey],
    ) -> Result<Vec<concurrency::ResourceSnapshot>> {
        let rows = resource_commits::read(&self.connection, keys)?;
        if performance::trace_active() {
            // Logical reads, including advisory hits. Measuring compact JSON
            // bytes is expensive and explicitly separate from timing runs.
            static SIZES: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
                std::env::var("DEVDESK_TRACE_RESOURCE_BYTES").as_deref() == Ok("1")
            });
            for row in &rows {
                let (reads, bytes) = match row.resource.kind.as_str() {
                    "governance" => ("facts.governance", "bytes.governance"),
                    "workflow_header" => ("facts.header", "bytes.header"),
                    "workflow_step" => ("facts.step", "bytes.step"),
                    "workflow_change_pending" => ("facts.change", "bytes.change"),
                    "workflow_confirmations" => ("facts.confirmations", "bytes.confirmations"),
                    "workflow_logical_retries" => ("facts.retries", "bytes.retries"),
                    _ => ("facts.other", "bytes.other"),
                };
                performance::counter(reads, 1);
                if *SIZES && let Some(value) = &row.value {
                    let mut count = performance::ByteCount(0);
                    if serde_json::to_writer(&mut count, value).is_ok() {
                        performance::counter(bytes, count.0 as u64);
                    }
                }
            }
        }
        Ok(rows)
    }
    fn submit_changes(
        &self,
        changes: &concurrency::PreparedChangeSet,
    ) -> Result<concurrency::CommitOutcome> {
        if let Some(project) = &self.project_id {
            for change in &changes.changes {
                if change.resource.kind == "governance" {
                    let scope: Scope = serde_json::from_value(change.value["scope"].clone())
                        .map_err(|error| err("invalid_params", error.to_string()))?;
                    let catalog = change.value["type"]
                        .as_str()
                        .is_some_and(devdesk_core::catalog_kind);
                    require(
                        scope.project_id() == Some(project.as_str())
                            || (scope.is_global() && catalog),
                        format!(
                            "项目数据库不能提交其他项目或全局的运行事实：{} {}（{:?}）",
                            change.value["type"], change.resource.id, scope
                        ),
                    )?;
                    if !catalog {
                        require(
                            change.value["data"]
                                .get("project_id")
                                .is_none_or(|value| value.as_str() == Some(project.as_str())),
                            "运行事实正文与项目归属不一致",
                        )?;
                    }
                }
                require(
                    (change.resource.kind != "project" || &change.resource.id == project)
                        && change.value.get("project_id").is_none_or(|value| {
                            value.is_null() || value.as_str() == Some(project.as_str())
                        }),
                    "项目数据库不能提交其他项目的事实",
                )?;
            }
        }
        let outcome = resource_commits::commit(&self.connection, changes);
        if self
            .connection
            .owners()
            .is_some_and(|owners| owners.take_released_suffix())
        {
            self.changes.notify();
        } else if matches!(outcome, Ok((_, true))) {
            // The persisted catalog clock already identifies invalidation.
            // Runtime/pref commits must keep the immutable source view alive.
            // Plain material edits cannot change any admission predicate.
            // Controller events, mixed writes and unknown types stay conservative.
            if self.connection.owners().is_some()
                && changes.changes.iter().any(|c| c.resource.kind == "context")
                && changes.changes.iter().all(|c| {
                    c.resource.kind == "context"
                        || (c.resource.kind == "event_entry"
                            && c.value["kind"] == "context.revised")
                        || (c.resource.kind == "governance" && c.value["type"] == "command_context")
                })
            {
                self.changes.notify_readers();
            } else {
                match changes.changes.iter().map(weight).max() {
                    Some(Weight::Said) => self.changes.notify_progress(),
                    Some(Weight::Call) => self.changes.notify_call(),
                    Some(Weight::Work) | None => self.changes.notify(),
                }
            }
        }
        let (receipt, changed) = outcome?;
        Ok(concurrency::CommitOutcome {
            receipt,
            applied: changed,
        })
    }
    fn unchanged(&self, reads: &concurrency::ReadSet) -> Result<bool> {
        let conn = self.connection.read()?;
        let snapshot = connection_pool::read_transaction(&conn).map_err(storage)?;
        let result = resource_commits::verify_read_set(&snapshot, reads);
        snapshot.commit().map_err(storage)?;
        match result {
            Err(error) if error.code == "revision_conflict" => Ok(false),
            result => result.map(|()| true),
        }
    }
    fn observe_query(&self, stage: &'static str) -> Box<dyn ports::QueryObservation> {
        performance::observe(stage)
    }
    fn advisory_read_scope(&self) -> Box<dyn ports::QueryObservation> {
        resource_read_scope::enter(&self.connection)
    }
    fn observation_bodies(&self) -> Box<dyn ports::QueryObservation> {
        Box::new(payload_store::observation_bodies(self.connection.path()))
    }
    fn observe_native_call(
        &self,
        call_id: &str,
        stage: &'static str,
    ) -> Box<dyn ports::QueryObservation> {
        performance::observe_native(call_id, stage)
    }
    fn hint_generation(&self) -> Option<u64> {
        Some(self.changes.generation())
    }
    fn work_generation(&self) -> Option<u64> {
        Some(self.changes.work())
    }
    fn scheduling_revision(&self) -> Result<u64> {
        let Some(owners) = self.connection.owners() else {
            return self.event_cursor();
        };
        let generation = owners.generation()?;
        Ok(store_changes::cursor(&*self.connection.raw_read()?)?.wrapping_add(generation))
    }
    fn event_cursor(&self) -> Result<u64> {
        let prefix = self
            .connection
            .owners()
            .map(|o| o.prefix())
            .transpose()?
            .unwrap_or(0);
        Ok(prefix.max(store_changes::cursor(&*self.connection.raw_read()?)?))
    }
    fn event_hints_after(
        &self,
        cursor: u64,
        limit: usize,
    ) -> Result<Vec<devdesk_core::read_models::TailEvent>> {
        store_changes::tail(&*self.connection.tail_read(cursor, limit)?, cursor, limit)
    }
    fn events_after(&self, cursor: u64, limit: usize) -> Result<Vec<Event>> {
        store_changes::events_after(&*self.connection.tail_read(cursor, limit)?, cursor, limit)
    }
    fn subscribe_scheduler(&self, listener: std::sync::Weak<dyn Fn() + Send + Sync>) {
        if self.connection.owners().is_some() {
            self.changes.subscribe_scheduler(listener);
        } else {
            self.subscribe_changes(listener);
        }
    }
    fn subscribe_changes(&self, listener: std::sync::Weak<dyn Fn() + Send + Sync>) {
        self.changes.subscribe(listener);
    }
    fn project_id(&self) -> Option<String> {
        self.project_id.clone()
    }
    fn root(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }
    fn snapshot(&self) -> Result<ProjectState> {
        let waiting = performance::Span::new("project.connection_wait");
        let conn = self.connection.read()?;
        drop(waiting);
        conn.execute_batch("SAVEPOINT read_snapshot;")
            .map_err(storage)?;
        let state = self.load_cached(&conn)?;
        conn.execute_batch("RELEASE read_snapshot;")
            .map_err(storage)?;
        Ok(state)
    }
    #[cfg(feature = "test-fixtures")]
    fn seed_fixture_state(
        &self,
        key: Option<(&str, &str)>,
        action: &mut dyn FnMut(&mut ProjectState) -> Result<Value>,
    ) -> Result<Value> {
        self.fixture_transaction(key, None, action)
    }
}
