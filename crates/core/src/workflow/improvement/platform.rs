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
