//! What the scheduler of one Host costs while one Agent writes. It runs on a marked copy of a
//! real dataset: a step that has ended is put back to work, and a stand-in provider writes at
//! a fixed rate, so two builds do the same work. No model, Docker or Git is used.
use super::*;
use devdesk_core::{
    concurrency::{PreparedChangeSet, ReadSet, ResourceChange, ResourceKey, ResourceVersion},
    ports::{
        ConversationObservation as Obs, ExecutionAdapters, Harness, ProviderTerminal, SessionStart,
        TurnDispatch,
    },
};
use devdesk_domain::{ConversationEventKind, MessageMode, Session};
use std::sync::{Mutex, atomic::AtomicU64};
use std::time::{Duration, Instant};

fn setting(name: &str) -> Option<String> {
    std::env::var(format!("DEVDESK_PERF_{name}")).ok()
}

/// What an Agent does most: it writes a message, and every third time it reads the next page
/// of its own input. Only the one session that was put back to work does so.
struct Writer {
    session: String,
    turn: String,
    execution: String,
    external: (String, String),
    workspace: String,
    answered: AtomicU64,
    every: Duration,
    last: Mutex<Instant>,
    written: AtomicU64,
    polls: AtomicU64,
    ending: AtomicBool,
    unexpected: Mutex<Vec<String>>,
}

impl Harness for Writer {
    fn identity(&self) -> String {
        "fixture:scheduling-cost:v1".into()
    }
    /// The manager is woken by the restart. Its turn stays open and silent.
    fn open_session(
        &self,
        request: &SessionStart,
    ) -> devdesk_domain::Result<devdesk_core::ports::SessionReceipt> {
        Ok(devdesk_core::ports::SessionReceipt {
            external_session: request
                .session
                .external_session
                .clone()
                .unwrap_or_else(|| format!("idle-{}", request.session.id)),
            container_id: "scheduling-cost".into(),
            image_digest: request.execution.image_digest.clone(),
            operation_id: request.execution.operation_id.clone(),
        })
    }
    fn dispatch_turn(&self, _: &TurnDispatch) -> devdesk_domain::Result<()> {
        Ok(())
    }
    fn stop_session(
        &self,
        _: &Session,
        execution: &devdesk_domain::RuntimeExecution,
    ) -> devdesk_domain::Result<devdesk_core::ports::WorkerStop> {
        Ok(devdesk_core::ports::WorkerStop {
            operation_id: execution.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: false,
        })
    }
    fn cleanup_worker(
        &self,
        _: &Session,
        _: &devdesk_domain::RuntimeExecution,
    ) -> devdesk_domain::Result<()> {
        Ok(())
    }
    fn poll_session(&self, session: &Session) -> devdesk_domain::Result<Vec<Obs>> {
        if session.id != self.session {
            return Ok(vec![]);
        }
        self.polls.fetch_add(1, Ordering::Relaxed);
        if self.ending.swap(false, Ordering::Relaxed) {
            return Ok(vec![Obs::Terminal {
                turn: self.turn.clone(),
                outcome: ProviderTerminal::Failed,
                reason: "测量结束".into(),
                quiescent: true,
            }]);
        }
        let mut last = self.last.lock().unwrap();
        if last.elapsed() < self.every {
            return Ok(vec![]);
        }
        *last = Instant::now();
        let n = self.written.fetch_add(1, Ordering::Relaxed);
        let key = format!("scheduling-cost-{}-{n}", std::process::id());
        let mut observed = vec![Obs::Message {
            turn: self.turn.clone(),
            key: key.clone(),
            content: format!("第 {n} 条：{}", "读取文件并核对条目。".repeat(40)),
            kind: ConversationEventKind::Assistant,
            mode: MessageMode::Full,
            item: key.clone(),
        }];
        if n % 3 == 2 {
            observed.push(Obs::ToolCall {
                turn: self.turn.clone(),
                request: json!(n),
                thread: self.external.0.clone(),
                external_turn: self.external.1.clone(),
                call: key,
                tool: "devdesk_workflow_outputs_read".into(),
                arguments: json!({
                    "ids": [format!("execution-input:{}:red", self.execution)],
                    "pointer": "", "offset": n / 3 * 65_536, "max_bytes": 65_536,
                }),
                workspace_dir: self.workspace.clone(),
            });
        }
        Ok(observed)
    }
    fn answer_tool_call(
        &self,
        _: &Session,
        _: &Value,
        receipt: &devdesk_domain::ToolReceipt,
    ) -> devdesk_domain::Result<()> {
        if receipt.success {
            self.answered.fetch_add(1, Ordering::Relaxed);
        } else {
            let text = json!(receipt).to_string();
            self.unexpected
                .lock()
                .unwrap()
                .push(text.chars().take(300).collect());
        }
        Ok(())
    }
}

/// User and system time of this process, in milliseconds. None where `ps` may not run, as in a
/// sandbox that keeps the process away from the original data. Measure it from outside then.
fn cpu_ms() -> Option<f64> {
    let out = std::process::Command::new("ps")
        .args(["-o", "cputime=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    let parts = String::from_utf8(out.stdout).ok()?;
    parts
        .trim()
        .split(':')
        .try_fold(0., |total, part| {
            part.parse::<f64>().ok().map(|n| total * 60. + n)
        })
        .map(|seconds| seconds * 1000.)
}

/// A copy still names the data root it was taken from. Opening it would work on the original.
fn assert_separate(root: &std::path::Path) {
    let registry = rusqlite::Connection::open(root.join("core/domain-packages.sqlite3")).unwrap();
    let mut roots = registry
        .prepare("SELECT data_root FROM domain_project_storage")
        .unwrap();
    for named in roots
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
    {
        assert!(
            std::path::Path::new(&named).starts_with(root),
            "not a copy: {named}"
        );
    }
}

fn stored(db: &rusqlite::Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |row| row.get(0)).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "explicit offline measurement, requires a marked dataset copy"]
async fn one_writing_agent() {
    let root = PathBuf::from(setting("DATASET").expect("DEVDESK_PERF_DATASET"));
    assert!(root.join(".performance-copy").is_file(), "marked copy only");
    assert!(!root.join("core/credentials").exists());
    assert_separate(&root);
    let project = setting("PROJECT").expect("DEVDESK_PERF_PROJECT");
    let instance = setting("INSTANCE").expect("DEVDESK_PERF_INSTANCE");
    let execution = setting("EXECUTION").expect("DEVDESK_PERF_EXECUTION");
    let number = |name, otherwise| {
        setting(name).map_or(otherwise, |value: String| value.parse::<u64>().unwrap())
    };
    let window = Duration::from_secs(number("SECONDS", 20));
    let every = Duration::from_millis(number("EVERY_MS", 1_000));
    let file = ["software-development", "domain-onboarding"]
        .iter()
        .map(|domain| root.join(format!("{domain}/projects/{project}/project.sqlite3")))
        .find(|path| path.is_file())
        .unwrap();
    let db = rusqlite::Connection::open(&file).unwrap();
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    let (session, turn): (String, String) = db
        .query_row(
            "SELECT json_extract(data,'$.session_id'),json_extract(data,'$.turn_id')
             FROM workflow_display_steps WHERE execution_id=?1",
            [&execution],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let external = db
        .query_row(
            "SELECT s.external_session,t.external_turn FROM turns t JOIN sessions s
             ON s.id=t.session_id WHERE t.id=?1",
            [&turn],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let writer = Arc::new(Writer {
        session: session.clone(),
        turn: turn.clone(),
        execution: execution.clone(),
        external,
        workspace: root.to_string_lossy().into_owned(),
        answered: AtomicU64::new(0),
        every,
        last: Mutex::new(Instant::now()),
        written: AtomicU64::new(0),
        polls: AtomicU64::new(0),
        ending: AtomicBool::new(false),
        unexpected: Default::default(),
    });
    devdesk_engineering_adapters::register();
    let w = Workspace::open_data_root(&root, ExecutionAdapters::new(writer.clone())).unwrap();
    // Opening the project settles every turn that was left running, so this comes after it.
    // Real work never does this, so the guards against it are lifted for the four statements.
    let guards: Vec<(String, String)> = db
        .prepare(
            "SELECT name,sql FROM sqlite_master WHERE type='trigger'
             AND name IN ('execution_no_unrevoke','governance_no_delete','conversation_event_no_delete')",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for (name, _) in &guards {
        db.execute_batch(&format!("DROP TRIGGER {name}")).unwrap();
    }
    for (sql, id) in [
        (
            "UPDATE turns SET status='running',finished=NULL WHERE id=?1",
            &turn,
        ),
        (
            "UPDATE executions SET status='running',writer_revoked=0,finished=NULL
             WHERE session_id=?1",
            &session,
        ),
        (
            "DELETE FROM governance_records
             WHERE type IN ('worker_stop_intent','worker_stop_observation',
                'worker_cleanup_intent','worker_cleanup_work')
             AND definition_id IN (SELECT id FROM executions WHERE session_id=?1)",
            &session,
        ),
        (
            "DELETE FROM conversation_events WHERE turn_id=?1 AND kind='status'",
            &turn,
        ),
    ] {
        db.execute(sql, [id]).unwrap();
    }
    for (_, sql) in &guards {
        db.execute_batch(sql).unwrap();
    }
    let store = w.project_engine(Some(&project)).unwrap().store.clone();
    let key = ResourceKey::new("workflow_step", json!([instance, execution]).to_string());
    let step = store
        .read_resources(std::slice::from_ref(&key))
        .unwrap()
        .remove(0);
    let mut value = step.value.unwrap();
    value["status"] = json!("running");
    value["finished"] = Value::Null;
    value["outputs"] = json!({});
    value["reason"] = json!("");
    store
        .commit_changes(&PreparedChangeSet {
            command_id: devdesk_core::id(),
            fingerprint: "scheduling-cost".into(),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: key.clone(),
                revision: step.revision,
            }])
            .unwrap(),
            changes: vec![ResourceChange {
                resource: key,
                value,
            }],
            result: json!({}),
            time: 0,
        })
        .unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let ticks = Arc::new(AtomicU64::new(0));
    // The loop of `scheduler_loop`, without an App.
    let scheduler = tokio::spawn({
        let (w, stop, ticks) = (w.clone(), stop.clone(), ticks.clone());
        async move {
            while !stop.load(Ordering::Relaxed) {
                let wakeup = w.scheduler_notify();
                tokio::select! {
                    _ = tokio::time::sleep(w.scheduler_delay()) => {}
                    _ = wakeup.notified() => {}
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
                let (w, halt) = (w.clone(), stop.clone());
                ticks.fetch_add(1, Ordering::Relaxed);
                let result = tokio::task::spawn_blocking(move || {
                    w.tick_on_host(None, || halt.load(Ordering::Relaxed))
                })
                .await
                .unwrap();
                if let Err(error) = result {
                    let context = json!(error.context).to_string();
                    let context: String = context.chars().take(400).collect();
                    eprintln!("tick: {} {context}", error.code);
                }
            }
        }
    });
    // What the start itself costs is not part of the running cost.
    tokio::time::sleep(Duration::from_secs(number("WARMUP", 8))).await;
    let count = || {
        (
            cpu_ms(),
            stored(&db, "SELECT coalesce(max(id),0) FROM events"),
            stored(&db, "SELECT count(*) FROM governance_records"),
            stored(&db, "SELECT count(*) FROM conversation_events"),
            writer.written.load(Ordering::Relaxed),
            writer.polls.load(Ordering::Relaxed),
            ticks.load(Ordering::Relaxed),
            writer.answered.load(Ordering::Relaxed),
        )
    };
    let before = count();
    let began = Instant::now();
    eprintln!("window: begin {}", wall_time_ms());
    tokio::time::sleep(window).await;
    let seconds = began.elapsed().as_secs_f64();
    let after = count();
    eprintln!("window: end {}", wall_time_ms());
    // How long the end of the turn takes to reach its step.
    writer.ending.store(true, Ordering::Relaxed);
    let ended = Instant::now();
    let status = || {
        db.query_row(
            "SELECT t.status,json_extract(s.data,'$.status') FROM turns t,workflow_display_steps s
             WHERE t.id=?1 AND s.execution_id=?2",
            [&turn, &execution],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .unwrap()
    };
    let (mut turn_ms, mut step_ms) = (None, None);
    while step_ms.is_none() && ended.elapsed() < Duration::from_secs(20) {
        let (turn, step) = status();
        if turn != "running" && turn_ms.is_none() {
            turn_ms = Some(ended.elapsed().as_millis() as u64);
        }
        if step != "running" {
            step_ms = Some(ended.elapsed().as_millis() as u64);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    stop.store(true, Ordering::Relaxed);
    scheduler.await.unwrap();
    println!(
        "{}",
        json!({
            "seconds": seconds,
            "cpu_ms_per_second": after.0.zip(before.0).map(|(end, start)| (end - start) / seconds),
            "events": after.1 - before.1,
            "records": after.2 - before.2,
            "messages_stored": after.3 - before.3,
            "messages_written": after.4 - before.4,
            "polls": after.5 - before.5,
            "ticks": after.6 - before.6,
            "calls_answered": after.7 - before.7,
            "turn_end_ms": turn_ms,
            "step_end_ms": step_ms,
            "last_status": status(),
            "unexpected": *writer.unexpected.lock().unwrap(),
        })
    );
}
