//! Discussion submission freezes a bounded committed context and two exact
//! local files before one Session/Turn admission. Formal task inputs use their
//! separate original workflow/controller authority.
use crate::{concurrency::*, conversation_admission::NativeConversationInput, *};

fn version(row: &ResourceSnapshot) -> ResourceVersion {
    ResourceVersion {
        resource: row.resource.clone(),
        revision: row.revision,
    }
}

impl Engine {
    // Domain frames act on behalf of a project. Only an identified human can
    // supply the business statements that an analyst quotes for confirmation.
    pub(crate) fn require_analyst_author(
        &self,
        agent: &str,
        context: &InvocationContext,
        client: &str,
    ) -> Result<()> {
        if (!matches!(context.actor(), WorkflowActor::Human)
            || context
                .operator_identity()
                .is_none_or(|op| op.subject_id.trim().is_empty())
            || client.starts_with(crate::agent_messages::CLIENT_PREFIX))
            && discussion_rules::analyst(&self.store.configuration_snapshot()?.state, agent)
        {
            return Err(err(
                "permission_denied",
                "分析师业务材料需要已认证的人工输入",
            ));
        }
        Ok(())
    }

    pub(crate) fn native_conversation_submission(
        &self,
        method: &str,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Option<Value>> {
        if method != "conversation.send" {
            return Ok(None);
        }
        let sid = c
            .target
            .as_deref()
            .ok_or_else(|| err("invalid_params", "缺少会话目标"))?;
        let channel = self.member_channel_input(sid, context, &c.payload)?;
        if let Some(result) = self.replay_sealed_command(&c.command_id, fingerprint)? {
            return Ok(Some(result));
        }
        let member = self.require_peer_authority(sid, Some(context))?;
        let client = text(&c.payload, "client_message_id")?;
        require(
            !client.starts_with(crate::agent_messages::CLIENT_PREFIX),
            "保留的 Agent 通信标识",
        )?;
        let input = text(&c.payload, "input")?;
        let improvement = c.payload["workflow_improvement"] == true;
        require(
            c.payload.get("improvement_handoff").is_none()
                || (improvement
                    && matches!(
                        c.payload["improvement_handoff"].as_str(),
                        Some("workflow" | "platform")
                    )),
            "转交需要显式选择流程或平台反馈",
        )?;
        let keys = [
            ResourceKey::new("session", sid),
            ResourceKey::new("session_input_state", sid),
            ResourceKey::new("conversation_client", json!([sid, client]).to_string()),
        ];
        let rows = self.store.read_resources(&keys)?;
        require(
            rows.len() == 3 && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
            "输入原会话事实读取不完整",
        )?;
        let session: Session = serde_json::from_value(
            self.store.restore_runtime_value(
                rows[0]
                    .value
                    .as_ref()
                    .ok_or_else(|| err("not_found", "会话不存在"))?,
            )?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        self.require_analyst_author(&session.agent, context, &client)?;
        let state = rows[1]
            .value
            .as_ref()
            .ok_or_else(|| err("storage", "输入准入谓词缺失"))?;
        if state["configured"] == true || state["controller"] == true {
            require(
                c.payload.get("materials").is_none(),
                "正式任务请从等待输入的原步骤补件",
            )?;
            require(!improvement, "请从 Agent 经验打开改进 Agent 的普通会话")?;
            return self
                .native_formal_conversation_submission(c, fingerprint, context, session, &rows)
                .map(Some);
        }
        require(
            session
                .runtime_binding
                .as_ref()
                .is_some_and(|b| b.work_type == WorkType::Discussion),
            "会话缺少实际正式来源或讨论绑定",
        )?;
        require(
            matches!(context.actor(), WorkflowActor::Human),
            "自由讨论输入需要实际 Human 来源",
        )?;
        let project = session
            .project_id
            .as_deref()
            .ok_or_else(|| err("invalid_scope", "会话缺少项目"))?;
        context.require_scope(if session.scope == Some(SessionScope::Global) {
            None
        } else {
            Some(project)
        })?;
        require(
            self.store.project_id().is_none_or(|id| id == project),
            "输入不能跨项目",
        )?;
        require(
            ![
                "task",
                "frozen_task",
                "task_instructions",
                "task_source",
                "scenario",
            ]
            .iter()
            .any(|key| c.payload.get(key).is_some()),
            "自由讨论不能提交或替换正式任务来源",
        )?;
        let references = c
            .payload
            .get("experience_refs")
            .cloned()
            .unwrap_or(json!([]));
        let refs = references
            .as_array()
            .ok_or_else(|| err("invalid_params", "experience_refs 必须为列表"))?;
        require(
            input.len() <= 65536 && client.len() <= 160 && refs.len() <= 20,
            "讨论输入、消息 ID 或经验引用超出限制",
        )?;
        for reference in refs {
            let source = text(reference, "source_project_id")?;
            require(
                (session.scope == Some(SessionScope::Global) || source == project)
                    && reference.get("rsi_reference").is_none(),
                "讨论只能直接引用本项目来源",
            )?;
            text(reference, "snapshot_id")?;
        }
        let provenance = context.prepare_record(method, c);
        if let Some(previous) = &rows[2].value {
            let previous = self.store.restore_runtime_value(previous)?;
            require(
                previous["input"] == input && previous["experience_refs"] == references,
                "客户端消息 ID 被不同输入或经验引用复用",
            )?;
            let tid = text(&previous, "id")?;
            let (original_files, _) = self.discussion_files(&tid, sid)?;
            require(
                json!(original_files) == c.payload.get("materials").cloned().unwrap_or(json!([])),
                "客户端消息 ID 被不同文件复用",
            )?;
            let receipt = self.feedback_receipt(project, &tid)?;
            require(
                receipt.is_some() == improvement
                    && json!(receipt.as_ref().and_then(|r| r.handoff))
                        == c.payload["improvement_handoff"],
                "客户端消息 ID 被不同反馈类型复用",
            )?;
            let mut response = json!({"id":tid,"operation_id":tid,"replayed":true});
            if let Some(fields) = receipt {
                fields.add_to(&mut response);
            }
            return self
                .store
                .commit_changes(&PreparedChangeSet {
                    command_id: c.command_id.clone(),
                    fingerprint: fingerprint.into(),
                    read_set: ReadSet::new(vec![
                        version(&rows[2]),
                        ResourceVersion {
                            resource: provenance.resource.clone(),
                            revision: 0,
                        },
                    ])?,
                    changes: vec![provenance],
                    result: response,
                    time: now() as i64,
                })
                .map(|r| Some(r.result));
        }
        if c.expected_revision != Some(rows[0].revision) {
            return Err(err(
                "revision_conflict",
                "会话原版本已改变，请保留输入并刷新",
            ));
        }
        require(
            !matches!(
                session.lifecycle,
                Some(
                    SessionLifecycle::RequiresSuccessor
                        | SessionLifecycle::Closed
                        | SessionLifecycle::NeedsReconciliation
                )
            ),
            "原会话已关闭或需要带快照的后继会话",
        )?;
        if state["permission_switch_pending"] == true {
            return Err(err(
                "permission_switch_pending",
                "原会话正在切换，请恢复已有请求",
            ));
        }
        require(state["active"] == false, "会话正忙或上轮等待核对")?;
        let worker_key = ResourceKey::new("session_live_workers", sid);
        let worker = self
            .store
            .read_resources(std::slice::from_ref(&worker_key))?
            .into_iter()
            .next()
            .ok_or_else(|| err("storage", "原 worker 谓词缺失"))?;
        require(
            worker
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty),
            "原会话仍有未撤销的 worker，需要先核对",
        )?;
        let (code_view, code_guards) = self.native_discussion_code_view(&session)?;
        let read_set = ReadSet::new(rows.iter().map(version).collect())?
            .merge([version(&worker)])?
            .merge(member)?
            .merge(channel)?
            .merge(code_guards.versions().iter().cloned())?;
        self.admit_native_conversation_input(
            c,
            fingerprint,
            NativeConversationInput {
                session,
                original: rows[0].clone(),
                read_set,
                changes: vec![],
                provenance,
                input,
                client,
                references,
                task_source: None,
                code_view,
                workspace: None,
                origin: Origin::Human,
                capture: None,
                extra_files: vec![],
            },
        )
        .map(Some)
    }

    pub(crate) fn native_discussion_code_view(
        &self,
        session: &Session,
    ) -> Result<(Option<Value>, ReadSet)> {
        if session.scope == Some(SessionScope::Global) {
            return Ok((None, ReadSet::default()));
        }
        for ext in crate::registered_engine_extensions() {
            if let Some((view, guards)) = ext.prepare_discussion_workspace_view(self, session)? {
                return Ok((Some(view), guards));
            }
        }
        Ok((None, ReadSet::default()))
    }
}
