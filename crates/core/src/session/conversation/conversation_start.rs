//! Once-admitted worker opening and input dispatch with original-version callbacks.
use crate::{
    concurrency::*,
    governance::{record, update_record},
    tool_calls::WorkflowToolAuthority,
    *,
};
use ports::{FrozenResourceLease, SessionStart, TurnDispatch};

#[derive(Clone, Serialize, Deserialize)]
pub struct ConversationAuthority {
    pub workflow: Option<WorkflowToolAuthority>,
    pub controller: Option<(Id, Id, u64)>,
}
pub struct ConversationStartSource {
    pub improvement: Option<(Id, Id)>,
    pub session: Session,
    pub turn: ConversationTurn,
    pub agent: Definition,
    pub skills: Vec<Definition>,
    pub specifications: Vec<ConfigurationRecord>,
    pub configured_task: Option<ConfiguredAgentTask>,
    pub snapshot: Option<Snapshot>,
    pub documents: Vec<Document>,
    pub context_references: Vec<Value>,
    pub authority: ConversationAuthority,
    pub task_record_id: Option<Id>,
    pub context_record_id: Option<Id>,
    pub read_set: ReadSet,
}
struct ConversationInput {
    allow_experience: bool,
    request: TurnDispatch,
    execution: RuntimeExecution,
    execution_revision: u64,
    fingerprint: String,
    open_intent: ResourceVersion,
}
struct ConversationStart {
    allow_experience: bool,
    request: SessionStart,
    turn: ConversationTurn,
    authority: ConversationAuthority,
    open_intent: ResourceVersion,
    execution_revision: u64,
    fingerprint: String,
    context_references: Vec<Value>,
}
fn scope(session: &Session) -> Result<Scope> {
    if session.scope == Some(SessionScope::Global) {
        Ok(Scope::global())
    } else {
        Ok(Scope::project(
            session
                .project_id
                .as_ref()
                .ok_or_else(|| err("invalid_scope", "启动缺少项目"))?,
        ))
    }
}
fn version(row: &ResourceSnapshot) -> ResourceVersion {
    ResourceVersion {
        resource: row.resource.clone(),
        revision: row.revision,
    }
}
fn stable_id(value: impl Serialize) -> Result<Id> {
    uuid::Uuid::parse_str(&configuration_hash(&value)[..32])
        .map(|id| id.to_string())
        .map_err(|e| err("storage", e.to_string()))
}

fn original_read_set(versions: Vec<ResourceVersion>) -> Result<ReadSet> {
    let mut merged = std::collections::BTreeMap::new();
    for version in versions {
        if let Some(original) = merged.insert(version.resource, version.revision)
            && original != version.revision
        {
            return Err(err("revision_conflict", "派发源事实在准备期间变化"));
        }
    }
    ReadSet::new(
        merged
            .into_iter()
            .map(|(resource, revision)| ResourceVersion { resource, revision })
            .collect(),
    )
}

impl ConversationAuthority {
    pub(crate) fn live(
        &self,
        engine: &Engine,
        session: &Session,
    ) -> Result<Option<Vec<ResourceVersion>>> {
        let store = engine.store.as_ref();
        let mut guards = Vec::new();
        if let Some(authority) = &self.workflow {
            let facts = store.workflow_tool_facts(
                authority,
                session
                    .project_id
                    .as_deref()
                    .ok_or_else(|| err("invalid_scope", "工作流启动缺少项目"))?,
            )?;
            if facts.suspended {
                return Ok(None);
            }
            if !facts.allowed {
                return Err(err("revision_conflict", "原任务步骤或祖先资格已变化"));
            }
            if let Some(root) = authority.instances.last() {
                match engine.workflow_peer_guard(root, None) {
                    Ok(peer) => guards.extend(peer),
                    Err(e)
                        if matches!(
                            e.code.as_str(),
                            "storage" | "storage_busy" | "revision_conflict"
                        ) =>
                    {
                        return Err(e);
                    }
                    Err(_) => return Ok(None),
                }
            }
            guards.extend(facts.versions);
        }
        if let Some((binding, controller, epoch)) = &self.controller {
            let keys = [
                ResourceKey::new("governance", binding),
                ResourceKey::new("controller_authority", controller),
            ];
            let rows = store.read_resources(&keys)?;
            require(
                rows.len() == 2 && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
                "控制器原资格读取不完整",
            )?;
            let binding = rows[0]
                .value
                .as_ref()
                .ok_or_else(|| err("not_found", "原控制器绑定缺失"))?;
            let controller = rows[1]
                .value
                .as_ref()
                .ok_or_else(|| err("not_found", "原控制器缺失"))?;
            if binding["type"] != "controller_session"
                || binding["definition_id"] != session.id
                || binding["data"]["epoch"] != *epoch
                || controller["type"] != "workflow_controller"
                || controller["data"]["session_id"] != session.id
                || controller["data"]["epoch"] != *epoch
                || controller["data"]["status"] != "active"
            {
                return Err(err("revision_conflict", "原控制器会话或代次已撤销"));
            }
            guards.extend(rows.iter().map(version));
        }
        Ok(Some(guards))
    }
}

/// What an Agent learned is a suggestion, so a turn goes on without it. The reason is still told.
fn optional<T: Default>(what: &str, found: Result<T>) -> T {
    found.unwrap_or_else(|error| {
        eprintln!(
            "{what} left out of a turn: {} {}",
            error.code, error.message
        );
        T::default()
    })
}

impl Engine {
    pub(crate) fn resume_conversation_dispatch(
        &self,
        source: &ConversationStartSource,
    ) -> Result<bool> {
        let session = &source.session;
        let turn = &source.turn;
        let key = ResourceKey::new("conversation_open_seed", &turn.id);
        let rows = self.store.read_resources(std::slice::from_ref(&key))?;
        require(
            rows.len() == 1 && rows[0].resource == key,
            "原会话启动种子读取不完整",
        )?;
        let Some(value) = rows[0].value.as_ref() else {
            return Ok(false);
        };
        let seed = ConfigurationRecord::from_storage(value.clone())?;
        if seed.data["status"] == "prepared" {
            require(
                seed.data["basis"]["session_revision"] == session.revision
                    && seed.data["basis"]["turn_revision"] == turn.revision,
                "启动轮询不能替换原版本",
            )?;
            let request: SessionStart =
                serde_json::from_value(self.store.restore_runtime_value(&seed.data["request"])?)
                    .map_err(|e| err("storage", e.to_string()))?;
            require(
                configuration_hash(&request) == seed.data["request_digest"],
                "启动轮询不能替换原请求",
            )?;
            let mut start = ConversationStart {
                // The Docker worker can open asynchronously. The original launch
                // controls eligibility, the delivery still re-reads both grants.
                allow_experience: seed.data["allow_experience"] == true
                    && self.uses_experience(source.improvement.as_ref())?,
                request,
                turn: turn.clone(),
                authority: serde_json::from_value(seed.data["authority"].clone())
                    .map_err(|e| err("storage", e.to_string()))?,
                open_intent: ResourceVersion {
                    resource: ResourceKey::new("governance", &seed.id),
                    revision: rows[0].revision,
                },
                execution_revision: 1,
                fingerprint: text(&seed.data, "fingerprint")?,
                context_references: source.context_references.clone(),
            };
            let opened = self
                .harness
                .poll_session_start(&start.request.session, &start.request.execution);
            if matches!(opened, Ok(None)) {
                return Ok(true);
            }
            let result = opened.and_then(|value| {
                value.ok_or_else(|| err("needs_reconciliation", "原生启动未返回回执"))
            });
            let observed = self.journal_conversation_start(&start, "open", &json!(result))?;
            match result {
                Ok(receipt) => {
                    self.admit_conversation_open(&mut start, &receipt, &observed)?;
                    if let Some(authority) = start.authority.live(self, &start.request.session)? {
                        self.dispatch_conversation_input(&mut start, authority)?;
                    }
                }
                Err(error) => {
                    self.journal_conversation_failure(session, &turn.id, &error)?;
                    if error
                        .execution_failure
                        .is_some_and(|f| f.effect == ExecutionFailureEffect::NotApplied)
                    {
                        self.finish_conversation(
                            session,
                            &turn.id,
                            turn.revision,
                            TurnStatus::Failed,
                            &error.code,
                            true,
                        )?;
                    } else {
                        self.unknown_conversation(
                            session,
                            &turn.id,
                            turn.revision,
                            &error.to_string(),
                        )?;
                    }
                }
            }
            return Ok(true);
        }
        if seed.data["status"] != "completed" {
            return Ok(false);
        }
        require(
            seed.data["session_id"] == session.id && seed.data["turn_id"] == turn.id,
            "派发恢复跨原会话",
        )?;
        if seed.data["after_open"]["session_revision"] != session.revision
            || seed.data["after_open"]["turn_revision"] != turn.revision
        {
            return Err(err("revision_conflict", "恢复不能更换打开会话后的原版本"));
        }
        let authority: ConversationAuthority =
            serde_json::from_value(seed.data["authority"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        let Some(guards) = authority.live(self, session)? else {
            return Ok(true);
        };
        require(
            seed.data["task_record_id"] == json!(source.task_record_id)
                && seed.data["context_record_id"] == json!(source.context_record_id),
            "派发恢复不能替换原任务或上下文",
        )?;
        let specifications = source
            .snapshot
            .as_ref()
            .map(|s| serde_json::from_str::<Value>(&s.content))
            .transpose()
            .map_err(|e| err("invalid_configuration", e.to_string()))?
            .and_then(|v| v.get("specifications").cloned())
            .unwrap_or(json!([]));
        let execution_key = ResourceKey::new("execution", text(&seed.data, "execution_id")?);
        let workers = self
            .store
            .read_resources(std::slice::from_ref(&execution_key))?;
        require(
            workers.len() == 1 && workers[0].resource == execution_key,
            "原启动 worker 读取不完整",
        )?;
        let execution: RuntimeExecution = serde_json::from_value(
            self.store.restore_runtime_value(
                workers[0]
                    .value
                    .as_ref()
                    .ok_or_else(|| err("not_found", "原 worker 缺失"))?,
            )?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        require(
            execution.session_id == session.id
                && execution.operation_id == seed.data["worker_operation_id"],
            "恢复不能替换原 worker",
        )?;
        let allow_experience = seed.data["allow_experience"] == true
            && self.uses_experience(source.improvement.as_ref())?
            && crate::platform_facts::one(
                self.store.as_ref(),
                "governance",
                &format!("conversation-dispatch:{}", text(&seed.data, "fingerprint")?),
            )?
            .value
            .is_none();
        let mut native = session.clone();
        if let Some(thread) = seed.data.get("turn_thread") {
            native.external_session = Some(text(&seed.data, "turn_thread")?);
            require(
                thread != &json!(session.external_session),
                "重建上下文不能复用原线程",
            )?;
        }
        let mut input = ConversationInput {
            allow_experience,
            request: TurnDispatch {
                capability_overview: None,
                material_inspection: None,
                session: native,
                turn: turn.clone(),
                configured_task: source.configured_task.clone(),
                specifications: serde_json::from_value(specifications)
                    .map_err(|e| err("invalid_configuration", e.to_string()))?,
                context_references: source.context_references.clone(),
            },
            execution,
            execution_revision: seed.data["after_open"]["execution_revision"]
                .as_u64()
                .ok_or_else(|| err("storage", "原 worker 版本缺失"))?,
            fingerprint: text(&seed.data, "fingerprint")?,
            open_intent: ResourceVersion {
                resource: ResourceKey::new("governance", &seed.id),
                revision: seed.revision,
            },
        };
        if let Err(error) = self.dispatch_native_input(&mut input, guards) {
            if error.is(ErrorCode::StorageBusy)
                && self.positive_input_dispatch_receipt(
                    session,
                    &turn.id,
                    &input.execution.operation_id,
                    &input.fingerprint,
                    &input.open_intent.resource.id,
                )?
            {
                // Resume this same durable dispatch on the next tick. Its
                // original grant cannot authorize a second provider input.
                return Ok(true);
            }
            self.journal_conversation_failure(session, &turn.id, &error)?;
            if matches!(error.code.as_str(), "revision_conflict" | "invalid_scope") {
                return Err(error);
            }
            self.unknown_conversation(session, &turn.id, turn.revision, &error.to_string())?;
        }
        Ok(true)
    }
    pub(crate) fn start_conversation(
        &self,
        source: ConversationStartSource,
        limit: usize,
        queue: &Value,
    ) -> Result<bool> {
        let Some(mut start) = self.prepare_conversation_start(&source, limit, queue)? else {
            return Ok(false);
        };
        let work = (|| -> Result<()> {
            let opened = self.harness.begin_session(&start.request);
            if matches!(opened, Ok(None)) {
                return Ok(());
            }
            let opened = opened.and_then(|value| {
                value.ok_or_else(|| err("needs_reconciliation", "原生启动未返回回执"))
            });
            let observation = self.journal_conversation_start(&start, "open", &json!(opened))?;
            let receipt = opened?;
            self.admit_conversation_open(&mut start, &receipt, &observation)?;
            let Some(authority) = start.authority.live(self, &start.request.session)? else {
                // The opened worker remains owned, without consuming input.
                // A separate dispatch intent will only be prepared on resume.
                return Err(err(
                    "conversation_dispatch_suspended",
                    "原任务暂停，输入尚未派发",
                ));
            };
            self.dispatch_conversation_input(&mut start, authority)
        })();
        if let Err(error) = work {
            if error.is(ErrorCode::StorageBusy)
                && self.positive_input_dispatch_receipt(
                    &start.request.session,
                    &start.turn.id,
                    &start.request.execution.operation_id,
                    &start.fingerprint,
                    &start.open_intent.resource.id,
                )?
            {
                return Ok(true);
            }
            self.journal_conversation_failure(&start.request.session, &start.turn.id, &error)?;
            if matches!(error.code.as_str(), "revision_conflict" | "invalid_scope") {
                return Err(error);
            }
            if error.code == "conversation_dispatch_suspended" {
                return Ok(true);
            }
            if error
                .execution_failure
                .is_some_and(|f| f.effect == ExecutionFailureEffect::NotApplied)
            {
                self.finish_conversation(
                    &start.request.session,
                    &start.turn.id,
                    start.turn.revision,
                    TurnStatus::Failed,
                    &error.code,
                    true,
                )?;
            } else {
                self.unknown_conversation(
                    &start.request.session,
                    &start.turn.id,
                    start.turn.revision,
                    &error.to_string(),
                )?;
            }
        }
        Ok(true)
    }

    fn prepare_conversation_start(
        &self,
        source: &ConversationStartSource,
        limit: usize,
        queue: &Value,
    ) -> Result<Option<ConversationStart>> {
        let session = &source.session;
        let turn = &source.turn;
        let binding = session
            .runtime_binding
            .as_ref()
            .ok_or_else(|| err("blocked", "会话缺少冻结运行锁"))?;
        let image = match &binding.installation.artifact {
            RuntimeArtifact::DockerImage { image_id } => image_id.clone(),
            _ => return Err(err("unsupported", "讨论需要固定镜像")),
        };
        let configured_task = source.configured_task.clone();
        let authority = source.authority.clone();
        let Some(mut guards) = authority.live(self, session)? else {
            return Ok(None);
        };
        match self.peer_delivery_guard(&turn.into()) {
            Ok(guard) => guards.extend(guard),
            Err(e) if e.code == "session_busy" => return Ok(None),
            Err(e) if e.code == "agent_delivery_stopped" => {
                self.finish_conversation(
                    session,
                    &turn.id,
                    turn.revision,
                    TurnStatus::Cancelled,
                    &e.message,
                    true,
                )?;
                return Ok(None);
            }
            Err(e) => return Err(e),
        }
        let digest = configuration_hash(&(
            "conversation-start/v1",
            self.store.namespace(),
            self.store.root(),
            &session.id,
            session.revision,
            &turn.id,
            turn.revision,
        ));
        let command = format!("conversation-open-prepare:{digest}");
        // Recovery never reopens an admitted operation, even when no observation
        // was committed. Startup reconciliation owns that unknown effect.
        if self.store.replay_commit(&command, &digest)?.is_some() {
            return Ok(None);
        }
        let execution = RuntimeExecution {
            id: stable_id((&digest, "execution"))?,
            operation_id: stable_id((&digest, "operation"))?,
            session_id: session.id.clone(),
            permissions: binding.permissions.clone(),
            kind: RuntimeExecutionKind::Harness,
            container_id: None,
            image_digest: image,
            status: Status::Prepared,
            writer_revoked: false,
            started: Some(now()),
            finished: None,
            protocol_artifact: None,
        };
        let snapshot = source.snapshot.clone();
        let documents = source.documents.clone();
        let agent = source.agent.clone();
        let skills = source.skills.clone();
        let specifications = source.specifications.clone();
        self.check_method_imports(&skills.iter().map(|s| s.id.clone()).collect::<Vec<_>>())?;
        let fresh_history = session.external_session.is_some()
            && crate::platform_facts::one(
                self.store.as_ref(),
                "governance",
                &format!("rsi-history:{}", session.id),
            )?
            .value
            .is_some();
        let mut request = SessionStart {
            fresh_history,
            session: session.clone(),
            agent,
            skills,
            specifications,
            configured_task,
            code_view: None,
            workspace: None,
            execution,
            project_root: self.store.root(),
            snapshot,
            documents,
            reconciliation_turn: None,
        };
        let pid = session
            .project_id
            .as_ref()
            .ok_or_else(|| err("invalid_scope", "会话缺少项目命名空间"))?;
        let workspace = crate::platform_facts::one(
            self.store.as_ref(),
            "governance",
            &format!("conversation-workspace:{}", turn.id),
        )?;
        guards.push(version(&workspace));
        if let Some(raw) = &workspace.value {
            let (owner, owner_guard) = self.session_work_owner(session)?;
            let handle: FrozenResourceHandle =
                serde_json::from_value(raw["data"]["handle"].clone())
                    .map_err(|error| err("storage", error.to_string()))?;
            require(
                request.configured_task.is_some()
                    && turn.code_view.is_none()
                    && raw["type"] == "conversation_workspace"
                    && raw["data"]["session_id"] == session.id
                    && handle.project_id == *pid
                    && handle.owner_id == owner,
                "工作区资源不属于当前启动机会话和对象",
            )?;
            let FrozenResourceSource::Artifact { id } = &handle.source else {
                return Err(err("storage", "原存储工作区资源类型无效"));
            };
            let row = crate::platform_facts::one(self.store.as_ref(), "artifact", id)?;
            let artifact: Artifact = serde_json::from_value(
                row.value
                    .clone()
                    .ok_or_else(|| err("not_found", "原工作区资源不存在"))?,
            )
            .map_err(|error| err("storage", error.to_string()))?;
            require(
                artifact.id == *id && artifact.sha256 == handle.version,
                "工作区资源版本变化",
            )?;
            guards.extend([owner_guard, version(&row)]);
            request.workspace = Some(FrozenResourceLease {
                handle,
                operation_id: request.execution.operation_id.clone(),
                session_id: session.id.clone(),
                artifact: Some(artifact),
                exclusive_write: false,
            });
        } else if let Some(view) = &turn.code_view {
            let exclusive_write =
                binding.tool_policy != ToolPolicy::ReadOnly && request.configured_task.is_some();
            let mut lease = None;
            for ext in crate::registered_engine_extensions() {
                if let Some(built) = ext.build_workspace_lease(
                    self,
                    view,
                    &request.execution.operation_id,
                    &session.id,
                    exclusive_write,
                )? {
                    lease = Some(built);
                    break;
                }
            }
            request.workspace = Some(
                lease
                    .ok_or_else(|| err("extension_unavailable", "本 Host 未注册工作区租约扩展"))?,
            );
        }
        let intent_key = ResourceKey::new("governance", format!("conversation-open:{digest}"));
        let execution_key = ResourceKey::new("execution", &request.execution.id);
        let mut keys = vec![
            ResourceKey::new("session", &session.id),
            ResourceKey::new("turn", &turn.id),
            ResourceKey::new("session_live_workers", &session.id),
            ResourceKey::new("conversation_capacity", pid),
            ResourceKey::new("conversation_writers", pid),
            intent_key.clone(),
            execution_key.clone(),
        ];
        if session.scope != Some(SessionScope::Global) {
            keys.push(ResourceKey::new("project", pid));
        }
        keys.push(ResourceKey::new("source", &request.agent.id));
        keys.extend(
            request
                .skills
                .iter()
                .map(|d| ResourceKey::new("source", &d.id)),
        );
        keys.extend(
            request
                .specifications
                .iter()
                .map(|d| ResourceKey::new("source", &d.id)),
        );
        keys.extend(
            request
                .documents
                .iter()
                .map(|d| ResourceKey::new("immutable_document", &d.id)),
        );
        if let Some(snapshot) = &request.snapshot {
            keys.push(ResourceKey::new("immutable_snapshot", &snapshot.id));
        }
        keys.sort();
        keys.dedup();
        let rows = self.store.read_resources(&keys)?;
        require(
            rows.len() == keys.len() && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
            "启动接纳事实不完整",
        )?;
        let facts = rows
            .iter()
            .map(|r| (&r.resource, r))
            .collect::<std::collections::BTreeMap<_, _>>();
        let session_row = facts[&ResourceKey::new("session", &session.id)];
        let turn_row = facts[&ResourceKey::new("turn", &turn.id)];
        if session_row.revision != session.revision || turn_row.revision != turn.revision {
            return Err(err("revision_conflict", "启动的原会话或轮次已变化"));
        }
        let mut raw_session = session_row
            .value
            .clone()
            .ok_or_else(|| err("not_found", "原会话缺失"))?;
        let mut raw_turn = turn_row
            .value
            .clone()
            .ok_or_else(|| err("not_found", "原轮次缺失"))?;
        require(
            raw_turn["session_id"] == session.id
                && raw_turn["project_id"] == *pid
                && raw_turn["input_digest"] == turn.input_digest
                && raw_turn["status"] == "queued"
                && raw_turn["cancel_requested"] != true,
            "原输入身份或排队资格不符",
        )?;
        require(
            self.store
                .restore_runtime_value(&raw_session["runtime_binding"])?
                == json!(binding),
            "启动改变了原冻结运行锁",
        )?;
        let workers = facts[&ResourceKey::new("session_live_workers", &session.id)]
            .value
            .as_ref()
            .and_then(Value::as_array)
            .ok_or_else(|| err("storage", "原 worker 谓词缺失"))?;
        if !workers.is_empty() {
            return Ok(None);
        }
        let project_limit = facts
            .get(&ResourceKey::new("project", pid))
            .and_then(|r| r.value.as_ref())
            .and_then(|v| v["concurrency"].as_u64())
            .map(|v| v as usize)
            .unwrap_or(limit);
        let active = facts[&ResourceKey::new("conversation_capacity", pid)]
            .value
            .as_ref()
            .and_then(|v| v["active"].as_u64())
            .ok_or_else(|| err("storage", "准入容量谓词缺失"))? as usize;
        if active >= limit.min(project_limit) {
            return Ok(None);
        }
        if binding.tool_policy != ToolPolicy::ReadOnly
            && request.configured_task.is_some()
            && let Some(code) = &turn.code_view
            && let Some(target_path) = crate::registered_engine_extensions()
                .iter()
                .find_map(|ext| ext.workspace_view_path(code))
        {
            for writer in facts[&ResourceKey::new("conversation_writers", pid)]
                .value
                .as_ref()
                .and_then(Value::as_array)
                .ok_or_else(|| err("storage", "工作区准入谓词缺失"))?
            {
                if writer["workspace_path"] == target_path {
                    if writer["workspace_operation"].is_string() {
                        return Ok(None);
                    }
                    let original: RuntimeBinding = serde_json::from_value(
                        self.store
                            .restore_runtime_value(&writer["runtime_binding"])?,
                    )
                    .map_err(|e| err("storage", e.to_string()))?;
                    if original.tool_policy != ToolPolicy::ReadOnly {
                        return Ok(None);
                    }
                }
            }
        }
        for row in &rows {
            if matches!(
                row.resource.kind.as_str(),
                "source" | "immutable_document" | "immutable_snapshot"
            ) {
                require(row.value.is_some(), "启动的精确源或材料缺失")?;
            }
        }
        let allow_experience = self.uses_experience(source.improvement.as_ref())?;
        let mut changes = Vec::new();
        if let Some((root, request_id)) = &source.improvement {
            match self.reserve_improvement_turn(request_id, root, turn, &mut guards) {
                Ok(change) => changes.push(change),
                Err(error) if error.code == "improvement_budget_exhausted" => {
                    self.finish_conversation(
                        session,
                        &turn.id,
                        turn.revision,
                        TurnStatus::Cancelled,
                        &error.message,
                        true,
                    )?;
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
        }
        if fresh_history {
            // Session identity is write-once. Only the provider's open request
            // drops the old thread. Admission pins the replacement to this Turn.
            request.session.external_session = None;
        }
        raw_session["lifecycle"] = json!(SessionLifecycle::Active);
        raw_session["revision"] = json!(session.revision + 1);
        raw_turn["status"] = json!(TurnStatus::Dispatching);
        raw_turn["revision"] = json!(turn.revision + 1);
        raw_turn["started"] = json!(request.execution.started);
        request.session.lifecycle = Some(SessionLifecycle::Active);
        request.session.revision += 1;
        let mut next_turn = turn.clone();
        next_turn.status = TurnStatus::Dispatching;
        next_turn.revision += 1;
        next_turn.started = request.execution.started;
        let mut intent = record(
            "conversation_open_intent",
            turn.id.clone(),
            scope(session)?,
            "打开原生会话".into(),
            1,
            None,
            json!({"status":"prepared","allow_experience":allow_experience,"admission":queue,"started_at":request.execution.started,"session_id":session.id,"turn_id":turn.id,"worker_operation_id":request.execution.operation_id,"execution_id":request.execution.id,"request_digest":configuration_hash(&request),"request":self.store.encode_runtime_value(&json!(request))?,"input_digest":turn.input_digest,"fingerprint":digest,
                "authority":authority,"task_record_id":source.task_record_id,"context_record_id":source.context_record_id,"specification_snapshot_id":request.snapshot.as_ref().map(|s|&s.id),
                "basis":{"session_revision":request.session.revision,"turn_revision":next_turn.revision},"origin":{"kind":"runtime_coordinator","session_id":session.id,"turn_id":turn.id}}),
            false,
        );
        intent.id = intent_key.id.clone();
        guards.extend(source.read_set.versions().iter().cloned());
        guards.extend(rows.iter().map(version));
        changes.extend([
            ResourceChange {
                resource: session_row.resource.clone(),
                value: raw_session,
            },
            ResourceChange {
                resource: turn_row.resource.clone(),
                value: raw_turn,
            },
            ResourceChange {
                resource: execution_key,
                value: self.store.encode_runtime_value(&json!(request.execution))?,
            },
            ResourceChange {
                resource: intent_key.clone(),
                value: intent.to_storage(),
            },
        ]);
        let outcome = self.store.submit_changes(&PreparedChangeSet {
            command_id: command,
            fingerprint: digest.clone(),
            read_set: original_read_set(guards)?,
            changes,
            result: json!({"id":intent.id}),
            time: now() as i64,
        })?;
        Ok(outcome.applied.then_some(ConversationStart {
            allow_experience,
            request,
            turn: next_turn,
            authority,
            open_intent: ResourceVersion {
                resource: intent_key,
                revision: 1,
            },
            execution_revision: 1,
            fingerprint: digest,
            context_references: source.context_references.clone(),
        }))
    }

    fn journal_conversation_start(
        &self,
        start: &ConversationStart,
        phase: &str,
        result: &Value,
    ) -> Result<ResourceVersion> {
        let key = ResourceKey::new(
            "governance",
            format!("conversation-{phase}-observation:{}", start.fingerprint),
        );
        let mut observed = record(
            "conversation_start_observation",
            start.open_intent.resource.id.clone(),
            scope(&start.request.session)?,
            format!("原生 {phase} 观察"),
            1,
            None,
            json!({"phase":phase,"session_id":start.request.session.id,"turn_id":start.turn.id,"worker_operation_id":start.request.execution.operation_id,"value":{"result":result}}),
            true,
        );
        observed.id = key.id.clone();
        let receipt = self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("conversation-{phase}-journal:{}", start.fingerprint),
            fingerprint: configuration_hash(&observed.data),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: key.clone(),
                revision: 0,
            }])?,
            changes: vec![ResourceChange {
                resource: key.clone(),
                value: observed.to_storage(),
            }],
            result: json!({"id":observed.id}),
            time: now() as i64,
        })?;
        receipt
            .versions
            .into_iter()
            .find(|v| v.resource == key)
            .ok_or_else(|| err("storage", "启动观察缺少原版本"))
    }

    fn admit_conversation_open(
        &self,
        start: &mut ConversationStart,
        receipt: &ports::SessionReceipt,
        observed: &ResourceVersion,
    ) -> Result<()> {
        require(
            receipt.operation_id == start.request.execution.operation_id
                && receipt.image_digest == start.request.execution.image_digest
                && start
                    .request
                    .session
                    .external_session
                    .as_ref()
                    .is_none_or(|id| id == &receipt.external_session),
            "原生会话回执改变了原身份",
        )?;
        let keys = [
            ResourceKey::new("session", &start.request.session.id),
            ResourceKey::new("turn", &start.turn.id),
            ResourceKey::new("execution", &start.request.execution.id),
            start.open_intent.resource.clone(),
            ResourceKey::new("tool_worker", &start.request.execution.operation_id),
        ];
        let rows = self.store.read_resources(&keys)?;
        require(
            rows.len() == keys.len() && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
            "会话打开回调事实不完整",
        )?;
        let mut session = rows[0]
            .value
            .clone()
            .ok_or_else(|| err("not_found", "原会话缺失"))?;
        let mut worker = rows[2]
            .value
            .clone()
            .ok_or_else(|| err("not_found", "原 worker 缺失"))?;
        let mut intent = ConfigurationRecord::from_storage(
            rows[3]
                .value
                .clone()
                .ok_or_else(|| err("not_found", "原打开意图缺失"))?,
        )?;
        let mut guards = vec![
            ResourceVersion {
                resource: keys[0].clone(),
                revision: start.request.session.revision,
            },
            ResourceVersion {
                resource: keys[1].clone(),
                revision: start.turn.revision,
            },
            ResourceVersion {
                resource: keys[2].clone(),
                revision: start.execution_revision,
            },
            start.open_intent.clone(),
            ResourceVersion {
                resource: keys[4].clone(),
                revision: 1,
            },
            observed.clone(),
        ];
        if start.request.fresh_history {
            require(
                session["external_session"].is_string()
                    && !receipt.external_session.is_empty()
                    && session["external_session"] != receipt.external_session,
                "重建上下文必须使用新的原生线程",
            )?;
        } else {
            session["external_session"] = json!(receipt.external_session);
        }
        session["revision"] = json!(start.request.session.revision + 1);
        worker["container_id"] = json!(receipt.container_id);
        worker["status"] = json!(Status::Running);
        let mut data = intent.data.clone();
        let request = &data["request"];
        // Once the native open is admitted, dispatch resumes from the original
        // Turn and Worker. The workspace checkpoint needs only this subset.
        data["request"] = json!({
            "code_view": request["code_view"].as_object()
                .map(|_| request["code_view"].clone())
                .unwrap_or_else(|| request["workspace"]["handle"]["source"]["payload"].clone()),
            "workspace": request["workspace"]["handle"].as_object().map(|handle| json!({
                "project_id":handle["project_id"],"owner_id":handle["owner_id"],
                "version":handle["version"],"kind":handle["source"]["kind"]
            })),
            "configured_task": request["configured_task"].is_object().then(|| json!({})),
            "session": {
                "id": request["session"]["id"],
                "agent": request["session"]["agent"],
                "runtime_binding": request["session"]["runtime_binding"]
            }
        });
        if start.request.fresh_history {
            data["turn_thread"] = json!(receipt.external_session);
        }
        data["status"] = json!("completed");
        data["observation_id"] = json!(observed.resource.id);
        data["after_open"] = json!({"session_revision":start.request.session.revision+1,"turn_revision":start.turn.revision,"execution_revision":start.execution_revision+1});
        update_record(&mut intent, data);
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("conversation-open-admit:{}", start.fingerprint),
            fingerprint: configuration_hash(&(
                "conversation-open-admit/v1",
                &start.fingerprint,
                observed,
            )),
            read_set: ReadSet::new(std::mem::take(&mut guards))?,
            changes: vec![
                ResourceChange {
                    resource: keys[0].clone(),
                    value: session,
                },
                ResourceChange {
                    resource: keys[2].clone(),
                    value: worker,
                },
                ResourceChange {
                    resource: keys[3].clone(),
                    value: intent.to_storage(),
                },
            ],
            result: json!({"id":start.request.session.id}),
            time: now() as i64,
        })?;
        start.request.session.revision += 1;
        start.request.session.external_session = Some(receipt.external_session.clone());
        start.request.execution.container_id = Some(receipt.container_id.clone());
        start.request.execution.status = Status::Running;
        start.execution_revision += 1;
        start.open_intent.revision += 1;
        Ok(())
    }

    fn dispatch_conversation_input(
        &self,
        start: &mut ConversationStart,
        authority: Vec<ResourceVersion>,
    ) -> Result<()> {
        let specifications = start
            .request
            .snapshot
            .as_ref()
            .map(|s| serde_json::from_str::<Value>(&s.content))
            .transpose()
            .map_err(|e| err("invalid_configuration", e.to_string()))?
            .and_then(|v| v.get("specifications").cloned())
            .unwrap_or(json!([]));
        let dispatch = TurnDispatch {
            capability_overview: None,
            material_inspection: None,
            session: start.request.session.clone(),
            turn: start.turn.clone(),
            configured_task: start.request.configured_task.clone(),
            specifications: serde_json::from_value(specifications)
                .map_err(|e| err("invalid_configuration", e.to_string()))?,
            context_references: start.context_references.clone(),
        };
        let mut input = ConversationInput {
            allow_experience: start.allow_experience,
            request: dispatch,
            execution: start.request.execution.clone(),
            execution_revision: start.execution_revision,
            fingerprint: start.fingerprint.clone(),
            open_intent: start.open_intent.clone(),
        };
        let result = self.dispatch_native_input(&mut input, authority);
        start.turn = input.request.turn;
        result
    }
    fn dispatch_journal_key(
        &self,
        session: &Session,
        turn: &str,
        worker: &str,
        fingerprint: &str,
        opened: &str,
    ) -> String {
        configuration_hash(&(
            "conversation-dispatch",
            self.store.root(),
            self.store.namespace(),
            &session.id,
            turn,
            worker,
            fingerprint,
            opened,
        ))
    }

    fn input_journal_key(&self, input: &ConversationInput) -> String {
        self.dispatch_journal_key(
            &input.request.session,
            &input.request.turn.id,
            &input.execution.operation_id,
            &input.fingerprint,
            &input.open_intent.resource.id,
        )
    }

    fn positive_input_dispatch_receipt(
        &self,
        session: &Session,
        turn: &str,
        worker: &str,
        fingerprint: &str,
        opened: &str,
    ) -> Result<bool> {
        // A buffered receipt may defer failure only. Admission still needs the
        // immutable journal and all original worker and turn revisions.
        if self.pending_journals.contains(&self.dispatch_journal_key(
            session,
            turn,
            worker,
            fingerprint,
            opened,
        ))? {
            return Ok(true);
        }
        let keys = [
            ResourceKey::new("governance", format!("conversation-dispatch:{fingerprint}")),
            ResourceKey::new(
                "governance",
                format!("conversation-dispatch-observation:{fingerprint}"),
            ),
        ];
        let rows = self.store.read_resources(&keys)?;
        require(
            rows.len() == 2
                && rows
                    .iter()
                    .zip(&keys)
                    .all(|(row, key)| row.resource == *key),
            "原输入回执读取身份不完整",
        )?;
        let (Some(intent), Some(observed)) = (&rows[0].value, &rows[1].value) else {
            return Ok(false);
        };
        let expected_scope = json!(scope(session)?);
        Ok(intent["type"] == "conversation_dispatch_intent"
            && intent["scope"] == expected_scope
            && intent["data"]["session_id"] == session.id
            && intent["data"]["turn_id"] == turn
            && intent["data"]["worker_operation_id"] == worker
            && observed["type"] == "conversation_start_observation"
            && observed["immutable"] == true
            && observed["scope"] == expected_scope
            && observed["definition_id"] == opened
            && observed["data"]["phase"] == "dispatch"
            && observed["data"]["session_id"] == session.id
            && observed["data"]["turn_id"] == turn
            && observed["data"]["worker_operation_id"] == worker
            && observed["data"]["value"]["result"].get("Ok").is_some())
    }

    fn discussion_overview(&self, dispatch: &TurnDispatch) -> Result<Option<Value>> {
        if self.store.project_id().is_some()
            || dispatch.session.scope != Some(SessionScope::Global)
            || dispatch.configured_task.is_some()
        {
            return Ok(None);
        }
        let row = crate::platform_facts::one(
            self.store.as_ref(),
            "governance",
            &format!("conversation-context:{}", dispatch.turn.id),
        )?;
        if row.value.is_none() {
            return Ok(None);
        }
        let record = crate::platform_facts::restored(self, &row)?;
        let Some(operator) = record.data["operator"].as_str() else {
            return Ok(None);
        };
        require(
            record.immutable && record.data["session_id"] == dispatch.session.id,
            "讨论上下文归属不符",
        )?;
        if record.data["approval"].is_string() {
            return Ok(None);
        }
        let Some(directory) = self.extension_service::<ports::CapabilityDirectory>() else {
            return Ok(None);
        };
        let Some(search) = directory.0.get() else {
            return Ok(None);
        };
        let response = search(ports::CapabilityCall {
            engine: self,
            session: &dispatch.session,
            operator,
            turn: &dispatch.turn.id,
            approval: None,
            materials: vec![],
            method: "capability.search",
            arguments: &json!({}),
        });
        // A directory outage must not prevent users from diagnosing it.
        Ok(Some(match response {
            Ok(view) => json!({"snapshot":view["snapshot"], "by_layer":view["by_layer"],
                "routes_by_layer":view["routes_by_layer"]}),
            Err(_) => json!({"unavailable":true}),
        }))
    }

    fn dispatch_native_input(
        &self,
        input: &mut ConversationInput,
        authority: Vec<ResourceVersion>,
    ) -> Result<()> {
        let references = if input.allow_experience {
            optional("experience", self.task_references(&input.request))
        } else {
            vec![]
        };
        let offered = if input.allow_experience {
            optional("lessons", self.task_lessons(&input.request))
        } else {
            Default::default()
        };
        input
            .request
            .context_references
            .extend(references.iter().cloned());
        input
            .request
            .context_references
            .extend(offered.context.iter().cloned());
        let mut authority = authority;
        if input.request.configured_task.is_none() {
            let (files, guards) =
                self.discussion_files(&input.request.turn.id, &input.request.session.id)?;
            if !files.is_empty() {
                authority.extend(guards);
                input.request.material_inspection = Some(self.inspect_input_files(&files)?);
            }
        }
        input.request.capability_overview = self.discussion_overview(&input.request)?;
        let dispatch = &input.request;
        let key = ResourceKey::new(
            "governance",
            format!("conversation-dispatch:{}", input.fingerprint),
        );
        let mut intent = record(
            "conversation_dispatch_intent",
            input.request.turn.id.clone(),
            scope(&dispatch.session)?,
            "派发原输入".into(),
            1,
            None,
            json!({"status":"prepared","session_id":dispatch.session.id,"turn_id":dispatch.turn.id,"worker_operation_id":input.execution.operation_id,"request_digest":configuration_hash(&dispatch),"basis":{"session_revision":dispatch.session.revision,"turn_revision":dispatch.turn.revision,"execution_revision":input.execution_revision},"origin":{"kind":"runtime_coordinator","session_id":dispatch.session.id,"turn_id":dispatch.turn.id}}),
            false,
        );
        intent.id = key.id.clone();
        if let Some(overview) = &dispatch.capability_overview {
            intent.data["capability_overview"] = overview.clone();
        }
        intent.data["general_experience"] = json!(references);
        intent.data["lessons"] = json!(offered.context);
        let mut guards = authority;
        guards.extend(self.peer_delivery_guard(&(&dispatch.turn).into())?);
        guards.extend([
            input.open_intent.clone(),
            ResourceVersion {
                resource: ResourceKey::new("session", &dispatch.session.id),
                revision: dispatch.session.revision,
            },
            ResourceVersion {
                resource: ResourceKey::new("turn", &dispatch.turn.id),
                revision: dispatch.turn.revision,
            },
            ResourceVersion {
                resource: ResourceKey::new("execution", &input.execution.id),
                revision: input.execution_revision,
            },
            ResourceVersion {
                resource: ResourceKey::new("tool_worker", &input.execution.operation_id),
                revision: 1,
            },
            ResourceVersion {
                resource: key.clone(),
                revision: 0,
            },
        ]);
        intent.data["read_set"] = json!(ReadSet::new(guards.clone())?);
        intent.content_hash = content_digest(&intent.refs, &intent.data);
        let mut changes = vec![ResourceChange {
            resource: key.clone(),
            value: intent.to_storage(),
        }];
        let mut admission = guards.clone();
        // Each offered lesson is an immutable use fact written with the prepare record.
        for fact in &offered.changes {
            admission.push(ResourceVersion {
                resource: fact.resource.clone(),
                revision: 0,
            });
        }
        changes.extend(offered.changes.iter().cloned());
        if !references.is_empty() {
            // Persist the fence before dispatch, even if the worker later loses its receipt.
            let marker = crate::platform_facts::one(
                self.store.as_ref(),
                "governance",
                &format!("rsi-history:{}", dispatch.session.id),
            )?;
            if marker.value.is_none() {
                let mut fence = record(
                    "rsi_history",
                    dispatch.session.id.clone(),
                    scope(&dispatch.session)?,
                    "通用参考会话".into(),
                    1,
                    None,
                    json!({"first_turn":dispatch.turn.id}),
                    true,
                );
                fence.id = marker.resource.id.clone();
                admission.push(version(&marker));
                changes.push(ResourceChange {
                    resource: marker.resource,
                    value: fence.to_storage(),
                });
            }
        }
        let granted = self.store.submit_changes(&PreparedChangeSet {
            command_id: format!("conversation-dispatch-prepare:{}", input.fingerprint),
            fingerprint: configuration_hash(&(
                "conversation-dispatch-prepare/v1",
                &input.fingerprint,
            )),
            read_set: ReadSet::new(admission)?,
            changes,
            result: json!({"id":intent.id}),
            time: now() as i64,
        })?;
        let observed = if granted.applied {
            let result = if !references.is_empty()
                && self.task_references(dispatch).unwrap_or_default() != references
            {
                Err(err(
                    "experience_revoked",
                    "通用经验在发送前已变更，请使用最新上下文重试",
                ))
            } else if let Some(project) = offered
                .project
                .as_deref()
                .filter(|_| !offered.context.is_empty())
                && !self.lessons_still_active(&offered.context, project)?
            {
                Err(err(
                    "experience_revoked",
                    "所引用的 lesson 在发送前已停用，请使用最新上下文重试",
                ))
            } else {
                self.harness.dispatch_turn(dispatch)
            };
            let observed = self.journal_conversation_input(input, &json!(result))?;
            result?;
            observed
        } else {
            self.pending_journals
                .flush(self, self.input_journal_key(input))?;
            let observation_key = ResourceKey::new(
                "governance",
                format!("conversation-dispatch-observation:{}", input.fingerprint),
            );
            let rows = self
                .store
                .read_resources(&[key.clone(), observation_key.clone()])?;
            require(rows.len() == 2, "原输入派发事实读取不完整")?;
            intent = ConfigurationRecord::from_storage(
                rows[0]
                    .value
                    .clone()
                    .ok_or_else(|| err("not_found", "原派发意图缺失"))?,
            )?;
            // A resumed observation must prove the exact original payload without
            // redistributing any historical suggestions to the provider.
            let mut original_dispatch = dispatch.clone();
            original_dispatch.capability_overview = intent.data.get("capability_overview").cloned();
            if !input.allow_experience {
                for field in ["general_experience", "lessons"] {
                    if let Some(frozen) = intent.data[field].as_array() {
                        original_dispatch
                            .context_references
                            .extend(frozen.iter().cloned());
                    }
                }
            }
            require(
                intent.data["request_digest"] == configuration_hash(&original_dispatch),
                "输入恢复不能替换原冻结派发请求",
            )?;
            if intent.data["status"] == "completed" {
                input.request.turn.revision += 1;
                input.request.turn.status = TurnStatus::Running;
                return Ok(());
            }
            let original: ReadSet = serde_json::from_value(intent.data["read_set"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
            guards = original.versions().to_vec();
            let observation = rows[1].value.as_ref().ok_or_else(|| {
                err(
                    "conversation_dispatch_unresolved",
                    "原输入已有派发尝试但无回执，不能重发",
                )
            })?;
            require(
                observation["type"] == "conversation_start_observation"
                    && observation["data"]["phase"] == "dispatch"
                    && observation["data"]["session_id"] == dispatch.session.id
                    && observation["data"]["turn_id"] == dispatch.turn.id
                    && observation["data"]["worker_operation_id"] == input.execution.operation_id,
                "原输入回执身份不符",
            )?;
            let result: Result<()> =
                serde_json::from_value(observation["data"]["value"]["result"].clone())
                    .map_err(|e| err("storage", e.to_string()))?;
            result?;
            version(&rows[1])
        };
        let turn_key = ResourceKey::new("turn", &input.request.turn.id);
        let rows = self.store.read_resources(std::slice::from_ref(&turn_key))?;
        require(
            rows.len() == 1 && rows[0].resource == turn_key,
            "输入派发回调读取不完整",
        )?;
        let mut turn = rows[0]
            .value
            .clone()
            .ok_or_else(|| err("not_found", "原轮次缺失"))?;
        turn["status"] = json!(TurnStatus::Running);
        turn["revision"] = json!(input.request.turn.revision + 1);
        let mut data = intent.data.clone();
        data["status"] = json!("completed");
        data["observation_id"] = json!(observed.resource.id);
        update_record(&mut intent, data);
        guards.retain(|v| v.resource != key);
        guards.push(ResourceVersion {
            resource: key.clone(),
            revision: 1,
        });
        guards.push(observed);
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("conversation-dispatch-admit:{}", input.fingerprint),
            fingerprint: configuration_hash(&(
                "conversation-dispatch-admit/v1",
                &input.fingerprint,
            )),
            read_set: ReadSet::new(guards)?,
            changes: vec![
                ResourceChange {
                    resource: turn_key,
                    value: turn,
                },
                ResourceChange {
                    resource: key,
                    value: intent.to_storage(),
                },
            ],
            result: json!({"id":input.request.turn.id}),
            time: now() as i64,
        })?;
        input.request.turn.revision += 1;
        input.request.turn.status = TurnStatus::Running;
        Ok(())
    }
    fn journal_conversation_input(
        &self,
        input: &ConversationInput,
        result: &Value,
    ) -> Result<ResourceVersion> {
        let key = ResourceKey::new(
            "governance",
            format!("conversation-dispatch-observation:{}", input.fingerprint),
        );
        let mut observed = record(
            "conversation_start_observation",
            input.open_intent.resource.id.clone(),
            scope(&input.request.session)?,
            "原生 dispatch 观察".into(),
            1,
            None,
            json!({"phase":"dispatch","session_id":input.request.session.id,"turn_id":input.request.turn.id,"worker_operation_id":input.execution.operation_id,"value":{"result":result}}),
            true,
        );
        observed.id = key.id.clone();
        let prepared = PreparedChangeSet {
            command_id: format!("conversation-dispatch-journal:{}", input.fingerprint),
            fingerprint: configuration_hash(&observed.data),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: key.clone(),
                revision: 0,
            }])?,
            changes: vec![ResourceChange {
                resource: key.clone(),
                value: observed.to_storage(),
            }],
            result: json!({"id":observed.id}),
            time: now() as i64,
        };
        let receipt = match crate::runtime_callbacks::commit_journal(self, &prepared) {
            Err(error) if error.is(ErrorCode::StorageBusy) => {
                // Do not leave a live worker waiting forever on a failed journal.
                // Three more scheduler windows retry persistence only.
                self.pending_journals
                    .retain(self.input_journal_key(input), prepared, Some(3))?;
                return Err(error);
            }
            result => result?,
        };
        receipt
            .versions
            .into_iter()
            .find(|v| v.resource == key)
            .ok_or_else(|| err("storage", "派发观察缺少原版本"))
    }
}
