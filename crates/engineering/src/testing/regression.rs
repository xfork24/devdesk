//! What a project regression was judged on, and when one execution may answer
//! two requests.
//!
//! A receipt names the project tree, recipe, image and environment it ran on.
//! A later request in the same root that asks about exactly the same four gets
//! that receipt with a `reuse` record instead of a second run: the record names
//! the execution that ran and the two commits with their equal trees. A reused
//! receipt keeps the operation id of its own call, so it is never mistaken for
//! the run itself.
//!
//! `regression_pair_cases.json` is the shared case table: the delivery verifier a
//! package supplies implements the same pair rule and is tested against the same
//! cases.
use crate::runtime_support::*;
use std::collections::BTreeSet;

const REUSE_VERSION: u64 = 1;

/// The facts a regression receipt is bound to besides its recipe and image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RegressionBinding {
    pub tree: String,
    pub environment_digest: String,
}

impl RegressionBinding {
    /// Adds the binding to a result. Only the platform writes these fields.
    pub fn bind(binding: Option<&Self>, result: Option<Value>) -> Option<Value> {
        let (Some(binding), Some(mut receipt)) = (binding, result.clone()) else {
            return result;
        };
        receipt["tree"] = json!(binding.tree);
        receipt["environment_digest"] = json!(binding.environment_digest);
        Some(receipt)
    }
}

fn valid_tree(value: &Value) -> bool {
    value.as_str().is_some_and(|t| {
        matches!(t.len(), 40 | 64)
            && t.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// A complete, passed, external run. Failed, partial, skipped and waived
/// receipts answer nobody else's request.
fn passed(receipt: &Value) -> bool {
    let counts = &receipt["counts"];
    let none = |key: &str| counts[key].as_u64().unwrap_or(0) == 0;
    receipt["status"] == "succeeded"
        && receipt["origin"] == "external"
        && receipt["skipped"] != true
        && receipt["waived"] != true
        && receipt["expected_failure"] == false
        && receipt["assertion_failed"] == false
        && receipt["failure_type"].is_null()
        && receipt["exit_code"] == 0
        && receipt["writer_revoked"] == true
        && receipt.get("execution_file_gaps").is_none()
        && counts["tests"].as_u64().is_some_and(|n| n > 0)
        && counts["tests"] == counts["passed"]
        && ["failed", "skipped", "cancelled", "todo"]
            .into_iter()
            .all(none)
        && receipt["container_id"].is_string()
        && receipt["execution"]["recipe_digest"].is_string()
}

/// A reuse record is only valid with its proof: the execution it names and the
/// equal trees of the executed and the requested commit.
fn check_reuse(receipt: &Value) -> Result<()> {
    let Some(reuse) = receipt.get("reuse") else {
        return Ok(());
    };
    let (executed, requested) = (&reuse["executed"], &reuse["requested"]);
    require(
        reuse["version"] == REUSE_VERSION
            && reuse["operation_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty())
            && reuse["operation_id"] != receipt["operation_id"]
            && executed["revision"].is_string()
            && requested["revision"] == receipt["candidate"]
            && valid_tree(&receipt["tree"])
            && executed["tree"] == receipt["tree"]
            && requested["tree"] == receipt["tree"],
        "回归回执声明复用，但缺少原执行或源码树相等证明",
    )
}

/// The operation that physically ran the tests of this receipt.
fn executing(receipt: &Value) -> &Value {
    if receipt.get("reuse").is_some() {
        &receipt["reuse"]["operation_id"]
    } else {
        &receipt["operation_id"]
    }
}

/// Whether the source and candidate regressions of one delivery stand together.
/// Equal trees may share one execution; different trees need one each. Receipts
/// written before trees were recorded need two executions.
pub fn check_regression_pair(source: &Value, candidate: &Value) -> Result<()> {
    require(
        (source["skipped"] == true) == (candidate["skipped"] == true)
            && source["execution"]["recipe_digest"] == candidate["execution"]["recipe_digest"]
            && source["image_digest"] == candidate["image_digest"],
        "两个回归必须使用同一配方和镜像",
    )?;
    check_reuse(source)?;
    check_reuse(candidate)?;
    let separate = source["operation_id"] != candidate["operation_id"];
    if !(valid_tree(&source["tree"]) && valid_tree(&candidate["tree"])) {
        return require(
            separate && source.get("reuse").is_none() && candidate.get("reuse").is_none(),
            "回归回执没有源码树摘要时，两个版本须分别执行",
        );
    }
    require(
        source["environment_digest"] == candidate["environment_digest"],
        "两个回归必须在同一环境执行",
    )?;
    if source["tree"] != candidate["tree"] {
        return require(
            separate
                && executing(source) != executing(candidate)
                && source["container_id"] != candidate["container_id"],
            "合入候选的源码树与源版本不同，两个版本须分别执行回归",
        );
    }
    // One commit checked once serves as both. Two commits need the record that
    // says which execution covers the second.
    if source["candidate"] == candidate["candidate"] && source == candidate {
        return Ok(());
    }
    require(
        separate
            && (executing(source) != executing(candidate)
                || source.get("reuse").is_some()
                || candidate.get("reuse").is_some())
            && (source["container_id"] == candidate["container_id"])
                == (executing(source) == executing(candidate)),
        "同一次回归执行用于两个版本时，须附复用记录",
    )
}

/// The receipt for `request` taken from an earlier execution, if that execution
/// was judged on the same tree, recipe, image and environment.
fn reused(
    original: &Value,
    request: &ports::TestRequest,
    binding: &RegressionBinding,
    call: &ConfigurationRecord,
) -> Option<Value> {
    let recipe = json!(request.recipe.as_ref()?);
    let same = passed(original)
        && original.get("reuse").is_none()
        && original["recipe"] == recipe
        && original["image_digest"] == recipe["image"]
        && original["tree"] == binding.tree
        && original["environment_digest"] == binding.environment_digest;
    same.then(|| {
        let mut receipt = original.clone();
        receipt["operation_id"] = json!(request.operation_id);
        receipt["candidate"] = json!(request.candidate);
        receipt["reuse"] = json!({
            "version": REUSE_VERSION,
            "operation_id": original["operation_id"],
            "call_id": call.id,
            "execution_id": call.data["request"]["execution_id"],
            "receipt_digest": call.data["receipt_digest"],
            "executed": {"revision": original["candidate"], "tree": original["tree"]},
            "requested": {"revision": request.candidate, "tree": binding.tree},
        });
        receipt
    })
}

impl Eng<'_> {
    /// `None` when the Git adapter cannot name a tree: the receipt then carries
    /// no binding and is never reused.
    pub(crate) fn regression_binding(
        &self,
        context: &RepositoryContext,
        request: &ports::TestRequest,
    ) -> Result<Option<RegressionBinding>> {
        let tree = match self.git().commit_tree(context, &request.candidate) {
            Ok(tree) => tree,
            Err(error) if error.code == "unsupported" => return Ok(None),
            Err(error) => return Err(error),
        };
        let sandbox = request.runtime.as_ref().map(|r| &r.sandbox);
        Ok(Some(RegressionBinding {
            tree,
            environment_digest: configuration_hash(&json!({
                "executor": self.tests().identity(),
                "provider": sandbox.map(|s| &s.provider),
                "version": sandbox.map(|s| &s.version),
                "platform": sandbox.map(|s| &s.platform),
                "image": sandbox.map(|s| &s.image),
                "permission": sandbox.and_then(|s| s.permission.as_ref()).map(|p| &p.policy),
                "test_permissions": request.recipe.as_ref().map_or_else(isolated_test_permissions, VerificationRecipe::permissions),
                "reporter": request.reporter.as_ref().map(|r| &r.digest),
            })),
        }))
    }

    /// An earlier execution of this root that already answers `request`.
    pub(crate) fn reusable_regression(
        &self,
        resources: &WorkflowResources,
        context: &RepositoryContext,
        request: &ports::TestRequest,
        binding: &RegressionBinding,
    ) -> Result<Option<(Value, ResourceVersion)>> {
        let root = &resources.instance.root_instance_id;
        let mut seen = BTreeSet::from([resources.record.id.clone()]);
        let mut children = Vec::new();
        if let Some(found) = self.instance_regression(
            &resources.instance,
            root,
            context,
            request,
            binding,
            &mut children,
        )? {
            return Ok(Some(found));
        }
        children.push(root.clone());
        while let Some(id) = children.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            let facts = WorkflowHeaderFacts::read(self.0, &id)?;
            if let Some(found) = self.instance_regression(
                &facts.instance,
                root,
                context,
                request,
                binding,
                &mut children,
            )? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    fn instance_regression(
        &self,
        instance: &ConfiguredWorkflowInstance,
        root: &str,
        context: &RepositoryContext,
        request: &ports::TestRequest,
        binding: &RegressionBinding,
        children: &mut Vec<Id>,
    ) -> Result<Option<(Value, ResourceVersion)>> {
        if instance.root_instance_id != *root || instance.project_id != context.project {
            return Ok(None);
        }
        for run in instance.steps.iter().rev() {
            let Some(step) = instance
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.key == run.step)
            else {
                continue;
            };
            match &step.executor {
                StepExecutor::Workflow { .. } => {
                    let group = one(self.store.as_ref(), "workflow_children_source", &run.id)?;
                    children.extend(
                        group
                            .value
                            .iter()
                            .flat_map(|row| row["data"]["children"].as_array())
                            .flatten()
                            .filter_map(Value::as_str)
                            .map(str::to_owned),
                    );
                }
                StepExecutor::Tool { tool_ref, .. }
                    if run.status == StepExecutionStatus::Completed
                        && instance
                            .plan
                            .definitions
                            .get(tool_ref)
                            .is_some_and(|tool| tool.data["qualified_name"] == "tests.project") =>
                {
                    let Some(call) = &run.tool_call_id else {
                        continue;
                    };
                    let row = one(self.store.as_ref(), "governance", call)?;
                    let record = restored(self.0, &row)?;
                    if platform_result(&record, root, &context.project)
                        && let Some(receipt) =
                            reused(&record.data["receipt"], request, binding, &record)
                    {
                        // The recorded tree is checked against the repository,
                        // so the proof does not rest on the receipt alone.
                        let executed = text(&record.data["receipt"], "candidate")?;
                        if self.git().commit_tree(context, &executed)? == binding.tree {
                            return Ok(Some((receipt, version(&row))));
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(None)
    }
}

/// A finished `tests.project` call the platform itself recorded for this root.
fn platform_result(call: &ConfigurationRecord, root: &str, project: &str) -> bool {
    call.r#type == "platform_call"
        && call.scope.project_id() == Some(project)
        && call.data["issuer"] == "kernel_platform"
        && call.data["handler"] == "tests.project"
        && call.data["status"] == "succeeded"
        && call.data["root_instance_id"] == root
        && call.data["request"]["project_id"] == project
        && call.data["receipt_digest"] == configuration_hash(&call.data["receipt"])
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";

    fn request() -> ports::TestRequest {
        serde_json::from_value(json!({
            "operation_id":"second","candidate":"b".repeat(40),"environment":"env-2","origin":"external",
            "recipe":{"runner":"node_test","files":["tests/a.mjs"],"image":IMAGE,"timeout_seconds":60}
        }))
        .unwrap()
    }
    fn binding() -> RegressionBinding {
        RegressionBinding {
            tree: "c".repeat(40),
            environment_digest: "e".repeat(64),
        }
    }
    fn original() -> Value {
        json!({"operation_id":"first","candidate":"a".repeat(40),"environment":"env-1","origin":"external",
            "status":"succeeded","expected_failure":false,"assertion_failed":false,"failure_type":null,
            "exit_code":0,"writer_revoked":true,"counts":{"tests":3,"passed":3,"failed":0},
            "recipe":json!(request().recipe),"image_digest":IMAGE,"container_id":"box",
            "execution":{"recipe_digest":"d".repeat(64)},
            "tree":binding().tree,"environment_digest":binding().environment_digest})
    }
    fn call(receipt: &Value) -> ConfigurationRecord {
        let mut row = record(
            "platform_call",
            "call".into(),
            Scope::project("project"),
            "call".into(),
            1,
            None,
            json!({"issuer":"kernel_platform","handler":"tests.project","status":"succeeded",
                "root_instance_id":"root","request":{"project_id":"project","execution_id":"step"},
                "receipt":receipt,"receipt_digest":configuration_hash(receipt)}),
            false,
        );
        row.id = "call".into();
        row
    }

    #[test]
    fn the_shared_pair_cases_get_the_expected_verdict() {
        let table: Value =
            serde_json::from_str(include_str!("regression_pair_cases.json")).unwrap();
        for case in table["cases"].as_array().unwrap() {
            let side = |name: &str| {
                let mut receipt = table["receipt"].clone();
                for change in [&table[name], &case[name]] {
                    for (key, value) in change.as_object().into_iter().flatten() {
                        if value.is_null() {
                            receipt.as_object_mut().unwrap().remove(key);
                        } else {
                            receipt[key] = value.clone();
                        }
                    }
                }
                receipt
            };
            let verdict = check_regression_pair(&side("source"), &side("candidate"));
            assert_eq!(
                verdict.is_ok(),
                case["accept"] == true,
                "{}: {verdict:?}",
                case["name"]
            );
        }
    }

    #[test]
    fn an_equal_request_gets_the_earlier_receipt_with_its_proof() {
        let first = original();
        let row = call(&first);
        assert!(platform_result(&row, "root", "project"));
        let receipt = reused(&first, &request(), &binding(), &row).unwrap();
        assert_eq!(receipt["operation_id"], "second");
        assert_eq!(receipt["candidate"], "b".repeat(40));
        assert_eq!(receipt["container_id"], "box");
        assert_eq!(receipt["reuse"]["operation_id"], "first");
        assert_eq!(receipt["reuse"]["execution_id"], "step");
        assert_eq!(receipt["reuse"]["executed"]["revision"], "a".repeat(40));
        check_regression_pair(&first, &receipt).unwrap();
    }

    #[test]
    fn a_changed_tree_recipe_image_environment_or_result_is_run_again() {
        let row = call(&original());
        let changes: [(&str, Value); 13] = [
            ("tree", json!("f".repeat(40))),
            ("tree", Value::Null),
            ("environment_digest", json!("f".repeat(64))),
            ("image_digest", json!("sha256:other")),
            ("status", json!("failed")),
            ("skipped", json!(true)),
            ("waived", json!(true)),
            ("exit_code", json!(1)),
            ("writer_revoked", json!(false)),
            ("execution", Value::Null),
            (
                "counts",
                json!({"tests":3,"passed":2,"failed":0,"skipped":1}),
            ),
            ("execution_file_gaps", json!([{"path":"tests/a.mjs"}])),
            ("reuse", json!({"operation_id":"zero"})),
        ];
        for (key, value) in changes {
            let mut other = original();
            other[key] = value;
            assert!(
                reused(&other, &request(), &binding(), &row).is_none(),
                "{key}"
            );
        }
        for (key, value) in [
            ("timeout_seconds", json!(90)),
            ("files", json!(["tests/b.mjs"])),
            ("runner", json!("python_unittest")),
        ] {
            let mut other = original();
            other["recipe"][key] = value;
            assert!(
                reused(&other, &request(), &binding(), &row).is_none(),
                "{key}"
            );
        }
    }

    #[test]
    fn a_record_that_is_not_this_roots_own_platform_call_is_not_adopted() {
        let good = call(&original());
        for (key, value) in [
            ("issuer", json!("agent")),
            ("handler", json!("tests.run")),
            ("status", json!("failed")),
            ("root_instance_id", json!("other")),
            ("receipt_digest", json!("forged")),
        ] {
            let mut other = good.clone();
            other.data[key] = value;
            assert!(!platform_result(&other, "root", "project"), "{key}");
        }
        assert!(!platform_result(&good, "root", "another"));
    }
}
