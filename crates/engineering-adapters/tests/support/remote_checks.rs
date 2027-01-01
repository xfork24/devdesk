//! The step that reads remote CI waits for it, says what it waits for, and continues by itself.
use super::*;
use devdesk_engineering::{PullRequests, RemoteChecksRequest};

const CANDIDATE: &str = "1111111111111111111111111111111111111111";
const TARGET: &str = "2222222222222222222222222222222222222222";

/// GitHub Actions that end when the test says so, for the commit the test names.
struct RemoteCi {
    finished_commit: Mutex<Option<String>>,
    asked: Mutex<Vec<RemoteChecksRequest>>,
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
            json!({"repository":request.repository,"commit":commit,"conclusion":"failure",
                "runs":[{"name":"rust","conclusion":"failure"}]})
        }))
    }
    fn remote_checks_progress(&self, _: &str) -> Option<Value> {
        Some(json!({"commit":CANDIDATE,"reason":"rust：linux 进行中"}))
    }
}
struct WithWorkflows;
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
        let directory = tempfile::tempdir().unwrap();
        let mut engine = engine(directory.path());
        let ci = Arc::new(RemoteCi {
            finished_commit: Mutex::new(None),
            asked: Mutex::new(vec![]),
        });
        devdesk_engineering::set_engine_git(&mut engine, Arc::new(WithWorkflows));
        devdesk_engineering::set_engine_pull_requests(&mut engine, Some(ci.clone()));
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
            "target_revision":TARGET,"revision":CANDIDATE,"tree":"4".repeat(40),
            "workspace_id":project,"owner_id":project,"operation_id":id(),
            "pull_request":{"repository":"example/devdesk","number":7,
                "url":"https://github.com/example/devdesk/pull/7","head_branch":"devdesk/work",
                "base_branch":"main","head":CANDIDATE,"base":TARGET,"merged":false,
                "merge_commit":null,"marker":"fixture"}});
        let template = publish(
            &engine,
            json!({"schema_version":6,"stages":[{"key":"work","name":"交付"}],
                "steps":[{"key":"remote_ci","name":"读取远端 CI","stage":"work",
                    "executor":{"type":"tool","tool_ref":"engineering-tool-delivery-checks:1",
                        "arguments":{"publication":{"type":"constant","value":publication}}},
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
        drive(&engine, 3);
        Self {
            _directory: directory,
            engine,
            ci,
            root,
        }
    }
    fn step(&self) -> Value {
        self.engine
            .query("workflow.inspect", &json!({"id":self.root}), 4)
            .unwrap()["steps"][0]
            .clone()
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
            .next()
            .unwrap()
            .clone()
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
}

#[test]
fn a_receipt_of_another_commit_is_refused() {
    let run = Run::started();
    *run.ci.finished_commit.lock().unwrap() = Some("5".repeat(40));
    drive(&run.engine, 3);
    let call = run.call();
    assert_ne!(call["status"], "succeeded", "{call}");
    assert!(
        call["error"].to_string().contains("不属于冻结的候选提交"),
        "{call}"
    );
}

#[test]
fn a_stopped_workflow_no_longer_waits_for_remote_ci() {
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
    assert_ne!(run.call()["status"], "succeeded");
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
