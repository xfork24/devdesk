//! The signed checklist is compared to the exact independent review that
//! reached the analyst. The policy is selected by the frozen workflow.
use super::*;
use devdesk_domain::StepExecution;
use std::collections::{BTreeMap, BTreeSet};

const TOPICS: [&str; 6] = [
    "sources",
    "processing",
    "delivery",
    "exceptions",
    "engineering",
    "validation",
];

pub(super) fn required(h: &WorkflowHeaderFacts, step: &StepExecution) -> bool {
    h.instance
        .plan
        .document
        .steps
        .iter()
        .any(|s| s.key == step.step && s.tags.iter().any(|t| t == "decision-audit:findings"))
}

fn rows<'a>(doc: &'a Value, name: &str) -> Result<&'a [Value]> {
    doc[name]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| err("invalid_params", format!("请补齐需求复核表 {name}")))
}
fn detail<'a>(row: &'a Value, field: &str) -> Result<&'a str> {
    let item = text(row, field)?.trim();
    require(
        !matches!(
            item.to_ascii_lowercase().as_str(),
            "-" | "?"
                | "？"
                | "n/a"
                | "none"
                | "null"
                | "todo"
                | "tbd"
                | "待定"
                | "待补充"
                | "未知"
                | "无"
                | "不详"
                | "未确认"
                | "待确认"
        ),
        format!("请补齐复核依据 {field}"),
    )?;
    Ok(item)
}
fn topic(row: &Value) -> Result<&str> {
    let topic = detail(row, "topic")?;
    require(TOPICS.contains(&topic), format!("无法识别的复核项 {topic}"))?;
    Ok(topic)
}
fn checklist(doc: &Value, field: &str, resolution: bool) -> Result<()> {
    let mut remaining = BTreeSet::from(TOPICS);
    for row in rows(doc, field)? {
        let name = topic(row)?;
        require(remaining.remove(name), format!("{field} 重复记录了 {name}"))?;
        detail(row, "evidence")?;
        if resolution {
            detail(row, "resolution")?;
        }
    }
    require(
        remaining.is_empty(),
        format!(
            "{field} 缺少复核项 {}",
            remaining.into_iter().collect::<Vec<_>>().join("、")
        ),
    )
}

fn validate(audit: &Value, decision: &Value) -> Result<()> {
    checklist(audit, "checks", false)?;
    let examples = rows(audit, "counterexamples")?;
    require(
        !examples.is_empty()
            && examples
                .iter()
                .all(|x| x.as_str().is_some_and(|s| !s.trim().is_empty())),
        "请补齐独立反例",
    )?;
    checklist(decision, "coverage", true)?;
    let mut missing = BTreeMap::new();
    for finding in rows(audit, "missing")? {
        let id = detail(finding, "id")?;
        detail(finding, "issue")?;
        detail(finding, "impact")?;
        require(
            missing.insert(id, topic(finding)?).is_none(),
            format!("独立复核编号 {id} 重复"),
        )?;
    }
    for row in rows(decision, "resolutions")? {
        let id = detail(row, "id")?;
        require(
            missing.remove(id) == Some(topic(row)?),
            format!("答复 {id} 与独立复核不一致或重复"),
        )?;
        detail(row, "resolution")?;
        detail(row, "evidence")?;
    }
    require(
        missing.is_empty(),
        format!(
            "请逐项回应独立复核 {}",
            missing.into_keys().collect::<Vec<_>>().join("、")
        ),
    )
}

pub(super) fn check(
    engine: &Engine,
    h: &WorkflowHeaderFacts,
    step: &StepExecution,
    decision: &Value,
) -> Result<()> {
    let findings = step
        .inputs
        .get("findings")
        .ok_or_else(|| err("invalid_params", "完整需求缺少独立复核输入"))?;
    let manifest = restored(
        engine,
        &one(
            engine.store.as_ref(),
            "governance",
            &format!("workflow-inputs:{}", step.id),
        )?,
    )?;
    let input = manifest.data["targets"]
        .as_array()
        .and_then(|list| list.iter().find(|t| t["input"] == "findings"))
        .ok_or_else(|| err("invalid_params", "找不到复核意见的冻结输入"))?;
    let binding = &input["binding"];
    let source = &binding["source"];
    let output = text(input, "origin_ref")?;
    let reviewer = h
        .instance
        .steps
        .iter()
        .find(|s| {
            source["step"] == s.step
                && s.outputs.get("result").is_some_and(|id| id == output)
                && s.status == StepExecutionStatus::Completed
        })
        .ok_or_else(|| err("invalid_params", "未找到已完成的本版独立复核"))?;
    // Identity, not a different revision of the same role, establishes separation.
    fn agent(s: &StepExecution) -> Option<&str> {
        s.agent_revision_id
            .as_deref()
            .map(|a| a.rsplit_once(':').map_or(a, |(id, _)| id))
    }
    require(
        agent(reviewer).is_some()
            && agent(step).is_some()
            && agent(reviewer) != agent(step)
            && reviewer.session_id.is_some()
            && step.session_id.is_some()
            && reviewer.session_id != step.session_id,
        "独立复核必须由另一岗位和会话完成",
    )?;
    let approved = restored(engine, &one(engine.store.as_ref(), "governance", output)?)?;
    require(
        manifest.immutable
            && manifest.r#type == "workflow_input_manifest"
            && manifest.data["execution_id"] == step.id
            && binding["type"] == "source"
            && source["port"] == "result"
            && source["pointer"] == ""
            && input["value_digest"] == configuration_hash(findings)
            && approved.immutable
            && approved.r#type == "workflow_output"
            && approved.data["execution_id"] == reviewer.id
            && approved.data["value"] == *findings,
        "复核意见必须逐项来自本次独立交付",
    )?;
    validate(findings, decision)
}

#[cfg(test)]
mod tests {
    use super::*;
    // The two review documents are private P5 exports, deliberately not committed.
    #[test]
    #[ignore = "set DEVDESK_P5_REVIEW to the P5 export directory"]
    fn p5_frozen_negative_a11_findings_and_replies() {
        let root = std::path::PathBuf::from(std::env::var_os("DEVDESK_P5_REVIEW").unwrap());
        for file in ["j1/h1-before.json", "engineering/review-first-H1.json"] {
            let snapshot: Value =
                serde_json::from_slice(&std::fs::read(root.join(file)).unwrap()).unwrap();
            let row = &snapshot["decisions"][0];
            let audit = &row["audit"]["findings"];
            let h1 = &row["data"];
            assert_eq!(row["audit"]["ready"], true);
            assert_eq!(h1["complete"], true);
            assert_eq!(h1["open"], json!([]));
            validate(audit, h1).unwrap();
            let mut rejects = 0;
            let mut reject = |a: &Value, h: &Value| {
                assert!(validate(a, h).is_err());
                rejects += 1;
            };
            for (index, line) in rows(h1, "coverage").unwrap().iter().enumerate() {
                let mut edited = h1.clone();
                edited["coverage"].as_array_mut().unwrap().remove(index);
                let reason = validate(audit, &edited).unwrap_err();
                assert!(reason.message.contains(topic(line).unwrap()));
                reject(audit, &edited);
                println!("{file} {:?}", reason.message);
                for (key, value) in [("evidence", "   "), ("resolution", "待确认")] {
                    let mut edited = h1.clone();
                    edited["coverage"][index][key] = json!(value);
                    reject(audit, &edited);
                }
                let mut altered = audit.clone();
                altered["checks"].as_array_mut().unwrap().remove(index);
                reject(&altered, h1);
            }
            let replies = rows(h1, "resolutions").unwrap();
            assert!(!replies.is_empty());
            for (index, reply) in replies.iter().enumerate() {
                let mut missing = h1.clone();
                missing["resolutions"].as_array_mut().unwrap().remove(index);
                let reason = validate(audit, &missing).unwrap_err();
                assert!(reason.message.contains(detail(reply, "id").unwrap()));
                reject(audit, &missing);
                let mut moved = h1.clone();
                moved["resolutions"][index]["topic"] = json!(
                    TOPICS
                        .iter()
                        .find(|t| **t != topic(reply).unwrap())
                        .unwrap()
                );
                reject(audit, &moved);
                let mut altered = audit.clone();
                altered["missing"][index]["impact"] = json!(" ");
                reject(&altered, h1);
            }
            let mut unsupported = h1.clone();
            unsupported["resolutions"] = json!([]);
            reject(audit, &unsupported);
            let mut conflict = h1.clone();
            for answer in conflict["coverage"].as_array_mut().unwrap() {
                if answer["topic"] == "processing" {
                    answer["resolution"] =
                        json!("同一工时列只表示小时，同时只表示分钟，不进行换算。");
                }
            }
            assert_ne!(conflict, *h1);
            println!(
                "{file} rejected {rejects}, conflicting free text passed checklist structure = {}",
                validate(audit, &conflict).is_ok()
            );
        }
    }

    #[test]
    fn independent_audit_has_complete_and_unique_responses() {
        let checks=TOPICS.map(|topic|json!({"topic":topic,"evidence":format!("样例 {topic}"),"resolution":"按业务答复办理"}));
        let audit = json!({"checks":checks,"counterexamples":["多行对多行会导致重复计算"],"missing":[{"id":"M1","topic":"exceptions","issue":"谁来补正","impact":"业务验收"}]});
        let decision = json!({"coverage":checks,"resolutions":[{"id":"M1","topic":"exceptions","resolution":"由提交人补正","evidence":"第二轮用户答复"}]});
        validate(&audit, &decision).unwrap();
        for i in 0..TOPICS.len() {
            let mut missing = decision.clone();
            missing["coverage"].as_array_mut().unwrap().remove(i);
            assert!(validate(&audit, &missing).is_err());
            let mut incomplete = audit.clone();
            incomplete["checks"].as_array_mut().unwrap().remove(i);
            assert!(validate(&incomplete, &decision).is_err());
        }
        for changes in [
            json!([]),
            json!(["已确认"]),
            json!([decision["resolutions"][0], decision["resolutions"][0]]),
        ] {
            let mut invalid = decision.clone();
            invalid["resolutions"] = changes;
            assert!(validate(&audit, &invalid).is_err());
        }
        for (key, value) in [
            ("id", "M2"),
            ("topic", "delivery"),
            ("resolution", "待定"),
            ("evidence", "   "),
        ] {
            let mut invalid = decision.clone();
            invalid["resolutions"][0][key] = json!(value);
            assert!(validate(&audit, &invalid).is_err());
        }
    }
}
