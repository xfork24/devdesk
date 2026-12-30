//! The kinds of tests a signed contract implies, numbered `T1`, `T2`, …. The developer writes
//! them, the implementing side's reviewer states a verdict on each (E13), and the delegating
//! side cites that verdict instead of asking for the tests again. Each row names the part of the
//! contract it follows from; no business value is invented here.
use serde_json::{Value, json};

fn row(kind: &str, basis: Vec<String>) -> Option<Value> {
    (!basis.is_empty()).then(|| json!({"kind":kind,"basis":basis}))
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// Every declared field of a schema with its path, the containers included.
fn fields<'a>(schema: &'a Value, path: String, out: &mut Vec<(String, &'a Value)>) {
    if schema["items"].is_object() {
        fields(&schema["items"], format!("{path}[]"), out);
    }
    for (name, property) in schema["properties"].as_object().into_iter().flatten() {
        let child = format!("{path}.{name}");
        out.push((child.clone(), property));
        fields(property, child, out);
    }
}

fn is_type(schema: &Value, name: &str) -> bool {
    schema["type"] == name || list(&schema["type"]).any(|t| t == name)
}

pub(super) fn required(criteria: &Value) -> Vec<Value> {
    let service = &criteria["service"];
    let (mut input, mut output) = (Vec::new(), Vec::new());
    fields(&service["input_schema"], "input".into(), &mut input);
    fields(&service["output_schema"], "output".into(), &mut output);
    let files = |name: &str| service[name].as_u64().unwrap_or(0);

    let mut negative: Vec<String> = list(&criteria["verification"]["cases"])
        .filter(|c| c["kind"] == "negative")
        .filter_map(|c| {
            let exact = if c["reason_exact"] == true {
                "逐字等于"
            } else {
                ""
            };
            Some(format!("拒绝原因{exact}：{}", c["reason"].as_str()?))
        })
        .collect();
    negative.dedup();
    negative.extend(
        list(&service["input_schema"]["required"])
            .filter_map(Value::as_str)
            .map(|name| format!("缺少必填项 input.{name}")),
    );

    let mut boundary = Vec::new();
    for (path, schema) in &input {
        for keyword in [
            "minimum",
            "maximum",
            "exclusiveMinimum",
            "exclusiveMaximum",
            "minLength",
            "maxLength",
            "minItems",
            "maxItems",
            "enum",
            "pattern",
        ] {
            if let Some(limit) = schema.get(keyword) {
                boundary.push(format!("{path} 的 {keyword}={limit}"));
            }
        }
    }
    if files("max_files") > 0 {
        boundary.push(format!(
            "文件数 {} 和 {}",
            files("min_files"),
            files("max_files")
        ));
    }

    let mut state: Vec<String> = service["operations"]
        .as_object()
        .into_iter()
        .flat_map(|ops| ops.values())
        .filter(|op| op["effect"] == "state_put")
        .filter_map(|op| op["fixed"]["type_ref"].as_str())
        .map(|kind| format!("{kind}：首次写入、再次读取、版本冲突、重启后续办"))
        .collect();
    state.sort();
    state.dedup();
    for item in list(&service["interactions"]) {
        state.extend(
            list(&item["actions"])
                .filter_map(Value::as_str)
                .map(|action| {
                    format!(
                        "交互动作 {}:{action}",
                        item["role"].as_str().unwrap_or_default()
                    )
                }),
        );
    }

    let mut multiple = Vec::new();
    if files("max_files") > 1 {
        multiple.push("一次提交多个文件".to_owned());
    }
    multiple.extend(
        input
            .iter()
            .filter(|(_, s)| is_type(s, "array") && s["maxItems"].as_u64().is_none_or(|n| n > 1))
            .map(|(path, _)| format!("{path} 有多个元素")),
    );

    let mut empty: Vec<String> = output
        .iter()
        .filter_map(|(path, s)| {
            if is_type(s, "array") && s["minItems"].as_u64().unwrap_or(0) == 0 {
                Some(format!("{path} 为空数组"))
            } else if is_type(s, "null") {
                Some(format!("{path} 为 null"))
            } else {
                None
            }
        })
        .collect();
    empty.extend(
        list(&service["materials"])
            .filter_map(Value::as_str)
            .filter(|op| super::rules::uncertain(op))
            .map(|op| format!("{op} 没有读到内容")),
    );

    [
        row("negative", negative),
        row("boundary", boundary),
        row("state_transition", state),
        row("multiple_inputs", multiple),
        row("empty_result", empty),
    ]
    .into_iter()
    .flatten()
    .enumerate()
    .map(|(i, mut row)| {
        row["id"] = json!(format!("T{}", i + 1));
        row
    })
    .collect()
}

/// The ids of the kinds one statement asks for. Statements written before the kinds were
/// numbered have none.
pub(in crate::domains) fn ids(criteria: &Value) -> impl Iterator<Item = &str> {
    list(&criteria["required_cases"]).filter_map(|row| row["id"].as_str())
}

/// Whether a review id names a kind of test.
pub(in crate::domains) fn is_kind(id: &str) -> bool {
    id.strip_prefix('T')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kinds_follow_from_the_signed_contract_and_name_their_basis() {
        let criteria = json!({"service":{"min_files":1,"max_files":4,"materials":["recognize"],
                "input_schema":{"required":["unit"],"properties":{"unit":{"enum":["kg","t"]},
                    "lines":{"type":"array","items":{"properties":{"weight":{"minimum":0}}}}}},
                "output_schema":{"properties":{"entries":{"type":"array"},"total":{"type":["number","null"]},"id":{"type":"string"}}},
                "operations":{"load":{"effect":"state_get","fixed":{"type_ref":"scale.ledger:1"}},
                    "save":{"effect":"state_put","fixed":{"type_ref":"scale.ledger:1"}}},
                "interactions":[{"role":"approver","actions":["approve","reject"]}]},
            "verification":{"cases":[{"kind":"negative","reason":"UNIT_UNKNOWN"},{"kind":"positive"}]}});
        let rows = required(&criteria);
        let basis =
            |kind: &str| rows.iter().find(|r| r["kind"] == kind).unwrap()["basis"].to_string();
        assert!(
            basis("negative").contains("UNIT_UNKNOWN") && basis("negative").contains("input.unit")
        );
        assert!(basis("boundary").contains("input.lines[].weight 的 minimum=0"));
        assert!(basis("boundary").contains("文件数 1 和 4"));
        assert!(basis("state_transition").contains("scale.ledger:1"));
        assert!(basis("state_transition").contains("approver:reject"));
        assert!(basis("multiple_inputs").contains("input.lines"));
        assert!(basis("empty_result").contains("output.total 为 null"));
        assert!(basis("empty_result").contains("recognize"));
        assert!(!basis("empty_result").contains("output.id"));
        let asked = json!({"required_cases":rows});
        assert_eq!(
            ids(&asked).collect::<Vec<_>>(),
            ["T1", "T2", "T3", "T4", "T5"]
        );
        assert!(is_kind("T5") && !is_kind("T") && !is_kind("C1"));
    }

    #[test]
    fn a_kind_without_a_basis_in_the_contract_is_not_asked_for() {
        let plain = json!({"service":{"input_schema":{"properties":{"note":{"type":"string"}}},
            "output_schema":{"properties":{"text":{"type":"string"}}}}});
        assert!(required(&plain).is_empty());
    }

    #[test]
    fn every_kind_is_registered() {
        let registry: Value = serde_json::from_str(include_str!(
            "../../../../../schemas/service-acceptance-rules.json"
        ))
        .unwrap();
        let kinds: Vec<&str> = registry["case_kinds"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|k| k["kind"].as_str())
            .collect();
        assert_eq!(
            kinds,
            [
                "negative",
                "boundary",
                "state_transition",
                "multiple_inputs",
                "empty_result"
            ]
        );
    }
}
