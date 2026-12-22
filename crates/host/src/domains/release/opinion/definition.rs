//! H1: the design rules of the registry and the independent review by topic.
use super::*;

const TOPICS: [(&str, &str); 6] = [
    ("sources", "来源与材料"),
    ("processing", "处理规则"),
    ("delivery", "交付形态"),
    ("exceptions", "异常与拒绝"),
    ("engineering", "工程与授权"),
    ("validation", "验收与留验"),
];

pub(super) fn judge(
    workspace: &Workspace,
    h: &WorkflowHeaderFacts,
    step: &StepExecution,
    value: &Value,
) -> Result<Findings> {
    let steps = &h.instance.plan.document.steps;
    let mut found = Findings::default();
    if value["verification"]["kind"] == "service" {
        let issues = lifecycle::definition_issues(steps, step, value);
        rules(&mut found, steps, &step.step, &issues);
        if let Some(refusal) =
            crate::services::release::pilot_refusal(workspace, &h.instance.owner_id, value)?
        {
            let author = design_step(steps, &step.step);
            found.block("pilot", "首单试点身份", "failed", &refusal, &author);
        }
    }
    let review = steps
        .iter()
        .find(|s| s.key == step.step)
        .and_then(|def| serde_json::to_value(def).ok())
        .and_then(|def| {
            def["inputs"]["findings"]["source"]["step"]
                .as_str()
                .map(str::to_owned)
        });
    topics(
        &mut found,
        step.inputs.get("findings").unwrap_or(&Value::Null),
        value,
        review.as_deref().unwrap_or(&step.step),
    );
    found.reviewers = review
        .and_then(|key| reviewer(h, &key))
        .into_iter()
        .collect();
    questions(&mut found, value, &step.step);
    Ok(found)
}

/// Where a design defect is fixed: the registry says which onboarding step
/// owns the field.
fn design_step(steps: &[StepDefinition], signing: &str) -> String {
    let rule = super::super::rules::rule_row("S5");
    owner(steps, rule, signing)
}

fn owner(steps: &[StepDefinition], rule: &Value, signing: &str) -> String {
    let named = rule["owner"]
        .as_str()
        .and_then(|owner| owner.split_whitespace().last())
        .unwrap_or_default();
    if steps.iter().any(|s| s.key == named) {
        named.to_owned()
    } else {
        signing.to_owned()
    }
}

pub(super) fn rules(
    found: &mut Findings,
    steps: &[StepDefinition],
    signing: &str,
    issues: &[String],
) {
    let mut total = 0;
    for rule in super::super::rules::group("design") {
        let (id, title) = (
            rule["id"].as_str().unwrap_or_default(),
            rule["title"].as_str().unwrap_or_default(),
        );
        total += 1;
        let broken: Vec<&str> = issues
            .iter()
            .filter(|issue| cited(issue) == Some(id))
            .map(String::as_str)
            .collect();
        if broken.is_empty() {
            found.pass(id, title, "平台设计规则检查通过");
        } else {
            let step = owner(steps, rule, signing);
            found.block(id, title, "failed", &broken.join("；"), &step);
        }
    }
    for issue in issues {
        let known = cited(issue)
            .is_some_and(|id| super::super::rules::group("design").any(|rule| rule["id"] == id));
        if !known {
            found.block(
                cited(issue).unwrap_or("design"),
                "",
                "failed",
                issue,
                signing,
            );
        }
    }
    if found.blocking.is_empty() {
        found
            .reasons
            .push(format!("平台 {total} 条设计规则全部通过"));
    }
}

/// The review by topic. A gap the reviewer stated is settled by the resolution
/// in the signing draft; `coverage::check` in the gate compares both exactly.
pub(super) fn topics(found: &mut Findings, review: &Value, value: &Value, step: &str) {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let (gaps, answers) = (list(&review["missing"]), list(&value["resolutions"]));
    let mut settled = 0;
    for (topic, title) in TOPICS {
        let id = format!("review.{topic}");
        let Some(row) = list(&review["checks"])
            .into_iter()
            .find(|row| row["topic"] == topic)
        else {
            found.block(
                &id,
                title,
                "not_reviewed",
                &format!("独立复核没有给出「{title}」的结论"),
                step,
            );
            continue;
        };
        let mut evidence = vec![row["evidence"].as_str().unwrap_or_default().to_owned()];
        for gap in gaps.iter().filter(|gap| gap["topic"] == topic) {
            let name = gap["id"].as_str().unwrap_or_default();
            if let Some(answer) = answers.iter().find(|a| a["id"] == gap["id"]) {
                settled += 1;
                evidence.push(format!(
                    "缺口 {name}：{}。处置：{}",
                    gap["issue"]
                        .as_str()
                        .unwrap_or_default()
                        .trim_end_matches('。'),
                    answer["resolution"].as_str().unwrap_or_default()
                ));
            }
        }
        found.row(&id, title, "passed", evidence);
    }
    found.reasons.push(if gaps.is_empty() {
        "独立复核六个主题均有结论，没有提出缺口".into()
    } else {
        format!("独立复核提出 {} 项缺口，{settled} 项已处置", gaps.len())
    });
}

/// Business questions nobody but the requester can settle.
pub(super) fn questions(found: &mut Findings, value: &Value, step: &str) {
    let open = value["open"].as_array().cloned().unwrap_or_default();
    for item in &open {
        let text = item
            .as_str()
            .or_else(|| {
                ["question", "issue", "topic", "text"]
                    .iter()
                    .find_map(|key| item[*key].as_str())
            })
            .map_or_else(|| item.to_string(), str::to_owned);
        found.questions.push(text);
    }
    if open.is_empty() && value["complete"] != true {
        found.block(
            "complete",
            "需求完整",
            "failed",
            "签署稿没有标明需求已完整，也没有列出未决事项",
            step,
        );
    }
}
