//! Explicit local integration scene: real Host scheduler, Git, Docker, SQLite and artifacts.
//! No model, credentials, network service or business Feature is used.
use super::*;
use std::time::{Duration, Instant};

fn git(path: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Workflow probe",
            "-c",
            "user.email=probe@localhost",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-C",
        ])
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

#[test]
#[ignore = "explicit actual Git/Docker workflow; DEVDESK_WORKFLOW_LIVE_OUTPUT must be a new directory"]
fn actual_git_docker_workflow_handoffs() {
    let output = PathBuf::from(
        std::env::var_os("DEVDESK_WORKFLOW_LIVE_OUTPUT").expect("evidence directory"),
    );
    std::fs::create_dir(&output).expect("new evidence directory");
    let root = output.join("data");
    let w = Workspace::open(&root).unwrap();
    let root = PathBuf::from(w.global.root());
    let packages = w.domain_packages().unwrap();
    let installed = packages
        .install(include_bytes!(
            "../../../../../tests/fixtures/domain-packages/software-development-current.zip"
        ))
        .unwrap();
    let digest = installed["digest"].as_str().unwrap();
    packages
        .activate(digest, 0, |_| Ok(()), |_| Ok(()))
        .unwrap();
    let project = tests::create(&w, "Dedicated workflow transport probe");
    packages.bind_project(&project, digest).unwrap();
    let e = w.project_engine(Some(&project)).unwrap();
    crate::test_runtime::install_software_domain(&e);
    let command = |method: &str, target: Option<&str>, payload: Value| {
        let state = e.store.snapshot().unwrap();
        let global = w.global.snapshot().unwrap();
        let revision = target.and_then(|id| {
            state
                .configuration(id)
                .ok()
                .map(|r| r.revision)
                .or_else(|| {
                    state
                        .projects
                        .iter()
                        .find(|p| p.id == id)
                        .map(|p| p.revision)
                })
                .or_else(|| global.configuration(id).ok().map(|r| r.revision))
        });
        w.dispatch(method,json!({"project_id":project,"command_id":id(),"target":target,"expected_revision":revision,"payload":payload})).unwrap()
    };
    let repo = SqliteStore::project_path(&root, &project)
        .unwrap()
        .join("repository");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("probe.test.mjs"), "import {test} from 'node:test'; import assert from 'node:assert/strict'; test('actual frozen workflow input',()=>assert.equal(2+3,5));\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "isolated workflow probe input"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let adapter = devdesk_engineering_adapters::CliGit::new(&root).unwrap();
    let work = adapter
        .prepare_mainline(&project, "integration-main", &base, &id())
        .unwrap();
    // Seed the dedicated local scene from actual Git receipts. There is no local-repository
    // onboarding RPC; the production GitHub onboarding flow is outside this credential-free test.
    e.store
        .seed_fixture_state(None, &mut |s| {
            let p = s.projects.iter_mut().find(|p| p.id == project).unwrap();
            p.workspace_definition = Some(devdesk_domain::Workspace {
                repository: "probe/local".into(),
                path: repo.to_string_lossy().into(),
                mainline: "integration-main".into(),
            });
            devdesk_engineering::push_extension_row(
                s,
                "revision",
                &devdesk_engineering::GitHead {
                    id: format!("main:{project}"),
                    project_id: project.clone(),
                    revision: base.clone(),
                },
            )?;
            let wt = devdesk_engineering::RepositoryWorktree {
                id: work.owner.clone(),
                owner_id: work.owner.clone(),
                project_id: project.clone(),
                kind: devdesk_engineering::WorkspaceSlotKind::Mainline,
                branch: work.branch.clone(),
                path: work.path.clone(),
                base: base.clone(),
                operation_id: work.operation.clone(),
            };
            devdesk_engineering::push_extension_row(
                s,
                "operation",
                &devdesk_engineering::RepositoryOperation {
                    id: work.operation.clone(),
                    project_id: project.clone(),
                    action: devdesk_engineering::RepositoryAction::CreateWorktree {
                        owner: work.owner.clone(),
                        worktree_kind: devdesk_engineering::WorkspaceSlotKind::Mainline,
                        base: base.clone(),
                        branch: None,
                    },
                    status: devdesk_engineering::RepositoryOperationStatus::Completed,
                    receipt: Some(devdesk_engineering::RepositoryReceipt::WorkspaceSlot {
                        worktree: wt.clone(),
                    }),
                    reason: String::new(),
                    revision: 1,
                },
            )?;
            devdesk_engineering::push_extension_row(s, "workspace", &wt)?;
            Ok(Value::Null)
        })
        .unwrap();
    std::fs::write(
        Path::new(&work.path).join("note.txt"),
        "actual snapshot input\n",
    )
    .unwrap();
    let mut steps = vec![
        json!({"key":"current","name":"Read actual Git revision","stage":"probe","executor":{"type":"tool","tool_ref":"engineering-tool-workspace-current:2","arguments":{}},"outputs":{"workspace":{"delivery_ref":crate::test_runtime::shipped("software-development.delivery-workspace-snapshot")}}}),
        json!({"key":"snapshot","name":"Freeze actual Git files","stage":"probe","dependencies":["current"],"executor":{"type":"tool","tool_ref":"engineering-tool-checkpoint:2","arguments":{"workspace":{"type":"source","source":{"step":"current","port":"workspace"}},"allowed_paths":{"type":"constant","value":["note.txt"]},"include_diff":{"type":"constant","value":false}}},"outputs":{"workspace":{"delivery_ref":crate::test_runtime::shipped("software-development.delivery-code-checkpoint")}}}),
    ];
    for n in 0..6 {
        steps.push(json!({"key":format!("docker_{n}"),"name":format!("Actual Docker test {n}"),"stage":"probe","dependencies":[if n==0 {"snapshot".into()}else{format!("docker_{}",n-1)}],"executor":{"type":"tool","tool_ref":"engineering-tool-tests-run:4","arguments":{"workspace":{"type":"source","source":{"step":"snapshot","port":"workspace"}},"recipe":{"type":"constant","value":{"runner":"node_test","files":["probe.test.mjs"],"timeout_seconds":30}}}},"outputs":{"report":{"delivery_ref":crate::test_runtime::shipped("software-development.delivery-independent-test-report")}},"completion":{"op":"equals","source":{"step":format!("docker_{n}"),"port":"report","pointer":"/status"},"value":"succeeded"}}));
    }
    let defaults = w
        .dispatch("query.configuration_defaults", json!({}))
        .unwrap();
    let draft = command(
        "workflow.create",
        None,
        json!({"name":"Actual Git Docker handoffs","scope":format!("project:{project}"),"document":{"schema_version":6,"orchestrator_role_ref":defaults["orchestrator_role_ref"],"scheduling":{"max_actions_per_tick":8,"max_concurrency":1,"lease_seconds":60},"stages":[{"key":"probe","name":"Transport probe"}],"steps":steps}}),
    );
    let published = command("workflow.publish", draft["id"].as_str(), json!({}));
    command(
        "project.configuration.update",
        Some(&project),
        json!({"workflow_ref":published["id"],"role_agent_bindings":defaults["role_agent_bindings"],"harness_permission_ref":defaults["harness_permission_ref"]}),
    );
    // A fresh CI machine may need to build the managed image. Only time the workflow.
    w.ensure_runtime(HarnessProvider::Codex, None).unwrap();
    let run = command(
        "workflow.start",
        Some(&project),
        json!({"workflow_ref":published["id"],"orchestration":{"mode":"rust"}}),
    );
    let started = Instant::now();
    let mut ticks = vec![];
    loop {
        let trace = performance::Trace::start();
        let result = w.tick(|| false);
        let measurement = trace.finish();
        assert!(
            measurement["spans"]["runtime.evaluate_workflows"].is_null(),
            "workflow evaluation runs in the bounded background worker, never the scheduler polling thread"
        );
        ticks.push(json!({"elapsed_ms":started.elapsed().as_secs_f64()*1000.0,"result":result.as_ref().err(),"measurement":measurement}));
        std::fs::write(
            output.join("ticks.json"),
            serde_json::to_vec(&ticks).unwrap(),
        )
        .unwrap();
        result.unwrap();
        let state = e.store.snapshot().unwrap();
        let row = state.configuration(run["id"].as_str().unwrap()).unwrap();
        std::fs::write(
            output.join("workflow.json"),
            serde_json::to_vec_pretty(&row).unwrap(),
        )
        .unwrap();
        assert!(
            !row.data["steps"].as_array().unwrap().iter().any(|s| [
                "failed",
                "needs_reconciliation",
                "cancelled"
            ]
            .contains(&s["status"].as_str().unwrap_or(""))),
            "{}",
            row.data["steps"]
        );
        if row.data["status"] == "completed" {
            let calls: Vec<_> = state
                .governance
                .iter()
                .filter(|r| r.r#type == "platform_call")
                .collect();
            assert_eq!(calls.len(), 8);
            assert!(calls.iter().all(|r| r.data["status"] == "succeeded"));
            assert!(state.turns.is_empty(), "no model turns in this scene");
            std::fs::write(
                output.join("calls.json"),
                serde_json::to_vec_pretty(&calls).unwrap(),
            )
            .unwrap();
            let decisions: Vec<_> = state
                .governance
                .iter()
                .filter(|r| r.r#type == "workflow_decision")
                .collect();
            assert!(
                decisions
                    .iter()
                    .filter(|r| ["dispatch", "accept", "complete"]
                        .contains(&r.data["operation"].as_str().unwrap_or("")))
                    .all(|r| r.data["actor"]["kind"] == "driver")
            );
            std::fs::write(
                output.join("decisions.json"),
                serde_json::to_vec_pretty(&decisions).unwrap(),
            )
            .unwrap();
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(180),
            "actual workflow deadline"
        );
        std::thread::sleep(Duration::from_millis(75));
    }
    w.background.drain(|| false).unwrap();
    // A test-only project has no session directory. Simulate a failed local
    // scratch removal after the platform recorded a completed cleanup.
    let execution = SqliteStore::project_path(&root, &project)
        .unwrap()
        .join("execution");
    assert!(!execution.join("sessions").exists());
    assert!(!execution.join("isolated-dependency-cache").exists());
    let tests = execution.join("tests");
    // Read-only reconciliation can finish a test without writing result.json.
    // Bind every cleanup to its durable receipt, even when all local caches are absent.
    let jobs = |state: &ProjectState| {
        let mut jobs = std::collections::BTreeMap::new();
        for cleanup in state
            .governance
            .iter()
            .filter(|r| r.r#type == "platform_test_cleanup")
        {
            assert_eq!(cleanup.data["status"], "completed");
            let request = &cleanup.data["request"];
            let operation = request["operation_id"].as_str().unwrap();
            let call = state
                .governance
                .iter()
                .find(|r| {
                    r.r#type == "platform_call"
                        && r.data["handler"] == "tests.run"
                        && r.data["receipt"]["operation_id"] == operation
                })
                .expect("each cleanup needs its own test call");
            assert_eq!(
                call.data["observation_id"],
                cleanup.data["proof"]["resource"]["id"]
            );
            let receipt = &call.data["receipt"];
            assert_eq!(receipt["candidate"], request["candidate"]);
            assert_eq!(receipt["writer_revoked"], true);
            let job = tests.join(operation);
            let metadata = std::fs::read(job.join("job.json")).unwrap();
            let path = job.join("result.json");
            let local = path
                .try_exists()
                .unwrap()
                .then(|| std::fs::read(path).unwrap());
            if let Some(bytes) = &local {
                assert_eq!(&serde_json::from_slice::<Value>(bytes).unwrap(), receipt);
            }
            assert!(
                jobs.insert(job, (metadata, local, receipt.clone()))
                    .is_none()
            );
        }
        assert_eq!(jobs.len(), 6);
        jobs
    };
    let before = jobs(&e.store.snapshot().unwrap());
    for job in before.keys() {
        std::fs::create_dir_all(job.join("state/runtime")).unwrap();
    }
    let unknown = tests.join(devdesk_core::id()).join("state");
    std::fs::create_dir_all(&unknown).unwrap();
    drop(e);
    drop(w);
    let store = SqliteStore::open_project(&root, &project).unwrap();
    store.maintain_runtime_storage(&root);
    assert!(before.keys().all(|job| !job.join("state/runtime").exists()));
    assert!(unknown.exists());
    assert_eq!(jobs(&store.snapshot().unwrap()), before);
    println!(
        "actual workflow completed in {:.3}s; {} ticks; evidence {}",
        started.elapsed().as_secs_f64(),
        ticks.len(),
        output.display()
    );
}

/// Local-only setup for two synthetic decision points. The production scheduler
/// and real manager take over when the private Host is restarted.
#[test]
#[ignore = "requires an offline isolated PLAN-3 project prepared by the live probe"]
fn prepare_silent_approval_probe() {
    use devdesk_core::{Command, InvocationContext, extension_runtime::WorkflowHeaderFacts};
    let path = PathBuf::from(std::env::var_os("DEVDESK_APPROVAL_PROBE").unwrap());
    let w = Workspace::open(&path.join("data")).unwrap();
    let name = std::env::var("DEVDESK_APPROVAL_CASE").unwrap();
    assert!(matches!(name.as_str(), "direct" | "delegated"));
    let load = |suffix: &str| -> Value {
        serde_json::from_slice(&std::fs::read(path.join(format!("{name}-{suffix}.json"))).unwrap())
            .unwrap()
    };
    let project = load("project")["id"].as_str().unwrap().to_owned();
    let root = load("run")["id"].as_str().unwrap().to_owned();
    let e = w.project_engine(Some(&project)).unwrap();
    let state = e.store.snapshot().unwrap();
    assert!(
        state
            .projects
            .iter()
            .any(|p| p.id == project && p.title == format!("隔离专项 {name}"))
    );
    let facts = WorkflowHeaderFacts::read(&e, &root).unwrap();
    assert_eq!(facts.instance.project_id, project);
    assert_eq!(
        facts
            .instance
            .plan
            .document
            .steps
            .iter()
            .map(|s| s.key.as_str())
            .collect::<Vec<_>>(),
        ["design", "design_review", "merge_approval", "after"]
    );
    let config = &load("saved")["data"];
    let role = config["orchestrator_role_ref"].as_str().unwrap();
    let agent = &config["role_agent_bindings"][role];
    assert!(agent.as_str().unwrap().contains("pi-glm-5-3-flash"));
    let person = InvocationContext::operator(Some(project), "probe".into(), "host");
    let grant = serde_json::from_value(json!({"mode":"silent","granted_by":{"subject_id":"probe","source":"host"},
        "granted_at":1,"request_id":format!("probe-{root}"),"covers_delegations":true,"revoked_at":null})).unwrap();
    e.grant_approval(&root, grant, &format!("probe-grant-{root}"), &person)
        .unwrap();
    let apply = |method: &str, mut payload: Value| {
        let facts = WorkflowHeaderFacts::read(&e, &root).unwrap();
        payload["plan_revision_id"] = json!(facts.instance.active_plan_revision_id);
        let result = e
            .execute_in_context(
                method,
                Command {
                    command_id: format!("probe-{method}-{root}"),
                    target: Some(root.clone()),
                    expected_revision: Some(facts.record.revision),
                    payload,
                },
                &person,
            )
            .unwrap();
        println!("{method} {}", result["id"]);
    };
    if !state
        .governance
        .iter()
        .any(|r| r.r#type == "workflow_controller" && r.data["root_instance_id"] == root)
    {
        apply(
            "orchestration.open",
            json!({"role_ref":role,"agent_ref":agent}),
        );
    }
    let driver = e
        .store
        .snapshot()
        .unwrap()
        .governance
        .into_iter()
        .find(|r| r.r#type == "workflow_driver" && r.definition_id == root)
        .unwrap();
    if driver.data["mode"] != "agent-workflow" {
        apply(
            "workflow.driver.select",
            json!({"mode":"agent-workflow","expected_driver_epoch":driver.data["epoch"]}),
        );
    }
    if name == "delegated" {
        apply(
            "workflow.segment.dispatch",
            json!({"steps":["design_review","merge_approval","after"],"include_human":true,"prepare_human_requests":true,"complete_instance":true,"reason":"专用测试项目静默接纳"}),
        );
    }
}
