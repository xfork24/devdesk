//! Build, trial, promote and verify the hand-off using the same package bytes.
//! The role initiating the service never gets an administrative browser token.
use super::*;
use crate::material_processor::{execute, python, sdk_root};
use devdesk_core::{
    Engine, ExtensionRecord, PlatformToolRequest,
    extension_runtime::{WorkflowHeaderFacts, now, one, restored},
};
use devdesk_domain::{MaterialRef, Result, StepExecutionStatus, configuration_hash, require};
#[cfg(test)]
use std::path::PathBuf;
use std::{fs, process::Command as Process};

const NS: &str = "devdesk.release.v1";

#[cfg(test)]
mod controller_tests;

fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value[name]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| err("invalid_params", format!("发布缺少 {name}")))
}
fn storage(e: impl std::fmt::Display) -> Error {
    err("storage", e.to_string())
}

fn confirmation(
    engine: &Engine,
    step: &devdesk_domain::StepExecution,
) -> Result<(ResourceVersion, Option<Value>)> {
    let approvals = one(engine.store.as_ref(), "workflow_confirmations", &step.id)?;
    let signed = approvals
        .value
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter()
                .find(|r| {
                    (r["data"]["actor"]["kind"] == "human"
                        || delegate::valid(engine, step, &r["data"]))
                        && r["data"]["input_digest"] == step.input_digest
                        && r["data"]["outputs"] == json!(step.outputs)
                        && r["data"]["override_completion"] != true
                })
                .cloned()
        });
    Ok((devdesk_core::extension_runtime::version(&approvals), signed))
}

fn approved(engine: &Engine, root: &str, tag: &str) -> Result<(String, Value)> {
    let h = WorkflowHeaderFacts::read(engine, root)?;
    require_active(&h)?;
    signed_output(engine, &h, tag)
}

/// The workflow is waiting for a person, not stopped: paused (a takeover, an
/// operator pause) or failed at a step that can still be retried. Only a
/// cancellation ends it, so only a cancellation may block the release.
fn waiting_for_recovery(engine: &Engine, root: &str) -> Result<bool> {
    let h = WorkflowHeaderFacts::read(engine, root)?;
    Ok(!cancelled(&h)
        && (h.instance.paused || matches!(h.instance.status, StepExecutionStatus::Failed)))
}

fn cancelled(h: &WorkflowHeaderFacts) -> bool {
    h.instance.cancel_requested || matches!(h.instance.status, StepExecutionStatus::Cancelled)
}

/// A handed-over or rolled-back job never moves again on its own.
fn finished(job: &Value) -> bool {
    matches!(job["state"].as_str(), Some("handed_over" | "rolled_back"))
}

fn stopped(h: &WorkflowHeaderFacts) -> bool {
    h.instance.cancel_requested
        || matches!(
            h.instance.status,
            StepExecutionStatus::Cancelled | StepExecutionStatus::Failed
        )
}

pub(super) fn require_active(h: &WorkflowHeaderFacts) -> Result<()> {
    require(!h.instance.paused && !stopped(h), "执行已停止或暂停")
}

fn signed_output(engine: &Engine, h: &WorkflowHeaderFacts, tag: &str) -> Result<(String, Value)> {
    let mut selected = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .filter(|s| s.tags.iter().any(|t| t == tag));
    let step = selected
        .next()
        .ok_or_else(|| err("permission_denied", "缺少签署节点"))?;
    require(
        selected.next().is_none()
            && step.confirmation == devdesk_domain::ConfirmationPolicy::Human
            && !step.allow_completion_override,
        "签署配置不唯一或可覆盖",
    )?;
    let execution = h
        .instance
        .steps
        .iter()
        .find(|s| s.step == step.key && s.status == StepExecutionStatus::Completed)
        .ok_or_else(|| err("permission_denied", "人审尚未完成"))?;
    let proof = confirmation(engine, execution)?.1.ok_or_else(|| {
        err(
            "permission_denied",
            "未找到与输入和完整交付一致的真人签署或受托决定",
        )
    })?;
    decisions::active(engine, text(&proof, "id")?)?;
    let output = execution
        .outputs
        .get("result")
        .ok_or_else(|| err("storage", "缺少受审输出"))?;
    let output = restored(engine, &one(engine.store.as_ref(), "governance", output)?)?;
    require(
        output.immutable
            && output.r#type == "workflow_output"
            && output.data["execution_id"] == execution.id,
        "签署输出来源不符",
    )?;
    if coverage::required(h, execution) {
        coverage::check(engine, h, execution, &output.data["value"])?;
    }
    Ok((text(&proof, "id")?.to_owned(), output.data["value"].clone()))
}

pub(in crate::domains) mod acceptance_criteria;
pub(in crate::domains) mod addenda;
mod batches;
mod candidates;
pub(in crate::domains) mod case_files;
pub(super) mod case_kinds;
mod coverage;
pub(crate) mod decisions;
mod delegate;
pub(super) mod delivered;
mod dispatch;
#[cfg(test)]
pub(in crate::domains) use dispatch::scene;
pub(in crate::domains) mod evidence;
pub(super) mod extension;
pub(crate) mod feedback;
mod first_order;
mod gaps;
pub(in crate::domains) mod handover;
pub(crate) mod holdout;
mod impact;
pub(super) mod kept_holdout;
pub(crate) mod lifecycle;
pub(crate) mod opinion;
mod quality;
pub(super) mod receipt;
pub(crate) mod retests;
mod review_cache;
pub(in crate::domains) mod rules;
pub(super) mod sealed;
mod service_trial;
#[cfg(test)]
pub(in crate::domains) mod shipped;
pub(in crate::domains) mod verdicts;
use impact::{fingerprint, report_config};

fn verify_audit(result: &Value, manifest: &Value, expected: &Value, day: &Value) -> Result<()> {
    let trial = &result["trial"];
    let audit = &trial["audit"];
    let inputs = expected
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| m["sha256"].clone())
        .collect::<Vec<_>>();
    require(
        !inputs.is_empty()
            && audit["verified"] == true
            && result["verified"] == true
            && audit["inputs"] == json!(inputs)
            && trial["input_digests"] == audit["inputs"]
            && audit["day"] == *day
            && audit["sha256"] == result["sha256"]
            && audit["row_count"] == result["row_count"]
            && trial["artifact_sha256"] == result["sha256"]
            && trial["archive_sha256"] == manifest["archive_sha256"]
            && trial["package_digest"] == manifest["archive_sha256"]
            && trial["origin"]["root_id"] == trial["execution_id"]
            && trial["execution_id"].is_string()
            && trial["standard_ref"] == manifest["defaults"]["standard_ref"]
            && trial["workflow_ref"] == manifest["defaults"]["workflow_ref"]
            && audit["plan_digest"] == manifest["plan_digest"],
        "独立核验与获批原件、试装执行或正式候选不符",
    )
}

/// The finished step whose result keeps a decision from being offered: what the
/// evidence list of a held step names, or what the opinion holds responsible.
pub(super) fn failed_trial_producer(
    workspace: &Workspace,
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
) -> Option<String> {
    let step = &resources.execution;
    // Evidence the build should have left is made by the build, not by the delivery,
    // whatever ended the step that waits for it.
    if let Some(producer) = dispatch::producer(workspace, engine, resources) {
        return Some(producer);
    }
    if step.status == StepExecutionStatus::WaitingConfirmation {
        let judged = opinion::recent(workspace, engine, resources).ok()??;
        return opinion::producer(&judged, &resources.instance);
    }
    if !(step.status == StepExecutionStatus::Failed
        && step
            .failure
            .as_ref()
            .is_some_and(|f| f.code == "needs_manager"))
        || !resources.instance.plan.document.steps.iter().any(|s| {
            s.key == step.step
                && s.tags
                    .iter()
                    .any(|tag| tag == "required-decision:acceptance")
        })
    {
        return None;
    }
    let h = WorkflowHeaderFacts {
        record: resources.record.clone(),
        instance: resources.instance.clone(),
        header: resources.header.clone(),
    };
    let candidate = candidates::bound(engine, &h, step).ok()?;
    if quality::passed(&candidate.value) {
        return None;
    }
    // The delivery itself was accepted, so the build has nothing to repeat.
    implementing(
        &h.instance.plan.document.steps,
        h.instance
            .steps
            .iter()
            .map(|s| (s.id.as_str(), s.step.as_str(), &s.status)),
    )
}

fn implementing<'a>(
    steps: &[devdesk_domain::StepDefinition],
    mut executions: impl Iterator<Item = (&'a str, &'a str, &'a StepExecutionStatus)>,
) -> Option<String> {
    let step = steps.iter().find(|s| {
        s.tags
            .iter()
            .any(|t| t == "decision-source:current-definition")
    })?;
    executions
        .find(|(_, key, status)| *key == step.key && **status == StepExecutionStatus::Completed)
        .map(|(id, _, _)| id.to_owned())
}

#[cfg(test)]
#[test]
fn a_missed_hold_out_goes_back_to_the_step_that_delegated_the_work() {
    let steps: Vec<devdesk_domain::StepDefinition> = serde_json::from_value(json!([
        {"key":"make","name":"make","stage":"s","executor":{"type":"agent","role_ref":"r:1"},
            "tags":["decision-source:current-definition"]},
        {"key":"build","name":"build","stage":"s","executor":{"type":"agent","role_ref":"r:1"}}]))
    .unwrap();
    let runs = [
        ("old", "make", "failed"),
        ("made", "make", "completed"),
        ("built", "build", "completed"),
    ]
    .map(|(id, step, status)| (id, step, serde_json::from_value(json!(status)).unwrap()));
    assert_eq!(
        implementing(
            &steps,
            runs.iter().map(|(id, step, status)| (*id, *step, status))
        ),
        Some("made".to_owned())
    );
    assert_eq!(implementing(&steps[1..], std::iter::empty()), None);
}

/// Why a waiting decision may not be offered to anyone. The manager gets the
/// items to rework instead, whether or not a rework is already running.
pub(super) fn confirmation_block_reason(
    workspace: &Workspace,
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
) -> Option<String> {
    if resources.execution.status != StepExecutionStatus::WaitingConfirmation {
        return None;
    }
    match opinion::recent(workspace, engine, resources) {
        Ok(judged) => judged
            .filter(opinion::rejects)
            .map(|judged| opinion::rework(&judged)),
        Err(error) => Some(format!(
            "验收意见暂时无法生成，请稍后重新读取，不要返工：{}",
            error.message
        )),
    }
}

pub(super) fn rework_block_reason(
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
) -> Result<Option<String>> {
    handover::closed(engine, resources)
}

pub(super) fn step_external_block_reason(
    workspace: &Workspace,
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
) -> Option<String> {
    lifecycle::delegation_authorization_block_reason(workspace, engine, resources)
        .or_else(|| dispatch::held(workspace, engine, resources).map(|held| held.reason))
}

pub(super) fn step_external_block_details(
    workspace: &Workspace,
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
) -> Option<Value> {
    lifecycle::delegation_authorization_block_details(workspace, engine, resources)
        .or_else(|| dispatch::details(workspace, engine, resources))
}

// Check a pending managed decision before accepting a human signature.
// Completed decisions still use the ordinary command replay path.
pub(super) fn preconfirm(
    workspace: &Workspace,
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
    payload: &Value,
) -> Result<Vec<ResourceVersion>> {
    let h = WorkflowHeaderFacts {
        record: resources.record.clone(),
        instance: resources.instance.clone(),
        header: resources.header.clone(),
    };
    let project = &h.instance.project_id;
    let root = h.record.id.as_str();
    let step = &resources.execution;
    let Some(tag) = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.key == step.step)
        .and_then(|s| {
            s.tags
                .iter()
                .find_map(|tag| tag.strip_prefix("required-decision:"))
        })
    else {
        return Ok(Vec::new());
    };
    let needs_audit = matches!(tag, "requirements" | "definition") && coverage::required(&h, step);
    let needs_preview = tag == "requirements"
        && (needs_audit
            || h.instance.plan.document.steps.iter().any(|s| {
                s.key == step.step
                    && s.tags
                        .iter()
                        .any(|t| t == "decision-preview:material.process")
            }));
    if !matches!(tag, "acceptance" | "release") && !needs_preview && !needs_audit {
        return Ok(Vec::new());
    }
    let out = step
        .outputs
        .get("result")
        .ok_or_else(|| err("storage", "缺少待签署的验收或上线输出"))?;
    let value = restored(engine, &one(engine.store.as_ref(), "governance", out)?)?;
    let decision = &value.data["value"];
    if needs_preview || needs_audit {
        require(
            payload["outputs"] == json!(step.outputs)
                && payload["input_digest"] == step.input_digest
                && decision["complete"] == true
                && decision["open"].as_array().is_some_and(Vec::is_empty)
                && decision["coverage"].as_array().is_some_and(|rows| {
                    !rows.is_empty()
                        && rows.iter().all(|row| match row {
                            Value::String(line) => !line.trim().is_empty(),
                            Value::Object(item) => !item.is_empty(),
                            _ => false,
                        })
                }),
            "请核对本次完整需求的依据、未决事项及签署版本",
        )?;
        if needs_audit {
            coverage::check(engine, &h, step, decision)?;
            if lifecycle::managed(&h) {
                lifecycle::validate_definition(
                    workspace,
                    engine,
                    &h.instance.plan.document.steps,
                    step,
                    decision,
                )?;
            }
            if h.instance.plan.document.steps.iter().any(|s| {
                s.key == step.step && s.tags.iter().any(|t| t == "decision-extension:baseline")
            }) {
                extension::preconfirm(workspace, engine, step, decision)?;
            }
        }
        if !needs_preview {
            return Ok(Vec::new());
        }
        // Use the exact same sealed references and receipt as the business
        // preview. Never accept a model's own assertion that the run worked.
        let preview = crate::material_processor::process(
            engine,
            project,
            &json!({
                "command_id":format!("preview-{out}"),"operation":"preview",
                "day":decision["day"],"plan":decision["plan"],"materials":decision["materials"]
            }),
        )?;
        require(
            preview["row_count"].as_u64().is_some_and(|n| n > 0)
                && preview["plan_digest"].as_str().is_some_and(is_digest),
            "签署前须通过实际样本试算",
        )?;
        return Ok(Vec::new());
    }
    if !holdout::managed(&h)
        && !holdout::required(&h)
        && engine
            .store
            .extension_state_list(NS, Some(&format!("build:{root}:")), 1)?
            .is_empty()
    {
        return Ok(Vec::new());
    }
    let managed = lifecycle::managed(&h);
    let (proof, requirements) = approved(engine, root, lifecycle::decision_tag(managed))?;
    let build = candidates::bound(engine, &h, step)?;
    let candidate = &build.value;
    require(quality::passed(candidate), quality::refusal(candidate))?;
    if managed && tag == "release" {
        candidates::release_fields(candidate, decision)?;
    }
    rules::Rule::E5.require(
        candidate["requirements"] == proof
            && candidate["archive"]["sha256"] == decision["archive_sha256"]
            && if tag == "acceptance" {
                candidate["sample"]["sha256"] == decision["sample_sha256"]
            } else {
                candidate["baseline"] == decision["baseline"]
                    && candidate["review_digest"] == decision["review_digest"]
                    && candidate["title"] == decision["title"]
                    && candidate["domain"] == decision["domain"]
            },
        "待签内容与受管候选不符，请重新核对",
    )?;
    let mut reads = if managed {
        let service = candidate["plan"]["kind"] == "service";
        if tag == "acceptance" {
            if service {
                service_trial::current(workspace, engine, candidate)?;
            }
            lifecycle::check_trial(engine, candidate, &requirements)?;
            dispatch::check_report(
                &h.instance.plan.document.steps,
                &step.step,
                candidate,
                decision,
            )?;
        } else {
            // H2 judged the trial. H3 only finds out whether something it rests
            // on moved: the trust store, a returned counterexample, the target.
            if service {
                service_trial::trusted_now(workspace, engine, candidate)?;
                service_trial::pilot_idle(workspace, candidate)?;
            }
            lifecycle::check_retests(engine, candidate, &requirements)?;
        }
        lifecycle::check_decision(tag, decision, candidate)?;
        lifecycle::check_baseline(workspace, &requirements, candidate)?;
        Vec::new()
    } else {
        verify_audit(
            &candidate["trial"],
            &candidate["manifest"],
            &requirements["materials"],
            &requirements["day"],
        )?;
        holdout::require_passed(engine, root, &h, &proof, candidate)?
    };
    reads.push(decisions::active(engine, &proof)?);
    reads.push(ResourceVersion {
        resource: ResourceKey::extension_state(NS, &build.key),
        revision: build.revision,
    });
    reads.extend(candidates::guards(
        engine,
        root,
        &candidate["implementation"],
    )?);
    if tag == "acceptance" {
        require(
            decision["passed"] == true
                && decision["checks"].as_array().is_some_and(|c| !c.is_empty()),
            "未通过独立验收",
        )?;
        return Ok(reads);
    }
    if managed
        || h.instance.plan.document.steps.iter().any(|s| {
            s.key == step.step
                && s.tags
                    .iter()
                    .any(|t| t == "decision-requirements:requirements")
        })
    {
        let basis = signed_requirements_input(engine, root, &step.id)?;
        require(
            basis["confirmation_id"] == proof
                && decision["requirements_confirmation"] == proof
                && decision["open"].as_array().is_some_and(Vec::is_empty),
            "预演未核对当前需求签署或仍有未决上线条件，请由运营重新核实",
        )?;
    }
    candidates::check_release_summary(engine, project, candidate, decision)?;
    if candidate["plan"]["kind"] == "service" {
        crate::services::release::preflight(
            &candidate["baseline"],
            &candidate["plan"],
            &crate::services::release::in_flight(workspace, &candidate["baseline"])?,
            &candidate["steady_services"],
        )?;
    } else {
        impact::check_pilot_driver(workspace, &candidate["baseline"])?;
    }
    let (h2, accepted) = approved(engine, root, "required-decision:acceptance")?;
    candidates::accepted(engine, &h, "required-decision:acceptance", candidate)?;
    reads.push(decisions::active(engine, &h2)?);
    require(
        candidate["signature"] == "trusted"
            && accepted["passed"] == true
            && accepted["archive_sha256"] == candidate["archive"]["sha256"]
            && accepted["sample_sha256"] == candidate["sample"]["sha256"],
        "已验收候选与上线版本不同或签名不可信",
    )?;
    require(
        fingerprint(
            workspace,
            text(candidate, "domain")?,
            text(candidate, "title")?,
        )? == candidate["baseline"],
        "项目范围、活动版本或所选配置在预演后已变化，请重新预演再签署",
    )?;
    Ok(reads)
}

fn verify_definition_offer(
    input: &Value,
    arguments: &Value,
    id: &str,
    definition: &Value,
) -> Result<()> {
    require(
        input["confirmation"] == id
            && input["definition"] == *definition
            && definition["complete"] == true
            && definition["open"].as_array().is_some_and(Vec::is_empty)
            && lifecycle::relevant(definition, "domain")
            && text(input, "destination")? == text(arguments, "destination")?,
        "委托须匹配已签署的完整领域定义、待开发项和目标项目",
    )
}

#[cfg(test)]
#[test]
fn signed_definition_offer_checks_content_receipt_and_destination() {
    let definition = json!({"complete":true,"open":[],"blueprint":{"items":[{"method":"domain"}]}});
    let input = json!({"confirmation":"H1","definition":definition,"destination":"engineering"});
    let offer = json!({"destination":"engineering"});
    verify_definition_offer(&input, &offer, "H1", &definition).unwrap();
    for field in ["confirmation", "definition", "destination"] {
        let mut forged = input.clone();
        forged[field] = json!("different");
        assert!(verify_definition_offer(&forged, &offer, "H1", &definition).is_err());
    }
}

pub(super) fn check_other_entry(engine: &Engine, request: &PlatformToolRequest) -> Result<()> {
    let member = WorkflowHeaderFacts::read(engine, &request.instance_id)?;
    let root = WorkflowHeaderFacts::read(engine, &member.instance.root_instance_id)?;
    require(!lifecycle::managed(&root), "接入研发授权仅限领域包工程入口")
}

pub(super) fn require_implementation_approval(
    engine: &Engine,
    request: &PlatformToolRequest,
) -> Result<Option<devdesk_core::workflow_delegation::OfferBasis>> {
    let member = WorkflowHeaderFacts::read(engine, &request.instance_id)?;
    let root = WorkflowHeaderFacts::read(engine, &member.instance.root_instance_id)?;
    if lifecycle::managed(&root) {
        return lifecycle::offer(engine, &member, &root, request).map(Some);
    }
    if root
        .instance
        .plan
        .document
        .steps
        .iter()
        .any(|s| s.tags.iter().any(|t| t == "decision-source:definition"))
    {
        // A separate engineering run cannot infer approval from its caller's text.
        let execution = member
            .instance
            .steps
            .iter()
            .find(|s| s.id == request.step_execution_id())
            .ok_or_else(|| err("permission_denied", "无法核对委托步骤"))?;
        require(
            member.instance.plan.document.steps.iter().any(|s| {
                s.key == execution.step && s.tags.iter().any(|t| t == "decision-source:definition")
            }),
            "此步骤不能委托研发",
        )?;
        let input = execution
            .inputs
            .get("request")
            .ok_or_else(|| err("permission_denied", "缺少已确认的研发输入"))?;
        let (id, definition) = approved(
            engine,
            text(input, "definition_root")?,
            "required-decision:definition",
        )?;
        verify_definition_offer(input, &request.arguments, &id, &definition)?;
        let receipt = restored(engine, &one(engine.store.as_ref(), "governance", &id)?)?;
        let output = text(&receipt.data["outputs"], "result")?;
        let mut value = json!({"confirmation_id":id,"output_id":output,"digest":configuration_hash(&definition)});
        if let Some(change) = definition.get("extension") {
            value["extension"] = change.clone();
        }
        super::handoff::require_new_revision(engine, &root.record.id, &request.arguments, &value)?;
        return Ok(Some(devdesk_core::workflow_delegation::OfferBasis {
            value,
            guards: vec![decisions::active(engine, &id)?],
        }));
    }
    if root
        .instance
        .plan
        .document
        .steps
        .iter()
        .any(|s| s.tags.iter().any(|t| t == "required-decision:requirements"))
    {
        let basis =
            signed_requirements_input(engine, &root.record.id, request.step_execution_id())?;
        super::handoff::require_new_revision(engine, &root.record.id, &request.arguments, &basis)?;
        let guard = decisions::active(engine, text(&basis, "confirmation_id")?)?;
        return Ok(Some(devdesk_core::workflow_delegation::OfferBasis {
            value: basis,
            guards: vec![guard],
        }));
    }
    Ok(None)
}

/// Tie a dependent step to the exact signed output that the execution
/// actually received, including for older tickets without a cached basis.
pub(super) fn signed_requirements_input(
    engine: &Engine,
    root: &str,
    execution: &str,
) -> Result<Value> {
    let h = WorkflowHeaderFacts::read(engine, root)?;
    require_active(&h)?;
    signed_input(engine, &h, execution)
}

/// The same for work that is already delivered. A workflow that waits for a
/// person or for a retry keeps what it received; only a cancellation ends it.
pub(super) fn received_requirements(
    engine: &Engine,
    h: &WorkflowHeaderFacts,
    execution: &str,
) -> Result<Value> {
    require(!cancelled(h), "流程已取消")?;
    signed_input(engine, h, execution)
}

pub(super) use super::protocol::SOURCE_RECOVERY;

// A step may fail to deliver its own output after issuing an offer. Only the
// scheduler can wait for recovery, never a new offer, signature or release.
pub(super) fn validate_ticket_source(
    engine: &Engine,
    root: &str,
    execution: &str,
    ticket: &Value,
) -> Result<()> {
    let h = WorkflowHeaderFacts::read(engine, root)?;
    let run = &h.instance;
    let basis = signed_input(engine, &h, execution)?;
    check_ticket_authority(
        ticket,
        &basis,
        &run.status,
        run.paused,
        run.cancel_requested,
    )
}

/// Whether a delegation's stored source basis is still the current signed one.
/// The acceptance criteria are written once into the contract and never
/// recomputed, so they are not compared: a Host upgrade that writes criteria
/// differently must not invalidate a delegation already in flight.
pub(super) fn same_basis(stored: &Value, current: &Value) -> bool {
    let without = |basis: &Value| {
        let mut basis = basis.clone();
        if let Some(object) = basis.as_object_mut() {
            object.remove("acceptance_criteria");
        }
        basis
    };
    without(stored) == without(current)
}

#[test]
fn a_rewritten_criteria_format_does_not_invalidate_a_delegation_in_flight() {
    let stored = json!({"digest":"d","contract":{"service":"s"},"acceptance_criteria":{"service":{"dependencies":[]}}});
    let mut current = stored.clone();
    current["acceptance_criteria"] = json!({"service":{}});
    assert!(same_basis(&stored, &current));
    current["digest"] = json!("other");
    assert!(!same_basis(&stored, &current));
}

fn check_ticket_authority(
    ticket: &Value,
    basis: &Value,
    status: &StepExecutionStatus,
    paused: bool,
    cancelling: bool,
) -> Result<()> {
    require(
        same_basis(&ticket["source_basis"], basis),
        "签署依据或授权已失效",
    )?;
    require(
        !cancelling && *status != StepExecutionStatus::Cancelled,
        "执行已停止",
    )?;
    if paused
        || matches!(
            status,
            StepExecutionStatus::Failed | StepExecutionStatus::NeedsReconciliation
        )
    {
        require(
            matches!(
                ticket["status"].as_str(),
                Some(
                    "offered"
                        | "received"
                        | "ready"
                        | "starting"
                        | "running"
                        | "blocked"
                        | "waiting_input"
                        | "answer_pending"
                        | "reported"
                        | "accepted"
                )
            ) && devdesk_core::workflow_delegation::within_deadline(ticket, now()),
            "委托已停止或过期",
        )?;
        return Err(err(SOURCE_RECOVERY, "接入流程待恢复，暂缓委托"));
    }
    Ok(())
}

fn signed_input(engine: &Engine, h: &WorkflowHeaderFacts, execution: &str) -> Result<Value> {
    let managed = lifecycle::managed(h);
    let (confirmation_id, h1) = signed_output(engine, h, lifecycle::decision_tag(managed))?;
    require(
        h1["complete"] == true && h1["open"].as_array().is_some_and(Vec::is_empty),
        "已签需求存在未决事项",
    )?;
    let confirmation = restored(
        engine,
        &one(engine.store.as_ref(), "governance", &confirmation_id)?,
    )?;
    let output = text(&confirmation.data["outputs"], "result")?;
    let manifest = restored(
        engine,
        &one(
            engine.store.as_ref(),
            "governance",
            &format!("workflow-inputs:{execution}"),
        )?,
    )?;
    let digest = configuration_hash(&h1);
    require(
        confirmation.immutable
            && confirmation.r#type == "workflow_confirmation"
            && manifest.immutable
            && manifest.r#type == "workflow_input_manifest"
            && manifest.data["execution_id"] == execution
            && receives_signed_value(&manifest.data, output, &digest),
        "原执行未收到本版完整签署需求，请复核后重新派发",
    )?;
    let mut value = json!({"confirmation_id":confirmation_id,"output_id":output,"digest":digest});
    if managed {
        if let Some(contract) = h1.get("contract") {
            value["contract"] = contract.clone();
            value["public_blueprint"] = public_blueprint(&h1["blueprint"]);
            if let Some(mut criteria) =
                acceptance_criteria::state(&retests::effective(engine, &confirmation_id, &h1)?.0)
            {
                // The implementer runs the same cases: the files they submit
                // travel with the contract, read once from the sealed materials.
                if criteria["verification"].is_object() {
                    criteria["verification"] = case_files::resolve_public(
                        engine,
                        &h.instance.project_id,
                        &criteria["verification"],
                    )?;
                }
                // The package and service names the requester chose travel
                // with the criteria: both sides check the built package.
                value["acceptance_criteria"] = acceptance_criteria::written(
                    criteria,
                    acceptance_criteria::requested_naming(h.instance.inputs.get("request")),
                    sealed::statements(&h1),
                    sealed::without_answers(
                        &h1,
                        addenda::collected(engine, &h.record.id, &confirmation_id)?,
                    ),
                );
            }
        }
        if let Some(extension) = h1.get("extension") {
            value["extension"] = extension.clone();
        }
        if let Some(grant) = lifecycle::authorization(engine, &h.record.id, &confirmation_id)? {
            value["authorization_digest"] = json!(configuration_hash(&grant));
        }
    }
    Ok(value)
}

/// Only public identifiers and dependencies belong in a redistributable ZIP.
/// H1 evidence, input text and acceptance examples stay in the source project.
fn public_blueprint(plan: &Value) -> Value {
    let items=plan["items"].as_array().into_iter().flatten().map(|item|{
        let safe_refs = |list:&Value| list.as_array().into_iter().flatten().filter_map(Value::as_str)
            .filter(|id|id.len()<=180 && id.bytes().all(|c|c.is_ascii_alphanumeric()||b"-._:".contains(&c)))
            .map(str::to_owned).collect::<Vec<_>>();
        let id=&item["id"];
        json!({"id":id,"title":id,"method":item["method"],"owner":"业务负责人",
               "evidence":"原签署定义","acceptance":"按已签服务契约验收","links":safe_refs(&item["links"]),"refs":safe_refs(&item["refs"])})
    }).collect::<Vec<Value>>();
    json!({"domain":plan["domain"],"revision":plan["revision"],"mode":plan["mode"],"items":items})
}

#[test]
fn the_public_blueprint_carries_no_customer_evidence() {
    let source = json!({"domain":"test","revision":1,"mode":"light","items":[
        {"id":"D01.a","method":"domain","title":"private title","owner":"private person","evidence":"private source","acceptance":"private case","links":["D02.a"],"refs":["test.flow:2","/private/document.pdf"]},
        {"id":"D04.b","method":"workflow","title":"private flow","owner":"private person","evidence":"private source","acceptance":"private case","links":[],"refs":["builtin-tool-material-process:4"]}
    ]});
    let public = public_blueprint(&source);
    assert_eq!(public["items"][0]["refs"], json!(["test.flow:2"]));
    assert!(!public.to_string().contains("private"));
}

// Agent inputs store the materialized digest. Tool arguments refer directly
// to the immutable output checked by approved(), without a second value copy.
fn receives_signed_value(manifest: &Value, output: &str, digest: &str) -> bool {
    let entire = |source: &Value| source["port"] == "result" && source["pointer"] == "";
    manifest["targets"].as_array().is_some_and(|targets| {
        targets.iter().any(|t| {
            t["origin_ref"] == output
                && t["binding"]["type"] == "source"
                && entire(&t["binding"]["source"])
                && t["value_digest"] == digest
        })
    }) || manifest["executor_inputs"].as_array().is_some_and(|args| {
        args.iter()
            .any(|a| a["origin_ref"] == output && entire(&a["binding"]))
    })
}

#[test]
fn signed_inputs_require_the_full_current_immutable_output() {
    let source = json!({"port":"result","pointer":"","step":"requirements"});
    let mut agent = json!({"targets":[{"origin_ref":"current","binding":{"type":"source","source":source},"value_digest":"right"}]});
    let mut worker = json!({"executor_inputs":[{"origin_ref":"current","binding":source}]});
    for manifest in [&agent, &worker] {
        assert!(receives_signed_value(manifest, "current", "right"));
        assert!(!receives_signed_value(manifest, "stale", "right"));
    }
    assert!(!receives_signed_value(&agent, "current", "stale"));
    agent["targets"][0]["binding"]["source"]["pointer"] = json!("/plan");
    worker["executor_inputs"][0]["binding"]["pointer"] = json!("/plan");
    for manifest in [&agent, &worker] {
        assert!(!receives_signed_value(manifest, "current", "right"));
    }
}

fn implementation(engine: &Engine, request: &PlatformToolRequest) -> Result<Option<Value>> {
    use devdesk_core::workflow_delegation as ledger;
    let route = &request.arguments["implementation"];
    let root = &request.instance_id;
    require(
        route["evidence"].as_array().is_some_and(|a| !a.is_empty()),
        "缺少实现依据",
    )?;
    super::handoff::require_current(engine, root, route)?;
    match text(route, "route")? {
        "direct" => {
            ledger::require_settled(engine, root)?;
            Ok(None)
        }
        "delegated" => {
            let id = text(route, "delegation_id")?;
            let row = ledger::item(engine, &format!("out:{id}"))?;
            let ticket = &row.value;
            let report = &ticket["report"];
            let artifact = &report["package"];
            require(
                ticket["root"] == *root
                    && ticket["source"] == request.project_id
                    && super::handoff::managed(&ticket["request"]["entry"])
                    && ticket["report_digest"] == configuration_hash(report)
                    && report["status"] == "completed"
                    && artifact["archive_sha256"] == artifact["archive"]["sha256"]
                    && artifact["request_revision"] == ticket["request"]["revision"]
                    && artifact["commit"].is_string(),
                "受托制品、原请求或工程证据不一致",
            )?;
            if ticket["status"] == "reported" && ticket["request"]["entry"] == super::handoff::ENTRY
            {
                ledger::review(
                    engine,
                    id,
                    row.revision,
                    "package.prepare",
                    text(ticket, "report_digest")?,
                )?;
            } else {
                require(ticket["status"] == "accepted", "受托制品尚未交付")?;
            }
            ledger::require_settled(engine, root)?;
            Ok(Some(artifact.clone()))
        }
        _ => Err(err("invalid_params", "未知实现路径")),
    }
}

/// The trust the delegation entry declared, as recorded on this side's ticket
/// when the recipient received it. Without a delegation there is nothing to trust.
fn delegated_trust(
    engine: &Engine,
    request: &PlatformToolRequest,
) -> Result<super::protocol::Trust> {
    use devdesk_core::workflow_delegation as ledger;
    let route = &request.arguments["implementation"];
    if route["route"] != "delegated" {
        return Ok(super::protocol::Trust::External);
    }
    let ticket = ledger::item(engine, &format!("out:{}", text(route, "delegation_id")?))?;
    Ok(super::protocol::Trust::of(&ticket.value["entry_trust"]))
}

/// The acceptance criteria this build is held to: the ones stored with the
/// delegation when it was requested, or, with no delegation, the Host states
/// them from the same signed definition.
fn acceptance_for(
    engine: &Engine,
    request: &PlatformToolRequest,
    definition: &Value,
) -> Result<Option<Value>> {
    use devdesk_core::workflow_delegation as ledger;
    let route = &request.arguments["implementation"];
    if route["route"] == "delegated" {
        let ticket = ledger::item(engine, &format!("out:{}", text(route, "delegation_id")?))?;
        let stored = &ticket.value["source_basis"]["acceptance_criteria"];
        require(stored.is_object(), "委托缺少验收标准，请重新发起委托")?;
        acceptance_criteria::validate(stored)?;
        return Ok(Some(stored.clone()));
    }
    let stated = acceptance_criteria::state(definition);
    if let Some(criteria) = &stated {
        acceptance_criteria::validate(criteria)?;
    }
    Ok(stated)
}

/// The reason goes into the step, where the person who decides about a retry reads it.
fn failed_trial(error: &Value) -> Error {
    let reason = error["message"].as_str().unwrap_or("试装没有给出原因");
    let at = error["location"].as_str().filter(|at| !at.is_empty());
    let at = at.map(|at| format!("（{at}）")).unwrap_or_default();
    err("blocked", format!("隔离环境试装失败：{reason}{at}")).with_context("trial", error.clone())
}

fn isolated_trial(
    engine: &Engine,
    project: &str,
    p: &Value,
    build: &Value,
    archive: &std::path::Path,
    expected: Option<&MaterialRef>,
) -> Result<(Value, MaterialRef)> {
    let refs: Vec<MaterialRef> = serde_json::from_value(p["materials"].clone()).map_err(storage)?;
    require(
        (2..=3).contains(&refs.len()),
        "试装需要两份样本，可附带模板",
    )?;
    let mut files = vec![];
    for file in refs {
        require(
            file.project_id == project
                && (expected.is_some() || !file.purpose.starts_with("holdout:")),
            "样本不属于当前项目",
        )?;
        let data = engine.read_material(&file)?;
        files.push(
            json!({"name":file.name,"sha256":file.sha256,"content_base64":STANDARD.encode(data)}),
        )
    }
    let sdk = sdk_root()?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let root = archive
        .parent()
        .ok_or_else(|| err("storage", "缺少试装目录"))?;
    let mut trial = Process::new(python(&sdk));
    trial
        .env_clear()
        .env("PATH", path)
        .env("LANG", "en_US.UTF-8")
        .env("DEVDESK_SDK", &sdk)
        .env("DEVDESK_PYTHON", python(&sdk))
        .env("HOME", root)
        .args(["-E", "-B"])
        .arg(sdk.join("lib/materials/trial.py"))
        .envs(devdesk_adapters::local_ocr::trial_env())
        .current_dir(root);
    // Managed workers may require the same local Docker daemon as this Host.
    // Do not inherit remote endpoints, contexts or registry credentials.
    if let Some(endpoint) = crate::material_processor::docker_endpoint() {
        trial.env("DOCKER_HOST", endpoint);
    }
    let host = std::env::current_exe().map_err(storage)?;
    let mut trial_input = json!({"host":host,"archive":archive,"plan":p["plan"],"materials":files,"day":p["day"],"manifest":build});
    if let Some(expected) = expected {
        require(
            expected.project_id == project && expected.purpose == "holdout:expected",
            "留验预期用途不正确",
        )?;
        let data = engine.read_material(expected)?;
        trial_input["expected"] = json!({"name":"expected.xlsx","sha256":expected.sha256,"content_base64":STANDARD.encode(data)});
    } else if batches::supported(&p["plan"]) {
        trial_input["batch_evidence"] = json!(true);
    }
    // Only the Host operator can opt into a local browser. Never accept
    // executables, web paths or launch flags from a package or its inputs.
    let web_trial =
        trial_input["batch_evidence"] == true && std::env::var_os("DEVDESK_TRIAL_WEB").is_some();
    if web_trial {
        for key in [
            "DEVDESK_TRIAL_WEB",
            "DEVDESK_TRIAL_PLAYWRIGHT",
            "DEVDESK_TRIAL_BROWSER_BIN",
            "DEVDESK_TRIAL_ROWS",
        ] {
            if let Some(value) = std::env::var_os(key) {
                trial.env(key, value);
            }
        }
    }
    let data = crate::material_processor::execute_with_timeout(
        trial,
        serde_json::to_vec(&trial_input).map_err(storage)?,
        96 * 1024 * 1024,
        std::time::Duration::from_secs(if web_trial { 300 } else { 90 }),
    )?;
    let mut reply: Value = serde_json::from_slice(&data).map_err(storage)?;
    if expected.is_some() && reply["ok"] != true {
        if reply["error"]["code"] == "holdout_difference" {
            return Err(err("holdout_difference", "与独立预期不一致")
                .with_context("location", reply["error"]["location"].clone()));
        }
        return Err(err("holdout_invalid", "留验文件或隔离试装未通过核验"));
    }
    if reply["ok"] != true {
        return Err(failed_trial(&reply["error"]));
    }
    let mut result = reply["result"].take();
    require(
        result.get("batch_evidence").is_some()
            == (expected.is_none() && batches::supported(&p["plan"])),
        "试装批次证据与所选验证范围不符",
    )?;
    require(
        web_trial == result["batch_evidence"]["resubmitted"]["web"].is_object(),
        "网页试装回执与启用范围不符",
    )?;
    let output = STANDARD
        .decode(text(&result, "output_base64")?)
        .map_err(storage)?;
    require(
        result["verified"] == true
            && result["sha256"] == MaterialRef::digest(&output)
            && result["plan_digest"] == build["plan_digest"],
        "试装结果与构建物不一致",
    )?;
    result.as_object_mut().unwrap().remove("output_base64");
    verify_audit(&result, build, &p["materials"], &p["day"])?;
    let (name, purpose) = if expected.is_some() {
        ("holdout.xlsx", "holdout:result")
    } else {
        ("trial.xlsx", "trial")
    };
    let file = engine.seal_material(project, name, purpose, &output)?;
    Ok((result, file))
}

fn build_key(request: &PlatformToolRequest) -> String {
    format!("build:{}:{}", request.instance_id, request.execution_id)
}

pub(super) fn build_receipt_key(request: &PlatformToolRequest) -> Option<ResourceKey> {
    // A build is complete only at the immutable local commit. Neither a
    // scratch archive nor a trial installation is a deployable candidate.
    (request.definition.qualified_name == "package.prepare" && request.caller.is_none())
        .then(|| ResourceKey::extension_state(NS, &build_key(request)))
}

// The local SDK build establishes the expected model and runtime. Archive
// metadata, however, must describe the actual reviewed engineering delivery.
fn candidate_archive(
    engine: &Engine,
    project: &str,
    delegated: Option<&Value>,
    bytes: &[u8],
) -> Result<MaterialRef> {
    if let Some(package) = delegated {
        let pin: MaterialRef =
            serde_json::from_value(package["archive"].clone()).map_err(storage)?;
        require(
            pin.project_id == project
                && matches!(pin.purpose.as_str(), "package" | "domain-package"),
            "试装必须使用原受托归档",
        )?;
        pin.verify(bytes)?;
        engine.validate_material(&pin)?;
        return Ok(pin);
    }
    engine.seal_material(project, "candidate.zip", "package", bytes)
}

fn bind_delegated_archive(
    build: &mut Value,
    package: &Value,
    bytes: &[u8],
    review: &Value,
) -> Result<()> {
    let digest = MaterialRef::digest(bytes);
    let size = json!(bytes.len());
    require(
        package["archive"]["size"] == size
            && package["archive"]["sha256"] == digest
            && package["archive_sha256"] == digest
            && package.get("archive_bytes").is_none_or(|n| *n == size)
            && review["package"]["digest"] == digest
            && review["package"]["id"] == build["domain"]["id"]
            && review["package"]["version"] == build["domain"]["version"]
            && review["review_digest"] == package["review_digest"]
            && package
                .get("signature")
                .is_none_or(|s| *s == review["signature"]),
        "委托制品的大小、摘要、版本或审阅凭证不符",
    )?;
    build["archive_sha256"] = json!(digest);
    build["archive_bytes"] = size;
    build["signed"] = json!(matches!(
        review["signature"]["status"].as_str(),
        Some("trusted" | "self_signed")
    ));
    build["handoff"] = package.clone();
    Ok(())
}

#[test]
fn delegated_archive_uses_the_receipted_bytes_and_preserves_the_contract() {
    let bytes = b"sealed engineering archive with extra files";
    let digest = MaterialRef::digest(bytes);
    let contract = json!({"domain":{"id":"example","version":"1.0.0"},"runtime_files":{"report":"expected"},
        "archive_sha256":MaterialRef::digest(b"local"),"archive_bytes":5,"signed":false});
    let review = json!({"package":{"id":"example","version":"1.0.0","digest":digest},
        "signature":{"status":"trusted"},"review_digest":"reviewed"});
    let package = json!({"archive":{"size":bytes.len(),"sha256":digest},"archive_sha256":digest,
        "review_digest":"reviewed","signature":review["signature"],"commit":"merged"});
    let mut result = contract.clone();
    bind_delegated_archive(&mut result, &package, bytes, &review).unwrap();
    assert_eq!(result["archive_bytes"], package["archive"]["size"]);
    assert_eq!(result["archive_sha256"], digest);
    assert_eq!(result["signed"], true);
    assert_eq!(result["handoff"], package);
    assert_eq!(result["runtime_files"], contract["runtime_files"]);
    for (field, replacement) in [
        ("/archive/size", json!(5)),
        ("/archive/sha256", contract["archive_sha256"].clone()),
        ("/archive_sha256", contract["archive_sha256"].clone()),
        ("/review_digest", json!("different")),
        ("/signature/status", json!("unsigned")),
    ] {
        let mut bad = package.clone();
        *bad.pointer_mut(field).unwrap() = replacement;
        let mut unchanged = contract.clone();
        assert!(bind_delegated_archive(&mut unchanged, &bad, bytes, &review).is_err());
        assert_eq!(unchanged, contract);
    }
    let mut other = review.clone();
    other["package"]["version"] = json!("2.0.0");
    assert!(bind_delegated_archive(&mut result, &package, bytes, &other).is_err());
}

fn prepare(workspace: &Workspace, engine: &Engine, request: &PlatformToolRequest) -> Result<Value> {
    let p = &request.arguments;
    let (proof, confirmed) = approved(
        engine,
        &request.instance_id,
        "required-decision:requirements",
    )?;
    require(
        confirmed["plan"] == p["plan"]
            && confirmed["complete"] == true
            && confirmed["materials"] == p["materials"]
            && confirmed["day"] == p["day"]
            && confirmed["coverage"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
            && confirmed["open"].as_array().is_some_and(Vec::is_empty),
        "待构建模型与已签需求不符或仍有未决项",
    )?;
    let project = &request.project_id;
    let run = &request.instance_id;
    let key = build_key(request);
    if let Some(record) = engine.store.extension_state_get(NS, &key)? {
        require(record.value["requirements"] == proof, "签署已经变化")?;
        require(
            record.value["implementation"] == p["implementation"],
            "恢复构建不能更换实现来源",
        )?;
        super::handoff::require_current(engine, run, &record.value["implementation"])?;
        holdout::enqueue(engine, run, &proof)?;
        return Ok(record.value);
    }
    let packages = workspace.domain_packages()?;
    let domain = text(&p["plan"]["domain"], "id")?;
    let linked = feedback::revision_target(workspace, engine, run, domain)?;
    let title = linked
        .as_ref()
        .map_or(text(p, "title")?, |(_, title)| title.as_str());
    let selection = fingerprint(workspace, domain, title)?;
    if let Some((project, _)) = &linked {
        require(
            selection["pilot"].as_str() == Some(project.as_str()),
            "原试点项目已变更，请重新核对关联修订",
        )?;
    }
    let artifact = implementation(engine, request)?;
    require(
        p["plan"]["compute"].get("settlement").is_none() || artifact.is_some(),
        "分组结算须使用已签收的软件团队交付包，不能直接使用未实现的模板",
    )?;
    let sdk = sdk_root()?;
    let scratch = crate::materials::scratch(engine)?;
    let root = scratch.path();
    let plan = root.join("model.json");
    fs::write(&plan, serde_json::to_vec(&p["plan"]).map_err(storage)?).map_err(storage)?;
    let archive = root.join("candidate.zip");
    let manifest = root.join("manifest.json");
    let mut command = Process::new("node");
    let path = std::env::var_os("PATH").unwrap_or_default();
    command
        .env_clear()
        .env("PATH", &path)
        .env("DEVDESK_PYTHON", python(&sdk))
        .current_dir(root)
        .arg(sdk.join("cli/devdesk-domain.mjs"))
        .arg("build-report")
        .arg(&plan)
        .arg("--out")
        .arg(&archive)
        .arg("--manifest")
        .arg(&manifest);
    if let Some(digest) = selection["active"]["digest"].as_str() {
        let previous = root.join("previous.zip");
        fs::write(&previous, packages.release_source(domain, digest)?).map_err(storage)?;
        command.arg("--previous-archive").arg(previous);
    }
    if let Some(sign) = std::env::var_os("DEVDESK_DOMAIN_SIGN_KEY") {
        command
            .arg("--sign-key")
            .arg(fs::canonicalize(sign).map_err(storage)?);
    }
    execute(command, vec![], 128 * 1024)?;
    let mut build: Value =
        serde_json::from_slice(&fs::read(&manifest).map_err(storage)?).map_err(storage)?;
    // The SDK supplies the expected contract and runtime hashes for both paths.
    // Only bytes sealed from the merged source may be trialled for delegated work.
    if let Some(package) = &artifact {
        let reference: MaterialRef =
            serde_json::from_value(package["archive"].clone()).map_err(storage)?;
        require(reference.project_id == *project, "委托制品不属于本项目")?;
        let bytes = engine.read_material(&reference)?;
        reference.verify(&bytes)?;
        bind_delegated_archive(&mut build, package, &bytes, &packages.review(&bytes)?)?;
        fs::write(&archive, bytes).map_err(storage)?;
    }
    let bytes = fs::read(&archive).map_err(storage)?;
    let domain = text(&build["domain"], "id")?;
    require(
        build["archive_sha256"] == MaterialRef::digest(&bytes)
            && build["archive_bytes"] == json!(bytes.len())
            && build["domain"] == p["plan"]["domain"],
        "实际包与构建清单不符",
    )?;
    if let Some(digest) = selection["active"]["digest"].as_str() {
        packages.check_release_successor(domain, digest, &bytes)?;
    }
    impact::validate_preflight(&selection, &build)?;
    impact::check_pilot_driver(workspace, &selection)?;
    let review = packages.review(&bytes)?;
    let (mut result, file) = isolated_trial(engine, project, p, &build, &archive, None)?;
    if batches::supported(&p["plan"]) {
        batches::seal(engine, project, &key, &proof, &mut result)?;
    }
    let package = candidate_archive(engine, project, artifact.as_ref(), &bytes)?;

    require(
        fingerprint(workspace, domain, title)? == selection,
        "试装期间项目范围或选择已变化，请重新预演",
    )?;
    let _guard = decisions::guard(run)?;
    decisions::active(engine, &proof)?;
    let prepared = json!({"build_id":key,"requirements":proof,"domain":domain,"title":title,"archive":package,
        "manifest":build,"review_digest":review["review_digest"],"signature":review["signature"]["status"],
        "baseline":selection,"trial":result,"sample":file,"plan":p["plan"],"implementation":p["implementation"]});
    let value = engine
        .store
        .extension_state_put(NS, &key, Some(0), &prepared)?
        .value;
    holdout::enqueue(engine, run, &proof)?;
    Ok(value)
}

fn verified(engine: &Engine, root: &str, candidate: &Value) -> Result<Value> {
    let stored = engine
        .store
        .extension_state_get(NS, text(candidate, "build_id")?)?
        .ok_or_else(|| err("storage", "缺少已试装候选"))?;
    devdesk_core::workflow_delegation::require_settled(engine, root)?;
    require(
        stored.value == *candidate
            && text(candidate, "build_id")?.starts_with(&format!("build:{root}:")),
        "候选已被替换",
    )?;
    super::handoff::require_current(engine, root, &candidate["implementation"])?;
    let h = WorkflowHeaderFacts::read(engine, root)?;
    let managed = lifecycle::managed(&h);
    let (h1, requirements) = approved(engine, root, lifecycle::decision_tag(managed))?;
    let (h2, acceptance) = approved(engine, root, "required-decision:acceptance")?;
    let (h3, release) = approved(engine, root, "required-decision:release")?;
    for tag in ["required-decision:acceptance", "required-decision:release"] {
        candidates::accepted(engine, &h, tag, candidate)?;
    }
    if managed {
        lifecycle::check_retests(engine, candidate, &requirements)?;
        lifecycle::check_decision("acceptance", &acceptance, candidate)?;
        lifecycle::check_decision("release", &release, candidate)?;
    } else {
        verify_audit(
            &candidate["trial"],
            &candidate["manifest"],
            &requirements["materials"],
            &requirements["day"],
        )?;
        holdout::require_passed(engine, root, &h, &h1, candidate)?;
    }
    let sha = &candidate["archive"]["sha256"];
    require(
        [&h1, &h2, &h3]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            == 3
            && candidate["requirements"] == h1
            && requirements["complete"] == true
            && (if managed {
                &requirements["verification"]
            } else {
                &requirements["plan"]
            }) == &candidate["plan"]
            && acceptance["passed"] == true
            && acceptance["checks"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
            && acceptance["archive_sha256"] == *sha
            && acceptance["sample_sha256"] == candidate["sample"]["sha256"]
            && release["archive_sha256"] == *sha
            && release["review_digest"] == candidate["review_digest"]
            && release["domain"] == candidate["domain"]
            && release["title"] == candidate["title"]
            && release["baseline"] == candidate["baseline"],
        "三次签署与受测版本、成品、项目或影响范围不匹配",
    )?;
    let decision = restored(engine, &one(engine.store.as_ref(), "governance", &h3)?)?;
    let operator = delegate::authority(&decision.data);
    require(
        decision.r#type == "workflow_confirmation"
            && decision.immutable
            && operator["grant"].is_null()
            && operator["subject_id"]
                .as_str()
                .is_some_and(|v| !v.trim().is_empty()),
        "实际激活与项目初始化必须由有权跨项目操作的上线签署人授权",
    )?;
    Ok(json!([h1, h2, h3]))
}

pub(super) fn service(
    workspace: &Workspace,
    engine: &Engine,
    request: &PlatformToolRequest,
) -> Result<Value> {
    require(
        request.caller.is_none(),
        "受管构建和发布必须使用具名工作流操作",
    )?;
    if request.definition.qualified_name == "package.prepare" {
        if lifecycle::managed(&WorkflowHeaderFacts::read(engine, &request.instance_id)?) {
            return lifecycle::prepare(workspace, engine, request);
        }
        return prepare(workspace, engine, request);
    }
    let root = &request.instance_id;
    let _guard = decisions::guard(root)?;
    let candidate = &request.arguments["candidate"];
    let approvals = verified(engine, root, candidate)?;
    require(
        candidate["signature"] == "trusted",
        "请配置受信发布签名，重新构建并核对候选",
    )?;
    let release = configuration_hash(&(root, &approvals, candidate));
    let key = format!("job:{release}");
    if engine.store.extension_state_get(NS, &key)?.is_none() {
        engine.store.extension_state_put(
            NS,
            &key,
            Some(0),
            &json!({"release_id":release,"root":root,"approvals":approvals,
            "candidate":candidate,"state":"approved","at":now()}),
        )?;
    }
    Ok(json!({"release_id":release,"state":"approved","domain":candidate["domain"]}))
}

pub(super) fn controller_status(
    engine: &Engine,
    root: &WorkflowHeaderFacts,
) -> Result<Option<Value>> {
    for def in &root.instance.plan.document.steps {
        if !matches!(&def.executor, devdesk_domain::StepExecutor::Tool { tool_ref, .. }
            if tool_ref == "builtin-tool-package-release:1")
        {
            continue;
        }
        let Some(step) = root
            .instance
            .steps
            .iter()
            .find(|s| s.step == def.key && s.outputs.contains_key("result"))
        else {
            continue;
        };
        let output = &step.outputs["result"];
        let doc = restored(engine, &one(engine.store.as_ref(), "governance", output)?)?;
        require(
            doc.immutable && doc.r#type == "workflow_output" && doc.data["execution_id"] == step.id,
            "发布回执来源不符",
        )?;
        let id = text(&doc.data["value"], "release_id")?;
        let Some(row) = engine.store.extension_state_get(NS, &format!("job:{id}"))? else {
            return Ok(None);
        };
        let mut view = controller_projection(&root.record.id, id, &row.value)?;
        if (view["state"] == "handed_over" || view["state"] == handover::REVIEW)
            && view["service"].is_object()
            && lifecycle::managed(root)
        {
            // The last step may not read arbitrary earlier outputs. Resolve the
            // original signed decision here, even when recovering an old plan.
            let (proof, report) = signed_output(engine, root, "required-decision:acceptance")?;
            attach_signed_acceptance(&mut view, &row.value, &proof, &report)?;
            view["acceptance"]["accepted_open"] = json!(handover::unreviewed(
                &root.instance.plan.document.steps,
                &row.value["candidate"],
                &report,
            ));
        }
        if view["state"] == "awaiting_first" && first_order::unattended(engine, &root.record.id)? {
            view["guidance"] = json!(
                "正式版本已生效，平台正以已签试点身份按已签输入和答复办理首单，并会取回全部正式文件。登记 workflow.controller.wait 等待，不要代为提交或补充未签的答案。"
            );
        }
        view["execution_id"] = json!(step.id);
        view["output_id"] = json!(output);
        view["revision"] = json!(row.revision);
        return Ok(Some(view));
    }
    Ok(None)
}

pub(super) fn controller_update(
    engine: &Engine,
    root: &str,
    observed: &Value,
) -> Result<Option<ResourceVersion>> {
    if observed["kind"] != "package.release" {
        return Ok(None);
    }
    let id = text(observed, "release_id")?;
    require(is_digest(id), "发布等待标识无效")?;
    let key = format!("job:{id}");
    let Some(row) = engine.store.extension_state_get(NS, &key)? else {
        return Ok(None);
    };
    Ok(
        controller_attention(root, observed, &row).then(|| ResourceVersion {
            resource: ResourceKey::extension_state(NS, &key),
            revision: row.revision,
        }),
    )
}

fn controller_attention(root: &str, observed: &Value, row: &ExtensionRecord) -> bool {
    let job = &row.value;
    job["root"] == root
        && job["release_id"] == observed["release_id"]
        && observed["revision"]
            .as_u64()
            .is_some_and(|rev| rev < row.revision)
        && job["state"] != observed["state"]
        && matches!(
            job["state"].as_str(),
            Some(
                "awaiting_first"
                    | "awaiting_discovery"
                    | handover::REVIEW
                    | "blocked"
                    | "rolled_back"
                    | "handed_over"
            )
        )
}

fn attach_signed_acceptance(
    view: &mut Value,
    job: &Value,
    proof: &str,
    report: &Value,
) -> Result<()> {
    let candidate = &job["candidate"];
    lifecycle::check_decision("acceptance", report, candidate)?;
    require(
        view["release_id"] == job["release_id"]
            && job["approvals"][1] == proof
            && report["passed"] == true
            && report["archive_sha256"].as_str().is_some_and(is_digest)
            && report["archive_sha256"] == candidate["archive"]["sha256"]
            && report["sample_sha256"].as_str().is_some_and(is_digest)
            && report["sample_sha256"] == candidate["sample"]["sha256"],
        "交接验收报告与发布签署、归档或试装回执不符",
    )?;
    let checks = report["checks"]
        .as_array()
        .ok_or_else(|| storage("缺少签署验收条目"))?;
    view["acceptance"] = json!({
        "passed":true,"build_id":report["build_id"],"archive_sha256":report["archive_sha256"],
        "sample_sha256":report["sample_sha256"],"report_sha256":configuration_hash(report),
        "check_count":checks.len()
    });
    // In older reports the examiner recorded file digests in prose. Report
    // only exact references, never infer a successful file check from text.
    for download in view["first"]["downloads"]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        let Some(sha) = download["sha256"].as_str().filter(|s| is_digest(s)) else {
            continue;
        };
        let refs: Vec<_> = checks
            .iter()
            .enumerate()
            .filter_map(|(index, line)| {
                line.as_str()?
                    .split(|c: char| !c.is_ascii_hexdigit())
                    .any(|word| word.eq_ignore_ascii_case(sha))
                    .then_some(index + 1)
            })
            .collect();
        if !refs.is_empty() {
            download["signed_check_numbers"] = json!(refs);
        }
    }
    Ok(())
}

// Reuse only final workbooks actually downloaded in the signed public trial.
// Never copy the H2 narrative, the private holdout or the requester's rows.
fn trial_workbook_headers(job: &Value, sha: &Value) -> Option<u64> {
    let trial = &job["candidate"]["trial"];
    let archive = &job["candidate"]["archive"]["sha256"];
    if trial["passed"] != true
        || trial["archive_sha256"] != *archive
        || archive != &job["installed_digest"]
        || !archive.as_str().is_some_and(is_digest)
        || !sha.as_str().is_some_and(is_digest)
    {
        return None;
    }
    trial["cases"]
        .as_array()?
        .iter()
        .filter(|case| {
            case["kind"] == "positive"
                && case["passed"] == true
                && case["digest"] == *archive
                && case["service"] == job["first"]["service"]
                && case["version"] == job["first"]["version"]
        })
        .flat_map(|case| case["workbooks"].as_array().into_iter().flatten())
        .filter(|book| book["stage"] == "final" && book["sha256"] == *sha)
        .find_map(|book| book["verified_header_cells"].as_u64().filter(|n| *n > 0))
}

fn controller_projection(root: &str, release: &str, job: &Value) -> Result<Value> {
    require(
        job["root"] == root && job["release_id"] == release,
        "发布状态不属于主管原工作",
    )?;
    let mut view = json!({"kind":"package.release", "release_id":release,
        "state":job["state"], "domain":job["candidate"]["domain"], "project":job["project"],
        "epoch":job["epoch"], "awaiting_update": !matches!(job["state"].as_str(),Some("handed_over"|"rolled_back"))});
    if job["candidate"]["plan"]["kind"] == "service" {
        let plan = &job["candidate"]["plan"];
        view["service"] = json!({"id":plan["service"],"version":plan["version"],"business_id":plan["business_id"],
            "digest":job["installed_digest"],"project_id":job["project"],"opened_at":job["opened_at"]});
    }
    view["guidance"] = match job["state"].as_str() {
        Some(state @ ("handed_over" | handover::REVIEW)) => {
            let first = &job["first"];
            require(
                first["root"].is_string()
                    && first["entity"].is_string()
                    && first["sha256"].as_str().is_some_and(is_digest)
                    && first["received_at"].is_u64()
                    && first["verified_at"].is_u64(),
                "首单交接证据缺失",
            )?;
            view["first"] = json!({"root":first["root"], "entity":first["entity"], "sha256":first["sha256"],
                "received_at":first["received_at"],"verified_at":first["verified_at"]});
            if first["executor"].is_object() {
                view["first"]["executor"] = first["executor"].clone();
            }
            // verify_first checks every signed field and each download, then
            // the original requester must rediscover the published digest.
            // Carry those facts, never the requester, grants or field values.
            if job["candidate"]["plan"]["kind"] == "service"
                && first["digest"].is_string()
                && first["digest"] == job["installed_digest"]
                && first["request_id"].is_string()
                && first["request_id"] == first["root"]
                && first["service"] == job["candidate"]["plan"]["service"]
                && first["version"] == job["candidate"]["plan"]["version"]
            {
                let out = &mut view["first"];
                out["request_id"] = first["request_id"].clone();
                out["result_sha256"] = first["result_sha256"].clone();
                // The files the signed first order delivers. Their digests come
                // from the public trial the examiner accepted at H2.
                let signed = dispatch::signed_first_files(
                    &job["candidate"]["plan"],
                    &job["candidate"]["trial"],
                )?;
                if !signed.is_empty() {
                    out["signed_files"] = json!(signed);
                }
                out["downloads"] = Value::Array(
                    first["downloads"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|d| {
                            d["request_id"] == first["request_id"]
                                && d["sha256"].as_str().is_some_and(is_digest)
                                && d["result"] == first["result_sha256"]
                                && d["at"].is_u64()
                        })
                        .map(|d| {
                            let mut download = json!({"sha256":d["sha256"],"at":d["at"]});
                            if let Some(count) = trial_workbook_headers(job, &d["sha256"]) {
                                download["trial_verified_header_cells"] = json!(count);
                            }
                            download
                        })
                        .collect(),
                );
                if let Some(expected) = job["candidate"]["plan"]["first"]["expected"].as_object() {
                    out["matched_signed_fields"] = json!(expected.keys().collect::<Vec<_>>());
                    out["signed_expected_sha256"] = json!(configuration_hash(expected));
                }
                // `verify_first` refuses the order unless all of these hold.
                let order = &job["candidate"]["plan"]["first"];
                out["checked"] = json!({
                    "submitted_by":"signed_pilot",
                    "input_equal_to_signed":order["input"].as_object()
                        .map(|input| input.keys().collect::<Vec<_>>()).unwrap_or_default(),
                    "uploads":"equal_to_signed","interaction_mode":"equal_to_signed",
                    "downloads":"every final file taken by the signed pilot, bytes intact"});
                if first["answers"].is_array() {
                    out["checked"]["answers"] = first["answers"].clone();
                } else if first["executor"]["kind"] == "platform" {
                    // The executor stops instead of giving an unsigned answer.
                    out["checked"]["answers"] =
                        json!("the platform gave exactly the signed answers");
                }
                let differences = handover::differences(first);
                if !differences.is_empty() {
                    out["differences"] = json!(differences);
                }
                if job["discovery"]["digest"] == first["digest"] && job["discovery"]["at"].is_u64()
                {
                    view["discovery"] =
                        json!({"digest":job["discovery"]["digest"],"at":job["discovery"]["at"]});
                    view["verification_guidance"] = json!(
                        "平台核对原提交身份、原件摘要、模式、已签首单字段和最终取件摘要。checked 列明平台逐项核对的结论：由已签试点人提交，所列输入字段、上传原件和交互模式与签署相同，全部正式文件由本人取件且内容完整，answers 是答复与签署的对照，differences 列出与签署不同的答复。matched_signed_fields 列明与已签值相等的结果字段。这些都不必再索取记录。acceptance 是绑定同一构建、归档和试装的已签 H2，已验项直接引用，accepted_open 是当时未核实、留到本步骤收口的事项。downloads 的 signed_check_numbers 是引用该摘要的 H2 条目序号，trial_verified_header_cells 是同归档公开试装已回读同摘要正式文件的表头格数。勿将摘要出现当作回读，勿另设字节相同的门槛。discovery 是原试点账号发现正式版本的回执。仅复核签署约定的上线新增事实，勿跨项目索取原件、重复办理或重发。"
                    );
                }
            }
            json!(if state == handover::REVIEW {
                "首单结果与签署一致，但 first.differences 列出的答复与签署不同，发布停在待核对，还没有交接。派发交接核对步骤，由它对每一项写明结论和依据。该步骤完成后平台自动转为 handed_over，登记 workflow.controller.wait 等待。不得重复办理首单或自行宣称交接完成。"
            } else {
                "首单结果已核验并完成交接。原不可变发布意图仍为 approved，以本条同一 release_id 的 handed_over 为交接凭证。核对原输出后接纳尚待验收的发布步骤并按原计划完成流程。不得重复发布或再次索取取件确认。"
            })
        }
        Some("blocked" | "rolled_back") => {
            json!("发布受阻或已回退，勿宣称交接完成。请告知用户在发布页核对并处理。")
        }
        Some("awaiting_discovery") => {
            json!(
                "首单核验完成，等待原试点账号从正式服务目录再次看到当前版本。登记 workflow.controller.wait 等待，没有期限。"
            )
        }
        Some("awaiting_first") if job["candidate"]["plan"]["kind"] == "service" => json!(
            "正式版本已生效，等待已签的试点人员亲手办理首单：按约定输入提交，读取结果并下载全部正式文件。本机工作台和外部提交同样认定，只核对提交身份，没有期限。登记 workflow.controller.wait 等待，首单办结时平台会唤醒主管。不要轮询、催办、代办或重复发布。"
        ),
        Some("awaiting_first") => json!(
            "发布已生效，首单尚待核验，交付文件时还须取件。请告知用户在投产项目办理首单，登记 workflow.controller.wait 等待交接状态变更。不要重复发布或轮询。"
        ),
        _ => json!(
            "发布意图 approved 不代表交接。用 workflow.controller.wait 等待状态变更。仅在 workflow.inspect 返回同一 release_id 的 service_status.state 为 handed_over 后报告首单交接完成。勿重复发布。"
        ),
    };
    Ok(view)
}

/// The state of the releases of one workflow, to notice that one moved.
pub(crate) fn release_revisions(engine: &Engine, root: &str) -> Result<Value> {
    Ok(decisions::jobs(engine)?
        .iter()
        .filter(|row| row.value["root"] == root)
        .map(|row| json!([row.key, row.revision]))
        .collect())
}

pub(crate) fn query(workspace: &Workspace, p: &Value) -> Result<Value> {
    let project = text(p, "project_id")?;
    let engine = workspace.project_engine(Some(project))?;
    let mut items = decisions::jobs(&engine)?;
    if let Some(root) = p["root"].as_str() {
        items.retain(|r| r.value["root"] == root)
    }
    let mut decisions = vec![];
    let mut unavailable_outputs = vec![];
    let mut questions = vec![];
    let mut holdout_view = Value::Null;
    let mut progress = Value::Null;
    let builds = if let Some(root) = p["root"].as_str() {
        require(uuid::Uuid::parse_str(root).is_ok(), "无效的运行标识")?;
        let mut builds =
            engine
                .store
                .extension_state_list(NS, Some(&format!("build:{root}:")), 100)?;
        match WorkflowHeaderFacts::read(&engine, root) {
            Ok(h) => {
                for step in &h.instance.steps {
                    if step.status != StepExecutionStatus::WaitingInput
                        || step
                            .failure
                            .as_ref()
                            .is_some_and(|f| f.code == "platform_material_needed")
                    {
                        continue;
                    }
                    let r = devdesk_core::extension_runtime::WorkflowResources::read(
                        engine.store.as_ref(),
                        root,
                        &step.id,
                    )?;
                    if r.step.revision == 0
                        || r.execution.status != StepExecutionStatus::WaitingInput
                        || r.execution.turn_id != step.turn_id
                    {
                        continue;
                    }
                    questions.push(json!({"instance_id":root,"revision":h.record.revision,
                        "plan_revision_id":h.instance.active_plan_revision_id, "control_version":h.instance.control_version,
                        "step_revision":r.step.revision,"execution_id":step.id,"step":step.step,"text":step.reason,"turn_id":step.turn_id}));
                }
                let driver = one(
                    engine.store.as_ref(),
                    "workflow_driver_root",
                    &h.instance.root_instance_id,
                )?;
                progress = lifecycle::progress(&h, driver.value.as_ref().unwrap_or(&Value::Null));
                progress["waiting_recovery"] = json!(
                    engine.workflow_controller_requires_recovery(&h.instance.root_instance_id,)?
                );
                let accept_result = driver
                    .value
                    .as_ref()
                    .is_none_or(|row| !devdesk_domain::agent_driver(&row["data"]["mode"]));
                for definition in &h.instance.plan.document.steps {
                    let Some(tag) = definition
                        .tags
                        .iter()
                        .find_map(|t| t.strip_prefix("required-decision:"))
                    else {
                        continue;
                    };
                    let Some(step) = h.instance.steps.iter().find(|s| s.step == definition.key)
                    else {
                        continue;
                    };
                    let Some(output) = step.outputs.get("result") else {
                        continue;
                    };
                    // Existing clients choose the first matching archive. Put
                    // the bound receipt before any byte-identical older trial.
                    if tag == "acceptance"
                        && builds.len() > 1
                        && let Ok(active) = candidates::bound(&engine, &h, step)
                    {
                        builds.retain(|b| b.key != active.key);
                        builds.insert(0, active);
                        builds.truncate(100);
                    }
                    let snapshot = one(engine.store.as_ref(), "governance", output)?;
                    if snapshot.value.is_none() {
                        // Preserve the other steps and questions. A missing output must
                        // never be represented as a reviewable or signed decision.
                        unavailable_outputs.push(json!({"name":definition.name,"output":output,
                            "execution_id":step.id,"kind":tag}));
                        continue;
                    }
                    let doc = restored(&engine, &snapshot)?;
                    require(
                        doc.r#type == "workflow_output"
                            && doc.immutable
                            && doc.data["execution_id"] == step.id,
                        "审批材料与执行版本不一致",
                    )?;
                    let proof = confirmation(&engine, step)?.1;
                    let id = proof.as_ref().map(|row| text(row, "id")).transpose()?;
                    let withdrawal = id
                        .map(|id| decisions::withdrawal(&engine, id))
                        .transpose()?
                        .flatten();
                    let signed = id.is_some() && withdrawal.is_none();
                    let audit = if tag == "release"
                        && id.is_none()
                        && step.status == StepExecutionStatus::WaitingConfirmation
                        && lifecycle::managed(&h)
                    {
                        let check = candidates::bound(&engine, &h, step)
                            .and_then(|b| candidates::release_fields(&b.value, &doc.data["value"]));
                        json!({"ready":check.is_ok(),"reason":check.err().map(|e|e.message)})
                    } else if coverage::required(&h, step) {
                        let decision = &doc.data["value"];
                        let check = coverage::check(&engine, &h, step, decision).and_then(|_| {
                            // Apply the same definition checks before offering the
                            // signature. Do not reinterpret a historical approval
                            // against the baseline that replaced it.
                            if id.is_none()
                                && tag == "definition"
                                && step.status == StepExecutionStatus::WaitingConfirmation
                                && lifecycle::managed(&h)
                            {
                                lifecycle::validate_definition(
                                    workspace,
                                    &engine,
                                    &h.instance.plan.document.steps,
                                    step,
                                    decision,
                                )?;
                            }
                            Ok(())
                        });
                        json!({"findings":step.inputs.get("findings"),"ready":check.is_ok(),"reason":check.err().map(|e|e.message)})
                    } else {
                        Value::Null
                    };
                    // What a person sees first, and what decides whether they are
                    // asked at all.
                    let (judged, judge_error) = if id.is_none()
                        && step.status == StepExecutionStatus::WaitingConfirmation
                    {
                        match opinion::current(workspace, &engine, root, &step.id) {
                            Ok(judged) => (judged.unwrap_or(Value::Null), Value::Null),
                            Err(error) => (Value::Null, json!(error.message)),
                        }
                    } else {
                        (Value::Null, Value::Null)
                    };
                    let withdrawable =
                        signed && !items.iter().any(|r| r.value["state"] == "handed_over");
                    decisions.push(json!({"signed":signed,"confirmation_id":id,"withdrawable":withdrawable,"withdrawn":withdrawal.is_some(),"withdrawal":withdrawal,"opinion":judged,"opinion_error":judge_error,
                        "decided_by":proof.as_ref().map(delegate::shown),"at":proof.as_ref().map(|row|row["created_at"].clone()),"audit":audit,"accept_result":accept_result,"kind":tag,"name":definition.name,"output":output,"status":step.status,"data":doc.data["value"],
                        "instance_id":root,"revision":h.record.revision,"execution_id":step.id,
                        "step":step.step,"input_digest":step.input_digest,"outputs":step.outputs}));
                }
                let withdrawn = decisions
                    .iter()
                    .filter(|d| d["withdrawn"] == true)
                    .chain(unavailable_outputs.iter())
                    .map(|d| d["kind"].clone())
                    .collect::<Vec<_>>();
                for d in &mut decisions {
                    let upstream = match d["kind"].as_str() {
                        Some("acceptance") => &["requirements", "definition"][..],
                        Some("release") => &["requirements", "definition", "acceptance"][..],
                        _ => &[][..],
                    };
                    d["invalidated"] = json!(
                        withdrawn
                            .iter()
                            .any(|x| upstream.iter().any(|tag| x == *tag))
                    );
                }
                if lifecycle::managed(&h) {
                    for d in &mut decisions {
                        if d["kind"] == "definition" {
                            d["unified"] = json!(true);
                            if let Some(id) = d["confirmation_id"].as_str() {
                                d["authorization"] = lifecycle::authorization(&engine, root, id)?
                                    .unwrap_or(Value::Null);
                            }
                        }
                    }
                } else {
                    holdout_view = holdout::view(&engine, root, &h, &builds, &decisions)?;
                }
            }
            // agent-auto reserves the root ID before it admits the plan.
            Err(e) if e.code == "not_found" => {}
            Err(e) => return Err(e),
        }
        builds
    } else {
        Vec::new()
    };
    let approval_grant = p["root"]
        .as_str()
        .map(|root| match engine.effective_approval_grant(root) {
            Err(error) if error.code == "not_found" => Ok(None),
            other => other,
        })
        .transpose()?
        .flatten();
    Ok(
        json!({"progress":progress,"items":items,"builds":builds,"decisions":decisions,"questions":questions,"unavailable_outputs":unavailable_outputs,"holdout":holdout_view,
            "approval_grant":approval_grant}),
    )
}

/// Record the decision before changing a package slot. Only the trusted
/// operator channel can choose an exact blocked attempt or a known baseline.
pub(super) fn reconcile(
    workspace: &Workspace,
    p: &Value,
    origin: workspace::RequestOrigin<'_>,
) -> Result<Value> {
    let project = text(p, "project_id")?;
    let context = origin.context(Some(project.into()))?;
    let operator = context
        .operator_identity()
        .filter(|o| o.grant.is_none())
        .ok_or_else(|| err("permission_denied", "恢复发布须由主工作台操作员确认"))?;
    let engine = workspace.project_engine(Some(project))?;
    let id = text(p, "release_id")?;
    require(is_digest(id), "发布编号无效")?;
    let key = format!("job:{id}");
    let row = engine
        .store
        .extension_state_get(NS, &key)?
        .ok_or_else(|| err("not_found", "没有发布任务"))?;
    let _guard = decisions::guard(text(&row.value, "root")?)?;
    let row = engine
        .store
        .extension_state_get(NS, &key)?
        .ok_or_else(|| err("not_found", "没有发布任务"))?;
    let job = &row.value;
    let command = text(p, "command_id")?;
    let action = text(p, "action")?;
    let reason = text(p, "reason")?;
    let fingerprint = configuration_hash(&(p, &operator.subject_id));
    if job["recovery"]["command_id"] == command {
        require(
            job["recovery"]["fingerprint"] == fingerprint,
            "恢复命令重复且输入不一致",
        )?;
        return Ok(json!(row));
    }
    require(
        p["expected_revision"] == row.revision
            && p["archive_sha256"] == job["candidate"]["archive"]["sha256"]
            && command.len() <= 256,
        "发布任务版本已变化或决定缺少依据",
    )?;
    let state = match action {
        "resume" if job["state"] == "blocked" => {
            decisions::check_job(&engine, job)?;
            job["resume_at"].as_str().unwrap_or(text(job, "failed_at")?)
        }
        "rollback"
            if matches!(
                job["state"].as_str(),
                Some(
                    "blocked"
                        | "handed_over"
                        | "awaiting_first"
                        | "awaiting_discovery"
                        | handover::REVIEW
                )
            ) =>
        {
            require(
                job["installed_digest"].is_string()
                    && job["epoch"].is_u64()
                    && p.get("previous_digest")
                        == Some(&job["candidate"]["baseline"]["active"]["digest"]),
                "请核对已激活版本和原版本",
            )?;
            "rolling_back"
        }
        _ => return Err(err("invalid_params", "当前发布阶段不允许此操作")),
    };
    let recovery = json!({"command_id":command,"fingerprint":fingerprint,"actor":operator.subject_id,
          "action":action,"reason":reason,"at":now(),"prior_error":job["error"]});
    save(
        &engine,
        &row,
        state,
        json!({"recovery":recovery,"error":null}),
    )?;
    Ok(json!(engine.store.extension_state_get(NS, &key)?))
}

fn save(engine: &Engine, row: &ExtensionRecord, state: &str, patch: Value) -> Result<()> {
    let mut value = row.value.clone();
    value
        .as_object_mut()
        .unwrap()
        .extend(patch.as_object().unwrap().clone());
    let events = value
        .as_object_mut()
        .unwrap()
        .entry("history")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| err("storage", "损坏的发布历史"))?;
    events.push(
        json!({"from":row.value["state"],"to":state,"revision":row.revision,"at":now(),
        "recovery":patch["recovery"],"error":patch["error"]}),
    );
    value["state"] = json!(state);
    value["updated_at"] = json!(now());
    engine
        .store
        .extension_state_put(NS, &row.key, Some(row.revision), &value)?;
    Ok(())
}
fn advance(app: &App, engine: &Engine, row: &ExtensionRecord) -> Result<()> {
    let job = &row.value;
    let candidate = &job["candidate"];
    let workspace = app.workspace()?;
    let packages = workspace.domain_packages()?;
    let root = text(job, "root")?;
    let domain = text(candidate, "domain")?;
    let release = text(job, "release_id")?;
    let sha = text(&candidate["archive"], "sha256")?;
    let state = text(job, "state")?;
    let title = text(candidate, "title")?;
    if finished(job) {
        // Recover a crash after committing a terminal decision but before
        // reopening the slot. A newer release owns a different token.
        return packages.finish_release(domain, release);
    }
    if state == "blocked" {
        return Ok(());
    }
    let baseline = &candidate["baseline"];
    let service = candidate["plan"]["kind"] == "service";
    if state == "rolling_back" {
        let previous = &candidate["baseline"]["active"]["digest"];
        let current = fingerprint(&workspace, domain, title)?;
        if current["active"]["digest"] != *previous {
            require(
                current["active"]["digest"] == job["installed_digest"]
                    && current["active"]["epoch"] == job["epoch"],
                "当前活动版本已变化，不能回退",
            )?;
            packages.release_gate(domain, release, None)?;
            let fenced = fingerprint(&workspace, domain, title)?;
            if current["active"] != fenced["active"] {
                packages.finish_release(domain, release)?;
                return Err(err("revision_conflict", "回退锁定时活动版本已变化"));
            }
            let current = fenced;
            if service {
                crate::services::release::stop_pilot(&workspace, job)?;
            }
            // A rollback replaces every service again: wait for all of them.
            if service && !crate::services::release::drained(&workspace, &current, &json!([]))? {
                return Ok(());
            }
            let prior = impact::pilot(baseline);
            let prior_data = prior.map(|p| &p["selection"]);
            let restored = prior_data.is_some_and(|prior| {
                impact::pilot(&current).is_some_and(|p| p["selection"]["digest"] == prior["digest"])
            });
            if let Some(target) = job["project"]
                .as_str()
                .or_else(|| baseline["pilot"].as_str())
            {
                impact::check_scope(
                    &current,
                    baseline,
                    target,
                    if restored {
                        &Value::Null
                    } else {
                        &job["adopted"]
                    },
                )?;
            } else {
                require(
                    current["projects"] == baseline["projects"],
                    "目标创建途中出现未知项目，请先核对",
                )?;
            }
            let check = |projects: Vec<String>| {
                require(json!(projects) == current["projects"], "回退影响项目已变化")?;
                for id in &projects {
                    require(
                        !workspace.domain_project_package_change_blocked(id)?,
                        "回退前仍有在途运行",
                    )?;
                }
                Ok(())
            };
            check(packages.projects(domain)?)?;
            if let Some(prior) = prior_data
                && !service
                && !restored
            {
                let selection = impact::adopt(
                    &workspace,
                    engine,
                    job,
                    &report_config(prior),
                    job["configured_revision"]
                        .as_u64()
                        .ok_or_else(|| err("storage", "缺少已生效选择的修订"))?,
                    true,
                )?;
                require(
                    selection["digest"] == prior["digest"],
                    "配置未恢复到原选择，请核对绑定",
                )?;
            }
            let epoch = job["epoch"]
                .as_u64()
                .ok_or_else(|| err("storage", "缺少待回退版本代次"))?;
            let epoch = if let Some(prior) = previous.as_str() {
                packages.activate_for_release(
                    prior,
                    epoch,
                    Some(release),
                    |projects| {
                        check(projects.clone())?;
                        workspace.reopen_available_domain_projects(projects)
                    },
                    check,
                )?
            } else {
                packages.deactivate_for_release(
                    text(job, "installed_digest")?,
                    epoch,
                    false,
                    Some(release),
                    check,
                )?
            };
            publish(app, epoch);
        }
        if service {
            crate::services::release::restore(&workspace, job)?;
            crate::services::pilot_run::close(&workspace, release)?;
        }
        let result = fingerprint(&workspace, domain, title)?;
        require(
            result["active"]["digest"] == *previous,
            "未恢复到请求的活动版本",
        )?;
        if let Some(prior) = impact::pilot(baseline) {
            require(
                impact::pilot(&result)
                    .is_some_and(|p| p["selection"]["digest"] == prior["selection"]["digest"]),
                "回退后项目选择不一致",
            )?;
        }
        save(engine, row, "rolled_back", json!({"restored":result}))?;
        return packages.finish_release(domain, release);
    }
    let who = workspace::RequestOrigin::DomainFrame(domain);
    if matches!(
        state,
        "awaiting_first" | "awaiting_discovery" | handover::REVIEW
    ) {
        decisions::check_job(engine, job)?;
    } else {
        require(
            verified(engine, root, candidate)? == job["approvals"],
            "上线凭证已变化",
        )?;
    }
    match state {
        "approved" => {
            require(
                fingerprint(&workspace, domain, title)? == candidate["baseline"],
                "目标域或项目范围已变化，请重新预演",
            )?;
            let reference: MaterialRef =
                serde_json::from_value(candidate["archive"].clone()).map_err(storage)?;
            require(reference.sha256 == sha, "归档摘要与批准对象不符")?;
            let result =
                packages.install_material(engine, &reference, text(candidate, "review_digest")?)?;
            save(
                engine,
                row,
                "installed",
                json!({"installed_digest":result["digest"]}),
            )
        }
        "installed" => {
            packages.release_gate(domain, release, None)?;
            require(
                fingerprint(&workspace, domain, title)? == *baseline,
                "激活前发现项目或版本漂移",
            )?;
            save(engine, row, "activating", json!({"locked_at":now()}))
        }
        "activating" => {
            if service {
                service_trial::current(&workspace, engine, candidate)?;
            }
            // Only a job with a recorded, exact pre-switch snapshot may
            // recover an already-applied activation after a Host restart.
            packages.require_admission(domain, None, Some(release))?;
            let current = fingerprint(&workspace, domain, title)?;
            let digest = text(job, "installed_digest")?;
            let epoch = if current["active"]["digest"] == digest {
                current["active"]["epoch"]
                    .as_u64()
                    .ok_or_else(|| err("storage", "缺少活动代次"))?
            } else {
                require(current == candidate["baseline"], "激活前发现项目或版本漂移")?;
                // Only the services this package changes must have finished.
                require(
                    !service
                        || crate::services::release::drained(
                            &workspace,
                            &candidate["baseline"],
                            &candidate["steady_services"],
                        )?,
                    "本次切换替换的服务仍有在途请求，请先排空",
                )?;
                let projects = packages.projects(domain)?;
                for project in &projects {
                    require(
                        !workspace.domain_project_package_change_blocked(project)?,
                        "目标项目仍有在途运行",
                    )?;
                }
                let epoch = packages.events_snapshot()?["epoch"]
                    .as_u64()
                    .ok_or_else(|| err("storage", "缺少目标代次"))?;
                packages.activate_for_release(
                    digest,
                    epoch,
                    Some(release),
                    |ids| {
                        let mut ids = ids;
                        ids.sort();
                        require(json!(ids) == current["projects"], "影响项目集合已变化")?;
                        workspace.reopen_available_domain_projects(ids)
                    },
                    |ids| {
                        require(
                            baseline["active"]["digest"].is_string()
                                && json!(ids) == baseline["projects"],
                            "缺少已验证的兼容迁移",
                        )
                    },
                )?
            };
            publish(app, epoch);
            save(engine, row, "activated", json!({"epoch":epoch}))
        }
        "activated" => {
            let epoch = job["epoch"].clone();
            let project = if let Some(pilot) = impact::pilot(baseline) {
                let current = fingerprint(&workspace, domain, title)?;
                require(
                    current["active"]["digest"] == job["installed_digest"]
                        && (if service {
                            current["projects"] == baseline["projects"]
                                && impact::pilot(&current).is_some_and(|p| {
                                    p["selection"] == pilot["selection"]
                                        && p["revision"] == pilot["revision"]
                                })
                        } else {
                            current["impacts"] == baseline["impacts"]
                        }),
                    "激活后项目配置发生变化",
                )?;
                json!({"id":pilot["project"]})
            } else {
                dispatch_inner(
                    app,
                    "domain.project.create",
                    json!({"domain_id":domain,"epoch":epoch,"command_id":format!("adopt-{release}"),"title":candidate["title"]}),
                    who,
                    Some(release),
                )?
            };
            let revision = if service {
                workspace
                    .project_engine(Some(text(&project, "id")?))?
                    .store
                    .project_metadata()?
                    .revision
            } else {
                let current = workspace.dispatch_http_rpc(
                    "query.workspace",
                    json!({"project_id":project["id"],"domain_epoch":epoch}),
                    who,
                )?;
                current.value["active_project"]["revision"]
                    .as_u64()
                    .ok_or_else(|| err("storage", "新项目缺少配置修订"))?
            };
            save(
                engine,
                row,
                "created",
                json!({"project":project["id"],"revision":revision}),
            )
        }
        "created" => {
            let target = text(job, "project")?;
            let defaults = &candidate["manifest"]["defaults"];
            let config = report_config(defaults);
            let revision = job["revision"]
                .as_u64()
                .ok_or_else(|| err("storage", "缺少试点项目修订"))?;
            let adopted = if service {
                let project = workspace.project_engine(Some(target))?;
                let choice = impact::selection(&project, target)?;
                require(
                    impact::pilot(baseline).is_none_or(|pilot| pilot["selection"] == choice),
                    "试点原项目选择已变化",
                )?;
                choice
            } else {
                impact::adopt(&workspace, engine, job, &config, revision, false)?
            };
            let configured_revision = workspace
                .project_engine(Some(target))?
                .store
                .project_metadata()?
                .revision;
            let current = fingerprint(&workspace, domain, title)?;
            impact::check_scope(&current, baseline, target, &adopted)?;
            save(
                engine,
                row,
                "awaiting_first",
                json!({"configuration":config,"adopted":adopted,"configured_revision":configured_revision,"opened_at":now()}),
            )?;
            packages.release_gate(domain, release, Some(target))
        }
        "awaiting_first" | "awaiting_discovery" | handover::REVIEW => {
            let project = text(job, "project")?;
            let target = workspace.project_engine(Some(project))?;
            require(
                impact::selection(&target, project)? == job["adopted"],
                "首单核验前项目配置已变化",
            )?;
            if service {
                let current = fingerprint(&workspace, domain, title)?;
                require(
                    current["active"]["digest"] == job["installed_digest"]
                        && current["active"]["epoch"] == job["epoch"]
                        && target.store.project_metadata()?.revision == job["configured_revision"],
                    "试点包或项目配置已变化",
                )?;
                impact::check_scope(&current, baseline, project, &job["adopted"])?;
                packages.release_gate(domain, release, Some(project))?;
                let next = |state: &str, patch: Value| {
                    save(engine, row, state, patch)?;
                    if state != "handed_over" {
                        return Ok(());
                    }
                    crate::services::pilot_run::close(&workspace, release)?;
                    packages.finish_release(domain, release)
                };
                if state == handover::REVIEW {
                    let h = WorkflowHeaderFacts::read(engine, root)?;
                    if handover::settled(engine, &h)? {
                        require(
                            verified(engine, root, candidate)? == job["approvals"],
                            "正式交接前上线凭证已变化",
                        )?;
                        return next("handed_over", json!({}));
                    }
                    return Ok(());
                }
                if state == "awaiting_discovery" {
                    first_order::attend(app, engine, root, job)?;
                    if let Some(discovery) = crate::services::release::discovered(&workspace, job)?
                    {
                        require(
                            verified(engine, root, candidate)? == job["approvals"],
                            "正式交接前上线凭证已变化",
                        )?;
                        let h = WorkflowHeaderFacts::read(engine, root)?;
                        let state = handover::after_discovery(&h, &job["first"]);
                        return next(state, json!({"discovery":discovery}));
                    }
                    return Ok(());
                }
                crate::services::release::open(&workspace, job)?;
                require(
                    verified(engine, root, candidate)? == job["approvals"],
                    "首单交接前上线凭证已变化",
                )?;
                first_order::attend(app, engine, root, job)?;
                if let Some(first) = crate::services::release::first(&workspace, job)? {
                    save(
                        engine,
                        row,
                        "awaiting_discovery",
                        json!({"first":first,"published_at":now()}),
                    )?;
                }
                return Ok(());
            }
            packages.release_gate(domain, release, Some(project))?;
            let revision = candidate["manifest"]["domain"]["revision"]
                .as_u64()
                .ok_or_else(|| err("storage", "缺少对象版本"))?;
            let output_type = if candidate["trial"].get("definition_sha256").is_some() {
                Some(text(&candidate["plan"], "output_type")?)
            } else {
                None
            };
            let requested = output_type
                .map(String::from)
                .unwrap_or_else(|| format!("{domain}.workbook:{revision}"));
            let mut after = Value::Null;
            loop {
                let page = dispatch(
                    app,
                    "query.domain.entities",
                    json!({"project_id":project,"epoch":job["epoch"],"types":[requested],"limit":50,"after":after}),
                    who,
                );
                let outputs = match page {
                    Err(e) if e.code == "entity_cursor_stale" => return Ok(()),
                    result => result?,
                };
                for result in outputs["records"].as_array().into_iter().flatten() {
                    if output_type.is_some() {
                        let Some(first) = lifecycle::first(&target, job, result)? else {
                            continue;
                        };
                        require(
                            verified(engine, root, candidate)? == job["approvals"],
                            "首单交接前上线凭证已变化",
                        )?;
                        let current = fingerprint(&workspace, domain, title)?;
                        require(
                            current["active"]["digest"] == job["installed_digest"]
                                && current["active"]["epoch"] == job["epoch"],
                            "首单交接前活动包已变化",
                        )?;
                        impact::check_scope(&current, baseline, project, &job["adopted"])?;
                        save(engine, row, "handed_over", json!({"first":first}))?;
                        return packages.finish_release(domain, release);
                    }
                    let data = &result["data"];
                    if data["verified"] != true
                        || data["plan_digest"] != candidate["manifest"]["plan_digest"]
                        || !result["origin"]["root_id"].is_string()
                    {
                        continue;
                    }
                    let reference: MaterialRef =
                        serde_json::from_value(data["output"].clone()).map_err(storage)?;
                    let Some(receipt) = target.store.extension_state_get(
                        "devdesk.material.received.v1",
                        &reference.material_id,
                    )?
                    else {
                        continue;
                    };
                    let first =
                        WorkflowHeaderFacts::read(&target, text(&result["origin"], "root_id")?)?;
                    let received = receipt.value["received_at"].as_u64().unwrap_or(0);
                    // A prior same-byte download, or a transfer that raced
                    // workflow completion, cannot settle this launch.
                    if first.record.created_at < job["opened_at"].as_u64().unwrap_or(0)
                        || received < first.record.created_at
                        || first.instance.status != StepExecutionStatus::Completed
                    {
                        continue;
                    }
                    require(
                        receipt.value["sha256"] == reference.sha256
                            && receipt.value["material_id"] == reference.material_id
                            && receipt.value["revision"] == reference.revision
                            && receipt.value["size"] == reference.size
                            && receipt.value["project_id"] == project
                            && receipt.value["transfer_id"]
                                .as_str()
                                .is_some_and(|id| !id.is_empty())
                            && receipt.value["subject"]
                                .as_str()
                                .is_some_and(|id| !id.is_empty())
                            && data["sha256"] == reference.sha256
                            && first.instance.workflow_ref == job["configuration"]["workflow_ref"]
                            && json!(first.instance.plan.standard_ref)
                                == job["configuration"]["standard_ref"],
                        "首单实际配置或下载凭证不匹配",
                    )?;
                    let output = target.read_material(&reference)?;
                    reference.verify(&output)?;
                    let batch = target.read_domain_entity(&first.instance.owner_id)?;
                    let audit =
                        verify_first(&target, &batch["data"], candidate, &reference, &output)?;
                    // An operator may have stopped the intake while the pilot
                    // was awaiting a receipt. Recheck once at hand-off, not
                    // on every empty poll.
                    require(
                        verified(engine, root, candidate)? == job["approvals"],
                        "首单交接前上线凭证已变化",
                    )?;
                    let current = fingerprint(&workspace, domain, title)?;
                    impact::check_scope(&current, baseline, project, &job["adopted"])?;
                    feedback::register(engine, &target, job)?;
                    save(
                        engine,
                        row,
                        "handed_over",
                        json!({"first":{"audit":audit,"root":first.record.id,"batch":first.instance.owner_id,"entity":result["id"],
                            "standard_ref":first.instance.plan.standard_ref,"workflow_ref":first.instance.workflow_ref,
                            "work_configuration_ref":first.instance.plan.work_configuration_ref,
                            "project_configuration_id":job["adopted"]["id"],"output":reference.material_id,"sha256":reference.sha256,
                            "transfer_id":receipt.value["transfer_id"],"recipient_digest":configuration_hash(&receipt.value["subject"]),
                            "received_at":received,"verified_at":now()}}),
                    )?;
                    return packages.finish_release(domain, release);
                }
                let Some(next) = outputs["next_after"].as_str() else {
                    break;
                };
                require(after != next, "首单查询游标没有前进")?;
                after = json!(next);
            }
            Ok(())
        }
        _ => Err(err("storage", "无法识别发布状态")),
    }
}

fn verify_first(
    target: &Engine,
    batch: &Value,
    candidate: &Value,
    reference: &MaterialRef,
    bytes: &[u8],
) -> Result<Value> {
    let sdk = sdk_root()?;
    let mut verify = Process::new(python(&sdk));
    verify
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .args(["-E", "-B"])
        .arg(sdk.join("lib/materials/verify.py"))
        .current_dir(&sdk);
    let refs: Vec<MaterialRef> =
        serde_json::from_value(batch["materials"].clone()).map_err(storage)?;
    require(
        (2..=3).contains(&refs.len()),
        "首单原件需要两份样本，可附带模板",
    )?;
    let mut inputs = vec![];
    for m in refs {
        let content = target.read_material(&m)?;
        m.verify(&content)?;
        inputs.push(
            json!({"name":m.name,"sha256":m.sha256,"content_base64":STANDARD.encode(content)}),
        );
    }
    let payload = json!({"plan":candidate["plan"],"day":batch["day"],"materials":inputs,
        "output":{"name":reference.name,"sha256":reference.sha256,"content_base64":STANDARD.encode(bytes)}});
    let data = execute(
        verify,
        serde_json::to_vec(&payload).map_err(storage)?,
        256 * 1024,
    )?;
    let reply: Value = serde_json::from_slice(&data).map_err(storage)?;
    let audit = &reply["result"];
    require(
        reply["ok"] == true
            && audit["verified"] == true
            && audit["sha256"] == reference.sha256
            && audit["plan_digest"] == candidate["manifest"]["plan_digest"]
            && audit["day"] == batch["day"],
        "首单复算与已验收规则不一致",
    )
    .map_err(|e| e.with_context("audit", reply["error"].clone()))?;
    Ok(audit.clone())
}

pub(crate) fn tick(app: &App, engine: &Engine) -> Result<()> {
    for row in decisions::jobs(engine)? {
        if row.value["state"] == "blocked" {
            continue;
        }
        let _guard = decisions::guard(text(&row.value, "root")?)?;
        let Some(row) = engine.store.extension_state_get(NS, &row.key)? else {
            continue;
        };
        // A paused workflow, or one failed at a retryable step (for example a
        // hand-over review run before the first order), is waiting: leave the
        // job and its pilot as they are and look again after it recovers.
        // A finished job only reopens its slot in `advance`; reading its
        // whole workflow on every tick would spin the scheduler.
        if !finished(&row.value) && waiting_for_recovery(engine, text(&row.value, "root")?)? {
            continue;
        }
        if let Err(error) = advance(app, engine, &row)
            && !error.retryable_conflict()
        {
            let workspace = app.workspace()?;
            let packages = workspace.domain_packages()?;
            let domain = text(&row.value["candidate"], "domain")?;
            let release = text(&row.value, "release_id")?;
            let mut resume_at = row.value["state"].clone();
            let mut epoch = row.value["epoch"].clone();
            // A Host interruption can happen after the package switch but
            // before recording its epoch. Recover only this exact fenced
            // activation, so withdrawal still permits explicit rollback.
            if row.value["state"] == "activating" {
                let snapshot = packages.events_snapshot()?;
                if let Some(active) = snapshot["domains"].as_array().and_then(|domains| {
                    domains
                        .iter()
                        .find(|d| d["id"] == domain && d["digest"] == row.value["installed_digest"])
                }) {
                    packages.require_admission(domain, None, Some(release))?;
                    epoch = active["epoch"].clone();
                }
            }
            if epoch.is_u64() {
                packages.suspend_release(domain, release)?;
            } else if matches!(
                row.value["state"].as_str(),
                Some("installed" | "activating")
            ) {
                // No activation happened. A resume must recheck the signed
                // baseline and acquire a new fence before changing the slot.
                resume_at = json!("installed");
                packages.finish_release(domain, release)?;
            }
            save(
                engine,
                &row,
                if epoch.is_u64()
                    && row.value["state"] != "rolling_back"
                    && row.value["candidate"]["plan"]["kind"] == "service"
                    && row.value["candidate"]["plan"]["rollback_on_failure"] == true
                {
                    "rolling_back"
                } else {
                    "blocked"
                },
                json!({"failed_at":row.value["state"],"resume_at":resume_at,"epoch":epoch,"error":error}),
            )?;
        }
    }
    Ok(())
}

/// Called by the cancellation coordinator before stopping the original workflow.
/// An activation may have committed before the job recorded its epoch.
pub(crate) fn cancel_service(app: &App, engine: &Engine, root: &str) -> Result<bool> {
    let _guard = decisions::guard(root)?;
    let workspace = app.workspace()?;
    let packages = workspace.domain_packages()?;
    let mut reconciled = true;
    for row in decisions::jobs(engine)? {
        let job = &row.value;
        if job["root"] != root
            || job["candidate"]["plan"]["kind"] != "service"
            || job["state"] == "rolled_back"
        {
            continue;
        }
        let domain = text(&job["candidate"], "domain")?;
        let release = text(job, "release_id")?;
        let actual = fingerprint(&workspace, domain, text(&job["candidate"], "title")?)?;
        if job["state"] == "rolling_back" {
            reconciled = false;
            continue;
        }
        if job["installed_digest"].is_string()
            && actual["active"]["digest"] == job["installed_digest"]
        {
            if job["epoch"].is_u64() && actual["active"]["epoch"] != job["epoch"] {
                return Ok(false);
            }
            if job["epoch"].is_null() {
                packages.require_admission(domain, None, Some(release))?;
            }
            if job["candidate"]["plan"]["rollback_on_failure"] != true {
                packages.suspend_release(domain, release)?;
                if job["state"] != "blocked" {
                    save(
                        engine,
                        &row,
                        "blocked",
                        json!({"failed_at":job["state"],"epoch":actual["active"]["epoch"],
                    "error":{"code":"rollback_required","message":"取消需要独立回退批准"}}),
                    )?;
                }
                return Ok(false);
            }
            packages.release_gate(domain, release, None)?;
            save(
                engine,
                &row,
                "rolling_back",
                json!({"epoch":actual["active"]["epoch"],"cancelled":true}),
            )?;
            reconciled = false;
        } else if job["epoch"].is_null() {
            save(
                engine,
                &row,
                "rolled_back",
                json!({"cancelled":true,"activated":false}),
            )?;
            packages.finish_release(domain, release)?;
        } else {
            return Ok(false);
        }
    }
    Ok(reconciled)
}
