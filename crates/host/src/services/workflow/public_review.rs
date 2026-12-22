//! A reviewer's narrative may quote internal tools, test answers and file IDs.
//! Build the customer view from the immutable trial, never free-form checks.
use super::*;

fn digest(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn project(content: &mut Value, view: &Value, decision: &Value) {
    project_counts(content, view, decision, true);
}

pub(super) fn project_counts(
    content: &mut Value,
    view: &Value,
    decision: &Value,
    separate_cases: bool,
) {
    let data = &decision["data"];
    let mut public = json!({});
    for key in ["pilot", "definition_proof"] {
        if let Some(value) = content.get(key) {
            public[key] = value.clone();
        }
    }
    for key in ["archive_sha256", "sample_sha256", "review_digest"] {
        if let Some(v) = digest(&data[key]) {
            public[key] = json!(v);
        }
    }
    if decision["kind"] == "acceptance" {
        public["passed"] = json!(data["passed"] == true);
    }
    *content = public;
    let Some(build) = view["builds"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| &b["value"])
        .find(|b| {
            b["build_id"].is_string()
                && b["build_id"] == data["build_id"]
                && digest(&b["archive"]["sha256"]).is_some()
                && b["archive"]["sha256"] == data["archive_sha256"]
                && (decision["kind"] != "acceptance"
                    || (b["sample"]["sha256"].is_string()
                        && b["sample"]["sha256"] == data["sample_sha256"]))
        })
    else {
        return;
    };
    let plan = &build["plan"];
    if plan["kind"] != "service" {
        return;
    }
    for key in ["business_id", "service", "version"] {
        content[key] = plan[key].clone();
    }
    let baseline = &build["baseline"];
    content["impact"] = json!({
        "existing_projects":baseline["projects"].as_array().map(Vec::len),
        "update":baseline["active"].is_object(),
        "rollback_on_failure": plan["rollback_on_failure"]==true
    });
    let trial = &build["trial"];
    if trial["archive_sha256"] != data["archive_sha256"] {
        return;
    }
    let Some(cases) = trial["cases"].as_array() else {
        return;
    };
    let mut counts = json!({});
    for kind in ["positive", "negative", "holdout", "regression"] {
        let group = cases.iter().filter(|c| c["kind"] == kind);
        counts[kind] = json!({"total": group.clone().count(),"passed": group.filter(|c|c["passed"]==true).count()});
    }
    // A delegated trial omits holdouts. Their independent run is bound to
    // this same build and only reports the outcome of the whole group.
    let separate = &build["holdout_cases"];
    if separate_cases
        && counts["holdout"]["total"] == 0
        && separate["cases"] != 0
        && let Some(ok) = separate["passed"].as_bool()
    {
        let n = plan["cases"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|case| case["kind"] == "holdout")
            .count();
        if n > 0 {
            let passed = if ok { Some(n) } else { (n == 1).then_some(0) };
            counts["holdout"] = json!({"total":n,"passed":passed,"group_passed":ok});
        }
    }
    content["trial"] = json!({"passed":trial["passed"]==true,"cases":counts});
    if let Some(refs) = trial["retests"].as_array() {
        content["trial"]["retested"] = json!(refs.len());
    }
    if let Some(files) = trial["first_files"].as_object() {
        for (field, hash) in files {
            if let Some(sha) = digest(hash) {
                content["first_files"][field] = json!({"sha256":sha});
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delegated_holdouts_use_bound_group_results_without_disclosing_inputs() {
        let sha = "a".repeat(64);
        let mut view = json!({"builds":[{"value":{"build_id":"b","archive":{"sha256":sha},
            "plan":{"kind":"service","cases":[{"kind":"holdout","files":["private"]}]},
            "holdout_cases":{"passed":true},"trial":{"archive_sha256":sha,"cases":[]}}}]});
        let decision = json!({"kind":"release","data":{"build_id":"b","archive_sha256":sha}});
        let mut content = json!({});
        project(&mut content, &view, &decision);
        assert_eq!(content["trial"]["cases"]["holdout"]["passed"], 1);
        assert!(!content.to_string().contains("private"));
        view["builds"][0]["value"]["holdout_cases"] = json!({"passed":false,"reason":"private"});
        project(&mut content, &view, &decision);
        assert_eq!(content["trial"]["cases"]["holdout"]["passed"], 0);
        assert!(!content.to_string().contains("private"));
        view["builds"][0]["value"]["plan"]["cases"] =
            json!([{"kind":"holdout"},{"kind":"holdout"}]);
        project(&mut content, &view, &decision);
        assert_eq!(content["trial"]["cases"]["holdout"]["total"], 2);
        assert!(content["trial"]["cases"]["holdout"]["passed"].is_null());
    }
    #[test]
    fn only_publish_bound_trial_counts_and_release_scope() {
        let sha = "a".repeat(64);
        let private = "internal-file-uuid";
        let build = json!({"build_id":"b","archive":{"sha256":sha},"sample":{"sha256":sha},
            "plan":{"kind":"service","service":"sample.run","version":1,"business_id":"run","rollback_on_failure":true},
            "baseline":{"projects":[private],"active":{"path":private}},
            "trial":{"archive_sha256":sha,"passed":true,"first_files":{"detail":sha},
            "cases":[{"kind":"holdout","passed":true,"actual":private,"expected":private,"request_id":private},
            {"kind":"positive","passed":true,"actual":{"detail":private}}]}});
        let view = json!({"builds":[{"value":build}]});
        for kind in ["acceptance", "release"] {
            let mut d = json!({"kind":kind,"data":{"build_id":"b","passed":true,"archive_sha256":sha,"sample_sha256":sha,"summary":private,"checks":[private]}});
            let mut content =
                json!({"summary":private,"checks":[private],"pilot":{"source":"site"}});
            project(&mut content, &view, &d);
            assert!(!content.to_string().contains(private));
            assert_eq!(
                content["trial"]["cases"]["holdout"],
                json!({"passed":1,"total":1})
            );
            assert_eq!(content["pilot"]["source"], "site");
            assert_eq!(content["first_files"]["detail"]["sha256"], sha);
            assert_eq!(content["impact"]["existing_projects"], 1);
            assert_eq!(content["service"], "sample.run");
            d["data"]["archive_sha256"] = json!("b".repeat(64));
            project(&mut content, &view, &d);
            assert!(content.get("trial").is_none());
        }
    }
}
