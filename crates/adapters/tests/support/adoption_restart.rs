//! Stop the real SQLite writer after each durable boundary, before the caller
//! can observe success. Only the provider observations come from a fixture.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command as Process, Stdio},
};

const CHILD: &str = "DEVDESK_T09_CHILD";
struct Checkpoint {
    inner: Arc<dyn ProjectStore>,
    key: String,
    phase: String,
}
fn ready() -> ! {
    println!("ready-for-kill");
    std::io::stdout().flush().unwrap();
    std::thread::park_timeout(std::time::Duration::from_secs(30));
    panic!("parent never terminated child")
}
delegate_aux_store_ports!(Checkpoint);
impl ResourceCommitStore for Checkpoint {
    fn root(&self) -> String {
        self.inner.root()
    }
    fn snapshot(&self) -> Result<ProjectState> {
        self.inner.snapshot()
    }
    delegated_resource_commit_store!();
    fn submit_changes(
        &self,
        p: &concurrency::PreparedChangeSet,
    ) -> Result<concurrency::CommitOutcome> {
        let result = self.inner.submit_changes(p)?;
        if result.applied
            && p.changes.iter().any(|c| {
                let data = &c.value["data"];
                c.resource.id == self.key
                    && match self.phase.as_str() {
                        "review" => data["review_execution_id"].is_string(),
                        "adopt" => {
                            data["adoption"]["selection_id"].is_string()
                                && data["use_execution_id"].is_null()
                        }
                        "use" => data["use_execution_id"].is_string(),
                        "ack" => {
                            data["feedback_output"].is_object() && data["status"] == "finished"
                        }
                        _ => false,
                    }
            })
        {
            ready();
        }
        Ok(result)
    }
}
#[test]
fn t09_five_abrupt_stops_preserve_ledger_history_and_rollback() {
    if std::env::var_os(CHILD).is_none() {
        return adoption_history(Some("restart"), Some(34), false);
    }
    let (dir, key, phase): (std::path::PathBuf, String, String) =
        serde_json::from_str(&std::io::stdin().lock().lines().next().unwrap().unwrap()).unwrap();
    // The child must install the same L1 configuration providers as the parent.
    let mut adapters = runtime::adapters();
    adapters.harness = Arc::new(Acknowledgement(key.clone(), Default::default()));
    let store = Arc::new(SqliteStore::open_fixture(&dir).unwrap());
    if phase == "pack" {
        store.maintain_terminal_history().unwrap();
        ready();
    }
    let e = Engine::new(
        Arc::new(Checkpoint {
            inner: store,
            key: key.clone(),
            phase,
        }),
        Arc::new(FileArtifacts::new(dir.clone())),
        adapters,
    )
    .with_tool_executor(Arc::new(NativeTools::new(&dir).unwrap()));
    for _ in 0..260 {
        drive_manager(&e);
        let r = e
            .query(
                "query.workflow_improvement",
                &json!({"project_id":e.store.project_id(),"id":key}),
                0,
            )
            .unwrap();
        assert_ne!(r["data"]["status"], "blocked", "{}", r["data"]["reason"]);
    }
    panic!("failed to reach requested checkpoint");
}

pub(super) fn stop(dir: &Path, key: &str, phase: &str) {
    let mut child = Process::new(std::env::current_exe().unwrap())
        .args(["--nocapture", "t09_five_abrupt_stops"])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{}", json!([dir, key, phase])).unwrap();
    let marked = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .any(|line| line.unwrap().contains("ready-for-kill"));
    if marked {
        child.kill().unwrap();
    }
    let result = child.wait().unwrap();
    assert!(marked && !result.success(), "{phase} {result:?}");
    eprintln!("T09 {phase} {result:?}");
}

// A downstream consumer outside the five paired cases still depends on the
// previous token. Read the produced delivery, not the configured argument.
pub(super) fn legacy_contract(e: &Engine, project: &str, workflow: &str) -> (Id, Value) {
    let row = cmd(
        e,
        "workflow.start",
        Some(project),
        json!({"inputs":{"scenario":{"id":"legacy-consumer"}}}),
    )
    .unwrap();
    let id = row["id"].as_str().unwrap();
    for _ in 0..10 {
        drive_manager(e);
        let run = runtime(e, id);
        let facts = &run["runtime"];
        if facts["status"] == "completed" {
            assert_eq!(facts["workflow_ref"], workflow);
            let output = facts["steps"][0]["outputs"]["receipt"].as_str().unwrap();
            let state = e.store.snapshot().unwrap();
            let proof = state.configuration(output).unwrap();
            assert_eq!(proof.data["execution_id"], facts["steps"][0]["id"]);
            return (
                output.to_owned(),
                proof.data["value"]["inputs"]["probe"].clone(),
            );
        }
    }
    panic!("no completed receipt");
}
