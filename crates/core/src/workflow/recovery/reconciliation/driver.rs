use super::*;

pub(crate) fn retry_pending(error: &Error) -> bool {
    matches!(
        error.code.as_str(),
        "capacity"
            | "foreach_capacity"
            | "delegation_pending"
            | "dependencies"
            | "dispatch_failed"
            | "workflow_tool_suspended"
            | "storage_busy"
            | "resource_pending"
            | "retry_writer_active"
            | "change_pending"
    )
}

impl Engine {
    pub(crate) fn drive_native_workflow_reconciliations(&self) -> Result<()> {
        for status in ["retry_ready", "prepared", "inspecting"] {
            // A queue waiting on capacity must not starve the inspection
            // that will release it. Give each phase a bounded turn.
            let began = std::time::Instant::now();
            for (index, selected) in self
                .pending_runtime_records("workflow_reconciliation", status)?
                .into_iter()
                .enumerate()
            {
                if index > 0 && began.elapsed() >= std::time::Duration::from_millis(9) {
                    break;
                }
                let result = if status == "retry_ready" {
                    self.resume_reconciled_workflow_step(&selected)
                } else {
                    self.observe_native_workflow_reconciliation(&selected)
                };
                match result {
                    Err(error)
                        if matches!(
                            error.code.as_str(),
                            "storage_busy"
                                | "revision_conflict"
                                | "workflow_tool_suspended"
                                | "resource_pending"
                                | "retry_writer_active"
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
        if root.instance.paused && !root.instance.cancel_requested {
            return Ok(());
        }
        if request.data["retry_execution_id"].is_string() {
            return self.dispatch_requested_retry(selected, &request, &root);
        }
        let command = Command {
            command_id: format!("workflow-reconciliation-retry:{}", request.id),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({"reconciliation_id":request.id,"execution_id":execution,
                "reason":request.data["command"]["payload"]["reason"]
                    .as_str().unwrap_or("用户请求重试原步骤")}),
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
            if (can_retry_after_reconciliation(&resources.execution)
                || (request.data["deferred"] == true
                    && matches!(
                        resources.execution.status,
                        StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
                    )))
                && resources.execution.plan_revision_id == request.data["plan_revision_id"]
                && (request.data["control_version"].is_null()
                    || request.data["control_version"] == root.instance.control_version)
                && request.scope == root.record.scope
                && resources.execution.input_digest == request.data["input_digest"]
                && resources.execution.contract_digest == request.data["contract_digest"]
                && request.data["retry_step_revision"].as_u64() == Some(resources.step.revision)
            {
                if !root.instance.cancel_requested
                    && (crate::workflow_delegation::service::pending_for_step(
                        &mut commit,
                        &resources,
                    )? || commit.execution_active(&resources)?)
                {
                    return Ok(());
                }
                let result = (|| {
                    root.active()?;
                    commit.require_no_change(&root.record.id)?;
                    self.prepare_native_retry(&mut commit, &root, &resources, false)
                })();
                match result {
                    Ok(next) => {
                        data["retry_execution_id"] = json!(next.id);
                        if request.data["retry_operator"].is_object()
                            && next.status == StepExecutionStatus::Queued
                        {
                            // Keep this job runnable across a Host restart between
                            // replacement and dispatch, even in manual mode.
                            data["status"] = json!("retry_ready");
                        }
                    }
                    Err(error) if error.retryable_conflict() => return Err(error),
                    Err(error) if retry_pending(&error) => return Ok(()),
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

    fn dispatch_requested_retry(
        &self,
        selected: &ResourceSnapshot,
        request: &ConfigurationRecord,
        root: &WorkflowHeaderFacts,
    ) -> Result<()> {
        let data = &request.data;
        let successor = text(data, "retry_execution_id")?;
        let operator = &data["retry_operator"];
        // The original command was authorized for both operations. Never
        // turn a restricted project grant into an unrestricted operator.
        require(
            operator["grant"].is_null() && request.scope == root.record.scope,
            "重试权限与原项目不匹配",
        )?;
        let context = InvocationContext::operator(
            Some(root.instance.project_id.clone()),
            text(operator, "subject_id")?,
            &text(operator, "source")?,
        );
        let command = Command {
            command_id: self
                .unspent_command_id(format!("workflow-retry-dispatch:{}", request.id))?,
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({"execution_id":successor, "expected_step_revision":1,
                "plan_revision_id":data["plan_revision_id"],"control_version":data["control_version"],
                "retry_request_id":request.id, "reason":"按原重试请求派发此步骤"}),
        };
        let method = "workflow.step.dispatch";
        let mut commit = WorkflowCommit::new(self, method, &command, &context)?;
        commit.witness([version(selected), version(&root.header)])?;
        let mut updated = data.clone();
        updated["status"] = json!("completed");
        if root.instance.steps.iter().any(|step| step.id == successor) {
            let resources = root.step(self, &successor)?;
            commit.witness(resources.reads.versions().iter().cloned())?;
            let step = &resources.execution;
            if step.status == StepExecutionStatus::Queued && resources.step.revision == 1 {
                let result = (|| {
                    require(
                        step.retry_of.as_deref() == Some(request.definition_id.as_str())
                            && step.input_digest == data["input_digest"]
                            && step.contract_digest == data["contract_digest"]
                            && step.node_id == data["node_id"]
                            && root.instance.control_version == data["control_version"]
                            && root.instance.active_plan_revision_id == data["plan_revision_id"],
                        "流程已变化，请从最新步骤继续执行",
                    )?;
                    root.active()?;
                    commit.authorize(root)?;
                    commit.require_no_change(&root.record.id)?;
                    commit.dispatch_step(root, &resources, "按原重试请求派发此步骤")
                })();
                match result {
                    Ok(_) => updated["dispatched"] = json!(true),
                    Err(e) if e.retryable_conflict() => return Err(e),
                    // No state change on a temporary refusal. The current
                    // version stays runnable, including across Host restarts.
                    Err(e) if retry_pending(&e) => return Ok(()),
                    Err(e) => {
                        commit.clear_changes();
                        updated["retry_error"] = json!(e);
                    }
                }
            }
        }
        commit.replace_record(selected, request.clone(), updated)?;
        commit
            .finish(
                &command_fingerprint(method, &command),
                json!({"id":root.record.id}),
            )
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
                && request.scope == root.record.scope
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
                &err("revision_conflict", "原步骤已变化，请刷新后重试"),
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
                json!({"basis":basis,"instance_id":instance,"execution_id":execution,"session_id":session,"call_id":call,"turn_id":resources.execution.turn_id,"resolution":request.data["resolution"],"retry_requested":request.data["retry_requested"],"evidence":request.data["evidence"],"actor":request.data["actor"],"issuer":"kernel_reconciliation"}),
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
        if manual_inspection(&attempt)
            && matches!(&result, Err(e)
            if matches!(e.code.as_str(), "worker_stop_unresolved" | "retry_writer_active" | "storage_busy"))
        {
            // The durable inspection stays pending until the old writer exits.
            return Ok(());
        }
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
                let fallback = match &fact {
                    ReconciliationFact::Agent { observation } if manual_inspection(&attempt) => {
                        Some(observation.clone())
                    }
                    _ => None,
                };
                let admission = self.admit_workflow_reconciliation(
                    &root,
                    &resources,
                    (&current, &request),
                    (&attempt, &observed),
                    basis.clone(),
                    fact,
                );
                // A completed provider turn is not a delivered result. If its
                // output cannot be admitted, discard the uncommitted changes
                // and retry the exact stopped turn without parsing it again.
                let admission = match (admission, fallback) {
                    (Err(error), Some(observation))
                        if !error.retryable_conflict()
                            && !matches!(
                                error.code.as_str(),
                                "storage" | "permission_denied" | "scope_violation"
                            ) =>
                    {
                        self.admit_workflow_reconciliation(
                            &root,
                            &resources,
                            (&current, &request),
                            (&attempt, &observed),
                            basis,
                            ReconciliationFact::InterruptedAgent { observation },
                        )
                    }
                    (result, _) => result,
                };
                match admission {
                    Err(error) if error.code == "retry_writer_active" => Ok(()),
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
