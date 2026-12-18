//! Pin H2 and H3 to the actual build delivery. A deterministic rebuild can
//! produce the same archive bytes from a different engineering revision.
use super::*;
use devdesk_core::workflow_delegation as ledger;
use devdesk_domain::{StepExecution, domain_entity_key};

pub(super) fn bound(
    engine: &Engine,
    h: &WorkflowHeaderFacts,
    decision: &StepExecution,
) -> Result<ExtensionRecord> {
    let manifest = restored(
        engine,
        &one(
            engine.store.as_ref(),
            "governance",
            &format!("workflow-inputs:{}", decision.id),
        )?,
    )?;
    require(
        manifest.immutable
            && manifest.r#type == "workflow_input_manifest"
            && manifest.data["execution_id"] == decision.id,
        "签署缺少原执行的冻结输入",
    )?;
    let mut matched = None;
    for step in &h.instance.steps {
        if step.status != StepExecutionStatus::Completed
            || !h.instance.plan.document.steps.iter().any(|s| s.key == step.step && matches!(
                &s.executor, devdesk_domain::StepExecutor::Tool{tool_ref,..} if matches!(tool_ref.as_str(),"builtin-tool-package-prepare:1"|"builtin-tool-package-prepare:2")
            ))
        {
            continue;
        }
        let key = format!("build:{}:{}", h.record.id, step.id);
        let Some(row) = engine.store.extension_state_get(NS, &key)? else {
            continue;
        };
        let Some(output) = step.outputs.get("result") else {
            continue;
        };
        if !receives_signed_value(&manifest.data, output, &configuration_hash(&row.value)) {
            continue;
        }
        let original = restored(engine, &one(engine.store.as_ref(), "governance", output)?)?;
        require(
            matched.is_none()
                && row.value["build_id"] == key
                && original.immutable
                && original.r#type == "workflow_output"
                && original.data["execution_id"] == step.id
                && original.data["value"] == row.value,
            "签署必须对应唯一且完整的原构建交付",
        )?;
        matched = Some(row);
    }
    matched.ok_or_else(|| err("invalid_params", "签署未绑定本次有效的试装候选，请重新核对"))
}

pub(super) fn accepted(
    engine: &Engine,
    h: &WorkflowHeaderFacts,
    tag: &str,
    candidate: &Value,
) -> Result<()> {
    let decision = h
        .instance
        .steps
        .iter()
        .find(|s| {
            s.status == StepExecutionStatus::Completed
                && h.instance
                    .plan
                    .document
                    .steps
                    .iter()
                    .any(|d| d.key == s.step && d.tags.iter().any(|t| t == tag))
        })
        .ok_or_else(|| err("invalid_params", "缺少已完成的候选签署步骤"))?;
    require(
        bound(engine, h, decision)?.value == *candidate,
        "已签构建交付与当前候选不同，请重新验收",
    )
}

// Read the versions *before* validating. If an offer arrives or a repair
// replaces this revision during a signature, its commit must conflict.
pub(super) fn guards(engine: &Engine, root: &str, route: &Value) -> Result<Vec<ResourceVersion>> {
    let mut keys = vec![format!("root:{root}")];
    if route["route"] == "delegated" {
        keys.push(format!("out:{}", text(route, "delegation_id")?));
    }
    let mut reads = Vec::with_capacity(keys.len());
    for key in keys {
        let revision = ledger::get(engine, &key)?.map_or(0, |row| row.revision);
        reads.push(ResourceVersion {
            resource: ResourceKey::extension_state(ledger::NAMESPACE, &key),
            revision,
        });
    }
    if route["route"] == "delegated" {
        let ticket = ledger::item(engine, &format!("out:{}", text(route, "delegation_id")?))?.value;
        let basis = &ticket["source_basis"];
        if basis.get("authorization_digest").is_some() {
            reads.push(ResourceVersion {
                resource: ResourceKey::new(
                    "governance",
                    domain_entity_key(text(&ticket, "source")?, text(basis, "confirmation_id")?),
                ),
                revision: 1,
            });
        }
    }
    ledger::require_settled(engine, root)?;
    super::super::handoff::require_current(engine, root, route)?;
    Ok(reads)
}
// The approval screen also presents free text. A signed pilot is selected by
// the frozen baseline, never by the identity of the build or trial project.
// The caller already guards the ticket revision for the signature commit.
pub(super) fn check_release_summary(
    engine: &Engine,
    source: &str,
    candidate: &Value,
    decision: &Value,
) -> Result<()> {
    let summary = decision["summary"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let pilot = candidate["baseline"]["pilot"].as_str();
    let check = |project: &str| {
        require(
            project.is_empty()
                || Some(project) == pilot
                || !summary.contains(&project.to_ascii_lowercase()),
            "上线摘要引用了非试点的接入、试装或受托项目编号。请退回运营岗，根据实际目标重写。新建试点签署前没有项目编号",
        )
    };
    check(source)?;
    if let Some(trial) = candidate["trial"]["trial"]["project_id"]
        .as_str()
        .or_else(|| candidate["trial"]["project"].as_str())
    {
        check(trial)?;
    }
    let route = &candidate["implementation"];
    if route["route"] == "delegated" {
        let ticket = ledger::item(engine, &format!("out:{}", text(route, "delegation_id")?))?;
        check(text(&ticket.value["request"], "destination")?)?;
    }
    Ok(())
}

