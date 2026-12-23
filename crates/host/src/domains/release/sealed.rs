//! Hold-out answers stay with the side that signed them. A manager who sends a
//! step back writes what was expected, and the engineer copies that into the
//! repair delegation: once the implementer has the answers, the hold-out no
//! longer measures anything. The Host therefore reads what is about to leave.
use super::*;
use std::collections::BTreeMap;

/// Shorter texts occur by chance.
const TELLING: usize = 4;

fn texts(value: &Value, field: &str, found: &mut BTreeMap<String, String>) {
    match value {
        Value::Object(map) => map.iter().for_each(|(key, item)| texts(item, key, found)),
        Value::Array(items) => items.iter().for_each(|item| texts(item, field, found)),
        Value::String(text) if text.trim().chars().count() >= TELLING => {
            found
                .entry(text.trim().to_owned())
                .or_insert_with(|| field.to_owned());
        }
        _ => {}
    }
}

/// Refuses delegation data that repeats a hold-out value the signed contract and
/// the public cases do not carry. The refusal names fields, not values.
pub(super) fn keep(signed: &Value, data: &Value) -> Result<()> {
    let plan = &signed["verification"];
    let cases = || plan["cases"].as_array().into_iter().flatten();
    let mut sealed = BTreeMap::new();
    for case in cases().filter(|case| case["kind"] == "holdout") {
        for part in ["input", "expected", "responses"] {
            texts(&case[part], part, &mut sealed);
        }
    }
    let public = json!([
        signed["contract"],
        plan["first"],
        cases()
            .filter(|case| case["kind"] != "holdout")
            .collect::<Vec<_>>()
    ])
    .to_string();
    let mut leaving = BTreeMap::new();
    texts(data, "data", &mut leaving);
    let repeated: BTreeMap<&String, &String> = sealed
        .iter()
        .filter(|(value, _)| !public.contains(value.as_str()))
        .filter_map(|(value, field)| {
            let (_, place) = leaving.iter().find(|(text, _)| text.contains(value))?;
            Some((field, place))
        })
        .collect();
    if repeated.is_empty() {
        return Ok(());
    }
    let listed = repeated
        .iter()
        .map(|(field, place)| format!("data 的 {place} 写了 {field}"))
        .collect::<Vec<_>>()
        .join("；");
    Err(err(
        "invalid_params",
        format!(
            "委托内容含留验用例的输入或预期值（{listed}）。留验只由委托方保管，研发拿到答案后留验就失去作用。请删去这些值，只引用判据附录中的脱敏场景编号，平台会把附录一并交给研发"
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delegation_never_carries_a_holdout_value() {
        let signed = json!({"contract":{"outputs":"状态为 draft"},"verification":{"cases":[
            {"kind":"positive","input":{"site":"NORTH"},"expected":{"rows":[{"code":"A-1001"}]}},
            {"kind":"holdout","input":{"site":"NORTH","day":"2031-02-03"},
                "expected":{"status":"draft","count":1,"rows":[{"code":"B-2002","unit":"kg"}]}}]}});
        let offer = |defect: &str| json!({"scope":"修复","repair_of":{"defect":defect}});
        for allowed in [
            "附录第 1 条：rows[].code 有一格不同，公开用例 A-1001 不受影响，状态 draft，单位 kg",
            "",
        ] {
            assert!(keep(&signed, &offer(allowed)).is_ok(), "{allowed}");
        }
        for (leaked, field) in [("预期 code=B-2002", "code"), ("2031-02-03 那天", "day")] {
            let error = keep(&signed, &offer(leaked)).unwrap_err();
            assert!(error.message.contains(field) && error.message.contains("defect"));
            assert!(!error.message.contains("B-2002") && !error.message.contains("2031"));
        }
    }
}
