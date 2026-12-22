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
    let mut duplicates = BTreeSet::new();
    for row in rows(doc, field)? {
        let name = topic(row)?;
        if !remaining.remove(name) {
            duplicates.insert(name);
        }
        detail(row, "evidence")?;
        if resolution {
            detail(row, "resolution")?;
        }
    }
    if !duplicates.is_empty() {
        let repeated = duplicates.into_iter().collect::<Vec<_>>().join("、");
        let missing = remaining.into_iter().collect::<Vec<_>>().join("、");
        let gap = if missing.is_empty() {
            String::new()
        } else {
            format!("，缺少复核项 {missing}")
        };
        return Err(err(
            "invalid_params",
            format!("{field} 重复记录了 {repeated}{gap}。请按实际证据核对分类，六个主题各一次。"),
        ));
    }
    require(
        remaining.is_empty(),
        format!(
            "{field} 缺少复核项 {}",
            remaining.into_iter().collect::<Vec<_>>().join("、")
        ),
    )
}

pub(super) fn review(audit: &Value) -> Result<BTreeMap<&str, &str>> {
    checklist(audit, "checks", false).map_err(|mut error| {
        error.message = format!(
            "独立复核产物 findings.checks 校验失败，须由复核步骤修正原表。{}",
            error.message
        );
        error
    })?;
    let examples = rows(audit, "counterexamples")?;
    require(
        !examples.is_empty()
            && examples
                .iter()
                .all(|x| x.as_str().is_some_and(|s| !s.trim().is_empty())),
        "请补齐独立反例",
    )?;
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
    topic_verdicts(audit, &missing)?;
    Ok(missing)
}

/// A review type that states a verdict per topic (frozen older reviews do
/// not): a topic that failed or was not reviewed names its gap, and a passed
/// topic has none.
fn topic_verdicts(audit: &Value, missing: &BTreeMap<&str, &str>) -> Result<()> {
    let gaps: BTreeSet<&str> = missing.values().copied().collect();
    for row in rows(audit, "checks")? {
        let Some(verdict) = row.get("verdict") else {
            continue;
        };
        let name = topic(row)?;
        let holds = match verdict.as_str() {
            Some("passed") => !gaps.contains(name),
            Some("failed" | "not_reviewed") => gaps.contains(name),
            _ => false,
        };
        rules::Rule::E6.require(
            holds,
            format!(
                "findings.checks 中 {name} 的 verdict 与 missing 不符。passed 表示该主题没有缺口，failed 和 not_reviewed 必须在 missing 里写出该主题的缺口"
            ),
        )?;
    }
    Ok(())
}

pub(super) fn validate(audit: &Value, decision: &Value) -> Result<()> {
    let mut missing = review(audit)?;
    checklist(decision, "coverage", true)?;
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

// The frozen step declares the required sections. Only evaluate the graph
// selected by that step, never a rule supplied by the output itself.
fn decision_map(rule: &str, draft: &Value, decision: &Value) -> Result<()> {
    let field = rule
        .split_once(':')
        .ok_or_else(|| err("invalid_params", "复核表缺少分组声明"))?
        .0;
    let plan = &decision[field];
    require(
        !plan.is_null() && &draft[field] == plan,
        "签署内容与独立复核的草案不一致，请更新草案并重新复核",
    )?;
    mapped(rule, decision)
}

/// The rules of one frozen `decision-map:` tag over a document, without the
/// comparison to the reviewed draft. `spec.lint` runs the same rules on a
/// draft or definition before it is submitted, so the producer sees the
/// refusal the H1 gate would give.
pub(super) fn mapped(rule: &str, document: &Value) -> Result<()> {
    let (field, groups) = rule
        .split_once(':')
        .ok_or_else(|| err("invalid_params", "复核表缺少分组声明"))?;
    let (groups, declaration) = groups.split_once(':').unwrap_or((groups, "null"));
    let policy: Value =
        serde_json::from_str(declaration).map_err(|_| err("invalid_params", "定义引用规则无效"))?;
    let plan = &document[field];
    require(!plan.is_null(), format!("缺少 {field}"))?;
    detail(plan, "domain")?;
    require(
        plan["revision"].as_u64().is_some_and(|n| n > 0),
        "定义修订无效",
    )?;
    let mut missing: BTreeSet<_> = groups.split(',').collect();
    let mut ids = BTreeMap::new();
    let mut active = BTreeSet::new();
    let mut inbound = BTreeSet::new();
    for item in rows(plan, "items")? {
        let id = detail(item, "id")?;
        let (group, key) = id
            .split_once('.')
            .ok_or_else(|| err("invalid_params", format!("定义编号无效 {id}")))?;
        require(
            groups.split(',').any(|g| g == group)
                && !key.is_empty()
                && key.bytes().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_')
                }),
            format!("定义编号无效 {id}"),
        )?;
        missing.remove(group);
        for key in ["owner", "title", "acceptance", "evidence"] {
            detail(item, key).map_err(|_| err("invalid_params",
                format!("请补齐 {field}.items 中 {id} 的 {key}，每一项都须有非占位的 owner、title、acceptance 和 evidence")))?;
        }
        let method = detail(item, "method")?;
        require(method != "open", format!("{id} 仍需澄清"))?;
        if method != "na" {
            active.insert(group);
            for target in rows(item, "links")?.iter().filter_map(Value::as_str) {
                inbound.insert((target, group));
            }
        }
        let refs = rows(item, "refs")?;
        require(
            method != "reference" || !refs.is_empty(),
            format!("{id} 未指定引用"),
        )?;
        require(ids.insert(id, method).is_none(), format!("重复定义 {id}"))?;
        for field in ["links", "refs"] {
            let mut seen = BTreeSet::new();
            for v in rows(item, field)? {
                require(
                    v.as_str()
                        .is_some_and(|s| !s.trim().is_empty() && seen.insert(s))
                        && method != "na",
                    format!("{id} 无效或重复 {field}"),
                )?;
            }
        }
    }
    require(missing.is_empty(), format!("缺少定义 {missing:?}"))?;
    if !policy.is_null() && plan["mode"] == policy["mode"] {
        for group in rows(&policy, "required")?.iter().filter_map(Value::as_str) {
            require(active.contains(group), format!("缺少适用的定义 {group}"))?;
        }
        for item in rows(plan, "items")? {
            if item["method"] == "na" {
                continue;
            }
            let id = detail(item, "id")?;
            let group = id.split('.').next().unwrap_or_default();
            for needed in policy["links"][group]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                require(
                    rows(item, "links")?
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|target| target.split('.').next() == Some(needed)),
                    format!("{id} 需要关联 {needed}"),
                )?;
            }
            if let Some(source) = policy["inbound"][group].as_str() {
                require(
                    inbound.contains(&(id, source)),
                    format!(
                        "{id} 缺少 {source} 绑定（须在 {source} 条目的 links 中引用 {id}，无多岗位团队的轻量服务请改用 mode=light）"
                    ),
                )?;
            }
        }
    }
    for item in rows(plan, "items")? {
        let id = detail(item, "id")?;
        for link in rows(item, "links")? {
            let target = link.as_str().unwrap_or_default();
            require(
                id != target && ids.get(target).is_some_and(|m| *m != "na"),
                format!("{id} 引用无效 {target}"),
            )?;
        }
    }
    Ok(())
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
    for rule in h
        .instance
        .plan
        .document
        .steps
        .iter()
        .filter(|s| s.key == step.step)
        .flat_map(|s| {
            s.tags
                .iter()
                .filter_map(|t| t.strip_prefix("decision-map:"))
        })
    {
        let draft = step
            .inputs
            .get("draft")
            .ok_or_else(|| err("invalid_params", "缺少独立复核的草案"))?;
        require(
            reviewer.inputs.get("draft") == Some(draft),
            "独立复核与签署引用了不同草案",
        )?;
        decision_map(rule, draft, decision)?;
    }
    validate(findings, decision)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frozen_review_map_rejects_stale_unresolved_or_broken_graphs() {
        let item = serde_json::json!({"id":"a.task","title":"任务","owner":"负责人","method":"domain","evidence":"样例","acceptance":"测试","links":["b.test"],"refs":[]});
        let mut other = item.clone();
        other["id"] = serde_json::json!("b.test");
        other["links"] = serde_json::json!([]);
        let doc = serde_json::json!({"map":{"domain":"example","revision":1,"items":[item,other]}});
        let rule = "map:a,b";
        decision_map(rule, &doc, &doc).unwrap();
        let mut team = doc.clone();
        team["map"]["mode"] = serde_json::json!("team");
        decision_map(
            r#"map:a,b:{"mode":"team","required":["b"],"links":{"a":["b"]},"inbound":{"b":"a"}}"#,
            &team,
            &team,
        )
        .unwrap();
        assert!(
            decision_map(
                r#"map:a,b:{"mode":"team","required":["b"],"links":{"b":["a"]}}"#,
                &team,
                &team
            )
            .is_err()
        );
        assert!(decision_map("map:a,b,c", &doc, &doc).is_err());
        for (key, bad) in [
            ("id", serde_json::json!("b.test")),
            ("links", serde_json::json!(["c.test"])),
            ("method", serde_json::json!("open")),
            ("owner", serde_json::json!("待定")),
        ] {
            let mut next = doc.clone();
            next["map"]["items"][0][key] = bad;
            assert!(decision_map(rule, &next, &next).is_err());
        }
        let mut stale = doc.clone();
        stale["map"]["revision"] = serde_json::json!(2);
        assert!(decision_map(rule, &stale, &doc).is_err());
    }
    // spec.lint runs `mapped` on a draft alone, so the producer sees the
    // refusal the H1 gate gives: here a reused item that names no capability.
    #[test]
    fn mapped_reports_gate_rules_without_a_reviewed_draft() {
        let item = serde_json::json!({"id":"a.input","title":"输入","owner":"负责人","method":"reference","evidence":"样例","acceptance":"测试","links":[],"refs":["platform.upload"]});
        let mut doc = serde_json::json!({"map":{"domain":"example","revision":1,"items":[item]}});
        mapped("map:a", &doc).unwrap();
        let mut incomplete = doc.clone();
        incomplete["map"]["items"][0]["title"] = Value::Null;
        let problem = mapped("map:a", &incomplete).unwrap_err().message;
        assert!(
            problem.contains("map.items 中 a.input 的 title"),
            "{problem}"
        );
        doc["map"]["items"][0]["refs"] = serde_json::json!([]);
        let message = mapped("map:a", &doc).unwrap_err().message;
        assert!(message.contains("a.input 未指定引用"), "{message}");
        assert!(mapped("map:a", &serde_json::json!({})).is_err());
    }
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
    fn a_topic_verdict_agrees_with_the_gaps_the_review_states() {
        let mut audit = json!({"checks":TOPICS.map(|topic|json!({"topic":topic,"evidence":"样例","verdict":"passed"})),
            "counterexamples":["空清单"],"missing":[]});
        review(&audit).unwrap();
        for verdict in ["failed", "not_reviewed"] {
            audit["checks"][2]["verdict"] = json!(verdict);
            audit["missing"] = json!([]);
            let refused = review(&audit).unwrap_err().message;
            assert!(
                refused.starts_with("[E6]") && refused.contains("delivery"),
                "{refused}"
            );
            audit["missing"] =
                json!([{"id":"M1","topic":"delivery","issue":"未写取件方式","impact":"无法验收"}]);
            review(&audit).unwrap();
        }
        audit["checks"][2]["verdict"] = json!("passed");
        assert!(review(&audit).is_err());
    }

    #[test]
    fn independent_audit_has_complete_and_unique_responses() {
        let checks=TOPICS.map(|topic|json!({"topic":topic,"evidence":format!("样例 {topic}"),"resolution":"按业务答复办理"}));
        let audit = json!({"checks":checks,"counterexamples":["多行对多行会导致重复计算"],"missing":[{"id":"M1","topic":"exceptions","issue":"谁来补正","impact":"业务验收"}]});
        let decision = json!({"coverage":checks,"resolutions":[{"id":"M1","topic":"exceptions","resolution":"由提交人补正","evidence":"第二轮用户答复"}]});
        validate(&audit, &decision).unwrap();
        let mut repeated = audit.clone();
        repeated["checks"][1]["topic"] = json!("delivery");
        let message = review(&repeated).unwrap_err().message;
        assert!(
            message.contains("重复记录了 delivery") && message.contains("缺少复核项 processing")
        );
        assert_eq!(validate(&repeated, &decision).unwrap_err().message, message);
        let mut reordered = audit.clone();
        reordered["checks"].as_array_mut().unwrap().reverse();
        review(&reordered).unwrap();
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
