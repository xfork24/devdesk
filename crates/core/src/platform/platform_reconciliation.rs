//! A new explicit inspection may adopt a positive original physical receipt.
//! It cannot dispatch the old operation or overwrite newer business resources.
use crate::{
    concurrency::*,
    governance::update_record,
    platform_facts::{PlatformAction, PlatformPlan, one, restored},
    workflow_commits::WorkflowCommit,
    workflow_resources::version,
    *,
};

pub fn reconciliation_business_basis(plan: &PlatformPlan, call: &ResourceKey) -> Result<ReadSet> {
    ReadSet::new(
        plan.basis
            .versions()
            .iter()
            .filter(|v| {
                !matches!(
                    v.resource.kind.as_str(),
                    "workflow_header"
                        | "workflow_step"
                        | "workflow_run_authority"
                        | "workflow_step_authority"
                        | "tool_turn"
                        | "turn"
                        | "execution"
                        | "session"
                        | "session_live_workers"
                        | "session_input_state"
                ) && v.resource != *call
            })
            .cloned()
            .collect(),
    )
}

impl Engine {
    pub(crate) fn inspect_platform_reconciliation(
        &self,
        effect: &ConfigurationRecord,
        action: &PlatformAction,
    ) -> Result<Option<Value>> {
        require(
            effect.r#type == "platform_effect_intent" && effect.immutable,
            "核对需要原不可变执行意图",
        )?;
        match action {
            PlatformAction::Value(value) => Ok(Some(value.clone())),
            PlatformAction::EngineExtension {
                extension_id,
                handler,
                plan,
                ..
            } => {
                let Some(ext) = crate::engine_extension_by_id(extension_id) else {
                    return Err(err(
                        "extension_unavailable",
                        format!("平台工具处理器 {handler} 所属引擎扩展 {extension_id} 未注册"),
                    ));
                };
                match ext.reconcile_platform_action(self, effect, handler, plan)? {
                    Some(result) => result,
                    None => {
                        self.perform_platform_action(effect, action, false, true)
                            .result
                    }
                }
            }
            _ => {
                self.perform_platform_action(effect, action, false, true)
                    .result
            }
        }
    }
    pub(crate) fn reconciled_platform_record(
        &self,
        call: &ConfigurationRecord,
        request: &ConfigurationRecord,
        observed: &ResourceVersion,
        receipt: &Value,
    ) -> ConfigurationRecord {
        let mut row = call.clone();
        let mut data = row.data.clone();
        data["status"] = json!("succeeded");
        data["receipt"] = receipt.clone();
        data["receipt_digest"] = json!(configuration_hash(receipt));
        data["remote_effect"] = json!("applied");
        data["reconciliation_id"] = json!(request.id);
        data["reconciliation_observation_id"] = json!(observed.resource.id);
        data["finished"] = json!(now());
        update_record(&mut row, data);
        row
    }
    pub(crate) fn prepare_platform_reconciliation_admission(
        &self,
        commit: &mut WorkflowCommit<'_>,
        selected: &ResourceSnapshot,
        call: &ConfigurationRecord,
        request: &ConfigurationRecord,
        observed: &ResourceVersion,
        receipt: &Value,
    ) -> Result<()> {
        require(
            call.r#type == "platform_call"
                && call.scope == request.scope
                && request.r#type == "workflow_reconciliation"
                && call.data["request"]["instance_id"] == request.data["instance_id"],
            "显式核对不能换原调用或作用域",
        )?;
        let frozen: PlatformToolRequest = serde_json::from_value(call.data["request"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        require(
            frozen.step_execution_id() == request.data["execution_id"].as_str().unwrap_or(""),
            "显式核对不能替换原执行",
        )?;
        self.tool_executor
            .as_ref()
            .ok_or_else(|| err("unsupported", "缺少输出校验器"))?
            .validate_arguments(&frozen.definition.output_schema, receipt)?;
        commit.witness([version(selected), observed.clone()])?;
        if call.data["status"] == "succeeded" {
            require(
                call.data["receipt"] == *receipt,
                "核对不能替换已接纳的原回执",
            )?;
            return Ok(());
        }
        let effect_snapshot = one(
            self.store.as_ref(),
            "governance",
            &text(&call.data, "effect_id")?,
        )?;
        let effect = restored(self, &effect_snapshot)?;
        require(
            effect.r#type == "platform_effect_intent"
                && effect.immutable
                && effect.definition_id == call.id
                && effect.data["request_digest"] == configuration_hash(&frozen),
            "核对失去原冻结意图",
        )?;
        let plan: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        self.validate_platform_result(&plan.action, receipt)?;
        // The new reconciliation grant supplies its own explicit workflow and
        // lifecycle witnesses. Every original business/source/target version is
        // retained: adopting a physical receipt never rebases a child work or head.
        commit.witness(
            reconciliation_business_basis(&plan, &selected.resource)?
                .versions()
                .iter()
                .cloned(),
        )?;
        commit.witness([version(&effect_snapshot)])?;
        if let PlatformAction::EngineExtension {
            extension_id,
            handler,
            plan: action_plan,
            ..
        } = &plan.action
            && let Some(ext) = crate::engine_extension_by_id(extension_id)
        {
            // A workflow observation is indexed by reconciliation attempt, not
            // by physical effect. Keep its witness above, and journal the same
            // verified result against the original intent for extension cleanup.
            // Replaying this write never starts a second physical operation.
            let proof = self.platform_observe(
                &effect,
                "workflow-reconciliation",
                &Ok(Some(receipt.clone())),
            )?;
            commit.witness([proof.clone()])?;
            for change in ext.on_platform_result_admitted(
                self,
                &effect,
                handler,
                action_plan,
                &proof,
                receipt,
            )? {
                commit.change(change)?;
            }
        }
        for change in &plan.changes {
            commit.change(change.clone())?;
        }
        if let Some(head) = &plan.head {
            let mut next = head
                .value
                .clone()
                .ok_or_else(|| err("not_found", "原代码头缺失"))?;
            next["data"]["revision"] = json!(text(receipt, "revision")?);
            next["revision"] = json!(head.revision + 1);
            commit.change(ResourceChange {
                resource: head.resource.clone(),
                value: next,
            })?;
        }
        if let Some(fence) = &plan.fence {
            let mut closed = fence.clone();
            let mut data = closed.data.clone();
            data["status"] = json!("closed");
            data["reconciliation_id"] = json!(request.id);
            data["observation_id"] = json!(observed.resource.id);
            update_record(&mut closed, data);
            commit.change(ResourceChange {
                resource: ResourceKey::new("governance", &closed.id),
                value: closed.to_storage(),
            })?;
        }
        let next = self.reconciled_platform_record(call, request, observed, receipt);
        commit.change(ResourceChange {
            resource: selected.resource.clone(),
            value: self.store.encode_runtime_record(&next)?,
        })?;
        Ok(())
    }
}

fn frozen_local_read(plan: &PlatformPlan) -> Result<&Value> {
    require(
        plan.changes.is_empty()
            && plan.head.is_none()
            && plan.fence.is_none()
            && plan.permit.is_none()
            && plan.domain_checks.is_empty(),
        "此调用含业务更新或额外授权，需按原工作流核对",
    )?;
    match &plan.action {
        PlatformAction::Value(value) => Ok(value),
        _ => Err(err(
            "unsupported",
            "此入口仅核对原意图中已经冻结的本地读取结果",
        )),
    }
}

impl Engine {
    /// An operator can inspect a stopped native caller's already frozen local
    /// value or an atomic delegation outbox entry. This performs no external action and never
    /// substitutes a supplied receipt or current business/source version.
    pub(crate) fn reconcile_frozen_platform_read(
        &self,
        method: &str,
        command: &Command,
        context: &InvocationContext,
    ) -> Result<Option<Value>> {
        if method != "tool.call.reconcile" {
            return Ok(None);
        }
        let target = command
            .target
            .as_deref()
            .ok_or_else(|| err("invalid_params", "需要原工具调用标识"))?;
        let selected = one(self.store.as_ref(), "governance", target)?;
        if !selected
            .value
            .as_ref()
            .is_some_and(|value| value["type"] == "platform_call")
        {
            return Ok(None);
        }
        context.require_scope(self.store.project_id().as_deref())?;
        require(
            context.can_sign_human_decision(),
            "平台读取核对需要真实操作员入口",
        )?;
        require(!command.command_id.is_empty(), "command_id 不能为空")?;
        let call = restored(self, &selected)?;
        require(
            call.scope.project_id() == self.store.project_id().as_deref(),
            "平台调用跨项目",
        )?;
        let fingerprint =
            configuration_hash(&("platform-read-reconciliation/v1", command, context));
        if let Some(receipt) = self
            .store
            .replay_commit(&command.command_id, &fingerprint)?
        {
            return self.store.restore_runtime_record(&receipt.result).map(Some);
        }
        let expected = command
            .expected_revision
            .ok_or_else(|| err("precondition_required", "读取核对需要原调用版本"))?;
        if expected != selected.revision {
            return Err(err("revision_conflict", "原平台调用已变化"));
        }
        require(
            call.data["status"] == "needs_reconciliation",
            "原平台读取不在等待核对",
        )?;
        require(
            command.payload.as_object().is_some_and(|payload| {
                payload
                    .keys()
                    .all(|key| matches!(key.as_str(), "resolution" | "reason"))
            }) && command.payload["resolution"].as_str().unwrap_or("inspect") == "inspect",
            "读取核对仅接受检查请求；回执由原冻结意图提供",
        )?;
        let reason = text(&command.payload, "reason")?;
        require(reason.len() <= 65536, "核对说明超出预算")?;
        let request: PlatformToolRequest = serde_json::from_value(call.data["request"].clone())
            .map_err(|error| err("storage", error.to_string()))?;
        let caller = request
            .caller
            .as_ref()
            .ok_or_else(|| err("unsupported", "工作流工具步骤沿原执行核对"))?;
        require(
            request.execution_id == call.id
                && request.project_id == call.scope.project_id().unwrap_or("")
                && request.definition_ref.as_deref() == Some(caller.tool_ref.as_str())
                && (request.read_only_call()
                    || request.definition.qualified_name == "workflow.delegation.offer"),
            "仅可检查原只读调用或原子发件登记",
        )?;
        let effect_snapshot = one(
            self.store.as_ref(),
            "governance",
            &text(&call.data, "effect_id")?,
        )?;
        let effect = restored(self, &effect_snapshot)?;
        require(
            effect.r#type == "platform_effect_intent"
                && effect.immutable
                && effect.definition_id == call.id
                && effect.scope == call.scope
                && effect.data["request_digest"] == configuration_hash(&request),
            "读取核对失去原不可变意图",
        )?;
        let plan: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
            .map_err(|error| err("storage", error.to_string()))?;
        let resources = crate::workflow_resources::WorkflowResources::read(
            self.store.as_ref(),
            &request.instance_id,
            &caller.execution_id,
        )?;
        require(
            resources.instance.owner_id == request.owner_id
                && resources.instance.project_id == request.project_id
                && resources.execution.session_id.as_deref() == Some(caller.session_id.as_str())
                && resources.execution.turn_id.as_deref() == Some(caller.turn_id.as_str()),
            "原平台读取与执行、会话或轮次不符",
        )?;
        let observed = one(
            self.store.as_ref(),
            "workflow_turn_observation",
            &caller.turn_id,
        )?;
        let source = observed
            .value
            .as_ref()
            .ok_or_else(|| err("not_found", "原轮次观察缺失"))?;
        let stops = source["stop_proofs"].as_array();
        let stopped = stops.is_some_and(|proofs| {
            !proofs.is_empty()
                && proofs.iter().all(|proof| {
                    proof["session_id"] == caller.session_id
                        && proof["turn_id"] == caller.turn_id
                        && proof["writer_revoked"] == true
                })
                && proofs
                    .iter()
                    .any(|proof| proof["operation_id"] == caller.operation_id)
        });
        require(
            stopped
                && source["turn"]["id"] == caller.turn_id
                && source["turn"]["session_id"] == caller.session_id
                && source["turn"]["project_id"] == request.project_id
                && source["turn"]["finished"].is_u64()
                && matches!(
                    source["turn"]["status"].as_str(),
                    Some("completed" | "failed" | "cancelled")
                )
                && source["task_source"]["data"]["source"]["execution_id"] == caller.execution_id
                && source["task_source"]["data"]["source"]["instance_id"] == request.instance_id,
            "原读取缺少该轮次、原执行和原 Worker 的确切停止证明",
        )?;
        let workers = one(
            self.store.as_ref(),
            "session_live_workers",
            &caller.session_id,
        )?;
        require(
            workers
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty),
            "原会话还有活动写者",
        )?;
        let worker = one(self.store.as_ref(), "tool_worker", &caller.operation_id)?;
        require(worker.revision == 0, "原 Worker 的执行资格尚未撤销")?;
        let session = one(self.store.as_ref(), "tool_session", &caller.session_id)?;
        let turn = one(self.store.as_ref(), "tool_turn", &caller.turn_id)?;
        // Only the stopped native lifecycle is renewed. Original business,
        // configuration and writer-family witnesses remain exact.
        let original_basis = reconciliation_business_basis(&plan, &selected.resource)?;
        let reads = ReadSet::new(
            original_basis
                .versions()
                .iter()
                .filter(|version| {
                    !matches!(
                        version.resource.kind.as_str(),
                        "tool_worker" | "tool_session"
                    )
                })
                .cloned()
                .collect(),
        )?
        .merge(resources.reads.versions().iter().cloned())?
        .merge([
            version(&selected),
            version(&effect_snapshot),
            version(&observed),
            version(&workers),
            version(&worker),
            version(&session),
            version(&turn),
        ])?;
        let is_offer = request.definition.qualified_name == "workflow.delegation.offer";
        let (reads, result) = if is_offer {
            require(
                matches!(&plan.action,PlatformAction::ProjectService{request:frozen} if configuration_hash(frozen)==configuration_hash(&request))
                    && plan.changes.is_empty()
                    && plan.fence.is_none()
                    && plan.head.is_none()
                    && plan.permit.is_none()
                    && plan.domain_checks.is_empty(),
                "原委托意图或写入边界不符",
            )?;
            let (guard, value) = crate::workflow_delegation::inspect_offer(
                self,
                &request,
                &resources.instance.root_instance_id,
            )?;
            (reads.merge([guard])?, value)
        } else {
            (reads, Some(frozen_local_read(&plan)?.clone()))
        };
        if let Some(value) = &result {
            self.tool_executor
                .as_ref()
                .ok_or_else(|| err("unsupported", "缺少输出校验器"))?
                .validate_arguments(&request.definition.output_schema, value)?;
        }
        let provenance = context.prepare_record(method, command);
        let digest = configuration_hash(&(self.store.namespace(), &command.command_id));
        let mut inspection = crate::governance::record(
            "platform_read_reconciliation",
            call.id.clone(),
            call.scope.clone(),
            reason,
            1,
            None,
            json!({"issuer":"kernel_platform","actor":context.actor(),"operator":context.operator_identity(),"original_call_version":version(&selected),"original_call_digest":configuration_hash(&call.data),"effect_id":effect.id,"effect_digest":configuration_hash(&effect.data),"source_turn":caller.turn_id,"source_worker":caller.operation_id,"command_context_id":provenance.resource.id}),
            true,
        );
        inspection.id = format!("platform-read-reconciliation:{digest}");
        let mut proof = crate::governance::record(
            "platform_effect_observation",
            inspection.id.clone(),
            call.scope.clone(),
            if is_offer {
                "原子发件凭证的显式核对"
            } else {
                "原冻结本地读取的显式核对"
            }
            .into(),
            1,
            None,
            json!({"issuer":"kernel_platform","phase":"result","effect_id":inspection.id,"effect_digest":configuration_hash(&inspection.data),"original_effect_id":effect.id,"result":Result::<Option<Value>>::Ok(result.clone()),"remote_effect":if result.is_some(){"applied"}else{"not_applied"}}),
            true,
        );
        proof.id = format!("platform-read-observation:{digest}");
        let proof_version = ResourceVersion {
            resource: ResourceKey::new("governance", &proof.id),
            revision: 1,
        };
        let mut next = if let Some(value) = result {
            let mut row =
                self.reconciled_platform_record(&call, &inspection, &proof_version, &value);
            row.data.as_object_mut().unwrap().remove("error");
            row
        } else {
            let mut row = call.clone();
            let mut data = row.data.clone();
            data["status"] = json!("failed");
            data["remote_effect"] = json!("not_applied");
            data["reconciliation_id"] = json!(inspection.id);
            data["reconciliation_observation_id"] = json!(proof.id);
            data["finished"] = json!(now());
            update_record(&mut row, data);
            row
        };
        next.data["previous_error"] = call.data["error"].clone();
        next.data["reconciliation_reply_sent"] = json!(false);
        next.content_hash = content_digest(&next.refs, &next.data);
        let changes = vec![
            ResourceChange {
                resource: selected.resource.clone(),
                value: self.store.encode_runtime_record(&next)?,
            },
            ResourceChange {
                resource: ResourceKey::new("governance", &inspection.id),
                value: inspection.to_storage(),
            },
            ResourceChange {
                resource: proof_version.resource.clone(),
                value: proof.to_storage(),
            },
            provenance,
        ];
        let reads = reads.merge(
            changes
                .iter()
                .filter(|change| change.resource != selected.resource)
                .map(|change| ResourceVersion {
                    resource: change.resource.clone(),
                    revision: 0,
                }),
        )?;
        let receipt = self.store.commit_changes(&PreparedChangeSet {
            command_id: command.command_id.clone(),
            fingerprint,
            read_set: reads,
            changes,
            result: json!(next),
            time: now() as i64,
        })?;
        self.store.restore_runtime_record(&receipt.result).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_read_inspection_rejects_external_actions_and_every_write_guard() {
        let pure = PlatformPlan {
            domain_checks: vec![],
            action: PlatformAction::Value(json!({"original": "frozen"})),
            basis: ReadSet::new(vec![]).unwrap(),
            changes: vec![],
            head: None,
            fence: None,
            permit: None,
        };
        assert_eq!(
            frozen_local_read(&pure).unwrap(),
            &json!({"original":"frozen"})
        );
        let mut external = pure.clone();
        external.action = PlatformAction::DomainRead {
            project: "project".into(),
            handler: "current-reader".into(),
            input: json!({}),
        };
        assert!(frozen_local_read(&external).is_err());
        external.action = PlatformAction::EngineExtension {
            extension_id: "external".into(),
            handler: "read-only-but-not-frozen".into(),
            read_only: true,
            staged: false,
            plan: json!({}),
        };
        assert!(frozen_local_read(&external).is_err());
        let mut guarded = pure.clone();
        guarded.changes.push(ResourceChange {
            resource: ResourceKey::new("head", "target"),
            value: json!({"changed":true}),
        });
        assert!(frozen_local_read(&guarded).is_err());
        guarded = pure.clone();
        guarded.head = Some(ResourceSnapshot {
            resource: ResourceKey::new("head", "target"),
            revision: 1,
            value: Some(json!({})),
        });
        assert!(frozen_local_read(&guarded).is_err());
        guarded = pure.clone();
        guarded.fence = Some(crate::governance::record(
            "workspace_fence",
            "fence".into(),
            Scope::global(),
            "Original workspace fence".into(),
            1,
            None,
            json!({}),
            true,
        ));
        assert!(frozen_local_read(&guarded).is_err());
        guarded = pure.clone();
        guarded.permit = Some(WorkflowActionPermit {
            instance_id: "instance".into(),
            plan_revision_id: "plan".into(),
            candidate_digest: "candidate".into(),
            target_revision: "target".into(),
            requirements: Default::default(),
            decision_refs: vec![],
        });
        assert!(frozen_local_read(&guarded).is_err());
        guarded = pure;
        guarded
            .domain_checks
            .push(crate::platform_facts::DomainEvidenceCheck {
                handler: "original-validator".into(),
                input: json!({}),
            });
        assert!(frozen_local_read(&guarded).is_err());
    }

    #[test]
    fn renewed_reconciliation_authority_never_rebases_business_or_writer_guards() {
        let call = ResourceKey::new("governance", "original-call");
        let versions = [
            ("workflow_header", "run", 2),
            ("workflow_step", "step", 3),
            ("governance", "original-call", 4),
            ("head", "target", 17),
            ("governance", "workspace-fence", 1),
            ("conversation_writers", "project", 8),
            ("catalog_clock", "configuration", 12),
        ]
        .map(|(kind, id, revision)| ResourceVersion {
            resource: ResourceKey::new(kind, id),
            revision,
        });
        let plan = PlatformPlan {
            domain_checks: Vec::new(),
            action: PlatformAction::Value(Value::Null),
            basis: ReadSet::new(versions.to_vec()).unwrap(),
            changes: vec![],
            head: None,
            fence: None,
            permit: None,
        };
        let business = reconciliation_business_basis(&plan, &call).unwrap();
        assert_eq!(business.versions().len(), 4);
        assert!(
            business
                .merge([
                    ResourceVersion {
                        resource: ResourceKey::new("workflow_header", "run"),
                        revision: 5
                    },
                    ResourceVersion {
                        resource: call,
                        revision: 6
                    },
                ])
                .is_ok()
        );
        for (kind, id, revision) in [
            ("head", "target", 18),
            ("governance", "workspace-fence", 2),
            ("conversation_writers", "project", 9),
            ("catalog_clock", "configuration", 13),
        ] {
            assert!(
                business
                    .merge([ResourceVersion {
                        resource: ResourceKey::new(kind, id),
                        revision
                    }])
                    .is_err()
            );
        }
    }
}
