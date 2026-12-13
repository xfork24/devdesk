use super::*;

impl Engine {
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
            let resolution = attempt.data["resolution"].as_str().unwrap_or("inspect");
            if resolution != "inspect" {
                require(
                    attempt.data["actor"]["kind"] == "human",
                    "人工副作用裁定需要真实 Human 签署",
                )?;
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
                return Ok(ReconciliationFact::HumanEffect {
                    resolution: resolution.into(),
                    evidence: text(&attempt.data, "evidence")?,
                });
            }
            if is_original_agent_turn(resources, &value)
                && stopped_agent_failure_without_effect(&session, &value)
            {
                return Ok(ReconciliationFact::ReadOnlyAgentFailed { observation: value });
            }
            if is_original_agent_turn(resources, &value)
                && stopped_agent_can_preserve_workspace(&session, &value)
            {
                return Ok(ReconciliationFact::InterruptedAgent { observation: value });
            }
            return Err(err(
                "needs_reconciliation",
                if value["turn"]["status"] == "failed" {
                    "原执行已失败并停止，但内部调用或工作区尚未结算。"
                } else {
                    "DevDesk 还没有可接纳的完整结果，也未能确认所有内部操作已停止。"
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
            if let Some((_, Ok(Some(receipt)))) = self.platform_observed(&effect, "result")? {
                return Ok(ReconciliationFact::Platform { receipt });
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
            return match inspected {
                Err(error) if proved_unapplied_platform_action(&plan.action, &error) => {
                    Ok(ReconciliationFact::PlatformNotApplied {
                        source: effect.id,
                        error,
                    })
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
        if let Ok(receipt) = serde_json::from_value::<ToolReceipt>(call.data["receipt"].clone()) {
            return Ok(ReconciliationFact::External { receipt });
        }
        self.tool_executor
            .as_ref()
            .ok_or_else(|| err("unsupported", "缺少外部工具执行器"))?
            .inspect(&invocation)
            .map(|r| {
                r.map_or(ReconciliationFact::Pending, |receipt| {
                    ReconciliationFact::External { receipt }
                })
            })
    }
}
