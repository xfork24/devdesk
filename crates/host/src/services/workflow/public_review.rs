//! A reviewer's narrative may quote internal tools, test answers and file IDs.
//! Build the customer view from the immutable trial, never free-form checks.
use super::*;

fn digest(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn project(content: &mut Value, view: &Value, decision: &Value) {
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
