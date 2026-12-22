//! How the design calls platform operations, against what the platform accepts
//! in one call. Only a stated call is judged: a contract that merely allows
//! more files than one call takes can still be met in several calls.
use super::*;
use crate::domains::release::rules::{Rule, platform_operation};

pub(super) fn issues(d: &Value) -> Vec<String> {
    let granted = d["contract"]["service_schema"]["materials"].as_array();
    let mut found = Vec::new();
    for item in d["blueprint"]["items"].as_array().into_iter().flatten() {
        let id = item["id"].as_str().unwrap_or("?");
        for call in item["calls"].as_array().into_iter().flatten() {
            let name = call["operation"].as_str().unwrap_or_default();
            if !granted.is_some_and(|list| list.iter().any(|op| op == name)) {
                found.push(Rule::P2.issue(format!(
                    "{id} 写明调用 {name}，service_schema.materials 却没有授权该操作。补上授权，或删除这项调用"
                )));
                continue;
            }
            let range = &platform_operation(name)["files_per_call"];
            let Some(files) = call["files_per_call"].as_u64() else {
                continue;
            };
            let (min, max) = (range["min"].as_u64().unwrap_or(0), range["max"].as_u64());
            if range.is_object() && (files < min || max.is_some_and(|max| files > max)) {
                let allowed = max.map_or(format!("不少于 {min}"), |max| {
                    if min == max {
                        min.to_string()
                    } else {
                        format!("{min} 到 {max}")
                    }
                });
                found.push(Rule::P2.issue(format!(
                    "{id} 写明 {name} 单次传 {files} 个文件，平台单次只接受 {allowed} 个。改成范围内的数量，并写明分几次调用"
                )));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn design(call: Value) -> Value {
        json!({"blueprint":{"items":[{"id":"D06.tools","calls":[call]}]},
            "contract":{"service_schema":{"materials":["pdf_merge","recognize"]}}})
    }

    #[test]
    fn a_stated_call_outside_the_platform_range_is_refused_with_the_range() {
        let issues = issues(&design(
            json!({"operation":"pdf_merge","files_per_call":32}),
        ));
        assert_eq!(issues.len(), 1);
        assert!(
            issues[0].contains("[P2]")
                && issues[0].contains("D06.tools")
                && issues[0].contains("2 到 8"),
            "{issues:?}"
        );
        assert_eq!(
            super::issues(&design(json!({"operation":"sheet_write"}))).len(),
            1
        );
    }

    #[test]
    fn calls_in_range_and_batched_operations_pass() {
        for call in [
            json!({"operation":"pdf_merge","files_per_call":8}),
            json!({"operation":"recognize","files_per_call":200}),
            json!({"operation":"recognize"}),
        ] {
            assert!(issues(&design(call.clone())).is_empty(), "{call}");
        }
        // The contract alone does not show how the calls are made.
        assert!(
            issues(&json!({"blueprint":{"items":[{"id":"D06.tools"}]},
            "contract":{"service_schema":{"materials":["pdf_merge"],"max_files":200}}}))
            .is_empty()
        );
    }
}
