//! Explicit workflow resources and mutations. A step update never replaces a
//! sibling, and a header update never writes the steps array.
use crate::{
    concurrency::*,
    governance::{record, update_record},
    material_commands::stable_object_id,
    platform_facts::one,
    workflow_resources::{WorkflowResources, version},
    *,
};
use std::collections::BTreeMap;

type Decoded = (Arc<WorkflowRecord>, Arc<ConfiguredWorkflowInstance>);

/// The row that a run is stored in, without what the run says: that is decoded as the instance.
pub struct WorkflowRecord {
    pub id: Id,
    pub r#type: String,
    pub scope: Scope,
    pub name: String,
    pub refs: References,
    pub revision: u64,
    pub created_at: u64,
    stored: Value,
}
impl WorkflowRecord {
    fn new(stored: Value) -> Result<Self> {
        let head: serde_json::Map<_, _> = stored
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, value)| {
                let value = if key == "data" { &Value::Null } else { value };
                (key.clone(), value.clone())
            })
            .collect();
        let head = ConfigurationRecord::from_storage(Value::Object(head))?;
        Ok(Self {
            id: head.id,
            r#type: head.r#type,
            scope: head.scope,
            name: head.name,
            refs: head.refs,
            revision: head.revision,
            created_at: head.created_at,
            stored,
        })
    }
    /// What the run says of itself, without its plan and its steps.
    pub fn header_fields(
        &self,
        store: &dyn ProjectStore,
    ) -> Result<serde_json::Map<String, Value>> {
        let fields = self.stored["data"]
            .as_object()
            .ok_or_else(|| err("storage", "流程头不是对象"))?
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "plan" | "steps"))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        match store.restore_runtime_value(&Value::Object(fields))? {
            Value::Object(fields) => Ok(fields),
            _ => Err(err("storage", "流程头不是对象")),
        }
    }
    /// The whole record with its frozen plan written out, for what compares or rewrites it.
    pub fn restored(&self, store: &dyn ProjectStore) -> Result<ConfigurationRecord> {
        serde_json::from_value(store.restore_runtime_record(&self.stored)?)
            .map_err(|e| err("storage", e.to_string()))
    }
}

/// The open workflows of one catalog, decoded. Restoring the frozen plan of a run costs far more
/// than reading its row, and grows with the plan, not with what a commit changed. A stored row
/// and a catalog determine the result, so an entry ends with its catalog; the next version of
/// a row takes over everything that it has in common with the last one.
#[derive(Default)]
pub(crate) struct HeaderMemo(std::sync::Mutex<BTreeMap<Id, (std::time::Instant, Decoded)>>);

impl HeaderMemo {
    /// A run that nobody asked for in this time is not being driven.
    const UNUSED: std::time::Duration = std::time::Duration::from_secs(60);

    fn get(&self, id: &str) -> Option<Decoded> {
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (used, decoded) = entries.get_mut(id)?;
        *used = std::time::Instant::now();
        Some(decoded.clone())
    }
    fn keep(&self, decoded: &Decoded) {
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|_, (used, _)| used.elapsed() < Self::UNUSED);
        let (record, instance) = decoded;
        if matches!(
            instance.status,
            StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
        ) {
            entries.remove(&record.id);
        } else if entries
            .get(&record.id)
            .is_none_or(|(_, (held, _))| held.revision <= record.revision)
        {
            entries.insert(
                record.id.clone(),
                (std::time::Instant::now(), decoded.clone()),
            );
        }
    }
}

/// Whether a stored header is the instance without its steps. Nothing is copied: the steps carry
/// all of their input.
pub(crate) fn is_header_of(header: &Value, instance: &Value) -> bool {
    let (Some(header), Some(instance)) = (header.as_object(), instance.as_object()) else {
        return false;
    };
    header.len() + usize::from(instance.contains_key("steps")) == instance.len()
        && header
            .iter()
            .all(|(key, value)| key != "steps" && instance.get(key) == Some(value))
}

/// The instance a stored row stands for.
pub(crate) fn decoded(store: &dyn ProjectStore, raw: Value) -> Result<Decoded> {
    let catalog = store.configuration_snapshot()?;
    let known = raw["id"].as_str().and_then(|id| catalog.headers.get(id));
    if let Some(known) = &known
        && known.0.stored == raw
    {
        return Ok(known.clone());
    }
    let advanced = known.and_then(|(record, instance)| {
        let steps = changed_steps_only(&record.stored["data"], &raw["data"])?;
        let _span = store.observe_query("workflow.header_advance");
        Some(advance(
            store,
            &record.stored["data"]["steps"],
            &instance,
            steps,
        ))
    });
    let instance = match advanced {
        Some(instance) => instance?,
        None => {
            let _span = store.observe_query("workflow.header_decode");
            let record = store.restore_runtime_record(&raw)?;
            <ConfiguredWorkflowInstance as serde::Deserialize>::deserialize(&record["data"])
                .map_err(|e| err("invalid_configuration", format!("{}: {e}", raw["id"])))?
        }
    };
    let decoded = (Arc::new(WorkflowRecord::new(raw)?), Arc::new(instance));
    // Definitions come from the catalog that decoded the row, not from an earlier one.
    if Arc::ptr_eq(&catalog, &store.configuration_snapshot()?) {
        catalog.headers.keep(&decoded);
    }
    Ok(decoded)
}

/// The steps of `next` if nothing but steps can differ from `previous`.
fn changed_steps_only<'a>(previous: &Value, next: &'a Value) -> Option<&'a Vec<Value>> {
    let (previous, fields) = (previous.as_object()?, next.as_object()?);
    let same = previous.len() == fields.len()
        && fields
            .iter()
            .all(|(key, value)| key == "steps" || previous.get(key) == Some(value));
    fields.get("steps")?.as_array().filter(|_| same)
}

/// Decodes the steps that differ. Each one is restored like a part of its whole row.
fn advance(
    store: &dyn ProjectStore,
    previous: &Value,
    instance: &ConfiguredWorkflowInstance,
    steps: &[Value],
) -> Result<ConfiguredWorkflowInstance> {
    let mut next = instance.clone();
    next.steps.truncate(steps.len());
    for (at, step) in steps.iter().enumerate() {
        if at < next.steps.len() && previous.get(at) == Some(step) {
            continue;
        }
        let step: StepExecution = serde_json::from_value(store.restore_runtime_value(step)?)
            .map_err(|e| err("invalid_configuration", format!("{}: {e}", step["id"])))?;
        match next.steps.get_mut(at) {
            Some(slot) => *slot = step,
            None => next.steps.push(step),
        }
    }
    Ok(next)
}

pub struct WorkflowHeaderFacts {
    pub record: Arc<WorkflowRecord>,
    pub instance: Arc<ConfiguredWorkflowInstance>,
    pub header: ResourceSnapshot,
}
impl WorkflowHeaderFacts {
    pub fn read(engine: &Engine, id: &str) -> Result<Self> {
        let _span = engine.store.observe_query("workflow.header");
        let keys = [
            ResourceKey::new("governance", id),
            ResourceKey::new("workflow_header", id),
        ];
        let mut rows = engine.store.read_resources(&keys)?;
        require(
            rows.len() == 2 && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
            "流程头事实读取不完整",
        )?;
        let raw = rows[0]
            .value
            .take()
            .ok_or_else(|| err("not_found", "原流程缺失"))?;
        require(
            rows[1]
                .value
                .as_ref()
                .is_some_and(|header| is_header_of(header, &raw["data"])),
            "流程头与实际实例不属于同一快照",
        )?;
        let (record, instance) = decoded(engine.store.as_ref(), raw)?;
        require(
            record.r#type == "workflow_instance"
                && record.scope.project_id() == engine.store.project_id().as_deref(),
            "流程不属于当前项目",
        )?;
        Ok(Self {
            record,
            instance,
            header: rows.remove(1),
        })
    }
    pub fn guard_request(&self, c: &Command, step: Option<&ResourceSnapshot>) -> Result<()> {
        let expected = c
            .expected_revision
            .ok_or_else(|| err("precondition_required", "流程写入需要原版本"))?;
        let exact = expected == self.record.revision;
        let header = expected > 0
            && expected <= self.record.revision
            && c.payload["control_version"] == self.instance.control_version
            && c.payload["plan_revision_id"] == self.instance.active_plan_revision_id;
        if !exact && !header {
            return Err(err(
                "revision_conflict",
                "流程原版本已变化，请保留原请求并刷新",
            ));
        }
        if let Some(plan) = c.payload["plan_revision_id"].as_str() {
            require(
                plan == self.instance.active_plan_revision_id,
                "原计划已变化",
            )?;
        }
        if let Some(step) = step {
            if let Some(expected) = c.payload["expected_step_revision"].as_u64() {
                if expected != step.revision {
                    return Err(err("revision_conflict", "步骤原版本已变化"));
                }
            } else if !exact {
                return Err(err("precondition_required", "跨流程进度提交需要原步骤版本"));
            }
        }
        Ok(())
    }
    pub fn step(&self, engine: &Engine, key: &str) -> Result<WorkflowResources> {
        let execution = self
            .instance
            .steps
            .iter()
            .find(|e| e.step == key || e.node_id == key || e.id == key)
            .ok_or_else(|| err("not_found", "原步骤不存在"))?;
        WorkflowResources::from_header(
            engine.store.as_ref(),
            &self.record,
            &self.instance,
            &self.header,
            &execution.id,
        )
    }
    /// Several steps in one reading: a single one goes through all steps of the run as well.
    pub fn steps(
        &self,
        engine: &Engine,
        select: impl Fn(&StepExecution) -> bool,
    ) -> Result<Vec<WorkflowResources>> {
        let selected = self.instance.steps.iter().filter(|e| select(e));
        let keys = selected
            .clone()
            .map(|e| ResourceKey::new("workflow_step", json!([self.record.id, e.id]).to_string()))
            .collect::<Vec<_>>();
        let rows = engine.store.read_resources(&keys)?;
        let known = rows
            .into_iter()
            .map(|row| (row.resource.clone(), row))
            .collect();
        selected
            .map(|e| {
                WorkflowResources::from_known(
                    engine.store.as_ref(),
                    (&self.record, &self.instance, &self.header),
                    &e.id,
                    &known,
                )
            })
            .collect()
    }
    pub fn active(&self) -> Result<()> {
        require(
            !self.instance.cancel_requested
                && !matches!(
                    self.instance.status,
                    StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
                ),
            "流程已结束或已请求取消",
        )
    }
}
pub struct WorkflowCommit<'a> {
    pub material_inputs: Vec<crate::workflow_material_inputs::MaterialInput>,
    pub review_repair_history: Option<Value>,
    /// Policy and operator evidence bound by a review-only preview.
    pub review_supplement: Option<(String, Vec<Value>)>,
    /// The policy of the review whose rejection this rework answers.
    pub rework_policy: Option<String>,
    pub engine: &'a Engine,
    pub command: &'a Command,
    pub method: &'a str,
    pub context: &'a InvocationContext,
    pub reads: ReadSet,
    pub coordinator_origin: Option<Value>,
    /// The decision a queued dispatch was made with, when the platform starts it.
    pub queued_decision: Option<Id>,
    pub identity: String,
    order: Vec<ResourceKey>,
    changes: BTreeMap<ResourceKey, Value>,
    /// Files this commit delivers, and whose they are. `finish` seals them before
    /// it admits the changes.
    files: Option<(Scope, Vec<(ArtifactSeal, String)>)>,
}
impl<'a> WorkflowCommit<'a> {
    pub fn new(
        engine: &'a Engine,
        method: &'a str,
        c: &'a Command,
        context: &'a InvocationContext,
    ) -> Result<Self> {
        context.require_scope(engine.store.project_id().as_deref())?;
        Ok(Self {
            material_inputs: vec![],
            review_repair_history: None,
            review_supplement: None,
            rework_policy: None,
            engine,
            command: c,
            method,
            context,
            reads: context.original_authority().clone(),
            coordinator_origin: None,
            queued_decision: None,
            identity: c.command_id.clone(),
            order: vec![],
            changes: BTreeMap::new(),
            files: None,
        })
    }
    pub fn witness(&mut self, rows: impl IntoIterator<Item = ResourceVersion>) -> Result<()> {
        self.reads = self.reads.merge(rows)?;
        Ok(())
    }
    pub fn change(&mut self, change: ResourceChange) -> Result<()> {
        self.reads.require(&change.resource)?;
        if self.changes.contains_key(&change.resource) {
            return Err(err("invalid_params", "同一流程资源存在重复变化"));
        }
        self.order.push(change.resource.clone());
        self.changes.insert(change.resource, change.value);
        Ok(())
    }
    pub fn new_record(&mut self, mut row: ConfigurationRecord, kind: &str) -> Result<Id> {
        row.id = self.object_id(kind)?;
        let key = ResourceKey::new("governance", &row.id);
        self.witness([ResourceVersion {
            resource: key.clone(),
            revision: 0,
        }])?;
        self.change(ResourceChange {
            resource: key,
            value: self.engine.store.encode_runtime_record(&row)?,
        })?;
        Ok(row.id)
    }
    pub fn insert_record(&mut self, row: &ConfigurationRecord) -> Result<()> {
        let key = ResourceKey::new("governance", &row.id);
        self.witness([ResourceVersion {
            resource: key.clone(),
            revision: 0,
        }])?;
        self.change(ResourceChange {
            resource: key,
            value: self.engine.store.encode_runtime_record(row)?,
        })
    }
    pub(crate) fn record_agent_output_format_repair(
        &mut self,
        resources: &WorkflowResources,
        turn: &str,
        original_digest: &str,
        repairs: &[crate::agent_output::FormatEdit],
    ) -> Result<()> {
        let execution = &resources.execution;
        let id = format!(
            "workflow-agent-output-format-repair:{}:{turn}",
            execution.id
        );
        let data = json!({
            "workflow_instance_id": resources.record.id,
            "execution_id": execution.id,
            "session_id": execution.session_id,
            "turn_id": turn,
            "original_reply_digest": original_digest,
            "edits": repairs,
        });
        let prior = one(self.engine.store.as_ref(), "governance", &id)?;
        if let Some(row) = &prior.value {
            require(
                row["type"] == "workflow_agent_output_format_repair"
                    && row["definition_id"] == resources.record.id
                    && row["immutable"] == true
                    && row["data"] == data,
                "原轮次的输出格式修复记录不一致",
            )?;
            return self.witness([version(&prior)]);
        }
        let mut row = record(
            "workflow_agent_output_format_repair",
            resources.record.id.clone(),
            resources.record.scope.clone(),
            "Agent 输出格式已修复".into(),
            1,
            None,
            data,
            true,
        );
        row.id = id;
        self.insert_record(&row)
    }
    /// Keep the tail of an unparseable reply so repair rules can be written
    /// from real samples. One immutable record per failed turn.
    pub(crate) fn record_agent_output_diagnostic(
        &mut self,
        resources: &WorkflowResources,
        turn: &str,
        diagnostic: Value,
    ) -> Result<()> {
        let execution = &resources.execution;
        let id = format!("workflow-agent-output-diagnostic:{}:{turn}", execution.id);
        let prior = one(self.engine.store.as_ref(), "governance", &id)?;
        if prior.value.is_some() {
            return self.witness([version(&prior)]);
        }
        let mut row = record(
            "workflow_agent_output_diagnostic",
            resources.record.id.clone(),
            resources.record.scope.clone(),
            "Agent 输出无法解析的诊断".into(),
            1,
            None,
            json!({
                "workflow_instance_id": resources.record.id,
                "execution_id": execution.id,
                "step": execution.step,
                "session_id": execution.session_id,
                "turn_id": turn,
                "diagnostic": diagnostic,
            }),
            true,
        );
        row.id = id;
        self.insert_record(&row)
    }
    pub fn replace_step(
        &mut self,
        resources: &WorkflowResources,
        next: &mut StepExecution,
    ) -> Result<()> {
        self.engine.refresh_execution_time(resources, next)?;
        require(
            next.workflow_instance_id == resources.record.id
                && next.id != resources.execution.id
                && next.step == resources.execution.step,
            "替换执行不能更换实际步骤或实例",
        )?;
        let key = ResourceKey::new("workflow_step_replace", resources.step.resource.id.clone());
        self.witness(resources.reads.versions().iter().cloned())?;
        self.witness([
            ResourceVersion {
                resource: key.clone(),
                revision: resources.step.revision,
            },
            ResourceVersion {
                resource: ResourceKey::new(
                    "workflow_step",
                    json!([resources.record.id, next.id]).to_string(),
                ),
                revision: 0,
            },
        ])?;
        self.change(ResourceChange {
            resource: key,
            value: self.engine.store.encode_runtime_value(&json!(next))?,
        })
    }
    pub fn replace_record(
        &mut self,
        original: &ResourceSnapshot,
        mut row: ConfigurationRecord,
        data: Value,
    ) -> Result<()> {
        require(
            original.resource == ResourceKey::new("governance", &row.id)
                && row.revision == original.revision,
            "原流程记录版本或身份不符",
        )?;
        if row.data == data {
            return self.witness([version(original)]);
        }
        update_record(&mut row, data);
        self.witness([version(original)])?;
        self.change(ResourceChange {
            resource: original.resource.clone(),
            value: self.engine.store.encode_runtime_record(&row)?,
        })
    }
    pub fn header(
        &mut self,
        original: &WorkflowHeaderFacts,
        next: &ConfiguredWorkflowInstance,
    ) -> Result<()> {
        let mut header = json!({"active_plan_revision_id":next.active_plan_revision_id,"control_version":next.control_version,"schema_version":next.schema_version,"owner_id":next.owner_id,"workflow_ref":next.workflow_ref,"project_id":next.project_id,"plan":next.plan,"role_agent_bindings":next.role_agent_bindings,"inputs":next.inputs,"user_request":next.user_request,"human_governance":next.human_governance,"status":next.status,"paused":next.paused,"parent_execution_id":next.parent_execution_id,"root_instance_id":next.root_instance_id,"cancel_requested":next.cancel_requested});
        if !next.input_origins.is_empty() {
            header["input_origins"] = json!(next.input_origins);
        }
        if let Some(grant) = &next.approval_grant {
            header["approval_grant"] = json!(grant);
        }
        let value = self.engine.store.encode_runtime_value(&header)?;
        self.witness([version(&original.header)])?;
        self.change(ResourceChange {
            resource: original.header.resource.clone(),
            value,
        })
    }
    pub fn step(&mut self, resources: &WorkflowResources, next: &mut StepExecution) -> Result<()> {
        self.engine.refresh_execution_time(resources, next)?;
        self.witness(resources.reads.versions().iter().cloned())?;
        if next.status == StepExecutionStatus::Cancelled {
            self.withdraw_superseded_requests(resources)?;
        }
        self.change(resources.changed_step(self.engine.store.as_ref(), next)?)
    }
    pub fn has_changes(&self) -> bool {
        !self.changes.is_empty()
    }
    pub(crate) fn contains_change(&self, key: &ResourceKey) -> bool {
        self.changes.contains_key(key)
    }
    pub fn clear_changes(&mut self) {
        self.order.clear();
        self.changes.clear();
        self.files = None;
    }
    pub fn object_id(&self, kind: &str) -> Result<Id> {
        stable_object_id(self.engine.store.as_ref(), &self.identity, kind)
    }
    pub fn decision(
        &mut self,
        root: &WorkflowHeaderFacts,
        execution: Option<&StepExecution>,
        operation: &str,
        reason: &str,
    ) -> Result<Id> {
        require(
            self.coordinator_origin.is_none(),
            "后台事实投影不能制造新的执行决定",
        )?;
        self.new_record(
            record(
                "workflow_decision",
                root.record.id.clone(),
                root.record.scope.clone(),
                operation.into(),
                1,
                None,
                json!(WorkflowDecision {
                    root_instance_id: root.instance.root_instance_id.clone(),
                    instance_id: root.record.id.clone(),
                    plan_revision_id: execution
                        .map(|e| e.plan_revision_id.clone())
                        .unwrap_or_else(|| root.instance.active_plan_revision_id.clone()),
                    execution_id: execution.map(|e| e.id.clone()),
                    actor: self.context.actor().clone(),
                    operation: operation.into(),
                    reason: reason.into(),
                    input_digest: execution
                        .map(|e| e.input_digest.clone())
                        .unwrap_or_default(),
                    outputs: execution.map(|e| e.outputs.clone()).unwrap_or_default()
                }),
                true,
            ),
            &format!(
                "workflow-decision:{operation}:{}",
                execution.map(|e| e.id.as_str()).unwrap_or(&root.record.id)
            ),
        )
    }
    pub fn require_no_change(&mut self, instance: &str) -> Result<()> {
        let row = one(
            self.engine.store.as_ref(),
            "workflow_change_pending",
            instance,
        )?;
        if row.value.is_some() {
            return Err(err("change_pending", "运行计划正在变更"));
        }
        self.witness([version(&row)])
    }
    pub fn prepare(mut self, fingerprint: &str, result: Value) -> Result<PreparedChangeSet> {
        // A coordinator can observe several different input fact sets while
        // the target's own revision stays unchanged. Its derived receipt and
        // event must identify that exact observation, not only the target.
        // Public commands and supplier callbacks keep their original identity.
        let mut command = self.command.clone();
        if self.coordinator_origin.is_some() {
            command.command_id = format!("{}:{fingerprint}", command.command_id);
        }
        let mut provenance = self.context.prepare_record(self.method, &command);
        if let Some(origin) = &self.coordinator_origin {
            let mut row = ConfigurationRecord::from_storage(provenance.value)?;
            row.data["origin"] = origin.clone();
            row.content_hash = content_digest(&row.refs, &row.data);
            provenance.value = row.to_storage();
        }
        self.witness([ResourceVersion {
            resource: provenance.resource.clone(),
            revision: 0,
        }])?;
        self.change(provenance)?;
        let event = ResourceKey::new(
            "event_entry",
            stable_object_id(
                self.engine.store.as_ref(),
                &command.command_id,
                "workflow-event",
            )?,
        );
        self.witness([ResourceVersion {
            resource: event.clone(),
            revision: 0,
        }])?;
        self.change(ResourceChange{resource:event,value:json!({"target":command.target.as_deref().or_else(||result["id"].as_str()).unwrap_or(&command.command_id),"kind":self.method,"detail":json!({"command_id":command.command_id,"actor":self.context.actor()}).to_string(),"time":now()})})?;
        Ok(PreparedChangeSet {
            command_id: command.command_id,
            fingerprint: fingerprint.into(),
            read_set: self.reads,
            changes: self
                .order
                .into_iter()
                .map(|resource| {
                    let value = self.changes.remove(&resource).unwrap();
                    ResourceChange { resource, value }
                })
                .collect(),
            result,
            time: now() as i64,
        })
    }
    pub(crate) fn deliver(&mut self, scope: &Scope, files: Vec<(ArtifactSeal, String)>) {
        self.files = (!files.is_empty()).then(|| (scope.clone(), files));
    }
    pub fn finish(mut self, fingerprint: &str, result: Value) -> Result<Value> {
        let engine = self.engine;
        let files = self.files.take();
        let prepared = self.prepare(fingerprint, result)?;
        let Some((scope, files)) = files else {
            return engine.store.commit_changes(&prepared).map(|r| r.result);
        };
        let borrowed = files
            .iter()
            .map(|(seal, body)| (seal.clone(), body.as_str()))
            .collect::<Vec<_>>();
        engine.seal_command_batch_changes(prepared, &borrowed, scope)
    }
}
