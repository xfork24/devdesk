//! Reads the committed event log and keeps one finding per cause.
//!
//! The observer never takes part in a business transaction. It follows the event log with a
//! cursor, reads the records an event names and asks [`super::signals`] what went wrong. A
//! signal is named by its evidence, so reading the same events again changes nothing.
use super::{signals::*, *};
use std::collections::{BTreeSet, HashSet};

#[path = "runtime_evidence.rs"]
mod runtime_evidence;

const WATCH: &str = "improvement_watch";
/// The project's own numbering of its findings, which people name them by.
const NUMBERS: &str = "improvement_numbers";
const COUNTER: (&str, &str) = (NUMBERS, "问题编号");
pub(super) const SIGNAL: &str = "improvement_signal";
pub(super) const FINDING: &str = "improvement_finding";
pub(super) const FAULT: &str = "improvement_fault";
const PAGE: usize = 100;
/// Events without a signal move the cursor in memory only. It is written once this many have
/// passed, so an idle project is not woken by the observer's own commits.
const CHECKPOINT: u64 = 500;
const CURSOR: &str = "improvement-watch";
const FAILED: &str = "improvement-watch-failed";
const IDLE: &str = "improvement-idle";
/// How long an idle project waits before it looks at its open findings once more.
const IDLE_MS: u64 = 30_000;
/// How often a page of events is tried before it is named as missed and passed over.
const PAGE_TRIES: u64 = 5;
/// Pages read before one archive pass. A long backlog is read over several passes, and
/// nothing is archived before the observer has caught up.
const ARCHIVE_PAGES: usize = 50;
/// Records a signal can come from. Everything else an event names is not even decoded.
const FACTS: [&str; 9] = [
    routing::CLAIM,
    "workflow_controller",
    "workflow_execution_history",
    "workflow_decision",
    "workflow_reconciliation",
    "workflow_repair_attempt",
    "platform_call",
    "controller_tool_call",
    FAULT,
];
/// Every status a finding can have.
const STATUSES: [&str; 14] = [
    "counting",
    "observing",
    "waiting_configuration",
    "waiting_credentials",
    "waiting_runtime",
    "waiting_quota",
    "diagnosing",
    "classified",
    "undiagnosed",
    "repairing",
    "repair_blocked",
    "watching",
    "closed",
    "ignored",
];
/// Statuses an automatic count may still change. Any other was decided and stays.
const UNDECIDED: [&str; 3] = ["counting", "observing", "ignored"];

/// A new project is read from its first event, also when nothing was read before a restart.
/// A project without this record is older than the observer.
pub(crate) fn first_watch(project: &str) -> ResourceChange {
    let row = local(
        WATCH,
        project,
        format!("{WATCH}:{project}"),
        "问题观察",
        json!({"cursor":0,"missed":[]}),
        false,
    );
    ResourceChange {
        resource: ResourceKey::new("governance", &row.id),
        value: row.to_storage(),
    }
}

pub(super) fn local(
    kind: &str,
    project: &str,
    id: Id,
    name: &str,
    data: Value,
    fixed: bool,
) -> Fact {
    let mut row = record(
        kind,
        project.into(),
        Scope::project(project),
        name.into(),
        1,
        None,
        data,
        fixed,
    );
    row.id = id;
    row
}
type Fact = ConfigurationRecord;

/// Provider polls and captured conversations are most of the log and never a signal.
fn relevant(key: &ResourceKey) -> bool {
    match key.kind.as_str() {
        "workflow_step" | "workflow_header" | "conversation_event" => true,
        "governance" => {
            [
                "platform-call-",
                "controller-call-",
                "workflow-repair:",
                routing::CLAIM,
                FAULT,
            ]
            .iter()
            .any(|prefix| key.id.starts_with(prefix))
                || (key.id.len() == 36 && !key.id.contains(':'))
        }
        _ => false,
    }
}

/// What one page of the event log told.
struct Seen {
    signals: Vec<Signal>,
    uses: Vec<Use>,
    /// Step executions that speak against the lessons they were offered.
    hurt: BTreeSet<Id>,
    /// Whether a run came to its end, which is when the others can be judged.
    ended: bool,
    /// Records that could not be read. The rest of the page still counts.
    missed: Vec<Value>,
}

/// Whether a manager drives the run and decides in the operator's place. Under `rust` and
/// `manual` people sign every decision, also while a manager handles one step for `rust`.
fn managed(driver: &Value) -> bool {
    matches!(
        driver["mode"].as_str(),
        Some("agent-workflow" | "agent-auto")
    ) && driver["origin"]["kind"] != "driver"
}

/// Keeps what can be read. A conflict passes, so the whole page is read again instead.
fn readable<T>(result: Result<T>, record: &str, missed: &mut Vec<Value>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.retryable_conflict() => Err(error),
        Err(error) => {
            missed.push(json!({"record":record,"code":error.code}));
            Ok(None)
        }
    }
}

struct Pass {
    reads: Vec<ResourceVersion>,
    changes: Vec<ResourceChange>,
}

impl Engine {
    pub(super) fn rsi_preferences(&self, project: &str) -> Result<RsiPreferences> {
        let saved = one(
            self.store.as_ref(),
            "governance",
            &format!("rsi_preferences:{project}"),
        )?;
        if saved.value.is_none() {
            return Ok(RsiPreferences::default());
        }
        restored(self, &saved)?.decode()
    }

    fn observes(&self, project: &str) -> Result<bool> {
        Ok(self.rsi_preferences(project)?.observe)
    }

    /// One bounded step of the observer. It reports its own trouble and never the caller's.
    pub(crate) fn drive_improvement_observer(&self) {
        if let Err(error) = self.observe_or_pass()
            && !error.retryable_conflict()
        {
            eprintln!("improvement observer: {} {}", error.code, error.message);
        }
    }

    /// Finished work is about to leave the store, so it is read first. Returns whether the
    /// observer has caught up: until then the archive has to wait for the next pass.
    pub fn observe_before_archive(&self) -> bool {
        for _ in 0..ARCHIVE_PAGES {
            match self.observe_or_pass() {
                Ok(true) => continue,
                Ok(false) => return true,
                Err(error) => {
                    if !error.retryable_conflict() {
                        eprintln!("improvement observer: {} {}", error.code, error.message);
                    }
                    return false;
                }
            }
        }
        false
    }

    /// What improvement does in a project that has nothing else to do. The schedule names no
    /// work there, and that is just when a finding may be diagnosed. Returns whether finished
    /// work may be archived.
    pub fn improve_while_idle(&self) -> bool {
        let caught_up = self.observe_before_archive();
        if caught_up && self.triage_due() {
            self.drive_finding_triage();
        }
        caught_up
    }

    /// A driver can remain pending after the last workflow evaluation. Keep
    /// observation bounded to one page while other stages still have work.
    pub fn improve_between_workflow_evaluations(&self) {
        self.drive_improvement_observer();
        if self.triage_due() {
            self.drive_finding_triage();
        }
    }

    /// After every change, and now and then without one: a finding has to settle first.
    fn triage_due(&self) -> bool {
        let Ok(events) = self.store.event_cursor() else {
            return false;
        };
        let mut cursors = self.runtime_callback_cursors.lock();
        let looked = cursors
            .get(IDLE)
            .and_then(|kept| kept.split_once(':'))
            .and_then(|(at, time)| Some((at.parse().ok()?, time.parse().ok()?)));
        let due = looked.is_none_or(|(at, time): (u64, u64)| {
            at != events || now().saturating_sub(time) >= IDLE_MS
        });
        if due {
            cursors.insert(IDLE.into(), format!("{events}:{}", now()));
        }
        due
    }

    /// Reads one page. One that fails again and again is recorded as missed and passed over,
    /// so a broken record costs that page and never everything after it.
    fn observe_or_pass(&self) -> Result<bool> {
        let error = match self.observe_page() {
            Err(error) if !error.retryable_conflict() => error,
            result => return result,
        };
        let Some(project) = self.store.project_id() else {
            return Err(error);
        };
        let (watch, from) = self.observer_cursor(&project)?;
        let tries = {
            let mut cursors = self.runtime_callback_cursors.lock();
            let before = cursors
                .get(FAILED)
                .and_then(|kept| kept.split_once(':'))
                .filter(|(at, _)| *at == from.to_string())
                .and_then(|(_, count)| count.parse::<u64>().ok())
                .unwrap_or(0);
            cursors.insert(FAILED.into(), format!("{from}:{}", before + 1));
            before + 1
        };
        if tries < PAGE_TRIES {
            return Err(error);
        }
        eprintln!("improvement observer: {} {}", error.code, error.message);
        let to = match self.store.events_after(from, PAGE) {
            Ok(events) => events.last().map_or(from, |event| event.id),
            Err(_) => self.store.event_cursor()?,
        };
        let mut pass = Pass {
            reads: vec![],
            changes: vec![],
        };
        let missed = vec![json!({"after":from,"to":to,"code":error.code})];
        self.move_cursor(&project, &watch, to, missed, &mut pass)?;
        self.commit_pass(&project, from, to, pass)?;
        Ok(true)
    }

    fn observer_cursor(&self, project: &str) -> Result<(ResourceSnapshot, u64)> {
        let watch = one(
            self.store.as_ref(),
            "governance",
            &format!("{WATCH}:{project}"),
        )?;
        let saved = match &watch.value {
            Some(_) => restored(self, &watch)?.data["cursor"].as_u64().unwrap_or(0),
            None => 0,
        };
        let ahead = self
            .runtime_callback_cursors
            .lock()
            .get(CURSOR)
            .and_then(|at| at.parse().ok())
            .unwrap_or(0);
        Ok((watch, saved.max(ahead)))
    }

    /// A project the observer has never seen begins at the present: what went wrong before
    /// has been dealt with, and judging it would only cost model calls. A new project has
    /// nothing behind it and is read from its first event.
    pub fn begin_observing(&self) -> Result<()> {
        let Some(project) = self.store.project_id() else {
            return Ok(());
        };
        let (watch, from) = self.observer_cursor(&project)?;
        if watch.value.is_some() {
            return self.number_findings(&project);
        }
        if !self.observes(&project)? {
            return Ok(());
        }
        let mut pass = Pass {
            reads: vec![],
            changes: vec![],
        };
        let to = self.skip_to_present(&project, &watch, &mut pass)?;
        self.commit_pass(&project, from, to, pass)
    }

    /// Findings recorded before they had numbers get theirs in the order they appeared.
    fn number_findings(&self, project: &str) -> Result<()> {
        let (counter, _) = self.latest_number(project)?;
        if counter.value.is_some() {
            return Ok(());
        }
        let mut rows = vec![];
        for status in STATUSES {
            for id in self.finding_ids(status)? {
                let row = one(self.store.as_ref(), "governance", &id)?;
                let data = restored(self, &row)?.data;
                rows.push((data["first"].as_u64(), id, row, data));
            }
        }
        if rows.is_empty() {
            return Ok(());
        }
        rows.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let mut pass = Pass {
            reads: vec![],
            changes: vec![],
        };
        self.rewrite(
            COUNTER,
            project,
            counter,
            json!({"latest":rows.len()}),
            &mut pass,
        )?;
        for ((_, _, row, mut data), number) in rows.into_iter().zip(1u64..) {
            data["number"] = json!(number);
            self.rewrite((FINDING, "发现的问题"), project, row, data, &mut pass)?;
        }
        let fingerprint = configuration_hash(&("improvement-numbers/v1", project));
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("improvement-numbers:{fingerprint}"),
            fingerprint,
            read_set: ReadSet::new(pass.reads)?,
            changes: pass.changes,
            result: json!({}),
            time: now() as i64,
        })?;
        Ok(())
    }

    /// Also when it is switched on again: the time it was off is not read afterwards.
    pub(super) fn resume_observing(
        &self,
        project: &str,
    ) -> Result<(Vec<ResourceVersion>, Vec<ResourceChange>)> {
        let (watch, _) = self.observer_cursor(project)?;
        let mut pass = Pass {
            reads: vec![],
            changes: vec![],
        };
        self.skip_to_present(project, &watch, &mut pass)?;
        Ok((pass.reads, pass.changes))
    }

    /// The number the project gave its latest finding.
    fn latest_number(&self, project: &str) -> Result<(ResourceSnapshot, u64)> {
        let row = one(
            self.store.as_ref(),
            "governance",
            &format!("{NUMBERS}:{project}"),
        )?;
        let latest = match &row.value {
            Some(_) => restored(self, &row)?.data["latest"].as_u64().unwrap_or(0),
            None => 0,
        };
        Ok((row, latest))
    }

    /// The next version of one of the project's rows.
    fn rewrite(
        &self,
        (kind, name): (&str, &str),
        project: &str,
        stored: ResourceSnapshot,
        data: Value,
        pass: &mut Pass,
    ) -> Result<()> {
        let mut row = local(kind, project, stored.resource.id.clone(), name, data, false);
        row.revision = stored.revision + 1;
        pass.reads.push(version(&stored));
        pass.changes.push(ResourceChange {
            resource: stored.resource,
            value: self.store.encode_runtime_record(&row)?,
        });
        Ok(())
    }

    fn skip_to_present(
        &self,
        project: &str,
        watch: &ResourceSnapshot,
        pass: &mut Pass,
    ) -> Result<u64> {
        let to = self.store.event_cursor()?;
        self.move_cursor(project, watch, to, vec![], pass)?;
        Ok(to)
    }

    fn move_cursor(
        &self,
        project: &str,
        watch: &ResourceSnapshot,
        to: u64,
        missed: Vec<Value>,
        pass: &mut Pass,
    ) -> Result<()> {
        let mut data = match &watch.value {
            Some(_) => restored(self, watch)?.data,
            None => json!({"cursor":0,"missed":[]}),
        };
        data["cursor"] = json!(to);
        if let Some(list) = data["missed"].as_array_mut() {
            // A broken record is named again by every event that touches it.
            for entry in missed {
                if !list.contains(&entry) {
                    list.push(entry);
                }
            }
        }
        let mut row = local(
            WATCH,
            project,
            watch.resource.id.clone(),
            "问题观察",
            data,
            false,
        );
        row.revision = watch.revision + 1;
        pass.reads.push(version(watch));
        pass.changes.push(ResourceChange {
            resource: watch.resource.clone(),
            value: self.store.encode_runtime_record(&row)?,
        });
        Ok(())
    }

    fn commit_pass(&self, project: &str, from: u64, to: u64, pass: Pass) -> Result<()> {
        let fingerprint = configuration_hash(&("improvement-observe/v1", project, from, to));
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("improvement-observe:{fingerprint}"),
            fingerprint,
            read_set: ReadSet::new(pass.reads)?,
            changes: pass.changes,
            result: json!({"cursor":to}),
            time: now() as i64,
        })?;
        Ok(())
    }

    /// Returns whether there was anything to read.
    fn observe_page(&self) -> Result<bool> {
        let Some(project) = self.store.project_id() else {
            return Ok(false);
        };
        if !self.observes(&project)? {
            return Ok(false);
        }
        let (watch, from) = self.observer_cursor(&project)?;
        let events = self.store.events_after(from, PAGE)?;
        let Some(to) = events.last().map(|event| event.id) else {
            return Ok(false);
        };
        let mut pass = Pass {
            reads: vec![],
            changes: vec![],
        };
        let Seen {
            signals,
            uses,
            hurt,
            ended,
            missed,
        } = self.page_signals(&events)?;
        if ended || !hurt.is_empty() {
            self.judge_lesson_uses(&project, &hurt)?;
        }
        self.admit_signals(&project, signals, uses, &mut pass)?;
        let saved = watch
            .value
            .as_ref()
            .map(|_| restored(self, &watch))
            .transpose()?
            .and_then(|row| row.data["cursor"].as_u64())
            .unwrap_or(0);
        if !pass.changes.is_empty() || !missed.is_empty() || to.saturating_sub(saved) >= CHECKPOINT
        {
            self.move_cursor(&project, &watch, to, missed, &mut pass)?;
            self.commit_pass(&project, from, to, pass)?;
        }
        self.runtime_callback_cursors
            .lock()
            .insert(CURSOR.into(), to.to_string());
        Ok(true)
    }

    fn page_signals(&self, events: &[Event]) -> Result<Seen> {
        let mut seen = HashSet::new();
        let mut keys = vec![];
        let mut changed = BTreeMap::new();
        for event in events.iter().filter(|e| e.kind == "resource.changed") {
            let Ok(versions) = serde_json::from_str::<Vec<ResourceVersion>>(&event.detail) else {
                continue;
            };
            for version in versions {
                let key = version.resource;
                changed.insert(key.id.clone(), event.time);
                if relevant(&key) && seen.insert((key.kind.clone(), key.id.clone())) {
                    keys.push(key);
                }
            }
        }
        let mut page = Page::default();
        let mut facts = vec![];
        let mut found = vec![];
        let mut steps = vec![];
        let mut uses = vec![];
        let mut hurt = BTreeSet::new();
        let mut ended = false;
        let mut missed = vec![];
        let from = |signal: Signal, source: &ResourceKey| Signal {
            source: Some(source.clone()),
            ..signal
        };
        for row in self.store.read_resources(&keys)? {
            let Some(value) = &row.value else { continue };
            match row.resource.kind.as_str() {
                "workflow_step" => steps.push((row.resource.clone(), value.clone())),
                "workflow_header" => {
                    ended |= matches!(value["status"].as_str(), Some("completed" | "cancelled"));
                }
                "conversation_event" => {
                    if let Some(signal) = tool_result(value) {
                        let turn = value["turn_id"].as_str().unwrap_or_default();
                        let run = readable(self.turn_run(turn), &row.resource.id, &mut missed)?;
                        found.push(Signal {
                            instance_id: run.flatten(),
                            ..from(signal, &row.resource)
                        });
                    }
                }
                _ if value["type"]
                    .as_str()
                    .is_some_and(|kind| FACTS.contains(&kind)) =>
                {
                    let Some(fact) = readable(restored(self, &row), &row.resource.id, &mut missed)?
                    else {
                        continue;
                    };
                    if fact.r#type == "workflow_execution_history" {
                        steps.push((row.resource.clone(), fact.data.clone()));
                    }
                    facts.push((row.resource.clone(), fact));
                }
                _ => {}
            }
        }
        for (source, value) in &steps {
            if let (Some(id), Some(key)) = (value["id"].as_str(), value["step"].as_str()) {
                page.steps.insert(id.into(), key.into());
            }
            let failed = step(value);
            hurt.extend(
                failed
                    .as_ref()
                    .and_then(|signal| learn::hurt(signal, value)),
            );
            found.extend(failed.map(|signal| from(signal, source)));
            uses.extend(step_done(value));
            let again = redone(value, |output| self.sealed_digest(output));
            let again = readable(again, &source.id, &mut missed)?.flatten();
            found.extend(again.map(|signal| from(signal, source)));
        }
        for (source, fact) in &facts {
            let mut signals = record_signals(fact, &page);
            // A manager's record keeps the time it was created. It stalled when it changed.
            for signal in &mut signals {
                if let (SignalKind::Stalled, Some(at)) = (signal.kind, changed.get(&source.id)) {
                    signal.at = *at;
                }
            }
            uses.extend(call_answered(fact));
            hurt.extend(
                signals
                    .iter()
                    .filter_map(|signal| learn::hurt(signal, &fact.data)),
            );
            found.extend(signals.into_iter().map(|signal| from(signal, source)));
        }
        Ok(Seen {
            signals: found,
            uses,
            hurt,
            ended,
            missed,
        })
    }

    /// The step execution a turn worked on. `None` for a manager's or a person's turn.
    pub(super) fn turn_execution(&self, turn: &str) -> Result<Option<Id>> {
        let row = one(self.store.as_ref(), "turn", turn)?;
        Ok(row
            .value
            .as_ref()
            .and_then(|value| value["client_message_id"].as_str())
            .filter(|client| !client.starts_with("controller:"))
            .and_then(|client| client.rsplit_once(':'))
            .map(|(execution, _)| execution.to_owned()))
    }

    /// The run a turn belongs to, whether a step or the manager took it.
    fn turn_run(&self, turn: &str) -> Result<Option<Id>> {
        if let Some(execution) = self.turn_execution(turn)? {
            let step = self.executed_step(&execution)?;
            return Ok(
                step.and_then(|step| step["workflow_instance_id"].as_str().map(str::to_owned))
            );
        }
        let row = one(self.store.as_ref(), "turn", turn)?;
        let controller = row
            .value
            .as_ref()
            .and_then(|value| value["client_message_id"].as_str())
            .and_then(|client| client.strip_prefix("controller:"))
            .and_then(|rest| rest.split(':').next());
        let Some(controller) = controller else {
            return Ok(None);
        };
        let row = one(self.store.as_ref(), "governance", controller)?;
        if row.value.is_none() {
            return Ok(None);
        }
        let data = restored(self, &row)?.data;
        Ok(data["root_instance_id"].as_str().map(str::to_owned))
    }

    fn sealed_digest(&self, output: &str) -> Result<Option<String>> {
        let row = one(self.store.as_ref(), "governance", output)?;
        Ok(row
            .value
            .as_ref()
            .and_then(|value| value["data"]["delivery"]["sha256"].as_str())
            .map(str::to_owned))
    }

    /// Whether a signal belongs to business work. A run RSI started itself must not start
    /// another one, and only a silent run its manager drives counts an operator's command as a
    /// trouble.
    fn is_business(&self, signal: &Signal) -> Result<bool> {
        Ok(match self.business_run(&signal.instance_id)? {
            Some(silent) => silent || signal.kind != SignalKind::OperatorSteppedIn,
            None => false,
        })
    }

    /// `None` for a run RSI started itself, otherwise whether the run is silent and
    /// has a manager to decide in the operator's place.
    fn business_run(&self, instance: &Option<Id>) -> Result<Option<bool>> {
        let mut next = instance.clone();
        let mut silent = false;
        let mut seen = BTreeSet::new();
        while let Some(id) = next.take().filter(|id| seen.insert(id.clone())) {
            let row = one(self.store.as_ref(), "governance", &id)?;
            if row.value.is_none() {
                break;
            }
            let run = restored(self, &row)?;
            if ["improvement_request", "improvement_evaluation"]
                .iter()
                .any(|key| run.refs.contains_key(*key))
            {
                return Ok(None);
            }
            if run.data["approval_grant"]["mode"] == "silent" {
                let driver = one(
                    self.store.as_ref(),
                    "governance",
                    &format!("workflow-driver:{id}"),
                )?;
                let driver = match driver.value {
                    Some(_) => restored(self, &driver)?.data,
                    None => Value::Null,
                };
                silent |= managed(&driver);
            }
            next = run.data["root_instance_id"].as_str().map(str::to_owned);
        }
        Ok(Some(silent))
    }

    fn admit_signals(
        &self,
        project: &str,
        signals: Vec<Signal>,
        uses: Vec<Use>,
        pass: &mut Pass,
    ) -> Result<()> {
        let mut findings: BTreeMap<Id, (ResourceSnapshot, Value)> = BTreeMap::new();
        let mut taken = BTreeSet::new();
        let mut returned = vec![];
        let (counter, latest) = self.latest_number(project)?;
        let mut number = latest;
        for signal in signals {
            let digest = configuration_hash(&(project, signal.kind, &signal.evidence));
            let id = format!("{SIGNAL}:{digest}");
            if !taken.insert(id.clone())
                || one(self.store.as_ref(), "governance", &id)?.value.is_some()
                || !self.is_business(&signal)?
            {
                continue;
            }
            let cause = signal.finding_digest(project);
            let key = format!("{FINDING}:{cause}");
            if !findings.contains_key(&key) {
                let row = one(self.store.as_ref(), "governance", &key)?;
                let data = match &row.value {
                    Some(_) => restored(self, &row)?.data,
                    None => {
                        number += 1;
                        json!({"number":number,"signal":signal.kind,"place":signal.place,"form":signal.form,
                            "count":0,"first":signal.at,"last":signal.at,"latest":null})
                    }
                };
                findings.insert(key.clone(), (row, data));
            }
            let data = &mut findings.get_mut(&key).expect("finding").1;
            let count = data["count"].as_u64().unwrap_or(0) + 1;
            let mut value = json!(signal);
            value["finding_id"] = json!(key);
            value["previous"] = data["latest"].clone();
            data["count"] = json!(count);
            data["latest"] = json!(id);
            data["first"] = json!(data["first"].as_u64().unwrap_or(signal.at).min(signal.at));
            data["last"] = json!(data["last"].as_u64().unwrap_or(signal.at).max(signal.at));
            repair::recurred(data, signal.at);
            if self.correction_failed(project, data, signal.at)? {
                links::uncorrected(data);
            }
            if links::grouped(data) {
                returned.push((key.clone(), signal.at));
            }
            if matches!(
                signal.kind,
                SignalKind::StepFailed
                    | SignalKind::DeliveryRejected
                    | SignalKind::IndependentCheckFailed
            ) && let Some(execution) = signal.evidence.strip_suffix(":failed")
            {
                let claim = one(
                    self.store.as_ref(),
                    "governance",
                    &routing::failure_key(execution),
                )?;
                if claim.value.is_some() {
                    let record = restored(self, &claim)?;
                    require(
                        record.r#type == routing::CLAIM
                            && record.scope == Scope::project(project)
                            && record.data["execution_id"] == execution,
                        "失败策略与执行记录不符",
                    )?;
                    data["failure_claim"] = record.data;
                }
            }
            if data["judged"].is_null()
                && data["status"]
                    .as_str()
                    .is_none_or(|status| UNDECIDED.contains(&status))
            {
                data["status"] = json!(signal.kind.status(count));
            }
            let row = local(SIGNAL, project, id, "问题信号", value, true);
            self.insert_fact(&row, pass)?;
        }
        // One symptom of a repaired cause came back, so the repair failed for all of them.
        for (key, at) in returned {
            let data = findings[&key].1.clone();
            for member in self.same_cause(project, &data)? {
                match findings.get_mut(&member.id) {
                    Some((_, data)) => {
                        repair::recurred(data, at);
                    }
                    None => {
                        let mut data = member.data;
                        if repair::recurred(&mut data, at) {
                            findings.insert(member.id, (member.row, data));
                        }
                    }
                }
            }
        }
        self.count_uses(&uses, &mut findings)?;
        for (stored, data) in findings.into_values() {
            self.rewrite((FINDING, "发现的问题"), project, stored, data, pass)?;
        }
        if number > latest {
            self.rewrite(COUNTER, project, counter, json!({"latest":number}), pass)?;
        }
        Ok(())
    }

    /// A finding whose repair is in use counts how often its place works without the trouble.
    fn count_uses(
        &self,
        uses: &[Use],
        findings: &mut BTreeMap<Id, (ResourceSnapshot, Value)>,
    ) -> Result<()> {
        if uses.is_empty() {
            return Ok(());
        }
        for id in self.finding_ids("watching")? {
            if findings.contains_key(&id) {
                continue;
            }
            let row = one(self.store.as_ref(), "governance", &id)?;
            let mut data = restored(self, &row)?.data;
            if data["repair"]["proof"]["kind"] == "verified_use" {
                let mut changed = false;
                for used in uses
                    .iter()
                    .filter(|u| data["place"] == u.place)
                    .collect::<Vec<_>>()
                {
                    let Some(instance) = used.instance_id.as_deref() else {
                        continue;
                    };
                    if self.business_run(&used.instance_id)?.is_none() {
                        continue;
                    }
                    let row = one(self.store.as_ref(), "governance", instance)?;
                    if row.value.is_none() {
                        continue;
                    }
                    let run = restored(self, &row)?;
                    if run.r#type != "workflow_instance"
                        || run.scope.project_id() != self.store.project_id().as_deref()
                    {
                        continue;
                    }
                    let image = data["repair"]["proof"]["subject"]["host"]
                        .is_string()
                        .then(|| self.artifacts.host_image())
                        .flatten();
                    changed |= repair::confirmed_work(&mut data, &run, used.at, image);
                }
                if changed {
                    findings.insert(id, (row, data));
                }
                continue;
            }
            let mut at = vec![];
            for used in uses.iter().filter(|used| data["place"] == used.place) {
                if self.business_run(&used.instance_id)?.is_some() {
                    at.push(used.at);
                }
            }
            if repair::worked(&mut data, &at) {
                findings.insert(id, (row, data));
            }
        }
        Ok(())
    }

    /// Every finding of one status. There is one per cause, so they stay few.
    pub(super) fn finding_ids(&self, status: &str) -> Result<Vec<Id>> {
        let mut all = vec![];
        let mut after: Option<Id> = None;
        loop {
            let page = self
                .store
                .runtime_record_page(FINDING, status, after.as_deref())?;
            all.extend(page.ids);
            after = page.next_after;
            if after.is_none() {
                return Ok(all);
            }
        }
    }

    fn insert_fact(&self, row: &Fact, pass: &mut Pass) -> Result<()> {
        let resource = ResourceKey::new("governance", &row.id);
        pass.reads.push(ResourceVersion {
            resource: resource.clone(),
            revision: 0,
        });
        pass.changes.push(ResourceChange {
            resource,
            value: self.store.encode_runtime_record(row)?,
        });
        Ok(())
    }

    /// Something inside the Host failed and was retried. Without this only its log knows.
    pub fn note_platform_fault(&self, place: &str, error: &Error) -> Result<()> {
        let Some(project) = self.store.project_id() else {
            return Ok(());
        };
        if !self.observes(&project)? {
            return Ok(());
        }
        let at = now();
        let name = id();
        let row = local(
            FAULT,
            &project,
            format!("{FAULT}:{name}"),
            "平台内部错误",
            json!({"place":place,"at":at,"error":{"code":error.code,"message":shape(&error.message)}}),
            true,
        );
        let mut pass = Pass {
            reads: vec![],
            changes: vec![],
        };
        self.insert_fact(&row, &mut pass)?;
        let fingerprint = configuration_hash(&(FAULT, &name));
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("{FAULT}:{fingerprint}"),
            fingerprint,
            read_set: ReadSet::new(pass.reads)?,
            changes: pass.changes,
            result: json!({"id":row.id}),
            time: at as i64,
        })?;
        Ok(())
    }

    /// What only a person can take further, the most frequent trouble first.
    fn waiting_findings(&self, project: &str, statuses: &[&str]) -> Result<Value> {
        let mut items = vec![];
        for &status in statuses {
            for id in self.finding_ids(status)? {
                let snapshot = one(self.store.as_ref(), "governance", &id)?;
                let row = restored(self, &snapshot)?;
                // It may have moved on since its status was listed.
                if row.scope == Scope::project(project) && row.data["status"] == status {
                    items.push(json!({"id":id,"revision":snapshot.revision,"data":row.data}));
                }
            }
        }
        self.describe_diagnosis_wait(project, &mut items)?;
        self.describe_source_blocks(project, &mut items)?;
        self.describe_links(project, &mut items)?;
        items.sort_by_key(|item| std::cmp::Reverse(item["data"]["count"].as_u64()));
        Ok(json!({"items":items,"next_after":null,"observing":self.observes(project)?}))
    }

    /// `findings` lists one status page by page; `finding` gives one with its evidence.
    pub(super) fn finding_view(&self, project: &str, params: &Value) -> Result<Value> {
        let get = |id: &str, kind: &str| -> Result<(u64, Value)> {
            let snapshot = one(self.store.as_ref(), "governance", id)?;
            let row = restored(self, &snapshot)?;
            require(
                row.r#type == kind && row.scope == Scope::project(project),
                "发现的问题不属于当前项目",
            )?;
            Ok((snapshot.revision, row.data))
        };
        let after = params["after"].as_str();
        if params["view"] == "findings" {
            let status = params["status"].as_str().unwrap_or("observing");
            if status == "waiting" {
                let mut page = self.waiting_findings(
                    project,
                    &["classified", "undiagnosed", "repairing", "repair_blocked"],
                )?;
                page["items"]
                    .as_array_mut()
                    .expect("waiting list")
                    .retain(|r| {
                        r["data"]["status"] != "repairing"
                            || r["data"]["repair"]["by"]["kind"] != "project_policy"
                    });
                return Ok(page);
            }
            if status == "human" {
                return self
                    .waiting_findings(project, &["classified", "undiagnosed", "repair_blocked"]);
            }
            if status == "agent" {
                return self.waiting_findings(
                    project,
                    &[
                        "observing",
                        "diagnosing",
                        "waiting_configuration",
                        "waiting_credentials",
                        "waiting_runtime",
                        "waiting_quota",
                    ],
                );
            }
            if status == "in_progress" {
                return self.waiting_findings(project, &["repairing", "watching"]);
            }
            let page = self.store.runtime_record_page(FINDING, status, after)?;
            let mut items = vec![];
            for id in page.ids {
                let (revision, data) = get(&id, FINDING)?;
                items.push(json!({"id":id,"revision":revision,"data":data}));
            }
            self.describe_diagnosis_wait(project, &mut items)?;
            self.describe_source_blocks(project, &mut items)?;
            self.describe_links(project, &mut items)?;
            return Ok(json!({"items":items,"next_after":page.next_after,
                "observing":self.observes(project)?}));
        }
        let id = text(params, "id")?;
        let (revision, data) = get(&id, FINDING)?;
        let mut next = match after {
            Some(key) => {
                let row = get(key, SIGNAL)?.1;
                require(row["finding_id"] == id, "游标与问题不一致")?;
                row["previous"].clone()
            }
            None => data["latest"].clone(),
        };
        let limit = params["limit"].as_u64().unwrap_or(16).clamp(1, 100) as usize;
        let mut evidence = vec![];
        while evidence.len() < limit
            && let Some(key) = next.as_str().map(str::to_owned)
        {
            let mut row = get(&key, SIGNAL)?.1;
            next = row["previous"].clone();
            row["id"] = json!(key);
            evidence.push(row);
        }
        let more = (!next.is_null())
            .then(|| evidence.last().map(|row| row["id"].clone()))
            .flatten();
        let mut view =
            json!({"id":id,"revision":revision,"data":data,"evidence":evidence,"next_after":more});
        self.describe_diagnosis_wait(project, std::slice::from_mut(&mut view))?;
        self.describe_source_blocks(project, std::slice::from_mut(&mut view))?;
        if after.is_none() {
            // Exactly what a diagnosis is given, so a person can judge from the same facts.
            let mut bundle = self.finding_evidence(project, &view["data"])?;
            if let Some(issue) = self.finding_issue(project, &id, &view["data"], &bundle)? {
                view["repair"] = issue;
            }
            if let Some(draft) = self.lesson_draft(project, &view["data"])? {
                view["lesson"] = draft;
            }
            view["linked"] = self.linked_view(project, &view["data"])?;
            bundle["others"] = self.other_findings(project, &id)?;
            view["bundle"] = bundle;
        }
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use super::managed;
    use serde_json::json;

    #[test]
    fn people_sign_in_a_silent_run_no_manager_drives() {
        assert!(managed(&json!({"mode":"agent-auto"})));
        // A person chose the manager after it had handled one step for `rust`.
        assert!(managed(
            &json!({"mode":"agent-workflow","origin":{"kind":"human"},"recovery_execution_id":"step"})
        ));
        for driver in [
            json!(null),
            json!({"mode":"manual"}),
            json!({"mode":"rust"}),
            json!({"mode":"agent-workflow","origin":{"kind":"driver"},"recovery_execution_id":"step"}),
        ] {
            assert!(!managed(&driver), "{driver}");
        }
    }
}
