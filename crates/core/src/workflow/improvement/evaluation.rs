//! Only completed, sealed workflow outputs and Host session bindings can authorize adoption.
use super::*;

pub(super) fn identity(state: &ProjectState, model_ref: &str, harness_ref: &str) -> Result<Value> {
    let model: ModelDefinition = state.configuration(model_ref)?.decode()?;
    let provider =
        state.model_provider_for_harness(state.configuration(harness_ref)?, &model.provider)?;
    Ok(
        json!({"family":provider.model_family().to_ascii_lowercase(),"provider":provider.id,"model":model.model}),
    )
}
fn independent(a: &Value, b: &Value) -> bool {
    let name = |v: &Value| {
        v["model"]
            .as_str()
            .and_then(|s| s.rsplit('/').next())
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
    };
    let (first, second) = (name(a), name(b));
    a["family"]
        .as_str()
        .zip(b["family"].as_str())
        .is_some_and(|(x, y)| {
            !x.trim().is_empty() && !y.trim().is_empty() && !x.trim().eq_ignore_ascii_case(y.trim())
        })
        && !first.is_empty()
        && !second.is_empty()
        && first != second
}

// Use the same rule at admission, on actual outputs and when resuming a preview.
// A human decision can substitute only for model diversity, never for evidence.
fn review_models_allowed(proposal: &Value, review: &Value, human: bool) -> bool {
    let identified = |identity: &Value| {
        ["family", "model"].iter().all(|key| {
            identity[*key]
                .as_str()
                .is_some_and(|name| !name.trim().is_empty())
        })
    };
    independent(proposal, review) || (human && identified(proposal) && identified(review))
}

/// The reviewer workflow contract: a `feedback` input, one or more steps, all run by the
/// reviewing agent and read only, the last being `review` with a `receipt` output (the one
/// the driver reads). A single `review` step is the simplest case.
pub(super) fn review_workflow_contract(
    document: &WorkflowDefinition,
    reviewer_role: Option<&str>,
) -> bool {
    let by_reviewer = |step: &StepDefinition| matches!(&step.executor, StepExecutor::Agent { role_ref } if role_ref.as_deref() == reviewer_role);
    document.inputs.contains_key("feedback")
        && !document.steps.is_empty()
        && document
            .steps
            .last()
            .is_some_and(|last| last.key == "review" && last.outputs.contains_key("receipt"))
        && document.steps.iter().all(|step| {
            by_reviewer(step)
                && step.access.writable_paths.is_empty()
                && step.access.tool_refs.is_empty()
        })
}

impl ImprovementPolicy {
    pub(in super::super) fn validate_reviewer(
        &self,
        state: &ProjectState,
        scope: &Scope,
        plan: &EvaluationPlan,
    ) -> Result<()> {
        reference(state, &plan.reviewer_ref, "agent", scope)?;
        let workflow = reference(state, &plan.review_workflow_ref, "workflow", scope)?;
        let reviewer = state.resolve_agent(&plan.reviewer_ref)?;
        let proposer = self.proposal_binding(state)?;
        crate::governance::validate_composition(state, &reviewer, scope)?;
        let role = |agent: &AgentComposition| -> Result<_> {
            let id = agent
                .role_ref
                .as_deref()
                .ok_or_else(|| err("configuration_required", "独立评审缺少角色"))?;
            Ok(crate::configuration::role_record(state, id)?
                .definition_id
                .clone())
        };
        let document: WorkflowDefinition = workflow.decode()?;
        let proposal_model = identity(state, &proposer.model_ref, &proposer.harness_ref)?;
        let review_model = identity(state, &reviewer.model_ref, &reviewer.harness_ref)?;
        require(
            plan.reviewer_ref != self.proposer_ref
                && role(&reviewer)? != role(&proposer)?
                && review_models_allowed(
                    &proposal_model,
                    &review_model,
                    self.requires_human_decision(),
                )
                && review_workflow_contract(&document, reviewer.role_ref.as_deref()),
            "评审必须使用不同角色的独立只读 Agent，模型族也要不同，除非策略规定由人确认采用；流程要有 feedback 输入，1 至 4 个只读 Agent 步骤，最后一步是 review 并输出 receipt",
        )?;
        // Every step must be read only, not just the last: an earlier step could otherwise
        // write what the reviewing step then trusts.
        for step in &document.steps {
            let selection = step_permission_selection(state, step)?;
            let lock = resolve_scoped_permission_lock(state, &reviewer.harness_ref, &selection)?;
            require_read_only_review(&lock)?;
        }
        Ok(())
    }
}

impl Iteration<'_> {
    // A consumer can reject a stale handoff before it produces any output.
    // Keep the failed run intact. Only a mismatching, independently checked
    // upstream output can turn this exact rejection into a negative sample.
    pub(super) fn baseline_rejection<'a>(
        &self,
        run: &'a WorkflowHeaderFacts,
        case: &ImprovementVerificationCase,
    ) -> Option<&'a StepExecution> {
        let instance = &run.instance;
        let origin = &self.request.data["origin"];
        if self.policy.evaluation.is_none()
            || self.policy.asset() != ImprovementAsset::Workflow
            || case.baseline_passes != Some(false)
            || instance.status != StepExecutionStatus::Failed
            || instance.paused
            || instance.cancel_requested
            || instance.parent_execution_id.is_some()
            || instance.root_instance_id != run.record.id
            || instance.workflow_ref != self.policy.baseline_ref
            || origin["kind"] != "workflow_failure"
            || origin["workflow_ref"] != instance.workflow_ref
            || origin["step"] != self.policy.failure_step
        {
            return None;
        }
        let mut failed = instance
            .steps
            .iter()
            .filter(|s| s.status == StepExecutionStatus::Failed);
        let step = failed.next()?;
        let failure = step.failure.as_ref()?;
        (failed.next().is_none()
            && step.step == self.policy.failure_step
            && step.plan_revision_id == instance.active_plan_revision_id
            && failure.code == self.policy.failure_code
            && !failure.source_ref.is_empty()
            && failure.kind == ExecutionFailureKind::Business
            && failure.effect == ExecutionFailureEffect::NotApplied
            && origin["failure"]["kind"] == "business"
            && origin["failure"]["effect"] == "not_applied"
            && origin["failure"]["code"] == failure.code
            && instance.steps.iter().all(|s| {
                matches!(
                    s.status,
                    StepExecutionStatus::Completed
                        | StepExecutionStatus::Skipped
                        | StepExecutionStatus::Failed
                )
            }))
        .then_some(step)
    }

    pub(super) fn sample(
        &self,
        run: &WorkflowHeaderFacts,
        case: &ImprovementVerificationCase,
        receipt: &mut Value,
        ordinal: usize,
        rule: &EvaluationPlan,
    ) -> Result<()> {
        let usage=self.engine.store.conversation_query("query.sessions",&json!({
            "view":"usage","project_id":self.project()?,"root_instance_id":run.instance.root_instance_id,"limit":1}))?;
        let totals = &usage["scope_totals"];
        let steps = &run.instance.steps;
        let agent_turns = steps
            .iter()
            .filter(|s| {
                s.turn_id.is_some()
                    || (s.agent_revision_id.is_some() && s.status == StepExecutionStatus::Completed)
            })
            .count() as u64;
        let tokens = if totals["unknown_usage_turns"] == 0
            && totals["turn_count"]
                .as_u64()
                .is_some_and(|n| n >= agent_turns)
        {
            totals["known_tokens"].as_u64()
        } else {
            None
        };
        let cost_micros = rule.cost_limit.as_ref().and_then(|limit| {
            if totals["turn_count"] == 0 && agent_turns == 0 {
                return Some(0);
            }
            let costs = usage["cost_micros_by_currency"].as_object()?;
            if costs.len() != 1 {
                return None;
            }
            costs.get(&limit.currency)?.as_u64()
        });
        let plan = &run.instance.plan;
        let execution = &receipt["agent_output"];
        // A Skill replacement creates a new Agent revision. Normalize only that
        // revision, keeping every other role and its actual tool lock pinned.
        let actors = run
            .instance
            .role_agent_bindings
            .iter()
            .map(|(role, agent)| {
                let canonical = if self.policy.skill.is_some()
                    && self.request.data["candidate_agent_ref"] == *agent
                {
                    self.policy.skill_agent()
                } else {
                    agent
                };
                (role, canonical, plan.integration_locks.get(agent))
            })
            .collect::<Vec<_>>();
        let permissions = if let Some(grant) = &self.policy.structure {
            // An inserted worker must duplicate a delegated worker's frozen lock.
            // Compare every unchanged node by stable key; only the reviewed graph
            // delta may change multiplicity. Usage and cost still include all turns.
            let impact = &self.request.data["structural_impact"];
            let changed = |which: &str, key: &str| {
                impact[which]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == key))
            };
            let prefix = format!("{}:", run.instance.workflow_ref);
            let mut retained = BTreeMap::new();
            for (id, lock) in &plan.permission_locks {
                let Some(key) = id.strip_prefix(&prefix) else {
                    retained.insert(id.clone(), lock);
                    continue;
                };
                if changed("added", key) {
                    require(
                        grant.editable_steps.iter().any(|src| {
                            plan.permission_locks.get(&format!("{prefix}{src}")) == Some(lock)
                                && !changed("added", src)
                        }),
                        "新增执行角色与已授权权限基线不一致",
                    )?;
                } else if !changed("removed", key) {
                    retained.insert(format!("root:{key}"), lock);
                }
            }
            json!(retained)
        } else {
            json!(plan.permission_locks.values().collect::<Vec<_>>())
        };
        let environment = json!({"permissions":permissions,
            "actors":actors,"bindings":plan.tool_bindings,
            "selection":plan.execution_selection,"roles":plan.role_runtime_bindings,
            "model":execution["model_ref"],"harness":execution["harness_ref"],"tools":execution["tool_refs"],
            "runtime":execution["environment_digest"],"verifier":receipt["test_evidence"]["output"]["verifier"],
            "environment":receipt["test_evidence"]["environment"]});
        let subject = if self.policy.skill.is_some() {
            "skill_ref"
        } else {
            "workflow_ref"
        };
        let sample = EvaluationSample {
            ordinal,
            case: case.key.clone(),
            subject: text(receipt, subject)?,
            run_id: run.record.id.clone(),
            task_digest: configuration_hash(case),
            inputs_digest: configuration_hash(&run.instance.inputs),
            environment_digest: configuration_hash(&environment),
            passed: receipt["passed"] == true,
            elapsed_ms: steps
                .iter()
                .filter_map(|s| s.finished)
                .max()
                .unwrap_or_else(now)
                .saturating_sub(run.record.created_at),
            interventions: steps
                .iter()
                .filter(|s| s.retry_of.is_some() || s.rework.is_some())
                .count() as u64,
            tokens,
            cost_micros,
        };
        receipt["first_start_wait_ms"] = json!(
            steps
                .iter()
                .filter_map(|s| s.started)
                .min()
                .and_then(|first| first.checked_sub(run.record.created_at))
        );
        receipt["usage"] = totals.clone();
        receipt["measurement"] = json!(sample);
        Ok(())
    }

    fn report(&self, rule: &EvaluationPlan) -> Result<EvaluationReport> {
        let read = |name: &str| {
            self.request.data[name]
                .as_array()
                .ok_or_else(|| err("storage", "配对样本缺失"))?
                .iter()
                .map(|row| {
                    let sample = EvaluationSample::deserialize(&row["measurement"])
                        .map_err(|e| err("invalid_evidence", e.to_string()))?;
                    let field = if self.policy.release().is_some() {
                        "artifact"
                    } else if self.policy.skill.is_some() {
                        "skill_ref"
                    } else {
                        "workflow_ref"
                    };
                    require(
                        row[field] == sample.subject
                            && row["case"] == sample.case
                            && row["run_id"] == sample.run_id
                            && row["passed"] == sample.passed,
                        "原执行与配对摘要不符",
                    )?;
                    Ok(sample)
                })
                .collect::<Result<Vec<_>>>()
        };
        let baseline = self
            .policy
            .skill
            .as_ref()
            .map_or(&self.policy.baseline_ref, |v| &v.skill_ref);
        let baseline = self
            .policy
            .release()
            .map_or(baseline, |g| &g.baseline.sha256);
        let mut report = rule.compare(
            &self.policy.verification_cases,
            [baseline, &text(&self.request.data, "candidate_ref")?],
            [&read("baseline_verification")?, &read("verification")?],
        )?;
        if report.decision == EvaluationDecision::Eligible
            && let Some(grant) = self.policy.release()
            && ["baseline_verification", "verification"]
                .iter()
                .any(|side| {
                    self.request.data[side].as_array().is_none_or(|rows| {
                        rows.iter().any(|row| {
                            grant
                                .limits
                                .iter()
                                .any(|(k, max)| row["metrics"][k].as_u64().is_none_or(|v| v > *max))
                        })
                    })
                })
        {
            report.decision = EvaluationDecision::Rejected;
            report.reason = "budget_exceeded";
        }
        Ok(report)
    }

    fn close_evaluation(&self, report: Value, reads: ReadSet) -> Result<()> {
        let mut next = self.request.data.clone();
        next["outcome"] = report["decision"].clone();
        next["evaluation_report"] = report.clone();
        next["last_feedback"] = json!({"reason":report["reason"]});
        self.save(Event::EvaluationClosed, next, reads)
    }

    pub(super) fn evaluate_for_adoption(&self) -> Result<()> {
        let Some(rule) = &self.policy.evaluation else {
            return self.close_evaluation(
                json!({"decision":"blocked","reason":"independent_evaluation_required"}),
                ReadSet::default(),
            );
        };
        let facts = &self.request.data;
        require(
            facts["verification_digest"] == self.policy.verification_digest(),
            "评价策略或封存任务已改变",
        )?;
        let report = self.report(rule)?;
        if report.decision != EvaluationDecision::Eligible {
            return self.close_evaluation(json!(report), ReadSet::default());
        }
        let mut evidence_digest = configuration_hash(&json!([
            self.request.id,
            facts["candidate_ref"],
            facts["candidate_digest"],
            facts["proposal_output"],
            facts["verification_digest"],
            facts["baseline_verification"],
            facts["verification"],
            report
        ]));
        if self.policy.structure.is_some() {
            require(
                facts["structural_impact"].is_object(),
                "独立评审缺少结构预演",
            )?;
            evidence_digest = configuration_hash(&(&evidence_digest, &facts["structural_impact"]));
        }
        // The review runs before the adoption preview. Recheck the same
        // independent identities and sealed decision when resuming that preview.
        let verify_review = |receipt: &Value, output: &Value| -> Result<()> {
            let proposal = &facts["proposal_output"];
            require(
                output["agent_revision_id"] == rule.reviewer_ref
                    && proposal["agent_revision_id"] == self.policy.proposer_ref,
                "评审流程或实际参与者不匹配",
            )?;
            require(output["read_only"] == true, "评审会话存在写权限")?;
            require(
                review_models_allowed(
                    &proposal["model_identity"],
                    &output["model_identity"],
                    self.policy.requires_human_decision(),
                ) && ["session_id", "turn_id"].iter().all(|k| {
                    proposal[k].is_string() && output[k].is_string() && proposal[k] != output[k]
                }),
                "评审须使用独立会话和运行轮次，未要求人工确认采用时还须使用不同模型族",
            )?;
            require(
                output["digest"] == configuration_hash(receipt)
                    && receipt["request_id"] == self.request.id
                    && receipt["candidate_digest"] == facts["candidate_digest"]
                    && receipt["evidence_digest"] == evidence_digest,
                "评审回执未绑定请求、候选与评价摘要",
            )?;
            require(
                receipt["approve"].is_boolean()
                    && receipt["reason"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty()),
                "评审回执缺少决定或理由",
            )
        };
        let proof = &facts["independent_review"];
        if proof.is_object() {
            verify_review(&proof["receipt"], &proof["output"])?;
            require(
                proof["receipt"]["approve"] == true
                    && proof["run_id"].as_str().is_some_and(|id| !id.is_empty())
                    && facts["evaluation_report"] == json!(report),
                "独立批准未绑定原请求、候选或所有配对证据",
            )?;
            if let Some(grant) = self.policy.release() {
                self.verify_delegation()?;
                let mut next = facts.clone();
                if self.policy.requires_human_decision() {
                    let preview = grant.preview(&self.request)?;
                    if next["adoption_preview"] != preview {
                        next["adoption_preview"] = preview;
                        next.as_object_mut()
                            .expect("request")
                            .remove("adoption_decision");
                        return self.save(Event::DecisionRequested, next, ReadSet::default());
                    }
                    grant.approved(&self.request)?;
                }
                release::arm(&mut next, &self.request.id, "adopt");
                return self.save(Event::ReleaseApproved, next, ReadSet::default());
            }
            return self.adopt();
        }
        let Some(run) = self.run(Run::Review)? else {
            let mut input = json!({"request_id":self.request.id,
                "candidate_ref":facts["candidate_ref"],"candidate_digest":facts["candidate_digest"],
                "evidence_digest":evidence_digest,"evaluation_report":report,"candidate":facts["candidate"],
                "baseline":facts["baseline_verification"],"verification":facts["verification"]});
            if self.policy.structure.is_some() {
                input["structural_impact"] = facts["structural_impact"].clone();
            }
            return self.launch(
                &rule.review_workflow_ref,
                BTreeMap::new(),
                Some(input),
                Run::Review,
                Some(&rule.reviewer_ref),
            );
        };
        if run.instance.status != StepExecutionStatus::Completed {
            return self.await_run(&run, "独立评审未完成");
        }
        let (receipt, reads, output) = self.source_output(&run, "review", "receipt", "")?;
        let reads = reads.merge(run_guards(&run))?;
        require(
            run.instance.workflow_ref == rule.review_workflow_ref,
            "评审流程不匹配",
        )?;
        verify_review(&receipt, &output)?;
        let mut next = facts.clone();
        next["independent_review"] =
            json!({"run_id":run.record.id,"output":output,"receipt":receipt});
        next["evaluation_report"] = json!(report);
        next[Run::Review.field()] = Value::Null;
        if receipt["approve"] != true {
            next["last_feedback"] = receipt;
            next["outcome"] = json!("rejected");
            return self.save(Event::EvaluationClosed, next, reads);
        }
        self.save(Event::CaseChecked, next, reads)
    }

    pub(super) fn verify_delegation(&self) -> Result<()> {
        let delegation = self
            .policy
            .delegation
            .as_ref()
            .ok_or_else(|| err("permission_denied", "缺少采用授权"))?;
        let active = restored(self.engine, &self.policy_row)?;
        require(
            active.scope == self.request.scope
                && active.r#type == POLICY
                && self
                    .policy
                    .matches_authorization(&active.data, &self.request.data)
                && active.data["enabled"] == true,
            "采用策略与原项目当前授权不一致",
        )?;
        let row = one(
            self.engine.store.as_ref(),
            "governance",
            &text(delegation, "command_context")?,
        )?;
        let context = restored(self.engine, &row)?;
        require(
            context.r#type == "command_context"
                && context.immutable
                && context.name == "workflow.improvement.configure"
                && context.scope == self.request.scope
                && context.data["target"] == self.project()?
                && delegation["project_id"] == self.project()?
                && delegation["delegator"] == context.data["operator"]
                && delegation["request_digest"] == context.data["request_digest"]
                && context.data["operator"].is_object(),
            "独立决定缺少原项目操作员的确切委托",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_family_review_needs_an_explicit_human_gate_and_known_models() {
        let first = json!({"family":"a","model":"X"});
        let second = json!({"family":"a","model":"Y"});
        assert!(!review_models_allowed(&first, &second, false));
        assert!(review_models_allowed(&first, &second, true));
        assert!(!review_models_allowed(&first, &json!({}), true));
        assert!(!review_models_allowed(&Value::Null, &second, true));
    }

    #[test]
    fn aliases_and_other_harnesses_do_not_create_an_independent_reviewer() {
        let first = json!({"family":"a","model":"X"});
        assert!(!independent(
            &first,
            &json!({"family":"a","model":"other","harness":"different"})
        ));
        assert!(!independent(
            &first,
            &json!({"family":"b","model":"route/x"})
        ));
        assert!(!independent(&first, &json!({})));
        assert!(!independent(&first, &json!({"family":"A","model":"other"})));
        assert!(!independent(&first, &json!({"family":"","model":"other"})));
        assert!(independent(&first, &json!({"family":"b","model":"Y"})));
    }
}

#[cfg(test)]
mod reviewer_contract_tests {
    use super::*;

    fn step(key: &str, role: &str, extra: Value) -> Value {
        let mut s = json!({"key":key,"name":key,"stage":"improvement","executor":{"type":"agent","role_ref":role},
            "inputs":{},"outputs":{"receipt":{"delivery_ref":"approval"}},
            "budget":{"max_turns":6,"timeout_seconds":600,"retry_limit":1}});
        s.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        s
    }
    fn workflow(feedback: bool, steps: Vec<Value>) -> WorkflowDefinition {
        let inputs = if feedback {
            json!({"feedback":{"delivery_ref":"x"}})
        } else {
            json!({})
        };
        serde_json::from_value(json!({"schema_version":6,
            "stages":[{"key":"improvement","name":"i","description":"d"}],"inputs":inputs,"steps":steps}))
        .unwrap()
    }
    fn reviewer() -> Option<&'static str> {
        Some("reviewer:1")
    }

    #[test]
    fn one_review_step_still_satisfies_the_contract() {
        assert!(review_workflow_contract(
            &workflow(true, vec![step("review", "reviewer:1", json!({}))]),
            reviewer()
        ));
    }

    #[test]
    fn a_reviewer_may_take_any_number_of_read_only_steps_ending_in_review() {
        let gather = |n: usize| {
            step(
                &format!("gather{n}"),
                "reviewer:1",
                json!({"outputs":{"notes":{"delivery_ref":"n"}}}),
            )
        };
        let ok = workflow(
            true,
            vec![
                gather(1),
                gather(2),
                step("review", "reviewer:1", json!({})),
            ],
        );
        assert!(review_workflow_contract(&ok, reviewer()));
        let four = workflow(
            true,
            vec![
                gather(1),
                gather(2),
                gather(3),
                step("review", "reviewer:1", json!({})),
            ],
        );
        assert!(review_workflow_contract(&four, reviewer()));
        let five = workflow(
            true,
            vec![
                gather(1),
                gather(2),
                gather(3),
                gather(4),
                step("review", "reviewer:1", json!({})),
            ],
        );
        assert!(
            review_workflow_contract(&five, reviewer()),
            "no step-count limit"
        );
    }

    #[test]
    fn everything_else_is_still_refused() {
        let r = reviewer();
        let review = || step("review", "reviewer:1", json!({}));
        assert!(
            !review_workflow_contract(&workflow(false, vec![review()]), r),
            "no feedback input"
        );
        assert!(
            !review_workflow_contract(&workflow(true, vec![]), r),
            "no steps"
        );
        assert!(
            !review_workflow_contract(
                &workflow(
                    true,
                    vec![
                        step("review", "reviewer:1", json!({})),
                        step("after", "reviewer:1", json!({}))
                    ]
                ),
                r
            ),
            "review must be last"
        );
        assert!(
            !review_workflow_contract(
                &workflow(
                    true,
                    vec![step("review", "reviewer:1", json!({"outputs":{}}))]
                ),
                r
            ),
            "review must output a receipt"
        );
        assert!(
            !review_workflow_contract(
                &workflow(
                    true,
                    vec![step("gather", "someone-else:1", json!({})), review()]
                ),
                r
            ),
            "every step is run by the reviewing agent"
        );
        let writes = json!({"access":{"writable_paths":["/work"],"tool_refs":[]}});
        assert!(
            !review_workflow_contract(
                &workflow(true, vec![step("gather", "reviewer:1", writes), review()]),
                r
            ),
            "an earlier step may not write"
        );
        let tools = json!({"access":{"writable_paths":[],"tool_refs":["tool:1"]}});
        assert!(!review_workflow_contract(
            &workflow(true, vec![review(), step("review", "reviewer:1", tools)]),
            r
        ));
    }
}
