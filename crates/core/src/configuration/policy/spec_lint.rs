//! A single structural checker for authoring previews and accepted immutable values.
use crate::*;

const INVALID_DELIVERY: &str = "规范结构检查未通过: ";

// Keep the original checker report on the execution. Its checks array can
// consume the whole retry excerpt before the field error appears.
pub(crate) fn retry_diagnostic(message: &str) -> Option<String> {
    let report: Value = serde_json::from_str(message.strip_prefix(INVALID_DELIVERY)?).ok()?;
    if report["checker"] != SPEC_CHECKER_ID || report["structure_valid"] != false {
        return None;
    }
    let delivery = report["delivery_ref"].as_str()?;
    let schema = report["format_schema_error"]["message"]
        .as_str()
        .unwrap_or_default();
    let failed = report["checks"]
        .as_array()?
        .iter()
        .filter(|check| check["passed"] == false)
        .filter_map(|check| check["key"].as_str())
        .take(16)
        .collect::<Vec<_>>();
    if schema.is_empty() && failed.is_empty() {
        return None;
    }
    Some(format!(
        "请按冻结声明修正 outputs 中的交付值 {delivery}。分别核对交付值和外层封套各自的必填字段。{schema}{}",
        if failed.is_empty() {
            String::new()
        } else {
            format!(" 未通过的检查项：{}", failed.join("、"))
        }
    ))
}

#[test]
fn retry_diagnostic_preserves_the_field_error_after_a_long_review() {
    let report = json!({"checker":SPEC_CHECKER_ID,"delivery_ref":"sample.review:1",
        "structure_valid":false,"checks":[{"name":"x".repeat(4096),"passed":null},{"key":"evidence","passed":false}],
        "format_schema_error":{"message":"缺少必填字段 summary"}});
    let message = format!("{INVALID_DELIVERY}{report}");
    assert!(
        !message
            .chars()
            .take(2048)
            .collect::<String>()
            .contains("summary")
    );
    let hint = retry_diagnostic(&message).unwrap();
    for name in ["sample.review:1", "summary", "evidence", "outputs"] {
        assert!(hint.contains(name));
    }
    assert!(!hint.contains("xxxx"));
    assert_eq!(retry_diagnostic("plain failure"), None);
}
pub(crate) fn step_content_checks(
    instance: &ConfiguredWorkflowInstance,
    step: &StepDefinition,
) -> Result<Vec<ContentCheckDefinition>> {
    step.spec_refs
        .iter()
        .map(|reference| {
            instance
                .plan
                .definitions
                .get(reference)
                .ok_or_else(|| err("configuration_required", "步骤 Spec 不在冻结闭包中"))?
                .decode::<ConfiguredSpecification>()
                .map(|s| s.checks)
        })
        .collect::<Result<Vec<_>>>()
        .map(|checks| checks.into_iter().flatten().collect())
}
impl Engine {
    pub fn lint_specification_value(
        &self,
        spec: &ConfiguredSpecification,
        reference: &str,
        value: &Value,
    ) -> Result<Value> {
        spec.validate()?;
        require(
            serde_json::to_vec(value)
                .map_err(|e| err("invalid_value", e.to_string()))?
                .len()
                <= SPEC_VALUE_LIMIT,
            "检查内容超过 8 MiB",
        )?;
        let mut checks = Vec::new();
        let mut valid = true;
        for check in &spec.checks {
            let passed = check
                .assertion
                .as_ref()
                .map(|assertion| assertion.evaluate(value))
                .transpose()?;
            valid &= passed != Some(false);
            checks.push(json!({"spec_ref":reference,"key":check.key,"name":check.name,"kind":if check.assertion.is_some(){"machine"}else{"semantic"},"passed":passed,"evidence_required":check.evidence_required,"status":if passed.is_none(){"requires_judgment"}else if passed==Some(true){"passed"}else{"failed"}}));
        }
        Ok(
            json!({"checker":SPEC_CHECKER_ID,"value_digest":configuration_hash(value),"structure_valid":valid,"semantic_quality":"requires_judgment","checks":checks}),
        )
    }
    pub fn lint_delivery_value(
        &self,
        s: &ProjectState,
        delivery: &ConfigurationRecord,
        value: &Value,
    ) -> Result<Value> {
        require(delivery.r#type == "delivery_type", "需要精确交付类型")?;
        let definition: DeliveryTypeDefinition = delivery.decode()?;
        s.validate_delivery_specs(&delivery.refs, &definition, &delivery.scope)?;
        let structural = self.validate_configured_value(&definition, value);
        let mut checks = Vec::new();
        let mut valid = structural.is_ok();
        let references = reference_list(&delivery.refs, "spec_refs")?;
        require(references.len() <= 64, "一次最多关联 64 份规范")?;
        let mut machine_checks = 0usize;
        let value_bytes = serde_json::to_vec(value)
            .map_err(|e| err("invalid_value", e.to_string()))?
            .len();
        for reference in references {
            let source = s.configuration(&reference)?;
            let spec: ConfiguredSpecification = source.decode()?;
            machine_checks += spec.checks.iter().filter(|c| c.assertion.is_some()).count();
            require(
                machine_checks <= 128
                    && machine_checks.saturating_mul(value_bytes) <= 32 * 1024 * 1024,
                "结构检查工作量超出边界",
            )?;
            let result = self.lint_specification_value(&spec, &reference, value)?;
            valid &= result["structure_valid"] == true;
            checks.extend(result["checks"].as_array().into_iter().flatten().cloned());
        }
        Ok(
            json!({"checker":SPEC_CHECKER_ID,"delivery_ref":delivery.id,"spec_refs":reference_list(&delivery.refs,"spec_refs")?,"value_digest":configuration_hash(value),"structure_valid":valid,"semantic_quality":"requires_judgment","checks":checks,"format_schema_error":structural.err()}),
        )
    }
    pub(crate) fn enforce_delivery_value(
        &self,
        s: &ProjectState,
        delivery: &ConfigurationRecord,
        value: &Value,
    ) -> Result<Value> {
        let report = self.lint_delivery_value(s, delivery, value)?;
        require(
            report["structure_valid"] == true,
            format!("{INVALID_DELIVERY}{report}"),
        )?;
        Ok(report)
    }
    pub fn specification_lint(&self, p: &Value) -> Result<Value> {
        let value = p
            .get("value")
            .ok_or_else(|| err("invalid_params", "需要待检查内容"))?;
        if let Some(reference) = p["delivery_ref"].as_str() {
            let catalog = self.store.configuration_snapshot()?;
            return self.lint_delivery_value(
                &catalog.state,
                catalog.state.configuration(reference)?,
                value,
            );
        }
        if let Some(delivery) = p.get("delivery") {
            let source: SourceDefinition = serde_json::from_value(delivery.clone())
                .map_err(|e| err("invalid_params", e.to_string()))?;
            let record = source.into_record()?;
            let catalog = self.store.configuration_snapshot()?;
            return self.lint_delivery_value(&catalog.state, &record, value);
        }
        let spec: ConfiguredSpecification = serde_json::from_value(p["specification"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        self.lint_specification_value(&spec, "unpublished-draft", value)
    }
}
