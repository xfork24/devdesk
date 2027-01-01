//! Once-granted platform effects. Physical observations are immutable and
//! survive rejection by the original resource-level admission conditions.
use crate::runtime_callbacks::commit_journal;
#[path = "platform_reentry.rs"]
mod reentry;
#[path = "platform_refusals.rs"]
mod refusals;
use crate::{
    concurrency::*,
    governance::{record, update_record},
    platform_facts::{PlatformAction, PlatformPlan, one, restored, settled_error},
    workflow_resources::version,
    *,
};

// Unlike a Value frozen in the intent, a mutable read cannot be recovered
// from its inputs after the original observation is lost.
fn needs_read_journal(action: &PlatformAction) -> bool {
    matches!(
        action,
        PlatformAction::DomainRead { .. }
            | PlatformAction::ProjectService { .. }
            | PlatformAction::EngineExtension {
                read_only: true,
                staged: false,
                ..
            }
    )
}

fn read_key(engine: &Engine, effect: &ConfigurationRecord) -> String {
    configuration_hash(&(
        engine.store.root(),
        engine.store.namespace(),
        &effect.scope,
        &effect.id,
        &effect.data,
    ))
}
struct PlatformCall {
    row: ConfigurationRecord,
    guard: ResourceVersion,
    request: PlatformToolRequest,
}
/// Reads something outside until it has a result, and changes nothing there.
fn only_waits(action: &PlatformAction) -> bool {
    matches!(
        action,
        PlatformAction::EngineExtension {
            read_only: true,
            staged: true,
            ..
        }
    )
}
impl PlatformCall {
    fn read(engine: &Engine, id: &str) -> Result<Self> {
        let selected = one(engine.store.as_ref(), "governance", id)?;
        let row = restored(engine, &selected)?;
        require(
            row.r#type == "platform_call"
                && row.id == row.definition_id
                && row.scope.project_id() == engine.store.project_id().as_deref(),
            "平台调用身份或作用域不符",
        )?;
        let request: PlatformToolRequest = serde_json::from_value(row.data["request"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        require(
            request.execution_id == row.id
                && row.scope.project_id() == Some(request.project_id.as_str()),
            "平台调用改变了原请求",
        )?;
        Ok(Self {
            row,
            guard: version(&selected),
            request,
        })
    }
    fn changed(&self, engine: &Engine, data: Value) -> Result<ResourceChange> {
        let mut row = self.row.clone();
        update_record(&mut row, data);
        Ok(ResourceChange {
            resource: self.guard.resource.clone(),
            value: engine.store.encode_runtime_record(&row)?,
        })
    }
    fn commit(
        &self,
        engine: &Engine,
        phase: &str,
        reads: ReadSet,
        changes: Vec<ResourceChange>,
        data: Value,
    ) -> Result<CommitOutcome> {
        let mut all = changes;
        all.push(self.changed(engine, data)?);
        engine.store.submit_changes(&PreparedChangeSet {
            command_id: format!("platform-{phase}:{}:{}", self.row.id, self.guard.revision),
            fingerprint: configuration_hash(&("platform-phase/v1", &self.guard, phase)),
            read_set: reads.merge([self.guard.clone()])?,
            changes: all,
            result: json!({"id":self.row.id}),
            time: now() as i64,
        })
    }
    fn active(&self, engine: &Engine) -> Result<(bool, bool, ReadSet)> {
        let authority = serde_json::from_value(self.row.data["workflow_authority"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let live = engine
            .store
            .workflow_tool_facts(&authority, &self.request.project_id)?;
        let mut reads = ReadSet::new(live.versions)?;
        let caller = if let Some(caller) = &self.request.caller {
            match engine.platform_caller_guards(caller) {
                Ok(r) => {
                    reads = reads.merge(r.versions().iter().cloned())?;
                    true
                }
                Err(e)
                    if matches!(
                        e.code.as_str(),
                        "invalid_params" | "tool_not_authorized" | "revision_conflict"
                    ) =>
                {
                    false
                }
                Err(e) => return Err(e),
            }
        } else {
            true
        };
        Ok((
            live.allowed && caller && self.row.data["cancel_requested"] != true,
            live.suspended,
            reads,
        ))
    }
    fn prepare(&self, engine: &Engine) -> Result<()> {
        if self.row.data["status"] != "prepared" {
            return Ok(());
        }
        let Some(_attempt) = engine.effect_in_flight.enter(&self.row.id)? else {
            return Ok(());
        };
        let _prepare = engine
            .store
            .observe_native_call(&self.row.id, "native.platform.prepare");
        let (active, suspended, live) = self.active(engine)?;
        if suspended {
            return Ok(());
        }
        if !active {
            let mut data = self.row.data.clone();
            data["status"] = json!("cancelled");
            data["error"] = json!(err("cancelled", "平台原调用资格已撤销"));
            data["remote_effect"] = json!("not_applied");
            self.commit(engine, "denied", live, vec![], data)?;
            return Ok(());
        }
        let mut plan = match engine
            .platform_preflight(&self.request, Some(&self.row.data["preflight"]))
            .and_then(|_| engine.prepare_platform_plan(&self.request))
        {
            Ok(plan) => plan,
            Err(error)
                if matches!(
                    error.code.as_str(),
                    "resource_pending" | "storage_busy" | "revision_conflict"
                ) =>
            {
                return Err(error);
            }
            Err(mut error) => {
                // No external effect has been granted or dispatched yet.
                // Preserve this trusted boundary in the workflow failure;
                // callers must not invent an unknown Docker/Git outcome for
                // a rejected input or scope check, nor automatically retry it.
                // A delivery merge can lose its target before an intent exists.
                // Preserve the extension's explicit classification in that case
                // so retry rebuilds the candidate instead of replaying the merge.
                let refresh = error.code == "stale_target"
                    && error.execution_failure.is_some_and(|d| {
                        d.kind == ExecutionFailureKind::Technical
                            && d.effect == ExecutionFailureEffect::NotApplied
                    })
                    && self.row.data["handler"]
                        .as_str()
                        .and_then(crate::handler_registry::handler_semantics)
                        .is_some_and(|s| {
                            s.reconciliation == crate::ReconciliationKind::DeliveryFinalize
                        });
                if !refresh {
                    error.execution_failure = Some(ExecutionFailureDisposition {
                        kind: ExecutionFailureKind::Business,
                        effect: ExecutionFailureEffect::NotApplied,
                    });
                }
                let mut data = self.row.data.clone();
                data["status"] = json!("failed");
                data["error"] = json!(error);
                data["issuer"] = json!("kernel_platform");
                data["remote_effect"] = json!("not_applied");
                self.commit(engine, "preflight-rejected", live, vec![], data)?;
                return Ok(());
            }
        };
        let key = ResourceKey::new("governance", format!("platform-effect:{}", self.row.id));
        let mut initial =
            plan.basis
                .merge(live.versions().iter().cloned())?
                .merge([ResourceVersion {
                    resource: key.clone(),
                    revision: 0,
                }])?;
        let mut changes = vec![];
        // The exact step version authorizes the grant. The durable receipt
        // instead keeps the original semantic authority: attaching the queued
        // tool_call_id is bookkeeping, not revocation of the running contract.
        // The header, upstream steps and business/source witnesses stay exact.
        let own_step = ResourceKey::new(
            "workflow_step",
            json!([self.request.instance_id, self.request.step_execution_id()]).to_string(),
        );
        plan.basis = ReadSet::new(
            plan.basis
                .versions()
                .iter()
                .filter(|v| {
                    v.resource != self.guard.resource
                        && v.resource != own_step
                        && !(plan.fence.is_some() && v.resource.kind == "conversation_writers")
                })
                .cloned()
                .collect(),
        )?
        .merge(live.versions().iter().cloned())?;
        if let Some(fence) = &plan.fence {
            let fence_key = ResourceKey::new("governance", &fence.id);
            initial = initial.merge([ResourceVersion {
                resource: fence_key.clone(),
                revision: 0,
            }])?;
            changes.push(ResourceChange {
                resource: fence_key.clone(),
                value: fence.to_storage(),
            });
            plan.basis = plan.basis.merge([ResourceVersion {
                resource: fence_key,
                revision: 1,
            }])?;
        }
        if let Some(permit) = &plan.permit {
            let mut row = record(
                "workflow_action_permit",
                self.row.id.clone(),
                self.row.scope.clone(),
                "冻结候选接纳许可".into(),
                1,
                None,
                json!(permit),
                true,
            );
            row.id = format!("platform-permit:{}", self.row.id);
            let k = ResourceKey::new("governance", &row.id);
            initial = initial.merge([ResourceVersion {
                resource: k.clone(),
                revision: 0,
            }])?;
            changes.push(ResourceChange {
                resource: k,
                value: row.to_storage(),
            });
        }
        let mut effect = record(
            "platform_effect_intent",
            self.row.id.clone(),
            self.row.scope.clone(),
            "平台外部操作原始意图".into(),
            1,
            None,
            json!({"status":"granted","call_version":{"resource":self.guard.resource,"revision":self.guard.revision+1},"request_digest":configuration_hash(&self.request),"plan":plan,"controls":self.controls(engine)?,"issuer":"kernel_platform"}),
            true,
        );
        if let Some(key) = self.local_computation_key(engine, &plan) {
            effect.data["local_computation"] = json!(key);
            effect.content_hash = content_digest(&effect.refs, &effect.data);
        }
        effect.id = key.id.clone();
        changes.push(ResourceChange {
            resource: key,
            value: engine.store.encode_runtime_record(&effect)?,
        });
        let mut data = self.row.data.clone();
        data["status"] = json!("running");
        data["effect_id"] = json!(effect.id);
        data["started"] = json!(now());
        if self
            .commit(engine, "grant", initial, changes, data)?
            .applied
            && !matches!(
                &plan.action,
                PlatformAction::EngineExtension { staged: true, .. }
            )
        {
            let journal_read = needs_read_journal(&plan.action);
            // A transient post-grant lookup must not strand an unrepeatable
            // read. Keep the original pre-execution lookup for writes.
            let running = if journal_read {
                None
            } else {
                Some(Self::read(engine, &self.row.id)?)
            };
            let outcome = {
                let _external = engine
                    .store
                    .observe_native_call(&self.row.id, "native.platform.external");
                // Every contract that guards this operation has to allow it first.
                match plan.domain_checks.iter().try_for_each(|check| {
                    engine.verify_domain_operation(&effect, &self.request.project_id, check)
                }) {
                    Ok(()) => engine.perform_platform_action(&effect, &plan.action, true, true),
                    Err(error) => crate::EnginePlatformOutcome {
                        phase: "result",
                        result: Err(error),
                    },
                }
            };
            let observed = engine.journal_platform_result(
                &effect,
                outcome.phase,
                &outcome.result,
                outcome.phase == "result" && journal_read,
            )?;
            if outcome.phase == "result" {
                let running = match running {
                    Some(call) => call,
                    None => Self::read(engine, &self.row.id)?,
                };
                running.receive(engine, &effect, &plan, &observed, &outcome.result)?;
            }
        }
        Ok(())
    }
    fn receive(
        &self,
        engine: &Engine,
        effect: &ConfigurationRecord,
        plan: &PlatformPlan,
        observation: &ResourceVersion,
        result: &Result<Option<Value>>,
    ) -> Result<()> {
        if matches!(result, Ok(None)) {
            return Ok(());
        }
        let _admission = engine
            .store
            .observe_native_call(&self.row.id, "native.platform.admission");
        let expected: ResourceVersion = serde_json::from_value(effect.data["call_version"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        require(
            effect.definition_id == self.row.id
                && self.row.data["effect_id"] == effect.id
                && effect.data["request_digest"] == configuration_hash(&self.request),
            "平台结果不能替换原调用或原始请求",
        )?;
        // A wait that was stopped changed nothing outside and has nothing left to check. It ends
        // as cancelled, whatever moved meanwhile and whatever it might have read.
        let stopped = only_waits(&plan.action)
            && (self.row.data["cancel_requested"] == true
                || matches!(result, Err(error) if error.code == "cancelled"));
        let cancelled = Err(err("cancelled", "流程已停止，不再等待外部结果"));
        let result = if stopped { &cancelled } else { result };
        if !stopped && self.guard != expected {
            return self.rejected(
                engine,
                effect,
                observation,
                &err("revision_conflict", "平台原始接纳版本已变化"),
            );
        }
        let mut data = self.row.data.clone();
        let mut changes = vec![];
        let not_applied = result.as_ref().err().is_some_and(|error| {
            error
                .execution_failure
                .is_some_and(|d| d.effect == ExecutionFailureEffect::NotApplied)
        });
        match result {
            Ok(Some(receipt)) => {
                let validation = engine
                    .validate_platform_result(&plan.action, receipt)
                    .and_then(|_| {
                        engine
                            .tool_executor
                            .as_ref()
                            .ok_or_else(|| err("unsupported", "缺少输出校验器"))?
                            .validate_arguments(&self.request.definition.output_schema, receipt)
                    });
                if let Err(error) = validation {
                    return self.rejected(
                        engine,
                        effect,
                        observation,
                        &err("receipt_rejected", error.to_string()),
                    );
                }
                changes.extend(plan.changes.clone());
                if let PlatformAction::EngineExtension {
                    extension_id,
                    handler,
                    plan: action_plan,
                    ..
                } = &plan.action
                    && let Some(ext) = crate::engine_extension_by_id(extension_id)
                {
                    changes.extend(ext.on_platform_result_admitted(
                        engine,
                        effect,
                        handler,
                        action_plan,
                        observation,
                        receipt,
                    )?);
                }
                if let Some(head) = &plan.head {
                    let mut next = head
                        .value
                        .clone()
                        .ok_or_else(|| err("not_found", "原代码头缺失"))?;
                    next["data"]["revision"] = json!(text(receipt, "revision")?);
                    next["revision"] = json!(head.revision + 1);
                    changes.push(ResourceChange {
                        resource: head.resource.clone(),
                        value: next,
                    });
                }
                data["status"] = json!("succeeded");
                data["receipt"] = receipt.clone();
                data["receipt_digest"] = json!(configuration_hash(receipt));
                data["remote_effect"] = json!("applied");
            }
            Err(error) => {
                let read_only = matches!(
                    &plan.action,
                    PlatformAction::Value(_)
                        | PlatformAction::DomainRead { .. }
                        | PlatformAction::EngineExtension {
                            read_only: true,
                            ..
                        }
                );
                let read_only = read_only
                    || matches!(&plan.action, PlatformAction::ProjectService {request} if request.read_only_call());
                let physical_unknown = !read_only && !not_applied;
                data["status"] = json!(
                    if physical_unknown || error.code == "needs_reconciliation" {
                        "needs_reconciliation"
                    } else if error.code == "cancelled" {
                        "cancelled"
                    } else {
                        "failed"
                    }
                );
                data["remote_effect"] = json!(if not_applied || read_only {
                    "not_applied"
                } else {
                    "unknown"
                });
                data["error"] = json!(settled_error(error.clone(), &data["remote_effect"]));
            }
            _ => unreachable!(),
        }
        // A known failed read never held a physical writer. Mutating effects
        // retain their fence until there is a positive physical completion.
        if (result.is_ok() || not_applied)
            && let Some(fence) = &plan.fence
        {
            let mut closed = fence.clone();
            let mut d = closed.data.clone();
            d["status"] = json!("closed");
            d["observation_id"] = json!(observation.resource.id);
            update_record(&mut closed, d);
            changes.push(ResourceChange {
                resource: ResourceKey::new("governance", &closed.id),
                value: closed.to_storage(),
            });
        }
        data["observation_id"] = json!(observation.resource.id);
        data["finished"] = json!(now());
        // A proven rejected external attempt changes only its own call/fence.
        // The target moving is the expected cause of rejection, not a reason
        // to hide that negative observation behind a stale-head conflict.
        let basis = if stopped {
            ReadSet::new(vec![])?
        } else if not_applied {
            ReadSet::new(
                plan.basis
                    .versions()
                    .iter()
                    .filter(|v| plan.head.as_ref().is_none_or(|h| v.resource != h.resource))
                    .cloned()
                    .collect(),
            )?
        } else {
            plan.basis.clone()
        };
        let reads = basis.merge([
            ResourceVersion {
                resource: ResourceKey::new("governance", &effect.id),
                revision: effect.revision,
            },
            observation.clone(),
        ])?;
        let mut reads = reads;
        for attempt in 1.. {
            let error = match self.commit(
                engine,
                "admit",
                reads.clone(),
                changes.clone(),
                data.clone(),
            ) {
                Ok(_) => return Ok(()),
                Err(error) if error.code == "revision_conflict" => error,
                Err(error) => return Err(error),
            };
            // What a read found while it waited does not depend on a pause. The step, its input
            // and its plan are still checked below.
            if !only_waits(&plan.action) && effect.data["controls"] != self.controls(engine)? {
                let mut error = error;
                error.message = format!(
                    "工具执行期间流程被暂停、恢复或改了计划，结果等待核对。{}",
                    error.message
                );
                return self.rejected(engine, effect, observation, &error);
            }
            match self.still_entitled(engine, &reads, &error, only_waits(&plan.action))? {
                Some(current) if attempt < crate::workflow_controls::ATTEMPTS => reads = current,
                _ => return self.rejected(engine, effect, observation, &error),
            }
        }
        unreachable!("the final attempt returns")
    }
    /// How often the run and every run above it was paused, resumed or replanned. A step
    /// that moves on does not count here.
    fn controls(&self, engine: &Engine) -> Result<Value> {
        let instances: Vec<Id> =
            serde_json::from_value(self.row.data["workflow_authority"]["instances"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        let keys = instances
            .iter()
            .map(|id| ResourceKey::new("workflow_header", id))
            .collect::<Vec<_>>();
        let rows = engine.store.read_resources(&keys)?;
        Ok(rows
            .iter()
            .map(|row| {
                let version = row.value.as_ref().map(|v| v["control_version"].clone());
                (row.resource.id.clone(), json!(version))
            })
            .collect::<serde_json::Map<_, _>>()
            .into())
    }
    /// The basis on the current workflow header, when only that moved while the effect ran:
    /// a step beside this one advanced the workflow. The step, its input, its contract, its
    /// plan and everything above it are checked again as they are now. Any other change since
    /// the effect was granted keeps the result out. A wait also outlasts a pause, which moves
    /// the authority of the run.
    fn still_entitled(
        &self,
        engine: &Engine,
        reads: &ReadSet,
        conflict: &devdesk_domain::Error,
        waits: bool,
    ) -> Result<Option<ReadSet>> {
        let authority: crate::tool_calls::WorkflowToolAuthority =
            serde_json::from_value(self.row.data["workflow_authority"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        let moved = conflict
            .context
            .iter()
            .find(|context| context.operation == "verify_read_set")
            .map(|context| &context.details["resource"]);
        let may_move =
            |kind: &str| kind == "workflow_header" || waits && kind == "workflow_run_authority";
        let Some(moved) = moved.filter(|resource| {
            resource["kind"].as_str().is_some_and(may_move)
                && authority.instances.iter().any(|id| resource["id"] == **id)
        }) else {
            return Ok(None);
        };
        let (active, suspended, live) = self.active(engine)?;
        let instance = text(moved, "id")?;
        let now = crate::workflow_commits::WorkflowHeaderFacts::read(engine, &instance)?;
        let own = authority.instances.first() == Some(&instance);
        if !active
            || suspended
            || (own && now.instance.active_plan_revision_id != authority.plan_revision_id)
        {
            return Ok(None);
        }
        let current = live
            .versions()
            .iter()
            .filter(|v| may_move(&v.resource.kind))
            .cloned()
            .chain([version(&now.header)])
            .collect::<Vec<_>>();
        // Everything else, the step included, is still compared with what the grant read.
        let kept = reads
            .versions()
            .iter()
            .filter(|v| current.iter().all(|c| c.resource != v.resource))
            .cloned()
            .collect();
        ReadSet::new(kept)?.merge(current).map(Some)
    }
    fn rejected(
        &self,
        engine: &Engine,
        effect: &ConfigurationRecord,
        observed: &ResourceVersion,
        error: &devdesk_domain::Error,
    ) -> Result<()> {
        let key = ResourceKey::new(
            "governance",
            format!(
                "platform-rejected:{}",
                configuration_hash(&(&effect.id, &observed.resource.id, error))
            ),
        );
        let mut row = record(
            "platform_receipt_rejection",
            self.row.id.clone(),
            self.row.scope.clone(),
            "保留原始平台结果冲突".into(),
            1,
            None,
            json!({"effect_id":effect.id,"observation_id":observed.resource.id,"original_call_version":effect.data["call_version"],"error":error,"issuer":"kernel_platform"}),
            true,
        );
        row.id = key.id.clone();
        engine.store.commit_changes(&PreparedChangeSet {
            command_id: format!("platform-rejected:{}", row.id),
            fingerprint: configuration_hash(&row.data),
            read_set: ReadSet::new(vec![
                observed.clone(),
                ResourceVersion {
                    resource: key.clone(),
                    revision: 0,
                },
            ])?,
            changes: vec![ResourceChange {
                resource: key,
                value: row.to_storage(),
            }],
            result: json!({"id":row.id}),
            time: now() as i64,
        })?;
        let current = Self::read(engine, &self.row.id)?;
        if current.row.data["status"] == "running" && current.row.data["effect_id"] == effect.id {
            let mut data = current.row.data.clone();
            data["status"] = json!("needs_reconciliation");
            data["error"] = json!(if error.code == "receipt_rejected" {
                error.clone()
            } else {
                err(
                    "receipt_conflict",
                    format!(
                        "外部结果已保存，但执行期间依据已变化（{}），没有接纳；保留原请求等待核对",
                        error.message
                    ),
                )
            });
            data["observation_id"] = json!(observed.resource.id);
            data["remote_effect"] = json!("unknown");
            current.commit(
                engine,
                "conflict-project",
                ReadSet::new(vec![observed.clone()])?,
                vec![],
                data,
            )?;
        }
        Ok(())
    }
    fn recover(&self, engine: &Engine) -> Result<()> {
        if self.row.data["status"] != "running" {
            return Ok(());
        }
        if engine.effect_in_flight.contains(&self.row.id)? {
            return Ok(());
        }
        let selected = one(
            engine.store.as_ref(),
            "governance",
            &text(&self.row.data, "effect_id")?,
        )?;
        let effect = restored(engine, &selected)?;
        let plan: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        require(
            effect.r#type == "platform_effect_intent"
                && effect.immutable
                && effect.definition_id == self.row.id,
            "平台原始执行意图不符",
        )?;
        let local_attempt = if effect.data.get("local_computation").is_some() {
            let Some(guard) = engine.effect_in_flight.enter(&self.row.id)? else {
                return Ok(());
            };
            Some(guard)
        } else {
            None
        };
        if needs_read_journal(&plan.action) {
            engine
                .pending_journals
                .flush(engine, read_key(engine, &effect))?;
        }
        if let Some((observation, result)) = engine.platform_observed(&effect, "result")? {
            return self.receive(engine, &effect, &plan, &observation, &result);
        }
        // Every contract that guards this operation has to allow it before the operation runs.
        let verified = plan.domain_checks.iter().try_for_each(|check| {
            engine.verify_domain_operation(&effect, &self.request.project_id, check)
        });
        let result = match verified {
            Ok(()) if local_attempt.is_some() => {
                self.resume_local_computation(engine, &effect, &plan)
            }
            Ok(()) => {
                let active = if matches!(&plan.action, PlatformAction::EngineExtension { .. }) {
                    let (active, suspended, _) = self.active(engine)?;
                    // A pause leaves a wait as it is. The step itself can still be stopped then.
                    if suspended
                        && only_waits(&plan.action)
                        && self.row.data["cancel_requested"] != true
                    {
                        return Ok(());
                    }
                    active
                } else {
                    true
                };
                let performed = engine
                    .perform_platform_action(&effect, &plan.action, false, active)
                    .result;
                if matches!(
                    &plan.action,
                    PlatformAction::EngineExtension { staged: true, .. }
                ) && let Err(error) = &performed
                    && error.is(ErrorCode::StorageBusy)
                {
                    // Staged handlers recover their original sub-operation
                    // grants. Local contention must not turn that same
                    // effect into a failed business attempt or authorize a
                    // new write in a replacement execution.
                    return Err(error.clone());
                }
                performed
            }
            Err(error) => Err(error),
        };
        if matches!(&result, Ok(None)) {
            return Ok(());
        }
        let observed = engine.platform_observe(&effect, "result", &result)?;
        self.receive(engine, &effect, &plan, &observed, &result)
    }
}
impl Engine {
    /// The durable call already exists. This fast path uses the same once-only
    /// grant and observation admission as the ordinary scheduler.
    pub fn drive_ready_native_platform_tool(&self, id: &str) -> Result<()> {
        let call = PlatformCall::read(self, id)?;
        require(
            call.request.caller.is_some(),
            "即时平台推进需要原生调用来源",
        )?;
        call.prepare(self)?;
        PlatformCall::read(self, id)?.recover(self)?;
        self.reply_native_platform_calls()
    }
    pub fn platform_observe(
        &self,
        effect: &ConfigurationRecord,
        phase: &str,
        result: &Result<Option<Value>>,
    ) -> Result<ResourceVersion> {
        self.journal_platform_result(effect, phase, result, false)
    }
    fn journal_platform_result(
        &self,
        effect: &ConfigurationRecord,
        phase: &str,
        result: &Result<Option<Value>>,
        retain_read: bool,
    ) -> Result<ResourceVersion> {
        let digest = configuration_hash(&("platform-observation/v1", &effect.id, phase, result));
        let key = ResourceKey::new("governance", format!("platform-observation:{digest}"));
        let mut row = record(
            "platform_effect_observation",
            effect.id.clone(),
            effect.scope.clone(),
            phase.into(),
            1,
            None,
            json!({"phase":phase,"effect_id":effect.id,"effect_digest":configuration_hash(&effect.data),"result":result,"issuer":"kernel_platform"}),
            true,
        );
        row.id = key.id.clone();
        let prepared = PreparedChangeSet {
            command_id: format!("platform-observe:{digest}"),
            fingerprint: digest,
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: key.clone(),
                revision: 0,
            }])?,
            changes: vec![ResourceChange {
                resource: key.clone(),
                value: row.to_storage(),
            }],
            result: json!({"id":row.id}),
            time: now() as i64,
        };
        // The physical result has already been observed. Retry only this exact
        // immutable journal, without re-reading or re-executing the operation.
        let receipt = match commit_journal(self, &prepared) {
            Err(error) if retain_read && error.is(ErrorCode::StorageBusy) => {
                self.pending_journals
                    .retain(read_key(self, effect), prepared, None)?;
                return Err(error);
            }
            result => result?,
        };
        receipt
            .versions
            .into_iter()
            .find(|v| v.resource == key)
            .ok_or_else(|| err("storage", "平台观察缺少原始版本"))
    }
    pub fn platform_observed(
        &self,
        effect: &ConfigurationRecord,
        phase: &str,
    ) -> Result<Option<(ResourceVersion, Result<Option<Value>>)>> {
        let selected = one(
            self.store.as_ref(),
            "platform_observation_head",
            &json!([effect.id, phase]).to_string(),
        )?;
        let Some(raw) = &selected.value else {
            return Ok(None);
        };
        let row = ConfigurationRecord::from_storage(raw.clone())?;
        require(
            row.r#type == "platform_effect_observation"
                && row.immutable
                && row.definition_id == effect.id
                && row.data["effect_digest"] == configuration_hash(&effect.data)
                && row.data["phase"] == phase,
            "平台观察不能替换原执行意图",
        )?;
        let result = serde_json::from_value(row.data["result"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        Ok(Some((
            ResourceVersion {
                resource: ResourceKey::new("governance", row.id),
                revision: row.revision,
            },
            result,
        )))
    }
    pub(crate) fn perform_platform_action(
        &self,
        effect: &ConfigurationRecord,
        action: &PlatformAction,
        fresh: bool,
        active: bool,
    ) -> crate::EnginePlatformOutcome {
        let terminal = |result| crate::EnginePlatformOutcome {
            phase: "result",
            result,
        };
        match action {
            PlatformAction::ProjectService { request } => terminal(if !fresh || !active {
                Err(err("needs_reconciliation", "项目服务需核对原调用回执"))
            } else {
                self.domain_reader
                    .as_ref()
                    .ok_or_else(|| err("domain_inactive", "项目服务未启用"))
                    .and_then(|port| {
                        port.project_service(self, request)
                            .map(Some)
                            .map_err(|error| self.proven_refusal(request, error))
                    })
            }),
            PlatformAction::DomainRead {
                project,
                handler,
                input,
            } => terminal(if !fresh {
                Err(err("needs_reconciliation", "领域读取缺少原观察"))
            } else {
                self.domain_reader
                    .as_ref()
                    .ok_or_else(|| err("domain_inactive", "领域运行端未启用"))
                    .and_then(|reader| reader.read(project, handler, input.clone()).map(Some))
            }),
            PlatformAction::Value(value) => terminal(if fresh {
                Ok(Some(value.clone()))
            } else {
                Err(err(
                    "needs_reconciliation",
                    "原读取已获一次执行资格但没有观察，保留核对",
                ))
            }),
            PlatformAction::EngineExtension {
                extension_id,
                handler,
                plan,
                ..
            } => {
                let Some(ext) = crate::engine_extension_by_id(extension_id) else {
                    return terminal(Err(err(
                        "extension_unavailable",
                        format!("平台工具处理器 {handler} 所属引擎扩展 {extension_id} 未注册"),
                    )));
                };
                match ext.execute_platform_action(self, effect, handler, plan, fresh, active) {
                    Ok(Some(outcome)) => outcome,
                    Ok(None) => terminal(Err(err(
                        "unsupported",
                        format!("引擎扩展 {extension_id} 未处理平台动作 {handler}"),
                    ))),
                    Err(error) => terminal(Err(error)),
                }
            }
            PlatformAction::Extension {
                extension_id,
                extension_revision,
                handler,
                request,
                plan,
            } => terminal((|| {
                let unavailable = || {
                    let error = err(
                        "extension_unavailable",
                        format!("平台工具处理器 {handler} 的原扩展版本不可用"),
                    );
                    if fresh {
                        error.technical_not_applied()
                    } else {
                        error
                    }
                };
                let ext = crate::extension_for_handler(handler).ok_or_else(unavailable)?;
                if ext.id() != extension_id
                    || extension_revision
                        .as_deref()
                        .is_some_and(|revision| ext.execution_revision() != Some(revision))
                {
                    return Err(unavailable());
                }
                let ctx = crate::ExtensionContext {
                    materials: Some(self),
                    store: self.store.as_ref(),
                    artifacts: self.artifacts.as_ref(),
                    domain_reader: self.domain_reader.as_deref(),
                    project_id: Some(&request.project_id),
                    host_root: None,
                };
                if fresh {
                    match ext.execute_tool(&ctx, request, plan)? {
                        crate::ExtensionToolResult::Completed(value) => Ok(Some(value)),
                        crate::ExtensionToolResult::Pending => Ok(None),
                    }
                } else {
                    let verdict = crate::effect_reconciliation::from_extension_outcome(
                        ext.reconcile_tool(&ctx, request, plan)?,
                    );
                    crate::effect_reconciliation::verdict_to_platform_result(verdict)
                }
            })()),
        }
    }
    pub(crate) fn validate_platform_result(
        &self,
        action: &PlatformAction,
        result: &Value,
    ) -> Result<()> {
        if let PlatformAction::EngineExtension {
            extension_id,
            handler,
            plan,
            ..
        } = action
            && let Some(ext) = crate::engine_extension_by_id(extension_id)
        {
            ext.validate_platform_result(self, handler, plan, result)?;
        }
        Ok(())
    }
    pub(crate) fn stop_owned_platform_tests(&self) -> Result<()> {
        for status in ["prepared", "running", "needs_reconciliation"] {
            let mut after = None;
            loop {
                let page =
                    self.store
                        .runtime_record_page("platform_call", status, after.as_deref())?;
                for id in page.ids {
                    let call = PlatformCall::read(self, &id)?;
                    let effect = call.row.data["effect_id"]
                        .as_str()
                        .map(|id| one(self.store.as_ref(), "governance", id))
                        .transpose()?;
                    if let Some(effect) = effect
                        && effect.value.is_some()
                    {
                        let effect = restored(self, &effect)?;
                        let plan: PlatformPlan =
                            serde_json::from_value(effect.data["plan"].clone())
                                .map_err(|e| err("storage", e.to_string()))?;
                        if let PlatformAction::EngineExtension {
                            extension_id,
                            handler,
                            plan: action_plan,
                            ..
                        } = &plan.action
                            && let Some(ext) = crate::engine_extension_by_id(extension_id)
                        {
                            ext.stop_platform_action(self, &effect, handler, action_plan)?;
                        }
                    }
                }
                match page.next_after {
                    Some(next) => after = Some(next),
                    None => break,
                }
            }
        }
        crate::stop_engine_extensions(self)?;
        crate::drive_engine_platform_cleanup(self)
    }
    pub fn drive_platform_tools(&self) -> Result<()> {
        if matches!(
            self.store.namespace(),
            crate::concurrency::StoreNamespace::Engineering { .. }
        ) {
            self.deliver_agent_messages()?;
        }
        self.drive_agent_context_calls()?;
        crate::drive_engine_platform_cleanup(self)?;
        let started = std::time::Instant::now();
        let mut visited = 0;
        let start = {
            let mut cursors = self.runtime_callback_cursors.lock();
            let start = cursors
                .get("platform-phase")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0)
                % 2;
            cursors.insert("platform-phase".into(), ((start + 1) % 2).to_string());
            start
        };
        'calls: for status in ["prepared", "running"]
            .into_iter()
            .cycle()
            .skip(start)
            .take(2)
        {
            for selected in self.pending_runtime_records("platform_call", status)? {
                if visited > 0 && started.elapsed() >= std::time::Duration::from_millis(25) {
                    break 'calls;
                }
                visited += 1;
                let work = (|| -> Result<()> {
                    let call = PlatformCall::read(self, &selected.resource.id)?;
                    call.prepare(self)?;
                    PlatformCall::read(self, &selected.resource.id)?.recover(self)
                })();
                if let Err(error) = work
                    && !matches!(
                        error.code.as_str(),
                        "revision_conflict"
                            | "storage_busy"
                            | "resource_pending"
                            | "workflow_tool_suspended"
                    )
                {
                    return Err(error);
                }
            }
        }
        self.reply_native_platform_calls()?;
        crate::drive_engine_platform_cleanup(self)
    }
}
