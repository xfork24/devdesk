//! Domain-agnostic operation evidence collection, witnessing, and verification.
use crate::{
    concurrency::*,
    platform_facts::{DomainEvidenceCheck, EvidenceFact, PlatformPlan, one, restored},
    work_owners::WorkOwnerFacts,
    workflow_resources::{WorkflowResources, version},
    *,
};
use devdesk_domain::{ContextOrigin, OperationEvidence, json_pointer};
use std::collections::{BTreeMap, BTreeSet};

impl Engine {
    pub fn verify_domain_operation(
        &self,
        effect: &ConfigurationRecord,
        project: &str,
        check: &DomainEvidenceCheck,
    ) -> Result<()> {
        const PHASE: &str = "domain-authorization";
        let result = if let Some((_, result)) = self.platform_observed(effect, PHASE)? {
            result
        } else {
            let result = (|| {
                let reader = self
                    .domain_reader
                    .as_ref()
                    .ok_or_else(|| err("domain_inactive", "缺少原领域运行端"))?;
                let decision = reader
                    .read(project, &check.handler, check.input.clone())
                    .map_err(Error::technical_not_applied)?;
                if decision["allowed"] != true {
                    let mut error = err(
                        "domain_evidence_rejected",
                        decision["reason"].as_str().unwrap_or("领域拒绝操作证据"),
                    );
                    error.execution_failure = Some(ExecutionFailureDisposition {
                        kind: ExecutionFailureKind::Business,
                        effect: ExecutionFailureEffect::NotApplied,
                    });
                    return Err(error);
                }
                Ok(Some(decision))
            })()
            .map_err(|error: Error| {
                if error.execution_failure.is_some() {
                    error
                } else {
                    error.technical_not_applied()
                }
            });
            self.platform_observe(effect, PHASE, &result)?;
            result
        };
        result.map(|_| ())
    }

    pub fn witnessed_platform_evidence(
        &self,
        instance: &str,
        root: &str,
        execution: &StepExecution,
        operation: &str,
        result: &Value,
    ) -> Result<[ResourceVersion; 2]> {
        let call_id = execution
            .tool_call_id
            .as_deref()
            .ok_or_else(|| err("scope_violation", "证据缺少原平台调用身份"))?;
        let call = one(self.store.as_ref(), "governance", call_id)?;
        let row = restored(self, &call)?;
        if row.r#type == "tool_call" {
            require(
                execution.status == StepExecutionStatus::Completed
                    && row.data["status"] == "succeeded"
                    && row.data["invocation"]["tool"]["definition"]["qualified_name"] == operation
                    && (row.data["receipt"]["structured_content"] == *result
                        || row.data["receipt"] == *result),
                "外部集成证据不属于所声明的生产步骤",
            )?;
            let witness = version(&call);
            return Ok([witness.clone(), witness]);
        }
        let proof = self.platform_receipt_proof(root, operation, result)?;
        require(
            execution.status == StepExecutionStatus::Completed
                && row.r#type == "platform_call"
                && row.data["status"] == "succeeded"
                && row.data["request"]["execution_id"] == execution.id
                && row.data["request"]["instance_id"] == instance
                && row.data["handler"] == operation
                && row.data["receipt"] == *result,
            "平台证据不属于所声明的生产步骤",
        )?;
        Ok([proof, version(&call)])
    }

    /// Selects and seals the facts a contract names for an operation. Each fact is bound to
    /// the step that produced it; one from a platform operation or accepted by a human is
    /// witnessed so that it cannot be replaced.
    pub fn operation_facts(
        &self,
        binding: &OperationEvidence,
        names: &BTreeSet<String>,
        resources: &WorkflowResources,
        plan: &mut PlatformPlan,
        // Optional value that a human confirmation step must have received as an input.
        confirmed_input: Option<&Value>,
    ) -> Result<BTreeMap<String, Value>> {
        use crate::workflow_facts::FactSelection;
        let mut selection = FactSelection::default();
        for name in names {
            selection.source(&binding.sources[name].source);
        }
        let selected = resources.selected_facts(self.store.as_ref(), &selection)?;
        plan.basis = plan
            .basis
            .merge(selected.reads.versions().iter().cloned())?;
        let mut facts = BTreeMap::new();
        for name in names {
            let evidence = &binding.sources[name];
            let execution = resources
                .instance
                .steps
                .iter()
                .find(|step| step.step == evidence.source.step)
                .ok_or_else(|| err("blocked", "证据要求的步骤尚未接纳"))?;
            if execution.status == StepExecutionStatus::Skipped
                && resources
                    .instance
                    .plan
                    .document
                    .steps
                    .iter()
                    .find(|step| step.key == evidence.source.step)
                    .is_some_and(|step| step.condition != CompletionRule::Always)
            {
                continue;
            }
            require(
                execution.status == StepExecutionStatus::Completed,
                "证据要求的步骤尚未接纳",
            )?;
            let result = selected
                .facts
                .value(&evidence.source)
                .ok_or_else(|| err("blocked", "证据缺少已封存结果"))?;
            let mut fact = EvidenceFact {
                step: execution.step.clone(),
                execution_id: execution.id.clone(),
                input_digest: execution.input_digest.clone(),
                output_digest: configuration_hash(result),
                workspace_revision: execution
                    .inputs
                    .get("workspace")
                    .and_then(|value| value.get("revision"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                result: result.clone(),
                platform_operation: None,
                platform_call_id: None,
                human_confirmation: None,
                human_acknowledgements: None,
                delegate_confirmation: None,
                delegate_decision: None,
                human_exceptions: self.signed_exceptions(resources, execution, plan)?,
            };
            if let Some(producer) = &evidence.platform_operation {
                plan.basis = plan.basis.merge(self.witnessed_platform_evidence(
                    &resources.record.id,
                    &resources.instance.root_instance_id,
                    execution,
                    producer,
                    result,
                )?)?;
                fact.platform_operation = Some(producer.clone());
                fact.platform_call_id = execution.tool_call_id.clone();
            }
            if evidence.human_confirmation {
                let saved =
                    self.witnessed_confirmation(resources, execution, confirmed_input, plan)?;
                let (id, data) = (text(&saved, "id")?, &saved["data"]);
                if data["actor"]["kind"] == "delegate" {
                    fact.delegate_confirmation = Some(id);
                    fact.delegate_decision = Some(crate::approval::decision::delegated_fact(
                        &data["opinion"],
                        &data["actor"]["on_behalf_of"],
                    ));
                } else {
                    fact.human_confirmation = Some(id);
                    fact.human_acknowledgements = data["acknowledgements"].is_array().then(|| {
                        json!({"subject_id":data["operator"]["subject_id"],
                                "reason":data["reason"],"items":data["acknowledgements"]})
                    });
                }
            }
            facts.insert(name.clone(), json!(fact));
        }
        Ok(facts)
    }

    /// The work a workflow belongs to, as a contract's context may read it: a domain
    /// entity as the package wrote it, any other owner as it is stored.
    fn owner_value(&self, owner: &str, project: &str) -> Result<Value> {
        let facts = WorkOwnerFacts::read(self.store.as_ref(), owner)?;
        if facts.owner.resource.kind == "governance"
            && let Some(entity) = domain_entities::extract(&facts.owner, project)?
        {
            return Ok(entity);
        }
        Ok(facts.owner.value.clone().unwrap_or(Value::Null))
    }

    /// What the verifier of a contract receives: the contract, the guarded operation, the
    /// fields the contract declares and where each comes from, and the sealed facts.
    #[allow(clippy::too_many_arguments)]
    pub fn operation_evidence_input(
        &self,
        contract: &str,
        operation: &str,
        binding: &OperationEvidence,
        resources: &WorkflowResources,
        owner: &str,
        arguments: Option<&Value>,
        platform: &Value,
        facts: BTreeMap<String, Value>,
    ) -> Result<Value> {
        let mut context = serde_json::Map::new();
        for (field, source) in &binding.context {
            let origin = match source.from {
                ContextOrigin::Owner => self.owner_value(owner, &resources.instance.project_id)?,
                ContextOrigin::Input => resources
                    .instance
                    .inputs
                    .get(source.port.as_deref().unwrap_or_default())
                    .cloned()
                    .unwrap_or(Value::Null),
                ContextOrigin::Arguments => arguments.cloned().unwrap_or(Value::Null),
                ContextOrigin::Platform => platform.clone(),
            };
            context.insert(
                field.clone(),
                json_pointer(&origin, &source.pointer)
                    .cloned()
                    .unwrap_or(Value::Null),
            );
        }
        Ok(json!({"contract":contract,"operation":operation,"context":context,"facts":facts}))
    }

    pub(crate) fn completion_evidence_input(
        &self,
        contract: &str,
        binding: &OperationEvidence,
        resources: &WorkflowResources,
        facts: BTreeMap<String, Value>,
        plan: &mut PlatformPlan,
    ) -> Result<Value> {
        let mut input = self.operation_evidence_input(
            contract,
            "$completion",
            binding,
            resources,
            &resources.instance.owner_id,
            None,
            &Value::Null,
            facts,
        )?;
        let from_operation =
            |origin| matches!(origin, ContextOrigin::Arguments | ContextOrigin::Platform);
        if !binding
            .context
            .values()
            .any(|source| from_operation(source.from))
        {
            return Ok(input);
        }

        // Workflow completion has no operation arguments of its own. When its
        // facts include a witnessed guarded platform operation, inherit
        // Arguments/Platform context from that operation's verified intent.
        let Some((guarded_operation, receipt)) = input["facts"].as_object().and_then(|facts| {
            facts.values().find_map(|fact| {
                let op = fact["platform_operation"].as_str()?;
                binding
                    .checks
                    .contains_key(op)
                    .then_some((op.to_owned(), fact))
            })
        }) else {
            return Ok(input);
        };
        let call_row = one(
            self.store.as_ref(),
            "governance",
            &text(receipt, "platform_call_id")?,
        )?;
        let call = restored(self, &call_row)?;
        let request: crate::platform_tools::PlatformToolRequest =
            serde_json::from_value(call.data["request"].clone())
                .map_err(|error| err("storage", error.to_string()))?;
        let effect_row = one(
            self.store.as_ref(),
            "governance",
            &text(&call.data, "effect_id")?,
        )?;
        let effect = restored(self, &effect_row)?;
        require(
            call.r#type == "platform_call"
                && call.data["status"] == "succeeded"
                && call.data["receipt"] == receipt["result"]
                && effect.r#type == "platform_effect_intent"
                && effect.immutable
                && effect.definition_id == call.id
                && effect.scope == call.scope
                && effect.data["request_digest"] == configuration_hash(&request),
            "完成流程缺少匹配的原始受守卫操作意图",
        )?;
        let original: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
            .map_err(|error| err("storage", error.to_string()))?;
        let check = original
            .domain_checks
            .iter()
            .find(|check| {
                check.handler == binding.verifier
                    && check.input["contract"] == contract
                    && check.input["operation"] == guarded_operation
            })
            .ok_or_else(|| err("blocked", "原始受守卫意图缺少验证上下文"))?;
        plan.basis = plan
            .basis
            .merge([version(&call_row), version(&effect_row)])?;
        for (field, source) in &binding.context {
            if from_operation(source.from) {
                input["context"][field] = check.input["context"][field].clone();
            }
        }
        Ok(input)
    }

    pub(crate) fn prepare_operation_evidence(
        &self,
        contract: &str,
        binding: &OperationEvidence,
        request: &PlatformToolRequest,
        resources: &WorkflowResources,
        plan: &mut PlatformPlan,
    ) -> Result<DomainEvidenceCheck> {
        let operation = &request.definition.qualified_name;
        let names = binding
            .checks
            .get(operation)
            .ok_or_else(|| err("configuration_required", "操作缺少冻结的领域证据声明"))?;
        let facts = self.operation_facts(binding, names, resources, plan, None)?;
        Ok(DomainEvidenceCheck {
            handler: binding.verifier.clone(),
            input: self.operation_evidence_input(
                contract,
                operation,
                binding,
                resources,
                &request.owner_id,
                Some(&request.arguments),
                &Value::Null,
                facts,
            )?,
        })
    }

    /// Verify an immutable output before spending its one human confirmation.
    /// This is a read-only package call during command preparation. No write
    /// transaction is open. The output and step versions guard the later commit.
    pub(crate) fn verify_confirmation(
        &self,
        commit: &mut crate::workflow_commits::WorkflowCommit<'_>,
        resources: &WorkflowResources,
        reason: &Value,
        delegated: Option<&Value>,
    ) -> Result<()> {
        let execution = &resources.execution;
        for (contract, binding) in &resources.instance.plan.document.operation_evidence {
            let Some(names) = binding.checks.get("$confirmation") else {
                continue;
            };
            let name = names
                .first()
                .ok_or_else(|| err("invalid_workflow", "缺少人工确认产物"))?;
            let evidence = &binding.sources[name];
            if evidence.source.step != execution.step {
                continue;
            }
            let mut selection = crate::workflow_facts::FactSelection::default();
            selection.source(&evidence.source);
            let selected = resources.selected_facts(self.store.as_ref(), &selection)?;
            commit.witness(selected.reads.versions().iter().cloned())?;
            let result = selected
                .facts
                .value(&evidence.source)
                .ok_or_else(|| err("blocked", "无法核对本次签署的产物"))?;
            let mut fact = json!({"step":execution.step,"execution_id":execution.id,
                "input_digest":execution.input_digest,"output_digest":configuration_hash(result),"result":result});
            if let Some(decision) = delegated {
                fact["delegate_decision"] = decision.clone();
            }
            let items = &commit.command.payload["acknowledgements"];
            if !items.is_null() {
                fact["human_acknowledgements"] = json!({
                  "subject_id": commit.context.operator_identity().map(|op|&op.subject_id),
                  "reason": reason, "items":items
                });
            }
            // The future guarded operation has no arguments yet. Disclose
            // only inputs declared by the frozen contract for this instance.
            let mut context = serde_json::Map::new();
            for (key, source) in &binding.context {
                if matches!(source.from, ContextOrigin::Input) {
                    let value = source
                        .port
                        .as_ref()
                        .and_then(|port| resources.instance.inputs.get(port))
                        .and_then(|v| json_pointer(v, &source.pointer))
                        .cloned()
                        .unwrap_or(Value::Null);
                    context.insert(key.clone(), value);
                }
            }
            self.read_evidence_decision(
                &resources.instance.project_id,
                &binding.verifier,
                json!({"contract":contract,"operation":"$confirmation","context":context,"facts":{name:fact}}),
            )?;
        }
        Ok(())
    }

    pub(crate) fn read_evidence_decision(
        &self,
        project: &str,
        verifier: &str,
        input: Value,
    ) -> Result<Value> {
        let reader = self
            .domain_reader
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "缺少原领域运行端"))?;
        let decision = reader.read(project, verifier, input)?;
        if decision["allowed"] != true {
            return Err(err(
                "domain_evidence_rejected",
                decision["reason"].as_str().unwrap_or("领域证据核对未通过"),
            ));
        }
        Ok(decision)
    }

    /// The decision that accepted exactly this execution's output without overriding
    /// anything: a person's signature, or a manager's under a silent grant.
    fn witnessed_confirmation(
        &self,
        resources: &WorkflowResources,
        execution: &StepExecution,
        confirmed_input: Option<&Value>,
        plan: &mut PlatformPlan,
    ) -> Result<Value> {
        require(
            execution.status == StepExecutionStatus::Completed
                && confirmed_input
                    .is_none_or(|value| execution.inputs.values().any(|input| input == value)),
            "人工审核未绑定当前确切输入",
        )?;
        let confirmations = one(self.store.as_ref(), "workflow_confirmations", &execution.id)?;
        plan.basis = plan.basis.merge([version(&confirmations)])?;
        let confirmation = self
            .standing_confirmation(
                &resources.instance.root_instance_id,
                &confirmations,
                execution,
                |row| row["data"]["override_completion"] != true,
            )?
            .ok_or_else(|| err("permission_denied", "缺少办法核对当前版本的 Human 决定"))?;
        // The accepted decision belongs to this execution in the frozen plan.
        require(
            resources
                .instance
                .steps
                .iter()
                .any(|step| step.id == execution.id),
            "人工决定执行身份不符",
        )?;
        Ok(confirmation)
    }

    /// Exceptions a person signed to refused reviews this result rests on. Only a review
    /// whose policy allows it has one, and only for exactly the output that was refused.
    fn signed_exceptions(
        &self,
        resources: &WorkflowResources,
        execution: &StepExecution,
        plan: &mut PlatformPlan,
    ) -> Result<BTreeMap<String, Value>> {
        let document = &resources.instance.plan.document;
        let step = document
            .steps
            .iter()
            .find(|step| step.key == execution.step)
            .ok_or_else(|| err("storage", "步骤合同缺失"))?;
        let ancestors = document.ancestors(step);
        let mut signed = BTreeMap::new();
        for policy in document.review_policies.values().filter(|policy| {
            policy.allow_human_approval
                && (policy.review_step == execution.step
                    || ancestors.contains(policy.review_step.as_str()))
        }) {
            let Some(review) = resources.instance.steps.iter().find(|step| {
                step.step == policy.review_step && step.status == StepExecutionStatus::Completed
            }) else {
                continue;
            };
            let confirmations = one(self.store.as_ref(), "workflow_confirmations", &review.id)?;
            plan.basis = plan.basis.merge([version(&confirmations)])?;
            let Some(saved) = self.standing_confirmation(
                &resources.instance.root_instance_id,
                &confirmations,
                review,
                |row| {
                    row["data"]["manual_approval"] == true
                        && row["data"]["actor"]["kind"] != "delegate"
                },
            )?
            else {
                continue;
            };
            signed.insert(
                review.step.clone(),
                json!({"confirmation_ref":saved["id"],"execution_id":review.id,
                    "subject_id":saved["data"]["operator"]["subject_id"],
                    "reason":saved["data"]["reason"]}),
            );
        }
        Ok(signed)
    }

    /// The first stored confirmation of exactly this output whose authority holds.
    pub(crate) fn standing_confirmation(
        &self,
        root: &str,
        confirmations: &ResourceSnapshot,
        execution: &StepExecution,
        eligible: impl Fn(&Value) -> bool,
    ) -> Result<Option<Value>> {
        for row in confirmations
            .value
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if row["data"]["input_digest"] == execution.input_digest
                && row["data"]["outputs"] == json!(execution.outputs)
                && eligible(row)
                && self.confirmation_stands(root, &row["data"], execution)?
            {
                return Ok(Some(row.clone()));
            }
        }
        Ok(None)
    }
}
