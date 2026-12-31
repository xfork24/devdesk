//! Verify terminal delivery provenance before exporting a clean tree for the SDK.
use super::*;
use crate::git::ExportBudget;
use devdesk_adapters::domain_packages::is_digest;
use devdesk_core::extension_runtime::{WorkflowHeaderFacts, one, restored};

fn value<'a>(obj: &'a Value, key: &str) -> Result<&'a str> {
    obj[key]
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| err("invalid_params", format!("交付缺少 {key}")))
}

/// Compare the recorded mainline head with the baseline the requirements were signed on.
pub(super) fn verify_start_head(engine: &Engine, project: &str, baseline: &str) -> Result<()> {
    let head = devdesk_engineering::recorded_main_head(engine.store.as_ref(), project)?;
    start_head_matches(head.as_deref(), baseline)
}

fn start_head_matches(head: Option<&str>, baseline: &str) -> Result<()> {
    match head {
        Some(head) if head != baseline => Err(err(
            "blocked",
            format!(
                "目标项目记录的主干头 {head} 与已签基线 {baseline} 不一致：新工作会从记录的主干头开始，之后的回归和合入都会因起点不符失败。远端主干有外部提交时，请先在目标项目执行 repository.refresh 同步，或让需求基线与记录的主干头一致，再重发"
            ),
        )),
        _ => Ok(()),
    }
}

pub(super) fn preflight(config: &Value) -> Result<()> {
    let tests = &config["data"]["extension_configurations"]["test_configuration"];
    let tests = if tests.is_object() {
        tests
    } else {
        &config["data"]["test_configuration"]
    };
    let regression = &tests["regression"];
    require(
        tests["independent_runner"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
            && (regression.is_null()
                || (regression.is_object()
                    // Repository discovery deliberately drops requested image names.
                    // tests.project freezes the actual Sandbox image before execution.
                    && regression.get("image").is_none_or(|image| {
                        image
                            .as_str()
                            .and_then(|v| v.strip_prefix("sha256:"))
                            .is_some_and(is_digest)
                    }))),
        "受管构建需要明确独立测试运行器，已配置项目回归时镜像需使用固定摘要",
    )
}

fn receipt(target: &Engine, pin: &Value, tool: &str) -> Result<Value> {
    let output = restored(
        target,
        &one(
            target.store.as_ref(),
            "governance",
            value(pin, "output_id")?,
        )?,
    )?;
    let data = output.data;
    require(
        output.immutable
            && output.r#type == "workflow_output"
            && data["execution_id"] == pin["execution_id"]
            && data["input_digest"] == pin["input_digest"]
            && data["provenance"]["kind"] == "platform"
            && data["provenance"]["tool"] == tool
            && data["provenance"]["pointer"] == "",
        "制品必须来自原执行确切的平台回执",
    )?;
    Ok(data["value"].clone())
}

/// Whether this regression receipt tested exactly `revision`.
fn tested_revision(test: &Value, revision: &str) -> bool {
    test["candidate"] == revision
}

fn validate_merge(merge: &Value) -> Result<&str> {
    let commit = value(merge, "revision")?;
    require(
        matches!(commit.len(), 40 | 64)
            && commit.bytes().all(|b| b.is_ascii_hexdigit())
            && merge["pull_request"]["merged"] == true
            && merge["pull_request"]["merge_commit"] == commit
            && merge["synchronized"] == true
            && merge["sync"]["synchronized"] == true
            && merge["sync"]["revision"] == commit,
        "合入与同步回执未锁定同一提交",
    )?;
    Ok(commit)
}

pub(super) fn validate_regression(test: &Value, revision: &str) -> Result<()> {
    if test["skipped"] == true {
        require(
            test["status"] == "succeeded"
                && test["candidate"] == revision
                && test["reason"] == "no_regression_configured"
                && test["writer_revoked"] == true
                && test["expected_failure"] == false
                && test["assertion_failed"] == false
                && test["exit_code"].is_null()
                && test["execution"].is_null()
                && test["counts"]["tests"] == 0,
            "未配置项目回归时须提供有效的跳过回执",
        )?;
        return Ok(());
    }
    require(
        test["status"] == "succeeded"
            && test["origin"] == "external"
            && test["candidate"] == revision
            && test["skipped"] != true
            && test["waived"] != true
            && test["exit_code"] == 0
            && test["counts"]["tests"].as_u64().is_some_and(|n| n > 0)
            && test["counts"]["tests"] == test["counts"]["passed"]
            && test["writer_revoked"] == true
            && test["image_digest"] == test["recipe"]["image"]
            && test["image_digest"]
                .as_str()
                .and_then(|s| s.strip_prefix("sha256:"))
                .is_some_and(is_digest)
            && test["execution"]["recipe_digest"]
                .as_str()
                .is_some_and(is_digest),
        "受管制品要求已配置回归的源版本和合入候选均实际执行并通过",
    )?;
    Ok(())
}

// Reused archives and deliveries started before the CI gate was installed
// must also have an actual successful run on the published revision.
pub(super) fn require_published_ci(
    root: &Path,
    repo: &str,
    branch: &str,
    revision: &str,
    delivered_by: Option<(&str, u64)>,
) -> Result<Value> {
    github::GitHubPullRequests::new(root)?
        .final_domain_ci(repo, branch, revision, delivered_by)?
        .ok_or_else(|| err("blocked",format!("尚未取得 {repo} {branch} {revision} 的 GitHub Actions 成功回执，请检查托管工作流并在完成后重试")))
}

fn check_published_ci(root: &Path, merge: &Value, commit: &str) -> Result<()> {
    let pr = &merge["pull_request"];
    let repository = value(pr, "repository")?;
    let branch = value(pr, "base_branch")?;
    if let Some(ci) = merge.get("github_actions") {
        require(
            ci["sha"] == commit
                && ci["repository"] == repository
                && ci["branch"] == branch
                && ci["workflow"] == github_delivery::actions::WORKFLOW
                && ci["runs"].as_array().is_some_and(|runs| {
                    runs.iter().any(|run| {
                        // Receipts written before one run was enough name no branch
                        // and always hold the target branch's push run.
                        let target =
                            run["event"] == "push" && run.get("branch").is_none_or(|b| b == branch);
                        let tested = pr["head"] == commit
                            && run["branch"].is_string()
                            && run["branch"] == pr["head_branch"]
                            && matches!(run["event"].as_str(), Some("push" | "pull_request"));
                        (target || tested)
                            && run["conclusion"] == "success"
                            && run["run_id"].is_u64()
                            && run["attempt"].is_u64()
                            && run["job_id"].is_u64()
                    })
                }),
            "领域 CI 回执与已合入的仓库、分支或提交不符",
        )?;
    } else {
        let delivered_by = pr["head_branch"].as_str().zip(pr["number"].as_u64());
        require_published_ci(root, repository, branch, commit, delivered_by)?;
    }
    Ok(())
}

/// A reused regression is only as good as its tree equality, so both commits are
/// read from the repository again instead of trusting the receipt.
fn verify_reused_tree(test: &Value, tree: impl Fn(&str) -> Result<String>) -> Result<()> {
    let Some(reuse) = test.get("reuse") else {
        return Ok(());
    };
    for side in ["executed", "requested"] {
        let row = &reuse[side];
        require(
            test["tree"] == tree(value(row, "revision")?)? && row["tree"] == test["tree"],
            "复用的回归与本次版本的实际源码树不同",
        )?;
    }
    Ok(())
}

fn evidence(root: &Path, target: &Engine, ticket: &Value, report: &Value) -> Result<Value> {
    let h = WorkflowHeaderFacts::read(target, value(report, "root")?)?;
    let runtime = &h.instance;
    require(
        runtime.status == StepExecutionStatus::Completed
            && ticket["target_owner"] == runtime.owner_id
            && report["revision"] == h.record.revision,
        "委托与已完成交付版本不符",
    )?;
    let merge = receipt(target, &report["outputs"]["result"], "git.delivery.merge")?;
    let commit = validate_merge(&merge)?;
    check_published_ci(root, &merge, commit)?;
    let regression = |kind: &str, revision: &str| -> Result<(Value, Value)> {
        // A workflow composed at run time declares no evidence table. Its regressions are the
        // platform `tests.project` receipts, found by the exact revision each one tested.
        let declared = runtime.plan.document.delivery_evidence_step(kind);
        let run = runtime
            .steps
            .iter()
            .filter(|s| {
                s.status == StepExecutionStatus::Completed
                    && declared.is_none_or(|key| s.step == key)
            })
            .find(|s| {
                declared.is_some()
                    || s.outputs.get("result").is_some_and(|output_id| {
                        let pin = json!({"execution_id":s.id,"input_digest":s.input_digest,"output_id":output_id});
                        receipt(target, &pin, "tests.project")
                            .is_ok_and(|test| tested_revision(&test, revision))
                    })
            })
            .ok_or_else(|| err("storage", "缺少已完成回归"))?;
        let mut pin = json!({"execution_id":run.id,"input_digest":run.input_digest,"output_id":run.outputs.get("result")});
        let test = receipt(target, &pin, "tests.project")?;
        validate_regression(&test, revision)?;
        pin["candidate"] = json!(revision);
        pin["operation_id"] = json!(value(&test, "operation_id")?);
        pin["skipped"] = json!(test["skipped"] == true);
        pin["counts"] = test["counts"].clone();
        pin["report_sha256"] = test["report_sha256"].clone();
        pin["recipe_digest"] = test["execution"]["recipe_digest"].clone();
        pin["image_digest"] = test["image_digest"].clone();
        for key in ["tree", "environment_digest", "reuse"] {
            if let Some(value) = test.get(key) {
                pin[key] = value.clone();
            }
        }
        Ok((pin, test))
    };
    let publication = &merge["publication"];
    if ticket["request"]["entry"] == "sdk.domain-package.v2" {
        require(
            ticket["service_binding"].is_string()
                && (ticket["service_baseline"].is_null()
                    || value(ticket, "service_baseline")?
                        == value(publication, "target_revision")?),
            "合并目标与本次服务的授权基线不一致",
        )?;
    }
    let (source, source_test) =
        regression("source_regression", value(publication, "source_revision")?)?;
    let (mut candidate, candidate_test) =
        regression("candidate_regression", value(publication, "revision")?)?;
    // 委托方逐条核对用例，但读不到受托项目的回执，所以名称和结果随回报交付。
    candidate["tests"] = json!(devdesk_engineering::named_tests(&candidate_test));
    devdesk_engineering::check_regression_pair(&source_test, &candidate_test)?;
    let project = value(&ticket["request"], "destination")?;
    let git = CliGit::new(root)?;
    for test in [&source_test, &candidate_test] {
        verify_reused_tree(test, |revision| git.project_commit_tree(project, revision))?;
    }
    Ok(
        json!({"commit":commit,"source_regression":source,"candidate_regression":candidate,
        "request_revision":ticket["request"]["revision"],"repair_of":ticket["request"]["data"]["repair_of"]}),
    )
}

pub(super) fn export(
    root: &Path,
    engine: &Engine,
    ticket: &Value,
    report: &Value,
    directory: &str,
    destination: &Path,
) -> Result<Value> {
    let mut proof = evidence(root, engine, ticket, report)?;
    let project = value(&ticket["request"], "destination")?;
    let commit = value(&proof, "commit")?;
    let export = export_tree(root, project, commit, directory, destination)?;
    proof["source_manifest_digest"] = export["report"]["manifest_digest"].clone();
    Ok(proof)
}

/// Read-only evidence that `revision` is still on the remote mainline of `project`: the
/// remote head is that revision, or the local copy holds the head and `revision` is its ancestor.
pub(super) fn verify_published(
    root: &Path,
    project: &str,
    branch: &str,
    revision: &str,
) -> Result<Value> {
    require(
        matches!(revision.len(), 40 | 64) && revision.bytes().all(|b| b.is_ascii_hexdigit()),
        "必须使用完整提交核对远端主干",
    )?;
    let observed = CliGit::new(root)?.published_head_contains(project, branch, revision)?;
    Ok(published_evidence(branch, revision, observed))
}

fn published_evidence(branch: &str, revision: &str, observed: (String, &'static str)) -> Value {
    let (head, relation) = observed;
    json!({"contains":matches!(relation,"identical"|"ancestor"),"relation":relation,
        "ref":branch,"head":head,"revision":revision})
}

pub(super) fn export_tree(
    root: &Path,
    project: &str,
    commit: &str,
    directory: &str,
    destination: &Path,
) -> Result<Value> {
    require(
        matches!(commit.len(), 40 | 64) && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "必须使用完整候选提交",
    )?;
    let scope = if directory == "." {
        vec![]
    } else {
        vec![directory.to_owned()]
    };
    let export = CliGit::new(root)?.export_project_tree(
        project,
        commit,
        destination,
        &scope,
        ExportBudget::default(),
    )?;
    require(
        export["report"]["manifest_digest"]
            .as_str()
            .is_some_and(is_digest),
        "导出缺少确切来源清单",
    )?;
    Ok(export)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handoff_requires_ci_proof_for_the_actual_merged_commit() {
        let sha = "b".repeat(40);
        let mut merge = json!({
            "pull_request":{"repository":"owner/repo","base_branch":"main"},
            "github_actions":{"repository":"owner/repo","branch":"main","sha":sha,
                "workflow":".github/workflows/devdesk.yml",
                "runs":[{"event":"push","conclusion":"success","run_id":1,"attempt":2,"job_id":3}]}
        });
        let root = Path::new(".");
        check_published_ci(root, &merge, &sha).unwrap();
        assert!(check_published_ci(root, &merge, &"a".repeat(40)).is_err());
        merge["github_actions"]["runs"][0]["event"] = json!("pull_request");
        assert!(check_published_ci(root, &merge, &sha).is_err());
        merge["github_actions"]["runs"][0]["event"] = json!("push");
        merge["github_actions"]["runs"][0]["conclusion"] = json!("skipped");
        assert!(check_published_ci(root, &merge, &sha).is_err());
        // The pull request run counts only for the commit that was its head.
        merge["pull_request"]["head"] = json!(sha);
        merge["pull_request"]["head_branch"] = json!("devdesk/candidates/a");
        merge["github_actions"]["runs"] = json!([{"event":"pull_request","branch":"devdesk/candidates/a",
            "conclusion":"success","run_id":1,"attempt":2,"job_id":3}]);
        check_published_ci(root, &merge, &sha).unwrap();
        merge["pull_request"]["head"] = json!("a".repeat(40));
        assert!(check_published_ci(root, &merge, &sha).is_err());
        merge["pull_request"]["head"] = json!(sha);
        merge["github_actions"]["runs"][0]["branch"] = json!("devdesk/candidates/other");
        assert!(check_published_ci(root, &merge, &sha).is_err());
    }

    #[test]
    fn a_reused_regression_is_checked_against_the_actual_trees() {
        let (first, second, tree) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
        let test = json!({"tree":tree,"candidate":second,"reuse":{
            "executed":{"revision":first,"tree":tree},"requested":{"revision":second,"tree":tree}}});
        verify_reused_tree(&test, |_| Ok(tree.clone())).unwrap();
        verify_reused_tree(&json!({}), |_| {
            panic!("an executed run needs no tree proof")
        })
        .unwrap();
        for changed in [&first, &second] {
            assert!(
                verify_reused_tree(&test, |revision| Ok(if revision == changed {
                    "d".repeat(40)
                } else {
                    tree.clone()
                }))
                .is_err()
            );
        }
    }

    #[test]
    fn a_signed_baseline_must_equal_the_recorded_mainline_head() {
        let head = "a".repeat(40);
        let signed = "b".repeat(40);
        assert!(start_head_matches(Some(&head), &head).is_ok());
        assert!(start_head_matches(None, &signed).is_ok());
        let error = start_head_matches(Some(&head), &signed).unwrap_err();
        assert!(
            error.message.contains("repository.refresh"),
            "{}",
            error.message
        );
    }
    #[test]
    fn a_regression_is_matched_by_the_exact_revision_it_tested() {
        let receipt = json!({"candidate": "a".repeat(40), "status": "succeeded"});
        assert!(tested_revision(&receipt, &"a".repeat(40)));
        assert!(!tested_revision(&receipt, &"b".repeat(40)));
        assert!(!tested_revision(&json!({}), &"a".repeat(40)));
    }

    #[test]
    fn repository_discovery_may_defer_image_pin_to_the_execution_sandbox() {
        let mut config = json!({"data":{"test_configuration":{"independent_runner":"node_test","regression":{"runner":"node_test","files":["test.mjs"],"timeout_seconds":60}}}});
        preflight(&config).unwrap();
        config["data"]["test_configuration"]["regression"]["image"] = json!("node:latest");
        assert!(preflight(&config).is_err());
        config["data"]["test_configuration"]["regression"] = Value::Null;
        preflight(&config).unwrap();
    }
    #[test]
    fn delivery_accepts_skipped_regression_when_unconfigured() {
        let rev = "a".repeat(40);
        let mut merge = json!({"revision":rev,"synchronized":true,"sync":{"revision":rev,"synchronized":true},"pull_request":{"merged":true,"merge_commit":rev}});
        assert_eq!(validate_merge(&merge).unwrap(), rev);
        merge["sync"]["revision"] = json!("b".repeat(40));
        assert!(validate_merge(&merge).is_err());
        let mut run = json!({"origin":"external","candidate":rev,"status":"succeeded","exit_code":0,"writer_revoked":true,
            "counts":{"tests":2,"passed":2},"execution":{"recipe_digest":"1".repeat(64)}});
        let image = format!("sha256:{}", "b".repeat(64));
        run["image_digest"] = json!(image);
        run["recipe"] = json!({"image":image});
        validate_regression(&run, &rev).unwrap();
        run["recipe"]["image"] = json!("changed");
        assert!(validate_regression(&run, &rev).is_err());
        let skipped = json!({
            "operation_id":"op-1","candidate":rev,"status":"succeeded","skipped":true,"waived":false,
            "reason":"no_regression_configured","expected_failure":false,"assertion_failed":false,
            "writer_revoked":true,"exit_code":null,"counts":{"tests":0,"passed":0,"failed":0},
            "execution":null,"environment":null
        });
        validate_regression(&skipped, &rev).unwrap();
    }

    /// The step that checks the start of the work accepts the receipts the final check accepts.
    #[test]
    fn a_new_repository_without_a_regression_passes_the_default_baseline_step() {
        let catalog = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins/software-development/catalog");
        let read = |path: PathBuf| -> Value {
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        };
        let workflow = read(catalog.join("defaults.json"))["workflow_ref"].clone();
        let definition = std::fs::read_dir(catalog.join("workflows"))
            .unwrap()
            .map(|file| read(file.unwrap().path()))
            .find(|row| {
                workflow
                    == format!(
                        "{}:{}",
                        row["identity"].as_str().unwrap_or_default(),
                        row["revision"]
                    )
            })
            .unwrap();
        let rule = definition["data"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|stage| {
                stage["executor"]["operations"]
                    .as_array()
                    .into_iter()
                    .flatten()
            })
            .find(|step| step["key"] == "baseline_regression")
            .map(|step| step["completion"].clone())
            .unwrap();
        let rule: devdesk_domain::CompletionRule = serde_json::from_value(rule).unwrap();
        let passes = |change: Value| {
            let mut receipt = json!({"candidate":"abc","status":"succeeded","expected_failure":false,
                "writer_revoked":true,"exit_code":0});
            for (key, value) in change.as_object().unwrap() {
                receipt[key] = value.clone();
            }
            let port = |step: &str| (step.to_owned(), "result".to_owned());
            rule.evaluate(&devdesk_domain::WorkflowFacts {
                values: [
                    (port("baseline_regression"), receipt),
                    (port("source_workspace"), json!({"revision":"abc"})),
                ]
                .into(),
                ..Default::default()
            })
        };
        assert!(passes(json!({})));
        assert!(passes(
            json!({"exit_code":null,"skipped":true,"reason":"no_regression_configured"})
        ));
        assert!(!passes(json!({"exit_code":null})), "no result at all");
        assert!(!passes(json!({"exit_code":1})));
        assert!(!passes(json!({"candidate":"other"})));
    }
}
