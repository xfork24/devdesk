//! Engineering facts stored in the platform's extension ledger.
use crate::repository::{
    GitHead, RepositoryAction, RepositoryOperation, RepositoryOperationStatus, RepositoryWorktree,
    WorkspaceSlotKind,
};
use devdesk_core::{
    ProjectStore,
    concurrency::{ResourceChange, ResourceKey, ResourceSnapshot},
    extension_runtime::one,
};
use devdesk_domain::{Result, err};
use serde_json::{Value, json};

pub const STORAGE_EXTENSION: &str = "engineering.git";
pub const WORKSPACE_RESOURCE: &str = "workspace";
const REVISION_RESOURCE: &str = "revision";
pub(crate) const CONNECTION_DEDUP: &str = "connection";
/// The reason of an operation whose real state the platform is about to look up.
pub(crate) const RECONCILE_REQUESTED: &str = "reconcile_requested";
pub(crate) const ADMISSION_CONFLICT: &str = "原物理观察已保留，原业务接纳版本冲突";

pub fn operation_value(op: &RepositoryOperation) -> Value {
    use RepositoryOperationStatus::*;
    let mut value = json!(op);
    let connect = matches!(op.action, RepositoryAction::Connect { .. });
    let (owner, dedup) = match &op.action {
        RepositoryAction::Connect { .. } => (None, Some(CONNECTION_DEDUP.to_owned())),
        RepositoryAction::CreateWorktree { owner, .. } => {
            (Some(owner.as_str()), Some(workspace_dedup(owner)))
        }
        _ => (None, None),
    };
    let runnable = matches!(op.status, Prepared | Dispatched | Observed)
        || (op.status == NeedsReconciliation
            && (op.reason == RECONCILE_REQUESTED || (connect && op.reason == ADMISSION_CONFLICT)));
    value["extension_id"] = json!(STORAGE_EXTENSION);
    value["kind"] = value["action"]["kind"].clone();
    value["owner_id"] = json!(owner);
    value["dedup_key"] = json!(dedup);
    value["runnable"] = json!(runnable);
    value["blocking"] = json!(runnable || (!connect && op.status == NeedsReconciliation));
    value["review_required"] = json!(connect && op.status == NeedsReconciliation);
    value
}

pub(crate) fn workspace_dedup(owner: &str) -> String {
    format!("workspace:{owner}")
}

pub fn operation_key(project: &str, id: &str) -> ResourceKey {
    ledger_key("extension_operation", project, id)
}

pub fn workspace_key(project: &str, id: &str) -> ResourceKey {
    ledger_key("extension_resource", project, id)
}

pub fn revision_key(project: &str, id: &str) -> ResourceKey {
    ledger_key("extension_resource", project, &format!("revision:{id}"))
}

pub(crate) fn ledger_key(kind: &str, project: &str, selector: &str) -> ResourceKey {
    ResourceKey::new(
        kind,
        json!([STORAGE_EXTENSION, project, selector]).to_string(),
    )
}

pub(crate) fn read_key(store: &dyn ProjectStore, key: ResourceKey) -> Result<ResourceSnapshot> {
    one(store, &key.kind, &key.id)
}

pub(crate) fn read_revision(
    store: &dyn ProjectStore,
    project: &str,
    id: &str,
) -> Result<ResourceSnapshot> {
    read_key(store, revision_key(project, id))
}

/// The mainline head the platform has recorded for `project`. New work is cut
/// from it, so it can lag the remote when someone pushed outside DevDesk.
pub fn recorded_main_head(store: &dyn ProjectStore, project: &str) -> Result<Option<String>> {
    let head = read_revision(store, project, &format!("main:{project}")).map(unwrap_resource)?;
    Ok(head_revision(head.value))
}

fn head_revision(value: Option<Value>) -> Option<String> {
    value
        .and_then(|v| v["revision"].as_str().map(str::to_owned))
        .filter(|s| !s.is_empty())
}

pub(crate) fn unwrap_resource(mut snapshot: ResourceSnapshot) -> ResourceSnapshot {
    snapshot.value = snapshot.value.map(|mut value| value["data"].take());
    snapshot
}

pub(crate) fn read_workspace(
    store: &dyn ProjectStore,
    project: &str,
    id: &str,
) -> Result<ResourceSnapshot> {
    read_key(store, workspace_key(project, id)).map(unwrap_resource)
}

pub(crate) fn workspace_owner_key(project: &str, owner: &str) -> ResourceKey {
    ResourceKey::new(
        "extension_resource_by_owner",
        json!([STORAGE_EXTENSION, project, WORKSPACE_RESOURCE, owner]).to_string(),
    )
}

pub(crate) fn read_workspace_owner(
    store: &dyn ProjectStore,
    project: &str,
    owner: &str,
) -> Result<ResourceSnapshot> {
    read_key(store, workspace_owner_key(project, owner)).map(unwrap_resource)
}

pub fn revision_change(head: &GitHead, revision: u64) -> ResourceChange {
    let id = format!("revision:{}", head.id);
    ResourceChange {
        resource: revision_key(&head.project_id, &head.id),
        value: json!({"extension_id":STORAGE_EXTENSION,"project_id":head.project_id,"id":id,
            "resource_type":REVISION_RESOURCE,"owner_id": head.id.strip_prefix("main:").unwrap_or(&head.id),
            "affects_catalog":false,"immutable_delete":true,"data":head,"revision":revision}),
    }
}

pub fn workspace_change(work: &RepositoryWorktree, revision: u64) -> ResourceChange {
    ResourceChange {
        resource: workspace_key(&work.project_id, &work.id),
        value: json!({"extension_id":STORAGE_EXTENSION,"project_id":work.project_id,"id":work.id,
            "resource_type":WORKSPACE_RESOURCE,"owner_id":work.owner_id,"slot_kind":work.kind,
            "unique_key":work.path,"operation_id":work.operation_id,
            "affects_catalog":work.kind == WorkspaceSlotKind::Mainline,"immutable_delete":true,
            "data":work,"revision":revision}),
    }
}

pub(crate) fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|e| err("storage", e.to_string()))
}

pub(crate) fn project_status(store: &dyn ProjectStore, project: &str) -> Result<ResourceSnapshot> {
    read_key(
        store,
        ResourceKey::new(
            "extension_project_status",
            json!([
                STORAGE_EXTENSION,
                project,
                CONNECTION_DEDUP,
                WORKSPACE_RESOURCE,
                "git"
            ])
            .to_string(),
        ),
    )
}

pub(crate) fn read_operation(store: &dyn ProjectStore, id: &str) -> Result<ResourceSnapshot> {
    if let Some(project) = store.project_id() {
        return read_key(store, operation_key(&project, id));
    }
    let mut selected = read_key(
        store,
        ResourceKey::new(
            "extension_operation_identity",
            json!([STORAGE_EXTENSION, id]).to_string(),
        ),
    )?;
    if let Some(project) = selected
        .value
        .as_ref()
        .and_then(|value| value["project_id"].as_str())
    {
        selected.resource = operation_key(project, id);
    }
    Ok(selected)
}

#[cfg(test)]
mod head_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_recorded_head_is_read_from_the_unwrapped_resource_and_ignores_blanks() {
        let sha = "2331185d4be8cbb229890088a6ac7c6bf01f3a89";
        let key = revision_key("p", "main:p");
        let stored = |data: Value| ResourceSnapshot {
            resource: key.clone(),
            revision: 7,
            value: Some(json!({ "data": data })),
        };
        let head = unwrap_resource(stored(json!({"id":"main:p","revision":sha}))).value;
        assert_eq!(head_revision(head).as_deref(), Some(sha));
        let blank = unwrap_resource(stored(json!({"id":"main:p","revision":""}))).value;
        assert_eq!(head_revision(blank), None);
        assert_eq!(head_revision(None), None);
    }
}
