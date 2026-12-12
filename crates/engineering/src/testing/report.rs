//! Trusted interpretation of the engineering.tests/1 receipt.
use devdesk_core::handler_registry::{
    EvaluationOutcome, ReceiptAssessment, ReceiptVerifier, RecoveryAdvice,
};
use devdesk_domain::{
    ExecutionFailureEffect, ExecutionFailureKind, Result, WorkflowFailure, require,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Debug)]
pub(crate) struct Report;
pub(crate) static REPORT: Report = Report;

fn red_without_assertion(arguments: &Value, receipt: &Value) -> bool {
    let counts = &receipt["counts"];
    arguments["expect_assertion_failure"] == true
        && receipt["status"] == "succeeded"
        && receipt["exit_code"] == 0
        && receipt["assertion_failed"] == false
        && receipt["expected_failure"] == false
        && receipt["failure_type"].is_null()
        && counts["passed"].as_u64().is_some_and(|passed| {
            passed > 0 && counts["tests"].as_u64() == Some(passed) && counts["failed"] == 0
        })
}

impl ReceiptVerifier for Report {
    fn contract(&self) -> &'static str {
        crate::ENGINEERING_TESTS
    }

    fn assess(&self, arguments: &Value, r: &Value) -> Result<ReceiptAssessment> {
        let candidate = r["candidate"].as_str().unwrap_or_default();
        let log = r["report"].as_str().unwrap_or_default();
        let runner = &r["recipe"]["runner"];
        require(
            r["origin"] == "external"
                && r["writer_revoked"] == true
                && r["expected_failure"] == false
                && !log.is_empty()
                && matches!(candidate.len(), 40 | 64)
                && candidate.bytes().all(|b| b.is_ascii_hexdigit())
                && arguments["workspace"]["revision"] == candidate
                && r["report_sha256"] == format!("{:x}", Sha256::digest(log.as_bytes()))
                && r["container_id"].as_str().is_some_and(|id| !id.is_empty())
                && r["image_digest"].as_str().is_some_and(|id| !id.is_empty())
                && runner.is_string()
                && r["permissions"].is_object(),
            "独立验证缺少原工作版本、真实容器、权限或报告摘要",
        )?;
        let counts = &r["counts"];
        let total = counts["tests"].as_u64().unwrap_or(0);
        let failed = counts["failed"].as_u64();
        let complete = total > 0
            && counts["passed"]
                .as_u64()
                .zip(failed)
                .is_some_and(|(p, f)| p.checked_add(f) == Some(total));
        let (outcome, reason) = match self.recovery(arguments, r) {
            Some(RecoveryAdvice::Environment) => (EvaluationOutcome::Environment, "environment"),
            Some(RecoveryAdvice::Assertion)
                if complete
                    && failed > Some(0)
                    && r["exit_code"].as_i64().is_some_and(|code| code != 0) =>
            {
                (EvaluationOutcome::Failed, "assertion")
            }
            None if complete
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
                "status":r["status"],"counts":counts,"recipe":r["recipe"],"assertion_failed":r["assertion_failed"],
                "report_sha256":r["report_sha256"],"report_excerpt":log.chars().take(4096).collect::<String>()}),
        })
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
                "项目回归测试环境失败，原报告已保留。修复运行环境后可按原额度重试。",
                ExecutionFailureKind::Technical,
            ),
            RecoveryAdvice::Assertion => (
                "project_regression_assertion",
                "项目回归测试断言失败，原报告已保留。核对原因后可按原额度复测同一候选。",
                ExecutionFailureKind::Business,
            ),
            _ => return None,
        };
        Some(WorkflowFailure {
            code: code.into(),
            message: message.into(),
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
            _ if red_without_assertion(args, receipt) => Some(RecoveryAdvice::MissingCoverage),
            _ => None,
        }
    }
    fn diagnostics(&self, value: &Value) -> Value {
        let mut details = Vec::new();
        for line in value["report"].as_str().unwrap_or("").lines() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_context_and_native_report_are_required_for_an_attributable_outcome() {
        let candidate = "a".repeat(40);
        let args = json!({"workspace":{"revision":candidate}});
        let mut r = json!({"candidate":candidate,"image_digest":"sha256:abc","container_id":"runner1",
            "permissions":{"network":false},"recipe":{"runner":"node_test"},"report":"sample",
            "report_sha256":format!("{:x}",Sha256::digest(b"sample")),
            "origin":"external","writer_revoked":true,"exit_code":0,"status":"succeeded",
            "assertion_failed":false,"expected_failure":false,"counts":{"tests":1,"passed":1,"failed":0}});
        assert_eq!(
            REPORT.assess(&args, &r).unwrap().outcome,
            EvaluationOutcome::Passed
        );
        for key in [
            "candidate",
            "report",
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
        assert_eq!(
            REPORT.assess(&args, &r).unwrap().outcome,
            EvaluationOutcome::Failed
        );
        r["failure_type"] = json!("environment");
        r["assertion_failed"] = json!(false);
        assert_eq!(
            REPORT.assess(&args, &r).unwrap().outcome,
            EvaluationOutcome::Environment
        );
    }
    #[test]
    fn passing_red_candidate_needs_coverage_audit() {
        let arguments = json!({"expect_assertion_failure":true});
        let receipt = json!({"status":"succeeded","exit_code":0,"assertion_failed":false,
            "expected_failure":false,"counts":{"tests":4,"passed":4,"failed":0}});
        assert!(red_without_assertion(&arguments, &receipt));
        assert!(!red_without_assertion(&json!({}), &receipt));
        for (key, value) in [
            ("expected_failure", json!(true)),
            ("failure_type", json!("environment")),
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
