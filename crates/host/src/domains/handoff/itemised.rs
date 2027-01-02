//! 随交付回报走的逐条证据：每条签署条款由哪份评审、哪些用例证明。
//! 委托方读不到受托项目，凭这份内容独立复核，不必请人转抄回执。
//! 内容取自本次合入版本的评审产物和平台回归回执，受托方不能另行填写。
use super::reviews::Reviewed;
use super::*;

/// `id` 作为完整编号出现在用例名里：`T1 缺少日期`、`AC-7 / T3 续计`，不匹配 `T12`。
fn numbered(name: &str, id: &str) -> bool {
    name.match_indices(id).any(|(at, _)| {
        let edge = |c: Option<char>| !c.is_some_and(|c| c.is_ascii_alphanumeric());
        edge(name[..at].chars().next_back()) && edge(name[at + id.len()..].chars().next())
    })
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// `tests` 是回归回执列出的用例。没有列出时为 `Null`，每条的 `tests` 也为 `null`，
/// 表示没有名称可核对，不等于没有用例。
pub(super) fn evidence(criteria: &Value, reviews: &[Reviewed], tests: &Value) -> Value {
    let signed: Vec<&str> = list(&criteria["review_ids"])
        .filter_map(Value::as_str)
        .collect();
    let row = |id: &str, source: Option<(&Reviewed, &Value)>| {
        let stated = source.map_or(&Value::Null, |(_, row)| &row["evidence"]);
        let words = stated.as_str().unwrap_or_default();
        let mut item = json!({"id":id,"signed":signed.contains(&id),
            "verdict":source.map_or("not_reviewed", |(_, row)| row["verdict"].as_str().unwrap_or("not_reviewed")),
            "evidence":stated,"review_output_id":source.map(|(review, _)| &review.output_id)});
        if let Some(case) = list(&criteria["required_cases"]).find(|case| case["id"] == id) {
            item["required_case"] = json!({"kind":case["kind"],"basis":case["basis"]});
        }
        if let Some(said) = list(&criteria["signed_acceptance"]).find(|said| said["id"] == id) {
            item["statement"] = said["text"].clone();
        }
        item["tests"] = json!(tests.as_array().map(|tests| {
            tests
                .iter()
                .filter(|test| {
                    test["name"]
                        .as_str()
                        .is_some_and(|name| numbered(name, id) || words.contains(name))
                })
                .collect::<Vec<_>>()
        }));
        item
    };
    let mut clauses: Vec<Value> = reviews
        .iter()
        .flat_map(|review| list(&review.value["criteria"]).map(move |row| (review, row)))
        .filter_map(|(review, verdict)| Some(row(verdict["id"].as_str()?, Some((review, verdict)))))
        .collect();
    for id in &signed {
        if !clauses.iter().any(|clause| clause["id"] == *id) {
            clauses.push(row(id, None));
        }
    }
    json!({"version":1,
        "reviews":reviews.iter().map(|review| json!({"step":review.step,"execution_id":review.execution_id,
            "output_id":review.output_id,"revision":review.revision,"approve":review.value["approve"],
            "digest":configuration_hash(&review.value)})).collect::<Vec<_>>(),
        "clauses":clauses})
}

/// 本次合入的源版本的逐条证据。
pub(super) fn collect(engine: &Engine, ticket: &Value, proof: &Value) -> Result<Value> {
    let revision = proof["source_regression"]["candidate"]
        .as_str()
        .ok_or_else(|| err("storage", "回报缺少源回归的版本"))?;
    let reviews: Vec<Reviewed> = super::reviews::of_revision(engine, ticket, revision)?
        .into_iter()
        .filter(|review| {
            review.value["approve"].is_boolean() && review.value["criteria"].is_array()
        })
        .collect();
    // 用例由回归回执的提供方列在它自己的回执里，这里只认字段，不认回执的种类。
    let tests = proof
        .as_object()
        .into_iter()
        .flat_map(|receipts| receipts.values())
        .find_map(|receipt| receipt.get("tests"))
        .unwrap_or(&Value::Null);
    Ok(evidence(
        &ticket["source_basis"]["acceptance_criteria"],
        &reviews,
        tests,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review(rows: Value) -> Reviewed {
        Reviewed {
            step: "review".into(),
            execution_id: "run".into(),
            output_id: "report".into(),
            revision: "a".repeat(40),
            value: json!({"approve":true,"criteria":rows}),
        }
    }

    #[test]
    fn every_signed_clause_names_its_review_its_tests_and_their_results() {
        let criteria = json!({"review_ids":["R9","T1","T12","A1","B1"],
            "signed_acceptance":[{"id":"B1","text":"研发自动化记录单张耗时"}],
            "required_cases":[{"id":"T1","kind":"negative","basis":["缺少必填项 input.date"]}]});
        let tests = json!([
            {"name":"T1 缺少 input.date","result":"passed"},
            {"name":"T12 边界","result":"passed"},
            {"name":"AC-7 / T1 重启后续办","result":"passed"},
            {"name":"更正留空后整行保留","result":"passed"}]);
        let found = evidence(
            &criteria,
            &[review(json!([
                {"id":"T1","verdict":"passed","evidence":"tests/rules.test.mjs"},
                {"id":"A1","verdict":"passed","evidence":"tests/rules.test.mjs「更正留空后整行保留」"},
                {"id":"AC-3","verdict":"passed","evidence":"src/rules.mjs"},
                {"id":"R9","verdict":"passed","evidence":"公开用例"}]))],
            &tests,
        );
        let clause = |id: &str| {
            list(&found["clauses"])
                .find(|row| row["id"] == id)
                .unwrap()
                .clone()
        };
        let named = |id: &str| -> Vec<String> {
            list(&clause(id)["tests"])
                .map(|test| test["name"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(named("T1"), ["T1 缺少 input.date", "AC-7 / T1 重启后续办"]);
        assert_eq!(
            clause("T1")["required_case"]["basis"][0],
            "缺少必填项 input.date"
        );
        assert_eq!(clause("T1")["tests"][0]["result"], "passed");
        assert_eq!(clause("T1")["review_output_id"], "report");
        assert_eq!(named("A1"), ["更正留空后整行保留"]);
        // 评审漏掉的签署条款照实写明，不隐去。
        assert_eq!(clause("T12")["verdict"], "not_reviewed");
        assert_eq!(named("T12"), ["T12 边界"]);
        assert_eq!(clause("B1")["verdict"], "not_reviewed");
        assert_eq!(clause("B1")["statement"], "研发自动化记录单张耗时");
        // 研发自己的验收条目与签署条款分开标明。
        assert_eq!(clause("AC-3")["signed"], false);
        assert_eq!(clause("R9")["signed"], true);
        assert_eq!(found["reviews"][0]["execution_id"], "run");
        assert!(found["reviews"][0]["digest"].is_string());
    }

    #[test]
    fn an_unlisted_regression_is_not_reported_as_missing_tests() {
        let criteria = json!({"review_ids":["T1"]});
        let found = evidence(&criteria, &[], &Value::Null);
        assert_eq!(found["clauses"][0]["tests"], Value::Null);
    }
}
