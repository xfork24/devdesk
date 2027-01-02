//! Hold-out answers stay with the side that signed them. A manager who sends a
//! step back writes what was expected, and the engineer copies that into the
//! repair delegation: once the implementer has the answers, the hold-out no
//! longer measures anything. The Host therefore reads what is about to leave.
use super::*;
use std::collections::BTreeSet;

/// Texts at least this long are found anywhere. A shorter one, a number or a
/// yes/no occurs by chance and only counts where its own field is named.
const TELLING: usize = 4;

/// The platform's own position columns; they are not answers.
const POSITIONS: [&str; 2] = ["row", "file"];

/// Every stated value with the field it belongs to.
fn values(value: &Value, field: &str, found: &mut BTreeSet<(String, String)>) {
    let mut keep = |text: String| {
        if !text.is_empty() && !POSITIONS.contains(&field) {
            found.insert((field.to_owned(), text));
        }
    };
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                // A correction names its cell "<row>:<field>".
                let cell = key.split_once(':').filter(|(row, name)| {
                    row.bytes().all(|b| b.is_ascii_digit()) && !name.is_empty()
                });
                values(item, cell.map_or(key, |(_, name)| name), found);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| values(item, field, found)),
        Value::String(text) => keep(text.trim().to_owned()),
        Value::Bool(flag) => keep(flag.to_string()),
        // 5 and 5.0 are one number.
        Value::Number(number) => keep(match number.as_f64() {
            Some(n) if n.fract() == 0.0 && n.abs() < 1e15 => format!("{n:.0}"),
            _ => number.to_string(),
        }),
        Value::Null => {}
    }
}

fn telling(value: &str) -> bool {
    value.chars().count() >= TELLING
}

/// Whether `text` says `<name> <value>`, as in "count = 17" or "数量应为 17".
fn states(text: &str, name: &str, value: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        if text[..at].chars().next_back().is_some_and(word) && name.starts_with(word) {
            return false;
        }
        let rest = text[at + name.len()..].trim_start_matches(|c: char| {
            !c.is_alphanumeric() && c != '-' || "应该当为是等于值的".contains(c)
        });
        rest.strip_prefix(value).is_some_and(|after| {
            let mut next = after.chars();
            match next.next() {
                Some('.') => !next.next().is_some_and(|c| c.is_ascii_digit()),
                Some(c) => !word(c),
                None => true,
            }
        })
    })
}

/// The names a person uses for a field: its own and the signed column title.
fn names<'a>(signed: &'a Value, field: &'a str) -> impl Iterator<Item = &'a str> {
    let labels = &signed["contract"]["service_schema"]["ui"]["result"]["labels"];
    std::iter::once(field).chain(labels[field].as_str().filter(|label| !label.is_empty()))
}

/// The hold-out fields `data` repeats, each with the place it stands in.
/// Values the signed contract or a public case states are no secret.
fn repeated(signed: &Value, data: &Value) -> BTreeSet<(String, String)> {
    let plan = &signed["verification"];
    let cases = || plan["cases"].as_array().into_iter().flatten();
    let mut sealed = BTreeSet::new();
    for case in cases().filter(|case| case["kind"] == "holdout") {
        for part in ["input", "expected", "responses"] {
            values(&case[part], part, &mut sealed);
        }
    }
    let shown = json!([
        signed["contract"],
        plan["first"],
        cases()
            .filter(|case| case["kind"] != "holdout")
            .collect::<Vec<_>>()
    ]);
    let (mut public, words) = (BTreeSet::new(), shown.to_string());
    values(&shown, "", &mut public);
    let mut leaving = BTreeSet::new();
    values(data, "data", &mut leaving);
    let mut found = BTreeSet::new();
    for (field, value) in &sealed {
        let long = telling(value);
        if if long {
            words.contains(value.as_str())
        } else {
            public.contains(&(field.clone(), value.clone()))
        } {
            continue;
        }
        let place = leaving.iter().find(|(place, text)| {
            (long && text.contains(value.as_str()))
                || names(signed, field)
                    .any(|name| (place == name && text == value) || states(text, name, value))
        });
        if let Some((place, _)) = place {
            found.insert((field.clone(), place.clone()));
        }
    }
    found
}

/// Refuses content for the implementer that repeats a hold-out value the signed
/// contract and the public cases do not carry. The refusal names fields, not values.
pub(super) fn keep(signed: &Value, data: &Value) -> Result<()> {
    let repeated = repeated(signed, data);
    if repeated.is_empty() {
        return Ok(());
    }
    let listed = repeated
        .iter()
        .map(|(field, place)| format!("{place} 写了 {field}"))
        .collect::<Vec<_>>()
        .join("；");
    Err(err(
        "invalid_params",
        format!(
            "发给研发的内容含留验用例的输入或预期值（{listed}）。留验只由委托方保管，研发拿到答案后留验就失去作用。请删去这些值，只引用判据附录中的脱敏场景编号，平台会把附录一并交给研发"
        ),
    ))
}

/// The same for the answer to a question the implementer asked, before it is
/// stored: from there it goes to the implementer and into the criteria.
pub(in crate::domains) fn keep_answer(
    engine: &Engine,
    basis: &Value,
    answer: &Value,
) -> Result<()> {
    let Some(output) = basis["output_id"].as_str() else {
        return Ok(());
    };
    let signed = restored(engine, &one(engine.store.as_ref(), "governance", output)?)?;
    keep(&signed.data["value"], &json!({"input":answer}))
}

/// The addenda as the implementer may read them. An entry an earlier Host let
/// in with a hold-out value keeps its number and loses its text.
pub(super) fn without_answers(signed: &Value, mut addenda: Vec<Value>) -> Vec<Value> {
    for entry in &mut addenda {
        let written = json!([entry["question"], entry["answer"], entry["finding"]]);
        if repeated(signed, &written).is_empty() {
            continue;
        }
        for key in ["question", "answer", "finding"] {
            if entry[key].is_string() {
                entry[key] = json!("本条含留验用例的值，平台已撤下原文。仍需要时请重新追问");
            }
        }
    }
    addenda
}

/// The signed acceptance statements as the implementer may read them. One that
/// repeats a hold-out value keeps its number and is left to the delegating side.
pub(super) fn statements(signed: &Value) -> Vec<Value> {
    let mut items = super::evidence::statements(signed);
    for item in &mut items {
        if !repeated(signed, &item["text"]).is_empty() {
            item["text"] = json!(
                "本条含留验用例的值，平台已撤下原文，由委托方在试装时核对。评审写 not_reviewed 并注明这一原因"
            );
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signed_statement_reaches_the_implementer_without_holdout_values() {
        let mut signed = numbers();
        signed["acceptance"] = json!(["研发自动化记录单张耗时", "留验 count 应为 17"]);
        let sent = statements(&signed);
        assert_eq!(sent[0], json!({"id":"B1","text":"研发自动化记录单张耗时"}));
        assert_eq!(sent[1]["id"], "B2");
        assert!(!sent[1].to_string().contains("17"));
        assert!(statements(&numbers()).is_empty());
    }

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

    /// A hold-out of short and numeric answers, beside public ones that share some.
    fn numbers() -> Value {
        json!({"contract":{"service_schema":{"ui":{"result":{"labels":{"count":"数量"}}}}},
            "verification":{"cases":[
                {"kind":"positive","input":{"n":1},"expected":{"count":3,"passed":true,"rows":[{"row":1,"unit":"kg"}]}},
                {"kind":"holdout","input":{"n":2},"expected":{"count":17,"ratio":0.25,"passed":false,
                    "rows":[{"row":2,"unit":"t"},{"row":3,"unit":"kg"}]},
                    "responses":[{"role":"requester","action":"fix","answer":{"values":{"3:code":"X9"}}}]}]}})
    }

    #[test]
    fn a_short_or_numeric_answer_is_found_by_its_field() {
        let signed = numbers();
        let fields = |data: Value| -> Vec<String> {
            repeated(&signed, &data)
                .into_iter()
                .map(|(field, _)| field)
                .collect()
        };
        for (data, field) in [
            (json!({"expected":{"count":17}}), "count"),
            (json!({"count":"17"}), "count"),
            (json!({"count":17.0}), "count"),
            (json!({"rows":[{"unit":"t"}]}), "unit"),
            (json!({"passed":false}), "passed"),
            (json!({"code":"X9"}), "code"),
            (json!({"defect":"count 应为 17，实际 16"}), "count"),
            (json!({"defect":"第 2 条的数量是17"}), "count"),
            (json!({"defect":"ratio=0.25"}), "ratio"),
            (json!({"defect":"passed: false"}), "passed"),
        ] {
            assert_eq!(fields(data.clone()), [field], "{data}");
        }
        for allowed in [
            // Other fields, other values and public values.
            json!({"version":17,"defect":"用例 17 失败，count 有一格不同"}),
            json!({"defect":"count 应为 170，discount 17，unit 为 kg"}),
            json!({"defect":"count 应为 17.5"}),
            json!({"count":3,"passed":true,"row":2,"unit":"kg"}),
        ] {
            assert_eq!(fields(allowed.clone()), Vec::<String>::new(), "{allowed}");
        }
        let error = keep(&signed, &json!({"defect":"count=17"})).unwrap_err();
        assert!(error.message.contains("defect 写了 count") && !error.message.contains("17"));
    }

    #[test]
    fn an_addendum_that_carries_an_answer_keeps_its_number_and_loses_its_text() {
        let entries = vec![
            json!({"version":1,"kind":"clarification","question":"怎样取整","answer":"count 是 17"}),
            json!({"version":2,"kind":"clarification","question":"单位","answer":"按抬头"}),
            // What the platform writes about a miss counts cells; it is no answer.
            json!({"version":3,"kind":"holdout_scenario","finding":"留验结果有 1 个字段与独立预期不同：count",
                "cases":[{"differences":[{"field":"count","difference":"changed","count":17}]}]}),
        ];
        let kept = without_answers(&numbers(), entries.clone());
        assert!(!kept[0].to_string().contains("17") && kept[0]["version"] == 1);
        assert_eq!(kept[1..], entries[1..]);
    }
}
