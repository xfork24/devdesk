//! 已合入的工作不能重做。返工策略声明的步骤在这里照原样追加一轮：新一轮接在上一轮之后，
//! 原执行、合入回执和评审门禁都不动。
use crate::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// 新一轮步骤读到的缺陷说明。
pub const REPAIR_SCOPE: &str = "repair_scope";
const COMPLETED: &str = "completed_";
const REPAIR_TASK: &str = "本轮是追加修复。repair_scope 写明被指出的缺陷和验收要求，report 是原报告。completed_* 是此前各轮的计划和交付回执。只处理 repair_scope 里的修复，以本轮输入的当前状态为起点。不得重新登记或重做 completed_* 里已完成的工作，新工作使用新编号。";

/// 直接写步骤标识的字段，与 `impacted_nodes` 认的一致。
const STEP_FIELDS: [&str; 5] = ["step", "first", "second", "author", "reviewer"];

/// 值里的步骤引用换成 `names` 给出的新标识。常量是业务数据，不改。
fn renamed(value: Value, names: &BTreeMap<String, String>) -> Value {
    match value {
        Value::Object(fields) if fields.get("type") == Some(&json!("constant")) => {
            Value::Object(fields)
        }
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| {
                    let step = STEP_FIELDS
                        .contains(&key.as_str())
                        .then(|| value.as_str().and_then(|step| names.get(step)))
                        .flatten()
                        .map(|step| json!(step));
                    let value = step.unwrap_or_else(|| renamed(value, names));
                    (key, value)
                })
                .collect(),
        ),
        Value::Array(items) => {
            Value::Array(items.into_iter().map(|item| renamed(item, names)).collect())
        }
        other => other,
    }
}

fn copied<T: Serialize + serde::de::DeserializeOwned>(
    value: &T,
    names: &BTreeMap<String, String>,
) -> Result<T> {
    serde_json::to_value(value)
        .and_then(|value| serde_json::from_value(renamed(value, names)))
        .map_err(|e| err("invalid_workflow", e.to_string()))
}

fn round_prefix(round: usize) -> String {
    format!("repair_{round}_")
}

fn whole(step: &str, port: &str) -> InputBinding {
    InputBinding::Source {
        source: PortSource {
            step: step.into(),
            port: port.into(),
            pointer: String::new(),
        },
    }
}

impl ReworkPolicy {
    /// 声明的步骤里最后交付的一步：没有别的声明步骤依赖它。声明不成立时为空。
    pub fn repair_sink<'a>(&'a self, document: &'a WorkflowDefinition) -> Option<&'a str> {
        let steps: Vec<&StepDefinition> = self
            .repair_steps
            .iter()
            .filter_map(|key| document.steps.iter().find(|step| &step.key == key))
            .collect();
        let unique: BTreeSet<&String> = self.repair_steps.iter().collect();
        let mut sinks = steps.iter().filter(|step| {
            !steps
                .iter()
                .any(|other| other.dependencies.contains(&step.key))
        });
        let sink = sinks.next()?;
        let entry = document
            .steps
            .iter()
            .find(|step| step.key == self.entry_step)?;
        (sinks.next().is_none()
            && steps.len() == self.repair_steps.len()
            && unique.len() == steps.len()
            && steps
                .iter()
                .any(|step| matches!(step.executor, StepExecutor::Agent { .. }))
            && document.ancestors(entry).contains(sink.key.as_str()))
        .then_some(sink.key.as_str())
    }
}

impl WorkflowDefinition {
    /// 自行编排的计划可能不含声明的全部步骤。剩下的步骤连不成一轮时，这份计划不支持追加修复。
    pub(crate) fn drop_partial_repairs(&mut self) {
        let partial: Vec<String> = self
            .rework_policies
            .iter()
            .filter(|(_, policy)| policy.repair_sink(self).is_none())
            .map(|(key, _)| key.clone())
            .collect();
        for key in partial {
            if let Some(policy) = self.rework_policies.get_mut(&key) {
                policy.repair_steps.clear();
            }
        }
    }

    /// 已追加的修复轮数。
    fn repair_rounds(&self, policy: &ReworkPolicy) -> usize {
        (1..)
            .take_while(|round| {
                policy.repair_steps.iter().any(|key| {
                    let copy = format!("{}{key}", round_prefix(*round));
                    self.steps.iter().any(|step| step.key == copy)
                })
            })
            .count()
    }

    /// 最近一轮交付的步骤：还没有追加过修复时是原步骤。
    pub fn latest_repair_sink(&self, policy: &str) -> Option<String> {
        let policy = self.rework_policies.get(policy)?;
        let sink = policy.repair_sink(self)?;
        Some(match self.repair_rounds(policy) {
            0 => sink.to_owned(),
            round => format!("{}{sink}", round_prefix(round)),
        })
    }

    /// 照策略声明的步骤追加一轮修复。`scope` 是新一轮 Agent 步骤读到的缺陷说明。
    pub fn append_repair(&mut self, policy: &str, scope: &Value) -> Result<()> {
        let undeclared = || {
            err(
                "invalid_params",
                format!("返工策略 {policy} 没有声明可追加的修复步骤"),
            )
        };
        let rule = self
            .rework_policies
            .get(policy)
            .cloned()
            .ok_or_else(undeclared)?;
        let sink = rule.repair_sink(self).ok_or_else(undeclared)?.to_owned();
        let previous = self.latest_repair_sink(policy).ok_or_else(undeclared)?;
        let rounds = self.repair_rounds(&rule);
        let prefix = round_prefix(rounds + 1);
        let names: BTreeMap<String, String> = rule
            .repair_steps
            .iter()
            .map(|key| (key.clone(), format!("{prefix}{key}")))
            .collect();
        let originals: Vec<StepDefinition> = self
            .steps
            .iter()
            .filter(|step| names.contains_key(&step.key))
            .cloned()
            .collect();
        let reviews: BTreeSet<&String> = self
            .review_policies
            .values()
            .map(|review| &review.review_step)
            .collect();
        let stage = originals
            .iter()
            .find(|step| step.key == sink)
            .map(|step| step.stage.clone())
            .ok_or_else(undeclared)?;
        let mut completed = BTreeMap::new();
        for round in 0..=rounds {
            let earlier = if round == 0 {
                String::new()
            } else {
                round_prefix(round)
            };
            for step in originals
                .iter()
                .filter(|step| step.is_authored() && !reviews.contains(&step.key))
            {
                let key = format!("{earlier}{}", step.key);
                if self.steps.iter().any(|existing| existing.key == key)
                    && step.outputs.contains_key("result")
                {
                    completed.insert(format!("{COMPLETED}{key}"), whole(&key, "result"));
                }
            }
        }
        let copies = originals
            .iter()
            .map(|step| {
                let mut copy = copied(step, &names)?;
                copy.node_id = String::new();
                copy.key = names[&step.key].clone();
                copy.name = format!("修复 {} · {}", rounds + 1, step.name);
                // 留在最后交付步骤的阶段。退回原阶段会在阶段之间成环。
                copy.stage.clone_from(&stage);
                let inside = step
                    .dependencies
                    .iter()
                    .any(|dependency| names.contains_key(dependency));
                copy.dependencies = step
                    .dependencies
                    .iter()
                    .map(|dependency| names.get(dependency).unwrap_or(dependency).clone())
                    .chain((!inside).then(|| previous.clone()))
                    .collect();
                if matches!(copy.executor, StepExecutor::Agent { .. }) {
                    copy.inputs.insert(
                        REPAIR_SCOPE.into(),
                        InputBinding::Constant {
                            value: scope.clone(),
                        },
                    );
                    copy.inputs.extend(completed.clone());
                    copy.task_instructions = Some(format!(
                        "{}\n\n{REPAIR_TASK}",
                        copy.task_instructions.as_deref().unwrap_or_default()
                    ));
                }
                Ok(copy)
            })
            .collect::<Result<Vec<StepDefinition>>>()?;

        self.deliver_after(&originals, &names, &previous, &names[&sink]);
        self.steps.extend(copies);
        self.copy_policies(&prefix, &names)
    }

    /// 接在上一轮交付之后的步骤改为等新一轮，并在原输入之外读到新一轮的同名产物。
    fn deliver_after(
        &mut self,
        originals: &[StepDefinition],
        names: &BTreeMap<String, String>,
        previous: &str,
        next: &str,
    ) {
        let authored: BTreeSet<&str> = originals
            .iter()
            .filter(|step| step.is_authored())
            .map(|step| step.key.as_str())
            .collect();
        let downstream: BTreeSet<String> = self
            .steps
            .iter()
            .filter(|step| self.ancestors(step).contains(previous))
            .map(|step| step.key.clone())
            .collect();
        for step in self
            .steps
            .iter_mut()
            .filter(|step| downstream.contains(&step.key))
        {
            for dependency in &mut step.dependencies {
                if dependency == previous {
                    next.clone_into(dependency);
                }
            }
            let added: Vec<(String, InputBinding)> = step
                .inputs
                .iter()
                .filter_map(|(name, binding)| {
                    let InputBinding::Source { source } = binding else {
                        return None;
                    };
                    let copy = names.get(&source.step)?;
                    let prefix = copy.strip_suffix(source.step.as_str())?;
                    authored.contains(source.step.as_str()).then(|| {
                        let source = PortSource {
                            step: copy.clone(),
                            ..source.clone()
                        };
                        (format!("{prefix}{name}"), InputBinding::Source { source })
                    })
                })
                .collect();
            step.inputs.extend(added);
        }
    }

    /// 新一轮的评审和返工规则照抄原规则，各自计数。人不能为追加的修复签例外。
    fn copy_policies(&mut self, prefix: &str, names: &BTreeMap<String, String>) -> Result<()> {
        let mut reworks = BTreeMap::new();
        for (key, policy) in &self.rework_policies {
            if let Some(entry) = names.get(&policy.entry_step) {
                reworks.insert(
                    format!("{prefix}{key}"),
                    ReworkPolicy {
                        entry_step: entry.clone(),
                        repair_steps: vec![],
                        ..policy.clone()
                    },
                );
            }
        }
        let mut reviews = BTreeMap::new();
        for (key, policy) in &self.review_policies {
            if let Some(review) = names.get(&policy.review_step) {
                let rework = format!("{prefix}{}", policy.rework_policy);
                reviews.insert(
                    format!("{prefix}{key}"),
                    ReviewPolicy {
                        review_step: review.clone(),
                        rejected_when: copied(&policy.rejected_when, names)?,
                        rework_policy: if reworks.contains_key(&rework) {
                            rework
                        } else {
                            policy.rework_policy.clone()
                        },
                        allow_human_approval: false,
                        rework_from: policy
                            .rework_from
                            .iter()
                            .filter_map(|entry| Some((names.get(&entry.step)?, &entry.when)))
                            .map(|(step, when)| {
                                Ok(ReworkEntry {
                                    step: step.clone(),
                                    when: copied(when, names)?,
                                })
                            })
                            .collect::<Result<_>>()?,
                    },
                );
            }
        }
        self.rework_policies.extend(reworks);
        self.review_policies.extend(reviews);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(key: &str, after: &[&str], inputs: Value) -> Value {
        json!({"key":key,"name":key,"stage":"work","dependencies":after,"inputs":inputs,
            "executor":{"type":"agent","role_ref":"role:1"},"task_instructions":"原任务",
            "outputs":{"result":{"delivery_ref":"d:1"}}})
    }

    fn from(step: &str) -> Value {
        json!({"type":"source","source":{"step":step,"port":"result","pointer":""}})
    }

    fn document() -> WorkflowDefinition {
        let tool = |key: &str, after: &[&str]| {
            json!({"key":key,"name":key,"stage":"work","dependencies":after,
                "executor":{"type":"tool","tool_ref":"tool:1"},"outputs":{"result":{"delivery_ref":"d:1"}}})
        };
        let mut plan = agent("plan", &["agree", "read"], json!({"state":from("read")}));
        plan["stage"] = json!("early");
        let mut check = agent("check", &["plan"], json!({"plan":from("plan")}));
        check["stage"] = json!("early");
        check["confirmation"] = json!("human");
        check["completion"] = json!({"op":"independent","author":"plan","reviewer":"check"});
        let mut agree = agent("agree", &[], json!({}));
        agree["stage"] = json!("early");
        let mut read = tool("read", &["agree"]);
        read["stage"] = json!("early");
        let mut make = tool("make", &["check"]);
        make["executor"] = json!({"type":"workflow","workflow_ref":"child:1"});
        serde_json::from_value(json!({"schema_version":6,
            "stages":[{"key":"early","name":"early"},{"key":"work","name":"work"}],
            "steps":[agree, read, plan, check, make, tool("gather", &["make"]),
                agent("judge", &["gather"], json!({"plan":from("plan"),"made":from("make"),"base":from("read")}))],
            "rework_policies":{
                "planning":{"entry_step":"plan","allowed_targets":["producer_step"],"max_reworks":2},
                "delivery":{"entry_step":"gather","allowed_targets":["producer_step"],"max_reworks":3,
                    "repair_steps":["read","plan","check","make"]}},
            "review_policies":{
                "check":{"review_step":"check","rework_policy":"planning","allow_human_approval":true,
                    "rejected_when":{"op":"equals","source":{"step":"check","port":"result","pointer":"/ok"},"value":false}},
                "judge":{"review_step":"judge","rework_policy":"delivery","allow_human_approval":true,
                    "rejected_when":{"op":"equals","source":{"step":"judge","port":"result","pointer":"/ok"},"value":false}}}
        }))
        .unwrap()
    }

    fn step<'a>(document: &'a WorkflowDefinition, key: &str) -> &'a StepDefinition {
        document.steps.iter().find(|step| step.key == key).unwrap()
    }

    #[test]
    fn every_round_starts_from_the_current_state_and_keeps_the_gates() {
        let before = document();
        before.validate().unwrap();
        let mut after = before.clone();
        after
            .append_repair("delivery", &json!({"assessment":"缺口一"}))
            .unwrap();
        after.validate().unwrap();
        assert_eq!(
            after.latest_repair_sink("delivery").unwrap(),
            "repair_1_make"
        );
        assert_eq!(
            step(&after, "repair_1_read").dependencies,
            ["agree", "make"],
            "新一轮从已交付的当前状态读起"
        );
        let plan = step(&after, "repair_1_plan");
        assert_eq!(plan.inputs["state"], whole("repair_1_read", "result"));
        assert_eq!(plan.inputs["completed_make"], whole("make", "result"));
        assert_eq!(plan.inputs["completed_plan"], whole("plan", "result"));
        assert_eq!(
            plan.inputs[REPAIR_SCOPE],
            InputBinding::Constant {
                value: json!({"assessment":"缺口一"})
            }
        );
        assert_eq!(plan.stage, "work");
        let check = step(&after, "repair_1_check");
        assert_eq!(check.confirmation, ConfirmationPolicy::Human);
        assert_eq!(
            serde_json::to_value(&check.completion).unwrap(),
            json!({"op":"independent","author":"repair_1_plan","reviewer":"repair_1_check"})
        );
        let review = &after.review_policies["repair_1_check"];
        assert_eq!(review.rework_policy, "repair_1_planning");
        assert!(!review.allow_human_approval);
        assert_eq!(
            after.rework_policies["repair_1_planning"].entry_step,
            "repair_1_plan"
        );
        for key in ["agree", "read", "plan", "check", "make"] {
            assert_eq!(step(&after, key), step(&before, key), "原步骤不变：{key}");
        }
        assert_eq!(
            after.review_policies["judge"],
            before.review_policies["judge"]
        );

        after
            .append_repair("delivery", &json!({"assessment":"缺口二"}))
            .unwrap();
        after.validate().unwrap();
        assert_eq!(
            step(&after, "repair_2_read").dependencies,
            ["agree", "repair_1_make"]
        );
        assert_eq!(step(&after, "gather").dependencies, ["repair_2_make"]);
        let plan = step(&after, "repair_2_plan");
        for input in [
            "completed_make",
            "completed_repair_1_plan",
            "completed_repair_1_make",
        ] {
            assert!(plan.inputs.contains_key(input), "{input}");
        }
        let judge = step(&after, "judge");
        let names: Vec<&str> = judge.inputs.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            [
                "base",
                "made",
                "plan",
                "repair_1_made",
                "repair_1_plan",
                "repair_2_made",
                "repair_2_plan"
            ]
        );
        assert_eq!(
            judge.inputs["repair_2_made"],
            whole("repair_2_make", "result")
        );
    }

    /// `judge` may send the work back to `entry` when its report says so.
    fn judged_from(policy: &str, entry: &str) -> WorkflowDefinition {
        let mut workflow = document();
        let review = workflow.review_policies.get_mut(policy).unwrap();
        review.rework_from = vec![ReworkEntry {
            step: entry.into(),
            when: review.rejected_when.clone(),
        }];
        workflow
    }

    #[test]
    fn a_report_can_only_name_an_earlier_step_that_writes_something() {
        judged_from("judge", "plan").validate().unwrap();
        judged_from("judge", "make").validate().unwrap();
        for (entry, why) in [
            ("read", "工具只重复原来的结果"),
            ("judge", "评审不返工自己"),
            ("gone", "没有这个步骤"),
        ] {
            let error = judged_from("judge", entry).validate().unwrap_err();
            assert!(error.message.contains(entry), "{why}：{error}");
        }
    }

    #[test]
    fn a_copied_review_names_the_copied_steps() {
        let mut after = judged_from("check", "plan");
        after
            .append_repair("delivery", &json!({"assessment":"缺口一"}))
            .unwrap();
        after.validate().unwrap();
        let entry = &after.review_policies["repair_1_check"].rework_from[0];
        assert_eq!(entry.step, "repair_1_plan");
        assert_eq!(
            entry.when,
            after.review_policies["repair_1_check"].rejected_when
        );
        assert_eq!(after.review_policies["check"].rework_from[0].step, "plan");
    }

    #[test]
    fn a_later_round_does_not_touch_the_round_whose_scope_names_the_reviewer() {
        let mut after = document();
        after
            .append_repair("delivery", &json!({"report":{"step":"judge"}}))
            .unwrap();
        let impacted = after.impacted_nodes(&BTreeSet::from(["judge".to_owned()]));
        assert_eq!(impacted, BTreeSet::from(["judge".to_owned()]));
    }

    #[test]
    fn only_a_policy_that_names_a_complete_chain_can_append() {
        let mut document = document();
        let error = document.append_repair("planning", &json!({})).unwrap_err();
        assert!(error.message.contains("没有声明"), "{error}");
        for steps in [
            vec!["read", "plan", "check"],
            vec!["read", "make"],
            vec!["read", "plan", "check", "make", "missing"],
            vec!["gather", "plan", "check", "make"],
        ] {
            let mut wrong = document.clone();
            wrong
                .rework_policies
                .get_mut("delivery")
                .unwrap()
                .repair_steps = steps.iter().map(|key| (*key).to_owned()).collect();
            let valid = wrong.validate();
            if steps == ["read", "plan", "check"] {
                valid.unwrap();
                continue;
            }
            assert!(valid.is_err(), "{steps:?}");
        }
    }
}
