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

// The frozen step declares the required sections. Only evaluate the graph
// selected by that step, never a rule supplied by the output itself.
fn decision_map(rule: &str, draft: &Value, decision: &Value) -> Result<()> {
    let (field, groups) = rule
        .split_once(':')
        .ok_or_else(|| err("invalid_params", "复核表缺少分组声明"))?;
    let (groups, declaration) = groups.split_once(':').unwrap_or((groups, "null"));
    let policy: Value =
        serde_json::from_str(declaration).map_err(|_| err("invalid_params", "定义引用规则无效"))?;
    let plan = &decision[field];
    require(
        !plan.is_null() && &draft[field] == plan,
        "签署内容与独立复核的草案不一致，请更新草案并重新复核",
    )?;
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
        for field in ["owner", "title", "acceptance", "evidence"] {
            detail(item, field)?;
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

