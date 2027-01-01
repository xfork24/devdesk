//! The step that reads remote CI waits for it, says what it waits for, and continues by itself.
use super::*;
use devdesk_engineering::{PullRequests, RemoteChecksRequest};

const CANDIDATE: &str = "1111111111111111111111111111111111111111";
const TARGET: &str = "2222222222222222222222222222222222222222";
const TREE: &str = "4444444444444444444444444444444444444444";

/// GitHub Actions that end when the test says so, for the commit the test names.
struct RemoteCi {
    finished_commit: Mutex<Option<String>>,
    conclusion: &'static str,
    asked: Mutex<Vec<RemoteChecksRequest>>,
    stopped: Mutex<Vec<String>>,
}
impl PullRequests for RemoteCi {
    fn identity(&self) -> String {
        "fixture".into()
    }
    fn ensure(&self, _: &ChangeRequestParams) -> Result<ChangeRequestReceipt> {
        panic!("reading CI never opens a pull request")
    }
    fn read(&self, _: &ChangeRequestParams) -> Result<ChangeRequestReceipt> {
        panic!("reading CI never reads a pull request")
    }
    fn remote_checks(&self, _: &str, request: &RemoteChecksRequest) -> Result<Option<Value>> {
        self.asked.lock().unwrap().push(request.clone());
        Ok(self.finished_commit.lock().unwrap().as_ref().map(|commit| {
            json!({"repository":request.repository,"commit":commit,"conclusion":self.conclusion,
                "summary":"1 个工作流","runs":[{"name":"rust","conclusion":self.conclusion}]})
        }))
    }
    fn stop_remote_checks(&self, call: &str) {
        self.stopped.lock().unwrap().push(call.into());
    }
    fn remote_checks_progress(&self, _: &str) -> Option<Value> {
        Some(json!({"commit":CANDIDATE,"reason":"rust：linux 进行中"}))
    }
}
/// A repository with workflows, and the tree of the published head.
struct WithWorkflows(&'static str);
impl devdesk_engineering::ports::Git for WithWorkflows {
    fn candidate(&self, _: &RepositoryContext, _: &str, _: &str, _: &str) -> Result<String> {
        panic!("reading CI never makes a candidate")
    }
    fn advance(&self, _: &RepositoryContext, _: &str, _: &str, _: &str, _: &str) -> Result<String> {
        panic!("reading CI never advances a target")
    }
    fn has_path(&self, _: &RepositoryContext, revision: &str, path: &str) -> Result<bool> {
        assert_eq!(path, ".github/workflows");
        Ok(revision == TARGET)
    }
    fn commit_tree(&self, _: &RepositoryContext, revision: &str) -> Result<String> {
        assert_eq!(revision, CANDIDATE, "only the head needs a look");
        Ok(self.0.into())
    }
}

struct Run {
    _directory: tempfile::TempDir,
    engine: Engine,
    ci: Arc<RemoteCi>,
    root: Id,
}
impl Run {
    /// A workflow of the project that published `CANDIDATE` and now reads its remote CI.
    fn started() -> Self {
        let run = Self::of(CANDIDATE, TREE, "failure", None);
        drive(&run.engine, 3);
        run
    }
    /// The same before its first step, for a merge candidate `revision` and a head with the tree `head_tree`.
    fn of(
        revision: &str,
        head_tree: &'static str,
        conclusion: &'static str,
        github: Option<Arc<dyn PullRequests>>,
    ) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let mut engine = engine(directory.path());
        let ci = Arc::new(RemoteCi {
            finished_commit: Mutex::new(None),
            conclusion,
            asked: Mutex::new(vec![]),
            stopped: Mutex::new(vec![]),
        });
        devdesk_engineering::set_engine_git(&mut engine, Arc::new(WithWorkflows(head_tree)));
        let github = github.unwrap_or_else(|| ci.clone());
        devdesk_engineering::set_engine_pull_requests(&mut engine, Some(github));
        let project = command(
            &engine,
            "project.create",
            None,
            json!({"title":"读取远端 CI"}),
        )
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let publication = json!({"source_revision":"3".repeat(40),"source_branch":"devdesk/work",
            "target_revision":TARGET,"revision":revision,"tree":TREE,
            "workspace_id":project,"owner_id":project,"operation_id":id(),
            "pull_request":{"repository":"example/devdesk","number":7,
                "url":"https://github.com/example/devdesk/pull/7","head_branch":"devdesk/work",
                "base_branch":"main","head":CANDIDATE,"base":TARGET,"merged":false,
                "merge_commit":null,"marker":"fixture"}});
        let template = publish(
            &engine,
            json!({"schema_version":6,"stages":[{"key":"work","name":"交付"}],
                "steps":[{"key":"remote_ci","name":"读取远端 CI","stage":"work",
                    "executor":{"type":"tool","tool_ref":"engineering-tool-delivery-checks:2",
                        "arguments":{"publication":{"type":"constant","value":publication}}},
                    "outputs":{"receipt":{"delivery_ref":"fixture-delivery-object:1"}}},
                    {"key":"capture","name":"封存资料","stage":"work",
                    "executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
                        "arguments":{"material":{"type":"constant","value":{"source":"input"}}}},
                    "outputs":{"receipt":{"delivery_ref":"fixture-delivery-object:1"}}}]}),
        );
        let root = command(
            &engine,
            "workflow.start",
            Some(&project),
            json!({"workflow_ref":template["id"],"role_agent_bindings":{}}),
        )
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        engine
            .store
            .seed_fixture_state(None, &mut |state| {
                state.projects[0].workspace_definition = Some(Workspace {
                    repository: "example/devdesk".into(),
                    path: "/fixture/repository".into(),
                    mainline: "main".into(),
                });
                workspace_waits::main_head(state, &project)?;
                let worktree = RepositoryWorktree {
                    id: project.clone(),
                    project_id: project.clone(),
                    owner_id: project.clone(),
                    kind: WorkspaceSlotKind::Mainline,
                    branch: "main".into(),
                    path: "/fixture/repository".into(),
                    base: TARGET.into(),
                    operation_id: id(),
                };
                push_extension_row(state, "workspace", &worktree)?;
                push_extension_row(
                    state,
                    "operation",
                    &RepositoryOperation {
                        id: worktree.operation_id.clone(),
                        project_id: project.clone(),
                        action: RepositoryAction::CreateWorktree {
                            owner: project.clone(),
                            worktree_kind: WorkspaceSlotKind::Mainline,
                            base: TARGET.into(),
                            branch: None,
                        },
                        status: RepositoryOperationStatus::Completed,
                        receipt: Some(RepositoryReceipt::WorkspaceSlot { worktree }),
                        reason: String::new(),
                        revision: 1,
                    },
                )?;
                // The receipt of the step that opened the pull request in this workflow.
                let mut opened = state.configuration(&root).unwrap().clone();
                opened.id = id();
                opened.r#type = "platform_call".into();
                opened.definition_id = opened.id.clone();
                opened.refs.clear();
                opened.data = json!({"status":"succeeded","handler":"git.delivery.open",
                    "root_instance_id":root,"receipt":publication,
                    "receipt_digest":configuration_hash(&publication)});
                opened.content_hash = content_digest(&opened.refs, &opened.data);
                state.governance.push(opened);
                Ok(Value::Null)
            })
            .unwrap();
        Self {
            _directory: directory,
            engine,
            ci,
            root,
        }
    }
    fn inspect(&self) -> Value {
        self.engine
            .query("workflow.inspect", &json!({"id":self.root}), 4)
            .unwrap()
    }
    fn step_named(&self, key: &str) -> Value {
        let view = self.inspect();
        let mut steps = view["steps"].as_array().unwrap().iter();
        steps.find(|step| step["step"] == key).unwrap().clone()
    }
    fn step(&self) -> Value {
        self.step_named("remote_ci")
    }
    /// What the workflow page shows about the step.
    fn page(&self) -> Value {
        let view = self
            .engine
            .query("query.workflow_instance", &json!({"id":self.root}), 4)
            .unwrap();
        view["completion_status"]
            .as_object()
            .unwrap()
            .values()
            .find(|line| line.get("waiting").is_some())
            .cloned()
            .unwrap_or_default()
    }
    fn call(&self) -> Value {
        let state = self.engine.store.snapshot().unwrap();
        state
            .governance
            .iter()
            .find(|row| {
                row.r#type == "platform_call" && row.data["handler"] == "git.delivery.checks"
            })
            .expect("the step asked for remote CI")
            .data
            .clone()
    }
}

#[test]
fn a_step_waits_for_remote_ci_says_why_and_continues_by_itself() {
    let run = Run::started();
    let waiting = run.step();
    assert_eq!(waiting["execution"]["status"], "running", "{}", run.call());
    assert_eq!(waiting["publication"]["kind"], "remote_ci", "{waiting}");
    assert_eq!(
        waiting["publication"]["waiting"]["reason"],
        "rust：linux 进行中"
    );
    // The page of the workflow says the same on the line of the step.
    assert_eq!(run.page()["waiting"]["reason"], "rust：linux 进行中");
    let asked = run.ci.asked.lock().unwrap().clone();
    assert!(asked.len() > 1, "a waiting step asks again");
    assert!(asked.iter().all(|request| {
        request.repository == "example/devdesk"
            && request.commit == CANDIDATE
            && request.has_workflows
    }));

    *run.ci.finished_commit.lock().unwrap() = Some(CANDIDATE.into());
    drive(&run.engine, 3);
    let done = run.step();
    assert_eq!(done["execution"]["status"], "completed", "{}", run.call());
    assert!(done.get("publication").is_none_or(Value::is_null));
    assert!(run.page().get("waiting").is_none());
    assert_eq!(done["retry_count"], 0);
    let receipt = run.call()["receipt"].clone();
    // A red CI is evidence for the reviewers, not a failure of the step that read it.
    assert_eq!(receipt["conclusion"], "failure");
    assert_eq!(receipt["candidate_revision"], CANDIDATE);
    assert_eq!(receipt["covers_candidate"], true);
}

#[test]
fn a_success_of_the_head_does_not_pass_a_candidate_with_a_newer_target() {
    // The target moved on. The candidate merges both, and GitHub only ran for the head.
    let (merged, head_tree) = (
        "6666666666666666666666666666666666666666",
        "5555555555555555555555555555555555555555",
    );
    for (reported, expected) in [
        ("success", "inconclusive"),
        ("failure", "failure"),
        ("none", "none"),
    ] {
        let run = Run::of(merged, head_tree, reported, None);
        *run.ci.finished_commit.lock().unwrap() = Some(CANDIDATE.into());
        drive(&run.engine, 3);
        let receipt = run.call()["receipt"].clone();
        assert_eq!(receipt["conclusion"], expected, "{}", run.call());
        assert_eq!(receipt["covers_candidate"], false);
        assert_eq!(receipt["commit"], CANDIDATE);
        assert_eq!(receipt["commit_tree"], head_tree);
        assert_eq!(receipt["candidate_revision"], merged);
        assert_eq!(receipt["candidate_tree"], TREE);
        // The reader learns which commit was tested without comparing the fields.
        let summary = receipt["summary"].as_str().unwrap();
        assert!(
            summary.contains(CANDIDATE) && summary.contains(merged),
            "{summary}"
        );
    }
    // The same content in another commit is the same evidence.
    let run = Run::of(merged, TREE, "success", None);
    *run.ci.finished_commit.lock().unwrap() = Some(CANDIDATE.into());
    drive(&run.engine, 3);
    let receipt = run.call()["receipt"].clone();
    assert_eq!(receipt["conclusion"], "success");
    assert_eq!(receipt["covers_candidate"], true);
}

/// The real GitHub adapter with a `gh` that needs 24 seconds for an answer. Its environment
/// belongs to a process, so the test runs itself again in one of its own.
#[test]
#[cfg(unix)]
fn a_slow_github_does_not_hold_up_other_platform_calls() {
    use std::{os::unix::fs::PermissionsExt, time::Instant};
    const KEY: &str = "DEVDESK_TEST_SLOW_GITHUB";
    if std::env::var_os(KEY).is_none() {
        let stub = tempfile::tempdir().unwrap();
        let gh = stub.path().join("gh");
        std::fs::write(&gh, "#!/bin/sh\nsleep 24\nexit 1\n").unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var("PATH").unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "remote_checks::a_slow_github_does_not_hold_up_other_platform_calls",
                "--nocapture",
            ])
            .env(KEY, "1")
            .env("PATH", format!("{}:{path}", stub.path().display()))
            .env("DEVDESK_GITHUB_LOCAL_AUTH", "environment")
            .env("GH_TOKEN", "fixture")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let github = Arc::new(devdesk_engineering_adapters::github::GitHubPullRequests::default());
    let run = Run::of(CANDIDATE, TREE, "success", Some(github));
    let start = Instant::now();
    drive(&run.engine, 3);
    let taken = start.elapsed();
    assert!(
        taken.as_secs() < 20,
        "the scheduler waited for GitHub: {taken:?}"
    );
    assert_eq!(
        run.step_named("capture")["execution"]["status"],
        "completed"
    );
    let reading = run.step();
    assert_eq!(reading["execution"]["status"], "running", "{}", run.call());
    assert!(reading["publication"]["waiting"]["reason"].is_string());
}

#[test]
fn a_receipt_of_another_commit_is_refused() {
    let run = Run::started();
    *run.ci.finished_commit.lock().unwrap() = Some("5".repeat(40));
    drive(&run.engine, 3);
    let call = run.call();
    assert_ne!(call["status"], "succeeded", "{call}");
    assert!(
        call["error"]
            .to_string()
            .contains("与冻结的 PR 头提交或合入候选不符"),
        "{call}"
    );
}

#[test]
fn a_workflow_cancelled_while_it_waits_for_remote_ci_ends() {
    let run = Run::started();
    command(
        &run.engine,
        "workflow.cancel",
        Some(&run.root),
        json!({"reason":"不再需要"}),
    )
    .unwrap();
    drive(&run.engine, 2);
    let asked = run.ci.asked.lock().unwrap().len();
    *run.ci.finished_commit.lock().unwrap() = Some(CANDIDATE.into());
    drive(&run.engine, 2);
    assert_eq!(run.ci.asked.lock().unwrap().len(), asked);
    assert_eq!(run.call()["status"], "cancelled", "{}", run.call());
    // The adapter stops to read for it.
    assert!(!run.ci.stopped.lock().unwrap().is_empty());
    let ended = instance(&run.engine, &json!(run.root));
    assert_eq!(ended["status"], "cancelled", "{ended}");
    assert_eq!(run.step()["execution"]["status"], "cancelled");
    assert!(run.page().get("waiting").is_none());
}

#[test]
fn a_paused_workflow_keeps_its_wait_for_remote_ci() {
    let run = Run::started();
    command(&run.engine, "workflow.pause", Some(&run.root), json!({})).unwrap();
    drive(&run.engine, 2);
    assert_eq!(run.call()["status"], "running", "{}", run.call());
    command(&run.engine, "workflow.resume", Some(&run.root), json!({})).unwrap();
    *run.ci.finished_commit.lock().unwrap() = Some(CANDIDATE.into());
    drive(&run.engine, 4);
    assert_eq!(
        run.step()["execution"]["status"],
        "completed",
        "{}",
        run.call()
    );
}

#[test]
fn a_step_stopped_while_its_workflow_is_paused_stops_to_wait_for_remote_ci() {
    let run = Run::started();
    command(&run.engine, "workflow.pause", Some(&run.root), json!({})).unwrap();
    drive(&run.engine, 1);
    let execution = run.step()["execution"]["id"].as_str().unwrap().to_owned();
    command(
        &run.engine,
        "workflow.execution.stop",
        Some(&run.root),
        json!({"execution_id":execution,"reason":"这一步不再需要"}),
    )
    .unwrap();
    drive(&run.engine, 2);
    assert_eq!(run.call()["status"], "cancelled", "{}", run.call());
    drive(&run.engine, 2);
    let step = run.step();
    assert_eq!(step["execution"]["status"], "cancelled", "{step}");
    // Only the step ended. The workflow is still paused and can go on.
    assert_eq!(instance(&run.engine, &json!(run.root))["paused"], true);
}
