//! An independent review states a verdict on every criterion, not only what it
//! newly found, so a defect present from the first round is reported in it.
use super::rules::Rule;
use super::*;

const VERDICTS: [&str; 3] = ["passed", "failed", "not_reviewed"];

/// The criteria that apply to one delivery: the R rules its statement uses, each
/// signed acceptance statement it carries (`B1` is the first of
/// `signed_acceptance`) and each addendum (`A1`, `A2`, …).
pub(super) fn ids(criteria: &Value, addenda: &[Value]) -> Vec<String> {
    let mut ids: Vec<String> = ["R1", "R2", "R3", "R4", "R5", "R6", "R7"]
        .map(str::to_owned)
        .to_vec();
    for (part, id) in [
        ("first_package", "R8"),
        ("verification", "R9"),
        ("unchanged_services", "R10"),
        ("naming", "R11"),
    ] {
        if criteria[part].is_object() {
            ids.push(id.to_owned());
        }
    }
    ids.extend(
        criteria["signed_acceptance"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item["id"].as_str().map(str::to_owned)),
    );
    ids.extend(
        addenda
            .iter()
            .filter_map(|a| Some(format!("A{}", a["version"].as_u64()?))),
    );
    ids
}

/// What the implementing side's reviewer answers: the same criteria and every
/// public case (`C1` is the first of `verification.cases`) and every kind of
/// test the contract implies (`T1` is the first of `required_cases`). The list travels
/// in the criteria as `review_ids`, so reviewer and Host read one list.
pub(in crate::domains) fn implementer_ids(criteria: &Value, addenda: &[Value]) -> Vec<String> {
    let cases = criteria["verification"]["cases"]
        .as_array()
        .map_or(0, Vec::len);
    let mut wanted = ids(criteria, addenda);
    wanted.extend((1..=cases).map(|n| format!("C{n}")));
    wanted.extend(super::case_kinds::ids(criteria).map(str::to_owned));
    wanted
}

/// What each of `review_ids` stands for, so a role that never reads the rule
/// table (the analyst, the manager) finds the text an id points to. The rules
/// come from the registry, cases and kinds point into the same criteria.
pub(in crate::domains) fn meanings(criteria: &Value) -> Value {
    let text = |id: &str| -> Option<String> {
        let row = super::rules::rule_row(id);
        if row.is_object() {
            let part = |key: &str| row[key].as_str().unwrap_or_default();
            return Some(format!(
                "{}。不通过的情形：{}",
                part("title"),
                part("reason")
            ));
        }
        let n = id.get(1..)?.parse::<u64>().ok()?;
        match id.get(..1)? {
            "C" => {
                let case =
                    &criteria["verification"]["cases"][usize::try_from(n).ok()?.checked_sub(1)?];
                Some(format!(
                    "公开用例，正文是 verification.cases 的第 {n} 条（{}）",
                    case["kind"].as_str()?
                ))
            }
            "T" => Some(format!(
                "必测类别，正文是 required_cases 里 id 为 {id} 的一条"
            )),
            "B" => Some(format!(
                "签署的验收条款，正文是 signed_acceptance 里 id 为 {id} 的一条"
            )),
            "A" => Some(format!("附录，正文是 addenda 里 version 为 {n} 的一条")),
            _ => None,
        }
    };
    criteria["review_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|id| Some((id.to_owned(), json!(text(id)?))))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// The wanted ids a review gives no verdict on.
pub(in crate::domains) fn uncovered(wanted: &[String], review: &Value) -> Vec<String> {
    let rows = review["criteria"].as_array();
    wanted
        .iter()
        .filter(|id| !rows.is_some_and(|rows| rows.iter().any(|row| row["id"] == **id)))
        .cloned()
        .collect()
}

/// An id only the delegation knows: an addendum or a signed statement.
fn delegated(id: &str) -> bool {
    id.strip_prefix(['A', 'B'])
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// E6. `complete` is false where the caller cannot read the delegation; it then
/// accepts any id of its own and leaves their completeness to the next check.
pub(super) fn check(review: &Value, wanted: &[String], complete: bool) -> Result<()> {
    let rows = review["criteria"].as_array().ok_or_else(|| {
        err(
            "invalid_params",
            Rule::E6.issue("评审缺少 criteria，须对每条验收标准给出结论"),
        )
    })?;
    let mut seen = std::collections::BTreeSet::new();
    let mut failed = Vec::new();
    for row in rows {
        let id = row["id"].as_str().unwrap_or_default();
        Rule::E6.require(
            wanted.iter().any(|w| w == id) || (!complete && delegated(id)),
            format!(
                "criteria 中的 {id} 不是本次交付适用的验收标准。适用的是 {}",
                wanted.join("、")
            ),
        )?;
        Rule::E6.require(seen.insert(id), format!("criteria 重复记录了 {id}"))?;
        Rule::E6.require(
            row["verdict"]
                .as_str()
                .is_some_and(|v| VERDICTS.contains(&v)),
            format!("{id} 的 verdict 须为 {}", VERDICTS.join("、")),
        )?;
        Rule::E6.require(
            row["evidence"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
            format!("{id} 缺少 evidence。未审的也要写明原因"),
        )?;
        if row["verdict"] == "failed" {
            failed.push(id);
        }
    }
    let missing = uncovered(wanted, review);
    Rule::E6.require(
        missing.is_empty(),
        format!("评审须逐条给出结论，缺少 {}", missing.join("、")),
    )?;
    Rule::E6.require(
        review["passed"] == failed.is_empty(),
        if failed.is_empty() {
            "没有不通过的标准时 passed 须为 true".to_owned()
        } else {
            format!("{} 不通过，passed 须为 false", failed.join("、"))
        },
    )
}

/// The criteria one review is held to, read from the delegation the reviewed
/// implementation names, or from the signed definition when nothing was
/// delegated.
pub(super) fn wanted(
    engine: &Engine,
    definition: &Value,
    implementation: &Value,
    naming: Option<Value>,
) -> Result<Vec<String>> {
    if implementation["route"] == "delegated" {
        let id = text(implementation, "delegation_id")?;
        let ticket = devdesk_core::workflow_delegation::item(engine, &format!("out:{id}"))?.value;
        let criteria = &ticket["source_basis"]["acceptance_criteria"];
        return Ok(ids(criteria, &super::addenda::current(&ticket)));
    }
    Ok(signed(definition, naming))
}

/// The same from the signed definition alone, without the addenda.
pub(super) fn signed(definition: &Value, naming: Option<Value>) -> Vec<String> {
    let mut criteria = acceptance_criteria::state(definition).unwrap_or_default();
    if let Some(naming) = naming {
        criteria["naming"] = naming;
    }
    ids(&criteria, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review(ids: &[String]) -> Value {
        let rows: Vec<Value> = ids
            .iter()
            .map(|id| json!({"id":id,"verdict":"passed","evidence":"验收回执"}))
            .collect();
        json!({"passed":true,"criteria":rows})
    }

    #[test]
    fn a_review_gives_each_applicable_criterion_one_verdict_with_evidence() {
        let criteria = json!({"first_package":{},"verification":{},"naming":{}});
        let want = ids(&criteria, &[json!({"version":1})]);
        assert_eq!(want.len(), 11);
        assert!(want.contains(&"A1".to_owned()) && !want.contains(&"R10".to_owned()));
        let good = review(&want);
        check(&good, &want, true).unwrap();
        for (pointer, bad) in [
            ("/criteria/0/verdict", json!("ok")),
            ("/criteria/0/evidence", json!(" ")),
            ("/criteria/0/id", json!("R2")),
            ("/criteria/0/id", json!("R10")),
            ("/criteria/0/verdict", json!("failed")),
            ("/passed", json!(false)),
        ] {
            let mut wrong = good.clone();
            *wrong.pointer_mut(pointer).unwrap() = bad.clone();
            let refused = check(&wrong, &want, true).unwrap_err();
            assert!(refused.message.starts_with("[E6]"), "{pointer} {bad}");
        }
        let mut short = good.clone();
        short["criteria"].as_array_mut().unwrap().pop();
        assert!(
            check(&short, &want, true)
                .unwrap_err()
                .message
                .contains("A1")
        );
        assert!(check(&json!({"passed":true}), &want, true).is_err());
    }

    #[test]
    fn the_implementing_reviewer_answers_every_public_case_too() {
        let criteria = json!({"verification":{"cases":[{},{}]}});
        let want = implementer_ids(&criteria, &[json!({"version":1})]);
        assert_eq!(want[want.len() - 4..], ["R9", "A1", "C1", "C2"]);
        let mut found = review(&want);
        assert!(uncovered(&want, &found).is_empty());
        found["criteria"].as_array_mut().unwrap().pop();
        assert_eq!(uncovered(&want, &found), ["C2"]);
        assert_eq!(uncovered(&want, &json!({})).len(), want.len());
    }

    /// A signed statement such as "研发自动化验证……" reached nobody on the
    /// implementing side; the gap showed only at the delegating side's trial.
    #[test]
    fn both_reviewers_answer_every_signed_statement() {
        let criteria = json!({"signed_acceptance":[{"id":"B1","text":"记录单张耗时"}]});
        let want = implementer_ids(&criteria, &[]);
        assert_eq!(want.last().map(String::as_str), Some("B1"));
        // The delegating side reads the same verdicts before it builds.
        assert_eq!(ids(&criteria, &[]).last(), want.last());
        let mut found = review(&want);
        check(&found, &want, true).unwrap();
        check(&found, &ids(&json!({}), &[]), false).unwrap();
        found["criteria"].as_array_mut().unwrap().pop();
        assert!(
            check(&found, &want, true)
                .unwrap_err()
                .message
                .contains("B1")
        );
        let stated = meanings(&json!({"review_ids":want}));
        assert!(stated["B1"].as_str().unwrap().contains("signed_acceptance"));
    }

    #[test]
    fn a_failed_or_unreviewed_criterion_is_stated_not_hidden() {
        let want = ids(&json!({}), &[]);
        let mut found = review(&want);
        found["criteria"][3]["verdict"] = json!("not_reviewed");
        check(&found, &want, true).unwrap();
        found["criteria"][3]["verdict"] = json!("failed");
        found["passed"] = json!(false);
        check(&found, &want, true).unwrap();
    }

    #[test]
    fn a_check_that_cannot_read_the_addenda_leaves_them_to_the_next_one() {
        let want = ids(&json!({}), &[]);
        let mut found = review(&want);
        found["criteria"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"A2","verdict":"passed","evidence":"复现后修复"}));
        check(&found, &want, false).unwrap();
        assert!(check(&found, &want, true).is_err());
    }
}
