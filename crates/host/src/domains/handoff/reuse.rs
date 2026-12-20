//! Host side of cross-root reuse (docs/plans/domain-onboarding-orchestration/DELEGATION-REUSE.md).
//! The kernel decides from the ticket ledger; this module supplies what only the Host can
//! read: the receiver's own ledger, the sealed archive bytes and the remote published head.
use super::*;
use devdesk_core::PlatformToolRequest;
use devdesk_core::extension_runtime::WorkflowHeaderFacts;
use devdesk_domain::{MaterialRef, StepExecutionStatus};
use std::path::PathBuf;

fn value<'a>(obj: &'a Value, key: &str) -> Result<&'a str> {
    obj[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| err("reuse_refused", format!("旧委托缺少 {key}")))
}

pub(in crate::domains) fn requested(request: &PlatformToolRequest) -> bool {
    request.arguments["data"].get("reuse_of").is_some()
}

/// A reuse passes the same authorization gate as a plain offer (signed definition, delegation
/// grant, destination and entry), then the kernel's checks, then the Host's external evidence.
pub(in crate::domains) fn offer(
    workspace: &Workspace,
    engine: &Engine,
    request: &PlatformToolRequest,
) -> Result<Value> {
    ledger::reuse_offer(
        engine,
        request,
        |ticket| {
            require(
                managed(&ticket["request"]["entry"]),
                "只有受管研发入口的成果可以复用",
            )?;
            let approval = super::super::release::require_implementation_approval(engine, request)?;
            if let Some(proof) = approval.as_ref() {
                let mut signed = ticket.clone();
                signed["source_basis"] = proof.value.clone();
                super::super::release::extension::recheck(workspace, &signed)?;
            }
            Ok(approval)
        },
        |old, _basis| evidence(workspace, engine, old),
    )
}

/// Read-only facts about the earlier delivery, taken from the Host's own stores.
pub(in crate::domains) fn evidence(
    workspace: &Workspace,
    engine: &Engine,
    old: &Value,
) -> Result<Value> {
    let package = &old["report"]["package"];
    let commit = value(package, "commit")?;
    let id = value(old, "id")?;
    let destination = value(&old["request"], "destination")?;
    workspace.require_listed_project(destination)?;
    let target = workspace.project_engine(Some(destination))?;
    // The receiver must still hold the same terminal delivery: same ticket digest, same child
    // root, and a root that finished.
    let receiver = ledger::item(&target, &format!("in:{id}"))
        .map_err(|_| err("reuse_refused", "接收方没有该委托的收件记录"))?;
    let child = WorkflowHeaderFacts::read(&target, value(old, "target_root")?)
        .map_err(|_| err("reuse_refused", "接收方的受托工作不可读取"))?;
    if !(receiver.value["digest"] == old["digest"]
        && receiver.value["target_root"] == old["target_root"]
        && matches!(
            receiver.value["status"].as_str(),
            Some("reported" | "accepted")
        )
        && child.instance.status == StepExecutionStatus::Completed)
    {
        return Err(err(
            "reuse_refused",
            "接收方的收件记录或受托工作与旧委托不一致，或尚未完成",
        ));
    }
    // The sealed archive must still hash to what the report promised.
    let archive: MaterialRef = serde_json::from_value(package["archive"].clone())
        .map_err(|_| err("reuse_refused", "旧回报的制品引用无效"))?;
    if engine.store.project_id().as_deref() != Some(archive.project_id.as_str())
        || archive.size > MAX_ARCHIVE as u64
    {
        return Err(err("reuse_refused", "旧回报的制品不属于本项目或超界"));
    }
    engine.validate_material(&archive)?;
    let bytes = engine.read_material(&archive)?;
    archive.verify(&bytes)?;
    // The merged revision must still be on the remote delivery target of the engineering project.
    let connection = target
        .store
        .project_metadata()?
        .connection
        .unwrap_or_default();
    let root = PathBuf::from(workspace.global.root());
    let published = provider(&old["request"]["entry"])?.verify_published_revision(
        &root,
        destination,
        &connection,
        commit,
    )?;
    Ok(
        json!({"commit":commit,"archive_sha256":MaterialRef::digest(&bytes),
        "receiver_root":old["target_root"],"published":published}),
    )
}

/// The summary an Agent may see of earlier deliveries its root can reuse. Best effort: a step
/// that holds no signed definition simply gets no list.
pub(in crate::domains) fn candidates(
    engine: &Engine,
    request: &PlatformToolRequest,
) -> Result<Vec<Value>> {
    let member = WorkflowHeaderFacts::read(engine, &request.instance_id)?;
    let root = &member.instance.root_instance_id;
    let Ok(basis) =
        super::super::release::signed_requirements_input(engine, root, request.step_execution_id())
    else {
        return Ok(vec![]);
    };
    ledger::reusable_candidates(engine, root, &basis, managed)
}

/// The operator's view of the same list for a root: `query.workflow_delegation` with
/// `view: "reusable"` and the new root. Unlike the Agent's best-effort list, a root that has no
/// signed definition yet is reported as the reason, not as an empty list.
pub(in crate::domains) fn candidates_for_root(engine: &Engine, root: &str) -> Result<Vec<Value>> {
    let facts = WorkflowHeaderFacts::read(engine, root)?;
    let issuing = facts
        .instance
        .steps
        .iter()
        .find(|run| {
            facts.instance.plan.document.steps.iter().any(|step| {
                step.key == run.step
                    && step
                        .tags
                        .iter()
                        .any(|tag| tag == "decision-source:current-definition")
            })
        })
        .ok_or_else(|| err("reuse_refused", "该根没有发起研发委托的步骤"))?;
    let basis = super::super::release::signed_requirements_input(engine, root, &issuing.id)
        .map_err(|e| {
            err(
                "reuse_refused",
                format!("该根尚无可核对的已签定义：{}", e.message),
            )
        })?;
    ledger::reusable_candidates(engine, root, &basis, managed)
}
