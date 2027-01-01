//! Project-local sampling. A standing grant is not a suite. Only the Host
//! binds independently observed tasks to a particular request.
use super::*;
use crate::handler_registry::EvaluationOutcome;
use std::collections::BTreeSet;

pub(super) const FAILURE: &str = "independent_check_failed";
const POOL: &str = "improvement_business_pool";
const FAILED_OWNER: &str = "improvement_failed_owner";

#[derive(Serialize, Deserialize, Clone)]
struct Example {
    owner: Id,
    origin: Value,
    case: ImprovementVerificationCase,
}

#[derive(Default, Serialize, Deserialize)]
struct Pool {
    first: Option<Example>,
    passed: Vec<Example>,
}

impl Pool {
    // A successful retry is useful business progress, but cannot become
    // independent evidence for a different failure under the same grant.
    fn observe(&mut self, sample: Example, failed_before: bool) -> bool {
        if failed_before {
            return false;
        }
        if sample.case.baseline_passes == Some(false) {
            self.passed.retain(|p| p.owner != sample.owner);
            self.first.get_or_insert(sample);
            return true;
        }
        if sample.case.baseline_passes == Some(true)
            && self.first.as_ref().is_none_or(|f| f.owner != sample.owner)
            && !self.passed.iter().any(|p| p.owner == sample.owner)
        {
            self.passed.push(sample);
            if self.passed.len() > 16 {
                self.passed.remove(0);
            }
        }
        false
    }
    fn suite(&self, exposed: &BTreeSet<Id>) -> Option<Vec<ImprovementVerificationCase>> {
        let original = self.first.as_ref()?;
        let mut owners = BTreeSet::from([&original.owner]);
        let input_key = |case: &ImprovementVerificationCase| {
            case.inputs
                .get("arguments_digest")
                .and_then(Value::as_str)
                .filter(|_| case.inputs.contains_key("snapshot"))
                .map(str::to_owned)
                .unwrap_or_else(|| configuration_hash(&case.inputs))
        };
        let mut inputs = BTreeSet::from([input_key(&original.case)]);
        let mut selected = vec![original.case.clone()];
        selected[0].class = Some(EvaluationClass::Original);
        // Prefer recent, never disclosed examples for the blind checks.
        for sample in self
            .passed
            .iter()
            .rev()
            .filter(|p| !exposed.contains(&p.case.key))
            .chain(self.passed.iter())
        {
            if (selected.len() < 3 && exposed.contains(&sample.case.key))
                || !owners.insert(&sample.owner)
                || !inputs.insert(input_key(&sample.case))
            {
                continue;
            }
            let mut case = sample.case.clone();
            case.class = Some(if selected.len() < 3 {
                EvaluationClass::Holdout
            } else {
                EvaluationClass::Retained
            });
            selected.push(case);
            if selected.len() == 5 {
                return Some(selected);
            }
        }
        None
    }
}

impl ImprovementPolicy {
    pub(super) fn collecting(&self) -> bool {
        self.verification_cases.is_empty()
            && self
                .delegation
                .as_ref()
                .is_some_and(|d| d["business_sampling"] == true)
    }
    pub(super) fn matches_authorization(&self, active: &Value, request: &Value) -> bool {
        if active["delegation"]["business_sampling"] != true
            && !discovery::discovery_grant(&active["delegation"])
        {
            return *active == request["policy"];
        }
        let mut configured = request["policy"].clone();
        configured["verification_cases"] = json!([]);
        *active == configured
            && request["policy"] == json!(self)
            && request["verification_digest"] == self.verification_digest()
            && self
                .evaluation
                .as_ref()
                .is_some_and(|e| e.validate(&self.verification_cases).is_ok())
    }
    pub(super) fn validate_sampling(&self, state: &ProjectState) -> Result<()> {
        if self.handoff_sampling() {
            let doc = state.resolve_workflow_source(state.configuration(&self.baseline_ref)?)?;
            let (_, tool, bindings) = self.consumer(&doc)?;
            let definition: ToolDefinition = state.configuration(tool)?.decode()?;
            return require(
                self.requires_human_decision()
                    && self.structure.is_some()
                    && definition.kernel_executed()
                    && definition.input_schema["properties"]
                        .as_object()
                        .is_some_and(|props| props.keys().any(|k| !bindings.contains_key(k))),
                "此交接不存在可补充的工具参数，或缺少独立审批",
            );
        }
        let target = self
            .skill
            .as_ref()
            .ok_or_else(|| err("invalid_params", "业务取样需要岗位"))?;
        let doc = state.resolve_workflow_source(state.configuration(&self.baseline_ref)?)?;
        let verifier = doc
            .steps
            .iter()
            .find(|s| s.key == target.failure_evidence_step)
            .and_then(|s| match &s.executor {
                StepExecutor::Tool { tool_ref, .. } => {
                    crate::handler_registry::stored_definition_semantics(
                        &state.configuration(tool_ref).ok()?.data,
                    )?
                    .verifier
                }
                _ => None,
            });
        require(
            self.failure_code == FAILURE
                && self.failure_step == target.failure_evidence_step
                && self.requires_human_decision()
                && self.evaluation.is_some()
                && verifier.and_then(|v| v.sample_predicate()).is_some(),
            "此岗位没有支持自动取样的独立校验器或缺少审批授权",
        )
    }
}

pub(super) fn sampled_workflow(root: &WorkflowHeaderFacts) -> &str {
    let task = &root.instance;
    root.record
        .refs
        .get("sampled_delivery")
        .filter(|proof| proof["revision"] == task.active_plan_revision_id)
        .and_then(|proof| proof["workflow"].as_str())
        .unwrap_or(&task.workflow_ref)
}

fn pool_id(row: &ResourceSnapshot) -> Id {
    format!(
        "{POOL}:{}",
        configuration_hash(&(&row.resource.id, row.revision))
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BusinessApproval {
    preset: String,
    selection_ref: Id,
    agent_ref: Id,
    reviewer_ref: Id,
    max_tokens: u64,
    max_elapsed_ms: u64,
}

impl Engine {
    // Resolve on the server again at approval time. The caller supplies
    // authority, cost ceilings and identities, never a case or verdict.
    pub(super) fn business_approval(&self, project: &str, payload: &Value) -> Result<Value> {
        let approval = BusinessApproval::deserialize(payload)
            .map_err(|e| err("invalid_params", e.to_string()))?;
        let view = self.personal_coverage(project)?;
        require(
            approval.preset == "business"
                && view["selection_ref"] == approval.selection_ref
                && approval.agent_ref != approval.reviewer_ref
                && approval.max_tokens > 0
                && approval.max_elapsed_ms > 0,
            "请确认当前项目选择、独立评审人与预算",
        )?;
        let roles = view["roles"]
            .as_array()
            .ok_or_else(|| err("configuration_required", "未配置项目岗位"))?;
        require(
            roles
                .iter()
                .any(|r| r["agent_ref"] == approval.reviewer_ref && r["retired"] == false),
            "请选择当前项目中另一位有效岗位评审",
        )?;
        let mut targets = roles
            .iter()
            .filter(|r| r["agent_ref"] == approval.agent_ref && r["retired"] == false)
            .flat_map(|r| r["steps"].as_array().into_iter().flatten())
            .filter(|s| s["package_trial"].is_object());
        let step = targets
            .next()
            .ok_or_else(|| err("configuration_required", "当前岗位缺少可信的包内独立验证"))?;
        require(
            targets.next().is_none(),
            "当前岗位存在多个不同的独立验证范围",
        )?;
        let method = format!(
            "business-{}",
            &configuration_hash(&(&approval.agent_ref, &step["workflow_ref"], &step["step"]))[..24]
        );
        Ok(json!({
            "enabled":true,"policy_id":method,"selection_ref":approval.selection_ref,"baseline_ref":step["workflow_ref"],
            "proposer_ref":approval.agent_ref,"max_attempts":1,"require_human_decision":true,
            "evaluation":{"repetitions":3,"reviewer_ref":approval.reviewer_ref,"review_workflow_ref":"@kernel",
                 "max_tokens":approval.max_tokens,"max_elapsed_ms":approval.max_elapsed_ms},
            "verification_cases":"@business",
            "skill":{"skill_ref":personal::EMPTY,"personal":{"method_id":method,"auto_reflect":true,"auto_adopt":false},
                "evaluation_workflow_ref":"@package","evaluation_step":step["step"],"evaluation_port":step["port"],
                "failure_evidence_step":step["package_trial"]["step"],"failure_evidence_port":step["package_trial"]["port"]}
        }))
    }

    pub(super) fn sampling_progress(&self, policy: &ResourceSnapshot) -> Result<Value> {
        let row = one(self.store.as_ref(), "governance", &pool_id(policy))?;
        let data = if row.value.is_some() {
            restored(self, &row)?.data
        } else {
            Value::Null
        };
        Ok(
            json!({"original":data["first"].is_object(),"passed":data["passed"].as_array().map_or(0,Vec::len)}),
        )
    }
    pub(crate) fn collects_delivery(
        &self,
        project: &str,
        selection: &str,
        commit: &mut WorkflowCommit<'_>,
    ) -> Result<bool> {
        let (reads, policies) = self.policies(project)?;
        commit.witness(reads.versions().iter().cloned())?;
        // Adoption updates the policy selection in the same transaction.
        // Never advance a background worker cursor while reserving a plan.
        Ok(policies.iter().any(|(_, p)| {
            p.enabled
                && p.collecting()
                && !p.matching.expired(now())
                && p.selection_ref.as_deref() == Some(selection)
        }))
    }

    // Work-bound children are independent observations, unlike auxiliary
    // subflows, evaluation runs and the repair workflow's own descendants.
    pub(super) fn business_owner(&self, run: &WorkflowHeaderFacts) -> Result<bool> {
        let ordinary = |record: &crate::workflow_commits::WorkflowRecord| {
            !record.refs.contains_key("improvement_request")
                && !record.refs.contains_key("improvement_evaluation")
        };
        if !ordinary(&run.record) {
            return Ok(false);
        }
        if run.instance.root_instance_id == run.record.id {
            return Ok(true);
        }
        let parent = WorkflowHeaderFacts::read(self, &run.instance.root_instance_id)?;
        Ok(ordinary(&parent.record)
            && run.instance.parent_execution_id.is_some()
            && parent.instance.project_id == run.instance.project_id
            && parent.record.scope == run.record.scope
            && parent.instance.owner_id != run.instance.owner_id
            && run.instance.plan.work_configuration_ref.is_some()
            && parent.instance.plan.work_configuration_ref
                != run.instance.plan.work_configuration_ref)
    }

    pub(crate) fn observe_method_sample(
        &self,
        root: &WorkflowHeaderFacts,
        recovering: Option<&str>,
        commit: &mut WorkflowCommit<'_>,
    ) -> Result<()> {
        self.observe_business(root, recovering, None, commit)
    }
    pub(super) fn observe_business(
        &self,
        root: &WorkflowHeaderFacts,
        recovering: Option<&str>,
        failed: Option<&StepExecution>,
        commit: &mut WorkflowCommit<'_>,
    ) -> Result<()> {
        let task = &root.instance;
        let baseline = sampled_workflow(root);
        if !self.business_owner(root)? {
            return Ok(());
        }
        let project = &task.project_id;
        let (reads, policies) = self.policies(project)?;
        if !policies
            .iter()
            .any(|(_, p)| p.enabled && p.collecting() && p.baseline_ref == baseline)
        {
            return Ok(());
        }
        let mut batch = Admission::new(reads);
        for (row, p) in &policies {
            if !p.enabled
                || !p.collecting()
                || p.baseline_ref != baseline
                || p.matching.expired(now())
            {
                continue;
            }
            let author_step = p
                .skill
                .as_ref()
                .map_or(&p.failure_step, |t| &t.evaluation_step);
            let role = task
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.key == *author_step)
                .and_then(|s| task.plan.document.responsible_role(s))
                .map(str::to_owned);
            let trigger = Trigger::WorkflowFailure {
                workflow_ref: baseline.to_owned(),
                step: p.failure_step.clone(),
                code: FAILURE.into(),
                kind: ExecutionFailureKind::Business,
                role_ref: role,
            };
            let Some(group) = groups(&policies, &trigger)
                .into_iter()
                .find(|g| g.selected.is_some_and(|(r, _)| r.resource == row.resource))
            else {
                continue;
            };
            let (origin, case) = if p.handoff_sampling() {
                if recovering.is_some() {
                    continue;
                }
                match handoff::observe(self, root, p, failed, commit) {
                    Ok(Some(sample)) => sample,
                    Err(e) if e.retryable_conflict() || e.code.starts_with("storage") => {
                        return Err(e);
                    }
                    _ => continue,
                }
            } else {
                if failed.is_some() {
                    continue;
                }
                let target = p.skill.as_ref().expect("sampling grant");
                let Some(author) = task.steps.iter().find(|step| {
                    step.step == target.evaluation_step
                        && step.status == StepExecutionStatus::Completed
                        && step.agent_revision_id.as_deref() == Some(p.skill_agent())
                }) else {
                    continue;
                };
                let Some((proof, witness, assessment)) =
                    (match target.observed_call(self, root, recovering) {
                        Ok(value) => value,
                        Err(e) if e.retryable_conflict() || e.code.starts_with("storage") => {
                            return Err(e);
                        }
                        Err(_) => None,
                    })
                else {
                    continue;
                };
                let passed = match assessment.outcome {
                    EvaluationOutcome::Failed if recovering.is_some() => false,
                    EvaluationOutcome::Passed if recovering.is_none() => true,
                    _ => continue,
                };
                let Some((pointer, equals)) = proof["handler"]
                    .as_str()
                    .and_then(crate::handler_semantics)
                    .and_then(|s| s.verifier)
                    .and_then(|v| v.sample_predicate())
                else {
                    continue;
                };
                if assessment.observation["owner_id"] != task.owner_id
                    || assessment
                        .observation
                        .pointer(pointer)
                        .is_none_or(|v| (*v == equals) != passed)
                {
                    continue;
                }
                let state = self.store.configuration_snapshot()?;
                let current = adoption::current(&state.state, project)?;
                if !adoption::unchanged_inputs(&state.state, p, current)? {
                    continue;
                }
                let inputs = task
                    .inputs
                    .iter()
                    .filter(|(key, _)| {
                        task.plan
                            .document
                            .inputs
                            .get(*key)
                            .is_some_and(|v| v.provided_by.is_none())
                    })
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect::<BTreeMap<_, _>>();
                if inputs.is_empty() {
                    continue;
                }
                let case = ImprovementVerificationCase {
                    key: configuration_hash(&(&task.owner_id, &proof["call_id"])),
                    inputs,
                    baseline_passes: Some(passed),
                    class: None,
                    checks: vec![ImprovementOutputCheck {
                        step: p.failure_step.clone(),
                        port: target.failure_evidence_port.clone(),
                        pointer: pointer.into(),
                        equals,
                        op: CheckOp::Equals,
                    }],
                };
                let origin = json!({"kind":"workflow_failure","workflow_ref":task.workflow_ref,
                "step":p.failure_step,"execution_id":proof["execution_id"],"input_digest":proof["input_digest"],
                "observed_at":now(),"instance_id":root.record.id,"agent_ref":p.skill_agent(),"owner_id":task.owner_id,
                "work_configuration_ref":task.plan.work_configuration_ref,"plan_revision_id":author.plan_revision_id,
                "failure":{"kind":"business","code":FAILURE,"source_ref":proof["call_id"],"message":assessment.reason},
                "test_evidence":proof});
                batch.reads = batch.reads.merge(witness.versions().iter().cloned())?;
                (origin, case)
            };
            let key = pool_id(row);
            let saved = one(self.store.as_ref(), "governance", &key)?;
            let mut ledger = if saved.value.is_some() {
                restored(self, &saved)?
            } else {
                let mut ledger = record(
                    POOL,
                    project.clone(),
                    Scope::project(project),
                    "独立业务样本".into(),
                    1,
                    None,
                    json!(Pool::default()),
                    false,
                );
                ledger.id = key;
                ledger
            };
            require(
                ledger.r#type == POOL && ledger.scope == root.record.scope,
                "取样范围不匹配",
            )?;
            let mut pool =
                Pool::deserialize(&ledger.data).map_err(|e| err("storage", e.to_string()))?;
            // One immutable marker per failed owner and authorization revision.
            // Keep the pool bounded even if the number of failed tasks grows.
            let marker_id = format!(
                "{FAILED_OWNER}:{}",
                configuration_hash(&(&ledger.scope, &ledger.id, &task.owner_id))
            );
            let marker = one(self.store.as_ref(), "governance", &marker_id)?;
            batch.reads = batch.reads.merge([version(&marker)])?;
            let sample = Example {
                owner: task.owner_id.clone(),
                origin,
                case,
            };
            if pool.observe(sample, marker.value.is_some()) {
                let mut excluded = record(
                    FAILED_OWNER,
                    project.clone(),
                    ledger.scope.clone(),
                    "发生过独立检查失败的工作".into(),
                    1,
                    None,
                    json!({"pool_id":ledger.id,"owner_id":task.owner_id}),
                    true,
                );
                excluded.id = marker_id;
                commit.insert_record(&excluded)?;
            }
            if pool.first.is_some() && pool.passed.len() >= 4 {
                let mut exposed = BTreeSet::new();
                for sample in &pool.passed {
                    let marker = one(
                        self.store.as_ref(),
                        "governance",
                        &exposure_key(&ledger.scope, &sample.case),
                    )?;
                    if marker.value.is_some() {
                        exposed.insert(sample.case.key.clone());
                    }
                    batch.reads = batch.reads.merge([version(&marker)])?;
                }
                if let Some(cases) = pool.suite(&exposed) {
                    let mut bound = (row.clone(), p.clone());
                    bound
                        .1
                        .evaluation
                        .as_ref()
                        .expect("paired evaluation")
                        .validate(&cases)?;
                    bound.1.verification_cases = cases;
                    let origin = pool.first.take().expect("original").origin;
                    let sources = batch.response.sources.len();
                    let requests = batch.response.requests.len();
                    batch.observe(
                        self,
                        project,
                        matching::Group {
                            selected: Some(&bound),
                            ..group
                        },
                        origin.clone(),
                    )?;
                    // A recovered failure has no Failed step event. Link its
                    // original execution, even when a later owner filled the pool.
                    let repair = sources::Feedback {
                        sources: batch.response.sources[sources..].to_vec(),
                        requests: batch.response.requests[requests..].to_vec(),
                        ..Default::default()
                    };
                    batch.index_origin(
                        self,
                        project,
                        &text(&origin, "execution_id")?,
                        &repair,
                        Some(&origin),
                    )?;
                }
            }
            if saved.value.is_some() {
                commit.replace_record(&saved, ledger, json!(pool))?;
            } else {
                ledger.data = json!(pool);
                commit.insert_record(&ledger)?;
            }
        }
        commit.witness(batch.reads.versions().iter().cloned())?;
        for change in batch.changes {
            commit.change(change)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example(key: &str, passed: bool) -> Example {
        Example {
            owner: key.into(),
            origin: json!({"execution_id":key}),
            case: ImprovementVerificationCase {
                key: key.into(),
                class: None,
                inputs: BTreeMap::from([("input".into(), json!(key))]),
                checks: vec![ImprovementOutputCheck {
                    step: "check".into(),
                    port: "result".into(),
                    pointer: "/pass".into(),
                    equals: json!(true),
                    op: CheckOp::Equals,
                }],
                baseline_passes: Some(passed),
            },
        }
    }
    #[test]
    fn retains_first_failure_across_recovery_and_requires_independent_tasks() {
        let mut pool = Pool::default();
        for key in ["a", "b", "a", "c"] {
            pool.observe(example(key, true), false);
        }
        pool.observe(example("original", false), false);
        pool.observe(example("original", true), false);
        pool.observe(example("other", false), false);
        let mut alias = example("alias", true);
        alias.case.inputs = example("a", true).case.inputs;
        pool.observe(alias, false);
        assert!(pool.suite(&BTreeSet::new()).is_none());
        pool.observe(example("d", true), false);
        let restored = Pool::deserialize(json!(pool)).unwrap();
        let cases = restored.suite(&BTreeSet::new()).unwrap();
        assert_eq!(cases[0].key, "original");
        assert_eq!(cases.len(), 5);
        assert!(
            cases[1..3]
                .iter()
                .all(|c| c.class == Some(EvaluationClass::Holdout))
        );
        assert!(
            cases[3..]
                .iter()
                .all(|c| c.class == Some(EvaluationClass::Retained))
        );
    }
    #[test]
    fn a_second_failed_owner_is_not_a_clean_control_after_recovery() {
        let mut pool = Pool::default();
        pool.observe(example("original", false), false);
        let marked = pool.observe(example("also_failed", false), false);
        assert!(marked);
        let mut pool = Pool::deserialize(json!(pool)).unwrap();
        for key in ["a", "b", "c", "also_failed"] {
            pool.observe(example(key, true), marked && key == "also_failed");
        }
        assert!(pool.suite(&BTreeSet::new()).is_none());
        pool.observe(example("d", true), false);
        let suite = pool.suite(&BTreeSet::new()).unwrap();
        assert_eq!(suite[0].key, "original");
        assert!(!suite.iter().any(|case| case.key == "also_failed"));
    }
    #[test]
    fn consumed_inputs_can_only_return_as_regressions() {
        let mut pool = Pool::default();
        pool.observe(example("original", false), false);
        let mut seen = BTreeSet::new();
        for key in ["a", "b", "c", "d"] {
            pool.observe(example(key, true), false);
            seen.insert(key.into());
        }
        assert!(pool.suite(&seen).is_none());
        pool.observe(example("e", true), false);
        assert!(pool.suite(&seen).is_none());
        pool.observe(example("f", true), false);
        let cases = pool.suite(&seen).unwrap();
        assert!(cases[1..3].iter().all(|c| !seen.contains(&c.key)));
        assert!(cases[3..].iter().all(|c| seen.contains(&c.key)));
    }
}
