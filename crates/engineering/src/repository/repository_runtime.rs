//! Repository effects receive a once-only native grant. Their literal raw
//! observations survive conflicts with the original admission versions.
use crate::repository::*;
use crate::repository_ledger::*;
use devdesk_core::{
    Command, Engine, HookDispatcher, InvocationContext,
    concurrency::*,
    extension_runtime::{
        WorkOwnerFacts, WorkflowCommit, extract_entity, now, one, record, restored, update_record,
        version, workspace_parent,
    },
};
use devdesk_domain::*;
use serde_json::{Value, json};
use std::sync::Arc;

fn text(value: &Value, key: &str) -> Result<String> {
    value[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| err("invalid_params", format!("缺少 {key}")))
}

fn opt(value: &Value, key: &str) -> Option<String> {
    value[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn worktree_branch(
    domain: &Arc<dyn devdesk_core::ports::DomainReader>,
    project: &str,
    owner: &str,
    kind: WorkspaceSlotKind,
) -> Result<Option<String>> {
    let Some(value) = HookDispatcher::new(domain.as_ref()).invoke(
        project,
        "worktree_branch",
        json!({"owner": owner, "kind": kind}),
    )?
    else {
        return Ok(None);
    };
    require(
        value["owner"] == owner && value["kind"] == json!(kind),
        "领域策略改变了工作副本归属",
    )?;
    value["branch"]
        .as_str()
        .filter(|branch| {
            !branch.is_empty()
                && branch.len() <= 240
                && !branch.starts_with('-')
                && !branch.chars().any(char::is_control)
        })
        .map(|branch| Some(branch.to_owned()))
        .ok_or_else(|| err("invalid_domain_package", "领域策略返回了无效的分支"))
}

fn connection_target(project: &Value) -> Value {
    json!({
        "workspace": project["workspace"],
        "workspace_definition": project["workspace_definition"],
        "execution_mode": project["execution_mode"],
    })
}

// The v64 records remain immutable. Interpret their frozen guards against the
// corresponding v65 ledger key when resuming the original operation.
fn stored_guard(project: &str, mut guard: ResourceVersion) -> Result<ResourceVersion> {
    let id = &guard.resource.id;
    guard.resource = match guard.resource.kind.as_str() {
        "repository_operation" => operation_key(project, id),
        "repository_worktree" => workspace_key(project, id),
        "head" => revision_key(project, id),
        "repository_owner_eligible" => {
            let (original, owner, kind, slot): (String, String, String, Option<String>) =
                serde_json::from_str(id).map_err(|e| err("storage", e.to_string()))?;
            require(
                original == project && kind == "governance" && slot.is_none(),
                "旧工作副本资格与原项目或原归属不匹配",
            )?;
            ResourceKey::new(
                "extension_owner_eligible",
                json!([STORAGE_EXTENSION, project, WORKSPACE_RESOURCE, owner]).to_string(),
            )
        }
        _ => return Ok(guard),
    };
    Ok(guard)
}

fn stored_basis(project: &str, value: &Value) -> Result<ReadSet> {
    let basis: ReadSet =
        serde_json::from_value(value.clone()).map_err(|e| err("storage", e.to_string()))?;
    ReadSet::new(
        basis
            .versions()
            .iter()
            .cloned()
            .map(|guard| stored_guard(project, guard))
            .collect::<Result<Vec<_>>>()?,
    )
}

impl RepositoryRuntime<'_> {
    pub(crate) fn query_repository(&self, params: &Value) -> Result<Value> {
        let project = self
            .0
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "仓库读取需要项目"))?;
        let offset = params["offset"].as_u64().unwrap_or(0);
        let limit = params["limit"].as_u64().unwrap_or(50).clamp(1, 100);
        let page = |kind, resource_type| {
            ResourceKey::new(
                kind,
                json!([STORAGE_EXTENSION, project, resource_type, offset, limit]).to_string(),
            )
        };
        let keys = [
            ResourceKey::new("project", &project),
            page("extension_operation_page", None),
            page("extension_resource_page", Some(WORKSPACE_RESOURCE)),
        ];
        let [project, operations, worktrees]: [_; 3] = self
            .0
            .store
            .read_resources(&keys)?
            .try_into()
            .map_err(|_| err("storage", "仓库事实读取不完整"))?;
        let project = project
            .value
            .ok_or_else(|| err("not_found", "项目不存在"))?;
        let operations = operations
            .value
            .ok_or_else(|| err("storage", "仓库操作分页缺失"))?;
        let worktrees = worktrees
            .value
            .ok_or_else(|| err("storage", "仓库工作副本分页缺失"))?;
        Ok(json!({
            "project": project,
            "operations": operations["records"].as_array().into_iter().flatten().map(|row| {
                let fields = ["id", "project_id", "action", "status", "receipt", "reason", "revision"];
                Value::Object(fields.into_iter().map(|field| (field.to_owned(), row[field].clone())).collect())
            }).collect::<Vec<_>>(),
            "total_operations": operations["total"],
            "worktrees": worktrees["records"].as_array().into_iter().flatten().map(|row| &row["data"]).collect::<Vec<_>>(),
            "total_worktrees": worktrees["total"]
        }))
    }
}

pub(crate) struct RepositoryRuntime<'a>(pub(crate) &'a Engine);

impl<'a> RepositoryRuntime<'a> {
    pub(crate) fn prepare_native_worktree_intent(
        &self,
        commit: &mut WorkflowCommit<'_>,
        project: &str,
        owner: &str,
        kind: WorkspaceSlotKind,
        base: &str,
    ) -> Result<()> {
        let existing = read_key(
            self.0.store.as_ref(),
            ledger_key("extension_op_by_dedup", project, &workspace_dedup(owner)),
        )?;
        require(
            existing.value.is_none(),
            "该工作已有原始工作副本操作，请核对原操作",
        )?;
        let connection = read_key(
            self.0.store.as_ref(),
            ledger_key("extension_op_by_dedup", project, CONNECTION_DEDUP),
        )?;
        commit.witness([version(&existing), version(&connection)])?;
        let action = connection.value.as_ref().map(|op| &op["action"]);
        let branch = action
            .and_then(|a| a.get("branch_namespace"))
            .map(|name| {
                let namespace = name
                    .as_str()
                    .ok_or_else(|| err("storage", "仓库命名空间无效"))?;
                require(
                    action.is_some_and(|a| a["mainline"] == namespace),
                    "仓库目标分支已变化",
                )?;
                DeliveryBranch::named(namespace, kind, owner)
            })
            .transpose()?;
        let op = RepositoryOperation {
            id: commit.object_id(&format!("worktree:{owner}"))?,
            project_id: project.into(),
            action: RepositoryAction::CreateWorktree {
                owner: owner.into(),
                worktree_kind: kind,
                base: base.into(),
                branch,
            },
            status: RepositoryOperationStatus::Prepared,
            receipt: None,
            reason: String::new(),
            revision: 1,
        };
        let key = operation_key(&op.project_id, &op.id);
        commit.witness([ResourceVersion {
            resource: key.clone(),
            revision: 0,
        }])?;
        commit.change(ResourceChange {
            resource: key,
            value: operation_value(&op),
        })
    }
    pub(crate) fn native_repository_command(
        &self,
        method: &str,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Option<Value>> {
        if !matches!(
            method,
            "repository.connect" | "repository.refresh" | "repository.reconcile"
        ) {
            return Ok(None);
        }
        require(
            matches!(context.actor(), WorkflowActor::Human),
            "仓库控制需要实际 Human 来源",
        )?;
        if let Some(receipt) = self.0.store.replay_commit(&c.command_id, fingerprint)? {
            return Ok(Some(receipt.result));
        }
        let target = c
            .target
            .as_deref()
            .ok_or_else(|| err("invalid_params", "缺少原仓库归属"))?;
        let mut commit = WorkflowCommit::new(self.0, method, c, context)?;
        if method == "repository.reconcile" {
            let selected = read_operation(self.0.store.as_ref(), target)?;
            let mut op: RepositoryOperation = serde_json::from_value(
                selected
                    .value
                    .clone()
                    .ok_or_else(|| err("not_found", "原仓库操作缺失"))?,
            )
            .map_err(|e| err("storage", e.to_string()))?;
            context.require_project(&op.project_id)?;
            require(
                c.expected_revision == Some(selected.revision)
                    && op.status == RepositoryOperationStatus::NeedsReconciliation
                    && op.reason != RECONCILE_REQUESTED,
                "仓库原版本已变化或无需核对",
            )?;
            op.reason = RECONCILE_REQUESTED.into();
            op.revision += 1;
            commit.witness([version(&selected)])?;
            commit.change(ResourceChange {
                resource: selected.resource,
                value: operation_value(&op),
            })?;
            return commit.finish(fingerprint, json!({"id":target})).map(Some);
        }
        let owner = WorkOwnerFacts::read(self.0.store.as_ref(), target)?;
        require(
            owner.owner.resource.kind == "project",
            "仓库需要 Project 归属",
        )?;
        owner.require_revision(c.expected_revision)?;
        context.require_project(&owner.project)?;
        commit.witness(owner.read_set.versions().iter().cloned())?;
        let selected = project_status(self.0.store.as_ref(), target)?;
        let flags = selected
            .value
            .as_ref()
            .ok_or_else(|| err("storage", "仓库状态缺失"))?;
        commit.witness([version(&selected)])?;
        require(
            flags["pending"] == false && flags["platform_pending"] == false,
            "请先完成或核对当前仓库/Git 操作",
        )?;
        let project: Project = serde_json::from_value(owner.owner.value.clone().unwrap())
            .map_err(|e| err("storage", e.to_string()))?;
        let action = if method == "repository.connect" {
            require(
                flags["connection_exists"] == false,
                "仓库登记已有原操作，请核对原操作",
            )?;
            let repository = text(&c.payload, "repository")?;
            let parts = repository.split('/').collect::<Vec<_>>();
            require(
                parts.len() == 2
                    && parts.iter().all(|s| {
                        !s.is_empty()
                            && s.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                    }),
                "仓库应为 GitHub owner/repo",
            )?;
            let mainline = opt(&c.payload, "mainline").unwrap_or_else(|| "main".into());
            require(!mainline.is_empty(), "主干分支不可为空")?;
            let branch_namespace = DeliveryBranch::namespace_for(&c.payload, &mainline)?;
            RepositoryAction::Connect {
                repository,
                mainline,
                branch_namespace,
            }
        } else {
            let worktree = read_workspace_owner(self.0.store.as_ref(), target, target)?;
            let workspace: RepositoryWorktree = serde_json::from_value(
                worktree
                    .value
                    .clone()
                    .ok_or_else(|| err("blocked", "主干工作副本未就绪"))?,
            )
            .map_err(|e| err("storage", e.to_string()))?;
            let head = read_revision(self.0.store.as_ref(), target, &format!("main:{target}"))
                .map(unwrap_resource)?;
            let expected = text(
                head.value
                    .as_ref()
                    .ok_or_else(|| err("blocked", "原主干代码头缺失"))?,
                "revision",
            )?;
            commit.witness([version(&worktree), version(&head)])?;
            let location = CodeLocation {
                owner: target.into(),
                branch: workspace.branch,
                worktree: workspace.path,
            };
            let context = RepositoryContext {
                project: target.into(),
                workspace: project
                    .workspace_definition
                    .ok_or_else(|| err("blocked", "仓库定义缺失"))?,
                source: location.clone(),
                target: location,
                origin: Origin::External,
            };
            let revision = if c.payload.get("revision").is_some() {
                text(&c.payload, "revision")?
            } else {
                if !c
                    .payload
                    .as_object()
                    .is_some_and(|fields| fields.is_empty())
                {
                    return Err(err(
                        "invalid_params",
                        "同步仓库需要空 payload 或确切远端 SHA",
                    ));
                }
                require(
                    context.target.branch == context.workspace.mainline,
                    "工作区与已登记主线不符",
                )?;
                crate::ports::engineering_services(self.0)
                    .git
                    .as_ref()
                    .observe_delivery_target(&context)?
                    .ok_or_else(|| {
                        err(
                            "not_found",
                            format!("远端主线分支不存在：{}", context.target.branch),
                        )
                    })?
            };
            require(
                matches!(revision.len(), 40 | 64)
                    && revision.bytes().all(|b| b.is_ascii_hexdigit()),
                "需要原观察到的确切远端 SHA",
            )?;
            RepositoryAction::RefreshMainline {
                context,
                expected,
                revision,
            }
        };
        let op = RepositoryOperation {
            id: commit.object_id("repository-operation")?,
            project_id: target.into(),
            action,
            status: RepositoryOperationStatus::Prepared,
            receipt: None,
            reason: String::new(),
            revision: 1,
        };
        let basis = ReadSet::new(
            commit
                .reads
                .versions()
                .iter()
                .filter(|v| v.resource.kind != "extension_project_status")
                .cloned()
                .collect(),
        )?;
        let connect_target = matches!(op.action, RepositoryAction::Connect { .. })
            .then(|| connection_target(owner.owner.value.as_ref().unwrap()));
        let mut authorization = record(
            "repository_authorization",
            op.id.clone(),
            Scope::project(target),
            "仓库原始写入资格".into(),
            1,
            None,
            json!({"basis":basis,"actor":context.actor(),"command":c,"action":op.action,"connection_target":connect_target}),
            true,
        );
        authorization.id = format!("repository-authorization:{}", op.id);
        commit.insert_record(&authorization)?;
        let key = operation_key(&op.project_id, &op.id);
        commit.witness([ResourceVersion {
            resource: key.clone(),
            revision: 0,
        }])?;
        commit.change(ResourceChange {
            resource: key,
            value: operation_value(&op),
        })?;
        commit
            .finish(
                fingerprint,
                json!({"id":op.id,"operation_id":op.id,"accepted":true}),
            )
            .map(Some)
    }
    pub fn prepare_task_worktrees(&self) -> Result<()> {
        let key = "task-worktree-page";
        let after = self.0.runtime_cursor_get(key)?.unwrap_or_default();
        let mut page = read_key(
            self.0.store.as_ref(),
            ResourceKey::new(
                "extension_unprovisioned_owner_page",
                json!([
                    STORAGE_EXTENSION,
                    self.0.store.project_id().unwrap_or_default(),
                    WORKSPACE_RESOURCE,
                    "create_worktree",
                    &after
                ])
                .to_string(),
            ),
        )?;
        let mut ids: Vec<Id> = serde_json::from_value(page.value.take().unwrap_or(json!([])))
            .map_err(|e| err("storage", e.to_string()))?;
        if ids.is_empty() && !after.is_empty() {
            ids = serde_json::from_value(
                read_key(
                    self.0.store.as_ref(),
                    ResourceKey::new(
                        "extension_unprovisioned_owner_page",
                        json!([
                            STORAGE_EXTENSION,
                            self.0.store.project_id().unwrap_or_default(),
                            WORKSPACE_RESOURCE,
                            "create_worktree",
                            ""
                        ])
                        .to_string(),
                    ),
                )?
                .value
                .unwrap_or(json!([])),
            )
            .map_err(|e| err("storage", e.to_string()))?;
        }
        for id in ids {
            self.0.runtime_cursor_set(key, id.clone())?;
            let owner = WorkOwnerFacts::read(self.0.store.as_ref(), &id)?;
            if owner.owner.resource.kind != "governance" {
                continue;
            }
            let Some(entity) = extract_entity(&owner.owner, &owner.project)? else {
                continue;
            };
            let (base_head_id, kind) = match workspace_parent(&entity, &owner.project) {
                Some(parent) => (parent.to_owned(), WorkspaceSlotKind::Child),
                None => (
                    format!("main:{}", owner.project),
                    WorkspaceSlotKind::Primary,
                ),
            };
            let head = read_revision(self.0.store.as_ref(), &owner.project, &base_head_id)
                .map(unwrap_resource)?;
            let Some(base) = head
                .value
                .as_ref()
                .and_then(|v| v["revision"].as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let reads = owner.read_set.clone().merge([version(&head)])?;
            let c = Command {
                command_id: format!("entity-worktree:{id}"),
                target: Some(id.clone()),
                expected_revision: Some(owner.owner.revision),
                payload: json!({"base":base}),
            };
            let context = InvocationContext::workflow(
                WorkflowActor::Coordinator {
                    source_id: id.clone(),
                },
                Some(owner.project.clone()),
            );
            let mut commit = WorkflowCommit::new(self.0, "runtime.entity.worktree", &c, &context)?;
            commit.coordinator_origin = Some(json!({"kind":"runtime_coordinator","owner_id":id}));
            commit.witness(reads.versions().iter().cloned())?;
            self.prepare_native_worktree_intent(&mut commit, &owner.project, &id, kind, base)?;
            let fingerprint = configuration_hash(&("entity-worktree/v1", &id, base));
            match commit.finish(&fingerprint, json!({"id":id})) {
                Err(error)
                    if matches!(error.code.as_str(), "storage_busy" | "revision_conflict") =>
                {
                    continue;
                }
                result => {
                    result?;
                }
            }
        }
        Ok(())
    }
    pub fn tick_repositories(&self) -> Result<()> {
        self.prepare_task_worktrees()?;
        let began = std::time::Instant::now();
        let key = "repository-page";
        let after = self.0.runtime_cursor_get(key)?.unwrap_or_default();
        let mut page = read_key(
            self.0.store.as_ref(),
            ledger_key(
                "extension_ops_runnable_page",
                &self.0.store.project_id().unwrap_or_default(),
                &after,
            ),
        )?;
        let mut ids: Vec<Id> = serde_json::from_value(page.value.take().unwrap_or(json!([])))
            .map_err(|e| err("storage", e.to_string()))?;
        if ids.is_empty() && !after.is_empty() {
            ids = serde_json::from_value(
                read_key(
                    self.0.store.as_ref(),
                    ledger_key(
                        "extension_ops_runnable_page",
                        &self.0.store.project_id().unwrap_or_default(),
                        "",
                    ),
                )?
                .value
                .unwrap_or(json!([])),
            )
            .map_err(|e| err("storage", e.to_string()))?;
        }
        for (n, id) in ids.iter().enumerate() {
            if n > 0 && began.elapsed() >= std::time::Duration::from_millis(25) {
                break;
            }
            self.0.runtime_cursor_set(key, id.clone())?;
            match self.drive_native_repository(id) {
                Err(error)
                    if matches!(
                        error.code.as_str(),
                        "storage_busy" | "revision_conflict" | "resource_pending"
                    ) =>
                {
                    continue;
                }
                result => result?,
            }
        }
        Ok(())
    }
    fn check_connection_target(
        &self,
        op: &RepositoryOperation,
        target: &Value,
        reads: &mut ReadSet,
    ) -> Result<ResourceSnapshot> {
        let RepositoryAction::Connect {
            repository,
            mainline,
            ..
        } = &op.action
        else {
            unreachable!("only connect updates the repository binding");
        };
        let selected = one(self.0.store.as_ref(), "project", &op.project_id)?;
        let project = selected
            .value
            .as_ref()
            .ok_or_else(|| err("not_found", "原项目缺失"))?;
        let unchanged = if target.is_null() {
            // Older grants saved only the whole Project version. When that
            // changed, accept only the still-unconnected original destination.
            reads.require(&selected.resource).ok() == Some(selected.revision)
                || (project["execution_mode"] == "live"
                    && project["workspace"] == ""
                    && project["workspace_definition"]["path"] == ""
                    && project["workspace_definition"]["repository"]
                        .as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case(repository))
                    && project["workspace_definition"]["mainline"] == *mainline)
        } else {
            connection_target(project) == *target
        };
        if !unchanged {
            return Err(err(
                "repository_target_changed",
                "仓库接入的原目标或工作区已变化",
            ));
        }
        // This is a fresh compare-and-swap for updating the Project row. Its
        // unrelated fields (for example title, concurrency, config revision)
        // are copied from the current row, never from the original grant.
        *reads = ReadSet::new(
            reads
                .versions()
                .iter()
                .filter(|entry| entry.resource != selected.resource)
                .cloned()
                .collect(),
        )?
        .merge([version(&selected)])?;
        Ok(selected)
    }
    fn drive_native_repository(&self, id: &str) -> Result<()> {
        let selected = read_operation(self.0.store.as_ref(), id)?;
        let op: RepositoryOperation = serde_json::from_value(
            selected
                .value
                .clone()
                .ok_or_else(|| err("not_found", "原仓库操作缺失"))?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        if op.status == RepositoryOperationStatus::Completed {
            return Ok(());
        }
        let connect = matches!(op.action, RepositoryAction::Connect { .. });
        let reconcile = op.status == RepositoryOperationStatus::NeedsReconciliation
            && op.reason == RECONCILE_REQUESTED;
        let recover_legacy = connect
            && op.status == RepositoryOperationStatus::NeedsReconciliation
            && op.reason == ADMISSION_CONFLICT;
        let key = ResourceKey::new("governance", format!("repository-effect:{id}"));
        let previous = one(self.0.store.as_ref(), "governance", &key.id)?;
        let (fresh, effect, mut operation) = if previous.value.is_none() {
            require(
                op.status == RepositoryOperationStatus::Prepared,
                "原仓库操作已有外部尝试，缺少旧意图时不能重发",
            )?;
            let mut basis = ReadSet::default();
            let mut target = Value::Null;
            let authorization = one(
                self.0.store.as_ref(),
                "governance",
                &format!("repository-authorization:{id}"),
            )?;
            if authorization.value.is_some() {
                let original = restored(self.0, &authorization)?;
                require(
                    original.r#type == "repository_authorization"
                        && original.definition_id == op.id
                        && original.data["action"] == json!(op.action),
                    "仓库操作改变了原授权",
                )?;
                basis = stored_basis(&op.project_id, &original.data["basis"])?;
                basis = basis.merge([version(&authorization)])?;
                target = original.data["connection_target"].clone();
            }
            let mut additions = vec![];
            let mut qualifiers = vec![];
            match &op.action {
                RepositoryAction::Connect { .. } => {
                    let project = self.check_connection_target(&op, &target, &mut basis)?;
                    target = connection_target(project.value.as_ref().unwrap());
                    for resource in [
                        revision_key(&op.project_id, &format!("main:{}", op.project_id)),
                        workspace_key(&op.project_id, &op.project_id),
                    ] {
                        let row = one(self.0.store.as_ref(), &resource.kind, &resource.id)?;
                        require(row.value.is_none(), "原仓库目标已存在，不能覆盖")?;
                        basis = basis.merge([version(&row)])?;
                    }
                }
                RepositoryAction::CreateWorktree {
                    owner,
                    worktree_kind,
                    ..
                } => {
                    let owner = WorkOwnerFacts::read(self.0.store.as_ref(), owner)?;
                    owner.require_editable()?;
                    require(
                        owner.project == op.project_id
                            && matches!(
                                (owner.owner.resource.kind.as_str(), worktree_kind),
                                (
                                    "governance",
                                    WorkspaceSlotKind::Primary | WorkspaceSlotKind::Child
                                )
                            ),
                        "原工作副本归属不符",
                    )?;
                    // Full owner versions authorize the external attempt. Its
                    // receipt depends on identity/scope/editability, not a
                    // concurrent status transition.
                    qualifiers.extend(owner.read_set.versions().iter().cloned());
                    let eligibility = one(
                        self.0.store.as_ref(),
                        "extension_owner_eligible",
                        &json!([
                            STORAGE_EXTENSION,
                            op.project_id,
                            WORKSPACE_RESOURCE,
                            owner.id
                        ])
                        .to_string(),
                    )?;
                    require(
                        eligibility
                            .value
                            .as_ref()
                            .is_some_and(|v| v["eligible"] == true),
                        "工作副本原归属已冻结或变化",
                    )?;
                    basis = basis.merge([version(&eligibility)])?.merge(
                        owner
                            .read_set
                            .versions()
                            .iter()
                            .filter(|v| v.resource.kind == "project_live")
                            .cloned(),
                    )?;
                    let workspace =
                        read_workspace(self.0.store.as_ref(), &op.project_id, &owner.id)?;
                    require(workspace.value.is_none(), "工作副本已有实际归属")?;
                    basis = basis.merge([version(&workspace)])?;
                    let head = read_revision(self.0.store.as_ref(), &op.project_id, &owner.id)?;
                    require(head.value.is_none(), "工作副本代码头已存在")?;
                    basis = basis.merge([version(&head)])?;
                }
                RepositoryAction::RefreshMainline { context, .. } => {
                    let writers = one(
                        self.0.store.as_ref(),
                        "conversation_writers",
                        &op.project_id,
                    )?;
                    if !writers
                        .value
                        .as_ref()
                        .and_then(Value::as_array)
                        .is_some_and(|rows| {
                            rows.iter()
                                .all(|w| w["workspace_path"] != context.target.worktree)
                        })
                    {
                        return Err(err("resource_pending", "主干仍有活动写者或未核对操作"));
                    }
                    let mut fence = record(
                        "platform_workspace_fence",
                        op.id.clone(),
                        Scope::project(&op.project_id),
                        "主干同步工作副本资格".into(),
                        1,
                        None,
                        json!({"status":"active","workspace_path":context.target.worktree,"operation_id":op.id,"origin":"kernel_repository"}),
                        false,
                    );
                    fence.id = format!("repository-fence:{}", op.id);
                    let key = ResourceKey::new("governance", &fence.id);
                    additions.push((
                        ResourceVersion {
                            resource: key.clone(),
                            revision: 0,
                        },
                        ResourceChange {
                            resource: key.clone(),
                            value: fence.to_storage(),
                        },
                    ));
                    basis = basis.merge([ResourceVersion {
                        resource: key,
                        revision: 1,
                    }])?;
                    qualifiers.push(version(&writers));
                }
                _ => return Err(err("unsupported", "该仓库写入已由独立平台操作协议接管")),
            }
            let mut dispatched = op.clone();
            if let RepositoryAction::CreateWorktree {
                owner,
                worktree_kind,
                branch,
                ..
            } = &mut dispatched.action
                && branch.is_none()
                && let Some(domain) = &self.0.domain_reader
                && let Some(planned) =
                    worktree_branch(domain, &op.project_id, owner, *worktree_kind)?
            {
                *branch = Some(planned);
            }
            dispatched.status = RepositoryOperationStatus::Dispatched;
            dispatched.revision += 1;
            let mut effect = record(
                "repository_effect_intent",
                op.id.clone(),
                Scope::project(&op.project_id),
                "原仓库外部操作固定资格".into(),
                1,
                None,
                json!({"operation":dispatched,"operation_version":{"resource":selected.resource,"revision":selected.revision+1},"basis":basis,"issuer":"kernel_repository","connection_target":target}),
                true,
            );
            effect.id = key.id.clone();
            let mut grant_reads = ReadSet::new(
                basis
                    .versions()
                    .iter()
                    .filter(|v| {
                        !additions
                            .iter()
                            .any(|(_, change)| change.resource == v.resource)
                    })
                    .cloned()
                    .collect(),
            )?
            .merge([version(&selected), version(&previous)])?;
            let mut changes = vec![
                ResourceChange {
                    resource: key,
                    value: self.0.store.encode_runtime_record(&effect)?,
                },
                ResourceChange {
                    resource: selected.resource.clone(),
                    value: operation_value(&dispatched),
                },
            ];
            grant_reads = grant_reads.merge(qualifiers)?;
            for (guard, change) in additions {
                grant_reads = grant_reads.merge([guard])?;
                changes.push(change);
            }
            let outcome = self.0.store.submit_changes(&PreparedChangeSet {
                command_id: effect.id.clone(),
                fingerprint: configuration_hash(&effect.data),
                read_set: grant_reads,
                changes,
                result: json!({"id":effect.id}),
                time: now() as i64,
            })?;
            (outcome.applied, effect, dispatched)
        } else {
            let effect = restored(self.0, &previous)?;
            require(
                effect.r#type == "repository_effect_intent"
                    && effect.immutable
                    && effect.definition_id == op.id,
                "原仓库执行意图缺失或改变",
            )?;
            let original: RepositoryOperation =
                serde_json::from_value(effect.data["operation"].clone())
                    .map_err(|e| err("storage", e.to_string()))?;
            require(
                json!(original.action) == json!(op.action) && original.project_id == op.project_id,
                "仓库重入不能换原操作",
            )?;
            (false, effect, original)
        };
        let observed_key = ResourceKey::new("governance", format!("repository-observation:{id}"));
        let observed = one(self.0.store.as_ref(), "governance", &observed_key.id)?;
        let result: Result<RepositoryReceipt> = if let Some(raw) = &observed.value {
            serde_json::from_value(
                self.0.store.restore_runtime_record(raw)?["data"]["result"].clone(),
            )
            .map_err(|e| err("storage", e.to_string()))?
        } else {
            let result = if fresh {
                crate::ports::engineering_services(self.0)
                    .git
                    .as_ref()
                    .repository_operation(&operation)
            } else {
                let inspected = crate::ports::engineering_services(self.0)
                    .git
                    .as_ref()
                    .inspect_repository_operation(&operation)?;
                let result = inspected.ok_or_else(|| {
                    err(
                        "needs_reconciliation",
                        "原仓库操作结果未知；只核对原身份，不重发",
                    )
                });
                if result.is_err()
                    && effect.data["operation_version"]["resource"]["kind"]
                        != "repository_operation"
                {
                    return result.map(|_| ());
                }
                result
            };
            let mut row = record(
                "repository_effect_observation",
                op.id.clone(),
                effect.scope.clone(),
                "原仓库外部观察".into(),
                1,
                None,
                json!({"effect_id":effect.id,"operation_version":effect.data["operation_version"],"result":result,"issuer":"external_git"}),
                true,
            );
            row.id = observed_key.id.clone();
            self.0.store.commit_changes(&PreparedChangeSet {
                command_id: observed_key.id.clone(),
                fingerprint: configuration_hash(&row.data),
                read_set: ReadSet::new(vec![version(&observed)])?,
                changes: vec![ResourceChange {
                    resource: observed_key.clone(),
                    value: self.0.store.encode_runtime_record(&row)?,
                }],
                result: json!({"id":row.id}),
                time: now() as i64,
            })?;
            result
        };
        let positive = if reconcile {
            let key = ResourceKey::new(
                "governance",
                format!("repository-reconciled:{}:{}", id, op.revision),
            );
            let prior = one(self.0.store.as_ref(), &key.kind, &key.id)?;
            let inspected: Result<RepositoryReceipt> = if let Some(raw) = &prior.value {
                serde_json::from_value(
                    self.0.store.restore_runtime_record(raw)?["data"]["result"].clone(),
                )
                .map_err(|e| err("storage", e.to_string()))?
            } else {
                crate::ports::engineering_services(self.0)
                    .git
                    .as_ref()
                    .inspect_repository_operation(&operation)
                    .and_then(|receipt| {
                        if let Some(receipt) = receipt {
                            return Ok(receipt);
                        }
                        if let Err(original_error) = &result
                            && matches!(operation.action, RepositoryAction::Connect { .. })
                        {
                            let mut basis = stored_basis(&op.project_id, &effect.data["basis"])?;
                            self.check_connection_target(
                                &operation,
                                &effect.data["connection_target"],
                                &mut basis,
                            )?;
                            let keys: Vec<_> = basis
                                .versions()
                                .iter()
                                .map(|v| v.resource.clone())
                                .collect();
                            let current = self.0.store.read_resources(&keys)?;
                            require(
                                current.len() == keys.len()
                                    && current.iter().all(|row| {
                                        basis
                                            .require(&row.resource)
                                            .is_ok_and(|revision| revision == row.revision)
                                    }),
                                "仓库接入的原授权版本已变化",
                            )?;
                            return crate::ports::engineering_services(self.0)
                                .git
                                .as_ref()
                                .resume_connection(&operation, original_error)?
                                .ok_or_else(|| original_error.clone());
                        }
                        Err(err(
                            "needs_reconciliation",
                            "原物理操作仍未确认，保留原错误",
                        ))
                    })
            };
            if let Err(error) = &inspected
                && error.code == "resource_pending"
            {
                return Err(error.clone());
            }
            let mut row = record(
                "repository_effect_observation",
                op.id.clone(),
                effect.scope.clone(),
                "显式核对原仓库结果".into(),
                1,
                None,
                json!({"effect_id":effect.id,"original_observation":observed_key.id,"reconciliation_version":version(&selected),"result":inspected}),
                true,
            );
            row.id = key.id.clone();
            if prior.value.is_none() {
                self.0.store.commit_changes(&PreparedChangeSet {
                    command_id: key.id.clone(),
                    fingerprint: configuration_hash(&row.data),
                    read_set: ReadSet::new(vec![version(&prior), version(&selected)])?,
                    changes: vec![ResourceChange {
                        resource: key.clone(),
                        value: self.0.store.encode_runtime_record(&row)?,
                    }],
                    result: json!({"id":row.id}),
                    time: now() as i64,
                })?;
            }
            Some((
                ResourceVersion {
                    resource: key,
                    revision: 1,
                },
                inspected,
            ))
        } else {
            None
        };
        let expected: ResourceVersion =
            serde_json::from_value(effect.data["operation_version"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        let current = if reconcile || recover_legacy {
            version(&selected)
        } else {
            stored_guard(&op.project_id, expected)?
        };
        let observation = positive
            .as_ref()
            .map(|(v, _)| v.clone())
            .unwrap_or(ResourceVersion {
                resource: observed_key,
                revision: 1,
            });
        let actual = positive.map(|(_, r)| r).unwrap_or(result);
        let mut changes = vec![];
        let mut reads = stored_basis(&op.project_id, &effect.data["basis"])?;
        let evidence = ReadSet::new(vec![
            current.clone(),
            observation.clone(),
            ResourceVersion {
                resource: ResourceKey::new("governance", &effect.id),
                revision: 1,
            },
        ])?;
        reads = reads.merge(evidence.versions().iter().cloned())?;
        match &actual {
            Ok(receipt) => {
                // Raw supplier facts stay immutable even when they violate
                // the original contract. Reject the projection and retain the
                // physical fence for an explicit read-only reconciliation.
                let original_reads = reads.clone();
                match self.prepare_repository_receipt(
                    &operation,
                    receipt,
                    &effect.data["connection_target"],
                    &mut reads,
                    &mut changes,
                ) {
                    Ok(()) => {
                        operation.status = RepositoryOperationStatus::Completed;
                        operation.receipt = Some(receipt.clone());
                        operation.reason.clear();
                    }
                    Err(error) => {
                        reads = if connect {
                            evidence.clone()
                        } else {
                            original_reads
                        };
                        changes.clear();
                        operation.status = RepositoryOperationStatus::NeedsReconciliation;
                        operation.reason = format!("receipt_rejected · {error}");
                    }
                }
            }
            Err(error) => {
                if connect {
                    reads = evidence;
                }
                operation.status = RepositoryOperationStatus::NeedsReconciliation;
                // A working copy concerns this machine only. The first look at an interrupted
                // one finishes it; a person is asked when that did not settle it either.
                let finish = !reconcile
                    && error.code == "needs_reconciliation"
                    && matches!(operation.action, RepositoryAction::CreateWorktree { .. });
                operation.reason = if finish {
                    RECONCILE_REQUESTED.into()
                } else {
                    format!("{} · {}", error.code, error.message)
                };
            }
        }
        operation.revision = current.revision + 1;
        changes.push(ResourceChange {
            resource: current.resource.clone(),
            value: operation_value(&operation),
        });
        let result = self.0.store.commit_changes(&PreparedChangeSet {
            command_id: format!("repository-admit:{id}:{}", current.revision),
            fingerprint: configuration_hash(&(
                "repository-admit/v1",
                &effect.id,
                &actual,
                current.revision,
            )),
            read_set: reads,
            changes,
            result: json!({"id":id}),
            time: now() as i64,
        });
        match result {
            Err(error)
                if connect
                    && error.code == "revision_conflict"
                    && error.context.iter().any(|context| {
                        context.operation == "verify_read_set"
                            && context.details["resource"]["kind"] == "project"
                            && context.details["resource"]["id"] == op.project_id
                    }) =>
            {
                // Retry only admission of the already persisted observation.
                return Err(error);
            }
            Err(error) if error.code == "revision_conflict" => {
                let selected = read_operation(self.0.store.as_ref(), id)?;
                let mut original: RepositoryOperation = serde_json::from_value(
                    selected
                        .value
                        .clone()
                        .ok_or_else(|| err("not_found", "原仓库操作缺失"))?,
                )
                .map_err(|e| err("storage", e.to_string()))?;
                if original.status != RepositoryOperationStatus::Completed {
                    original.status = RepositoryOperationStatus::NeedsReconciliation;
                    original.reason = if connect {
                        format!("仓库接入条件已变化 · {}", error.message)
                    } else {
                        ADMISSION_CONFLICT.into()
                    };
                    original.revision += 1;
                    self.0.store.commit_changes(&PreparedChangeSet {
                        command_id: format!("repository-conflict:{id}:{}", selected.revision),
                        fingerprint: configuration_hash(&json!(original)),
                        read_set: ReadSet::new(vec![version(&selected), observation])?,
                        changes: vec![ResourceChange {
                            resource: selected.resource,
                            value: operation_value(&original),
                        }],
                        result: json!({"id":id}),
                        time: now() as i64,
                    })?;
                }
            }
            result => {
                result?;
            }
        }
        Ok(())
    }
    fn prepare_repository_receipt(
        &self,
        op: &RepositoryOperation,
        receipt: &RepositoryReceipt,
        target: &Value,
        reads: &mut ReadSet,
        changes: &mut Vec<ResourceChange>,
    ) -> Result<()> {
        let mut worktree = None;
        match (&op.action, receipt) {
            (
                RepositoryAction::Connect {
                    repository,
                    mainline,
                    ..
                },
                RepositoryReceipt::Connected {
                    export,
                    policy,
                    workspace,
                    head,
                    worktree: work,
                },
            ) => {
                require(
                    export.matches_tree(&op.project_id, head)
                        && policy.compatible
                        && policy.repository.eq_ignore_ascii_case(repository)
                        && policy.branch == *mainline
                        && policy.head.as_ref() == Some(head)
                        && workspace.repository == *repository
                        && workspace.mainline == *mainline
                        && workspace.path == format!("{}/repository", self.0.store.root())
                        && work.owner_id == op.project_id
                        && work.kind == WorkspaceSlotKind::Mainline
                        && work.base == *head,
                    "仓库接入回执改变了原请求或策略依据",
                )?;
                let selected = self.check_connection_target(op, target, reads)?;
                let mut next = selected
                    .value
                    .ok_or_else(|| err("not_found", "Project 缺失"))?;
                next["workspace"] = json!(workspace.path);
                next["workspace_definition"] = json!(workspace);
                next["execution_mode"] = json!("live");
                next["revision"] = json!(selected.revision + 1);
                changes.push(ResourceChange {
                    resource: selected.resource,
                    value: next,
                });
                changes.push(revision_change(
                    &GitHead {
                        id: format!("main:{}", op.project_id),
                        project_id: op.project_id.clone(),
                        revision: head.clone(),
                    },
                    1,
                ));
                worktree = Some(work);
            }
            (
                RepositoryAction::CreateWorktree {
                    owner,
                    worktree_kind,
                    base,
                    branch,
                },
                RepositoryReceipt::WorkspaceSlot { worktree: work },
            ) => {
                require(
                    work.owner_id == *owner
                        && work.kind == *worktree_kind
                        && work.base == *base
                        && branch.as_ref().is_none_or(|branch| branch == &work.branch),
                    "工作副本回执改变了原请求",
                )?;
                if matches!(
                    worktree_kind,
                    WorkspaceSlotKind::Primary | WorkspaceSlotKind::Child
                ) {
                    let key = revision_key(&op.project_id, owner);
                    let existing_head = one(self.0.store.as_ref(), &key.kind, &key.id)?;
                    if existing_head.value.is_none() {
                        *reads = reads.merge([version(&existing_head)])?;
                        changes.push(revision_change(
                            &GitHead {
                                id: owner.to_owned(),
                                project_id: op.project_id.clone(),
                                revision: base.clone(),
                            },
                            existing_head.revision + 1,
                        ));
                    }
                }
                worktree = Some(work);
            }
            (
                RepositoryAction::RefreshMainline {
                    context,
                    expected,
                    revision,
                },
                RepositoryReceipt::MainlineRefreshed {
                    previous,
                    revision: actual,
                },
            ) => {
                require(
                    context.project == op.project_id && previous == expected && actual == revision,
                    "原主干刷新回执不符",
                )?;
                let key = revision_key(&op.project_id, &format!("main:{}", op.project_id));
                changes.push(revision_change(
                    &GitHead {
                        id: format!("main:{}", op.project_id),
                        project_id: op.project_id.clone(),
                        revision: revision.clone(),
                    },
                    reads.require(&key)? + 1,
                ));
                let selected = one(
                    self.0.store.as_ref(),
                    "governance",
                    &format!("repository-fence:{}", op.id),
                )?;
                let mut row = restored(self.0, &selected)?;
                let mut data = row.data.clone();
                data["status"] = json!("closed");
                update_record(&mut row, data);
                changes.push(ResourceChange {
                    resource: selected.resource,
                    value: row.to_storage(),
                });
            }
            _ => return Err(err("adapter_contract", "原仓库操作与外部回执类型不符")),
        }
        if let Some(work) = worktree {
            let folder = match work.kind {
                WorkspaceSlotKind::Mainline => "mainlines",
                WorkspaceSlotKind::Primary => "features",
                WorkspaceSlotKind::Child => "tasks",
                WorkspaceSlotKind::Candidate => "candidates",
            };
            require(
                work.id == work.owner_id
                    && work.project_id == op.project_id
                    && work.operation_id == op.id
                    && work.path
                        == format!(
                            "{}/execution/worktrees/{folder}/{}",
                            self.0.store.root(),
                            work.owner_id
                        )
                    && !work.branch.is_empty(),
                "工作副本物理归属不符",
            )?;
            changes.push(workspace_change(
                work,
                reads.require(&workspace_key(&work.project_id, &work.id))? + 1,
            ));
        }
        Ok(())
    }
}
