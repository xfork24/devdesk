//! What one call of a material operation takes: how many files, which
//! parameters, which kind of file it writes. `platform_operations` in
//! `schemas/service-acceptance-rules.json` states it once. The Host refuses a
//! call by it, the H1 checks and the document tables read it, and the SDK's
//! local tests report the same gaps before a trial does.
use devdesk_domain::{Problems, Result, err};
use serde_json::Value;
use std::sync::LazyLock;

static TABLE: LazyLock<Value> = LazyLock::new(|| {
    let mut registry: Value = serde_json::from_str(include_str!(
        "../../../../schemas/service-acceptance-rules.json"
    ))
    .expect("the acceptance rule registry is valid JSON");
    registry["platform_operations"].take()
});

/// The row of an operation, or null for a name the platform does not have.
pub(crate) fn operation(name: &str) -> &'static Value {
    &TABLE[name]
}

pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    TABLE
        .as_object()
        .into_iter()
        .flat_map(|rows| rows.keys().map(String::as_str))
}

/// The extension of the file the operation writes, if it writes one.
pub(super) fn produces(name: &str) -> Option<&'static str> {
    operation(name)["produces"].as_str()
}

/// Why the operation does not take this many files, as "接受 2 到 8 个".
pub(crate) fn unaccepted_files(name: &str, files: u64) -> Option<String> {
    let range = &operation(name)["files_per_call"];
    let (min, max) = (range["min"].as_u64()?, range["max"].as_u64());
    if files >= min && max.is_none_or(|max| files <= max) {
        return None;
    }
    Some(match max {
        None => format!("不少于 {min}"),
        Some(max) if max == min => min.to_string(),
        Some(max) => format!("{min} 到 {max}"),
    })
}

/// One required parameter as people read it: its name, or the names of which
/// one is enough, and what it is.
fn described(item: &Value, quote: &str) -> String {
    let names: Vec<String> = item["any"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|name| format!("{quote}{name}{quote}"))
        .collect();
    let meaning = item["is"].as_str().unwrap_or_default();
    format!("{}（{meaning}）", names.join(" 或 "))
}

fn required(name: &str) -> impl Iterator<Item = &'static Value> {
    operation(name)["requires"].as_array().into_iter().flatten()
}

/// The cell of the document table.
#[cfg(test)]
pub(crate) fn required_text(name: &str) -> String {
    let all: Vec<String> = required(name).map(|item| described(item, "`")).collect();
    if all.is_empty() {
        "无".to_owned()
    } else {
        all.join("、")
    }
}

/// What a call may carry besides its operation and its files.
pub(crate) const PARAMETERS: [&str; 10] = [
    "plan",
    "day",
    "regions",
    "workbook",
    "range",
    "filename",
    "document",
    "ocr",
    "calibration",
    "expected_projection",
];

/// Refuses a name that no operation reads. A caller that writes `ocr.profile` as one
/// name would otherwise run with the default engine and never learn of it.
pub(crate) fn known_parameters(name: &str, input: &Value) -> Result<()> {
    let unknown: Vec<&str> = input
        .as_object()
        .into_iter()
        .flat_map(|fields| fields.keys().map(String::as_str))
        .filter(|field| *field != "materials" && !PARAMETERS.contains(field))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    Err(err(
        "invalid_params",
        format!(
            "{name} 不接受参数 {}。可用参数为 {}，其中 ocr 是对象：{{\"profile\":…,\"policy_revision\":…}}",
            unknown.join("、"),
            PARAMETERS.join("、")
        ),
    ))
}

/// Refuses a call that does not fit the table. It names everything that is
/// missing at once and, for a caller that only wanted to look at the file, the
/// operations that do that.
pub(crate) fn admit(name: &str, params: &Value) -> Result<()> {
    if operation(name).is_null() {
        return Err(err("invalid_params", format!("未知材料操作 {name}")));
    }
    let files = params["materials"].as_array().ok_or_else(|| {
        err(
            "invalid_params",
            "materials 须为材料引用数组，不需要文件的操作传空数组",
        )
    })?;
    let mut invalid = Vec::new();
    if params.get("regions").is_some() && name != "recognize" {
        invalid.push(format!(
            "{name} 不接受 regions，识别区域只放在 recognize 顶层"
        ));
    }
    if params.get("range").is_some() && name != "workbook_read" {
        invalid.push(format!(
            "{name} 不接受 range，它只用于 workbook_read。{}",
            if name == "inspect" {
                "inspect 总会返回识别出的文字，不能只取元数据。只核对名称、标识和摘要时不要调用本工具，它们已在材料清单中"
            } else {
                "请去掉 range 后重试"
            }
        ));
    }
    for (i, file) in files.iter().enumerate() {
        for field in ["material_id", "sha256"] {
            if file.get(field).is_none()
                && (file.get("material_id").is_some() || file.get("sha256").is_some())
            {
                invalid.push(format!("缺少 materials[{i}].{field}"));
            }
        }
        if file.get("regions").is_some() {
            invalid.push(format!(
                "materials[{i}].regions 层级错误，识别区域只放在 recognize 顶层"
            ));
        }
        if file.get("ref").is_some() {
            invalid.push(format!("materials[{i}].ref 仅用于授权的工作流步骤"));
        }
    }
    if !invalid.is_empty() {
        return Err(err("invalid_params", invalid.join("。")));
    }
    let mut problems = Problems::default();
    if let Some(accepted) = unaccepted_files(name, files.len() as u64) {
        let next = match operation(name)["files_per_call"]["max"].as_u64() {
            Some(0) => "请传 materials: []",
            Some(max) if files.len() as u64 > max => "请拆成多次调用",
            _ => "请在 materials 中补上要处理的文件",
        };
        problems.add(err(
            "invalid_params",
            format!(
                "材料数量超出范围：{name} 单次接受 {accepted} 个文件，收到 {} 个。{next}",
                files.len()
            ),
        ));
    }
    let given = |path: &str| {
        let found = path
            .split('.')
            .try_fold(params, |value, key| value.get(key));
        found.is_some_and(|value| !value.is_null())
    };
    let missing: Vec<String> = required(name)
        .filter(|item| {
            let names = item["any"].as_array().into_iter().flatten();
            !names.filter_map(Value::as_str).any(given)
        })
        .map(|item| described(item, ""))
        .collect();
    if !missing.is_empty() {
        let hint = operation(name)["hint"].as_str().unwrap_or_default();
        problems.add(err(
            "invalid_params",
            format!("{name} 缺少参数 {}。{hint}", missing.join("、")),
        ));
    }
    problems.settle()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn a_name_no_operation_reads_is_refused_instead_of_ignored() {
        let choice = serde_json::json!({"profile":"ocr.local","policy_revision":"r"});
        known_parameters(
            "recognize",
            &serde_json::json!({"ocr":choice,"materials":[]}),
        )
        .unwrap();
        known_parameters("ocr_options", &serde_json::json!({})).unwrap();
        let error = known_parameters(
            "recognize",
            &serde_json::json!({"ocr.profile":"ocr.local","ocr.policy_revision":"r"}),
        )
        .unwrap_err();
        assert_eq!(error.code, "invalid_params");
        assert!(error.message.contains("ocr.profile"), "{}", error.message);
    }

    /// A designer asked for the metadata of a sealed file this way and was handed its text.
    #[test]
    fn a_range_is_refused_where_nothing_reads_it() {
        let file = serde_json::json!({"material_id":"m","sha256":"s"});
        let call = |name: &str, range: Value| {
            admit(
                name,
                &serde_json::json!({"materials":[file.clone()],"range":range}),
            )
        };
        let refused = call("inspect", serde_json::json!({"metadata_only":true})).unwrap_err();
        assert_eq!(refused.code, "invalid_params");
        assert!(refused.message.contains("材料清单"), "{refused}");
        call("workbook_read", serde_json::json!({"max_rows":5})).unwrap();
    }

    #[test]
    fn a_refused_call_names_the_file_count_the_parameters_and_the_next_step() {
        let file = serde_json::json!({"material_id":"m","sha256":"s"});
        let refused = |name: &str, files: usize| {
            admit(
                name,
                &serde_json::json!({"materials":vec![file.clone(); files]}),
            )
            .unwrap_err()
        };
        let layout = refused("layout", 2);
        assert_eq!(layout.code, "invalid_params");
        for part in [
            "单次接受 1 个文件，收到 2 个",
            "拆成多次调用",
            "document.templates",
        ] {
            assert!(layout.message.contains(part), "{part}: {layout}");
        }
        assert!(refused("ocr_options", 1).message.contains("materials: []"));
        assert!(refused("image_info", 0).message.contains("补上"));
    }

    #[test]
    fn the_accepted_names_are_those_of_the_newest_tool() {
        let tool: Value = serde_json::from_str(include_str!(
            "../../../../kernel/core/tools/builtin-tool-material-process-v6.json"
        ))
        .unwrap();
        let stated: BTreeSet<&str> = tool["data"]["input_schema"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .filter(|name| !["operation", "materials"].contains(name))
            .collect();
        assert_eq!(stated, PARAMETERS.into_iter().collect());
    }

    #[test]
    fn replay_missing_identity_and_nested_regions_before_any_processor() {
        let replay: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/replay/silent-approval.json"
        ))
        .unwrap();
        for case in &replay["materials"].as_array().unwrap()[..4] {
            let result = admit("inspect", case);
            if let Some(field) = case["error"].as_str() {
                let error = result.unwrap_err();
                assert_eq!(error.code, "invalid_params");
                assert!(error.message.contains(&format!("materials[0].{field}")));
            } else {
                result.unwrap();
            }
        }
    }

    /// The tool an Agent reads says in words which operation needs a parameter.
    #[test]
    fn the_tool_definition_repeats_the_table() {
        let tool: Value = serde_json::from_str(include_str!(
            "../../../../kernel/core/tools/builtin-tool-material-process-v6.json"
        ))
        .unwrap();
        let schema = &tool["data"]["input_schema"]["properties"];
        let offered: BTreeSet<&str> = schema["operation"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(offered, names().collect());
        let mut stated = 0;
        for (parameter, property) in schema.as_object().unwrap() {
            let text = property["description"].as_str().unwrap_or_default();
            let Some(sentence) = text.split('。').find_map(|part| part.strip_suffix(" 必填"))
            else {
                continue;
            };
            stated += 1;
            let said: BTreeSet<&str> = sentence.split(['、', '和']).map(str::trim).collect();
            let needed: BTreeSet<&str> = names()
                .filter(|name| {
                    required(name).any(|item| {
                        let mut paths = item["any"].as_array().unwrap().iter();
                        paths
                            .all(|path| path.as_str().unwrap().split('.').next() == Some(parameter))
                    })
                })
                .collect();
            assert_eq!(said, needed, "{parameter}");
        }
        assert_eq!(stated, 4);
    }
}
