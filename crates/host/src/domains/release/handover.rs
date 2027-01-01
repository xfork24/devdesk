//! The last step: what H2 left open and what the first order did differently
//! gets an answer here. With neither, the Host already compared everything the
//! step is judged by, so it gives the verdict itself and no agent runs.
use super::rules::Rule;
use super::*;
use devdesk_core::extension_runtime::WorkflowResources;
use devdesk_domain::StepDefinition;
use std::collections::BTreeSet;

pub(super) const TAG: &str = "release-handover:verified";
/// The step's report answers every open item by id. A plan frozen without the
/// tag has no field for them and keeps its behaviour.
const ANSWERS: &str = "release-handover:open-items";
/// Collected and rediscovered, but not answered as signed: waits for the review.
pub(super) const REVIEW: &str = "awaiting_review";

const ADVICE: &str = "这是研发产品岗的建议，不在已签验收标准内，H2 决定人已接受它未核实。凭据能说明就写结论；说明不了时，conclusion 写“保留为已知事项”，evidence 写核对过什么、缺什么，不影响 passed。有反证才向主管报告";

fn step(steps: &[StepDefinition]) -> Option<&StepDefinition> {
    steps.iter().find(|s| s.tags.iter().any(|t| t == TAG))
}

/// Whether the hand-over of this plan answers the open items.
pub(super) fn answers(steps: &[StepDefinition]) -> bool {
    step(steps).is_some_and(|s| s.tags.iter().any(|t| t == ANSWERS))
}

/// The statements the examiner could not see proved at H2 and the one who
/// decided accepted so: which, what was missing, and the step that closes it.
pub(super) fn unreviewed(
    steps: &[StepDefinition],
    candidate: &Value,
    report: &Value,
) -> Vec<Value> {
    let stated = |id: &Value| {
        candidate["evidence"]["open"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["id"] == *id)
            .map_or(Value::Null, |item| item["text"].clone())
    };
    report["opinions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|opinion| opinion["verdict"] == "not_reviewed")
        .map(|opinion| {
            let mut item = json!({"id":opinion["id"],"text":stated(&opinion["id"]),
                "evidence":opinion["evidence"],"checked_by":step(steps).map(|s| &s.key)});
            if let Some(check) = opinion["defer"]["first_order_check"].as_str() {
                item["first_order_check"] = json!(check);
            }
            // The implementing side's advice is no signed criterion, and this step may have
            // no evidence about it at all.
            if opinion["id"]
                .as_str()
                .is_some_and(super::opinion::delivery::is_advice)
            {
                item["closing"] = json!(ADVICE);
            }
            item
        })
        .collect()
}

/// The answers of the first order that are not the signed ones. A person may
/// answer differently and reach the signed result; someone has to say it is right.
pub(super) fn differences(first: &Value) -> Vec<Value> {
    first["answers"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, answer)| answer["equal_to_signed"] != true)
        .map(|(i, answer)| {
            json!({"id":format!("first_answer:{}", i + 1),
                "role":answer["role"],"action":answer["action"],"given":answer["given"] != false})
        })
        .collect()
}

/// Where a rediscovered first order goes. Other projects stay closed until
/// someone says that answers which differ from the signed ones were right.
pub(super) fn after_discovery(h: &WorkflowHeaderFacts, first: &Value) -> &'static str {
    if answers(&h.instance.plan.document.steps) && !differences(first).is_empty() {
        REVIEW
    } else {
        "handed_over"
    }
}

/// What the report has to answer, by id, as the release status lists it.
fn open(view: &Value) -> BTreeSet<&str> {
    [
        &view["acceptance"]["accepted_open"],
        &view["first"]["differences"],
    ]
    .into_iter()
    .filter_map(Value::as_array)
    .flatten()
    .filter_map(|item| item["id"].as_str())
    .collect()
}

/// E12. One conclusion with its basis for every open item, and for nothing else.
fn check(view: &Value, report: &Value) -> Result<()> {
    let wanted = open(view);
    let rows = report["resolved"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let named: BTreeSet<&str> = rows.iter().filter_map(|row| row["id"].as_str()).collect();
    let list = |ids: Vec<&&str>| match ids.is_empty() {
        true => "无".to_owned(),
        false => ids.into_iter().copied().collect::<Vec<_>>().join("、"),
    };
    Rule::E12.require(
        named == wanted && rows.len() == wanted.len(),
        format!(
            "resolved 须对每个未核实项和答复差异各写一条。缺少：{}；多余：{}",
            list(wanted.difference(&named).collect()),
            list(named.difference(&wanted).collect()),
        ),
    )?;
    for row in rows {
        let filled = |key: &str| row[key].as_str().is_some_and(|s| !s.trim().is_empty());
        Rule::E12.require(
            filled("conclusion") && filled("evidence"),
            format!("{} 缺少结论 conclusion 或依据 evidence", row["id"]),
        )?;
    }
    Ok(())
}

/// Why a step that led to the release cannot be redone, or `None`. The signed
/// definition binds the package the change started from. Once this flow's own
/// package runs, a new delegation or build is refused, and sending the work
/// back would only void what was delivered.
pub(in crate::domains) fn closed(
    engine: &Engine,
    resources: &WorkflowResources,
) -> Result<Option<String>> {
    let document = &resources.instance.plan.document;
    let publishes = |step: &StepDefinition| {
        matches!(&step.executor, devdesk_domain::StepExecutor::Tool { tool_ref, .. }
            if tool_ref == "builtin-tool-package-release:1")
    };
    let target = BTreeSet::from([resources.execution.step.clone()]);
    let voided = document.impacted_nodes(&target);
    if !document
        .steps
        .iter()
        .any(|step| publishes(step) && voided.contains(&step.key))
    {
        return Ok(None);
    }
    let root = &resources.instance.root_instance_id;
    let live = decisions::jobs(engine)?.into_iter().any(|row| {
        row.value["root"] == json!(root)
            && row.value["epoch"].is_u64()
            && !matches!(
                row.value["state"].as_str(),
                Some("rolling_back" | "rolled_back")
            )
    });
    Ok(live.then(|| {
        "本流程的新版本已经上线，上线前的步骤不能再退回：签署稿绑定的是修改前的包，新的委托和构建都会被拒绝，已完成的上线记录也会作废。缺依据时在交接步骤补充后重做复核；要再改内容，请另提修改申请；要撤下新版本，请先回退发布".to_owned()
    }))
}

fn header(resources: &WorkflowResources) -> WorkflowHeaderFacts {
    WorkflowHeaderFacts {
        record: resources.record.clone(),
        instance: resources.instance.clone(),
        header: resources.header.clone(),
    }
}

/// Whether this is the hand-over step of a plan that answers open items.
pub(in crate::domains) fn answering(resources: &WorkflowResources) -> bool {
    step(&resources.instance.plan.document.steps)
        .is_some_and(|s| s.key == resources.execution.step && s.tags.iter().any(|t| t == ANSWERS))
}

/// The same check when the report is delivered, so the agent can still complete it.
pub(in crate::domains) fn check_report(
    engine: &Engine,
    resources: &WorkflowResources,
    report: &Value,
) -> Result<()> {
    let view = controller_status(engine, &header(resources))?
        .ok_or_else(|| err("blocked", "尚未取得发布回执"))?;
    check(&view, report)
}

/// The conclusion of the step when nothing is left to a person: every listed
/// piece of evidence is there and there is no open item and no difference.
pub(in crate::domains) fn verdict(
    engine: &Engine,
    resources: &WorkflowResources,
) -> Result<Option<Value>> {
    let h = header(resources);
    if !answering(resources) || !lifecycle::managed(&h) {
        return Ok(None);
    }
    let Some(view) = controller_status(engine, &h)? else {
        return Ok(None);
    };
    let (found, ..) = dispatch::handover(engine, &h)?;
    Ok(conclude(&view, &found))
}

/// `None` while a person or an agent still has something to say.
fn conclude(view: &Value, found: &evidence::Assessment) -> Option<Value> {
    let accepted = view["acceptance"]["accepted_open"].is_array();
    if view["state"] != "handed_over"
        || !accepted
        || !found.gaps.is_empty()
        || !open(view).is_empty()
    {
        return None;
    }
    let checks: Vec<String> = found
        .receipts
        .iter()
        .map(|row| {
            format!(
                "{}：{}，平台已核对",
                row["id"].as_str().unwrap_or_default(),
                row["title"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    let summary = "平台核对了发布、首单、取件、目录发现和已签 H2，没有未核实项，首单答复与签署一致";
    Some(json!({"summary":summary,"outputs":{"result":{
        "summary":summary,"passed":true,"checks":checks,"release_id":view["release_id"],
        "execution_id":view["first"]["root"],"sha256":view["first"]["sha256"],"resolved":[]}}}))
}

/// Whether the review a stopped job waits for is there.
pub(super) fn settled(engine: &Engine, h: &WorkflowHeaderFacts) -> Result<bool> {
    let done = step(&h.instance.plan.document.steps).is_some_and(|s| {
        h.instance
            .steps
            .iter()
            .any(|e| e.step == s.key && e.status == StepExecutionStatus::Completed)
    });
    if !done {
        return Ok(false);
    }
    let view = controller_status(engine, h)?.ok_or_else(|| storage("缺少发布状态"))?;
    reviewed(engine, h, &view).map(|()| true)
}

/// The completed review of exactly this release and first order.
pub(super) fn reviewed(engine: &Engine, root: &WorkflowHeaderFacts, view: &Value) -> Result<()> {
    let steps = &root.instance.plan.document.steps;
    let review = root
        .instance
        .steps
        .iter()
        .find(|s| {
            s.status == StepExecutionStatus::Completed
                && step(steps).is_some_and(|review| review.key == s.step)
        })
        .ok_or_else(|| err("blocked", "独立验收岗尚未核实首单"))?;
    let output = review
        .outputs
        .get("result")
        .ok_or_else(|| err("blocked", "缺少首单复核"))?;
    let doc = restored(engine, &one(engine.store.as_ref(), "governance", output)?)?;
    let result = &doc.data["value"];
    require(
        doc.immutable
            && doc.data["execution_id"] == review.id
            && result["passed"] == true
            && result["release_id"] == view["release_id"]
            && result["execution_id"] == view["first"]["root"]
            && result["sha256"] == view["first"]["sha256"],
        "首单独立复核与实际交接凭证不符",
    )?;
    if answers(steps) {
        check(view, result)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "handover_tests.rs"]
mod tests;
