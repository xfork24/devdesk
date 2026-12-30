//! Corrections to a draft a step already submitted to `spec.lint`. Repeating a long document
//! to change one field invites new damage elsewhere in it, so a step names the fields it
//! writes and the platform keeps the rest. Every edit sets or removes one location, which
//! makes a replayed call harmless.
use crate::*;

/// Not a deterministic refusal: the same edit can succeed once another one created its parent.
const REFUSED: &str = "draft_edit_refused";

fn refused(index: usize, path: &str, reason: &str) -> Error {
    err(
        REFUSED,
        format!(
            "第 {} 条修改未生效（{path}）：{reason}。整次修改没有保存",
            index + 1
        ),
    )
}

/// `base` with every edit applied, or nothing at all when one of them cannot be.
pub(crate) fn apply(base: &Value, edits: &[Value], schema: &Value) -> Result<Value> {
    edits
        .iter()
        .enumerate()
        .try_fold(base.clone(), |draft, (index, edit)| {
            let path = edit["path"].as_str().unwrap_or_default();
            apply_one(draft, edit, path, schema).map_err(|reason| refused(index, path, &reason))
        })
}

fn apply_one(
    mut draft: Value,
    edit: &Value,
    path: &str,
    schema: &Value,
) -> std::result::Result<Value, String> {
    let (parent_path, key) = path
        .rsplit_once('/')
        .ok_or("path 须为 JSON 指针，以 / 开头，例如 /contract/facts/0")?;
    let key = key.replace("~1", "/").replace("~0", "~");
    let remove = edit["remove"] == true;
    if remove == edit.get("value").is_some() {
        return Err("每条修改写 value 或 remove: true，二者选一".into());
    }
    let value = edit
        .get("value")
        .map(|value| decoded(value, draft.pointer(path), at(schema, path)))
        .transpose()?;
    if draft.pointer(parent_path).is_none() {
        return Err(absent_parent(&draft, path));
    }
    let parent = draft.pointer_mut(parent_path).ok_or("上级不存在")?;
    match (parent, value) {
        (Value::Object(fields), Some(value)) => {
            fields.insert(key, value);
        }
        (Value::Object(fields), None) => {
            fields.remove(&key);
        }
        (Value::Array(items), value) => {
            let length = items.len();
            let position = key
                .parse::<usize>()
                .ok()
                .filter(|at| *at < length || (*at == length && value.is_some()))
                .ok_or_else(|| {
                    format!(
                        "数组现有 {length} 项，可写的序号为 0–{length}，写 {length} 为在末尾追加"
                    )
                })?;
            match value {
                Some(value) if position == length => items.push(value),
                Some(value) => items[position] = value,
                None => {
                    items.remove(position);
                }
            }
        }
        _ => return Err("上级不是对象或数组".into()),
    }
    Ok(draft)
}

/// Names the first missing level above an edit and the edit that creates it.
fn absent_parent(draft: &Value, path: &str) -> String {
    let (parent, last) = match path.rsplit_once('/') {
        Some((parent, last)) => (parent, Some(last)),
        None => (path, None),
    };
    let mut missing = String::new();
    for key in parent.split('/').skip(1) {
        missing.push('/');
        missing.push_str(key);
        if draft.pointer(&missing).is_none() {
            break;
        }
    }
    // What follows decides the kind: a number needs an array, anything else an object.
    let next = parent[missing.len()..].split('/').nth(1).or(last);
    let empty = if next.is_some_and(|key| key.parse::<usize>().is_ok()) {
        "[]"
    } else {
        "{}"
    };
    format!(
        "上级不存在，请先写上级对象或数组。缺少 {missing}，在同一次 edits 里把 {{\"path\":\"{missing}\",\"value\":{empty}}} 放在它前面，或直接把 {missing} 的完整内容作为 value 写入"
    )
}

/// The part of a delivery's schema that describes `path`, as far as it says.
fn at<'a>(schema: &'a Value, path: &str) -> &'a Value {
    path.split('/').skip(1).fold(schema, |schema, key| {
        let property = &schema["properties"][key.replace("~1", "/").replace("~0", "~")];
        if property.is_null() && key.parse::<usize>().is_ok() {
            &schema["items"]
        } else {
            property
        }
    })
}

/// Some clients send an object as JSON text. It is read as the object where the schema, or
/// failing that the value it replaces, does not call for text.
fn decoded(
    value: &Value,
    current: Option<&Value>,
    schema: &Value,
) -> std::result::Result<Value, String> {
    let Some(text) = value.as_str() else {
        return Ok(value.clone());
    };
    let wanted = |kind: &str| {
        schema["type"] == kind
            || schema["type"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| k == kind))
    };
    if wanted("string") {
        return Ok(value.clone());
    }
    let required = wanted("object") || wanted("array");
    let looks_encoded = text.trim_start().starts_with(['{', '[']);
    if !looks_encoded || (!required && current.is_some_and(Value::is_string)) {
        return Ok(value.clone());
    }
    match serde_json::from_str(text) {
        Ok(parsed) => Ok(parsed),
        Err(error) if required => Err(syntax_error(text, &error)),
        Err(_) => Ok(value.clone()),
    }
}

/// What a parser says about a draft and which field it had reached. The draft's own text
/// stays out of the message.
pub(crate) fn syntax_error(text: &str, error: &serde_json::Error) -> String {
    let line_start = text
        .split_inclusive('\n')
        .take(error.line().saturating_sub(1))
        .map(str::len)
        .sum::<usize>();
    // The column counts the character that could not be read.
    let read = error.column().saturating_sub(usize::from(!error.is_eof()));
    let place = reached(text, line_start + read);
    if error.is_eof() {
        format!("JSON 无效: {error}。草稿语法不完整，{place} 处的对象、数组或引号没有闭合")
    } else {
        format!("JSON 无效: {error}。出错处在 {place}")
    }
}

/// The JSON pointer of the innermost value that is still open after `stop` bytes.
fn reached(text: &str, stop: usize) -> String {
    struct Open {
        array: bool,
        key: String,
        awaits_key: bool,
        index: usize,
    }
    let mut open: Vec<Open> = Vec::new();
    let mut string: Option<String> = None;
    let mut escaped = false;
    for (_, c) in text.char_indices().take_while(|(at, _)| *at < stop) {
        if let Some(read) = &mut string {
            match (escaped, c) {
                (false, '\\') => escaped = true,
                (false, '"') => {
                    if let Some(object) = open.last_mut().filter(|o| o.awaits_key) {
                        object.key = std::mem::take(read);
                        object.awaits_key = false;
                    }
                    string = None;
                }
                _ => {
                    escaped = false;
                    read.push(c);
                }
            }
            continue;
        }
        match c {
            '"' => string = Some(String::new()),
            '{' | '[' => open.push(Open {
                array: c == '[',
                key: String::new(),
                awaits_key: c == '{',
                index: 0,
            }),
            '}' | ']' => {
                open.pop();
            }
            ',' => {
                if let Some(inner) = open.last_mut() {
                    inner.awaits_key = !inner.array;
                    inner.index += 1;
                }
            }
            _ => {}
        }
    }
    let path = open
        .iter()
        .map(|o| {
            if o.array {
                format!("/{}", o.index)
            } else {
                format!("/{}", o.key)
            }
        })
        .collect::<String>();
    if path.is_empty() {
        "最外层".into()
    } else {
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Value {
        json!({"type":"object","properties":{
            "note":{"type":"string"},
            "contract":{"type":"object","properties":{"facts":{"type":"array","items":{"type":"object"}}}}}})
    }

    fn edit(base: Value, edits: Value) -> Result<Value> {
        apply(&base, edits.as_array().unwrap(), &schema())
    }

    #[test]
    fn edits_write_only_the_places_they_name_and_can_build_a_draft_from_nothing() {
        let built = edit(
            json!({}),
            json!([
                {"path":"/contract","value":{"facts":[]}},
                {"path":"/contract/facts/0","value":{"a":1}},
                {"path":"/contract/a~1b","value":2}
            ]),
        )
        .unwrap();
        assert_eq!(built, json!({"contract":{"facts":[{"a":1}],"a/b":2}}));
        let changed = edit(
            built,
            json!([{"path":"/contract/facts/0/a","value":3},{"path":"/contract/a~1b","remove":true}]),
        )
        .unwrap();
        assert_eq!(changed, json!({"contract":{"facts":[{"a":3}]}}));
    }

    #[test]
    fn a_replayed_edit_changes_nothing_more() {
        let edits =
            json!([{"path":"/contract/facts/1","value":{"b":1}},{"path":"/note","remove":true}]);
        let once = edit(json!({"note":"x","contract":{"facts":[{}]}}), edits.clone()).unwrap();
        assert_eq!(edit(once.clone(), edits).unwrap(), once);
    }

    #[test]
    fn one_impossible_edit_refuses_all_of_them_and_names_the_place() {
        for (edits, said) in [
            (
                json!([{"path":"/note","value":"y"},{"path":"/none/a","value":1}]),
                "第 2 条",
            ),
            (json!([{"path":"note","value":1}]), "JSON 指针"),
            (json!([{"path":"/list/3","value":1}]), "可写的序号为 0–1"),
            (json!([{"path":"/list/1","remove":true}]), "数组现有 1 项"),
            (json!([{"path":"/note"}]), "二者选一"),
            // The highest level that is missing is the one to write first.
            (
                json!([{"path":"/blueprint/domain","value":"d"}]),
                "{\"path\":\"/blueprint\",\"value\":{}}",
            ),
            (json!([{"path":"/a/b/0/c","value":1}]), "缺少 /a，"),
            (json!([{"path":"/note/a","value":1}]), "上级不是对象或数组"),
        ] {
            let error = edit(json!({"note":"x","list":[0]}), edits).unwrap_err();
            assert_eq!(error.code, REFUSED);
            assert!(error.message.contains(said), "{}", error.message);
        }
    }

    #[test]
    fn json_text_is_read_as_the_object_the_place_calls_for() {
        let encoded = json!(r#"{"facts":[]}"#);
        let read = |path: &str, base: Value| {
            edit(base, json!([{"path":path,"value":encoded}])).unwrap()[&path[1..]].clone()
        };
        assert_eq!(read("/contract", json!({})), json!({"facts":[]}));
        assert_eq!(read("/unknown", json!({})), json!({"facts":[]}));
        // Text stays text where the schema or the present value says so.
        assert_eq!(read("/note", json!({})), encoded);
        assert_eq!(read("/unknown", json!({"unknown":"text"})), encoded);
        let error = edit(
            json!({}),
            json!([{"path":"/contract","value":"{\"facts\":[1,,2]}"}]),
        )
        .unwrap_err();
        assert!(
            error.message.contains("出错处在 /facts/1"),
            "{}",
            error.message
        );
    }

    #[test]
    fn a_syntax_error_names_the_field_and_not_the_text() {
        for (text, place) in [
            ("{\n\"甲\": [\"私\", \"私\" \"私\"]}", "出错处在 /甲/1"),
            (
                "{\"甲\": {\"乙\": [{\"丙\": \"私, {\\\" \"}, {\"丁\": \"私\"",
                "/甲/乙/1/丁 处",
            ),
            ("{\"甲\": 1}}", "出错处在 最外层"),
        ] {
            let said = syntax_error(text, &serde_json::from_str::<Value>(text).unwrap_err());
            assert!(said.contains(place) && !said.contains('私'), "{said}");
        }
    }
}
