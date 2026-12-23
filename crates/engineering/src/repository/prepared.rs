//! The repository a delegating run prepared, and the project that delivers into it.
use crate::{
    repository::RepositoryAction,
    repository::{RepositoryOperation, RepositoryOperationStatus},
    repository_ledger::{CONNECTION_DEDUP, ledger_key, read_key},
};
use devdesk_core::{
    Command, Engine, InvocationContext,
    concurrency::ResourceKey,
    extension_runtime::{WorkflowHeaderFacts, one, restored},
};
use devdesk_domain::{Result, StepExecutionStatus, err};
use serde_json::{Value, json};

const TOOL: &str = "github.repository.prepare";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedRepository {
    pub repository: String,
    pub mainline: String,
}

/// What this run's own preparation step reported; `None` when the run chose no repository.
pub fn prepared_repository(source: &Engine, root: &str) -> Result<Option<PreparedRepository>> {
    let instance = WorkflowHeaderFacts::read(source, root)?.instance;
    for step in instance
        .steps
        .iter()
        .rev()
        .filter(|step| step.status == StepExecutionStatus::Completed)
    {
        for output in step.outputs.values() {
            let row = one(source.store.as_ref(), "governance", output)?;
            if row.value.as_ref().is_none_or(|row| {
                row["type"] != "workflow_output" || row["data"]["provenance"]["tool"] != TOOL
            }) {
                continue;
            }
            return Ok(receipt(&restored(source, &row)?.data["value"]));
        }
    }
    Ok(None)
}

fn receipt(value: &Value) -> Option<PreparedRepository> {
    let field = |key: &str| {
        value[key]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    Some(PreparedRepository {
        repository: field("repository")?,
        mainline: field("default_branch")?,
    })
}

/// Where a project delivers: what its package's connection handler returned when the project
/// was created, or the repository connected to it since.
pub fn delivery_connection(engine: &Engine) -> Result<Value> {
    let project = engine.store.project_metadata()?;
    Ok(project.connection.unwrap_or_else(|| {
        project
            .workspace_definition
            .filter(|workspace| !workspace.repository.is_empty())
            .map_or(Value::Null, |workspace| {
                json!({"repository":workspace.repository,"mainline":workspace.mainline})
            })
    }))
}

/// How far a project is with a repository.
#[derive(Debug, PartialEq, Eq)]
enum Binding {
    Free,
    Pending,
    Bound,
}

fn binding(wanted: &PreparedRepository, target: &Engine, project: &str) -> Result<Binding> {
    let recorded = target
        .store
        .project_metadata()?
        .workspace_definition
        .map(|workspace| workspace.repository)
        .filter(|name| !name.is_empty());
    let operation = connection(target, project)?;
    let requested = operation.as_ref().map(|op| match &op.action {
        RepositoryAction::Connect { repository, .. } => repository.clone(),
        _ => String::new(),
    });
    let Some(actual) = recorded.or(requested) else {
        return Ok(Binding::Free);
    };
    if !actual.eq_ignore_ascii_case(&wanted.repository) {
        return Err(err(
            "repository_mismatch",
            format!(
                "承接研发的项目已接入 {actual}，本次要交付到 {}。请改选接入该仓库的研发项目，或新建一个研发项目",
                wanted.repository
            ),
        ));
    }
    match operation {
        // A project imported together with its working copy has no connection of its own.
        None => Ok(Binding::Bound),
        Some(op) => match op.status {
            RepositoryOperationStatus::Completed => Ok(Binding::Bound),
            RepositoryOperationStatus::NeedsReconciliation => Err(err(
                "repository_not_connected",
                format!("研发项目接入仓库 {actual} 没有成功：{}", op.reason),
            )),
            _ => Ok(Binding::Pending),
        },
    }
}

fn connection(target: &Engine, project: &str) -> Result<Option<RepositoryOperation>> {
    let key: ResourceKey = ledger_key("extension_op_by_dedup", project, CONNECTION_DEDUP);
    read_key(target.store.as_ref(), key)?
        .value
        .map(|value| serde_json::from_value(value).map_err(|e| err("storage", e.to_string())))
        .transpose()
}

/// Refuses a project that already works in another repository than the one prepared.
pub fn check_prepared_repository(
    source: &Engine,
    root: &str,
    target: &Engine,
    project: &str,
) -> Result<()> {
    match prepared_repository(source, root)? {
        Some(wanted) => binding(&wanted, target, project).map(|_| ()),
        None => Ok(()),
    }
}

/// Connects a project that has no repository yet to the one the delegating run prepared.
/// `false` while the connection is still being made.
pub fn bind_prepared_repository(
    source: &Engine,
    root: &str,
    target: &Engine,
    project: &str,
) -> Result<bool> {
    let Some(wanted) = prepared_repository(source, root)? else {
        return Ok(true);
    };
    match binding(&wanted, target, project)? {
        Binding::Bound => return Ok(true),
        Binding::Pending => return Ok(false),
        Binding::Free => {}
    }
    target.execute_in_context(
        "repository.connect",
        Command {
            command_id: format!("delegation-repository:{project}"),
            target: Some(project.into()),
            expected_revision: Some(target.store.project_metadata()?.revision),
            payload: json!({"repository":wanted.repository,"mainline":wanted.mainline}),
        },
        &InvocationContext::operator(Some(project.into()), root.into(), "delegated_repository"),
    )?;
    Ok(false)
}

/// Why a project's working copy does not exist yet: the reason to stop, or `None` when it is
/// only a matter of time.
pub(crate) fn missing_workspace_reason(target: &Engine, project: &str) -> Result<Option<String>> {
    Ok(match connection(target, project)? {
        None => Some(
            "项目还没有接入代码仓库，无法创建工作副本。请先为项目接入仓库，再重试本步骤".into(),
        ),
        Some(op) if op.status == RepositoryOperationStatus::NeedsReconciliation => Some(format!(
            "项目接入代码仓库没有成功：{}。请先核对仓库接入，再重试本步骤",
            op.reason
        )),
        Some(_) => None,
    })
}
