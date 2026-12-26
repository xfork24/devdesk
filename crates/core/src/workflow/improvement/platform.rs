//! Platform changes enter a pre-authorized delivery workflow and retain its sealed receipt.
use super::*;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PlatformTarget {
    pub(super) entity_type_ref: Id,
    #[serde(default)]
    pub(super) package_digest: Option<String>,
    pub(super) delivery_workflow_ref: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) release: Option<release::ReleaseGrant>,
}

impl PlatformTarget {
    pub(super) fn validate(
        &self,
        catalog: &ProjectState,
        scope: &Scope,
        proposal: &ConfigurationRecord,
    ) -> Result<()> {
        let delivery = reference(catalog, &self.delivery_workflow_ref, "workflow", scope)?;
        require(
            delivery.data["outputs"]["result"].is_object(),
            "交付流程须声明正式结果",
        )?;
        let workflow = catalog.resolve_workflow_source(proposal)?;
        let registration = workflow.steps.iter().find(|step| step.key == "register");
        require(
            registration.is_some_and(|step| {
                matches!(&step.executor, StepExecutor::Tool { tool_ref, arguments, .. }
                    if catalog.configuration(tool_ref).is_ok_and(|tool|
                        tool.data["qualified_name"] == "entities.create")
                    && matches!(arguments.get("type_ref"), Some(InputBinding::Constant { value })
                        if value == &self.entity_type_ref))
            }),
            "平台改进必须预先绑定立项对象与正式交付流程",
        )
    }

    pub(super) fn binding(
        &self,
        engine: &Engine,
        project: &str,
    ) -> Result<crate::DomainWorkflowBinding> {
        let binding = engine
            .domain_reader
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "平台改进需要已激活的交付领域包"))?
            .workflow_binding(project, &self.entity_type_ref, &self.delivery_workflow_ref)?
            .ok_or_else(|| err("configuration_required", "交付对象类型未登记此工作流"))?;
        require(
            self.package_digest
                .as_ref()
                .is_none_or(|digest| *digest == binding.digest),
            "平台交付领域包已变化，请重新授权",
        )?;
        Ok(binding)
    }

    pub(super) fn registered_work(&self, receipt: &Value) -> Result<Value> {
        let row = receipt["created"]
            .as_array()
            .filter(|rows| rows.len() == 1)
            .and_then(|rows| rows.first())
            .filter(|row| {
                row["type_ref"] == self.entity_type_ref && row["work_ref"]["kind"] == "entity"
            })
            .ok_or_else(|| err("invalid_output", "平台改进缺少授权立项的独立回执"))?;
        Ok(row["work_ref"].clone())
    }
}

// The planner is a separate principal. Its submission can recover a delivery
// only through the immutable reservation written by the coordinator.
impl ImprovementLaunch {
    pub(crate) fn reserve_delivery(
        &self,
        commit: &mut WorkflowCommit<'_>,
        plan: &ConfigurationRecord,
        controller: &str,
        instance: &str,
        expires_at: u64,
    ) -> Result<()> {
        let mut data = self.request.data.clone();
        require(
            self.run == ImprovementRun::Delivery
                && data["status"] == "delivering"
                && data["delivery_execution_id"].is_null()
                && data["delivery_planning"].is_null()
                && data["delivery_work"]["id"] == plan.definition_id
                && data["policy_revision"] == self.policy.revision
                && data["policy"]["selection_ref"] == plan.data["configuration"]
                && data["policy"]["platform"]["delivery_workflow_ref"] == self.workflow_ref,
            "改进请求与全自动交付规划不匹配",
        )?;
        data["delivery_planning"] = json!({
            "request_id":plan.id, "request_digest":plan.content_hash, "controller_id":controller,
            "instance_id":instance,"expires_at":expires_at,
            "baseline_ref":self.workflow_ref, "selection_ref":plan.data["configuration"]
        });
        commit.replace_record(&self.selected, self.request.clone(), data)
    }

    pub(crate) fn resume_delivery(
        engine: &Engine,
        commit: &mut WorkflowCommit<'_>,
        proposal: &crate::auto_planning::Proposal,
        project: &str,
        work: &str,
        request_id: &str,
    ) -> Result<Self> {
        let selected = one(engine.store.as_ref(), "governance", request_id)?;
        let request = restored(engine, &selected)?;
        let data = &request.data;
        let link = &data["delivery_planning"];
        let policy = one(
            engine.store.as_ref(),
            "governance",
            &policy_key(project, &text(data, "policy_id")?),
        )?;
        let current: ImprovementPolicy = restored(engine, &policy)?.decode()?;
        let target = current
            .platform
            .as_ref()
            .ok_or_else(|| err("permission_denied", "委托不允许源码交付"))?;
        let binding = target.binding(engine, project)?;
        require(
            request.r#type == REQUEST
                && request.scope == Scope::project(project)
                && data["status"] == "delivering"
                && data["delivery_execution_id"].is_null()
                && data["delivery_work"]["id"] == work
                && data["delivery_work"]["project"] == project
                && current.enabled
                && !current.matching.expired(now())
                && data["policy_revision"] == policy.revision
                && data["policy"] == json!(current)
                && link["selection_ref"] == data["policy"]["selection_ref"]
                && link["baseline_ref"] == target.delivery_workflow_ref
                && link["request_id"] == proposal.request["request_id"]
                && link["request_digest"] == proposal.request["request_digest"]
                && link["instance_id"] == proposal.instance
                && link["controller_id"] == proposal.controller.resource.id
                && json!(proposal.domain) == json!(binding),
            "规划已失效或不属于原改进交付授权",
        )?;
        commit.witness([version(&selected), version(&policy)])?;
        Ok(Self {
            selected,
            request,
            policy,
            workflow_ref: target.delivery_workflow_ref.clone(),
            run: ImprovementRun::Delivery,
        })
    }
}
