//! Durable intent -> external receipt -> domain projection. Provider I/O never runs in a transaction.
use crate::*;
use crate::{ports::RuntimeQueueStore, runtime_callbacks::RuntimeCursor, tool_calls::ToolCallPage};
use ports::{ConversationObservation as Obs, ProviderTerminal};

#[derive(Default)]
pub(crate) struct SessionSchedule {
    active: RuntimeCursor<Option<Id>>,
    queued: RuntimeCursor<Option<Id>>,
    admissions: RuntimeCursor<Admissions>,
}

// Offer one slot to each class in turn. Within a class rotate roles and
// preserve enqueue order. An unavailable class lends its next slot. Each
// candidate leaves this bounded page before trying to open it, including errors.
#[derive(Default)]
struct Admissions {
    turns: Vec<ports::QueuedConversation>,
    role: [Id; 2],
    next_trial: bool,
}

impl Admissions {
    fn next(&mut self, limit: usize) -> Option<(Id, Value)> {
        let oldest = self.turns.first()?.id.clone();
        let pending = self.turns.len();
        let index = self
            .turns
            .iter()
            .enumerate()
            .min_by_key(|(_, turn)| {
                (
                    turn.improvement != self.next_trial,
                    turn.role <= self.role[turn.improvement as usize],
                    &turn.role,
                )
            })?
            .0;
        let item = self.turns.remove(index);
        let foreground = if self.next_trial {
            limit / 2
        } else {
            limit.div_ceil(2)
        };
        let borrowed = self.next_trial != item.improvement;
        self.next_trial = !item.improvement;
        self.role[item.improvement as usize] = item.role.clone();
        Some((
            item.id,
            json!({"role":item.role,"improvement":item.improvement,"borrowed":borrowed,
            "window_pending":pending,"oldest_in_window":oldest,
            "foreground_slots":foreground,"improvement_slots":limit-foreground}),
        ))
    }
}
/// Only the model's own output proves that the provider accepts requests again.
fn answered(observation: &Obs) -> bool {
    match observation {
        Obs::ToolCall { .. } => true,
        Obs::Message { kind, .. } => matches!(
            kind,
            ConversationEventKind::Assistant
                | ConversationEventKind::Reasoning
                | ConversationEventKind::Tool
                | ConversationEventKind::Usage
        ),
        Obs::Terminal { outcome, .. } => *outcome == ProviderTerminal::Completed,
        _ => false,
    }
}
impl SessionSchedule {
    fn page(&self, store: &dyn RuntimeQueueStore, queued: bool) -> Result<ToolCallPage> {
        let cursor = if queued { &self.queued } else { &self.active };
        let after = cursor.lock().clone();
        let page = store.conversation_page(queued, after.as_deref())?;
        if page.ids.is_empty() && after.is_some() {
            return store.conversation_page(queued, None);
        }
        Ok(page)
    }
}
/// Whether a batch holds nothing but pieces of messages that are still being written.
fn only_text_on_its_way(observations: &[Obs]) -> bool {
    !observations.is_empty()
        && observations.iter().all(|observation| {
            matches!(
                observation,
                Obs::Message {
                    mode: devdesk_domain::MessageMode::Delta,
                    ..
                }
            )
        })
}

impl Engine {
    pub fn conversation_running(&self) -> Result<usize> {
        self.store.active_conversation_count()
    }
    pub fn tick_conversations(&self, limit: usize) -> Result<()> {
        self.tick_conversations_with_stop(limit, &|| false)
    }
    pub(crate) fn tick_conversations_with_stop(
        &self,
        limit: usize,
        should_stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        if should_stop() {
            return Ok(());
        }
        if !matches!(
            self.store.namespace(),
            crate::concurrency::StoreNamespace::Engineering { .. }
        ) {
            return Ok(());
        }
        self.drive_conversation_captures()?;
        self.resume_interaction_replies()?;
        self.resume_worker_cleanups()?;
        self.resume_sealed_commands()?;
        self.journal_buffered_provider_polls()?;
        self.resume_provider_polls()?;
        self.drive_provider_tool_intents()?;
        let page = self.session_schedule.page(self.store.as_ref(), false)?;
        let started = std::time::Instant::now();
        let mut visited = 0;
        let mut last = None;
        for tid in &page.ids {
            if should_stop()
                || (visited > 0 && started.elapsed() >= std::time::Duration::from_millis(25))
            {
                break;
            }
            visited += 1;
            last = Some(tid.clone());
            // Advance the scan before work so one unresolved worker does
            // not repeatedly occupy the head of this project's active page.
            *self.session_schedule.active.lock() = last.clone();
            let Some(facts) = self.store.conversation_runtime_facts(tid)? else {
                continue;
            };
            if facts.turn.status == TurnStatus::NeedsReconciliation {
                // Stopping the executor and ending the turn are two commits. When the second one
                // failed, nothing is left to stop, but the turn still needs its end: without it
                // the step can never be reconciled.
                let end_missing = facts.stopped_without_end && !self.stop_still_settling(&facts)?;
                if facts.turn.cancel_requested
                    || end_missing
                    || facts.workers.iter().any(|w| !w.writer_revoked)
                {
                    self.finish_conversation(
                        &facts.session,
                        tid,
                        facts.turn.revision,
                        if facts.turn.cancel_requested {
                            TurnStatus::Cancelled
                        } else {
                            TurnStatus::NeedsReconciliation
                        },
                        if facts.turn.cancel_requested {
                            "cancelled_after_reconciliation"
                        } else {
                            "recovery_stopped_writer_outcome_unknown"
                        },
                        true,
                    )?;
                }
                continue;
            }
            let mut cancellation = facts.turn.cancel_requested.then_some("user_cancelled");
            if cancellation.is_none()
                && let Err(e) = self.peer_delivery_guard(&facts.turn)
            {
                if e.code == "session_busy" {
                    continue;
                }
                if e.code != "agent_delivery_stopped" {
                    return Err(e);
                }
                cancellation = Some("agent_delivery_stopped");
            }
            if let Some(reason) = cancellation {
                self.finish_conversation(
                    &facts.session,
                    tid,
                    facts.turn.revision,
                    TurnStatus::Cancelled,
                    reason,
                    true,
                )?;
                continue;
            }
            if facts.turn.status == TurnStatus::Dispatching && facts.worker_active {
                if let Some(authority) = &facts.authority
                    && authority.live(self, &facts.session)?.is_none()
                {
                    continue;
                }
                let source = self.store.conversation_start_source(tid)?;
                if source.session.revision != facts.session.revision
                    || source.turn.revision != facts.turn.revision
                {
                    return Err(err("revision_conflict", "恢复准备不能替换原轮询版本"));
                }
                if self.resume_conversation_dispatch(&source)? {
                    continue;
                }
            }
            // A saved terminal observation may already have stopped its worker
            // while its local commit waits. Recover that handoff before treating
            // the stopped worker as an unknown provider outcome.
            let pending = self
                .store
                .read_resources(&[crate::concurrency::ResourceKey::new(
                    "provider_turn_pending",
                    tid,
                )])?;
            if pending.first().is_some_and(|r| r.value.is_some()) {
                continue;
            }
            if !facts.worker_active {
                let exports = self
                    .store
                    .read_resources(&[crate::concurrency::ResourceKey::new(
                        "session_protocol_exports",
                        &facts.session.id,
                    )])?
                    .remove(0);
                if exports.value.as_ref().is_some_and(|v| v["pending"] == true) {
                    continue;
                }
                self.unknown_conversation(
                    &facts.session,
                    tid,
                    facts.turn.revision,
                    "original_worker_stopped_or_stop_pending",
                )?;
                continue;
            }
            if self.provider_poll_buffered(tid)? {
                // Do not consume a second batch while the first still awaits
                // its original durable journal. Cancellation above stays live.
                continue;
            }
            let mut poll = self.prepare_provider_poll(facts)?;
            let mut local_observation_safe = true;
            let mut observed_batch = None;
            let work = (|| -> Result<()> {
                for interaction in self.store.conversation_answers_pending(tid)? {
                    self.deliver_interaction_answer(&poll, &interaction)?;
                }
                observed_batch = Some(self.harness.poll_session(&poll.session));
                let observed = observed_batch.as_ref().unwrap();
                local_observation_safe = observed.as_ref().is_ok_and(Vec::is_empty);
                // Text on its way is written once, with its events. The finished message brings
                // all of it again, so there is nothing to hand over after a restart.
                if !observed.as_deref().is_ok_and(only_text_on_its_way) {
                    self.journal_provider_poll(&mut poll, observed)?;
                }
                local_observation_safe |= observed.is_ok() && poll.journal.is_some();
                self.apply_provider_observations(
                    &mut poll,
                    observed.as_ref().map_err(Clone::clone)?,
                )?;
                self.settle_provider_poll(&poll, "completed", None)
            })();
            if let Err(mut error) = work {
                // A batch written without a handoff is written whole.
                let written = poll.journal.is_some() || poll.batch > 0;
                if ((error.code == "workflow_tool_suspended"
                    || crate::provider_tools::moved_beside_the_batch(&error))
                    && written)
                    || error.code == "worker_log_unavailable"
                    || (error.is(ErrorCode::StorageBusy) && (local_observation_safe || written))
                {
                    // A pause can land after poll but before tool admission.
                    // Keep the literal batch for resume_provider_polls. The
                    // pending-turn fence prevents polling this worker twice.
                    // Empty polls changed no provider fact. Nonempty positive
                    // polls have their original durable handoff for recovery.
                    continue;
                }
                if error.is(ErrorCode::StorageBusy)
                    && let Some(observed) = observed_batch.as_ref().filter(|batch| batch.is_ok())
                {
                    match self.retain_provider_poll(&poll, observed) {
                        Ok(()) => continue,
                        Err(buffer_error) => error = buffer_error,
                    }
                }
                self.record_conversation_failure(&poll.session, tid, &error)?;
                if error.is(ErrorCode::RevisionConflict) || error.code == "invalid_scope" {
                    return Err(error);
                }
                if ["provider_timeout", "provider_stalled", "provider_rejected"]
                    .contains(&error.code.as_str())
                    || error.execution_failure.is_some_and(|f| {
                        f.kind == ExecutionFailureKind::Technical
                            && f.effect == ExecutionFailureEffect::NotApplied
                    })
                {
                    self.finish_conversation_guarded(
                        &poll.session,
                        tid,
                        TurnStatus::Failed,
                        &error.code,
                        true,
                        poll.guards()?,
                    )?;
                } else {
                    self.unknown_conversation(&poll.session, tid, poll.turn.revision, &error.code)?;
                }
            }
        }
        *self.session_schedule.active.lock() = if visited < page.ids.len() {
            last
        } else {
            page.next_after
        };
        let mut available = limit.saturating_sub(self.conversation_running()?);
        if available == 0 {
            return Ok(());
        }
        if self.session_schedule.admissions.lock().turns.is_empty() {
            let page = self.session_schedule.page(self.store.as_ref(), true)?;
            if page.ids.is_empty() {
                *self.session_schedule.queued.lock() = None;
                return Ok(());
            }
            let turns = self.store.queued_conversations(&page.ids)?;
            *self.session_schedule.queued.lock() = page.next_after;
            self.session_schedule.admissions.lock().turns = turns;
        }
        let started = std::time::Instant::now();
        while !should_stop() && available > 0 {
            let Some((tid, queue)) = self.session_schedule.admissions.lock().next(limit) else {
                break;
            };
            let source = match self.store.conversation_start_source(&tid) {
                Ok(s) => s,
                Err(e) if e.code == "not_found" => continue,
                Err(e) => return Err(e),
            };
            if source.turn.status == TurnStatus::Queued
                && self.start_conversation(source, limit, &queue)?
            {
                available -= 1;
            }
            if started.elapsed() >= std::time::Duration::from_millis(25) {
                break;
            }
        }
        Ok(())
    }
    fn record_conversation_failure(
        &self,
        session: &Session,
        tid: &str,
        error: &Error,
    ) -> Result<()> {
        self.journal_conversation_failure(session, tid, error)
    }
    pub(crate) fn unknown_conversation(
        &self,
        session: &Session,
        tid: &str,
        revision: u64,
        reason: &str,
    ) -> Result<()> {
        let reason = format!("needs_reconciliation: {reason}; input will not be resent");
        self.commit_conversation_transition(
            &crate::conversation_observations::ConversationTransition {
                session,
                turn: tid,
                revision,
                status: TurnStatus::NeedsReconciliation,
                reason: &reason,
                terminal: false,
                forced: true,
            },
            &[],
        )?;
        Ok(())
    }
    pub(crate) fn apply_provider_observations(
        &self,
        poll: &mut crate::provider_tools::ProviderPoll,
        observations: &[Obs],
    ) -> Result<()> {
        if observations.iter().any(answered)
            && let Some(binding) = &poll.session.runtime_binding
        {
            self.provider_gate
                .accepted(&ProviderScope::of(binding).keys(), now());
        }
        let mut pending = Vec::new();
        let mut terminal = false;
        for observation in observations {
            require(!terminal, "终态之后不能继续接纳供应商观察")?;
            if let Obs::Terminal {
                turn,
                outcome,
                reason,
                quiescent,
            } = observation
            {
                self.commit_conversation_batch(poll, &pending)?;
                pending.clear();
                require(
                    turn == &poll.turn.id && *quiescent && poll.turn.consumed,
                    "终态缺少原输入消费或静止边界",
                )?;
                let status = if poll.turn.cancel_requested {
                    TurnStatus::Cancelled
                } else {
                    match outcome {
                        ProviderTerminal::Completed => TurnStatus::Completed,
                        ProviderTerminal::Failed => TurnStatus::Failed,
                        ProviderTerminal::Cancelled => TurnStatus::Cancelled,
                    }
                };
                self.finish_conversation_guarded(
                    &poll.session,
                    turn,
                    status,
                    reason,
                    false,
                    poll.guards()?,
                )?;
                poll.turn.status = status;
                poll.turn.revision += 1;
                poll.session.revision += 1;
                terminal = true;
            } else {
                pending.push(observation.clone());
                if pending.len() >= 64 {
                    self.commit_conversation_batch(poll, &pending)?;
                    pending.clear();
                }
            }
        }
        self.commit_conversation_batch(poll, &pending)
    }
    pub(crate) fn commit_conversation_batch(
        &self,
        poll: &mut crate::provider_tools::ProviderPoll,
        observations: &[Obs],
    ) -> Result<()> {
        let mut offset = 0;
        while offset < observations.len() {
            let native = self.native_provider_observation(poll, &observations[offset]);
            let end = if native {
                offset
                    + observations[offset..]
                        .iter()
                        .take_while(|o| self.native_provider_observation(poll, o))
                        .count()
            } else {
                offset + 1
            };
            self.commit_conversation_segment(poll, &observations[offset..end], native)?;
            offset = end;
        }
        Ok(())
    }
    fn commit_conversation_segment(
        &self,
        poll: &mut crate::provider_tools::ProviderPoll,
        observations: &[Obs],
        native: bool,
    ) -> Result<()> {
        if observations.is_empty() {
            return Ok(());
        }
        poll.require_store(self.store.as_ref())?;
        let fingerprint =
            configuration_hash(&("provider-observe-batch/v1", poll.basis(), observations));
        let source = match &poll.journal {
            Some(journal) => journal.resource.id.clone(),
            None => {
                require(only_text_on_its_way(observations), "供应商事实尚未保留")
                    .map_err(|error| err("storage", error.message))?;
                format!("text:{fingerprint}")
            }
        };
        let command = format!("provider-observe-batch:{source}:{}", poll.batch);
        let result = if let Some(receipt) = self.store.replay_commit(&command, &fingerprint)? {
            receipt.result
        } else if native {
            self.admit_provider_observations(poll, observations, &command, &fingerprint)?
        } else {
            self.admit_platform_provider_observation(poll, observations, &command, &fingerprint)?
        };
        poll.turn.revision = result["turn_revision"]
            .as_u64()
            .ok_or_else(|| err("storage", "观察接纳缺少原轮次后继版本"))?;
        poll.turn.status = serde_json::from_value(result["status"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        poll.turn.external_message = serde_json::from_value(result["external_message"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        poll.turn.external_turn = serde_json::from_value(result["external_turn"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        poll.turn.consumed = result["consumed"] == true;
        poll.turn.cancel_requested = result["cancel_requested"] == true;
        poll.batch += 1;
        self.drive_provider_tool_intents()?;
        self.drive_agent_context_calls()
    }
    /// A saved provider result or a protocol export is still to be taken over, and the turn's
    /// end has to wait for it.
    fn stop_still_settling(&self, facts: &ConversationRuntimeFacts) -> Result<bool> {
        let rows = self.store.read_resources(&[
            crate::concurrency::ResourceKey::new("provider_turn_pending", &facts.turn.id),
            crate::concurrency::ResourceKey::new("session_protocol_exports", &facts.session.id),
        ])?;
        require(rows.len() == 2, "轮次收尾事实读取不完整")?;
        Ok(rows[0].value.is_some()
            || rows[1]
                .value
                .as_ref()
                .is_some_and(|exports| exports["pending"] == true))
    }
    pub(crate) fn finish_conversation(
        &self,
        session: &Session,
        tid: &str,
        revision: u64,
        status: TurnStatus,
        reason: &str,
        forced: bool,
    ) -> Result<()> {
        let guards = crate::concurrency::ReadSet::new(vec![
            crate::concurrency::ResourceVersion {
                resource: crate::concurrency::ResourceKey::new("session", &session.id),
                revision: session.revision,
            },
            crate::concurrency::ResourceVersion {
                resource: crate::concurrency::ResourceKey::new("turn", tid),
                revision,
            },
        ])?;
        self.finish_conversation_guarded(session, tid, status, reason, forced, guards)
    }
    fn finish_conversation_guarded(
        &self,
        session: &Session,
        tid: &str,
        status: TurnStatus,
        reason: &str,
        forced: bool,
        guards: crate::concurrency::ReadSet,
    ) -> Result<()> {
        let revision = guards
            .require(&crate::concurrency::ResourceKey::new("tool_turn", tid))
            .or_else(|_| guards.require(&crate::concurrency::ResourceKey::new("turn", tid)))?;
        let transition = crate::conversation_observations::ConversationTransition {
            session,
            turn: tid,
            revision,
            status,
            reason,
            terminal: true,
            forced,
        };
        let fingerprint = transition.fingerprint(self.store.as_ref());
        if self
            .store
            .replay_commit(
                &format!("conversation-transition:{fingerprint}"),
                &fingerprint,
            )?
            .is_some()
        {
            return Ok(());
        }
        let stopped = self.stop_conversation_workers(session, tid, &guards)?;
        let mut final_versions = guards
            .versions()
            .iter()
            .filter(|v| v.resource.kind != "tool_worker")
            .cloned()
            .collect::<Vec<_>>();
        final_versions.extend(stopped.versions().iter().cloned());
        let final_guards = crate::concurrency::ReadSet::new(final_versions)?;
        self.commit_conversation_transition(&transition, final_guards.versions())?;
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn t08_foreground_and_trial_slots_rotate_roles_then_lend_unused_capacity() {
    let mut queue = Admissions::default();
    for (id, role, improvement) in [
        ("a1", "a", false),
        ("a2", "a", false),
        ("b", "b", false),
        ("x1", "x", true),
        ("x2", "x", true),
        ("y1", "y", true),
        ("y2", "y", true),
        ("y3", "y", true),
    ] {
        queue.turns.push(ports::QueuedConversation {
            id: id.into(),
            role: role.into(),
            improvement,
        });
    }
    for (idx, expected) in ["a1", "x1", "b", "y1", "a2", "x2", "y2", "y3"]
        .iter()
        .enumerate()
    {
        let (id, proof) = queue.next(1).unwrap();
        assert_eq!(id, *expected);
        assert_eq!(proof["borrowed"], idx >= 6);
        assert_eq!(proof["window_pending"], 8 - idx);
        assert_eq!(
            proof["improvement_slots"],
            usize::from(idx < 6 && idx % 2 == 1)
        );
    }
    assert!(queue.next(1).is_none());
}
