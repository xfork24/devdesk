//! Trusted interpretation of the engineering.tests/1 receipt.
use devdesk_core::handler_registry::{
    EvaluationOutcome, ReceiptAssessment, ReceiptVerifier, RecoveryAdvice,
};
use devdesk_domain::{
    ExecutionFailureEffect, ExecutionFailureKind, Result, WorkflowFailure, require,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Debug)]
pub(crate) struct Report;
pub(crate) static REPORT: Report = Report;

/// What the runner printed. The receipt keeps it once, with the command that printed it.
pub(super) fn output(receipt: &Value) -> Option<&str> {
    receipt["execution"]["stdout"].as_str()
}

fn red_without_assertion(arguments: &Value, receipt: &Value) -> bool {
    let counts = &receipt["counts"];
    arguments["expect_assertion_failure"] == true
        && ((receipt["status"] == "failed" && receipt["failure_type"] == "unexpected_pass")
            || (receipt["status"] == "succeeded" && receipt["failure_type"].is_null()))
        && receipt["exit_code"] == 0
        && receipt["assertion_failed"] == false
        && receipt["expected_failure"] == false
        && !has_unrun_tests(counts)
        && counts["passed"].as_u64().is_some_and(|passed| {
            passed > 0 && counts["tests"].as_u64() == Some(passed) && counts["failed"] == 0
        })
}

fn has_unrun_tests(counts: &Value) -> bool {
    ["skipped", "cancelled", "todo"]
        .iter()
        .any(|key| counts.get(key).is_some_and(|n| n.as_u64() != Some(0)))
}

/// Parse the same native stream at capture and at independent assessment.
/// A diagnostic emitted by the test itself is never a runner summary.
pub fn parse_test_report(log: &str, exit_code: i64, timed_out: bool) -> (Value, bool) {
    let mut assertions = 0;
    let mut environment = false;
    let mut summary = None;
    for line in log.lines() {
        match serde_json::from_str::<Value>(line) {
            Ok(value) if value["devdesk_test_report"] == 1 => match value["event"].as_str() {
                Some("fail") => match value["classification"].as_str() {
                    Some("assertion") => assertions += 1,
                    Some("aggregate") => {}
                    _ => environment = true,
                },
                Some("summary") if summary.is_none() => summary = Some(value["counts"].clone()),
                Some("diagnostic")
                    if value["source"].as_str().is_some_and(|source| {
                        ["test:stdout", "test:stderr", "test:diagnostic"].contains(&source)
                    }) => {}
                _ => environment = true,
            },
            _ => environment = true,
        }
    }
    let counts = summary.unwrap_or(Value::Null);
    let failed = counts["failed"].as_u64().unwrap_or(0);
    let total = counts["tests"].as_u64().unwrap_or(0);
    environment |= timed_out
        || total == 0
        || counts["failed"].as_u64().is_none()
        || counts["passed"]
            .as_u64()
            .and_then(|n| n.checked_add(failed))
            != Some(total)
        || has_unrun_tests(&counts)
        || (failed == 0 && assertions != 0)
        || (exit_code == 0 && failed > 0)
        || (exit_code != 0 && failed == 0)
        || (failed > 0 && assertions == 0);
    (counts, environment)
}

/// What each part of a mixed report ran, as its one summary states it.
pub fn report_parts(log: &str) -> Value {
    log.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event["devdesk_test_report"] == 1 && event["event"] == "summary")
        .map_or(Value::Null, |mut summary| summary["parts"].take())
}

/// A report of a mixed recipe counts only when every part of that recipe ran tests.
pub fn parse_recipe_report(
    recipe: &Value,
    log: &str,
    exit_code: i64,
    timed_out: bool,
) -> (Value, bool) {
    let (counts, environment) = parse_test_report(log, exit_code, timed_out);
    if recipe["runner"] != json!(super::TestRunner::Mixed) {
        return (counts, environment);
    }
    let parts = report_parts(log);
    let parts = parts.as_array().map_or(&[][..], Vec::as_slice);
    let complete =
        serde_json::from_value::<super::VerificationRecipe>(recipe.clone()).is_ok_and(|recipe| {
            let expected = recipe.parts();
            expected.len() == parts.len()
                && expected.iter().zip(parts).all(|((runner, files), part)| {
                    part["runner"] == json!(runner)
                        && part["files"] == json!(files)
                        && part["counts"]["tests"].as_u64().is_some_and(|n| n > 0)
                })
        }) && ["tests", "passed", "failed"].iter().all(|key| {
            let sum: Option<u64> = parts.iter().map(|part| part["counts"][key].as_u64()).sum();
            sum.is_some() && sum == counts[key].as_u64()
        });
    (counts, environment || !complete)
}

/// A receipt whose recipe cannot be read never had the room a Rust build gets.
fn expected_permissions(recipe: &Value) -> Value {
    json!(
        serde_json::from_value::<super::VerificationRecipe>(recipe.clone()).map_or_else(
            |_| devdesk_domain::isolated_test_permissions(),
            |recipe| recipe.permissions()
        )
    )
}

impl Report {
    // Interpret Red only after matching a frozen business or isolated trial plan.
    // Never infer Red from a failing exit status or from the model's report.
    fn measure(&self, arguments: &Value, r: &Value, red_trial: bool) -> Result<ReceiptAssessment> {
        let candidate = r["candidate"].as_str().unwrap_or_default();
        let printed = output(r);
        let log = printed.unwrap_or_default();
        let runner = &r["recipe"]["runner"];
        let digest = |id: &str| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit());
        let (observed, environment) = parse_recipe_report(
            &r["recipe"],
            log,
            r["exit_code"].as_i64().unwrap_or(-1),
            r["failure_type"] == "timeout",
        );
        require(
            r["origin"] == "external"
                && r["writer_revoked"] == true
                && (r["expected_failure"] == false || (red_trial && r["expected_failure"] == true))
                && printed.is_some()
                && observed == r["counts"]
                && (*runner != json!(super::TestRunner::Mixed) || r["parts"] == report_parts(log))
                && matches!(candidate.len(), 40 | 64)
                && candidate.bytes().all(|b| b.is_ascii_hexdigit())
                && arguments["workspace"]["revision"] == candidate
                && r["report_sha256"] == format!("{:x}", Sha256::digest(log.as_bytes()))
                && r["container_id"].as_str().is_some_and(digest)
                && r["image_digest"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("sha256:"))
                    .is_some_and(digest)
                && serde_json::from_value::<super::TestRunner>(runner.clone()).is_ok()
                && r["permissions"] == expected_permissions(&r["recipe"]),
            "独立验证缺少原工作版本、真实容器、权限或报告摘要",
        )?;
        let failed = observed["failed"].as_u64();
        let (outcome, reason) = match self.recovery(arguments, r) {
            Some(RecoveryAdvice::ExpectedFailure)
                if red_trial
                    && !environment
                    && failed > Some(0)
                    && r["exit_code"].as_i64().is_some_and(|c| c > 0) =>
            {
                (EvaluationOutcome::Passed, "assertion_reproduced")
            }
            Some(RecoveryAdvice::MissingCoverage | RecoveryAdvice::MetByPrevious)
                if red_trial && !environment && r["failure_type"] == "unexpected_pass" =>
            {
                (EvaluationOutcome::Failed, "assertion_not_reproduced")
            }
            _ if red_trial && !environment => (
                EvaluationOutcome::InsufficientEvidence,
                "invalid_red_receipt",
            ),
            Some(RecoveryAdvice::MissingCoverage | RecoveryAdvice::MetByPrevious)
                if !environment =>
            {
                (EvaluationOutcome::InsufficientEvidence, "missing_coverage")
            }
            Some(RecoveryAdvice::Environment) if environment => {
                (EvaluationOutcome::Environment, "environment")
            }
            Some(RecoveryAdvice::Assertion)
                if !environment
                    && failed > Some(0)
                    && r["exit_code"].as_i64().is_some_and(|code| code != 0) =>
            {
                (EvaluationOutcome::Failed, "assertion")
            }
            None if !environment
                && failed == Some(0)
                && r["status"] == "succeeded"
                && r["exit_code"] == 0
                && r["assertion_failed"] == false
                && r["failure_type"].is_null() =>
            {
                (EvaluationOutcome::Passed, "passed")
            }
            _ => (EvaluationOutcome::InsufficientEvidence, "incomplete_report"),
        };
        Ok(ReceiptAssessment {
            outcome,
            reason: reason.into(),
            environment: json!({"candidate":candidate,"image_digest":r["image_digest"],"runner":runner,"permissions":r["permissions"]}),
            observation: json!({"container_id":r["container_id"],"candidate":candidate,"image_digest":r["image_digest"],
                "status":r["status"],"counts":observed,"recipe":r["recipe"],"assertion_failed":r["assertion_failed"],
                "report_sha256":r["report_sha256"],"report_excerpt":log.chars().take(4096).collect::<String>()}),
        })
    }
}
impl ReceiptVerifier for Report {
    fn contract(&self) -> &'static str {
        crate::ENGINEERING_TESTS
    }

    fn assess(&self, arguments: &Value, receipt: &Value) -> Result<ReceiptAssessment> {
        self.measure(arguments, receipt, false)
    }

    fn assess_planned(
        &self,
        arguments: &Value,
        receipt: &Value,
        plan: &Value,
    ) -> Result<ReceiptAssessment> {
        let action = &plan["Test"];
        let Some(base) = action["test_base"].as_str() else {
            return self.assess(arguments, receipt);
        };
        let red = action["expect_assertion_failure"] == true;
        require(
            red == (arguments["expect_assertion_failure"] == true)
                && (!red
                    || arguments["workspace"]["trial_id"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty())),
            "对照预期与冻结的隔离测试计划不符",
        )?;
        let mut assessment = self.measure(arguments, receipt, red)?;
        let workspace = &arguments["workspace"];
        require(
            workspace["changes"]["base_revision"] == base
                && action["origin"] == "external"
                && workspace["changes"]["revision"] == receipt["candidate"]
                && ["candidate", "operation_id", "environment", "recipe"]
                    .iter()
                    .all(|k| !action[*k].is_null() && action[*k] == receipt[*k])
                && action["recipe"]["image"] == receipt["image_digest"],
            "独立测试与已核对的原基线、冻结环境或配方不一致",
        )?;
        // The runner and all its options stay fixed. Only declared test files
        // can vary, after Git has verified the complete delta for this action.
        let mut settings = action["recipe"].clone();
        let Value::Object(recipe) = &mut settings else {
            return Err(devdesk_domain::err("adapter_contract", "冻结执行配方缺失"));
        };
        recipe.remove("files");
        assessment.environment = json!({"test_base":base,"owner_id":workspace["owner_id"],"recipe":settings,
            "runner":receipt["recipe"]["runner"],"reporter":action["reporter"]["digest"],
            "image_digest":receipt["image_digest"],"permissions":receipt["permissions"]});
        assessment.observation["test_base"] = json!(base);
        if red {
            assessment.environment["expect_assertion_failure"] = json!(true);
            assessment.observation["expected_failure"] = receipt["expected_failure"].clone();
        }
        Ok(assessment)
    }

    fn sample_predicate(&self) -> Option<(&'static str, Value)> {
        Some(("/expected_failure", json!(true)))
    }

    fn assess_business(
        &self,
        arguments: &Value,
        receipt: &Value,
        plan: &Value,
    ) -> Result<ReceiptAssessment> {
        if arguments["expect_assertion_failure"] != true {
            return self.assess(arguments, receipt);
        }
        let action = &plan["Test"];
        let workspace = &arguments["workspace"];
        let owner = &workspace["owner_id"];
        let baseline = Option::<crate::ports::TestBaseline>::deserialize(&action["baseline"])
            .map_err(|e| devdesk_domain::err("adapter_contract", e.to_string()))?
            .map_or(Value::Null, |baseline| baseline.receipt());
        require(
            action["expect_assertion_failure"] == true
                && action["origin"] == "external"
                && action["test_base"].is_null()
                && workspace["trial_id"].is_null()
                && owner.as_str().is_some_and(|s| !s.is_empty())
                && receipt["baseline"] == baseline
                && action["code"]["source"]["owner"] == *owner
                && workspace["changes"]["revision"] == receipt["candidate"]
                && ["candidate", "operation_id", "environment", "recipe"]
                    .iter()
                    .all(|k| !action[*k].is_null() && action[*k] == receipt[*k])
                && action["recipe"]["image"] == receipt["image_digest"],
            "业务检查与原任务、冻结执行或独立测试报告不一致",
        )?;
        let mut result = self.measure(arguments, receipt, true)?;
        result.observation["expected_failure"] = receipt["expected_failure"].clone();
        result.observation["owner_id"] = owner.clone();
        Ok(result)
    }

    fn execution_failure(
        &self,
        call: &str,
        args: &Value,
        receipt: &Value,
    ) -> Option<WorkflowFailure> {
        let candidate = args["workspace"]["revision"].as_str()?;
        if receipt["operation_id"] != call
            || receipt["candidate"] != candidate
            || receipt["status"] != "failed"
            || receipt["origin"] != "external"
            || receipt["writer_revoked"] != true
            || receipt["expected_failure"] != false
            || !receipt["exit_code"].as_i64().is_some_and(|code| code != 0)
        {
            return None;
        }
        let (code, message, kind) = match self.recovery(args, receipt)? {
            RecoveryAdvice::Environment => (
                "project_regression_environment",
                format!(
                    "项目回归测试环境失败，原报告已保留。{}修复运行环境后可按原额度重试。",
                    environment_reason(receipt)
                ),
                ExecutionFailureKind::Technical,
            ),
            RecoveryAdvice::Assertion => (
                "project_regression_assertion",
                "项目回归测试断言失败，原报告已保留。核对原因后可按原额度复测同一候选。".into(),
                ExecutionFailureKind::Business,
            ),
            _ => return None,
        };
        Some(WorkflowFailure {
            code: code.into(),
            message,
            source_ref: call.into(),
            kind,
            effect: ExecutionFailureEffect::NotApplied,
        })
    }

    fn recovery(&self, args: &Value, receipt: &Value) -> Option<RecoveryAdvice> {
        match (
            receipt["status"].as_str()?,
            receipt["failure_type"].as_str(),
            receipt["assertion_failed"].as_bool(),
        ) {
            ("failed", Some("environment" | "timeout"), Some(false)) => {
                Some(RecoveryAdvice::Environment)
            }
            ("failed", Some("assertion"), Some(true)) => Some(RecoveryAdvice::Assertion),
            ("succeeded", None, Some(true))
                if args["expect_assertion_failure"] == true
                    && receipt["expected_failure"] == true =>
            {
                Some(RecoveryAdvice::ExpectedFailure)
            }
            _ if red_without_assertion(args, receipt) => {
                Some(if receipt["baseline"]["kind"] == "previous_candidate" {
                    RecoveryAdvice::MetByPrevious
                } else {
                    RecoveryAdvice::MissingCoverage
                })
            }
            _ => None,
        }
    }
    fn matches_subject(&self, subject: &Value, receipt: &Value) -> bool {
        subject["revision"]
            .as_str()
            .is_some_and(|revision| !revision.is_empty() && receipt["candidate"] == revision)
    }
    fn diagnostics(&self, value: &Value) -> Value {
        let mut details = Vec::new();
        for line in output(value).unwrap_or_default().lines() {
            let Ok(event) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let diagnostic = &event["diagnostic"];
            let message = match event["event"].as_str() {
                Some("fail") => diagnostic
                    .pointer("/details/error/message")
                    .and_then(Value::as_str),
                Some("diagnostic") => diagnostic["message"]
                    .as_str()
                    .filter(|s| s.contains("Error") || s.contains("MODULE_NOT_FOUND")),
                _ => None,
            };
            if let Some(message) = message {
                details.push(json!({"test":diagnostic["name"],"file":diagnostic["file"],"message":message.chars().take(512).collect::<String>()}));
                if details.len() == 8 {
                    break;
                }
            }
        }
        json!({"candidate":value["candidate"],"counts":value["counts"],"diagnostics":details})
    }

    fn original_contract(&self, value: &Value) -> Option<Value> {
        value["recipe"].is_object().then(|| json!({"cases":value["cases"],"interfaces":value["interfaces"],"recipe":value["recipe"]}))
    }
}

/// What the runner itself said stopped the run, as one sentence.
fn environment_reason(receipt: &Value) -> String {
    if receipt["failure_type"] == "timeout" {
        return "测试运行超时。".into();
    }
    let events = output(receipt).unwrap_or_default().lines();
    let said = events
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["event"] == "fail")
        .find_map(|event| {
            let diagnostic = &event["diagnostic"];
            diagnostic
                .pointer("/details/error/message")
                .or_else(|| diagnostic.get("message"))
                .and_then(Value::as_str)
                .map(|text| text.trim().chars().take(300).collect::<String>())
        })
        .filter(|text| !text.is_empty());
    said.map_or_else(String::new, |text| format!("原因：{text}。"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_report_requires_one_complete_summary_without_skips() {
        let summary = |counts: Value| {
            json!({"devdesk_test_report":1,"event":"summary","counts":counts}).to_string()
        };
        let complete = summary(json!({"tests":1,"passed":1,"failed":0}));
        assert!(!parse_test_report(&complete, 0, false).1);
        for log in [
            format!("{complete}\n{complete}"),
            summary(json!({"tests":1,"passed":1})),
            summary(json!({"tests":2,"passed":1,"failed":0})),
            summary(json!({"tests":1,"passed":1,"failed":0,"skipped":1})),
        ] {
            assert!(parse_test_report(&log, 0, false).1, "{log}");
        }
    }

    #[test]
    fn every_part_of_a_mixed_recipe_has_to_run() {
        let (node, python) = ("tests/a.test.mjs", "tests/test_b.py");
        let recipe = json!({"runner":"mixed","files":[node,python],"timeout_seconds":60});
        let part = |runner: &str, file: &str, tests: u64, failed: u64| {
            json!({"runner":runner,"files":[file],
                "counts":{"tests":tests,"passed":tests - failed,"failed":failed}})
        };
        let report = |tests: u64, failed: u64, parts: Value| {
            let mut log = String::new();
            if failed > 0 {
                log += "{\"devdesk_test_report\":1,\"event\":\"fail\",\"classification\":\"assertion\"}\n";
            }
            let summary = json!({"devdesk_test_report":1,"event":"summary","parts":parts,
                "counts":{"tests":tests,"passed":tests - failed,"failed":failed}});
            log + &summary.to_string()
        };
        let complete = json!([
            part("node_test", node, 2, 1),
            part("python_unittest", python, 1, 0)
        ]);
        let read = |log: &str, exit: i64| parse_recipe_report(&recipe, log, exit, false);
        let (counts, environment) = read(&report(3, 1, complete.clone()), 1);
        assert!(!environment);
        assert_eq!(counts["failed"], 1);
        for (why, tests, parts) in [
            ("no parts", 3, Value::Null),
            ("a missing part", 2, json!([part("node_test", node, 2, 1)])),
            (
                "a part without tests",
                2,
                json!([
                    part("node_test", node, 2, 1),
                    part("python_unittest", python, 0, 0)
                ]),
            ),
            (
                "other files",
                3,
                json!([
                    part("node_test", node, 2, 1),
                    part("python_unittest", "tests/other.py", 1, 0)
                ]),
            ),
            ("another sum", 4, complete.clone()),
        ] {
            assert!(read(&report(tests, 1, parts), 1).1, "{why}");
        }
        // The configuration of a single runner reads its report as before.
        let single = json!({"runner":"node_test","files":[node],"timeout_seconds":60});
        assert!(!parse_recipe_report(&single, &report(3, 1, Value::Null), 1, false).1);
    }

    #[test]
    fn signed_context_and_native_report_are_required_for_an_attributable_outcome() {
        let candidate = "a".repeat(40);
        let args = json!({"workspace":{"revision":candidate}});
        let bind_report = |r: &mut Value, assertion: bool| {
            let failure = if assertion {
                r#"{"devdesk_test_report":1,"event":"fail","classification":"assertion"}
"#
            } else {
                ""
            };
            let summary = json!({"devdesk_test_report":1,"event":"summary","counts":r["counts"]});
            let log = format!("{failure}{summary}");
            r["report_sha256"] = json!(format!("{:x}", Sha256::digest(log.as_bytes())));
            r["execution"] = json!({"stdout":log});
        };
        let mut r = json!({"candidate":candidate,"image_digest":format!("sha256:{}", "c".repeat(64)),
            "container_id":"b".repeat(64),"permissions":devdesk_domain::isolated_test_permissions(),
            "recipe":{"runner":"node_test"},"origin":"external","writer_revoked":true,"exit_code":0,
            "status":"succeeded","assertion_failed":false,"expected_failure":false,
            "counts":{"tests":1,"passed":1,"failed":0}});
        bind_report(&mut r, false);
        assert!(REPORT.matches_subject(&args["workspace"], &r));
        assert!(!REPORT.matches_subject(&json!({"revision":"other"}), &r));
        assert!(!REPORT.matches_subject(&Value::Null, &Value::Null));
        assert_eq!(
            REPORT.assess(&args, &r).unwrap().outcome,
            EvaluationOutcome::Passed
        );
        for (key, value) in [
            ("counts", json!({"tests":7,"passed":7,"failed":0})),
            ("image_digest", json!("sha256:abc")),
            ("container_id", json!("runner1")),
            ("permissions", json!({})),
            ("recipe", json!({"runner":"unregistered"})),
        ] {
            let mut forged = r.clone();
            forged[key] = value;
            assert!(REPORT.assess(&args, &forged).is_err(), "forged {key}");
        }
        for key in [
            "candidate",
            "execution",
            "report_sha256",
            "container_id",
            "image_digest",
            "recipe",
            "permissions",
            "origin",
            "writer_revoked",
        ] {
            let mut forged = r.clone();
            forged[key] = Value::Null;
            assert!(REPORT.assess(&args, &forged).is_err(), "{key}");
        }
        r["status"] = json!("failed");
        r["failure_type"] = json!("assertion");
        r["exit_code"] = json!(1);
        r["assertion_failed"] = json!(true);
        assert_eq!(
            REPORT.assess(&args, &r).unwrap().outcome,
            EvaluationOutcome::InsufficientEvidence
        );
        r["counts"] = json!({"tests":1,"passed":0,"failed":1});
        bind_report(&mut r, true);
        assert_eq!(
            REPORT.assess(&args, &r).unwrap().outcome,
            EvaluationOutcome::Failed
        );
        r["failure_type"] = json!("environment");
        r["assertion_failed"] = json!(false);
        bind_report(&mut r, false);
        assert_eq!(
            REPORT.assess(&args, &r).unwrap().outcome,
            EvaluationOutcome::Environment
        );
    }
    #[test]
    fn an_environment_failure_says_what_the_runner_said() {
        let refused = json!({"devdesk_test_report":1,"event":"fail","classification":"environment",
            "diagnostic":{"message":"ValueError('the repository carries no domain SDK in .devdesk/ci')"}});
        let summary = json!({"devdesk_test_report":1,"event":"summary","counts":{"tests":0}});
        let receipt = json!({"operation_id":"run","candidate":"c","status":"failed","origin":"external",
            "writer_revoked":true,"expected_failure":false,"exit_code":1,"failure_type":"environment",
            "assertion_failed":false,"execution":{"stdout":format!("{refused}\n{summary}")}});
        let args = json!({"workspace":{"revision":"c"}});
        let told = |receipt: &Value| {
            let failure = REPORT.execution_failure("run", &args, receipt).unwrap();
            assert_eq!(failure.code, "project_regression_environment");
            failure.message
        };
        assert!(told(&receipt).contains("carries no domain SDK in .devdesk/ci"));
        let mut slow = receipt.clone();
        slow["failure_type"] = json!("timeout");
        assert!(told(&slow).contains("测试运行超时"));
        let mut silent = receipt.clone();
        silent["execution"]["stdout"] = json!("");
        assert!(!told(&silent).contains("原因："));
    }
    #[test]
    fn v06_different_test_commits_share_only_a_verified_business_baseline() {
        let base = "a".repeat(40);
        let owner = devdesk_core::id();
        let image = format!("sha256:{}", "d".repeat(64));
        let recipe = json!({"runner":"node_test","files":[format!("tests/.devdesk/{owner}/delivery.test.mjs")],"image":image,"timeout_seconds":60});
        let counts = json!({"tests":1,"passed":1,"failed":0});
        let log = json!({"devdesk_test_report":1,"event":"summary","counts":counts}).to_string();
        let sample = |commit: char| {
            let candidate = commit.to_string().repeat(40);
            let workspace = json!({"revision":candidate,"owner_id":owner,"workspace_id":"work","changes":{"base_revision":base,"revision":candidate}});
            let args = json!({"workspace":workspace,"recipe":recipe});
            let r = json!({"candidate":candidate,"image_digest":image,"container_id":"c".repeat(64),
                "operation_id":"run","environment":"sandbox","permissions":devdesk_domain::isolated_test_permissions(),
                "recipe":recipe,"origin":"external","writer_revoked":true,"exit_code":0,
                "status":"succeeded","assertion_failed":false,"expected_failure":false,
                "counts":counts,"execution":{"stdout":log},"report_sha256":format!("{:x}",Sha256::digest(log.as_bytes()))});
            let plan = json!({"Test":{"operation_id":"run","environment":"sandbox","origin":"external","candidate":candidate,"recipe":recipe,"test_base":base}});
            (args, r, plan)
        };
        let (mut red, mut result, mut red_plan) = sample('c');
        red["expect_assertion_failure"] = json!(true);
        red["workspace"]["trial_id"] = json!(devdesk_core::id());
        red_plan["Test"]["expect_assertion_failure"] = json!(true);
        result["status"] = json!("failed");
        result["failure_type"] = json!("unexpected_pass");
        let mut business = red.clone();
        business["workspace"]
            .as_object_mut()
            .unwrap()
            .remove("trial_id");
        let mut business_plan = red_plan.clone();
        business_plan["Test"]
            .as_object_mut()
            .unwrap()
            .remove("test_base");
        business_plan["Test"]["code"] = json!({"source":{"owner":owner}});
        assert_eq!(
            REPORT
                .assess_business(&business, &result, &business_plan)
                .unwrap()
                .outcome,
            EvaluationOutcome::Failed
        );
        assert_eq!(
            REPORT.recovery(&business, &result),
            Some(RecoveryAdvice::MissingCoverage)
        );
        assert!(
            REPORT
                .assess_business(&red, &result, &business_plan)
                .is_err()
        );
        assert!(
            REPORT
                .assess_business(&business, &result, &red_plan)
                .is_err()
        );
        for field in [
            "operation_id",
            "environment",
            "candidate",
            "recipe",
            "code",
            "expect_assertion_failure",
        ] {
            let mut changed = business_plan.clone();
            changed["Test"][field] = Value::Null;
            assert!(
                REPORT
                    .assess_business(&business, &result, &changed)
                    .is_err(),
                "{field}"
            );
        }
        assert_eq!(
            REPORT
                .assess_planned(&red, &result, &red_plan)
                .unwrap()
                .outcome,
            EvaluationOutcome::Failed
        );
        result["counts"] = json!({"passed":0,"failed":1,"tests":1});
        result["status"] = json!("succeeded");
        result["failure_type"] = Value::Null;
        result["assertion_failed"] = json!(true);
        result["expected_failure"] = json!(true);
        result["exit_code"] = json!(1);
        let log = format!(
            "{}\n{}",
            json!({"devdesk_test_report":1,"event":"fail","classification":"assertion"}),
            json!({"devdesk_test_report":1,"event":"summary","counts":result["counts"]})
        );
        result["report_sha256"] = json!(format!("{:x}", Sha256::digest(log.as_bytes())));
        result["execution"]["stdout"] = json!(log);
        assert_eq!(
            REPORT
                .assess_planned(&red, &result, &red_plan)
                .unwrap()
                .outcome,
            EvaluationOutcome::Passed
        );
        assert!(REPORT.assess(&red, &result).is_err());
        assert_eq!(
            REPORT
                .assess_business(&business, &result, &business_plan)
                .unwrap()
                .outcome,
            EvaluationOutcome::Passed
        );
        let mut forged = result.clone();
        forged["counts"]["passed"] = json!(2);
        assert!(
            REPORT
                .assess_business(&business, &forged, &business_plan)
                .is_err()
        );
        result["exit_code"] = json!(0);
        assert_ne!(
            REPORT
                .assess_planned(&red, &result, &red_plan)
                .unwrap()
                .outcome,
            EvaluationOutcome::Passed
        );
        red_plan["Test"]["expect_assertion_failure"] = json!(false);
        assert!(REPORT.assess_planned(&red, &result, &red_plan).is_err());
        let (a, r, plan) = sample('b');
        let (other, s, other_plan) = sample('f');
        let replay = crate::platform_plan::EngineeringPlatformAction::from_value(&plan).unwrap();
        let first = REPORT.assess_planned(&a, &r, &json!(replay)).unwrap();
        let next = REPORT.assess_planned(&other, &s, &other_plan).unwrap();
        assert_ne!(
            first.observation["candidate"],
            next.observation["candidate"]
        );
        assert_eq!(first.environment, next.environment);
        assert_eq!(first.observation["test_base"], base);
        // A caller-supplied base without an independently verified action is not evidence.
        assert_ne!(
            REPORT.assess(&a, &r).unwrap().environment,
            REPORT.assess(&other, &s).unwrap().environment
        );
        assert!(REPORT.assess_planned(&a, &r, &other_plan).is_err());
        let mut changed = plan.clone();
        changed["Test"]["test_base"] = json!("d".repeat(40));
        assert!(REPORT.assess_planned(&a, &r, &changed).is_err());
        for key in [
            "recipe",
            "image_digest",
            "permissions",
            "operation_id",
            "environment",
        ] {
            let mut invalid = r.clone();
            invalid[key] = Value::Null;
            assert!(
                REPORT.assess_planned(&a, &invalid, &plan).is_err(),
                "missing {key}"
            );
        }
        let mut wrong_runner = r.clone();
        wrong_runner["recipe"]["runner"] = json!("command");
        assert!(REPORT.assess_planned(&a, &wrong_runner, &plan).is_err());
        let mut slower = r.clone();
        slower["recipe"]["timeout_seconds"] = json!(120);
        let mut slow_plan = plan.clone();
        slow_plan["Test"]["recipe"] = slower["recipe"].clone();
        assert_ne!(
            first.environment,
            REPORT
                .assess_planned(&a, &slower, &slow_plan)
                .unwrap()
                .environment
        );
    }

    #[test]
    fn passing_red_candidate_needs_coverage_audit() {
        let arguments = json!({"expect_assertion_failure":true});
        let receipt = json!({"status":"succeeded","exit_code":0,"assertion_failed":false,
            "expected_failure":false,"counts":{"tests":4,"passed":4,"failed":0}});
        assert!(red_without_assertion(&arguments, &receipt));
        assert!(!red_without_assertion(&json!({}), &receipt));
        let mut unexpected = receipt.clone();
        unexpected["status"] = json!("failed");
        unexpected["failure_type"] = json!("unexpected_pass");
        assert_eq!(
            REPORT.recovery(&arguments, &unexpected),
            Some(RecoveryAdvice::MissingCoverage)
        );
        assert_eq!(REPORT.recovery(&json!({}), &unexpected), None);
        unexpected["status"] = json!("succeeded");
        assert_eq!(REPORT.recovery(&arguments, &unexpected), None);
        for (key, value) in [
            ("expected_failure", json!(true)),
            ("failure_type", json!("environment")),
            (
                "counts",
                json!({"tests":4,"passed":4,"failed":0,"skipped":1}),
            ),
            ("counts", json!({"tests":0,"passed":0,"failed":0})),
            (
                "counts",
                json!({"tests":4,"passed":3,"failed":0,"skipped":1}),
            ),
        ] {
            let mut invalid = receipt.clone();
            invalid[key] = value;
            assert!(!red_without_assertion(&arguments, &invalid));
        }
    }
}
