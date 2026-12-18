//! A bounded role evaluation borrows a task's original commit, never its writable checkout.
use crate::{platform_plan::EngineeringPlatformAction, runtime_support::*};

const PREFIX: &str = "devdesk-trials/";

pub(crate) fn trial_id(source: &CodeLocation) -> Option<&str> {
    source.branch.strip_prefix(PREFIX)
}

pub(crate) fn trial_source(project: &Workspace, owner: &str, id: &str) -> Result<CodeLocation> {
    require(
        uuid::Uuid::parse_str(id).is_ok_and(|v| v.to_string() == id),
        "岗位对照缺少确切的执行身份",
    )?;
    let root = std::path::Path::new(&project.path)
        .parent()
        .ok_or_else(|| err("storage", "冻结仓库没有项目目录"))?;
    Ok(CodeLocation {
        owner: owner.into(),
        branch: format!("{PREFIX}{id}"),
        worktree: root
            .join("execution/worktrees/candidates")
            .join(id)
            .to_string_lossy()
            .into(),
    })
}

// Internal workspace grants are deliberately omitted from the rendered task.
// Follow its exact execution back to the admitted, project-scoped platform call.
pub(crate) fn matches_trial_view(
    state: &ProjectState,
    trees: &[RepositoryWorktree],
    view: &FrozenCode,
    task: &Value,
    id: &str,
) -> bool {
    let Some(instance) = task["source"]["workflow_instance_id"].as_str() else {
        return false;
    };
    let Ok(record) = state.configuration(instance) else {
        return false;
    };
    let Ok(run) = record.decode::<ConfiguredWorkflowInstance>() else {
        return false;
    };
    let Some(step) = run
        .steps
        .iter()
        .find(|step| task["source"]["execution_id"] == step.id)
    else {
        return false;
    };
    let Some(grant) = run
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.key == step.step)
        .and_then(|s| s.access.workspace_input.as_ref())
        .and_then(|key| step.inputs.get(key))
    else {
        return false;
    };
    let context = &view.context;
    record.refs.contains_key("improvement_evaluation")
        && run.root_instance_id == instance
        && run.project_id == context.project
        && grant["trial_id"] == id
        && grant["owner_id"] == context.source.owner
        && grant["revision"] == view.revision
        && trial_source(&context.workspace, &context.source.owner, id)
            .is_ok_and(|expected| expected.worktree == context.source.worktree)
        && trees.iter().any(|w| {
            w.kind == WorkspaceSlotKind::Child
                && w.project_id == context.project
                && w.owner_id == context.source.owner
                && w.base == view.revision
                && grant["workspace_id"] == w.id
        })
        && state.governance.iter().any(|r| {
            r.r#type == "platform_call"
                && r.scope == record.scope
                && r.data["root_instance_id"] == instance
                && r.data["handler"] == "workspace.snapshot"
                && r.data["status"] == "succeeded"
                && r.data["receipt"] == *grant
        })
}

impl Eng<'_> {
    pub(crate) fn prepare_trial(
        &self,
        _request: &PlatformToolRequest,
        _resources: &WorkflowResources,
        _operation: &str,
        _plan: &mut PlatformPlan,
    ) -> Result<EngineeringPlatformAction> {
        Err(err("scope_violation", "需要当前岗位对照授权"))
    }

    pub(crate) fn execute_trial(
        &self,
        operation: &RepositoryOperation,
        source: &CodeLocation,
        workspace: &str,
        fresh: bool,
    ) -> Result<Option<Value>> {
        let observed = if fresh {
            self.git().repository_operation(operation)?
        } else {
            self.git()
                .inspect_repository_operation(operation)?
                .ok_or_else(|| err("needs_reconciliation", "原对照副本尚无完整创建凭据"))?
        };
        let (
            RepositoryAction::CreateWorktree {
                base,
                branch: Some(branch),
                ..
            },
            RepositoryReceipt::WorkspaceSlot { worktree },
        ) = (&operation.action, observed)
        else {
            return Err(err("adapter_contract", "对照副本回执无效"));
        };
        require(
            worktree.owner_id == operation.id
                && worktree.operation_id == operation.id
                && worktree.project_id == operation.project_id
                && worktree.path == source.worktree
                && worktree.kind == WorkspaceSlotKind::Candidate
                && worktree.base == *base
                && worktree.branch == *branch,
            "实际对照副本偏离原授权",
        )?;
        Ok(Some(
            json!({"workspace_id":workspace,"owner_id":source.owner,"revision":base,"trial_id":operation.id}),
        ))
    }
}
