//! The repository a delegating run prepared, and the project that delivers into it.
use crate::{
    repository::RepositoryAction,
    repository::{RepositoryOperation, RepositoryOperationStatus},
    repository_ledger::{
        CONNECTION_DEDUP, ledger_key, operation_value, read_key, read_workspace_owner,
        recorded_main_head, workspace_dedup,
    },
};
use devdesk_core::{
    Command, Engine, InvocationContext,
    concurrency::ResourceSnapshot,
    extension_runtime::{
        WorkOwnerFacts, WorkflowHeaderFacts, extract_entity, one, restored, workspace_parent,
    },
};
use devdesk_domain::{Error, Result, StepExecutionStatus, err};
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
    operation(target, project, CONNECTION_DEDUP)
}

/// The one operation the platform keeps under this key, such as the connection of a project.
fn operation(target: &Engine, project: &str, dedup: &str) -> Result<Option<RepositoryOperation>> {
    let key = ledger_key("extension_op_by_dedup", project, dedup);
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

/// The recorded working copy of `owner`. While it is still being made the caller waits;
/// when nobody is making it any more, the refusal says why.
pub(crate) fn awaited_workspace(
    target: &Engine,
    project: &str,
    owner: &str,
) -> Result<ResourceSnapshot> {
    let found = read_workspace_owner(target.store.as_ref(), project, owner)?;
    if found.value.is_some() {
        return Ok(found);
    }
    Err(missing_workspace(target, project, owner)?
        .unwrap_or_else(|| err("resource_pending", "工作空间尚未就绪")))
}

/// Why the working copy of `owner` will not appear by itself, or `None` when it is only a
/// matter of time. A working copy is cut from the one of the parent work, and the topmost
/// one from the mainline of the project.
fn missing_workspace(target: &Engine, project: &str, owner: &str) -> Result<Option<Error>> {
    let store = target.store.as_ref();
    let mut owner = owner.to_owned();
    while owner != project {
        if let Some(op) = operation(target, project, &workspace_dedup(&owner))? {
            return Ok(stopped(&op).then(|| {
                err(
                    "workspace_failed",
                    format!(
                        "创建工作副本没有成功：{}。请先核对仓库操作，再重试本步骤",
                        op.reason
                    ),
                )
            }));
        }
        let facts = WorkOwnerFacts::read(store, &owner)?;
        let entity = (facts.owner.resource.kind == "governance")
            .then(|| extract_entity(&facts.owner, project))
            .transpose()?
            .flatten();
        owner = entity
            .as_ref()
            .and_then(|entity| workspace_parent(entity, project))
            .unwrap_or(project)
            .to_owned();
    }
    Ok(match connection(target, project)? {
        Some(op) => stopped(&op).then(|| {
            err(
                "repository_not_connected",
                format!(
                    "项目接入代码仓库没有成功：{}。请先核对仓库接入，再重试本步骤",
                    op.reason
                ),
            )
        }),
        // A project imported together with its working copy has no connection of its own.
        None if recorded_main_head(store, project)?.is_some() => None,
        None => Some(err(
            "repository_not_connected",
            "项目还没有接入代码仓库，无法创建工作副本。请先为项目接入仓库，再重试本步骤",
        )),
    })
}

/// A person has to look at the operation; the platform does not continue it by itself.
fn stopped(op: &RepositoryOperation) -> bool {
    op.status == RepositoryOperationStatus::NeedsReconciliation
        && operation_value(op)["runnable"] == false
}
