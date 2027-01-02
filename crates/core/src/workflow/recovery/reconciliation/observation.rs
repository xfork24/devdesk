use super::*;

/// What a person signed about the original effect. `None` when this attempt only inspects.
fn human_ruling(attempt: &ConfigurationRecord) -> Result<Option<ReconciliationFact>> {
    let resolution = attempt.data["resolution"].as_str().unwrap_or("inspect");
    if resolution == "inspect" {
        return Ok(None);
    }
    require(
        attempt.data["actor"]["kind"] == "human",
        "人工副作用裁定需要真实 Human 签署",
    )?;
    Ok(Some(ReconciliationFact::HumanEffect {
        resolution: resolution.into(),
        evidence: text(&attempt.data, "evidence")?,
    }))
}

impl Engine {
    /// Earlier reconciliation could settle the step while leaving its
    /// negative platform call open. Permit only a fresh inspection of that
    /// exact failed call. The inspector must verify the original proof again.
    pub(in crate::workflow_recovery) fn unsettled_negative_call(
        &self,
        commit: &mut WorkflowCommit<'_>,
        execution: &StepExecution,
    ) -> Result<bool> {
        let Some(id) = execution.tool_call_id.as_ref().filter(|id| {
            execution.status == StepExecutionStatus::Failed
                && execution.failure.as_ref().is_some_and(|failure| {
                    failure.kind == ExecutionFailureKind::Technical
                        && failure.effect == ExecutionFailureEffect::NotApplied
                        && &failure.source_ref == *id
                })
        }) else {
            return Ok(false);
        };
        let selected = one(self.store.as_ref(), "governance", id)?;
        let call = restored(self, &selected)?;
        commit.witness([version(&selected)])?;
        Ok(call.r#type == "platform_call"
            && call.data["issuer"] == "kernel_platform"
            && call.data["status"] == "needs_reconciliation"
            && call.data["remote_effect"] == "not_applied"
            && call.data["request"]["execution_id"] == execution.id
            && call.data["request"]["instance_id"] == execution.workflow_instance_id)
    }

    /// Never re-execute a project service to inspect it. Missing records are
    /// inconclusive until an immutable error from this very invocation exists.
    pub(super) fn project_service_outcome(
        &self,
        effect: &ConfigurationRecord,
        action: &PlatformAction,
    ) -> Result<Option<(ReconciliationFact, Vec<ResourceVersion>)>> {
        let PlatformAction::ProjectService { request } = action else {
            return Ok(None);
        };
        let Some(key) = self
            .domain_reader
            .as_ref()
            .and_then(|port| port.project_service_receipt_key(request))
        else {
            return Ok(None);
        };
        require(
            effect.r#type == "platform_effect_intent"
                && effect.immutable
                && effect.data["request_digest"] == configuration_hash(request)
                && effect.scope.project_id() == Some(request.project_id.as_str())
                && self.store.project_id().as_ref() == Some(&request.project_id)
                && request.caller.is_none(),
            "项目服务核对不能替换原执行或项目",
        )?;
        let records = self.store.read_resources(&[key])?;
        let [row] = records.as_slice() else {
            return Err(err("storage", "项目服务核对缺少原回执位置"));
        };
        let mut reads = vec![version(row)];
        if let Some(record) = &row.value {
            require(record["value"].is_object(), "项目服务回执无效")?;
            return Ok(Some((
                ReconciliationFact::Platform {
                    receipt: record["value"].clone(),
                },
                reads,
            )));
        }
        let Some((observed, Err(error))) = self.platform_observed(effect, "result")? else {
            return Ok(None);
        };
        reads.push(observed);
        Ok(Some((
            ReconciliationFact::PlatformNotApplied {
                source: effect.id.clone(),
                error: error.technical_not_applied(),
            },
            reads,
        )))
    }

    /// Whether the manager may do this unresolved step again by itself.
    pub(crate) fn unresolved_agent_may_start_over(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
    ) -> Result<bool> {
        let (Some(sid), Some(tid)) = (
            &resources.execution.session_id,
            &resources.execution.turn_id,
        ) else {
            return Ok(false);
        };
        let store = self.store.as_ref();
        let selected = one(store, "session", sid)?;
        let observed = one(store, "workflow_turn_observation", tid)?;
        let calls = one(store, "step_platform_calls", &resources.execution.id)?;
        let made = one(store, "step_platform_effects", &resources.execution.id)?;
        let (Some(session), Some(observation)) = (&selected.value, &observed.value) else {
            return Ok(false);
        };
        let session: Session = serde_json::from_value(store.restore_runtime_value(session)?)
            .map_err(|e| err("storage", e.to_string()))?;
        commit.witness([
            version(&selected),
            version(&observed),
            version(&calls),
            version(&made),
        ])?;
        Ok(is_original_agent_turn(resources, observation)
            && stopped_agent_may_start_over(&session, observation, &calls, &made))
    }

    pub(super) fn inspect_workflow_reconciliation(
        &self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        attempt: &ConfigurationRecord,
        basis: &ReadSet,
    ) -> Result<ReconciliationFact> {
        let authorization = ResourceSnapshot {
            resource: ResourceKey::new("governance", &attempt.id),
            revision: attempt.revision,
            value: Some(attempt.to_storage()),
        };
        if attempt.data["resolution"] == "inspect"
            && let Some((error, proof, _)) = self.unadmitted_workflow_input(resources)?
        {
            return Ok(ReconciliationFact::AgentInputNotAdmitted {
                source: proof.resource.id,
                error,
            });
        }
        if attempt.data["resolution"] == "inspect"
            && let Some((source, _)) = self.unstarted_workflow_input(resources)?
        {
            return Ok(ReconciliationFact::AgentInputNotStarted { source });
        }
        if let Some(sid) = attempt.data["session_id"].as_str() {
            let selected = one(self.store.as_ref(), "session", sid)?;
            let session: Session = serde_json::from_value(
                self.store.restore_runtime_value(
                    selected
                        .value
                        .as_ref()
                        .ok_or_else(|| err("not_found", "原会话缺失"))?,
                )?,
            )
            .map_err(|e| err("storage", e.to_string()))?;
            let mut recovery = None;
            for ext in crate::registered_engine_extensions() {
                if let Some(found) = ext.workspace_recovery_source(self, &resources.execution)? {
                    recovery = Some(found);
                    break;
                }
            }
            let tid = attempt.data["turn_id"]
                .as_str()
                .or_else(|| recovery.as_ref().map(|(id, _)| id.as_str()))
                .ok_or_else(|| err("needs_reconciliation", "原会话核对缺少真实轮次来源"))?;
            self.reconcile_authorized_workers(&session, tid, &authorization, basis)?;
            if let Some((failed_turn_id, previous_turn_id)) = recovery {
                return Ok(ReconciliationFact::WorkspaceContinuation {
                    failed_turn_id,
                    previous_turn_id,
                });
            }
            let observed = one(self.store.as_ref(), "workflow_turn_observation", tid)?;
            let value = observed
                .value
                .ok_or_else(|| err("not_found", "原轮次观察缺失"))?;
            if value["turn"]["status"] == "completed" {
                return Ok(ReconciliationFact::Agent { observation: value });
            }
            if let Some((error, source, _)) = self.unapplied_workflow_agent_start(resources)? {
                return Ok(ReconciliationFact::AgentStartNotApplied { source, error });
            }
            if let Some(ruling) = human_ruling(attempt)? {
                let calls = one(
                    self.store.as_ref(),
                    "step_platform_calls",
                    &resources.execution.id,
                )?;
                require(
                    calls
                        .value
                        .as_ref()
                        .and_then(Value::as_array)
                        .is_some_and(Vec::is_empty),
                    "还有平台工具副作用需要先逐项核对",
                )?;
                require(
                    is_original_agent_turn(resources, &value)
                        && stopped_agent_turn(&session, &value)
                        && is_failed_or_cancelled_agent_turn(&value["turn"]),
                    "原执行还没有确切的停止凭证，暂时无法按此决定恢复",
                )?;
                return Ok(ruling);
            }
            if !manual_inspection(attempt)
                && is_original_agent_turn(resources, &value)
                && stopped_agent_failure_without_effect(&session, &value)
            {
                return Ok(ReconciliationFact::ReadOnlyAgentFailed { observation: value });
            }
            let open = one(
                self.store.as_ref(),
                "step_platform_calls",
                &resources.execution.id,
            )?;
            let made = one(
                self.store.as_ref(),
                "step_platform_effects",
                &resources.execution.id,
            )?;
            if is_original_agent_turn(resources, &value)
                && can_restart_interrupted_agent(&session, &value, &open, &made, attempt)
            {
                return Ok(ReconciliationFact::InterruptedAgent { observation: value });
            }
            return Err(err(
                "needs_reconciliation",
                if !is_original_agent_turn(resources, &value) {
                    "步骤或交付已变化，请刷新后查看当前执行。"
                } else if !stopped_agent_turn(&session, &value) {
                    "原执行器尚未释放，请在停止后重试。"
                } else if open.value.as_ref().is_some_and(|calls| *calls != json!([])) {
                    "原工具调用尚未结束，请在工具恢复后重试。"
                } else {
                    "这个岗位可以调用有外部影响的工具，平台无法确认中断前是否已经生效。重复核对不会有结果，需要由人核对后重试此步骤。"
                },
            ));
        }
        if let Some((source, reads)) = self.unadmitted_workflow_operation(resources)? {
            require(
                reads
                    .versions()
                    .iter()
                    .all(|version| basis.versions().contains(version)),
                "原启动准备回执已变化",
            )?;
            return Ok(ReconciliationFact::NotApplied { source });
        }
        let id = attempt.data["call_id"]
            .as_str()
            .ok_or_else(|| err("needs_reconciliation", "原执行没有可核对的工具或原生轮次"))?;
        let selected = one(self.store.as_ref(), "governance", id)?;
        let call = restored(self, &selected)?;
        require(
            call.scope.project_id() == Some(root.instance.project_id.as_str()),
            "原工具核对跨项目",
        )?;
        if call.data["remote_effect"] == "not_applied"
            && matches!(call.data["status"].as_str(), Some("failed" | "cancelled"))
        {
            return Ok(ReconciliationFact::NotApplied { source: call.id });
        }
        if call.r#type == "platform_call" {
            if call.data["status"] == "succeeded" {
                return Ok(ReconciliationFact::Platform {
                    receipt: call.data["receipt"].clone(),
                });
            }
            let effect = restored(
                self,
                &one(
                    self.store.as_ref(),
                    "governance",
                    &text(&call.data, "effect_id")?,
                )?,
            )?;
            let plan: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
            if (root.instance.cancel_requested
                || one(
                    self.store.as_ref(),
                    "workflow_stop_source",
                    &resources.execution.id,
                )?
                .value
                .is_some())
                && matches!(&plan.action, PlatformAction::Value(_))
            {
                return Ok(ReconciliationFact::NotApplied { source: effect.id });
            }
            match self.platform_observed(&effect, "result")? {
                Some((_, Ok(Some(receipt)))) => {
                    return Ok(ReconciliationFact::Platform { receipt });
                }
                // A technical preflight can fail before the extension gets a
                // writer, yet its error code can still request reconciliation.
                // Only the kernel's exact, sealed negative observation counts.
                Some((observed, Err(error)))
                    if matches!(&plan.action, PlatformAction::EngineExtension { .. })
                        && kernel_observed_not_applied(
                            &call.data,
                            &observed.resource.id,
                            &error,
                        ) =>
                {
                    let request: PlatformToolRequest =
                        serde_json::from_value(call.data["request"].clone())
                            .map_err(|e| err("storage", e.to_string()))?;
                    require(
                        effect.r#type == "platform_effect_intent"
                            && effect.immutable
                            && effect.definition_id == call.id
                            && effect.scope == call.scope
                            && effect.data["issuer"] == "kernel_platform"
                            && effect.data["request_digest"] == configuration_hash(&request)
                            && request.instance_id == root.record.id
                            && request.step_execution_id() == resources.execution.id
                            && request.caller.is_none(),
                        "未应用回执与原平台执行意图不匹配",
                    )?;
                    if let Some(fence) = &plan.fence {
                        let current =
                            restored(self, &one(self.store.as_ref(), "governance", &fence.id)?)?;
                        require(
                            current.r#type == "platform_workspace_fence"
                                && current.scope == call.scope
                                && current.data["call_id"] == call.id
                                && current.data["status"] == "closed"
                                && current.data["observation_id"] == observed.resource.id,
                            "原平台操作的写入资格尚未用同一回执关闭",
                        )?;
                    }
                    return Ok(ReconciliationFact::NotApplied { source: call.id });
                }
                _ => {}
            }
            if let Some((fact, _)) = self.project_service_outcome(&effect, &plan.action)? {
                return Ok(fact);
            }
            let inspected = (|| {
                for ext in crate::registered_engine_extensions() {
                    if let Some(receipt) = ext.recover_reconciled_attempt(
                        self,
                        root,
                        resources,
                        attempt,
                        basis,
                        &effect,
                        &plan.action,
                    )? {
                        return Ok(Some(receipt));
                    }
                }
                self.inspect_platform_reconciliation(&effect, &plan.action)
            })();
            let ruling = human_ruling(attempt)?;
            return match inspected {
                Err(error) if proved_unapplied_platform_action(&plan.action, &error) => {
                    Ok(ReconciliationFact::PlatformNotApplied {
                        source: effect.id,
                        error,
                    })
                }
                // No record answers for this call. What the person found out does, once
                // the original no longer runs.
                Ok(None) | Err(_) if ruling.is_some() => {
                    require(
                        call.data["status"] == "needs_reconciliation",
                        "原平台操作还在执行，请等它停止后再提交核对结果",
                    )?;
                    Ok(ruling.expect("checked"))
                }
                result => result.map(|r| {
                    r.map_or(ReconciliationFact::Pending, |receipt| {
                        ReconciliationFact::Platform { receipt }
                    })
                }),
            };
        }
        require(call.r#type == "tool_call", "未知工具核对协议")?;
        let invocation: ToolInvocation = serde_json::from_value(call.data["invocation"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        require(
            invocation.operation_id.as_deref() == Some(resources.execution.id.as_str()),
            "外部工具不属于原执行",
        )?;
        let mut receipt = serde_json::from_value::<ToolReceipt>(call.data["receipt"].clone()).ok();
        if receipt.is_none() {
            receipt = self
                .tool_executor
                .as_ref()
                .ok_or_else(|| err("unsupported", "缺少外部工具执行器"))?
                .inspect(&invocation)?;
        }
        if manual_inspection(attempt)
            && !root.instance.cancel_requested
            && call.data["status"] == "needs_reconciliation"
            && call.data["remote_effect"] != "applied"
            && receipt
                .as_ref()
                .is_none_or(|r| !r.success && r.remote_effect == "unknown")
        {
            let executor = self
                .tool_executor
                .as_ref()
                .ok_or_else(|| err("unsupported", "缺少外部工具执行器"))?;
            if !executor.stop_for_retry(&invocation)? {
                return Err(err("retry_writer_active", "正在停止原工具执行器"));
            }
            // A successful receipt can arrive while the writer is stopping.
            receipt = executor.inspect(&invocation)?.or(receipt);
            if receipt
                .as_ref()
                .is_none_or(|r| !r.success && r.remote_effect == "unknown")
            {
                return Ok(ReconciliationFact::InterruptedTool { receipt });
            }
        }
        Ok(receipt.map_or(ReconciliationFact::Pending, |receipt| {
            ReconciliationFact::External { receipt }
        }))
    }
}
