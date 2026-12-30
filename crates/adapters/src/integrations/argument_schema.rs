//! Validation feedback for tool arguments, without echoing business data.
use super::*;

fn declared_path(instance: &str, location: &str) -> String {
    let mut path = String::new();
    let mut supplied = instance.split('/').skip(1);
    let mut declared = location.split('/').skip(1).peekable();
    // Only copy property names from the schema and indices from array locations.
    // An instance pointer may contain arbitrary field names or customer IDs.
    while let (Some(key), Some(part)) = (supplied.next(), declared.next()) {
        let segment = match part {
            "properties" if declared.peek() == Some(&key) => declared.next().unwrap(),
            "items" if key.parse::<u32>().is_ok() => key,
            _ => break,
        };
        if path.len() + segment.len() > 255 {
            break;
        }
        path.push('/');
        path.push_str(segment);
    }
    if path.is_empty() {
        "$".to_owned()
    } else {
        path
    }
}

fn length_hint(schema: &Value, error: &jsonschema::ValidationError<'_>) -> Option<String> {
    use jsonschema::error::ValidationErrorKind::*;
    let (limit, prefix, peer, size, unit) = match error.kind() {
        MinItems { limit } => (
            *limit,
            "至少",
            "maxItems",
            error.instance().as_array()?.len(),
            "项",
        ),
        MaxItems { limit } => (
            *limit,
            "最多",
            "minItems",
            error.instance().as_array()?.len(),
            "项",
        ),
        MinLength { limit } => (
            *limit,
            "至少",
            "maxLength",
            error.instance().as_str()?.chars().count(),
            "个字符",
        ),
        MaxLength { limit } => (
            *limit,
            "最多",
            "minLength",
            error.instance().as_str()?.chars().count(),
            "个字符",
        ),
        _ => return None,
    };
    let (parent, _) = error.schema_path().as_str().rsplit_once('/')?;
    let exact = schema.pointer(parent).and_then(|rule| rule[peer].as_u64()) == Some(limit);
    let prefix = if exact { "应提交" } else { prefix };
    Some(format!("。{prefix} {limit} {unit}，实际 {size} {unit}"))
}

/// Both ends of a number's range, so one refusal is enough to correct it.
fn range_hint(schema: &Value, error: &jsonschema::ValidationError<'_>) -> Option<String> {
    use jsonschema::error::ValidationErrorKind::*;
    if !matches!(
        error.kind(),
        Minimum { .. } | Maximum { .. } | ExclusiveMinimum { .. } | ExclusiveMaximum { .. }
    ) {
        return None;
    }
    let (parent, _) = error.schema_path().as_str().rsplit_once('/')?;
    let rule = schema.pointer(parent)?;
    let bounds = [
        ("minimum", "不小于"),
        ("exclusiveMinimum", "大于"),
        ("maximum", "不大于"),
        ("exclusiveMaximum", "小于"),
    ]
    .iter()
    .filter_map(|(key, words)| {
        rule[*key]
            .as_f64()
            .map(|_| format!("{words} {}", rule[*key]))
    })
    .collect::<Vec<_>>();
    Some(format!("。要求{}", bounds.join("且")))
}

pub(super) fn argument_schema_message(
    schema: &Value,
    error: &jsonschema::ValidationError<'_>,
) -> String {
    let location = error.schema_path().as_str();
    let instance = error.instance_path().as_str();
    let path = declared_path(instance, location);
    let mut message = format!("数据不符合契约: {path}");
    if let Some(hint) = length_hint(schema, error).or_else(|| range_hint(schema, error)) {
        message.push_str(&hint);
    }
    if location.ends_with("/type")
        && let Some(expected) = schema.pointer(location).and_then(Value::as_str)
        && !(instance.is_empty() && expected == "object")
    {
        let actual = match error.instance().as_ref() {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        };
        message.push_str(&format!("。要求 {expected}，实际 {actual}"));
    }
    // Use only the required keys declared at this exact schema location.
    // Never print unknown properties, supplied values or raw instance paths.
    if location.ends_with("/required")
        && let Some(required) = schema.pointer(location).and_then(Value::as_array)
        && let Some(fields) = error.instance().as_object()
    {
        let missing = required
            .iter()
            .filter_map(Value::as_str)
            .filter(|key| !fields.contains_key(*key))
            .take(16)
            .map(|key| key.chars().take(64).collect::<String>())
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            message.push_str("。缺少必填字段 ");
            message.push_str(&missing.join(", "));
        }
    }
    if instance.is_empty() {
        let keyword = location.rsplit('/').next().unwrap_or_default();
        match keyword {
            "type" if schema.pointer(location).and_then(Value::as_str) == Some("object") => {
                message.push_str("。顶层必须是 JSON 对象，请直接传对象，不要传序列化后的字符串");
            }
            "required" | "additionalProperties" => {
                if let Some(names) = schema.get("properties").and_then(Value::as_object) {
                    let keys = names
                        .keys()
                        .take(24)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ");
                    message.push_str(&format!(
                        "。请核对顶层字段（{keyword}），声明的字段为 {keys}"
                    ));
                }
            }
            _ => {}
        }
    }
    if location.ends_with("/oneOf")
        && let Some(choices) = schema.pointer(location).and_then(Value::as_array)
    {
        let variants = choices
            .iter()
            .take(16)
            .filter_map(|choice| {
                let required = choice["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .take(8)
                    .map(|name| name.chars().take(40).collect::<String>())
                    .collect::<Vec<_>>()
                    .join(",");
                if choice.as_object()?.len() == 1 && !required.is_empty() {
                    return Some(format!("requires [{required}]"));
                }
                let (key, value) = choice["properties"]
                    .as_object()?
                    .iter()
                    .find_map(|(key, rule)| rule["const"].as_str().map(|value| (key, value)))?;
                Some(format!(
                    "{}={} requires [{}]",
                    key.chars().take(40).collect::<String>(),
                    value.chars().take(64).collect::<String>(),
                    required
                ))
            })
            .collect::<Vec<_>>();
        if !variants.is_empty() {
            message.push_str("。oneOf 恰好满足一组要求 ");
            message.push_str(&variants.join("; "));
        }
    }
    // Bound even schema-derived hints.
    message.chars().take(1536).collect()
}

#[cfg(test)]
#[test]
fn required_only_alternatives_and_nested_types_explain_what_to_fix() {
    let directory = tempfile::tempdir().unwrap();
    let tools = NativeTools::new(directory.path()).unwrap();
    let schema = json!({"type":"object","required":["value"],
        "oneOf":[{"required":["delivery_ref"]},{"required":["specification"]}]});
    for arguments in [
        json!({"value":"private"}),
        json!({"value":{},"delivery_ref":"private","specification":{}}),
    ] {
        let message = tools
            .validate_arguments(&schema, &arguments)
            .unwrap_err()
            .message;
        assert!(
            message.contains("requires [delivery_ref]")
                && message.contains("requires [specification]"),
            "{message}"
        );
        assert!(!message.contains("private"));
    }
    tools
        .validate_arguments(&schema, &json!({"delivery_ref":"private","value":{}}))
        .unwrap();
    let schema = json!({"type":"object","properties":{
        "items":{"type":"array","items":{"properties":{"acceptance":{"type":"string"}}}},
        "workflows":{"type":"array","minItems":1}}});
    let items = vec![json!({"acceptance":["private"]}); 12];
    let error = tools
        .validate_arguments(&schema, &json!({"items":items,"workflows":[]}))
        .unwrap_err();
    assert!(
        error
            .message
            .contains("/items/0/acceptance。要求 string，实际 array"),
        "{}",
        error.message
    );
    assert!(error.message.contains("/workflows"), "{}", error.message);
    assert!(!error.message.contains("private") && !error.message.contains("/items/1/"));
}

#[cfg(test)]
#[test]
fn a_number_out_of_range_is_told_both_limits_but_not_repeated() {
    let directory = tempfile::tempdir().unwrap();
    let tools = NativeTools::new(directory.path()).unwrap();
    let schema = json!({"type":"object","properties":{
        "max_bytes":{"type":"integer","minimum":1024,"maximum":65536},
        "ratio":{"type":"number","exclusiveMinimum":0}}});
    for wrong in [1023, 95000] {
        let error = tools
            .validate_arguments(&schema, &json!({"max_bytes":wrong}))
            .unwrap_err();
        assert_eq!(
            error.message,
            "数据不符合契约: /max_bytes。要求不小于 1024且不大于 65536"
        );
    }
    let error = tools
        .validate_arguments(&schema, &json!({"ratio":0}))
        .unwrap_err();
    assert!(error.message.ends_with("/ratio。要求大于 0"), "{error}");
}

#[cfg(test)]
#[test]
fn root_schema_errors_explain_encoded_drafts_and_wrappers() {
    let directory = tempfile::tempdir().unwrap();
    let tools = NativeTools::new(directory.path()).unwrap();
    let schema = json!({"type":"object","properties":{"summary":{"type":"string"}},
        "required":["summary"],"additionalProperties":false});
    let draft = json!({"summary":"internal sample"});
    tools.validate_arguments(&schema, &draft).unwrap();
    for (wrong, hint) in [
        (json!(draft.to_string()), "JSON 对象"),
        (json!({"result": draft}), "summary"),
    ] {
        let error = tools.validate_arguments(&schema, &wrong).unwrap_err();
        assert_eq!(error.code, "schema_validation");
        assert!(error.message.contains(hint), "{}", error.message);
        assert!(!error.message.contains("internal sample"));
    }
}

#[cfg(test)]
#[test]
fn missing_required_keys_name_only_the_schema_fields_at_the_failing_level() {
    let directory = tempfile::tempdir().unwrap();
    let tools = NativeTools::new(directory.path()).unwrap();
    let schema = json!({"type":"object","required":["definition"],
        "properties":{"definition":{"type":"object","required":["scope","revision","summary"]}}});
    for (invalid, hint) in [
        (
            json!({"private key":"private value"}),
            "$。缺少必填字段 definition",
        ),
        (
            json!({"definition":{"summary":"private value","private key":42}}),
            "/definition。缺少必填字段 scope, revision",
        ),
    ] {
        let message = tools
            .validate_arguments(&schema, &invalid)
            .unwrap_err()
            .message;
        assert!(message.contains(hint), "{message}");
        assert!(!message.contains("private") && !message.contains("summary"));
    }
}

#[cfg(test)]
#[test]
fn operation_schema_errors_explain_real_variants_without_echoing_arguments() {
    let directory = tempfile::tempdir().unwrap();
    let tools = NativeTools::new(directory.path()).unwrap();
    let schema = json!({"type":"object","properties":{"operations":{"type":"array","items":{"oneOf":[{"type":"object","properties":{"type":{"const":"upsert_step"},"step":{"type":"object"}},"required":["type","step"],"additionalProperties":false},{"type":"object","properties":{"type":{"const":"remove_step"},"node_id":{"type":"string"}},"required":["type","node_id"],"additionalProperties":false}]}}}});
    let invalid = json!({"operations":[{"op":"restart_step","secret":"never echo this argument"}]});
    let error = tools.validate_arguments(&schema, &invalid).unwrap_err();
    assert_eq!(error.code, "schema_validation");
    assert!(error.message.contains("/operations/0"));
    assert!(
        error
            .message
            .contains("type=upsert_step requires [type,step]")
    );
    assert!(error.message.contains("type=remove_step"));
    assert!(!error.message.contains("never echo this argument"));
    assert!(error.message.chars().count() <= 1536);
    tools
        .validate_arguments(
            &schema,
            &json!({"operations":[{"type":"upsert_step","step":{}}]}),
        )
        .unwrap();
}

#[cfg(test)]
#[test]
fn length_schema_errors_include_exact_counts_without_exposing_customer_fields() {
    let directory = tempfile::tempdir().unwrap();
    let tools = NativeTools::new(directory.path()).unwrap();
    let schema = json!({"properties":{"checks":{"type":"array","minItems":6,"maxItems":6}},
                        "additionalProperties":{"type":"string","maxLength":2}});
    for count in [5, 7] {
        let invalid = json!({"checks": vec!["private contents"; count]});
        let error = tools.validate_arguments(&schema, &invalid).unwrap_err();
        assert_eq!(
            error.message,
            format!("数据不符合契约: /checks。应提交 6 项，实际 {count} 项")
        );
    }
    let invalid = json!({"private customer ID":"秘密项"});
    let error = tools.validate_arguments(&schema, &invalid).unwrap_err();
    assert_eq!(
        error.message,
        "数据不符合契约: $。最多 2 个字符，实际 3 个字符"
    );
}
