use super::*;

impl WorkflowReadStore for SqliteStore {
    fn orchestration_summary(
        &self,
        query: &devdesk_core::read_models::ControllerQuery,
    ) -> Result<devdesk_core::read_models::OrchestrationSummary> {
        read_models::orchestration(
            &self.connection,
            self.project_id
                .as_deref()
                .ok_or_else(|| err("project_required", "经理摘要需要明确项目"))?,
            query,
        )
    }
    fn orchestration_history(&self, root: &str, before: Option<u64>) -> Result<Value> {
        read_models::orchestration_history(
            &self.connection,
            self.project_id
                .as_deref()
                .ok_or_else(|| err("project_required", "经理历史需要明确项目"))?,
            root,
            before,
        )
    }
    fn orchestration_history_member(&self, root: &str, id: &str) -> Result<bool> {
        read_models::orchestration_history_member(
            &self.connection,
            self.project_id
                .as_deref()
                .ok_or_else(|| err("project_required", "经理历史需要明确项目"))?,
            root,
            id,
        )
    }
    fn workflow_driver_summary(
        &self,
        id: &str,
    ) -> Result<devdesk_core::read_models::WorkflowDriverSummary> {
        read_models::driver(
            &self.connection,
            self.project_id
                .as_deref()
                .ok_or_else(|| err("project_required", "驱动摘要需要明确项目"))?,
            id,
        )
    }
    fn workflow_reason(&self, id: &str, execution: Option<&str>) -> Result<Value> {
        let project = self
            .project_id
            .as_deref()
            .ok_or_else(|| err("project_required", "流程原因需要项目"))?;
        let mut reason = read_models::workflow_reason(&self.connection, project, id, execution)?;
        for field in ["reason", "reconciliation_message"] {
            if reason[field]
                .as_str()
                .is_some_and(source_views::is_encoded_text)
            {
                reason[field] = self.restore_runtime_value(&reason[field])?;
            }
        }
        Ok(reason)
    }
    fn workflow_decision(&self, id: &str) -> Result<devdesk_core::read_models::DecisionDetail> {
        read_models::decision(
            &self.connection,
            self.project_id
                .as_deref()
                .ok_or_else(|| err("project_required", "决定请求需要明确项目"))?,
            id,
        )
    }
    fn workflow_decision_context(
        &self,
        instance: &str,
        execution: Option<&str>,
    ) -> Result<devdesk_core::read_models::DecisionContext> {
        read_models::decision_context(
            &self.connection,
            self.project_id
                .as_deref()
                .ok_or_else(|| err("project_required", "审批展示依据需要明确项目"))?,
            instance,
            execution,
        )
    }
    fn workflow_management_summary(
        &self,
        id: &str,
        child_offset: u64,
    ) -> Result<devdesk_core::read_models::WorkflowManagementSummary> {
        let project = self
            .project_id
            .as_deref()
            .ok_or_else(|| err("project_required", "流程摘要需要明确项目"))?;
        let mut summary = read_models::management(&self.connection, project, id, child_offset)?;
        let extensions = devdesk_core::registered_engine_extensions();
        if !extensions.is_empty() {
            for child in &mut summary.children {
                for ext in &extensions {
                    if let Some(delivery) =
                        ext.workflow_delivery_summary(self, project, &child.id)?
                    {
                        child.delivery = Some(delivery);
                        break;
                    }
                }
            }
            for ext in &extensions {
                if let Some(delivery) = ext.workflow_delivery_summary(self, project, id)? {
                    summary.delivery = Some(delivery);
                    break;
                }
            }
        }
        Ok(summary)
    }
    fn workflow_progress(
        &self,
        id: &str,
        stage_offset: u64,
    ) -> Result<devdesk_core::read_models::WorkflowProgress> {
        read_models::progress(
            &self.connection,
            self.project_id
                .as_deref()
                .ok_or_else(|| err("project_required", "工作流进度需要明确项目"))?,
            id,
            stage_offset,
        )
    }
    fn workflow_detail(
        &self,
        query: &devdesk_core::read_models::WorkflowDetailQuery,
    ) -> Result<Option<devdesk_core::read_models::WorkflowDetailFacts>> {
        workflow_details::with_catalog(self, |catalog| {
            workflow_details::detail(
                &self.connection,
                catalog,
                self.project_id
                    .as_deref()
                    .ok_or_else(|| err("project_required", "流程详情需要项目"))?,
                query,
            )
        })
    }
    fn execution_task_detail(&self, turn: &str) -> Result<Option<Value>> {
        workflow_details::with_catalog(self, |catalog| {
            workflow_details::task(
                &self.connection,
                catalog,
                self.project_id
                    .as_deref()
                    .ok_or_else(|| err("project_required", "冻结任务需要项目"))?,
                turn,
            )
        })
    }
    fn conversation_query(&self, method: &str, params: &Value) -> Result<Value> {
        workflow_details::with_catalog(self, |catalog| {
            conversation_queries::query(&self.connection, catalog, method, params)
        })
    }
    fn workflow_reading(
        &self,
        view: devdesk_core::read_models::WorkflowReadingView,
        params: &Value,
    ) -> Result<Value> {
        workflow_details::with_catalog(self, |catalog| {
            workflow_readers::read(
                &self.connection,
                catalog,
                self.project_id
                    .as_deref()
                    .ok_or_else(|| err("project_required", "流程读取需要项目"))?,
                view,
                params,
            )
        })
    }
    fn execution_workspace(
        &self,
        query: &devdesk_core::read_models::ExecutionWorkspaceQuery,
    ) -> Result<devdesk_core::read_models::ExecutionWorkspace> {
        execution_read::workspace(
            &self.connection,
            self.project_id
                .as_deref()
                .ok_or_else(|| err("project_required", "执行工作台需要明确项目"))?,
            query,
        )
    }
    fn maintain_terminal_history(&self) -> Result<()> {
        if self.project_id.is_none() {
            return Ok(());
        }
        self.connection.maintain_feature_cache()?;
        let mut last = self.history_cursor.lock().map_err(storage)?;
        let cursor = store_changes::cursor(&*self.connection.read()?)?;
        if !last.due(cursor, std::time::Instant::now()) {
            return Ok(());
        }
        let execution = self.root.join("execution");
        let project_idle = execution.is_dir() && project_storage_idle(&*self.connection.read()?)?;
        let runtime_idle = project_idle
            && docker::DockerSandbox::new(&execution)?
                .dataset_containers_absent()
                .unwrap_or(false);
        let mut conn = self.connection.lock()?;
        let (features, deferred) = match feature_pack::archive_ready(&mut conn, self, runtime_idle)
        {
            Ok(result) => result,
            Err(error)
                if error.context.iter().any(|context| {
                    context.operation == "remove work directory"
                        && context.details["permission_denied"] == true
                }) =>
            {
                // A protected scratch directory cannot invalidate an already
                // published archive. Keep the cleanup row, respect the ACL,
                // and retry on a new cursor, reopen or after the delay.
                last.retry = Some((
                    cursor,
                    std::time::Instant::now() + std::time::Duration::from_secs(300),
                ));
                eprintln!(
                    "DevDesk archive cleanup pending for project {}: {}. Retrying in 5 minutes or on project change.",
                    self.project_id.as_deref().unwrap_or_default(),
                    error.message
                );
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let moved = if deferred {
            0
        } else {
            history_archive::archive(&mut conn)?
        };
        let free_pages: u64 = conn
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .map_err(storage)?;
        if features > 0 || moved > 0 || free_pages >= 64 {
            history_archive::reclaim_pages(&conn, false)?;
        }
        last.retry = None;
        last.completed = (!deferred).then_some(cursor);
        Ok(())
    }
    fn archived_work_cache(
        &self,
        work_id: &str,
        prepare: bool,
    ) -> Result<devdesk_core::ports::ArchivedWorkCache> {
        self.connection.archived_work_cache(work_id, prepare)
    }
}
