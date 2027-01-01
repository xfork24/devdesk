use super::*;

pub(super) fn maintain_history(
    engine: &Engine,
    hints: &devdesk_core::read_models::SchedulingHints,
) -> Result<()> {
    if hints.pending {
        // Workflow evaluation already runs the observer. Other stages, including
        // a driver waiting after failure, do not. Never archive pending work.
        if !hints.stages.contains(&SchedulingStage::Workflows) {
            engine.improve_between_workflow_evaluations();
        }
    } else if engine.improve_while_idle() {
        engine.store.maintain_terminal_history()?;
    }
    Ok(())
}

/// Stages that only act on committed facts. One that changed nothing waits for the next
/// commit, or for a second as a fallback. The others also poll something outside the
/// database and stay runnable. A manager that waits for a delegation is always reported as
/// pending: without this rule its stage would end and start again without a pause.
pub(super) fn waits_for_a_commit(stage: &SchedulingStage) -> bool {
    matches!(
        stage,
        SchedulingStage::Drivers
            | SchedulingStage::Segments
            | SchedulingStage::Workflows
            | SchedulingStage::Controllers
            | SchedulingStage::PlanChanges
    )
}
impl Workspace {
    pub(crate) fn invalidate_project_display_reads(&self, project: &str) -> Result<()> {
        self.runtime_reads.invalidate(Some(project))
    }
    pub fn event_engine(&self, expected: Option<&str>) -> Result<(String, Arc<Engine>)> {
        match self.project_engine(expected) {
            Ok(e) => Ok((e.store.project_id().unwrap(), e)),
            Err(error) if error.code == "project_required" => {
                Ok(("global".into(), self.configuration.clone()))
            }
            Err(error) => Err(error),
        }
    }
    pub(crate) fn event_hub(
        self: &Arc<Self>,
        scope: &str,
        engine: Arc<Engine>,
    ) -> Result<Arc<crate::event_hub::EventHub>> {
        let mut hubs = self
            .event_hubs
            .lock()
            .map_err(|e| err("storage", e.to_string()))?;
        hubs.retain(|_, hub| hub.strong_count() > 0);
        if let Some(hub) = hubs.get(scope).and_then(std::sync::Weak::upgrade) {
            return Ok(hub);
        }
        require(hubs.len() < 128, "活跃事件作用域超过预算")?;
        let hub = crate::event_hub::EventHub::new(self, engine, scope.to_owned());
        hubs.insert(scope.to_owned(), Arc::downgrade(&hub));
        Ok(hub)
    }
    pub(crate) fn event_configuration_clock(
        self: &Arc<Self>,
        domain_epoch: Option<u64>,
    ) -> Result<Arc<crate::event_hub::ConfigurationClock>> {
        let mut subscriptions = self
            .event_configuration_clocks
            .lock()
            .map_err(|e| err("storage", e.to_string()))?;
        subscriptions.retain(|_, clock| clock.strong_count() > 0);
        if let Some(clock) = subscriptions
            .get(&domain_epoch)
            .and_then(std::sync::Weak::upgrade)
        {
            return Ok(clock);
        }
        let clock = crate::event_hub::ConfigurationClock::new(self, domain_epoch);
        subscriptions.insert(domain_epoch, Arc::downgrade(&clock));
        Ok(clock)
    }
    #[cfg(test)]
    pub fn tick_fixture(self: &Arc<Self>, should_stop: impl Fn() -> bool) -> Result<()> {
        self.tick(&should_stop)?;
        self.background.drain(should_stop)
    }
    #[cfg(all(test, feature = "builtin-engineering"))]
    pub fn wake_only_by_commits(&self) {
        let ready = &self.background.ready;
        ready.only_commits.store(true, Ordering::Release);
    }
    pub fn scheduler_notify(&self) -> Arc<tokio::sync::Notify> {
        self.background.wake.notify.clone()
    }
    pub fn scheduler_wake_ms(&self) -> Option<f64> {
        self.background.wake.observed_delay_ms()
    }
    pub fn scheduler_delay(&self) -> std::time::Duration {
        let cap = if self.background.runnable.load(Ordering::Acquire) {
            75
        } else {
            1000
        };
        let due = self.background.ready.deadline.load(Ordering::Acquire);
        std::time::Duration::from_millis(if due == 0 {
            cap
        } else {
            due.saturating_sub(crate::wall_time_ms() as u64)
                .clamp(1, cap)
        })
    }
    #[cfg(test)]
    pub fn tick(self: &Arc<Self>, should_stop: impl Fn() -> bool) -> Result<()> {
        self.tick_on_host(None, should_stop)
    }
    pub(crate) fn tick_on_host(
        self: &Arc<Self>,
        app: Option<Arc<crate::App>>,
        should_stop: impl Fn() -> bool,
    ) -> Result<()> {
        if should_stop() {
            self.background.stopped.store(true, Ordering::Release);
            return Ok(());
        }
        let poll = performance::Span::new("scheduler.poll");
        let completed = self.background.poll();
        drop(poll);
        let maintain = self.background.maintenance_due()?;
        let draining = self.draining();
        let opened: Vec<_> = self.opened.lock().unwrap().values().cloned().collect();
        let mut failures = vec![];
        let mut report = |project: Option<&str>, operation: &str, error: Error| {
            let error = if error.retryable_conflict() {
                match self.background.retry_stage(
                    &format!("{}:{operation}", project.unwrap_or("global")),
                    &error,
                ) {
                    Ok(problem) => problem,
                    Err(problem) => Some(problem),
                }
            } else {
                Some(error)
            };
            if let Some(error) = error {
                failures.push(json!({"project_id":project,"operation":operation,"error":error}));
            }
        };
        let resolved = |project: Option<&str>, operation: &str| {
            self.background
                .clear_stage_retry(&format!("{}:{operation}", project.unwrap_or("global")))
        };
        if let Err(error) = completed {
            report(None, "collect_background", error);
        }
        let maintenance = performance::Span::new("scheduler.maintenance");
        if maintain
            && !should_stop()
            && devdesk_adapters::domain_packages::worker::has_expired_idle_workers()
        {
            self.background.spawn(
                "global:stage:domain_worker_cleanup".into(),
                "global".into(),
                None,
                || {
                    devdesk_adapters::domain_packages::worker::reap_idle_workers();
                    Ok(())
                },
            )?;
        }
        if maintain && !should_stop() && devdesk_adapters::harness::upkeep_due() {
            self.background.spawn(
                "global:stage:container_upkeep".into(),
                "global".into(),
                None,
                || {
                    devdesk_adapters::harness::upkeep();
                    Ok(())
                },
            )?;
        }
        // A delivered delegation can start a workflow, so it waits for the restart.
        if maintain && !draining && !should_stop() && !opened.is_empty() {
            let workspace = self.clone();
            let count = opened.len().min(4);
            let first = self
                .background
                .maintenance_next
                .fetch_add(count, Ordering::Relaxed)
                % opened.len();
            let engines = opened
                .iter()
                .cycle()
                .skip(first)
                .take(count)
                .cloned()
                .collect::<Vec<_>>();
            self.background.spawn(
                "global:stage:workflow_delegation".into(),
                "global".into(),
                None,
                move || {
                    for engine in engines {
                        if engine.store.project_id().is_some() {
                            crate::domains::delegation::deliver_pending(&workspace, &engine)?;
                            // Another project being busy is no reason to hold up the rest.
                            if let Err(error) = workspace.carry_findings(&engine)
                                && !error.retryable_conflict()
                            {
                                eprintln!("improvement handover: {} {}", error.code, error.message);
                            }
                            if let Some(app) = &app {
                                crate::domains::release::tick(app, &engine)?;
                                if crate::domains::release::holdout::pending(&engine)?
                                    && let Some(project) = engine.store.project_id()
                                {
                                    workspace.background.spawn(
                                        format!("{project}:stage:release_holdout"),
                                        project,
                                        None,
                                        move || crate::domains::release::holdout::tick(&engine),
                                    )?;
                                }
                            }
                        }
                    }
                    Ok(())
                },
            )?;
        }
        // Repair directory summaries independently of pending workflow work.
        // The rotation includes idle projects; frontend queries never publish.
        if maintain && !opened.is_empty() {
            let start = self.directory_next.load(Ordering::Relaxed) % opened.len();
            let started = std::time::Instant::now();
            let mut visited = 0;
            for engine in opened.iter().cycle().skip(start).take(opened.len().min(8)) {
                if should_stop()
                    || (visited > 0 && started.elapsed() >= std::time::Duration::from_millis(25))
                {
                    break;
                }
                visited += 1;
                if engine.store.project_id().is_some() {
                    match engine.store.project_metadata() {
                        Ok(project) => {
                            resolved(
                                engine.store.project_id().as_deref(),
                                "read_project_metadata",
                            )?;
                            if let Err(error) = self.reconcile_project_summary(engine, &project) {
                                report(
                                    engine.store.project_id().as_deref(),
                                    "publish_project",
                                    error,
                                );
                            } else {
                                resolved(engine.store.project_id().as_deref(), "publish_project")?;
                            }
                        }
                        Err(error) if error.code == "not_found" => {}
                        Err(error) => {
                            report(
                                engine.store.project_id().as_deref(),
                                "read_project_metadata",
                                error,
                            );
                        }
                    }
                }
                let publication = self
                    .work_experience_publication
                    .lock()
                    .map_err(|error| err("storage", error.to_string()))?;
                let published = engine.publish_experience_index(self.global.as_ref());
                drop(publication);
                if let Err(error) = published {
                    report(
                        engine.store.project_id().as_deref(),
                        "publish_experience_index",
                        error,
                    );
                } else {
                    resolved(
                        engine.store.project_id().as_deref(),
                        "publish_experience_index",
                    )?;
                }
            }
            self.directory_next.fetch_add(visited, Ordering::Relaxed);
        }
        if maintain && !should_stop() && !opened.is_empty() {
            let selected =
                self.background.catalog_next.fetch_add(1, Ordering::Relaxed) % opened.len();
            let engine = opened[selected].clone();
            let project = engine.store.project_id().unwrap_or_else(|| "global".into());
            let workspace = self.clone();
            let stopping = self.background.stopped.clone();
            self.background.spawn(
                format!(
                    "{project}:stage:{}",
                    devdesk_core::SchedulingStage::ALL.len()
                ),
                project,
                None,
                move || {
                    if stopping.load(Ordering::Acquire) {
                        Ok(())
                    } else {
                        let catalog = workspace.sync_configuration(&engine);
                        // The terminal scan takes an immediate write transaction.
                        // Let runnable work drain before doing background archival.
                        // Keep catalog sync and extension progress independent.
                        let history = engine
                            .scheduling_hints()
                            .and_then(|hints| maintain_history(&engine, &hints));
                        catalog.and(history)?;
                        engine
                            .tick_extensions_with_host_root(Path::new(&workspace.global.root()))?;
                        Ok(())
                    }
                },
            )?;
        }
        drop(maintenance);
        let scan = performance::Span::new("scheduler.project_scan");
        let mut engines = vec![];
        let mut refresh = Vec::new();
        let mut drivers = BTreeMap::new();
        let mut deadline = None::<u64>;
        let now = crate::wall_time_ms() as u64;
        let defer = opened.len() > 1;
        if maintain {
            self.background.ready.prune()?;
        }
        let blocked = if let Some(Ok(packages)) = self.domains.get() {
            let projects = opened
                .iter()
                .filter_map(|e| e.store.project_id())
                .collect::<Vec<_>>();
            packages.blocked_scheduler_projects(&projects)?
        } else {
            Default::default()
        };
        let mut running = BTreeMap::new();
        let mut total: usize = 0;
        for engine in opened {
            if should_stop() {
                self.background.stopped.store(true, Ordering::Release);
                break;
            }
            let project = engine.store.project_id().unwrap_or_else(|| "global".into());
            if blocked.contains(&project) {
                continue;
            }
            let hints = match self.background.ready.candidates(&project, &engine, defer) {
                Ok(Some(batch)) => {
                    resolved(Some(&project), "read_scheduling_hints")?;
                    if let Some(at) = batch.hints.next_wake_ms.filter(|at| *at > now) {
                        deadline = Some(deadline.map_or(at, |old| old.min(at)));
                    }
                    if engine.store.hint_generation().is_some() {
                        drivers.insert(project.clone(), batch.drivers);
                    }
                    batch.hints
                }
                Ok(None) => {
                    // Admission cannot assume a dirty project's zero writer
                    // count survived a concurrent change.
                    if let Some(n) = engine.store.confirmed_writers() {
                        total = total.saturating_add(n);
                        running.insert(project.clone(), n);
                    } else {
                        total = usize::MAX;
                        performance::counter("scheduler.writer_unknown", 1);
                    }
                    refresh.push((project, engine));
                    continue;
                }
                Err(error) => {
                    report(Some(&project), "read_scheduling_hints", error);
                    // Account for all possible writers even if a previous
                    // zero was cached before the read failed.
                    let uncertain = engine
                        .store
                        .project_metadata()
                        .map(|p| p.concurrency as usize)
                        .unwrap_or(usize::MAX)
                        .max(engine.store.confirmed_writers().unwrap_or_default());
                    total = total.saturating_add(uncertain);
                    running.insert(project, uncertain);
                    continue;
                }
            };
            total = total.saturating_add(hints.running_conversations);
            running.insert(project.clone(), hints.running_conversations);
            if hints.pending && hints.live {
                let mut stages = vec![];
                let cursor = if hints.stages.iter().any(waits_for_a_commit) {
                    match ready::revision(&engine) {
                        Ok(cursor) => {
                            resolved(Some(&project), "read_event_cursor")?;
                            Some(cursor)
                        }
                        Err(error) => {
                            report(Some(&project), "read_event_cursor", error);
                            continue;
                        }
                    }
                } else {
                    None
                };
                for stage in hints.stages {
                    let phase = devdesk_core::SchedulingStage::ALL
                        .iter()
                        .position(|item| *item == stage)
                        .unwrap();
                    let due = if stage == SchedulingStage::Drivers
                        && let Some(roots) = drivers.get_mut(&project)
                    {
                        *roots = self.background.roots_due(
                            &project,
                            std::mem::take(roots),
                            cursor.unwrap(),
                        )?;
                        !roots.is_empty()
                    } else {
                        !waits_for_a_commit(&stage)
                            || self
                                .background
                                .stage_due(&format!("{project}:stage:{phase}"), cursor.unwrap())?
                    };
                    if due {
                        stages.push(stage);
                    }
                }
                if !stages.is_empty() {
                    engines.push((project, engine, stages));
                }
            }
        }
        // Configuration callbacks share the worker bound, independently of any
        // project's potentially slow Git, Docker or runtime setup operation.
        let global_tools = match self.configuration.store.has_pending_tool_calls() {
            Ok(pending) => {
                resolved(None, "read_global_tool_calls")?;
                pending
            }
            Err(error) => {
                report(None, "read_global_tool_calls", error);
                false
            }
        };
        drop(scan);
        self.background
            .ready
            .deadline
            .store(deadline.unwrap_or_default(), Ordering::Release);
        // A control worker may have finished while we were checking other
        // projects. Reap it before admission, preserving writer reservations.
        if let Err(e) = self.background.collect(true) {
            report(None, "collect_controls", e);
        }
        let _admission = performance::Span::new("scheduler.stage_admission");
        self.background.runnable.store(
            !engines.is_empty() || !refresh.is_empty() || global_tools,
            Ordering::Release,
        );
        if !should_stop() && global_tools {
            let engine = self.configuration.clone();
            let stopping = self.background.stopped.clone();
            self.background
                .spawn("global:tools".into(), "global".into(), None, move || {
                    if !stopping.load(Ordering::Acquire) {
                        engine.drive_tool_calls()?;
                    }
                    Ok(())
                })?;
        }
        let start = self.scheduler_next.fetch_add(1, Ordering::Relaxed);
        // Alternate first admission under saturation, including a one-slot Host.
        if start % 2 == 1 {
            self.offer_refreshes(&refresh, &should_stop)?;
        }
        let stages = devdesk_core::SchedulingStage::ALL;
        let stage_start =
            self.background.stage_next.fetch_add(1, Ordering::Relaxed) % (stages.len() + 2);
        let global_limit = match self.global.concurrency() {
            Ok(limit) => {
                resolved(None, "read_global_concurrency")?;
                limit
            }
            Err(error) => {
                report(None, "read_global_concurrency", error);
                0
            }
        };
        let mut reserved = self.background.reserve_count(&running)?;
        let share = global_limit.div_ceil(
            engines
                .iter()
                .filter(|(_, _, ready)| {
                    ready.contains(&devdesk_core::SchedulingStage::Conversations)
                })
                .count()
                .max(1),
        );
        // Each pass offers one stage per project before offering another stage
        // to the same project. SQL OCC still arbitrates every business change.
        for slot in 0..stages.len() + 2 {
            let phase = (stage_start + slot) % (stages.len() + 2);
            let conversations =
                stages.get(phase) == Some(&devdesk_core::SchedulingStage::Conversations);
            // Polling an occupied slot must not consume a project's next opportunity.
            let first = if conversations {
                self.background.conversation_next.load(Ordering::Relaxed)
            } else {
                start
            };
            for index in 0..engines.len() {
                let at = first.wrapping_add(index) % engines.len();
                let (project, engine, ready) = &engines[at];
                if should_stop() {
                    self.background.stopped.store(true, Ordering::Release);
                    break;
                }
                // Catalog synchronization has its own all-project rotation.
                // Offering it again here could consume every worker before
                // projects with real runtime work get their first stage.
                if phase == stages.len() {
                    continue;
                }
                if phase < stages.len() && !ready.contains(&stages[phase]) {
                    continue;
                }
                // Prepared intents are durable: a drained Host leaves them for the next
                // one. Running turns still get their polls, tool results and replies, so
                // the calls they wait for are carried out by the intent stage below.
                if draining
                    && matches!(
                        stages.get(phase),
                        Some(
                            devdesk_core::SchedulingStage::Drivers
                                | devdesk_core::SchedulingStage::Segments
                        )
                    )
                {
                    continue;
                }
                if phase == stages.len() + 1
                    && !ready.iter().any(|s| {
                        matches!(
                            s,
                            devdesk_core::SchedulingStage::Workflows
                                | devdesk_core::SchedulingStage::Controllers
                                | devdesk_core::SchedulingStage::Platform
                        )
                    })
                {
                    continue;
                }
                if stages.get(phase) == Some(&SchedulingStage::Drivers)
                    && let Some(due) = drivers.get(project)
                {
                    self.offer_driver(project, engine, due)?;
                    continue;
                }
                let key = format!("{project}:stage:{phase}");
                let engine = engine.clone();
                let workspace = self.clone();
                let stopping = self.background.stopped.clone();
                let mut reservation = None;
                let mut allowance = 0;
                if conversations {
                    let actual = *running.get(project).unwrap_or(&0);
                    // The global discussion has no project row. A failed
                    // project lookup, in contrast, grants no extra capacity.
                    let project_limit = if engine.store.project_id().is_none() {
                        global_limit
                    } else {
                        engine
                            .store
                            .project_metadata()
                            .map(|p| p.concurrency as usize)
                            .unwrap_or(actual)
                    };
                    let free = global_limit.saturating_sub(total.saturating_add(reserved));
                    let new = share.min(free).min(project_limit.saturating_sub(actual));
                    // A poll can free an occupied slot. Do not immediately refill
                    // that slot from the same queue ahead of a waiting project.
                    allowance = if draining || (new == 0 && engines.len() > 1) {
                        0
                    } else {
                        actual + new
                    };
                    reservation = Some(allowance);
                }
                let stage_key = key.clone();
                let observed_idle = stages.get(phase).is_some_and(waits_for_a_commit);
                let started =
                    self.background
                        .spawn(key, project.clone(), reservation, move || {
                            let stop = || stopping.load(Ordering::Acquire);
                            if stop() {
                                return Ok(());
                            }
                            let before = if observed_idle {
                                Some(ready::revision(&engine)?)
                            } else {
                                None
                            };
                            let result = if phase == stages.len() {
                                workspace.sync_configuration(&engine)
                            } else if phase == stages.len() + 1 {
                                workspace.tick_workflow_engine(&engine, draining, &stop)
                            } else {
                                engine.run_scheduling_stage(stages[phase], allowance, &stop)
                            };
                            if result.is_ok()
                                && let Some(before) = before
                            {
                                let after = ready::revision(&engine)?;
                                workspace
                                    .background
                                    .stage_finished(stage_key, before, after)?;
                            }
                            result
                        })?;
                if started && let Some(allowance) = reservation {
                    let granted = allowance.saturating_sub(*running.get(project).unwrap_or(&0));
                    if granted > 0 {
                        self.background
                            .conversation_next
                            .store(at + 1, Ordering::Relaxed);
                    }
                    reserved += granted;
                }
            }
        }
        if start.is_multiple_of(2) {
            self.offer_refreshes(&refresh, &should_stop)?;
        }
        // Spare capacity is offered to a second independent root only
        // after every runnable project and stage has had an opportunity.
        if !draining && !drivers.is_empty() {
            for index in 0..engines.len() {
                if should_stop() {
                    break;
                }
                let (project, engine, ready) = &engines[start.wrapping_add(index) % engines.len()];
                if ready.contains(&SchedulingStage::Drivers)
                    && let Some(due) = drivers.get(project)
                    && due.len() > 1
                {
                    self.offer_driver(project, engine, due)?;
                }
            }
        }
        background::failures("Workspace::tick", failures)
    }
    pub fn stop_owned_runtime(&self) -> Result<()> {
        let drained = self.background.stop_and_drain();
        let engines: Vec<_> = self.opened.lock().unwrap().values().cloned().collect();
        let mut failure = drained.err();
        for engine in engines {
            if let Err(e) = engine.stop_owned_runtime() {
                failure.get_or_insert(e);
            }
        }
        failure.map_or(Ok(()), Err)
    }
}
