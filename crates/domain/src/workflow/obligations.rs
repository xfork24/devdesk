//! Obligations a base workflow places on a free-form agent-auto plan, judged by outcome.
//!
//! The kernel knows no "review" or "test". An obligation is whatever the base workflow
//! already guards: each conjunct of a step's `completion` rule and each review policy. A plan
//! may use any number of nodes in any shape, but when it produces the guarded work it must
//! also carry the counterpart the guard names, or explicitly waive the obligation with a
//! reason. A waiver is never silent: the guarded steps require human confirmation and the
//! reason travels with them.
use crate::*;
use std::collections::{BTreeMap, BTreeSet};

const COMPLETION_FIELDS: [&str; 5] = ["step", "first", "second", "author", "reviewer"];
const REVIEW_FIELDS: [&str; 2] = ["review_step", "step"];
const REWORK_FIELDS: [&str; 1] = ["entry_step"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObligationWaiver {
    pub obligation: String,
    pub reason: String,
}

/// An obligation as shown to the planner before it submits a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Obligation {
    pub id: String,
    pub summary: String,
    /// Base step key -> delivery type a plan node must produce to stand in for it.
    pub steps: BTreeMap<String, Id>,
}

#[derive(Debug, Default)]
pub(crate) struct Resolved {
    pub completions: BTreeMap<String, CompletionRule>,
    pub rework_policies: BTreeMap<String, ReworkPolicy>,
    pub review_policies: BTreeMap<String, ReviewPolicy>,
    pub waived: Vec<Waived>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Waived {
    pub id: String,
    pub reason: String,
    /// Composed step keys the waiver weakens; they require human confirmation.
    pub steps: Vec<String>,
}

#[derive(Debug)]
struct Unmet {
    id: String,
    why: String,
    steps: Vec<String>,
}

fn collect_step_keys(value: &Value, fields: &[&str], found: &mut BTreeSet<String>) {
    match value {
        Value::Object(object) => {
            for (key, child) in object {
                match child.as_str() {
                    Some(step) if fields.contains(&key.as_str()) => {
                        found.insert(step.to_owned());
                    }
                    _ => collect_step_keys(child, fields, found),
                }
            }
        }
        Value::Array(items) => items
            .iter()
            .for_each(|item| collect_step_keys(item, fields, found)),
        _ => {}
    }
}

fn step_keys<T: Serialize>(rule: &T, fields: &[&str]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    if let Ok(value) = serde_json::to_value(rule) {
        collect_step_keys(&value, fields, &mut found);
    }
    found
}

fn conjuncts(rule: &CompletionRule) -> Vec<&CompletionRule> {
    match rule {
        CompletionRule::Always => Vec::new(),
        CompletionRule::All { rules } => rules.iter().flat_map(conjuncts).collect(),
        other => vec![other],
    }
}

fn summarize(rule: &CompletionRule) -> String {
    match rule {
        CompletionRule::Independent { author, reviewer } => {
            format!("{author} 与 {reviewer} 须由不同身份完成")
        }
        CompletionRule::Before { first, second } => format!("{first} 须先于 {second} 完成"),
        CompletionRule::Approved { step } => format!("{step} 须经人工批准"),
        CompletionRule::Outcome { step, outcome } => format!("{step} 的结果须为 {outcome}"),
        other => {
            let keys = step_keys(other, &COMPLETION_FIELDS);
            format!(
                "{} 的产出须满足基础流程的校验规则",
                keys.into_iter().collect::<Vec<_>>().join("、")
            )
        }
    }
}

fn independent_pairs(rule: &CompletionRule, pairs: &mut Vec<(String, String)>) {
    match rule {
        CompletionRule::Independent { author, reviewer } => {
            pairs.push((author.clone(), reviewer.clone()))
        }
        CompletionRule::All { rules } | CompletionRule::Any { rules } => {
            rules.iter().for_each(|rule| independent_pairs(rule, pairs))
        }
        _ => {}
    }
}

/// Every base step the obligation names must be mappable to a delivery type; a base step
/// that shares its delivery type with another cannot be matched by outcome and is not enforced.
fn enforceable(refs: &BTreeSet<String>, contract: &ComposeContract) -> bool {
    refs.iter()
        .all(|key| contract.base_step_deliveries.contains_key(key))
}

fn owner_label<'a>(contract: &'a ComposeContract, delivery: &'a str) -> &'a str {
    contract
        .base_step_deliveries
        .iter()
        .find(|(_, d)| d.as_str() == delivery)
        .map_or(delivery, |(key, _)| key.as_str())
}

fn owner_steps(contract: &ComposeContract, delivery: &str) -> BTreeSet<String> {
    contract
        .base_step_deliveries
        .iter()
        .filter(|(_, d)| d.as_str() == delivery)
        .map(|(key, _)| key.clone())
        .collect()
}

fn deliveries_of(contract: &ComposeContract, refs: &BTreeSet<String>) -> BTreeMap<String, Id> {
    refs.iter()
        .filter_map(|key| Some((key.clone(), contract.base_step_deliveries.get(key)?.clone())))
        .collect()
}

/// A plan may leave out a step a rejection could start from. The rework policy's own entry
/// then applies, so such a step is not an obligation.
fn without_entries(policy: &ReviewPolicy) -> ReviewPolicy {
    ReviewPolicy {
        rework_from: vec![],
        ..policy.clone()
    }
}

fn remap_review(policy: &ReviewPolicy, key_map: &BTreeMap<String, String>) -> Option<ReviewPolicy> {
    Some(ReviewPolicy {
        rework_from: policy
            .rework_from
            .iter()
            .filter_map(|entry| remap_policy(entry, &REVIEW_FIELDS, key_map))
            .collect(),
        ..remap_policy(&without_entries(policy), &REVIEW_FIELDS, key_map)?
    })
}

fn review_refs(contract: &ComposeContract, policy: &ReviewPolicy) -> BTreeSet<String> {
    let mut refs = step_keys(&without_entries(policy), &REVIEW_FIELDS);
    if let Some(rework) = contract.rework_policies.get(&policy.rework_policy) {
        refs.extend(step_keys(rework, &REWORK_FIELDS));
    }
    refs
}

/// Every enforceable obligation of the base workflow, for the planner to read up front.
pub fn obligations(contract: &ComposeContract) -> Vec<Obligation> {
    let mut found = Vec::new();
    for (delivery, profile) in &contract.step_profiles {
        let Some(rule) = &profile.completion else {
            continue;
        };
        let owner = owner_label(contract, delivery);
        for (index, part) in conjuncts(rule).into_iter().enumerate() {
            let mut refs = step_keys(part, &COMPLETION_FIELDS);
            refs.extend(owner_steps(contract, delivery));
            if enforceable(&refs, contract) {
                found.push(Obligation {
                    id: format!("completion:{owner}#{index}"),
                    summary: summarize(part),
                    steps: deliveries_of(contract, &refs),
                });
            }
        }
    }
    for (name, policy) in &contract.review_policies {
        let refs = review_refs(contract, policy);
        if enforceable(&refs, contract) {
            let entry = contract
                .rework_policies
                .get(&policy.rework_policy)
                .map_or("上游步骤", |r| r.entry_step.as_str());
            found.push(Obligation {
                id: format!("review:{name}"),
                summary: format!("{} 须审核其产出，驳回后返工 {entry}", policy.review_step),
                steps: deliveries_of(contract, &refs),
            });
        }
    }
    found.sort_by(|a, b| a.id.cmp(&b.id));
    found
}

fn missing(refs: &BTreeSet<String>, key_map: &BTreeMap<String, String>) -> Vec<String> {
    refs.iter()
        .filter(|key| !key_map.contains_key(*key))
        .cloned()
        .collect()
}

/// Carries the base workflow's guards onto the composed plan. Guards whose counterpart the
/// plan omitted are reported as unmet unless waived; guards that do not touch the plan at all
/// are dropped as before.
pub(crate) fn resolve(
    contract: &ComposeContract,
    key_map: &BTreeMap<String, String>,
    by_delivery: &BTreeMap<String, String>,
    agent_roles: &BTreeMap<String, Id>,
    waivers: &[ObligationWaiver],
) -> Result<Resolved> {
    let mut resolved = Resolved::default();
    let mut unmet: Vec<Unmet> = Vec::new();

    for (delivery, profile) in &contract.step_profiles {
        let (Some(rule), Some(owner_step)) = (&profile.completion, by_delivery.get(delivery))
        else {
            continue;
        };
        let owner = owner_label(contract, delivery);
        let mut kept = Vec::new();
        for (index, part) in conjuncts(rule).into_iter().enumerate() {
            let mut refs = step_keys(part, &COMPLETION_FIELDS);
            refs.extend(owner_steps(contract, delivery));
            if !enforceable(&refs, contract) {
                continue;
            }
            let id = format!("completion:{owner}#{index}");
            let Some(mapped) = remap_policy(part, &COMPLETION_FIELDS, key_map) else {
                unmet.push(Unmet {
                    id,
                    why: format!(
                        "{}；计划缺少对应交付 {:?}",
                        summarize(part),
                        missing(&refs, key_map)
                    ),
                    steps: vec![owner_step.clone()],
                });
                continue;
            };
            let mut pairs = Vec::new();
            independent_pairs(&mapped, &mut pairs);
            let shared = pairs.iter().find(|(a, b)| {
                agent_roles
                    .get(a)
                    .zip(agent_roles.get(b))
                    .is_some_and(|(x, y)| x == y)
            });
            if let Some((a, b)) = shared {
                unmet.push(Unmet {
                    id,
                    why: format!("{}；节点 {a} 与 {b} 由同一角色担任", summarize(part)),
                    steps: vec![owner_step.clone()],
                });
                continue;
            }
            kept.push(mapped);
        }
        match kept.len() {
            0 => {}
            1 => {
                resolved
                    .completions
                    .insert(delivery.clone(), kept.remove(0));
            }
            _ => {
                resolved
                    .completions
                    .insert(delivery.clone(), CompletionRule::All { rules: kept });
            }
        }
    }

    resolved.rework_policies = contract
        .rework_policies
        .iter()
        .filter_map(|(name, p)| {
            let mut mapped = remap_policy(p, &REWORK_FIELDS, key_map)?;
            mapped.repair_steps = p
                .repair_steps
                .iter()
                .filter_map(|key| key_map.get(key).cloned())
                .collect();
            Some((name.clone(), mapped))
        })
        .collect();
    for (name, policy) in &contract.review_policies {
        let kept = resolved
            .rework_policies
            .contains_key(&policy.rework_policy)
            .then(|| remap_review(policy, key_map))
            .flatten();
        if let Some(mapped) = kept {
            resolved.review_policies.insert(name.clone(), mapped);
            continue;
        }
        let refs = review_refs(contract, policy);
        if enforceable(&refs, contract) && refs.iter().any(|k| key_map.contains_key(k)) {
            unmet.push(Unmet {
                id: format!("review:{name}"),
                why: format!(
                    "{} 须审核其产出并可返工；计划缺少对应交付 {:?}",
                    policy.review_step,
                    missing(&refs, key_map)
                ),
                steps: refs
                    .iter()
                    .filter_map(|k| key_map.get(k).cloned())
                    .collect(),
            });
        }
    }

    let mut waived = BTreeMap::new();
    for waiver in waivers {
        let reason = waiver.reason.trim();
        require(
            !reason.is_empty(),
            format!("豁免 {} 需要理由", waiver.obligation),
        )?;
        require(
            unmet.iter().any(|u| u.id == waiver.obligation),
            format!("豁免的义务 {} 不存在或计划已满足", waiver.obligation),
        )?;
        require(
            waived.insert(waiver.obligation.as_str(), reason).is_none(),
            format!("义务 {} 重复豁免", waiver.obligation),
        )?;
    }
    let outstanding: Vec<_> = unmet
        .iter()
        .filter(|u| !waived.contains_key(u.id.as_str()))
        .map(|u| format!("{}（{}）", u.id, u.why))
        .collect();
    require(
        outstanding.is_empty(),
        format!(
            "计划未满足基础流程的义务：{}。请补齐对应节点，或在 waivers 中以 {{\"obligation\":\"<id>\",\"reason\":\"<理由>\"}} 声明豁免（被豁免的步骤需要人工确认）",
            outstanding.join("；")
        ),
    )?;
    resolved.waived = unmet
        .into_iter()
        .filter_map(|u| {
            let reason = (*waived.get(u.id.as_str())?).to_owned();
            Some(Waived {
                id: u.id,
                reason,
                steps: u.steps,
            })
        })
        .collect();
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    type Maps = (
        BTreeMap<String, String>,
        BTreeMap<String, String>,
        BTreeMap<String, Id>,
    );

    fn independent(author: &str, reviewer: &str) -> CompletionRule {
        CompletionRule::Independent {
            author: author.into(),
            reviewer: reviewer.into(),
        }
    }

    /// Base: `build` and `check` feed `final`, whose guard requires `check` to be independent
    /// of `build` (guards sit on the step that follows the steps they name).
    fn contract() -> ComposeContract {
        let mut contract = ComposeContract::default();
        for (key, delivery) in [
            ("build", "d.build:1"),
            ("check", "d.check:1"),
            ("final", "d.final:1"),
        ] {
            contract
                .base_step_deliveries
                .insert(key.into(), delivery.into());
        }
        contract.step_profiles.insert(
            "d.final:1".into(),
            StepProfile {
                completion: Some(CompletionRule::All {
                    rules: vec![independent("build", "check")],
                }),
                ..StepProfile::default()
            },
        );
        contract
    }

    /// `(composed key, delivery produced, agent role)` per node.
    fn maps(nodes: &[(&str, &str, Option<&str>)]) -> Maps {
        let by_delivery: BTreeMap<String, String> = nodes
            .iter()
            .map(|(key, delivery, _)| ((*delivery).to_owned(), (*key).to_owned()))
            .collect();
        let key_map = contract()
            .base_step_deliveries
            .iter()
            .filter_map(|(base, d)| Some((base.clone(), by_delivery.get(d)?.clone())))
            .collect();
        let roles = nodes
            .iter()
            .filter_map(|(key, _, role)| Some(((*key).to_owned(), (*role)?.to_owned())))
            .collect();
        (key_map, by_delivery, roles)
    }

    fn waive(id: &str, reason: &str) -> ObligationWaiver {
        ObligationWaiver {
            obligation: id.into(),
            reason: reason.into(),
        }
    }

    const ID: &str = "completion:final#0";

    #[test]
    fn lists_obligations_with_the_delivery_a_node_must_produce() {
        let listed = obligations(&contract());
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, ID);
        assert_eq!(listed[0].steps["check"], "d.check:1");
    }

    #[test]
    fn missing_counterpart_is_reported_not_silently_dropped() {
        let (key_map, by_delivery, roles) = maps(&[
            ("work", "d.build:1", Some("dev:1")),
            ("done", "d.final:1", Some("dev:1")),
        ]);
        let error = resolve(&contract(), &key_map, &by_delivery, &roles, &[]).unwrap_err();
        assert!(error.message.contains(ID), "{}", error.message);
        assert!(error.message.contains("waivers"), "{}", error.message);
    }

    #[test]
    fn plan_that_does_not_produce_the_guarded_step_owes_nothing() {
        let (key_map, by_delivery, roles) = maps(&[("note", "d.other:1", Some("dev:1"))]);
        let resolved = resolve(&contract(), &key_map, &by_delivery, &roles, &[]).unwrap();
        assert!(resolved.completions.is_empty() && resolved.waived.is_empty());
    }

    #[test]
    fn counterpart_with_a_different_role_satisfies_the_guard_and_is_remapped() {
        let (key_map, by_delivery, roles) = maps(&[
            ("work", "d.build:1", Some("dev:1")),
            ("verify", "d.check:1", Some("qa:1")),
            ("done", "d.final:1", Some("dev:1")),
        ]);
        let resolved = resolve(&contract(), &key_map, &by_delivery, &roles, &[]).unwrap();
        assert_eq!(
            resolved.completions["d.final:1"],
            independent("work", "verify")
        );
    }

    #[test]
    fn same_role_on_both_sides_cannot_be_independent() {
        let (key_map, by_delivery, roles) = maps(&[
            ("work", "d.build:1", Some("dev:1")),
            ("verify", "d.check:1", Some("dev:1")),
            ("done", "d.final:1", Some("dev:1")),
        ]);
        let error = resolve(&contract(), &key_map, &by_delivery, &roles, &[]).unwrap_err();
        assert!(error.message.contains("同一角色"), "{}", error.message);
    }

    #[test]
    fn a_waiver_with_a_reason_passes_and_marks_the_steps_for_confirmation() {
        let (key_map, by_delivery, roles) = maps(&[
            ("work", "d.build:1", Some("dev:1")),
            ("done", "d.final:1", Some("dev:1")),
        ]);
        let waiver = waive(ID, "只改文案，无需独立复核");
        let resolved = resolve(&contract(), &key_map, &by_delivery, &roles, &[waiver]).unwrap();
        assert!(resolved.completions.is_empty());
        assert_eq!(
            resolved.waived,
            vec![Waived {
                id: ID.into(),
                reason: "只改文案，无需独立复核".into(),
                steps: vec!["done".into()],
            }]
        );
    }

    #[test]
    fn waivers_need_a_reason_a_real_obligation_and_no_repeats() {
        let (key_map, by_delivery, roles) = maps(&[
            ("work", "d.build:1", Some("dev:1")),
            ("done", "d.final:1", Some("dev:1")),
        ]);
        for waivers in [
            vec![waive(ID, "  ")],
            vec![waive("completion:nothing#9", "理由")],
            vec![waive(ID, "理由"), waive(ID, "再来一次")],
        ] {
            assert!(resolve(&contract(), &key_map, &by_delivery, &roles, &waivers).is_err());
        }
    }

    #[test]
    fn review_policy_is_unmet_when_only_the_reviewed_work_is_planned() {
        let mut base = contract();
        base.step_profiles.clear();
        base.review_policies.insert(
            "review".into(),
            serde_json::from_value(json!({
                "review_step": "check",
                "rejected_when": {"op": "exists", "source": {
                    "step": "check", "port": "result", "pointer": "/missing/0"}},
                "rework_policy": "rework",
                "allow_human_approval": false
            }))
            .unwrap(),
        );
        base.rework_policies.insert(
            "rework".into(),
            serde_json::from_value(json!({
                "entry_step": "build", "allowed_targets": ["producer_step"], "max_reworks": 2
            }))
            .unwrap(),
        );
        let key_map = BTreeMap::from([("build".to_owned(), "work".to_owned())]);
        let by_delivery = BTreeMap::from([("d.build:1".to_owned(), "work".to_owned())]);
        let error = resolve(&base, &key_map, &by_delivery, &BTreeMap::new(), &[]).unwrap_err();
        assert!(error.message.contains("review:review"), "{}", error.message);
        let none = resolve(
            &base,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &[],
        );
        assert!(none.unwrap().review_policies.is_empty());
    }

    /// A plan without the step a report could start from keeps the review and its own entry.
    #[test]
    fn a_plan_may_leave_out_a_step_a_report_could_start_from() {
        let mut base = contract();
        base.step_profiles.clear();
        base.base_step_deliveries
            .insert("draft".into(), "d.draft:1".into());
        let when = json!({"op": "exists", "source": {
            "step": "check", "port": "result", "pointer": "/missing/0"}});
        base.review_policies.insert(
            "review".into(),
            serde_json::from_value(json!({
                "review_step": "check", "rejected_when": when, "rework_policy": "rework",
                "allow_human_approval": false, "rework_from": [{"step": "draft", "when": when}]
            }))
            .unwrap(),
        );
        base.rework_policies.insert(
            "rework".into(),
            serde_json::from_value(json!({
                "entry_step": "build", "allowed_targets": ["producer_step"], "max_reworks": 2
            }))
            .unwrap(),
        );
        let planned = |nodes: &[(&str, &str, &str)]| {
            let key_map = nodes
                .iter()
                .map(|(base, key, _)| ((*base).to_owned(), (*key).to_owned()))
                .collect();
            let by_delivery = nodes
                .iter()
                .map(|(_, key, delivery)| ((*delivery).to_owned(), (*key).to_owned()))
                .collect();
            resolve(&base, &key_map, &by_delivery, &BTreeMap::new(), &[])
                .unwrap()
                .review_policies["review"]
                .clone()
        };
        let work = ("build", "work", "d.build:1");
        let verify = ("check", "verify", "d.check:1");
        assert!(planned(&[work, verify]).rework_from.is_empty());
        let full = planned(&[("draft", "outline", "d.draft:1"), work, verify]);
        assert_eq!(full.rework_from[0].step, "outline");
        assert_eq!(full.rework_from[0].when, full.rejected_when);
    }

    fn compose(nodes: Value, waivers: Value) -> Result<WorkflowDefinition> {
        let proposal: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "按目标编排",
            "nodes": nodes,
            "result": nodes.as_array().unwrap().last().unwrap()["key"],
            "waivers": waivers,
        }))
        .unwrap();
        let roles = BTreeMap::from([
            ("dev:1".to_owned(), "agent-dev:1".to_owned()),
            ("qa:1".to_owned(), "agent-qa:1".to_owned()),
        ]);
        proposal.compose_with_contract("dev:1", &roles, "d.text:1", &contract())
    }

    #[test]
    fn composed_plan_carries_the_independence_guard_under_its_own_step_keys() {
        let workflow = compose(
            json!([
                {"key": "work", "dependencies": [], "role_ref": "dev:1",
                 "task": "实现", "delivery_ref": "d.build:1"},
                {"key": "verify", "dependencies": ["work"], "role_ref": "qa:1",
                 "task": "复核", "delivery_ref": "d.check:1"},
                {"key": "done", "dependencies": ["work", "verify"], "role_ref": "dev:1",
                 "task": "交付", "delivery_ref": "d.final:1"}
            ]),
            json!([]),
        )
        .unwrap();
        let guard = serde_json::to_value(&workflow.steps[2].completion).unwrap();
        assert_eq!(
            guard,
            json!({"op": "independent", "author": "work", "reviewer": "verify"})
        );
    }

    #[test]
    fn waived_obligation_requires_human_confirmation_and_keeps_the_reason() {
        let nodes = json!([
            {"key": "work", "dependencies": [], "role_ref": "dev:1",
             "task": "实现", "delivery_ref": "d.build:1"},
            {"key": "done", "dependencies": ["work"], "role_ref": "dev:1",
             "task": "交付", "delivery_ref": "d.final:1"}
        ]);
        assert!(compose(nodes.clone(), json!([])).is_err());
        let workflow = compose(nodes, json!([{"obligation": ID, "reason": "只改文案"}])).unwrap();
        let step = &workflow.steps[1];
        assert_eq!(step.confirmation, ConfirmationPolicy::Human);
        let task = step.task_instructions.as_deref().unwrap();
        assert!(task.contains(ID) && task.contains("只改文案"));
        assert_eq!(step.completion, CompletionRule::Always);
    }
}
