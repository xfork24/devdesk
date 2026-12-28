//! One file against its published schema: names, types and ranges, and the fields of other roles.
//! What was expected comes from the schema. What was found is described, never repeated.
use super::*;
use devdesk_adapters::schema_report::{Report, Violation};
use std::sync::LazyLock;

struct Schemas {
    deployment: Report,
    executor: Report,
    owner: Report,
    /// Every name inside of a field of the deployment, with that field.
    inner: Vec<(String, String)>,
}
static SCHEMAS: LazyLock<Schemas> = LazyLock::new(|| {
    let document: Value = serde_json::from_str(SCHEMA).expect("deployment schema JSON");
    let deployment = Report::new(&document, "Deployment");
    let fields = document["$defs"]["Deployment"]["properties"].as_object();
    let mut inner = vec![];
    for (holder, field) in fields.into_iter().flatten() {
        for part in [field, &field["additionalProperties"], &field["items"]] {
            let whole = deployment.whole(part);
            let names = whole["properties"].as_object().into_iter().flatten();
            inner.extend(names.map(|(name, _)| (name.clone(), holder.clone())));
        }
    }
    Schemas {
        inner,
        deployment,
        executor: Report::new(&document, "Executor"),
        owner: Report::new(&document, "Owner"),
    }
});
fn schema(who: Who) -> &'static Report {
    match who {
        Who::Agent => &SCHEMAS.executor,
        Who::Migrate => &SCHEMAS.owner,
        _ => &SCHEMAS.deployment,
    }
}

pub(super) fn findings(who: Who, cfg: &Value) -> Vec<Finding> {
    let schema = schema(who);
    let mut found: Vec<_> = schema
        .violations(cfg)
        .into_iter()
        .flat_map(|wrong| described(schema, cfg, wrong))
        .collect();
    // Several keywords can say the same about one value.
    let mut said = std::collections::BTreeSet::new();
    found.retain(|one| said.insert((one.at.clone(), one.kind.name())));
    found.extend(others(who, schema, cfg));
    found
}

fn described(schema: &Report, cfg: &Value, wrong: Violation) -> Vec<Finding> {
    let place = wrong.place;
    let below = |name: &str| {
        let mut at = place.clone();
        at.push(name.to_owned());
        at
    };
    match wrong.keyword.as_str() {
        "additionalProperties" => wrong
            .names
            .iter()
            .map(|name| {
                let known = schema.at(&place);
                let mut at = place.clone();
                at.push(unknown(name));
                Finding::new(at, Kind::Unknown, meant(&known, name), "不认识的字段")
            })
            .collect(),
        "required" => wrong
            .names
            .iter()
            .map(|name| {
                let field = schema.at(&below(name));
                let what = field["description"].as_str().unwrap_or_default();
                let expected = format!("{}。{what}", expected(schema, &field));
                Finding::new(below(name), Kind::Missing, expected, "没有写")
            })
            .collect(),
        "propertyNames" => {
            let names = schema.whole(&schema.at(&place)["propertyNames"]);
            let wanted = format!("名称为{}", expected(schema, &names));
            let secret = place.first().is_some_and(|field| field == "tokens");
            wrong
                .names
                .iter()
                .map(|name| {
                    let mut at = place.clone();
                    at.push(if secret { name.clone() } else { unknown(name) });
                    let found = format!("{} 个字符的名称", name.chars().count());
                    Finding::new(at, Kind::Invalid, wanted.clone(), found)
                })
                .collect()
        }
        _ => {
            let field = schema.at(&place);
            let steps = place.iter();
            let value = steps.fold(cfg, |value, step| match value {
                Value::Array(items) => {
                    let at = step.parse::<usize>().ok();
                    at.and_then(|at| items.get(at)).unwrap_or(&Value::Null)
                }
                _ => &value[step.as_str()],
            });
            let found = seen(value, field["writeOnly"] == true);
            vec![Finding::new(
                place,
                Kind::Invalid,
                expected(schema, &field),
                found,
            )]
        }
    }
}

/// Fields that this role does not use. A value that means the same as no value says nothing.
fn others(who: Who, schema: &Report, cfg: &Value) -> Vec<Finding> {
    if matches!(who, Who::Agent | Who::Migrate) {
        return vec![];
    }
    let mine = |field: &Value| {
        let roles = field["x-roles"].as_array();
        roles.is_none_or(|roles| roles.iter().any(|role| role == who.name()))
    };
    let fields = cfg.as_object().into_iter().flatten();
    fields
        .filter_map(|(name, value)| {
            let field = schema.at(std::slice::from_ref(name));
            if field.is_null() || mine(&field) || field.get("default") == Some(value) {
                return None;
            }
            let roles = field["x-roles"].as_array().into_iter().flatten();
            let roles: Vec<_> = roles.filter_map(Value::as_str).collect();
            let expected = format!("只写在 {} 的配置中", roles.join("、"));
            let found = format!("写在 {} 的配置中", who.name());
            Some(Finding::new(
                vec![name.clone()],
                Kind::OtherRole,
                expected,
                found,
            ))
        })
        .collect()
}

/// What a value has to be, in words.
pub(super) fn expected(schema: &Report, field: &Value) -> String {
    if let Some(text) = field["x-expected"].as_str() {
        return text.to_owned();
    }
    if let Some(value) = field.get("const") {
        return format!("固定为 {value}");
    }
    let listed = |values: &Value| {
        let values = values.as_array().into_iter().flatten();
        let shown = |value: &Value| {
            value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned)
        };
        values.map(shown).collect::<Vec<_>>().join("、")
    };
    if field["enum"].is_array() {
        return format!("以下之一：{}", listed(&field["enum"]));
    }
    let within = |low: &str, high: &str, unit: &str| match (&field[low], &field[high]) {
        (Value::Null, Value::Null) => String::new(),
        (low, Value::Null) => format!("，不小于 {low}{unit}"),
        (Value::Null, high) => format!("，不大于 {high}{unit}"),
        (low, high) => format!("，{low} 到 {high}{unit}"),
    };
    match field["type"].as_str() {
        Some("integer") => format!("整数{}", within("minimum", "maximum", "")),
        Some("number") => "数字".into(),
        Some("boolean") => "true 或 false".into(),
        Some("string") => "文本".into(),
        Some("array") => {
            let item = expected(schema, &schema.whole(&field["items"]));
            format!(
                "数组{}，每一项为{item}",
                within("minItems", "maxItems", " 项")
            )
        }
        Some("object") => match field["properties"].as_object() {
            Some(names) => {
                let names: Vec<_> = names.keys().map(String::as_str).collect();
                let least = within("minProperties", "maxProperties", " 项");
                format!("对象{least}，可用字段：{}", names.join("、"))
            }
            None => format!("对象{}", within("minProperties", "maxProperties", " 项")),
        },
        _ => "见部署文档".into(),
    }
}

/// A value without what it says: a text may be a secret in the wrong place.
pub(super) fn seen(value: &Value, secret: bool) -> String {
    match value {
        Value::Null => "null，不需要时不写这个字段".into(),
        Value::Number(_) if secret => "数字".into(),
        Value::Bool(_) | Value::Number(_) => value.to_string(),
        Value::String(text) => format!("{} 个字符的文本", text.chars().count()),
        Value::Array(items) => format!("{} 项的数组", items.len()),
        Value::Object(fields) => format!("{} 项的对象", fields.len()),
    }
}

/// The field somebody probably meant: one that is written almost alike, or the same name where it
/// belongs.
fn meant(known: &Value, name: &str) -> String {
    let plain = |name: &str| name.to_lowercase().replace(['-', '_'], "");
    let fields = known["properties"].as_object().into_iter().flatten();
    let near = fields
        .map(|(field, _)| (distance(&plain(field), &plain(name)), field))
        .min();
    if let Some((steps, field)) = near
        && steps <= (field.len() / 4).max(1)
    {
        return format!("可能是 {field}");
    }
    let homes = SCHEMAS.inner.iter().filter(|(inner, _)| inner == name);
    let homes: Vec<_> = homes.map(|(_, holder)| holder.as_str()).collect();
    if homes.is_empty() {
        "删除，或改为正确的字段名".into()
    } else {
        format!("这个名称的字段属于 {}", homes.join("、"))
    }
}
/// How many letters have to change.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<_> = b.chars().collect();
    let mut row: Vec<_> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (diagonal + usize::from(x != *y))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            diagonal = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}
