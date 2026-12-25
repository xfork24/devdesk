//! Reads the committed event log and keeps one finding per cause.
//!
//! The observer never takes part in a business transaction. It follows the event log with a
//! cursor, reads the records an event names and asks [`super::signals`] what went wrong. A
//! signal is named by its evidence, so reading the same events again changes nothing.
use super::{signals::*, *};
use std::collections::{BTreeSet, HashSet};

const WATCH: &str = "improvement_watch";
pub(super) const SIGNAL: &str = "improvement_signal";
pub(super) const FINDING: &str = "improvement_finding";
pub(super) const FAULT: &str = "improvement_fault";
const PAGE: usize = 100;
/// Events without a signal move the cursor in memory only. It is written once this many have
/// passed, so an idle project is not woken by the observer's own commits.
const CHECKPOINT: u64 = 500;
const CURSOR: &str = "improvement-watch";
/// Records a signal can come from. Everything else an event names is not even decoded.
const FACTS: [&str; 8] = [
    "workflow_controller",
    "workflow_execution_history",
    "workflow_decision",
    "workflow_reconciliation",
    "workflow_repair_attempt",
    "platform_call",
    "controller_tool_call",
    FAULT,
];
/// Statuses an automatic count may still change. Any other was decided and stays.
const UNDECIDED: [&str; 3] = ["counting", "observing", "ignored"];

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
        "workflow_step" | "conversation_event" => true,
        "governance" => {
            [
                "platform-call-",
                "controller-call-",
                "workflow-repair:",
                FAULT,
            ]
            .iter()
            .any(|prefix| key.id.starts_with(prefix))
                || (key.id.len() == 36 && !key.id.contains(':'))
        }
        _ => false,
    }
}

struct Pass {
    reads: Vec<ResourceVersion>,
    changes: Vec<ResourceChange>,
}

impl Engine {
    pub(super) fn rsi_preference(&self, project: &str, name: &str) -> Result<bool> {
        let prefs = one(
            self.store.as_ref(),
            "governance",
            &format!("rsi_preferences:{project}"),
        )?;
        Ok(prefs.value.is_some() && restored(self, &prefs)?.data[name] == true)
    }

    fn observes(&self, project: &str) -> Result<bool> {
        self.rsi_preference(project, "observe")
    }

    /// One bounded step of the observer. It reports its own trouble and never the caller's.
    pub(crate) fn drive_improvement_observer(&self) {
        if let Err(error) = self.observe_page()
            && !error.retryable_conflict()
        {
            eprintln!("improvement observer: {} {}", error.code, error.message);
        }
    }

    /// Finished work is about to leave the store. Read it first; if that is not possible, say
    /// which events were missed and let the archive go on.
    pub fn observe_before_archive(&self) {
        loop {
            match self.observe_page() {
                Ok(true) => continue,
                Ok(false) => return,
                Err(error) if error.retryable_conflict() => return,
                Err(error) => {
                    eprintln!("improvement observer: {} {}", error.code, error.message);
                    if let Err(error) = self.skip_unreadable(&error.code) {
                        eprintln!("improvement observer: {} {}", error.code, error.message);
                    }
                    return;
                }
            }
        }
    }

    fn skip_unreadable(&self, code: &str) -> Result<()> {
        let Some(project) = self.store.project_id() else {
            return Ok(());
        };
        let (watch, from) = self.observer_cursor(&project)?;
        let to = self.store.event_cursor()?;
        let mut pass = Pass {
            reads: vec![],
            changes: vec![],
        };
        self.move_cursor(&project, &watch, to, Some((from, code)), &mut pass)?;
        self.commit_pass(&project, from, to, pass)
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

    fn move_cursor(
        &self,
        project: &str,
        watch: &ResourceSnapshot,
        to: u64,
        missed: Option<(u64, &str)>,
        pass: &mut Pass,
    ) -> Result<()> {
        let mut data = match &watch.value {
            Some(_) => restored(self, watch)?.data,
            None => json!({"cursor":0,"missed":[]}),
        };
        data["cursor"] = json!(to);
        if let (Some((from, code)), Some(list)) = (missed, data["missed"].as_array_mut()) {
            list.push(json!({"after":from,"to":to,"code":code}));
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
        let signals = self.page_signals(&events)?;
        self.admit_signals(&project, signals, &mut pass)?;
        let saved = watch
            .value
            .as_ref()
            .map(|_| restored(self, &watch))
            .transpose()?
            .and_then(|row| row.data["cursor"].as_u64())
            .unwrap_or(0);
        if !pass.changes.is_empty() || to.saturating_sub(saved) >= CHECKPOINT {
            self.move_cursor(&project, &watch, to, None, &mut pass)?;
            self.commit_pass(&project, from, to, pass)?;
        }
        self.runtime_callback_cursors
            .lock()
            .insert(CURSOR.into(), to.to_string());
        Ok(true)
    }

    fn page_signals(&self, events: &[Event]) -> Result<Vec<Signal>> {
        let mut seen = HashSet::new();
        let mut keys = vec![];
        for event in events.iter().filter(|e| e.kind == "resource.changed") {
            let Ok(versions) = serde_json::from_str::<Vec<ResourceVersion>>(&event.detail) else {
                continue;
            };
            for version in versions {
                let key = version.resource;
                if relevant(&key) && seen.insert((key.kind.clone(), key.id.clone())) {
                    keys.push(key);
                }
            }
        }
        let mut page = Page::default();
        let mut facts = vec![];
        let mut found = vec![];
        let mut steps = vec![];
        let from = |signal: Signal, source: &ResourceKey| Signal {
            source: Some(source.clone()),
            ..signal
        };
        for row in self.store.read_resources(&keys)? {
            let Some(value) = &row.value else { continue };
            match row.resource.kind.as_str() {
                "workflow_step" => steps.push((row.resource.clone(), value.clone())),
                "conversation_event" => {
                    found.extend(tool_result(value).map(|signal| from(signal, &row.resource)));
                }
                _ if value["type"]
                    .as_str()
                    .is_some_and(|kind| FACTS.contains(&kind)) =>
                {
                    let fact = restored(self, &row)?;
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
            found.extend(step(value).map(|signal| from(signal, source)));
            let again = redone(value, |output| self.sealed_digest(output))?;
            found.extend(again.map(|signal| from(signal, source)));
        }
        for (source, fact) in &facts {
            let signals = record_signals(fact, &page);
            found.extend(signals.into_iter().map(|signal| from(signal, source)));
        }
        Ok(found)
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
    /// another one, and only a silent run counts an operator's command as a trouble.
    fn is_business(&self, signal: &Signal) -> Result<bool> {
        let mut next = signal.instance_id.clone();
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
                return Ok(false);
            }
            silent |= run.data["approval_grant"]["mode"] == "silent";
            next = run.data["root_instance_id"].as_str().map(str::to_owned);
        }
        Ok(silent || signal.kind != SignalKind::OperatorSteppedIn)
    }

    fn admit_signals(&self, project: &str, signals: Vec<Signal>, pass: &mut Pass) -> Result<()> {
        let mut findings: BTreeMap<Id, (ResourceSnapshot, Value)> = BTreeMap::new();
        let mut taken = BTreeSet::new();
        for signal in signals {
            let digest = configuration_hash(&(project, signal.kind, &signal.evidence));
            let id = format!("{SIGNAL}:{digest}");
            if !taken.insert(id.clone())
                || one(self.store.as_ref(), "governance", &id)?.value.is_some()
                || !self.is_business(&signal)?
            {
                continue;
            }
            let cause = configuration_hash(&(project, signal.kind, &signal.place, &signal.form));
            let key = format!("{FINDING}:{cause}");
            if !findings.contains_key(&key) {
                let row = one(self.store.as_ref(), "governance", &key)?;
                let data = match &row.value {
                    Some(_) => restored(self, &row)?.data,
                    None => json!({"signal":signal.kind,"place":signal.place,"form":signal.form,
                        "count":0,"first":signal.at,"last":signal.at,"latest":null}),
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
        for (key, (stored, data)) in findings {
            let mut row = local(FINDING, project, key, "发现的问题", data, false);
            row.revision = stored.revision + 1;
            pass.reads.push(version(&stored));
            pass.changes.push(ResourceChange {
                resource: stored.resource,
                value: self.store.encode_runtime_record(&row)?,
            });
        }
        Ok(())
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
            let page = self.store.runtime_record_page(FINDING, status, after)?;
            let mut items = vec![];
            for id in page.ids {
                let (revision, data) = get(&id, FINDING)?;
                items.push(json!({"id":id,"revision":revision,"data":data}));
            }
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
        if after.is_none() {
            // Exactly what a diagnosis is given, so a person can judge from the same facts.
            view["bundle"] = self.finding_evidence(project, &view["data"])?;
        }
        Ok(view)
    }
}
