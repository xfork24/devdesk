//! Preserve quiescent, uncommitted work between Turns of the same execution.
use crate::runtime_support::*;

pub(crate) fn checkpoint_within_scope(checkpoint: &Value) -> bool {
    let scope = &checkpoint["authorization"];
    let within = |name: &str, parent: &str| {
        parent == "." || name == parent || name.starts_with(&format!("{parent}/"))
    };
    checkpoint["state"]["files"]
        .as_array()
        .is_some_and(|files| {
            files.iter().all(|file| {
                let name = file["path"].as_str().unwrap_or("");
                !name.is_empty()
                    && scope["writable_paths"].as_array().is_some_and(|paths| {
                        paths
                            .iter()
                            .any(|p| p.as_str().is_some_and(|p| within(name, p)))
                    })
                    && !scope["read_only_paths"].as_array().is_some_and(|paths| {
                        paths
                            .iter()
                            .any(|p| p.as_str().is_some_and(|p| within(name, p)))
                    })
            })
        })
}

/// The plan revision and contract the kept checkpoint must have been taken
/// under. Without an amendment that is the execution's own; a timeout extension
/// or a runtime switch names the stopped attempt's, and only for exactly this
/// successor.
pub(crate) fn frozen_checkpoint_contract(
    execution: &StepExecution,
    amendment: &Value,
) -> Result<(String, String)> {
    if amendment.is_null() {
        return Ok((
            execution.plan_revision_id.clone(),
            execution.contract_digest.clone(),
        ));
    }
    require(
        matches!(
            amendment["kind"].as_str(),
            Some("timeout_extension" | "runtime_switch")
        ) && amendment["to_plan_revision_id"] == execution.plan_revision_id
            && amendment["to_contract_digest"] == execution.contract_digest,
        "原工作区延期记录与本次执行不匹配",
    )?;
    let field = |name: &str| {
        amendment[name]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| err("storage", "原工作区延期记录不完整"))
    };
    Ok((
        field("from_plan_revision_id")?,
        field("from_contract_digest")?,
    ))
}

/// The dispatch of the newest input of an execution. One that was sent again after a
/// provider wait has an operation of its own.
fn unsent_input_operation(execution: &StepExecution) -> String {
    devdesk_core::step_operation(execution, "conversation.send", execution.sequence)
}

fn legacy_chunked_workspace_refusal(original: &Value, error: &Error) -> bool {
    if error.code != "blocked" || error.message != "代码视图归属不符" {
        return false;
    }
    let request = &original["request"];
    let lease = &request["workspace"];
    let handle = &lease["handle"];
    let view = &handle["source"]["payload"];
    let task = &request["configured_task"]["task"];
    let Some(port) = task["authorization"]["workspace_input"].as_str() else {
        return false;
    };
    let rendered = &task["inputs"][port];
    let source = &task["input_sources"][port];
    handle["source"]["kind"] == "extension_workspace"
        && handle["source"]["workspace_kind"] == "git_worktree"
        && handle["version"].is_string()
        && handle["version"] == view["revision"]
        && handle["project_id"].is_string()
        && handle["project_id"] == request["session"]["project_id"]
        && handle["project_id"] == view["context"]["project"]
        && handle["owner_id"].is_string()
        && handle["owner_id"] == view["context"]["source"]["owner"]
        && handle["owner_id"] != request["session"]["owner_id"]
        && request["session"]["id"] == original["session_id"]
        && request["execution"]["operation_id"] == original["worker_operation_id"]
        && lease["session_id"] == original["session_id"]
        && lease["operation_id"] == original["worker_operation_id"]
        && rendered["complete"] == false
        && rendered["source_output_id"].is_string()
        && rendered["source_output_id"] == source["source_output_id"]
        && rendered["value_digest"].is_string()
        && rendered["value_digest"] == source["value_digest"]
}

impl EngCommit<'_, '_> {
    pub(crate) fn preserve_interrupted_workspace(
        &mut self,
        resources: &WorkflowResources,
        session: &Session,
        turn: &str,
    ) -> Result<Id> {
        let (checkpoint, reads) = Eng(self.engine)
            .workspace_turn_checkpoint(session, turn)?
            .ok_or_else(|| {
                err(
                    "workspace_recovery_required",
                    "找不到原执行的工作区，已保留现场",
                )
            })?;
        let authority = &checkpoint.data["authority"];
        let execution = &resources.execution;
        require(
            authority["execution_id"] == execution.id
                && authority["session_id"] == session.id
                && authority["plan_revision_id"] == execution.plan_revision_id
                && authority["node_id"] == execution.node_id
                && authority["input_digest"] == execution.input_digest
                && authority["contract_digest"] == execution.contract_digest
                && checkpoint_within_scope(&checkpoint.data),
            "原工作区已离开冻结版本或授权范围，已保留现场",
        )?;
        let view: FrozenCode = serde_json::from_value(checkpoint.data["view"].clone())
            .map_err(|error| err("storage", error.to_string()))?;
        self.witness(reads.versions().iter().cloned())?;
        self.require_interrupted_workspace_state(&view, &checkpoint.data["state"])?;
        if reads.require(&ResourceKey::new("governance", &checkpoint.id))? == 0 {
            self.insert_record(&checkpoint)?;
        }
        Ok(checkpoint.id)
    }

    pub(crate) fn require_interrupted_workspace_state(
        &mut self,
        view: &FrozenCode,
        expected: &Value,
    ) -> Result<()> {
        let writers = one(
            self.engine.store.as_ref(),
            "conversation_writers",
            &view.context.project,
        )?;
        self.witness([version(&writers)])?;
        require(
            writers
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|writers| {
                    writers
                        .iter()
                        .all(|writer| writer["workspace_path"] != view.context.source.worktree)
                }),
            "原工作区仍有执行者，已保留现场",
        )?;
        require(
            crate::ports::engineering_services(self.engine)
                .git
                .working_state(&view.context, &view.revision)?
                .as_ref()
                == Some(expected),
            "原工作区在停止后发生变化，已保留现场",
        )?;
        Ok(())
    }

    pub(crate) fn prepare_output_repair_successor(
        &mut self,
        resources: &WorkflowResources,
        next: &mut StepExecution,
    ) -> Result<()> {
        let id = self.object_id("output-repair-successor-session")?;
        let previous = resources.execution.session_id.as_deref().unwrap();
        let selected = one(self.engine.store.as_ref(), "session", previous)?;
        self.witness([version(&selected)])?;
        let mut session: Session = serde_json::from_value(
            self.engine.store.restore_runtime_value(
                selected
                    .value
                    .as_ref()
                    .ok_or_else(|| err("not_found", "原作者会话缺失"))?,
            )?,
        )
        .map_err(|error| err("storage", error.to_string()))?;
        require(
            session.lifecycle == Some(SessionLifecycle::RequiresSuccessor)
                && session.origin == Origin::External
                && session.project_id.as_deref() == Some(&resources.instance.project_id)
                && Some(&session.agent) == resources.execution.agent_revision_id.as_ref(),
            "原作者会话状态或绑定已变化",
        )?;
        session.id = id.clone();
        session.predecessor = Some(previous.into());
        session.external_session = None;
        session.lifecycle = Some(SessionLifecycle::Prepared);
        session.revision = 1;
        let session_key = ResourceKey::new("session", &id);
        self.witness([ResourceVersion {
            resource: session_key.clone(),
            revision: 0,
        }])?;
        let encoded = self.engine.store.encode_runtime_value(&json!(session))?;
        self.change(ResourceChange {
            resource: session_key,
            value: encoded,
        })?;
        for (kind, prefix) in [
            ("agent_session", "agent-session"),
            ("configured_session", "formal-session-source"),
        ] {
            let old = one(
                self.engine.store.as_ref(),
                "governance",
                &format!("{prefix}:{previous}"),
            )?;
            let source = restored(self.engine, &old)?;
            require(
                source.r#type == kind
                    && source.immutable
                    && source.definition_id == previous
                    && source.scope == resources.record.scope,
                "原作者会话关联已变化",
            )?;
            self.witness([version(&old)])?;
            let mut association = record(
                kind,
                id.clone(),
                source.scope,
                source.name,
                1,
                None,
                source.data,
                true,
            );
            association.id = format!("{prefix}:{id}");
            self.insert_record(&association)?;
        }
        let turn = resources.execution.turn_id.as_deref().unwrap();
        let mut handoff = record(
            "workspace_output_repair_successor",
            id.clone(),
            resources.record.scope.clone(),
            "后继作者沿用原授权工作区".into(),
            1,
            None,
            json!({"previous_session_id":previous, "checkpoint_id":format!("workspace-checkpoint:{turn}"),
                "recovery_proof":format!("workflow-agent-output-repair:{}:{turn}",next.id)}),
            true,
        );
        handoff.id = format!("workspace-output-repair-successor:{id}");
        self.insert_record(&handoff)?;
        next.runtime_context["binding"] = public_binding(
            &id,
            session
                .runtime_binding
                .as_ref()
                .ok_or_else(|| err("storage", "原作者会话没有冻结运行绑定"))?,
        );
        next.session_id = Some(id);
        Ok(())
    }

    pub(crate) fn record_output_repair_wait(
        &mut self,
        resources: &WorkflowResources,
        turn: &str,
        started: u64,
        finished: u64,
    ) -> Result<()> {
        require(finished >= started, "原交付校验失败晚于补正派发")?;
        let id = format!(
            "workflow-output-repair-wait:{}:{turn}",
            resources.execution.id
        );
        let previous = one(self.engine.store.as_ref(), "governance", &id)?;
        self.witness([version(&previous)])?;
        if previous.value.is_none() {
            let mut wait = record(
                "workflow_wait_interval",
                resources.execution.id.clone(),
                resources.record.scope.clone(),
                "等待补正未接纳交付".into(),
                1,
                None,
                json!({"started":started,"finished":finished,"reason":"agent_output_repair","turn_id":turn}),
                true,
            );
            wait.id = id;
            self.insert_record(&wait)?;
        }
        Ok(())
    }
}

impl Eng<'_> {
    pub(crate) fn workspace_turn_checkpoint(
        &self,
        session: &Session,
        tid: &str,
    ) -> Result<Option<(ConfigurationRecord, ReadSet)>> {
        let selected = one(self.store.as_ref(), "conversation_open_seed", tid)?;
        if selected.value.is_none() {
            return Ok(None);
        }
        let seed = ConfigurationRecord::from_storage(selected.value.clone().unwrap())?;
        let request = &seed.data["request"];
        let code = if request["code_view"].is_null() {
            &request["workspace"]["handle"]["source"]["payload"]
        } else {
            &request["code_view"]
        };
        if !request["configured_task"].is_object() || code.is_null() {
            return Ok(None);
        }
        let view: FrozenCode =
            serde_json::from_value(code.clone()).map_err(|e| err("storage", e.to_string()))?;
        let binding: RuntimeBinding = serde_json::from_value(
            self.store
                .restore_runtime_value(&request["session"]["runtime_binding"])?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        if !seed.data["authority"]["workflow"].is_object()
            || request["session"]["id"] != session.id
            || request["session"]["agent"] != session.agent
            || Some(&binding) != session.runtime_binding.as_ref()
            || session
                .runtime_binding
                .as_ref()
                .is_none_or(|b| b.tool_policy == ToolPolicy::ReadOnly)
        {
            return Ok(None);
        }
        let state = match self.git().working_state(&view.context, &view.revision) {
            Ok(Some(state)) => state,
            Ok(None) => return Ok(None),
            Err(error) => json!({"error":error}),
        };
        let mut checkpoint = record(
            "workspace_continuation_checkpoint",
            session.id.clone(),
            Scope::project(
                session
                    .project_id
                    .as_deref()
                    .ok_or_else(|| err("invalid_scope", "工作区缺少项目"))?,
            ),
            "保留同一执行的未封存工作".into(),
            1,
            None,
            json!({"issuer":"kernel_workspace_checkpoint","session_id":session.id,"turn_id":tid,"authority":seed.data["authority"]["workflow"],"agent_revision_id":session.agent,"view":view,"authorization":binding.permissions.as_ref().map(|p|&p.scope),"state":state}),
            true,
        );
        checkpoint.id = format!("workspace-checkpoint:{tid}");
        let existing = one(self.store.as_ref(), "governance", &checkpoint.id)?;
        if let Some(raw) = &existing.value {
            let saved = ConfigurationRecord::from_storage(raw.clone())?;
            require(
                saved.r#type == checkpoint.r#type
                    && saved.immutable
                    && saved.scope == checkpoint.scope
                    && saved.definition_id == checkpoint.definition_id
                    && checkpoint
                        .data
                        .as_object()
                        .unwrap()
                        .iter()
                        .all(|(k, v)| saved.data[k] == *v),
                "原工作区检查点与当前现场不同",
            )?;
            checkpoint = saved;
        }
        Ok(Some((
            checkpoint,
            ReadSet::new(vec![version(&selected), version(&existing)])?,
        )))
    }

    /// Positive startup observation plus absence of a dispatch grant. A message
    /// containing "not_applied" is not proof; only the immutable native receipt is.
    pub(crate) fn unapplied_conversation_start(
        &self,
        tid: &str,
    ) -> Result<Option<(Error, Id, ReadSet)>> {
        let seed = one(self.store.as_ref(), "conversation_open_seed", tid)?;
        if seed.value.is_none() {
            return Ok(None);
        }
        let original = ConfigurationRecord::from_storage(seed.value.clone().unwrap())?;
        let fingerprint = text(&original.data, "fingerprint")?;
        let observed = one(
            self.store.as_ref(),
            "governance",
            &format!("conversation-open-observation:{fingerprint}"),
        )?;
        let dispatch = one(
            self.store.as_ref(),
            "governance",
            &format!("conversation-dispatch:{fingerprint}"),
        )?;
        let turn = one(self.store.as_ref(), "turn", tid)?;
        let Some(raw) = &observed.value else {
            return Ok(None);
        };
        let observation = restored(self.0, &observed)?;
        let failure: Result<devdesk_core::ports::SessionReceipt> =
            serde_json::from_value(observation.data["value"]["result"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        let Err(mut error) = failure else {
            return Ok(None);
        };
        if observation.r#type != "conversation_start_observation"
            || !observation.immutable
            || raw["definition_id"] != original.id
            || observation.data["phase"] != "open"
            || observation.data["turn_id"] != tid
            || observation.data["session_id"] != original.data["session_id"]
            || observation.data["worker_operation_id"] != original.data["worker_operation_id"]
            || dispatch.value.is_some()
            || turn.value.as_ref().is_none_or(|t| {
                t["session_id"] != original.data["session_id"]
                    || t["consumed"] == true
                    || !t["external_turn"].is_null()
            })
        {
            return Ok(None);
        }
        let mut versions = vec![
            version(&seed),
            version(&observed),
            version(&dispatch),
            version(&turn),
        ];
        if error
            .execution_failure
            .as_ref()
            .is_none_or(|f| f.effect != ExecutionFailureEffect::NotApplied)
        {
            // These older local refusals lacked a typed disposition. Require
            // the matching open receipt and proof of no worker or issued input.
            let legacy_cache = error.code == "storage"
                && error.message == "prefix not found"
                && error.context.iter().any(|context| {
                    context.operation == "adapter storage"
                        && context.details["cause"] == "StripPrefixError(())"
                });
            let legacy_workspace = legacy_chunked_workspace_refusal(&original.data, &error);
            let legacy_handshake = error.code == "needs_reconciliation"
                && error.message.starts_with("协议调用 ")
                && error.message.ends_with(" 超时或协议通道关闭；禁止重复派发")
                && error.location.as_ref().is_some_and(|location| {
                    matches!(
                        location.file.as_str(),
                        "crates/adapters/src/jsonl.rs" | "crates/adapters/src/harness/jsonl.rs"
                    )
                });
            // Older Pi workers discarded the session_start notification.
            // Recover only a recorded local refusal, never a later tool error.
            let pi_start_refusal = error.code == "policy_not_enforced"
                && error.message == "pi 未确认已装载冻结权限"
                && error
                    .location
                    .as_ref()
                    .is_some_and(|l| l.file == "crates/adapters/src/harness/pi.rs");
            if error.execution_failure.is_some()
                || (!legacy_cache && !legacy_workspace && !legacy_handshake && !pi_start_refusal)
            {
                return Ok(None);
            }
            let session_id = text(&original.data, "session_id")?;
            let session = one(self.store.as_ref(), "session", &session_id)?;
            let worker = one(
                self.store.as_ref(),
                "execution",
                &text(&original.data, "execution_id")?,
            )?;
            if !session.value.as_ref().is_some_and(|row| {
                (!legacy_cache
                    || row["runtime_binding"]["installation"]["key"]["provider"] == "codex")
                    && (!pi_start_refusal
                        || row["runtime_binding"]["installation"]["key"]["provider"] == "pi")
                    && row["external_session"].is_null()
            }) || !worker.value.as_ref().is_some_and(|row| {
                row["session_id"] == session_id
                    && row["operation_id"] == original.data["worker_operation_id"]
                    && (row["status"] == "released"
                        || (legacy_handshake && row["status"] == "cleanup_failed"))
                    && row["writer_revoked"] == true
                    && row["container_id"].is_null()
            }) || !turn
                .value
                .as_ref()
                .is_some_and(|row| row["external_message"].is_null())
            {
                return Ok(None);
            }
            versions.extend([version(&session), version(&worker)]);
            error.message = if pi_start_refusal {
                "原 Pi 权限加载未确认，已核对容器停止且未派发输入"
            } else if legacy_handshake {
                "原 Harness 握手失败，已撤销原容器写权限，轮次输入未发送"
            } else if legacy_workspace {
                "旧版工作区挂载误将产物引用当作授权，原轮次输入未发送"
            } else {
                "旧版 Codex 会话缓存准备失败，原轮次输入未发送"
            }
            .into();
            error = error.technical_not_applied();
        }
        Ok(Some((error, observation.id, ReadSet::new(versions)?)))
    }

    pub(crate) fn reconcile_workspace_continuation(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        require(
            matches!(context.actor(), WorkflowActor::Human),
            "历史未封存现场的采用需要明确维护指令",
        )?;
        self.recover_workspace_continuation(c, fingerprint, context, None)
    }
    pub(crate) fn workspace_recovery_source(
        &self,
        execution: &StepExecution,
    ) -> Result<Option<(Id, Id)>> {
        let Some(sid) = execution.session_id.as_deref() else {
            return Ok(None);
        };
        let latest = one(self.store.as_ref(), "session_latest_turn", sid)?;
        let Some(tid) = latest.value.as_ref().and_then(|t| t["id"].as_str()) else {
            return Ok(None);
        };
        if self.unapplied_conversation_start(tid)?.is_none() {
            return Ok(None);
        }
        let selected = one(self.store.as_ref(), "workspace_continuation_source", sid)?;
        let Some(raw) = selected.value else {
            return Ok(None);
        };
        let checkpoint = ConfigurationRecord::from_storage(raw)?;
        if checkpoint.data["issuer"] != "kernel_workspace_checkpoint"
            || !checkpoint.immutable
            || checkpoint.data["authority"]["execution_id"] != execution.id
            || checkpoint.data["authority"]["contract_digest"] != execution.contract_digest
            || checkpoint.data["authority"]["input_digest"] != execution.input_digest
        {
            return Ok(None);
        }
        Ok(Some((tid.into(), text(&checkpoint.data, "turn_id")?)))
    }
    pub(crate) fn recover_workspace_continuation(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
        authority: Option<&WorkspaceRecoveryAuthority<'_>>,
    ) -> Result<Value> {
        require(
            matches!(context.actor(), WorkflowActor::Human) || authority.is_some(),
            "缺少原生核对授权",
        )?;
        text(&c.payload, "reason")?;
        if let Some(receipt) = self.store.replay_commit(&c.command_id, fingerprint)? {
            return Ok(receipt.result);
        }
        let root = WorkflowHeaderFacts::read(
            self.0,
            c.target
                .as_deref()
                .ok_or_else(|| err("invalid_params", "缺少流程"))?,
        )?;
        root.active()?;
        require(
            !root.instance.paused && !root.instance.cancel_requested,
            "流程已暂停或取消",
        )?;
        let resources = root.step(self.0, &text(&c.payload, "execution_id")?)?;
        root.guard_request(c, Some(&resources.step))?;
        require(
            matches!(
                resources.execution.status,
                StepExecutionStatus::NeedsReconciliation | StepExecutionStatus::Failed
            ),
            "原执行不在恢复状态",
        )?;
        let tid = resources
            .execution
            .turn_id
            .as_deref()
            .or_else(|| c.payload["failed_turn_id"].as_str())
            .ok_or_else(|| err("blocked", "原执行没有可核对的未发送轮次"))?;
        let (error, proof, reads) = self
            .unapplied_conversation_start(tid)?
            .ok_or_else(|| err("blocked", "没有原启动未执行的确切证明"))?;
        let sid = resources
            .execution
            .session_id
            .as_deref()
            .ok_or_else(|| err("blocked", "原执行没有会话"))?;
        let latest = one(self.store.as_ref(), "session_latest_turn", sid)?;
        require(
            latest.value.as_ref().is_some_and(|t| t["id"] == tid),
            "原失败后已有新的轮次，不能采用旧的未发送证明",
        )?;
        let unsubmitted = if resources.execution.turn_id.is_none() {
            let key = unsent_input_operation(&resources.execution);
            let intent = one(self.store.as_ref(), "workflow_command_intent", &key)?;
            require(
                intent.value.as_ref().is_some_and(|r| {
                    r["data"]["method"] == "conversation.send"
                        && matches!(r["data"]["status"].as_str(), Some("prepared" | "failed"))
                        && r["data"]["result"].is_null()
                }),
                "补充输入已有未核对的派发，不能采用旧证明",
            )?;
            let client = one(
                self.store.as_ref(),
                "conversation_client",
                &json!([
                    sid,
                    format!(
                        "{}:{}",
                        resources.execution.id, resources.execution.sequence
                    )
                ])
                .to_string(),
            )?;
            require(
                client.value.is_none(),
                "该补充输入已创建实际轮次，不能沿用旧未发送证明",
            )?;
            Some((intent, client))
        } else {
            None
        };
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
        let previous = text(&c.payload, "previous_turn_id")?;
        let old = one(self.store.as_ref(), "workflow_turn_observation", &previous)?;
        let value = old
            .value
            .as_ref()
            .ok_or_else(|| err("not_found", "原完成轮次缺失"))?;
        let result = agent_output_envelope(value["assistant"].as_str().unwrap_or(""))?;
        require(
            value["turn"]["status"] == "completed"
                && value["turn"]["session_id"] == sid
                && value["task_source"]["data"]["source"]["execution_id"] == resources.execution.id
                && result.value["status"] == "needs_input"
                && value["runtime"].as_array().is_some_and(|r| !r.is_empty()),
            "现场没有同一执行的已停止等待输入来源",
        )?;
        let (mut checkpoint, checkpoint_reads) = self
            .workspace_turn_checkpoint(&session, &previous)?
            .ok_or_else(|| err("blocked", "原工作区无法建立检查点"))?;
        require(
            checkpoint.data["state"]["files"].is_array(),
            "原工作区状态无法核对",
        )?;
        require(
            checkpoint.data["authority"]["execution_id"] == resources.execution.id
                && checkpoint.data["authority"]["plan_revision_id"]
                    == resources.execution.plan_revision_id
                && checkpoint.data["authority"]["input_digest"] == resources.execution.input_digest
                && checkpoint.data["authority"]["contract_digest"]
                    == resources.execution.contract_digest,
            "历史现场不属于当前冻结任务",
        )?;
        require(
            checkpoint_within_scope(&checkpoint.data),
            "现有修改超出原执行范围，保留现场待核对",
        )?;
        let fresh_checkpoint =
            checkpoint_reads.require(&ResourceKey::new("governance", &checkpoint.id))? == 0;
        require(
            authority.is_none() || !fresh_checkpoint,
            "自主核对只能使用已有的真实工作区检查点",
        )?;
        if fresh_checkpoint {
            checkpoint.data["maintenance_origin"] = json!({"command_id":c.command_id,"reason":c.payload["reason"],"actor":context.actor(),"unapplied_start":proof});
            checkpoint.content_hash = content_digest(&checkpoint.refs, &checkpoint.data);
        }
        let workers = one(self.store.as_ref(), "session_live_workers", sid)?;
        require(
            workers
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty),
            "原 worker 尚未撤销",
        )?;
        let writers = one(
            self.store.as_ref(),
            "conversation_writers",
            &resources.instance.project_id,
        )?;
        require(
            writers
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|writers| {
                    writers.iter().all(|w| {
                        w["workspace_path"]
                            != checkpoint.data["view"]["context"]["source"]["worktree"]
                    })
                }),
            "工作区仍有其他写者",
        )?;
        let mut commit = WorkflowCommit::new(self.0, "workflow.workspace.reconcile", c, context)?;
        if let Some(auth) = authority {
            require(
                auth.request.r#type == "workflow_reconciliation"
                    && auth.request.definition_id == resources.execution.id
                    && auth.request.data["resolution"] == "inspect"
                    && auth.attempt.r#type == "workflow_reconciliation_attempt"
                    && auth.attempt.immutable
                    && auth.attempt.definition_id == auth.request.id
                    && resources.execution.runtime_context["reconciliation_request_id"]
                        == auth.request.id
                    && auth.request.data["original_step_revision"]
                        .as_u64()
                        .is_some_and(|r| r + 1 == resources.step.revision)
                    && matches!(context.actor(),WorkflowActor::Coordinator{source_id} if source_id==&auth.request.id),
                "原经理的核对授权已变化",
            )?;
            commit.coordinator_origin = Some(
                json!({"kind":"runtime_coordinator","authorization_id":auth.request.id,"observation_id":auth.observation.resource.id}),
            );
            commit.witness(auth.basis.versions().iter().cloned())?;
            commit.witness([
                version(auth.request_snapshot),
                ResourceVersion {
                    resource: ResourceKey::new("governance", &auth.attempt.id),
                    revision: auth.attempt.revision,
                },
                auth.observation.clone(),
            ])?;
        }
        commit.require_no_change(&root.record.id)?;
        commit.witness(resources.reads.versions().iter().cloned())?;
        commit.witness(reads.versions().iter().cloned())?;
        commit.witness(checkpoint_reads.versions().iter().cloned())?;
        commit.witness([
            version(&selected),
            version(&old),
            version(&workers),
            version(&writers),
            version(&latest),
        ])?;
        if let Some((intent, client)) = &unsubmitted {
            commit.witness([version(intent), version(client)])?;
            if intent
                .value
                .as_ref()
                .is_some_and(|r| r["data"]["status"] == "prepared")
            {
                let mut row = ConfigurationRecord::from_storage(intent.value.clone().unwrap())?;
                let original = one(self.store.as_ref(), "governance", &row.id)?;
                require(
                    original.revision == intent.revision && original.value == intent.value,
                    "原补充输入意图在核对期间已变化",
                )?;
                let mut data = row.data.clone();
                data["status"] = json!("failed");
                data["error"] = json!({"code":"unsubmitted_input_reconciled","message":"原补充输入未创建轮次，已核对并保留原请求，不重放","execution_failure":{"kind":"technical","effect":"not_applied"}});
                let observed=commit.new_record(record("workflow_intent_observation",row.id.clone(),root.record.scope.clone(),"核对原补充输入未派发".into(),1,None,json!({"intent_id":row.id,"intent_revision":row.revision,"original_command_id":row.data["command"]["command_id"],"issuer":"kernel_workspace_reconciliation","value":{"status":"failed","error":data["error"]},"client_guard":version(client)}),true),"workspace-unsubmitted-input-observation")?;
                data["observation_id"] = json!(observed);
                update_record(&mut row, data);
                commit.witness([version(&original)])?;
                // Keep the already encoded immutable command byte-for-byte,
                // exactly as normal workflow-intent observation does.
                commit.change(ResourceChange {
                    resource: original.resource,
                    value: row.to_storage(),
                })?;
            }
        }
        let turn = one(self.store.as_ref(), "turn", tid)?;
        let mut next_turn = turn.value.clone().unwrap();
        next_turn["status"] = json!("failed");
        next_turn["finished"] = json!(now());
        next_turn["revision"] = json!(turn.revision + 1);
        commit.change(ResourceChange {
            resource: turn.resource,
            value: next_turn,
        })?;
        let mut next_session = selected.value.clone().unwrap();
        next_session["lifecycle"] = json!("idle");
        next_session["revision"] = json!(selected.revision + 1);
        commit.change(ResourceChange {
            resource: selected.resource,
            value: next_session,
        })?;
        if fresh_checkpoint {
            commit.change(ResourceChange {
                resource: ResourceKey::new("governance", &checkpoint.id),
                value: self.store.encode_runtime_record(&checkpoint)?,
            })?;
        }
        let mut next = resources.execution.clone();
        next.status = StepExecutionStatus::WaitingInput;
        next.failure = None;
        next.finished = None;
        let original_failure = one(self.store.as_ref(), "governance", &proof)?;
        let waiting =
            ConfigurationRecord::from_storage(original_failure.value.clone().unwrap())?.created_at;
        commit.witness([version(&original_failure)])?;
        self.start_native_workflow_wait(
            &mut commit,
            &resources,
            waiting,
            "startup_not_applied_recovery",
        )?;
        next.budget_wait_started = Some(waiting);
        self.update_native_workflow_budget_with_wait(
            &mut commit,
            &root,
            &resources,
            &mut next,
            Some(waiting),
        )?;
        require(
            next.status == StepExecutionStatus::WaitingInput,
            "扣除已证明未执行的等待后，原执行额度仍不足",
        )?;
        let stop = one(self.store.as_ref(), "workflow_stop_source", &next.id)?;
        commit.witness([version(&stop)])?;
        if let Some(raw) = &stop.value {
            let old_stop = ConfigurationRecord::from_storage(raw.clone())?;
            require(
                resources
                    .execution
                    .failure
                    .as_ref()
                    .is_some_and(|f| f.code == "execution_timeout")
                    && old_stop.data["actor"].is_null()
                    && old_stop.data["origin"]["kind"] == "runtime_coordinator"
                    && old_stop.data["origin"]["execution_id"] == next.id
                    && resources.execution.turn_id.is_none(),
                "原停止包含其他决定或副作用，不能撤回",
            )?;
            commit.new_record(record("workflow_stop_reconciliation",old_stop.id.clone(),root.record.scope.clone(),"核对未派发等待造成的超时停止".into(),1,None,json!({"issuer":"kernel_workspace_reconciliation","execution_id":next.id,"unapplied_start":proof,"wait_started":waiting,"checkpoint_id":checkpoint.id,"reason":c.payload["reason"]}),true),"workspace-timeout-stop-reconciliation")?;
        }
        next.reason = "未发送输入的启动失败已核对；原修改已保留，可由经理继续补充输入".into();
        next.runtime_context
            .as_object_mut()
            .map(|o| o.remove("reconciliation_request_id"));
        commit.step(&resources, &mut next)?;
        if let Some(auth) = authority {
            let mut data = auth.request.data.clone();
            data["status"] = json!("completed");
            data["observation_id"] = json!(auth.observation.resource.id);
            commit.replace_record(auth.request_snapshot, auth.request.clone(), data)?;
        }
        commit.new_record(record("workspace_continuation_recovery",next.id.clone(),root.record.scope.clone(),"恢复同一执行的原工作区".into(),1,None,json!({"turn_id":tid,"previous_turn_id":previous,"checkpoint_id":checkpoint.id,"unapplied_start":proof,"original_error":error,"actor":context.actor(),"reason":c.payload["reason"]}),true),"workspace-recovery")?;
        commit.finish(fingerprint,json!({"execution_id":next.id,"status":"waiting_input","checkpoint_id":checkpoint.id,"changes_preserved":true}))
    }
}

#[cfg(test)]
mod amendment_tests {
    use super::*;

    fn successor() -> StepExecution {
        serde_json::from_value(json!({
            "step":"implement","node_id":"implement-1","id":"new","workflow_instance_id":"w",
            "workflow_revision_id":"v","plan_revision_id":"plan-2","contract_digest":"c2",
            "path":"implement","round":1,"sequence":1,"status":"queued",
            "input_digest":"input","inputs":{},"outputs":{},"retry_of":"old","reason":""
        }))
        .unwrap()
    }

    #[test]
    fn a_kept_checkpoint_continues_only_under_its_named_amendment() {
        let execution = successor();
        assert_eq!(
            frozen_checkpoint_contract(&execution, &Value::Null).unwrap(),
            ("plan-2".into(), "c2".into())
        );
        let amendment = json!({"kind":"timeout_extension","change_id":"x",
            "from_plan_revision_id":"plan-1","to_plan_revision_id":"plan-2",
            "from_contract_digest":"c1","to_contract_digest":"c2"});
        assert_eq!(
            frozen_checkpoint_contract(&execution, &amendment).unwrap(),
            ("plan-1".into(), "c1".into())
        );
        let mut switched = amendment.clone();
        switched["kind"] = json!("runtime_switch");
        assert_eq!(
            frozen_checkpoint_contract(&execution, &switched).unwrap(),
            ("plan-1".into(), "c1".into())
        );
        let mut other = amendment.clone();
        other["to_contract_digest"] = json!("c3");
        assert!(frozen_checkpoint_contract(&execution, &other).is_err());
        let mut kind = amendment.clone();
        kind["kind"] = json!("structural");
        assert!(frozen_checkpoint_contract(&execution, &kind).is_err());
        let mut missing = amendment;
        missing["from_contract_digest"] = json!("");
        assert!(frozen_checkpoint_contract(&execution, &missing).is_err());
    }

    #[test]
    fn an_input_sent_again_after_a_provider_wait_has_its_own_operation() {
        let first: StepExecution = serde_json::from_value(json!({
            "step":"implement","node_id":"n","id":"execution","workflow_instance_id":"w",
            "workflow_revision_id":"v","plan_revision_id":"plan","contract_digest":"c",
            "path":"implement","round":1,"sequence":2,"status":"failed",
            "input_digest":"i","inputs":{},"outputs":{},"reason":""
        }))
        .unwrap();
        let legacy = configuration_hash(&("execution", 2u64, "conversation.send"));
        assert_eq!(unsent_input_operation(&first), format!("workflow:{legacy}"));
        let mut resent = first.clone();
        resent.provider_wait = Some(
            serde_json::from_value(json!({
                "limit":{"kind":"quota","scope":{"provider":"p","account":"a","model":"m"},
                    "effect":"none"},
                "state":"waiting","since":1,"wake_at":2,"attempts":1,"resumes":1
            }))
            .unwrap(),
        );
        assert_ne!(
            unsent_input_operation(&resent),
            unsent_input_operation(&first)
        );
    }
}
