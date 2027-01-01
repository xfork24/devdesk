//! S19. A signed workbook states its sheets, headers and rows, so the trial
//! compares the downloaded file cell by cell. The first order cannot carry one:
//! the hand-over compares its files with the digest taken from the public trial.
use super::*;
use crate::domains::release::rules::Rule;

fn workbooks(expected: &Value) -> impl Iterator<Item = (&String, &Value)> {
    expected
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(field, value)| Some((field, value.get("$workbook")?)))
}

fn text_cell(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.trim().is_empty())
}

fn shaped(book: &Value) -> bool {
    book["sheets"].as_array().is_some_and(|sheets| {
        !sheets.is_empty()
            && sheets.iter().all(|sheet| {
                let Some(columns) = sheet["columns"].as_array().filter(|c| !c.is_empty()) else {
                    return false;
                };
                text_cell(&sheet["name"])
                    && columns.iter().all(text_cell)
                    && sheet["rows"].as_array().is_some_and(|rows| {
                        rows.iter()
                            .all(|row| row.as_array().is_some_and(|r| r.len() == columns.len()))
                    })
            })
    })
}

/// The public positive whose files give the first order its digests.
fn proves_first(first: &Value, case: &Value) -> bool {
    let empty = |list: &Value| list.as_array().is_none_or(Vec::is_empty);
    case["kind"] == "positive"
        && case.get("entry").is_none()
        && case["input"] == first["input"]
        && empty(&case["files"])
        && empty(&first["file_sha256"])
}

pub(super) fn issues(definition: &Value) -> Vec<String> {
    let plan = &definition["verification"];
    let first = &plan["first"];
    let mut found: Vec<String> = workbooks(&first["expected"])
        .map(|(field, _)| {
            Rule::S19.issue(format!(
                "first.expected.{field} 不能写 $workbook。请从 first 删去该字段的工作簿，写在带文件的正例或回归用例里。不带附件的首单由平台按同输入公开正例的取件摘要核对文件，要上传附件的首单只核对确定的结果字段和取件回执"
            ))
        })
        .collect();
    for (index, case) in plan["cases"].as_array().into_iter().flatten().enumerate() {
        for (field, book) in workbooks(&case["expected"]) {
            let place = format!("cases[{index}].expected.{field}.$workbook");
            if !shaped(book) {
                found.push(Rule::S19.issue(format!(
                    "{place} 须写成 {{\"sheets\":[{{\"name\",\"columns\",\"rows\"}}]}}，name 和表头为非空文本，每行的格数与 columns 相同"
                )));
            }
            if proves_first(first, case) {
                found.push(Rule::S19.issue(format!(
                    "{place} 所在的正例与首单同输入且不带附件，它的文件摘要要留给首单核对。请把工作簿写在另一条正例或回归用例里"
                )));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn design(first: Value, case: Value) -> Value {
        json!({"verification":{"kind":"service","first":{"input":{"n":1},"expected":first},
            "cases":[{"kind":"regression","input":{"n":1},"expected":{"sheet":case}}]}})
    }

    fn book() -> Value {
        json!({"$workbook":{"sheets":[{"name":"清单","columns":["名称","数量"],"rows":[["a",1],["b",null]]}]}})
    }

    #[test]
    fn a_whole_workbook_is_signed_in_a_case_and_never_in_the_first_order() {
        assert!(issues(&design(json!({}), book())).is_empty());
        assert!(issues(&design(json!({}), json!({"$sha256":"a"}))).is_empty());
        let refused = issues(&design(json!({"sheet":book()}), book()));
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].starts_with("[S19] first.expected.sheet"));
    }

    #[test]
    fn a_workbook_the_runner_cannot_compare_is_refused_at_design() {
        for (pointer, bad) in [
            ("/$workbook/sheets", json!([])),
            ("/$workbook/sheets/0/name", json!("")),
            ("/$workbook/sheets/0/columns", json!([])),
            ("/$workbook/sheets/0/rows", json!([["a"]])),
            ("/$workbook/sheets/0/rows", Value::Null),
        ] {
            let mut wrong = book();
            *wrong.pointer_mut(pointer).unwrap() = bad;
            assert_eq!(issues(&design(json!({}), wrong)).len(), 1, "{pointer}");
        }
    }

    #[test]
    fn the_case_that_proves_the_first_order_keeps_its_file_digest() {
        let mut design = design(json!({}), book());
        design["verification"]["cases"][0]["kind"] = json!("positive");
        assert_eq!(issues(&design).len(), 1);
        design["verification"]["cases"][0]["files"] = json!([{"sha256":"b"}]);
        assert!(issues(&design).is_empty());
    }
}
