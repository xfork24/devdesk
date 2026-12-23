//! The hold-out run and the quality policy it is judged by. The policy is the
//! business's own (H1 `verification.quality_policy`); nothing here has a
//! default. A miss blocks going live and never the delivery: it becomes a
//! scenario without private values that the next repair delegation carries.
use super::rules::{Rule, returns_uncertain_values};
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const FIELDS: [&str; 3] = ["min_samples", "min_field_accuracy", "max_unflagged_errors"];

fn holdouts(plan: &Value) -> usize {
    plan["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["kind"] == "holdout")
        .count()
}

/// S18. `required` is false for a frozen plan whose design type cannot state a
/// policy; a stated policy is always checked.
pub(super) fn policy_issues(definition: &Value, required: bool) -> Vec<String> {
    let plan = &definition["verification"];
    let Some(policy) = plan.get("quality_policy") else {
        let uncertain = returns_uncertain_values(&definition["contract"]["service_schema"]);
        return (required && uncertain)
            .then(|| Rule::S18.issue(
                "服务获准使用结果不确定的平台操作，verification 却没有 quality_policy。平台不提供默认值，请向业务方问清三项取值并写入：min_samples（至少核对几条留验）、min_field_accuracy（字段准确率下限，0 到 1）、max_unflagged_errors（允许几处没有提示人核对的错误）",
            ))
            .into_iter()
            .collect();
    };
    let mut found = Vec::new();
    let mut need = |holds: bool, message: String| {
        if !holds {
            found.push(Rule::S18.issue(message));
        }
    };
    need(
        policy
            .as_object()
            .is_some_and(|o| o.len() == FIELDS.len() && FIELDS.iter().all(|k| o.contains_key(*k))),
        format!("quality_policy 须恰好写 {} 三项", FIELDS.join("、")),
    );
    need(
        policy["min_samples"].as_u64().is_some_and(|n| n >= 1),
        "quality_policy.min_samples 须为不小于 1 的整数".into(),
    );
    need(
        policy["min_field_accuracy"]
            .as_f64()
            .is_some_and(|n| (0.0..=1.0).contains(&n)),
        "quality_policy.min_field_accuracy 须为 0 到 1 的数".into(),
    );
    need(
        policy["max_unflagged_errors"].as_u64().is_some(),
        "quality_policy.max_unflagged_errors 须为不小于 0 的整数".into(),
    );
    let sealed = holdouts(plan) as u64;
    need(
        policy["min_samples"].as_u64().is_none_or(|n| n <= sealed),
        format!(
            "quality_policy.min_samples 为 {}，留验用例只有 {sealed} 条，永远达不到。请向申请人补齐独立材料，或与业务方重新确认",
            policy["min_samples"]
        ),
    );
    found
}

/// Whether the signed policy, not a field-by-field comparison, judges a case.
pub(super) fn judged_by_policy(plan: &Value, case: &Value) -> bool {
    case["kind"] == "holdout" && plan["quality_policy"].is_object()
}

/// E3 for a trial that ran the hold-out cases itself (nothing was delegated).
pub(super) fn require_met(plan: &Value, trial: &Value) -> Result<()> {
    let judged = plan["quality_policy"].is_object() && holdouts(plan) > 0;
    Rule::E3.require(
        !judged || trial["quality"]["passed"] == true,
        "留验未达到已签质量政策，候选不能上线",
    )
}

/// Whether the hold-out met what was signed, wherever it ran.
pub(super) fn met(candidate: &Value) -> bool {
    if candidate["acceptance_criteria"].is_object() {
        passed(candidate)
    } else {
        require_met(&candidate["plan"], &candidate["trial"]).is_ok()
    }
}

/// Whether a candidate may go live as far as its hold-out run decides.
pub(super) fn passed(candidate: &Value) -> bool {
    let expected = holdouts(&candidate["plan"]) as u64;
    if expected == 0 || candidate.get("acceptance_criteria").is_none() {
        return true;
    }
    let run = &candidate["holdout_cases"];
    run["passed"] == true
        && run
            .get("cases")
            .is_none_or(|n| n.as_u64() == Some(expected))
}

/// Why the candidate cannot go live and who fixes it how.
pub(super) fn refusal(candidate: &Value) -> String {
    let run = &candidate["holdout_cases"];
    let measured = &run["quality"];
    let result = if measured.is_object() {
        format!(
            "核对 {} 条、{} 个字段，准确率 {}，未提示的错误 {} 处，政策要求 {}",
            measured["samples"],
            measured["fields"],
            measured["accuracy"],
            measured["unflagged_errors"],
            measured["policy"]
        )
    } else {
        let finding = run["finding"].as_str().map(|text| format!("：{text}"));
        format!("留验结果与独立预期不一致{}", finding.unwrap_or_default())
    };
    let scenario = run["addendum"]
        .as_u64()
        .map(|n| format!("脱敏场景已写入判据附录第 {n} 条。"))
        .unwrap_or_default();
    Rule::E3.issue(format!(
        "留验未达到上线条件（{result}）。这是上游交付的缺陷：已签收的交付和 H1 保持不变，由主管退回实现步骤，工程岗用修复委托（data.defect 写明缺陷和复测要求）交回研发修复。{scenario}不要重做原试装，不要签署旧结果。"
    ))
}

/// Runs only the hold-out cases. Returns what the candidate records and, on a
/// miss, the scenario the developer may see. A run that could not judge
/// anything (an engine that does not answer, a sandbox failure) is an error to
/// recover and retry, never a finding about the delivery.
pub(super) fn holdout_run(
    signed: &Value,
    run: impl FnOnce(&Value) -> Result<Value>,
) -> Result<(Value, Option<Value>)> {
    let mut only = signed.clone();
    if let Some(cases) = only["verification"]["cases"].as_array_mut() {
        cases.retain(|case| case["kind"] == "holdout");
    }
    let count = holdouts(&only["verification"]);
    if count == 0 {
        return Ok((json!({"passed": true, "cases": 0}), None));
    }
    if let Some(object) = only["verification"].as_object_mut() {
        object.remove("first");
    }
    let policy = &only["verification"]["quality_policy"];
    match run(&only) {
        Ok(result) => {
            let trial = &result["trial"];
            let rows = trial["cases"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let quality = &trial["quality"];
            let passed = rows.len() == count
                && if policy.is_object() {
                    quality["passed"] == true
                } else {
                    trial["passed"] == true
                };
            // Never send private inputs or expected values to the developer.
            let mut proof = json!({"passed":passed,"cases":rows.len(),"project":trial["project"]});
            proof["receipts"] = rows
                .iter()
                .map(|case| {
                    let mut row = json!({"request_id":case["request_id"],"input_sha256":case["input_sha256"],
                        "recognition":case["recognition"],"passed":case["passed"]});
                    // Names only: which signed fields the run compared exactly.
                    if case["exact_fields"].is_array() {
                        row["exact_fields"] = case["exact_fields"].clone();
                    }
                    row
                })
                .collect();
            if quality.is_object() {
                proof["quality"] = quality.clone();
            }
            let scenario = (!passed).then(|| scenario(signed, &only, rows, quality));
            Ok((proof, scenario))
        }
        Err(error) => {
            if !lifecycle::judged(&error) {
                return Err(error);
            }
            // The runner words a hold-out finding without its values, so the
            // manager and the developer both read why the run stopped there.
            let mut proof = json!({"passed": false, "cases": count, "reason": error.message});
            let mut scenario = scenario(signed, &only, &[], &Value::Null);
            if let Some(finding) = error
                .context
                .iter()
                .find(|c| c.operation == "trial")
                .and_then(|c| c.details["message"].as_str())
            {
                proof["finding"] = json!(finding);
                scenario["finding"] = json!(finding);
            }
            Ok((proof, Some(scenario)))
        }
    }
}

fn collect_keys(value: &Value, keys: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                keys.insert(key.clone());
                collect_keys(item, keys);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| collect_keys(item, keys)),
        _ => {}
    }
}

/// Field names the developer already has: the signed schemas and public cases.
fn public_names(signed: &Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let schema = &signed["contract"]["service_schema"];
    collect_keys(&schema["input_schema"], &mut names);
    collect_keys(&schema["output_schema"], &mut names);
    let plan = &signed["verification"];
    for case in plan["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["kind"] != "holdout")
        .chain(plan.get("first"))
    {
        collect_keys(&case["input"], &mut names);
        collect_keys(&case["expected"], &mut names);
    }
    names
}

struct Differences<'a> {
    names: &'a BTreeSet<String>,
    found: BTreeMap<(String, &'static str), u64>,
}

impl Differences<'_> {
    fn name<'n>(&self, key: &'n str) -> &'n str {
        if self.names.contains(key) { key } else { "*" }
    }

    fn add(&mut self, path: &str, kind: &'static str, count: usize) {
        if count > 0 {
            *self.found.entry((path.to_owned(), kind)).or_default() += count as u64;
        }
    }

    fn compare(&mut self, path: &str, expected: &Value, actual: &Value) {
        if expected == actual {
            return;
        }
        match (expected, actual) {
            (Value::Object(want), Value::Object(have)) => {
                for (key, value) in want {
                    let child = format!("{path}.{}", self.name(key));
                    match have.get(key) {
                        Some(found) => self.compare(&child, value, found),
                        None => self.add(&child, "missing", 1),
                    }
                }
                for key in have.keys().filter(|key| !want.contains_key(*key)) {
                    let child = format!("{path}.{}", self.name(key));
                    self.add(&child, "unexpected", 1);
                }
            }
            (Value::Array(want), Value::Array(have)) => {
                for (left, right) in want.iter().zip(have) {
                    self.compare(&format!("{path}[]"), left, right);
                }
                self.add(
                    &format!("{path}[]"),
                    "missing",
                    want.len().saturating_sub(have.len()),
                );
                self.add(
                    &format!("{path}[]"),
                    "unexpected",
                    have.len().saturating_sub(want.len()),
                );
            }
            (_, Value::Null) => self.add(path, "empty", 1),
            (_, Value::String(text)) if text.is_empty() => self.add(path, "empty", 1),
            _ => self.add(path, "different", 1),
        }
    }
}

/// How a hold-out was submitted, without any of its values or file names.
fn submission(case: &Value, names: &BTreeSet<String>) -> Value {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let fields: BTreeSet<&str> = case["input"]
        .as_object()
        .into_iter()
        .flat_map(|o| o.keys())
        .map(|key| {
            if names.contains(key) {
                key.as_str()
            } else {
                "*"
            }
        })
        .collect();
    let types: BTreeSet<String> = list(&case["files"])
        .iter()
        .filter_map(|f| {
            let (_, extension) = f["name"].as_str()?.rsplit_once('.')?;
            extension
                .bytes()
                .all(|b| b.is_ascii_alphanumeric())
                .then(|| extension.to_ascii_lowercase())
        })
        .collect();
    let answers: Vec<String> = list(&case["responses"])
        .iter()
        .filter_map(|r| Some(format!("{}:{}", r["role"].as_str()?, r["action"].as_str()?)))
        .collect();
    json!({"input_fields":fields,"files":list(&case["files"]).len(),"file_types":types,
        "interaction_mode":case["interaction_mode"],"answers":answers})
}

/// What the next delegation tells the developer: how the failing submissions
/// looked, which fields differed and in what way, and the measured quality.
fn scenario(signed: &Value, only: &Value, rows: &[Value], quality: &Value) -> Value {
    let names = public_names(signed);
    let cases: Vec<Value> = only["verification"]["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, case)| {
            let mut found = Differences {
                names: &names,
                found: BTreeMap::new(),
            };
            if let Some(row) = rows.get(i) {
                for (key, value) in case["expected"].as_object().into_iter().flatten() {
                    if value.get("$sha256").is_none() {
                        let name = found.name(key).to_owned();
                        found.compare(&name, value, &row["actual"][key]);
                    }
                }
                if found.found.is_empty() {
                    return None;
                }
            }
            let differences: Vec<Value> = found
                .found
                .iter()
                .map(
                    |((field, kind), count)| json!({"field":field,"difference":kind,"count":count}),
                )
                .collect();
            Some(json!({"submission":submission(case, &names),"differences":differences}))
        })
        .collect();
    let mut out = json!({"kind":"holdout_scenario","clause":"outputs","cases":cases});
    let policy = &only["verification"]["quality_policy"];
    if policy.is_object() {
        out["policy"] = policy.clone();
    }
    if let Some(measured) = quality.as_object() {
        out["measured"] = measured
            .iter()
            .filter(|(key, value)| {
                matches!(
                    key.as_str(),
                    "samples" | "fields" | "matched" | "accuracy" | "unflagged_errors"
                ) && value.is_number()
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<serde_json::Map<_, _>>()
            .into();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> Value {
        json!({"min_samples":1,"min_field_accuracy":0.8,"max_unflagged_errors":0})
    }

    fn signed(policy: Option<Value>) -> Value {
        let mut d = json!({"contract":{"service_schema":{"materials":["recognize"],
                "input_schema":{"properties":{"site":{"type":"string"}}},
                "output_schema":{"properties":{"entries":{"type":"array","items":{"properties":{
                    "weight":{"type":"string"},"cells":{"type":"object","additionalProperties":{"type":"string"}}}}}}}}},
            "verification":{"kind":"service","first":{"input":{}},"cases":[
                {"kind":"positive","input":{"site":"a"},"expected":{"entries":[{"weight":"1","cells":{"colour":"red"}}]}},
                {"kind":"holdout","input":{"site":"SECRET-SITE","token-77":"x"},
                    "files":[{"name":"SECRET-NAME.JPG","sha256":"h"}],
                    "responses":[{"role":"requester","action":"confirm","answer":{"note":"SECRET"}}],
                    "expected":{"entries":[{"weight":"SECRET-1","cells":{"colour":"SECRET-2","SECRET-KEY":"z"}},{"weight":"SECRET-3"}]}}]}});
        if let Some(policy) = policy {
            d["verification"]["quality_policy"] = policy;
        }
        d
    }

    #[test]
    fn a_service_with_uncertain_results_must_sign_a_policy_the_business_gave() {
        let without = signed(None);
        let found = policy_issues(&without, true);
        assert!(
            found.len() == 1 && found[0].starts_with("[S18]") && found[0].contains("业务方"),
            "{found:?}"
        );
        // A frozen plan that cannot state one is not asked for it.
        assert!(policy_issues(&without, false).is_empty());
        let mut exact = without.clone();
        exact["contract"]["service_schema"]["materials"] = json!(["sheet_write"]);
        assert!(policy_issues(&exact, true).is_empty());
        assert!(policy_issues(&signed(Some(policy())), true).is_empty());
    }

    #[test]
    fn a_policy_is_complete_in_range_and_reachable() {
        for (key, bad) in [
            ("min_samples", json!(0)),
            ("min_samples", json!(2)),
            ("min_samples", json!(1.5)),
            ("min_field_accuracy", json!(1.2)),
            ("max_unflagged_errors", json!(-1)),
            ("extra", json!(1)),
        ] {
            let mut wrong = policy();
            wrong[key] = bad.clone();
            assert!(
                !policy_issues(&signed(Some(wrong)), false).is_empty(),
                "{key} {bad}"
            );
        }
        let mut partial = policy();
        partial.as_object_mut().unwrap().remove("min_samples");
        assert!(!policy_issues(&signed(Some(partial)), true).is_empty());
    }

    #[test]
    fn the_signed_policy_decides_the_hold_out_run_and_is_recorded() {
        let quality = |passed: bool| {
            json!({"policy":policy(),"samples":1,"fields":10,"matched":9,
            "accuracy":0.9,"unflagged_errors":0,"passed":passed})
        };
        let run = |quality: Value, passed: bool| {
            holdout_run(&signed(Some(policy())), |only| {
                assert_eq!(only["verification"]["cases"].as_array().unwrap().len(), 1);
                assert_eq!(only["verification"]["quality_policy"], policy());
                assert!(only["verification"].get("first").is_none());
                Ok(
                    json!({"trial":{"project":"p","passed":passed,"quality":quality,
                    "cases":[{"request_id":"r","passed":passed,"actual":{"entries":[]}}]}}),
                )
            })
            .unwrap()
        };
        // One digit off is within the policy: exact equality no longer decides.
        let (proof, scenario) = run(quality(true), false);
        assert_eq!(
            (&proof["passed"], &proof["quality"]["accuracy"]),
            (&json!(true), &json!(0.9))
        );
        assert!(scenario.is_none());
        let (proof, scenario) = run(quality(false), true);
        assert_eq!(proof["passed"], false);
        assert_eq!(scenario.unwrap()["measured"]["fields"], 10);
        // A runner that evaluated no policy has not judged the hold-out.
        assert_eq!(run(Value::Null, true).0["passed"], false);
    }

    #[test]
    fn a_missed_hold_out_becomes_a_scenario_without_private_values() {
        let (proof, scenario) = holdout_run(&signed(None), |_| {
            Ok(
                json!({"trial":{"passed":false,"cases":[{"passed":false,"actual":{"entries":[
                {"weight":"","cells":{"colour":"SECRET-9","SECRET-KEY":"q"}}]}}]}}),
            )
        })
        .unwrap();
        assert_eq!(proof["passed"], false);
        let scenario = scenario.unwrap();
        let case = &scenario["cases"][0];
        assert_eq!(case["submission"]["input_fields"], json!(["*", "site"]));
        assert_eq!(case["submission"]["file_types"], json!(["jpg"]));
        assert_eq!(case["submission"]["answers"], json!(["requester:confirm"]));
        let differences = case["differences"].to_string();
        for want in [
            r#"{"count":1,"difference":"empty","field":"entries[].weight"}"#,
            r#"{"count":1,"difference":"different","field":"entries[].cells.colour"}"#,
            r#"{"count":1,"difference":"different","field":"entries[].cells.*"}"#,
            r#"{"count":1,"difference":"missing","field":"entries[]"}"#,
        ] {
            let want: Value = serde_json::from_str(want).unwrap();
            assert!(
                case["differences"].as_array().unwrap().contains(&want),
                "{want} in {differences}"
            );
        }
        for text in [scenario.to_string(), proof.to_string()] {
            assert!(
                !text.contains("SECRET") && !text.contains("token-77"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_run_that_judged_nothing_is_an_error_not_a_finding() {
        let failing = |context: Option<Value>| {
            holdout_run(&signed(None), |_| {
                let error = err("invalid_params", "隔离试装未通过");
                Err(match context {
                    Some(details) => error.with_context("trial", details),
                    None => error,
                })
            })
        };
        let judged = failing(Some(json!({"message":"不一致","code":"invalid_material"}))).unwrap();
        assert_eq!(judged.0["passed"], false);
        let candidate = json!({"holdout_cases":judged.0});
        assert!(refusal(&candidate).contains("不一致：不一致"));
        let scenario = judged.1.unwrap();
        assert_eq!(scenario["cases"].as_array().unwrap().len(), 1);
        assert_eq!(scenario["finding"], "不一致");
        assert!(failing(None).is_err());
    }

    #[test]
    fn a_contract_without_hold_out_cases_reports_nothing_to_hold_out() {
        let plain = json!({"verification":{"kind":"service","cases":[{"kind":"positive"}]}});
        let (proof, scenario) = holdout_run(&plain, |_| unreachable!()).unwrap();
        assert_eq!(proof["passed"], true);
        assert!(scenario.is_none());
    }

    #[test]
    fn going_live_waits_for_the_hold_out_run_and_names_the_repair() {
        let mut candidate = json!({"plan":{"cases":[{"kind":"holdout"}]},"acceptance_criteria":{},"trial":{"passed":true}});
        assert!(!passed(&candidate));
        for proof in [json!({"passed":false}), json!({"passed":true,"cases":0})] {
            candidate["holdout_cases"] = proof;
            assert!(!passed(&candidate));
        }
        candidate["holdout_cases"]["addendum"] = json!(3);
        let text = refusal(&candidate);
        assert!(
            text.starts_with("[E3]") && text.contains("修复委托") && text.contains("附录第 3 条")
        );
        candidate["holdout_cases"] = json!({"passed":true});
        assert!(passed(&candidate));
        candidate["plan"]["cases"] = json!([{"kind":"positive"}]);
        candidate["holdout_cases"] = Value::Null;
        assert!(passed(&candidate));
    }
}
