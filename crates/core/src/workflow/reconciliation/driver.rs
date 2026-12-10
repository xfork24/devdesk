use super::*;

impl Engine {
    pub(crate) fn drive_native_workflow_reconciliations(&self) -> Result<()> {
        let began = std::time::Instant::now();
        let mut count = 0;
        for status in ["retry_ready", "prepared", "inspecting"] {
            for selected in self.pending_runtime_records("workflow_reconciliation", status)? {
                if count > 0 && began.elapsed() >= std::time::Duration::from_millis(25) {
                    return Ok(());
                }
                count += 1;
                let result = if status == "retry_ready" {
                    self.resume_reconciled_workflow_step(&selected)
                } else {
                    self.observe_native_workflow_reconciliation(&selected)
                };
                match result {
                    Err(error)
                        if matches!(
                            error.code.as_str(),
                            "storage_busy" | "revision_conflict" | "workflow_tool_suspended"
                        ) =>
                    {
                        continue;
                    }
                    result => result?,
                }
            }
        }
        Ok(())
    }

    pub(super) fn resume_reconciled_workflow_step(
        &self,
        selected: &ResourceSnapshot,
    ) -> Result<()> {
        let request = restored(self, selected)?;
        require(
            request.r#type == "workflow_reconciliation"
                && request.data["status"] == "retry_ready"
                && request.data["actor"]["kind"] == "human"
                && request.data["retry_requested"] == true
                && request.data["issuer"] == "kernel_reconciliation",
            "继续执行需要原人工重试请求",
        )?;
        let root = WorkflowHeaderFacts::read(self, &text(&request.data, "instance_id")?)?;
        let execution = text(&request.data, "execution_id")?;
        require(request.definition_id == execution, "重试与原核对目标不符")?;
        let command = Command {
            command_id: format!("workflow-reconciliation-retry:{}", request.id),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({"reconciliation_id":request.id,"execution_id":execution,
                "reason":request.data["command"]["payload"]["reason"]
                    .as_str().unwrap_or("用户请求核对后重试原步骤")}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: request.id.clone(),
            },
            Some(root.instance.project_id.clone()),
        );
        let mut data = request.data.clone();
        data["status"] = json!("completed");
        let method = "runtime.workflow.reconciliation.retry";
        let mut commit = WorkflowCommit::new(self, method, &command, &context)?;
        commit.coordinator_origin = Some(
            json!({"kind":"runtime_coordinator","authorization_id":request.id,"observation_id":request.data["observation_id"]}),
        );
        commit.witness([version(selected), version(&root.header)])?;
        if root.instance.steps.iter().any(|step| step.id == execution) {
            let resources = root.step(self, &execution)?;
            commit.witness(resources.reads.versions().iter().cloned())?;
            if can_retry_after_reconciliation(&resources.execution)
                && resources.execution.plan_revision_id == request.data["plan_revision_id"]
                && resources.execution.input_digest == request.data["input_digest"]
                && resources.execution.contract_digest == request.data["contract_digest"]
                && request.data["retry_step_revision"].as_u64() == Some(resources.step.revision)
            {
                let result = (|| {
                    root.active()?;
                    commit.require_no_change(&root.record.id)?;
                    self.prepare_native_retry(&mut commit, &root, &resources, false)
                })();
                match result {
                    Ok(next) => data["retry_execution_id"] = json!(next.id),
                    Err(error) if error.retryable_conflict() => return Err(error),
                    Err(error) => {
                        commit.clear_changes();
                        data["retry_error"] = json!(error);
                    }
                }
            }
        }
        commit.replace_record(selected, request, data)?;
        let fingerprint = configuration_hash(&(method, &command, version(selected)));
        commit
            .finish(&fingerprint, json!({"id":root.record.id}))
            .map(|_| ())
    }

    pub(super) fn observe_native_workflow_reconciliation(
        &self,
        selected: &ResourceSnapshot,
    ) -> Result<()> {
        let mut request = restored(self, selected)?;
        let instance = text(&request.data, "instance_id")?;
        let execution = text(&request.data, "execution_id")?;
        let root = WorkflowHeaderFacts::read(self, &instance)?;
        let resources = root.step(self, &execution)?;
        require(
            request.r#type == "workflow_reconciliation"
                && request.definition_id == execution
                && resources.execution.runtime_context["reconciliation_request_id"] == request.id
                && resources.execution.plan_revision_id == request.data["plan_revision_id"]
                && resources.execution.input_digest == request.data["input_digest"]
                && resources.execution.contract_digest == request.data["contract_digest"],
            "核对不能替换原步骤、计划或任务",
        )?;
        let expected = request.data["original_step_revision"]
            .as_u64()
            .ok_or_else(|| err("storage", "原核对缺少步骤版本"))?
            + 1;
        if resources.step.revision != expected {
            return self.finish_unresolved_reconciliation(
                selected,
                &request,
                None,
                &err("revision_conflict", "核对请求对应的原步骤已变化"),
            );
        }
        let key = ResourceKey::new(
            "governance",
            format!("workflow-reconciliation-attempt:{}", request.id),
        );
        let existing = one(self.store.as_ref(), "governance", &key.id)?;
        let mut guard = version(selected);
        let attempt = if existing.value.is_some() {
            restored(self, &existing)?
        } else {
            let header: ResourceVersion =
                serde_json::from_value(request.data["original_header_version"].clone())
                    .map_err(|e| err("storage", e.to_string()))?;
            let mut basis = ReadSet::new(vec![header, version(&resources.step)])?;
            let session = if let Some(sid) = &resources.execution.session_id {
                let selected = one(self.store.as_ref(), "session", sid)?;
                basis = basis.merge([version(&selected)])?;
                Some(sid.clone())
            } else {
                None
            };
            let call = if let Some(id) = &resources.execution.tool_call_id {
                let selected = one(self.store.as_ref(), "governance", id)?;
                basis = basis.merge([version(&selected)])?;
                Some(id.clone())
            } else {
                None
            };
            if let Some(tid) = &resources.execution.turn_id {
                let turn = one(self.store.as_ref(), "tool_turn", tid)?;
                basis = basis.merge([version(&turn)])?;
            }
            if let Some((_, reads)) = self.unadmitted_workflow_operation(&resources)? {
                basis = basis.merge(reads.versions().iter().cloned())?;
            }
            let mut row = record(
                "workflow_reconciliation_attempt",
                request.id.clone(),
                request.scope.clone(),
                "原执行核对的固定依据".into(),
                1,
                None,
                json!({"basis":basis,"instance_id":instance,"execution_id":execution,"session_id":session,"call_id":call,"turn_id":resources.execution.turn_id,"resolution":request.data["resolution"],"evidence":request.data["evidence"],"actor":request.data["actor"],"issuer":"kernel_reconciliation"}),
                true,
            );
            row.id = key.id.clone();
            let mut data = request.data.clone();
            data["status"] = json!("inspecting");
            data["attempt_id"] = json!(row.id);
            update_record(&mut request, data);
            let outcome = self.store.submit_changes(&PreparedChangeSet {
                command_id: key.id.clone(),
                fingerprint: configuration_hash(&row.data),
                read_set: basis.merge([guard.clone(), version(&existing)])?,
                changes: vec![
                    ResourceChange {
                        resource: key.clone(),
                        value: self.store.encode_runtime_record(&row)?,
                    },
                    ResourceChange {
                        resource: selected.resource.clone(),
                        value: self.store.encode_runtime_record(&request)?,
                    },
                ],
                result: json!({"id":row.id}),
                time: now() as i64,
            })?;
            if !outcome.applied {
                return Ok(());
            }
            guard.revision += 1;
            row
        };
        require(
            attempt.r#type == "workflow_reconciliation_attempt"
                && attempt.definition_id == request.id
                && attempt.data["instance_id"] == instance
                && attempt.data["execution_id"] == execution,
            "核对尝试改变了原来源",
        )?;
        let basis: ReadSet = serde_json::from_value(attempt.data["basis"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let result = self.inspect_workflow_reconciliation(&root, &resources, &attempt, &basis);
        let digest = configuration_hash(&(
            "workflow-reconciliation-observation/v1",
            &attempt.id,
            &result,
        ));
        let observed_key = ResourceKey::new(
            "governance",
            format!("workflow-reconciliation-observation:{digest}"),
        );
        let mut observation = record(
            "workflow_reconciliation_observation",
            attempt.id.clone(),
            request.scope.clone(),
            "原执行的实际核对观察".into(),
            1,
            None,
            json!({"attempt_id":attempt.id,"value":{"result":result},"issuer":"kernel_reconciliation"}),
            true,
        );
        observation.id = observed_key.id.clone();
        self.store.commit_changes(&PreparedChangeSet {
            command_id: observed_key.id.clone(),
            fingerprint: configuration_hash(&observation.data),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: observed_key.clone(),
                revision: 0,
            }])?,
            changes: vec![ResourceChange {
                resource: observed_key.clone(),
                value: observation.to_storage(),
            }],
            result: json!({"id":observation.id}),
            time: now() as i64,
        })?;
        let observed = ResourceVersion {
            resource: observed_key,
            revision: 1,
        };
        match result {
            Ok(ReconciliationFact::Pending) => self.finish_unresolved_reconciliation(
                &ResourceSnapshot {
                    resource: selected.resource.clone(),
                    revision: guard.revision,
                    value: Some(request.to_storage()),
                },
                &request,
                Some(&observed),
                &err(
                    "needs_reconciliation",
                    "尚无外部回执，外部条件恢复后可再次重试原步骤",
                ),
            ),
            Ok(fact) => {
                let current = ResourceSnapshot {
                    resource: selected.resource.clone(),
                    revision: guard.revision,
                    value: Some(request.to_storage()),
                };
                match self.admit_workflow_reconciliation(
                    &root,
                    &resources,
                    (&current, &request),
                    (&attempt, &observed),
                    basis,
                    fact,
                ) {
                    Err(error) => self.finish_unresolved_reconciliation(
                        &current,
                        &request,
                        Some(&observed),
                        &error,
                    ),
                    result => result,
                }
            }
            Err(error) => self.finish_unresolved_reconciliation(
                &ResourceSnapshot {
                    resource: selected.resource.clone(),
                    revision: guard.revision,
                    value: Some(request.to_storage()),
                },
                &request,
                Some(&observed),
                &error,
            ),
        }
    }
}
