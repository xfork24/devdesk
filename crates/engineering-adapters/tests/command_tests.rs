use devdesk_adapters::configuration_digest;
use devdesk_core::id;
use devdesk_domain::*;
use devdesk_engineering::{
    TestRequest,
    ports::{TestBaseline, TestBaselineKind, Tests},
    *,
};
use devdesk_engineering_adapters::{CliGit, CommandTests};
use serde_json::{Value, json};
use sha2::Digest;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
#[path = "support/revision_exports.rs"]
mod revision_exports;
#[path = "../../adapters/tests/support/mod.rs"]
mod support;
fn git(p: &Path, args: &[&str]) -> String {
    let r = Command::new("git")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@localhost",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-C",
        ])
        .arg(p)
        .args(args)
        .output()
        .unwrap();
    assert!(r.status.success());
    String::from_utf8(r.stdout).unwrap().trim().into()
}
fn git_fixture(root: &Path, body: &str) -> (RepositoryContext, String) {
    let project = id();
    let repo = root.join("projects").join(&project).join("repository");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    fs::create_dir(repo.join("tests")).unwrap();
    fs::write(repo.join("tests/actual.test.mjs"), body).unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "Frozen test fixture"]);
    let candidate = git(&repo, &["rev-parse", "HEAD"]);
    let code = RepositoryContext {
        project: project.clone(),
        workspace: Workspace {
            repository: "fixture/local".into(),
            path: fs::canonicalize(&repo).unwrap().to_string_lossy().into(),
            mainline: "main".into(),
        },
        source: CodeLocation {
            owner: id(),
            branch: "main".into(),
            worktree: repo.to_string_lossy().into(),
        },
        target: CodeLocation {
            owner: project,
            branch: "main".into(),
            worktree: repo.to_string_lossy().into(),
        },
        origin: Origin::External,
    };
    (code, candidate)
}
fn fixture(root: &Path, body: &str, phase: &str) -> TestRequest {
    let (code, candidate) = git_fixture(root, body);
    let recipe = VerificationRecipe {
        command: None,
        preparation: vec![],
        runner: TestRunner::NodeTest,
        files: vec!["tests/actual.test.mjs".into()],
        image: support::image("codex"),
        timeout_seconds: 30,
    };
    let operation = id();
    let environment = id();
    TestRequest {
        baseline: None,
        reporter: None,
        expect_assertion_failure: phase == "red",
        recipe: Some(recipe.clone()),
        operation_id: operation.clone(),
        session_id: Some(id()),

        candidate,

        environment: environment.clone(),
        origin: Origin::External,

        code: Some(code),
        runtime: Some(ExecutionInstance {
            id: environment,
            operation_id: operation,
            harness: Harness {
                permission: None,
                id: "node-test-fixture".into(),
                provider: "node-test".into(),
                version: "24.13.0".into(),
                capabilities: vec!["structured-test-report".into()],
                origin: Origin::External,
            },
            sandbox: Sandbox {
                permission: None,
                id: "docker-fixture".into(),
                provider: "docker".into(),
                version: "fixture".into(),
                platform: support::platform("codex"),
                image: Some(support::image("codex")),
                network: false,
                origin: Origin::External,
            },
            external_session: None,
            external_environment: None,
            status: Status::Prepared,
            started: None,
            finished: None,
        }),
    }
}
fn finish(tests: &CommandTests, r: &TestRequest) -> Value {
    finish_before(tests, r, Instant::now() + Duration::from_secs(45))
}
fn finish_before(tests: &CommandTests, r: &TestRequest, deadline: Instant) -> Value {
    loop {
        if let Some(result) = tests.poll_test(r).unwrap() {
            return result;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(100));
    }
}
#[test]
#[ignore = "requires a prepared DEVDESK_TEST_CODEX_IMAGE and real Docker"]
fn export_never_dispatched_requires_positive_identity_and_no_worker() {
    let root = tempfile::tempdir().unwrap();
    let tests = CommandTests::new(root.path()).unwrap();
    let r = fixture(root.path(), "test", "green");
    let project = &r.code.as_ref().unwrap().project;
    let job = root
        .path()
        .join("projects")
        .join(project)
        .join("execution/tests")
        .join(&r.operation_id);
    fs::create_dir_all(&job).unwrap();
    assert!(!tests.verify_unstarted_export(&r).unwrap());
    let digest = configuration_digest(&serde_json::json!(r)).unwrap();
    let metadata = |hash: &str, dispatched: bool| {
        fs::write(
            job.join("job.json"),
            serde_json::json!({
                "request_digest":hash,"started":1,"start_dispatched":dispatched
            })
            .to_string(),
        )
        .unwrap()
    };
    metadata(&digest, false);
    assert!(!tests.verify_unstarted_export(&r).unwrap());
    fs::write(
        job.join("export-intent.json"),
        serde_json::json!({
            "project_id":project,"revision":r.candidate,"destination":"work"
        })
        .to_string(),
    )
    .unwrap();
    assert!(tests.verify_unstarted_export(&r).unwrap());
    let stop = job.join("cancelled.json");
    fs::write(&stop, "{}").unwrap();
    assert!(!tests.verify_unstarted_export(&r).unwrap());
    fs::write(
        &stop,
        serde_json::json!({"operation_id":r.operation_id,"phase":"proved","writer_revoked":true})
            .to_string(),
    )
    .unwrap();
    assert!(tests.verify_unstarted_export(&r).unwrap());
    metadata("wrong", false);
    assert!(!tests.verify_unstarted_export(&r).unwrap());
    metadata(&digest, true);
    assert!(!tests.verify_unstarted_export(&r).unwrap());
    metadata(&digest, false);
    fs::write(job.join("result.json"), "{}").unwrap();
    assert!(!tests.verify_unstarted_export(&r).unwrap());
}

#[test]
fn export_rejects_content_drift_without_touching_host_files_outside_the_execution_root() {
    let root = tempfile::tempdir().unwrap();
    let (code, candidate) = git_fixture(root.path(), "export const x=1;");
    let path = root
        .path()
        .join("projects")
        .join(&code.project)
        .join("execution/tests/fixture");
    fs::create_dir_all(&path).unwrap();
    let a = CliGit::new(root.path()).unwrap();
    let path = fs::canonicalize(path).unwrap().join("work");
    a.export_revision(&code, &candidate, &path).unwrap();
    a.export_revision(&code, &candidate, &path).unwrap();
    fs::write(path.join("tests/actual.test.mjs"), "changed").unwrap();
    assert!(a.export_revision(&code, &candidate, &path).is_err());
    assert!(
        a.export_revision(&code, &candidate, &root.path().join("outside"))
            .is_err()
    );
}
#[test]
#[ignore = "requires the pinned Linux Node image and actual Docker daemon"]
fn v06_paired_test_checkpoints_keep_real_git_and_docker_evidence() {
    use devdesk_core::handler_registry::EvaluationOutcome;
    use devdesk_engineering::ports::Git;
    let root = tempfile::tempdir().unwrap();
    let tests = CommandTests::new(root.path()).unwrap();
    let cli = CliGit::new(root.path()).unwrap();
    let seed = fixture(root.path(), "export const answer = 42;", "green");
    let code = seed.code.as_ref().unwrap();
    let repo = Path::new(&code.source.worktree);
    let owner = &code.source.owner;
    let verifier = tests_extension()
        .handlers
        .into_iter()
        .find(|h| h.name == "tests.run")
        .unwrap()
        .semantics
        .verifier
        .unwrap();
    let run = |name: &str, expected: i32| {
        let mut request = seed.clone();
        request.operation_id = id();
        request.environment = id();
        let runtime = request.runtime.as_mut().unwrap();
        runtime.operation_id.clone_from(&request.operation_id);
        runtime.id.clone_from(&request.environment);
        let trial = id();
        let operation = RepositoryOperation {
            id: trial.clone(),
            project_id: code.project.clone(),
            action: RepositoryAction::CreateWorktree {
                owner: trial.clone(),
                worktree_kind: WorkspaceSlotKind::Candidate,
                base: seed.candidate.clone(),
                branch: Some(format!("devdesk-trials/{trial}")),
            },
            status: RepositoryOperationStatus::Dispatched,
            receipt: None,
            reason: String::new(),
            revision: 1,
        };
        let RepositoryReceipt::WorkspaceSlot { worktree } =
            cli.repository_operation(&operation).unwrap()
        else {
            panic!("missing trial")
        };
        assert_eq!(worktree.owner_id, trial);
        assert_eq!(worktree.base, seed.candidate);
        assert!(
            cli.inspect_repository_operation(&operation)
                .unwrap()
                .is_some()
        );
        let work = Path::new(&worktree.path);
        assert_ne!(repo, work);
        assert_eq!(git(work, &["rev-parse", "HEAD"]), seed.candidate);
        assert!(!work.join("tests/.devdesk").exists());
        let mut fork = code.clone();
        fork.source.worktree = worktree.path.clone();
        fork.source.branch = worktree.branch;
        request.code = Some(fork.clone());
        let file = format!("tests/.devdesk/{owner}/{name}.test.mjs");
        fs::create_dir_all(work.join(&file).parent().unwrap()).unwrap();
        fs::write(work.join(&file), format!("import {{test}} from 'node:test'; import assert from 'node:assert/strict'; import {{answer}} from '../../actual.test.mjs'; test('answer',()=>assert.equal(answer,{expected}));")).unwrap();
        request.candidate = cli
            .snapshot_worktree(&fork, &seed.candidate, &id())
            .unwrap();
        let recipe = request.recipe.as_mut().unwrap();
        recipe.files = vec![file];
        cli.verify_test_checkpoint(&fork, &seed.candidate, &request.candidate, &recipe.files)
            .unwrap();
        let args = serde_json::json!({"workspace":{"owner_id":owner,"revision":request.candidate,
            "changes":{"base_revision":seed.candidate,"revision":request.candidate}},"recipe":recipe});
        let mut plan = serde_json::json!({"Test":request});
        plan["Test"]["test_base"] = serde_json::json!(seed.candidate);
        let receipt = finish(&tests, &request);
        let assessment = verifier.assess_planned(&args, &receipt, &plan).unwrap();
        assert_eq!(assessment.observation["candidate"], request.candidate);
        assert_eq!(assessment.observation["test_base"], seed.candidate);
        eprintln!(
            "{name} {} {}",
            assessment.environment, assessment.observation
        );
        assert!(
            cli.release_trial(&fork, &request.candidate, &trial, false)
                .is_err()
        );
        assert!(
            cli.release_trial(code, &request.candidate, &trial, true)
                .is_err()
        );
        let pending = work.join("pending-change");
        fs::write(&pending, "uncommitted").unwrap();
        assert!(
            cli.release_trial(&fork, &request.candidate, &trial, true)
                .is_err()
        );
        fs::remove_file(pending).unwrap();
        cli.release_trial(&fork, &request.candidate, &trial, true)
            .unwrap();
        cli.release_trial(&fork, &request.candidate, &trial, false)
            .unwrap();
        assert!(!work.exists());
        assert_eq!(git(repo, &["rev-parse", "HEAD"]), seed.candidate);
        assert!(git(repo, &["status", "--porcelain"]).is_empty());
        assert_eq!(git(repo, &["cat-file", "-t", &request.candidate]), "commit");
        eprintln!("retired {trial} without changing {}", seed.candidate);
        assessment
    };
    let old = run("baseline", 41);
    let new = run("revision", 42);
    assert_eq!(old.outcome, EvaluationOutcome::Failed);
    assert_eq!(new.outcome, EvaluationOutcome::Passed);
    assert_ne!(
        old.observation["container_id"],
        new.observation["container_id"]
    );
    assert_ne!(old.observation["candidate"], new.observation["candidate"]);
    assert_eq!(old.environment, new.environment);
}

#[test]
#[ignore = "requires the pinned Linux Node image and actual Docker daemon"]
fn actual_node_red_green_environment_failure_and_stopped_receipts() {
    let root = tempfile::tempdir().unwrap();
    let tests = CommandTests::new(root.path()).unwrap();
    for (phase, body, status, expected, failure) in [
        (
            "red",
            "import {test} from 'node:test'; import assert from 'node:assert/strict'; test('red',()=>assert.equal(2+2,5));",
            "succeeded",
            true,
            None,
        ),
        (
            "red",
            "import {test} from 'node:test'; import assert from 'node:assert/strict'; test('missing module',async()=>{try{await import('./missing-implementation.mjs');}catch(error){assert.fail('Expected missing implementation Red: '+error.code+': '+error.message);}});",
            "succeeded",
            true,
            None,
        ),
        (
            "green",
            "import {test} from 'node:test'; import assert from 'node:assert/strict'; test('green',()=>assert.equal(2+3,5));",
            "succeeded",
            false,
            None,
        ),
        (
            "green",
            "import {test} from 'node:test'; import assert from 'node:assert/strict'; test('regression',()=>assert.equal(2+2,5));",
            "failed",
            false,
            Some("assertion"),
        ),
        (
            "red",
            "import './missing-implementation.mjs';",
            "failed",
            false,
            Some("environment"),
        ),
        (
            "green",
            "export const unused = 1;",
            "failed",
            false,
            Some("environment"),
        ),
        (
            "green",
            "import {test} from 'node:test';test.skip('not exercised',()=>{});",
            "failed",
            false,
            Some("environment"),
        ),
        (
            "red",
            "import {test} from 'node:test';test('already green',()=>{});",
            "failed",
            false,
            Some("unexpected_pass"),
        ),
        (
            "green",
            "this is invalid syntax !",
            "failed",
            false,
            Some("environment"),
        ),
    ] {
        let r = fixture(root.path(), body, phase);
        let result = finish(&tests, &r);
        assert_eq!(result["status"], status, "{result}");
        assert_eq!(result["expected_failure"], expected, "{result}");
        assert_eq!(result["failure_type"].as_str(), failure, "{result}");
        assert_eq!(result["candidate"], r.candidate);
        assert_eq!(result["image_digest"], support::image("codex"));
        assert_eq!(result["writer_revoked"], true);
        let verifier = tests_extension()
            .handlers
            .into_iter()
            .find(|h| h.name == "tests.run")
            .unwrap()
            .semantics
            .verifier
            .unwrap();
        let args = serde_json::json!({
            "workspace":{"revision":r.candidate},
            "expect_assertion_failure":r.expect_assertion_failure
        });
        let assessed = verifier.assess(&args, &result);
        if expected {
            assert!(
                assessed.is_err(),
                "expected red is not a passing evaluation"
            );
        } else {
            use devdesk_core::handler_registry::{EvaluationOutcome, RecoveryAdvice};
            let assessment = assessed.unwrap();
            if failure == Some("unexpected_pass") {
                assert_eq!(
                    verifier.recovery(&args, &result),
                    Some(RecoveryAdvice::MissingCoverage)
                );
                assert_eq!(assessment.reason, "missing_coverage");
            }
            assert_eq!(
                assessment.outcome,
                match failure {
                    Some("assertion") => EvaluationOutcome::Failed,
                    Some("unexpected_pass") => EvaluationOutcome::InsufficientEvidence,
                    Some("environment") => EvaluationOutcome::Environment,
                    Some(other) => panic!("unclassified fixture {other}"),
                    None => EvaluationOutcome::Passed,
                }
            );
        }
        let raw = &result["execution"];
        assert!(!raw["stdout"].as_str().unwrap().is_empty());
        assert!(result.get("report").is_none(), "the output is kept once");
        assert_eq!(raw["exit_code"], result["exit_code"]);
        if body.contains("Expected missing implementation Red") {
            assert!(
                raw["stdout"]
                    .as_str()
                    .unwrap()
                    .contains("Expected missing implementation Red: ERR_MODULE_NOT_FOUND")
            );
            assert!(
                raw["stdout"]
                    .as_str()
                    .unwrap()
                    .contains("Cannot find module")
            );
            assert!(raw["stdout"].as_str().unwrap().lines().any(|line| {
                let record: Value = serde_json::from_str(line).unwrap();
                record["diagnostic"]["details"]["error"]["cause"]["stack"]
                    .as_str()
                    .is_some_and(|stack| stack.contains("/work/tests/actual.test.mjs"))
            }));
        }
        assert!(raw["started_at"].as_str().unwrap().starts_with("unix_ms:"));
        assert!(raw["files"][0].get("content").is_none());
        let source = &result["source_files"][0];
        assert_eq!(source["project_id"], r.code.as_ref().unwrap().project);
        assert_eq!(source["revision"], r.candidate);
        assert_eq!(source["path"], raw["files"][0]["path"]);
        assert_eq!(source["sha256"], raw["files"][0]["sha256"]);
        assert!(source.get("content").is_none());
        assert_eq!(
            raw["files"][0]["sha256"],
            format!("{:x}", sha2::Sha256::digest(body.as_bytes()))
        );
        assert_eq!(tests.poll_test(&r).unwrap().unwrap(), result);
        tests.cleanup(&r).unwrap();
        tests.cleanup(&r).unwrap();
        assert_eq!(tests.poll_test(&r).unwrap().unwrap(), result);
    }
    let mut missing = fixture(root.path(), "// real source remains present", "green");
    missing.recipe.as_mut().unwrap().files = vec!["missing.test.mjs".into()];
    let result = finish(&tests, &missing);
    assert_eq!(result["failure_type"], "environment");
    assert!(result["execution"]["files"].as_array().unwrap().is_empty());
    assert!(
        result["execution"]["stderr"]
            .as_str()
            .unwrap()
            .contains("missing.test.mjs")
    );
    tests.cleanup(&missing).unwrap();
    // Preparation and delayed observation must not consume the container's
    // execution budget. Keep the old coordinator clock, run a real fresh job.
    let delayed = fixture(
        root.path(),
        "import {test} from 'node:test';test('late observation',()=>{});",
        "green",
    );
    let job = root
        .path()
        .join("projects")
        .join(&delayed.code.as_ref().unwrap().project)
        .join("execution/tests")
        .join(&delayed.operation_id);
    fs::create_dir_all(&job).unwrap();
    fs::write(
        job.join("job.json"),
        serde_json::to_vec(&serde_json::json!({
            "request_digest": configuration_digest(&serde_json::json!(delayed)).unwrap(),
            "started": 1, "start_dispatched": false
        }))
        .unwrap(),
    )
    .unwrap();
    let result = finish(&tests, &delayed);
    assert_eq!(result["status"], "succeeded", "{result}");
    tests.cleanup(&delayed).unwrap();

    // An exited container which actually exceeded the limit still fails even
    // when all assertions passed and its process returned exit code zero.
    let mut overrun = fixture(
        root.path(),
        "import {test} from 'node:test';test('overrun',async()=>await new Promise(r=>setTimeout(r,1600)));",
        "green",
    );
    overrun.recipe.as_mut().unwrap().timeout_seconds = 1;
    let result = tests.poll_test(&overrun).unwrap().unwrap_or_else(|| {
        std::thread::sleep(Duration::from_secs(2));
        finish(&tests, &overrun)
    });
    assert_eq!(result["failure_type"], "timeout", "{result}");
    assert_eq!(result["status"], "failed");
    assert_eq!(result["exit_code"], 0);
    assert_eq!(result["counts"]["passed"], 1);
    tests.cleanup(&overrun).unwrap();
    let r = fixture(
        root.path(),
        "import {test} from 'node:test';test('wait',async()=>await new Promise(r=>setTimeout(r,30000)));",
        "green",
    );
    assert!(tests.poll_test(&r).unwrap().is_none());
    assert!(tests.stop_test(&r).unwrap());
    assert!(tests.poll_test(&r).is_err());
    tests.cleanup(&r).unwrap();
}

#[test]
#[ignore = "requires the pinned Linux Node image and actual Docker daemon"]
fn actual_read_only_observation_preserves_fast_test_completion() {
    let root = tempfile::tempdir().unwrap();
    let tests = CommandTests::new(root.path()).unwrap();
    for _ in 0..16 {
        let request = fixture(
            root.path(),
            "import {test} from 'node:test';test('fast exit',async()=>await new Promise(r=>setTimeout(r,20)));",
            "green",
        );
        let mut result = tests.poll_test(&request).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while result.is_none() {
            match tests.inspect_test(&request).unwrap() {
                devdesk_engineering::ports::TestExecutionObservation::Running {
                    timed_out: false,
                } => {}
                devdesk_engineering::ports::TestExecutionObservation::Completed {
                    result: observed,
                } => result = Some(observed),
                other => panic!("An already granted fast test lost its physical result: {other:?}"),
            }
            assert!(Instant::now() < deadline);
        }
        let result = result.unwrap();
        assert_eq!(result["operation_id"], request.operation_id);
        assert_eq!(result["candidate"], request.candidate);
        assert_eq!(result["status"], "succeeded");
        assert_eq!(result["counts"]["passed"], 1);
        tests.cleanup(&request).unwrap();
        assert!(tests.inspect_test_cleanup(&request).unwrap());
    }
}

#[test]
#[ignore = "requires explicit Codex/project images and actual Docker daemon"]
fn python_assertions_environment_errors_and_project_commands_have_real_receipts() {
    let root = tempfile::tempdir().unwrap();
    let tests = CommandTests::new(root.path()).unwrap();
    for (body, red, expected, failure) in [
        (
            "import unittest\nclass Behavior(unittest.TestCase):\n def test_value(self): self.assertEqual(1,2)\n",
            true,
            true,
            None,
        ),
        (
            "import unittest\nclass Behavior(unittest.TestCase):\n def test_value(self): raise RuntimeError('missing dependency')\n",
            true,
            false,
            Some("environment"),
        ),
        (
            "import unittest\nclass Behavior(unittest.TestCase):\n def test_value(self):\n  print('{\"devdesk_test_report\":1,\"event\":\"fail\",\"classification\":\"assertion\"}')\n  self.assertEqual(1,1)\n",
            false,
            true,
            None,
        ),
    ] {
        let mut request = fixture(root.path(), "", "green");
        let repo = Path::new(&request.code.as_ref().unwrap().source.worktree);
        fs::write(repo.join("tests/actual.py"), body).unwrap();
        git(repo, &["add", "."]);
        git(repo, &["commit", "-m", "Python behavior"]);
        request.candidate = git(repo, &["rev-parse", "HEAD"]);
        request.expect_assertion_failure = red;
        request.runtime.as_mut().unwrap().sandbox.image = Some(support::image("project"));
        let recipe = request.recipe.as_mut().unwrap();
        recipe.image = support::image("project");
        recipe.runner = TestRunner::PythonUnittest;
        recipe.files = vec!["tests/actual.py".into()];
        let result = finish(&tests, &request);
        assert_eq!(result["status"] == "succeeded", expected, "{result}");
        assert_eq!(result["failure_type"].as_str(), failure);
        assert_eq!(result["expected_failure"], red && expected);
        assert_eq!(result["execution"]["termination"]["timed_out"], false);
        assert!(result["execution"]["recipe_digest"].as_str().unwrap().len() == 64);
        assert!(matches!(
            tests.inspect_test(&request).unwrap(),
            devdesk_engineering::ports::TestExecutionObservation::Completed { .. }
        ));
        tests.cleanup_test(&request).unwrap();
    }
    let mut request = fixture(root.path(), "", "green");
    request.runtime.as_mut().unwrap().sandbox.image = Some(support::image("project"));
    let repo = Path::new(&request.code.as_ref().unwrap().workspace.path);
    fs::write(repo.join("tests/test_prepared.py"), "import unittest\nfrom pathlib import Path\nclass Prepared(unittest.TestCase):\n def test_preparation(self):\n  self.assertEqual(Path('/state/prepared').read_text(), 'ready')\n  print('actual project regression')\n").unwrap();
    git(repo, &["add", "tests/test_prepared.py"]);
    git(repo, &["commit", "-m", "Verify offline preparation"]);
    request.candidate = git(repo, &["rev-parse", "HEAD"]);
    let recipe = request.recipe.as_mut().unwrap();
    recipe.image = support::image("project");
    recipe.runner = TestRunner::Command;
    recipe.files = vec!["tests/test_prepared.py".into()];
    recipe.command = Some(TestCommand {
        argv: ["python3", "-m", "unittest", "discover", "-s", "tests"]
            .map(str::to_owned)
            .to_vec(),
        cwd: ".".into(),
        environment: Default::default(),
    });
    recipe.preparation = vec![TestCommand {
        argv: vec![
            "python3".into(),
            "-c".into(),
            "from pathlib import Path; Path('/state/prepared').write_text('ready')".into(),
        ],
        cwd: ".".into(),
        environment: Default::default(),
    }];
    recipe.timeout_seconds = 1800;
    let result = finish(&tests, &request);
    assert_eq!(result["status"], "succeeded", "{result}");
    assert!(
        result["execution"]["stdout"]
            .as_str()
            .unwrap()
            .contains("actual project regression")
    );
    tests.cleanup_test(&request).unwrap();
    request.operation_id = id();
    request.runtime.as_mut().unwrap().operation_id = request.operation_id.clone();
    request.expect_assertion_failure = true;
    assert!(
        tests
            .poll_test(&request)
            .unwrap_err()
            .message
            .contains("Red")
    );
}

#[test]
#[ignore = "requires the fixed Docker Sandbox with Python 3"]
fn actual_python_regression_and_missing_command_environment_keep_real_results() {
    for (runner, body, argv, expected) in [
        (
            TestRunner::PythonUnittest,
            "import unittest\nclass Regression(unittest.TestCase):\n def test_behavior(self): self.assertEqual(2+3,5)\n",
            None,
            "succeeded",
        ),
        (
            TestRunner::PythonUnittest,
            "import devdesk_missing_dependency\n",
            None,
            "failed",
        ),
        (
            TestRunner::Command,
            "",
            Some(vec!["python3", "-c", "pass"]),
            "failed",
        ),
        (
            TestRunner::Command,
            "",
            Some(vec!["python3", "-c", "import unittest;unittest.main()"]),
            "failed",
        ),
        (
            TestRunner::Command,
            "",
            Some(vec!["python3", "-c", "import devdesk_missing_dependency"]),
            "failed",
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut request = fixture(root.path(), "export const fixture = true;", "green");
        let repo = Path::new(&request.code.as_ref().unwrap().workspace.path);
        fs::write(repo.join("tests/test_runtime.py"), body).unwrap();
        git(repo, &["add", "."]);
        git(repo, &["commit", "-m", "Project regression"]);
        request.candidate = git(repo, &["rev-parse", "HEAD"]);
        let recipe = request.recipe.as_mut().unwrap();
        recipe.runner = runner;
        recipe.files = vec!["tests/test_runtime.py".into()];
        recipe.command = argv.map(|args| TestCommand {
            argv: args.into_iter().map(str::to_owned).collect(),
            cwd: ".".into(),
            environment: Default::default(),
        });
        let tests = CommandTests::new(root.path()).unwrap();
        let result = finish(&tests, &request);
        assert_eq!(result["status"], expected, "{result}");
        if expected == "failed" {
            assert_eq!(result["failure_type"], "environment");
            assert_eq!(result["expected_failure"], false);
        }
        tests.cleanup_test(&request).unwrap();
    }
}

/// Opt-in before starting a delivery. Exercise an exact local commit and the saved
/// project recipe in the real offline Sandbox, without writing any project state.
#[test]
#[ignore = "requires an explicit Docker image and the local project checkout"]
fn preflight_saved_project_recipe() {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let revision = std::env::var("DEVDESK_PREFLIGHT_REVISION")
        .unwrap_or_else(|_| git(&checkout, &["rev-parse", "HEAD"]));
    assert!(
        revision.len() == 40 && revision.bytes().all(|c| c.is_ascii_hexdigit()),
        "expected an exact local commit SHA"
    );
    let configuration: VerificationConfiguration = serde_json::from_str(
        &std::env::var("DEVDESK_PREFLIGHT_CONFIGURATION").unwrap_or_else(|_| json!({
            "language":"JavaScript", "independent_runner":"node_test",
            "regression":{"runner":"node_test","files":["tests/entrypoints/domain_delivery_evidence.mjs",
                "tests/fixtures/p5c/capability-discovery-compatibility.test.mjs"],"timeout_seconds":180}
        }).to_string())).unwrap();
    configuration.validate().unwrap();
    let mut recipe = configuration
        .regression
        .expect("formal delivery requires a regression recipe");
    let image = support::image("codex");
    assert!(
        recipe.image.is_empty() || recipe.image == image,
        "recipe image does not match the frozen Sandbox"
    );
    recipe.image = image.clone();
    let root = tempfile::tempdir().unwrap();
    let tests = CommandTests::new(root.path()).unwrap();
    let mut probe = fixture(
        root.path(),
        "import {test} from 'node:test'; test('independent runner available',()=>{});",
        "green",
    );
    if configuration.independent_runner == TestRunner::PythonUnittest {
        let repo = Path::new(&probe.code.as_ref().unwrap().workspace.path);
        fs::write(
            repo.join("tests/probe.py"),
            "import unittest\nclass Probe(unittest.TestCase):\n def test_runner(self): pass\n",
        )
        .unwrap();
        git(repo, &["add", "tests/probe.py"]);
        git(repo, &["commit", "-m", "Probe independent runner"]);
        probe.candidate = git(repo, &["rev-parse", "HEAD"]);
        let selected = probe.recipe.as_mut().unwrap();
        selected.runner = TestRunner::PythonUnittest;
        selected.files = vec!["tests/probe.py".into()];
    }
    let mut project = fixture(root.path(), "", "green");
    let destination = Path::new(&project.code.as_ref().unwrap().workspace.path);
    git(
        destination,
        &[
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.file.allow=always",
            "fetch",
            "--no-tags",
            "--depth=1",
            "--no-recurse-submodules",
            checkout.to_str().unwrap(),
            &revision,
        ],
    );
    project.candidate = revision;
    project.recipe = Some(recipe);
    for (kind, request) in [("independent_runner", probe), ("project", project)] {
        let deadline = Instant::now()
            + Duration::from_secs(request.recipe.as_ref().unwrap().timeout_seconds + 15);
        let result = finish_before(&tests, &request, deadline);
        tests.cleanup_test(&request).unwrap();
        println!(
            "{}",
            json!({"preflight":kind, "candidate":result["candidate"],"image":result["image_digest"],
            "runner":result["recipe"]["runner"],"recipe_digest":result["execution"]["recipe_digest"],
            "exit_code":result["exit_code"],"status":result["status"],"counts":result["counts"],
            "failure_type":result["failure_type"],"termination":result["execution"]["termination"]})
        );
        assert_eq!(result["candidate"], request.candidate);
        assert_eq!(result["image_digest"], image);
        assert_eq!(result["status"], "succeeded");
        assert_eq!(result["exit_code"], 0);
        assert_eq!(result["writer_revoked"], true);
        assert_eq!(result["execution"]["termination"]["writer_revoked"], true);
        assert_eq!(result["counts"]["passed"], result["counts"]["tests"]);
        assert!(result["counts"]["tests"].as_u64().is_some_and(|n| n > 0));
    }
}

#[test]
#[ignore = "requires a prepared DEVDESK_TEST_CODEX_IMAGE and real Docker"]
fn a_repeated_red_runs_the_sealed_tests_on_the_source_the_task_started_from() {
    let root = tempfile::tempdir().unwrap();
    let tests = CommandTests::new(root.path()).unwrap();
    let mut seed = fixture(root.path(), "// unrelated", "red");
    let code = seed.code.clone().unwrap();
    let repo = Path::new(&code.workspace.path).to_owned();
    let owner = code.source.owner.clone();
    let commit = |files: &[(String, &str)], message: &str| {
        for (path, body) in files {
            let file = repo.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, body).unwrap();
        }
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", message]);
        git(&repo, &["rev-parse", "HEAD"])
    };
    let start = commit(
        &[("src/value.mjs".into(), "export const value = 'old';")],
        "Task start",
    );
    let test = format!("tests/.devdesk/{owner}/value.test.mjs");
    let body = "import test from 'node:test'; import assert from 'node:assert/strict';
import { value } from '../../../src/value.mjs';
import { evaluate } from '../../../src/added/evaluate.mjs';
test('value', () => assert.equal(value, 'new'));
test('new module', () => assert.equal(evaluate(), 'new'));";
    let candidate = commit(
        &[
            ("src/value.mjs".into(), "export const value = 'new';"),
            (
                "src/added/evaluate.mjs".into(),
                "export const evaluate = () => 'new';",
            ),
            (test.clone(), body),
        ],
        "Implementation and a repeated test design",
    );
    seed.candidate = candidate.clone();
    seed.recipe.as_mut().unwrap().files = vec![test.clone()];
    // The module the implementation added does not exist at the start. Its declared
    // interface stands in, so the tests reach their assertions there.
    let baseline = |interfaces| TestBaseline {
        kind: TestBaselineKind::TaskStart,
        revision: start.clone(),
        sealed: false,
        passes_on: None,
        interfaces,
    };
    let added = TestInterface {
        path: "src/added/evaluate.mjs".into(),
        runner: TestRunner::NodeTest,
        exports: vec!["evaluate".into()],
    };
    let run = |baseline: Option<TestBaseline>| {
        let mut request = seed.clone();
        request.operation_id = id();
        request.runtime.as_mut().unwrap().operation_id = request.operation_id.clone();
        request.baseline = baseline;
        finish(&tests, &request)
    };
    // The implementation is already in the candidate, so nothing can fail there.
    let on_candidate = run(None);
    assert_eq!(on_candidate["failure_type"], "unexpected_pass");
    assert!(on_candidate.get("baseline").is_none());
    assert_eq!(
        run(Some(baseline(vec![])))["failure_type"],
        "environment",
        "没有占位时新模块无法装载，不算有效 Red"
    );
    let on_start = run(Some(baseline(vec![added.clone()])));
    assert_eq!(on_start["counts"]["failed"], 2);
    assert_eq!(on_start["status"], "succeeded", "{on_start:#}");
    assert_eq!(on_start["expected_failure"], true);
    assert_eq!(on_start["candidate"], candidate);
    assert_eq!(
        on_start["baseline"],
        json!({"kind":"task_start","revision":start})
    );
    assert_eq!(on_start["source_files"][0]["path"], test);
    // A later round meets the candidate the review rejected: only what it lacks fails.
    let round = commit(
        &[(
            test.clone(),
            &format!("{body}\ntest('missing input', () => assert.equal(evaluate(null), 'empty'));"),
        )],
        "New case for the rejected candidate",
    );
    let mut again = seed.clone();
    again.candidate = round.clone();
    again.operation_id = id();
    again.runtime.as_mut().unwrap().operation_id = again.operation_id.clone();
    again.baseline = Some(TestBaseline {
        kind: TestBaselineKind::PreviousCandidate,
        revision: candidate.clone(),
        ..baseline(vec![added.clone()])
    });
    let again = finish(&tests, &again);
    assert_eq!(again["counts"]["failed"], 1, "{again:#}");
    assert_eq!(again["counts"]["passed"], 2);
    assert_eq!(again["expected_failure"], true);
    assert_eq!(
        again["baseline"],
        json!({"kind":"previous_candidate","revision":candidate})
    );
    // A first Red runs as sealed and still names the version it started from.
    let mut first = seed.clone();
    first.operation_id = id();
    first.runtime.as_mut().unwrap().operation_id = first.operation_id.clone();
    first.baseline = Some(TestBaseline {
        sealed: true,
        ..baseline(vec![])
    });
    let first = finish(&tests, &first);
    assert_eq!(first["failure_type"], "unexpected_pass");
    assert_eq!(first["baseline"]["kind"], "task_start");
    // Files outside the task's own sealed tests never travel to the baseline.
    let mut other = seed.clone();
    other.operation_id = id();
    other.runtime.as_mut().unwrap().operation_id = other.operation_id.clone();
    other.baseline = Some(baseline(vec![]));
    other.recipe.as_mut().unwrap().files = vec!["tests/actual.test.mjs".into()];
    assert_eq!(tests.poll_test(&other).unwrap_err().code, "blocked");
}

/// Independent Rust tests on `candidate`. The author's package sits beside the project.
fn rust_request(seed: &TestRequest, candidate: String, red: bool) -> TestRequest {
    let mut request = seed.clone();
    request.operation_id = id();
    request.candidate = candidate;
    request.expect_assertion_failure = red;
    let runtime = request.runtime.as_mut().unwrap();
    runtime.operation_id.clone_from(&request.operation_id);
    runtime.sandbox.image = Some(support::image("rust"));
    let recipe = request.recipe.as_mut().unwrap();
    recipe.image = support::image("rust");
    recipe.runner = TestRunner::CargoTest;
    recipe.timeout_seconds = 1800;
    recipe.files = ["Cargo.toml", "tests/behavior.rs"]
        .map(|file| format!("tests/.devdesk/task/{file}"))
        .to_vec();
    request
}

fn rust_receipt(tests: &CommandTests, request: &TestRequest) -> Value {
    let started = Instant::now();
    let result = finish_before(tests, request, started + Duration::from_secs(1900));
    tests.cleanup_test(request).unwrap();
    println!(
        "{} {} expected_failure={} failure_type={} counts={} exit={} {:?}",
        result["recipe"]["runner"],
        result["status"],
        result["expected_failure"],
        result["failure_type"],
        result["counts"],
        result["exit_code"],
        started.elapsed()
    );
    result
}

fn commit_files(repo: &Path, files: &[(&str, &str)]) -> String {
    for (path, body) in files {
        let file = repo.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, body).unwrap();
    }
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "Rust fixture"]);
    git(repo, &["rev-parse", "HEAD"])
}

const RUST_PACKAGE: &str = "[package]\nname = \"independent\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n[dependencies]\n";

#[test]
#[ignore = "requires DEVDESK_TEST_RUST_IMAGE, the Rust sandbox, and actual Docker daemon"]
fn a_small_rust_project_gets_red_green_and_environment_receipts() {
    let root = tempfile::tempdir().unwrap();
    let tests = CommandTests::new(root.path()).unwrap();
    let seed = fixture(root.path(), "// unrelated", "red");
    let repo = Path::new(&seed.code.as_ref().unwrap().workspace.path).to_owned();
    let package = format!("{RUST_PACKAGE}sample = {{ path = \"../../..\" }}\n");
    let behavior = |body: &str| format!("#[test]\nfn behavior() {{\n    {body}\n}}\n");
    let asserts = behavior("assert_eq!(sample::twice(2), 4);");
    let broken = commit_files(
        &repo,
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            ("src/lib.rs", "pub fn twice(n: u8) -> u8 { n }\n"),
            ("tests/.devdesk/task/Cargo.toml", &package),
            ("tests/.devdesk/task/tests/behavior.rs", &asserts),
        ],
    );
    let red = rust_receipt(&tests, &rust_request(&seed, broken, true));
    assert_eq!(red["status"], "succeeded", "{red:#}");
    assert_eq!(red["expected_failure"], true);
    assert_eq!(red["counts"]["failed"], 1);
    assert_eq!(red["permissions"]["limits"]["memory_mb"], 4096);
    // A test that cannot reach its assertion, or cannot compile, says nothing about the behavior.
    for body in [
        "Err::<(), _>(\"no fixture\").unwrap();",
        "sample::missing();",
    ] {
        let candidate = commit_files(
            &repo,
            &[("tests/.devdesk/task/tests/behavior.rs", &behavior(body))],
        );
        let result = rust_receipt(&tests, &rust_request(&seed, candidate, true));
        assert_eq!(result["failure_type"], "environment", "{result:#}");
    }
    let fixed = commit_files(
        &repo,
        &[
            (
                "src/lib.rs",
                "pub fn twice(n: u8) -> u8 { n * 2 }\n#[test]\nfn own() { assert_eq!(twice(1), 2); }\n",
            ),
            ("tests/.devdesk/task/tests/behavior.rs", &asserts),
            // The source is read-only, so a regression needs the committed lock.
            (
                "Cargo.lock",
                "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n\n[[package]]\nname = \"sample\"\nversion = \"0.1.0\"\n",
            ),
        ],
    );
    let green = rust_receipt(&tests, &rust_request(&seed, fixed.clone(), false));
    assert_eq!(green["status"], "succeeded", "{green:#}");
    assert_eq!(green["counts"]["passed"], 1);
    let mut regression = rust_request(&seed, fixed, false);
    let recipe = regression.recipe.as_mut().unwrap();
    recipe.runner = TestRunner::Command;
    recipe.files = vec!["Cargo.toml".into()];
    recipe.command = Some(TestCommand {
        argv: ["cargo", "test"].map(str::to_owned).to_vec(),
        cwd: ".".into(),
        environment: Default::default(),
    });
    let result = rust_receipt(&tests, &regression);
    assert_eq!(result["status"], "succeeded", "{result:#}");
    // A crate that was not prepared is named.
    let lock = "version = 4\n[[package]]\nname = \"absent-crate\"\nversion = \"1.2.3\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"00\"\n";
    let candidate = commit_files(&repo, &[("Cargo.lock", lock)]);
    let result = rust_receipt(&tests, &rust_request(&seed, candidate, true));
    assert_eq!(result["failure_type"], "environment", "{result:#}");
    assert!(
        result.to_string().contains("absent-crate 1.2.3"),
        "{result:#}"
    );
}

/// Checks the committed state of this repository out in `repo` and returns its revision.
fn check_out_this_repository(repo: &Path) -> String {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let revision = git(&checkout, &["rev-parse", "HEAD"]);
    let source = checkout.to_str().unwrap();
    git(
        repo,
        &[
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.file.allow=always",
            "fetch",
            "--no-tags",
            "--depth=1",
            source,
            &revision,
        ],
    );
    git(repo, &["checkout", "--detach", &revision]);
    revision
}

/// The platform tests its own Rust code with its own test tool.
#[test]
#[ignore = "requires DEVDESK_TEST_RUST_IMAGE, prepared crates and actual Docker daemon"]
fn a_crate_of_this_repository_gets_red_green_and_regression_receipts() {
    let root = tempfile::tempdir().unwrap();
    let tests = CommandTests::new(root.path()).unwrap();
    let seed = fixture(root.path(), "// unrelated", "red");
    let repo = Path::new(&seed.code.as_ref().unwrap().workspace.path).to_owned();
    let revision = check_out_this_repository(&repo);
    let package =
        format!("{RUST_PACKAGE}devdesk-domain = {{ path = \"../../../crates/domain\" }}\n");
    let expects = |memory: u32| {
        format!(
            "#[test]\nfn isolated_tests_have_one_gigabyte() {{\n    assert_eq!(devdesk_domain::isolated_test_permissions().limits.memory_mb, {memory});\n}}\n"
        )
    };
    for (memory, red) in [(2048, true), (1024, false)] {
        let candidate = commit_files(
            &repo,
            &[
                ("tests/.devdesk/task/Cargo.toml", &package),
                ("tests/.devdesk/task/tests/behavior.rs", &expects(memory)),
            ],
        );
        let result = rust_receipt(&tests, &rust_request(&seed, candidate, red));
        assert_eq!(result["status"], "succeeded", "{result:#}");
        assert_eq!(result["expected_failure"], red);
        assert_eq!(result["counts"][if red { "failed" } else { "passed" }], 1);
    }
    let mut regression = rust_request(&seed, revision, false);
    let recipe = regression.recipe.as_mut().unwrap();
    recipe.runner = TestRunner::Command;
    recipe.files = vec!["Cargo.toml".into()];
    recipe.command = Some(TestCommand {
        argv: ["cargo", "test", "--locked", "-p", "devdesk-domain", "--lib"]
            .map(str::to_owned)
            .to_vec(),
        cwd: ".".into(),
        environment: Default::default(),
    });
    let result = rust_receipt(&tests, &regression);
    assert_eq!(result["status"], "succeeded", "{result:#}");
    assert!(result["counts"]["passed"].as_u64().unwrap() > 50);
}

fn mixed_request(seed: &TestRequest, candidate: String, red: bool, files: &[&str]) -> TestRequest {
    let mut request = rust_request(seed, candidate, red);
    let recipe = request.recipe.as_mut().unwrap();
    recipe.runner = TestRunner::Mixed;
    recipe.files = files
        .iter()
        .map(|file| format!("tests/.devdesk/task/{file}"))
        .collect();
    request
}

/// `[runner, tests, failed]` of every part of a receipt.
fn parts(receipt: &Value) -> Value {
    let part = |part: &Value| {
        json!([
            part["runner"],
            part["counts"]["tests"],
            part["counts"]["failed"]
        ])
    };
    receipt["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(part)
        .collect()
}

#[test]
#[ignore = "requires DEVDESK_TEST_RUST_IMAGE, the Rust sandbox, and actual Docker daemon"]
fn tests_in_three_languages_share_one_receipt() {
    let root = tempfile::tempdir().unwrap();
    let tests = CommandTests::new(root.path()).unwrap();
    let seed = fixture(root.path(), "// unrelated", "red");
    let repo = Path::new(&seed.code.as_ref().unwrap().workspace.path).to_owned();
    let package = format!("{RUST_PACKAGE}sample = {{ path = \"../../..\" }}\n");
    let files = ["a.test.mjs", "Cargo.toml", "tests/behavior.rs", "test_b.py"];
    let python = "import sys, unittest\nsys.path.insert(0, '/work')\nfrom tool import twice\nclass T(unittest.TestCase):\n    def test_value(self):\n        self.assertEqual(twice(2), 4)\n";
    let sources = |rust: &str, python_result: &str| {
        commit_files(
            &repo,
            &[
                (
                    "Cargo.toml",
                    "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
                ),
                (
                    "src/lib.rs",
                    &format!("pub fn twice(n: u8) -> u8 {{ {rust} }}\n"),
                ),
                ("value.mjs", "export const twice = (n) => n * 2;\n"),
                (
                    "tool.py",
                    &format!("def twice(n):\n    return {python_result}\n"),
                ),
                ("tests/.devdesk/task/Cargo.toml", &package),
                (
                    "tests/.devdesk/task/tests/behavior.rs",
                    "#[test]\nfn behavior() {\n    assert_eq!(sample::twice(2), 4);\n}\n",
                ),
                (
                    "tests/.devdesk/task/a.test.mjs",
                    "import test from 'node:test';\nimport assert from 'node:assert/strict';\nimport { twice } from '../../../value.mjs';\ntest('twice', () => assert.equal(twice(2), 4));\n",
                ),
                ("tests/.devdesk/task/test_b.py", python),
            ],
        )
    };
    let red = rust_receipt(
        &tests,
        &mixed_request(&seed, sources("n", "n"), true, &files),
    );
    assert_eq!(red["status"], "succeeded", "{red:#}");
    assert_eq!(
        parts(&red),
        json!([
            ["node_test", 1, 0],
            ["cargo_test", 1, 1],
            ["python_unittest", 1, 1]
        ])
    );
    assert_eq!(red["counts"]["failed"], 2);
    let fixed = sources("n * 2", "n * 2");
    let green = rust_receipt(&tests, &mixed_request(&seed, fixed, false, &files));
    assert_eq!(green["status"], "succeeded", "{green:#}");
    assert_eq!(
        green["counts"],
        json!({"tests":3,"passed":3,"failed":0,"skipped":0,"cancelled":0,"todo":0})
    );
    // One part that does not compile voids the receipt, although the others ran and failed.
    let broken = sources("missing(n)", "n");
    let result = rust_receipt(&tests, &mixed_request(&seed, broken, true, &files));
    assert_eq!(result["failure_type"], "environment", "{result:#}");
}

/// A task of this repository that changes JavaScript and Rust together.
#[test]
#[ignore = "requires DEVDESK_TEST_RUST_IMAGE, prepared crates and actual Docker daemon"]
fn a_task_of_this_repository_tests_javascript_and_rust_together() {
    let root = tempfile::tempdir().unwrap();
    let tests = CommandTests::new(root.path()).unwrap();
    let seed = fixture(root.path(), "// unrelated", "red");
    let repo = Path::new(&seed.code.as_ref().unwrap().workspace.path).to_owned();
    check_out_this_repository(&repo);
    let package =
        format!("{RUST_PACKAGE}devdesk-domain = {{ path = \"../../../crates/domain\" }}\n");
    let files = ["branch.test.mjs", "Cargo.toml", "tests/behavior.rs"];
    for (memory, branch, red) in [(2048, "work", true), (1024, "tasks", false)] {
        let candidate = commit_files(
            &repo,
            &[
                ("tests/.devdesk/task/Cargo.toml", &package),
                (
                    "tests/.devdesk/task/tests/behavior.rs",
                    &format!(
                        "#[test]\nfn isolated_tests_have_one_gigabyte() {{\n    assert_eq!(devdesk_domain::isolated_test_permissions().limits.memory_mb, {memory});\n}}\n"
                    ),
                ),
                (
                    "tests/.devdesk/task/branch.test.mjs",
                    &format!(
                        "import test from 'node:test';\nimport assert from 'node:assert/strict';\nimport {{ worktreeBranch }} from '../../../plugins/software-development/runtime/worker.mjs';\ntest('branch of a task', () => assert.equal(worktreeBranch({{ kind: 'task', owner: 'a' }}).branch, 'devdesk/{branch}/a'));\n"
                    ),
                ),
            ],
        );
        let result = rust_receipt(&tests, &mixed_request(&seed, candidate, red, &files));
        println!("{result:#}");
        assert_eq!(result["status"], "succeeded", "{result:#}");
        assert_eq!(result["expected_failure"], red);
        let failed = u8::from(red);
        assert_eq!(
            parts(&result),
            json!([["node_test", 1, failed], ["cargo_test", 1, failed]])
        );
    }
}
