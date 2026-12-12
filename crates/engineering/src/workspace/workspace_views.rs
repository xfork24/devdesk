//! Discussion and formal workflow workspace-view freezing for `engineering.git/1`.
use crate::runtime_support::*;
use devdesk_core::ports::FrozenResourceLease;

impl Eng<'_> {
    pub(crate) fn prepare_discussion_workspace_view(
        &self,
        session: &Session,
    ) -> Result<Option<(Value, ReadSet)>> {
        if session.scope == Some(SessionScope::Global) {
            return Ok(None);
        }
        let project = session
            .project_id
            .as_deref()
            .ok_or_else(|| err("invalid_scope", "代码视图缺少项目"))?;
        let (owner, owner_version) = self.session_work_owner(session)?;
        if owner != session.owner_id {
            return Ok(None);
        }
        let owner_key = workspace_owner_key(project, &session.owner_id);
        let head_id = if session.scope == Some(SessionScope::Project) {
            format!("main:{project}")
        } else {
            session.owner_id.clone()
        };
        let keys = [
            owner_key,
            revision_key(project, &head_id),
            ResourceKey::new("project", project),
        ];
        let rows = self.store.read_resources(&keys)?;
        require(
            rows.len() == 3 && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
            "讨论代码事实读取不完整",
        )?;
        let guards = ReadSet::new(
            std::iter::once(owner_version)
                .chain(rows.iter().map(version))
                .collect(),
        )?;
        let Some(work) = &rows[0].value else {
            return Ok(None);
        };
        let work: RepositoryWorktree = serde_json::from_value(work["data"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let head: GitHead = serde_json::from_value(
            rows[1]
                .value
                .clone()
                .ok_or_else(|| err("blocked", "代码对象尚未核对"))?["data"]
                .clone(),
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let metadata: Project = serde_json::from_value(
            rows[2]
                .value
                .clone()
                .ok_or_else(|| err("not_found", "项目不存在"))?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        require(
            work.project_id == project
                && work.owner_id == session.owner_id
                && head.project_id == project
                && metadata.execution_mode == "live",
            "讨论代码视图跨范围",
        )?;
        let location = CodeLocation {
            owner: session.owner_id.clone(),
            branch: work.branch,
            worktree: work.path,
        };
        let view = FrozenCode {
            context: RepositoryContext {
                project: project.into(),
                workspace: metadata
                    .workspace_definition
                    .ok_or_else(|| err("blocked", "仓库定义缺失"))?,
                source: location.clone(),
                target: location,
                origin: Origin::External,
            },
            revision: head.revision,
        };
        Ok(Some((json!(view), guards)))
    }

    pub(crate) fn prepare_formal_workspace_view(
        &self,
        instance: &ConfiguredWorkflowInstance,
        execution: &StepExecution,
        step: &StepDefinition,
    ) -> Result<Option<(Value, ReadSet)>> {
        let Some(name) = &step.access.workspace_input else {
            return Ok(None);
        };
        let grant = execution
            .inputs
            .get(name)
            .ok_or_else(|| err("input_unavailable", "工作空间输入缺失"))?;
        let id = text(grant, "workspace_id")?;
        let revision = text(grant, "revision")?;
        require(
            [40, 64].contains(&revision.len()) && revision.bytes().all(|b| b.is_ascii_hexdigit()),
            "正式工作空间需要精确代码提交",
        )?;
        let keys = [
            workspace_key(&instance.project_id, &id),
            workspace_owner_key(&instance.project_id, &instance.project_id),
            ResourceKey::new("project", &instance.project_id),
        ];
        let rows = self.store.read_resources(&keys)?;
        require(
            rows.len() == 3 && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
            "正式代码视图事实缺失",
        )?;
        let workspace: RepositoryWorktree = serde_json::from_value(
            rows[0]
                .value
                .clone()
                .ok_or_else(|| err("not_found", "工作副本缺失"))?["data"]
                .clone(),
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let target: RepositoryWorktree = serde_json::from_value(
            rows[1]
                .value
                .clone()
                .ok_or_else(|| err("configuration_required", "项目主干工作空间缺失"))?["data"]
                .clone(),
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let project: Project = serde_json::from_value(
            rows[2]
                .value
                .clone()
                .ok_or_else(|| err("not_found", "项目缺失"))?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let mut guards = ReadSet::new(rows.iter().map(version).collect())?;
        let trial = grant.get("trial_id");
        let allowed = if trial.is_some() {
            guards = guards.merge([self.platform_receipt_proof(
                &instance.root_instance_id,
                "workspace.snapshot",
                grant,
            )?])?;
            workspace.kind == WorkspaceSlotKind::Child
                && workspace.owner_id == grant["owner_id"]
                && workspace.base == revision
                && instance.owner_id == instance.project_id
        } else if workspace.owner_id == instance.owner_id
            || workspace.owner_id == instance.project_id
        {
            true
        } else {
            let key = devdesk_domain::domain_entity_key(&instance.project_id, &workspace.owner_id);
            let row = self
                .store
                .read_resources(&[ResourceKey::new("governance", &key)])?
                .remove(0);
            let allowed = extract_entity(&row, &instance.project_id)?.is_some_and(|entity| {
                entity["origin"]["owner_id"] == instance.owner_id
                    || entity["relations"].as_object().is_some_and(|relations| {
                        relations.values().any(|targets| {
                            targets
                                .as_array()
                                .is_some_and(|ids| ids.iter().any(|id| id == &instance.owner_id))
                        })
                    })
            });
            guards = guards.merge([version(&row)])?;
            allowed
        };
        require(
            allowed
                && workspace.project_id == instance.project_id
                && target.project_id == instance.project_id
                && (step.access.writable_paths.is_empty()
                    || matches!(
                        workspace.kind,
                        WorkspaceSlotKind::Primary | WorkspaceSlotKind::Child
                    )),
            "正式代码工作空间不属于实际执行范围",
        )?;
        let repo = project
            .workspace_definition
            .ok_or_else(|| err("configuration_required", "项目仓库未登记"))?;
        let source = if trial.is_some() {
            crate::trial_workspaces::trial_source(
                &repo,
                &workspace.owner_id,
                &text(grant, "trial_id")?,
            )?
        } else {
            CodeLocation {
                owner: workspace.owner_id,
                branch: workspace.branch,
                worktree: workspace.path,
            }
        };
        let view = FrozenCode {
            revision,
            context: RepositoryContext {
                project: instance.project_id.clone(),
                workspace: repo,
                source,
                target: CodeLocation {
                    owner: target.owner_id,
                    branch: target.branch,
                    worktree: target.path,
                },
                origin: Origin::External,
            },
        };
        Ok(Some((json!(view), guards)))
    }

    pub(crate) fn build_workspace_lease(
        view: &Value,
        operation_id: &str,
        session_id: &str,
        exclusive_write: bool,
    ) -> Result<Option<FrozenResourceLease>> {
        let Ok(code) = serde_json::from_value::<FrozenCode>(view.clone()) else {
            return Ok(None);
        };
        Ok(Some(FrozenResourceLease {
            handle: FrozenResourceHandle {
                project_id: code.context.project.clone(),
                owner_id: code.context.source.owner.clone(),
                version: code.revision.clone(),
                source: FrozenResourceSource::ExtensionWorkspace {
                    extension: crate::ENGINEERING_GIT.to_owned(),
                    workspace_kind: "git_worktree".into(),
                    payload: json!(code),
                },
            },
            operation_id: operation_id.to_owned(),
            session_id: session_id.to_owned(),
            artifact: None,
            exclusive_write,
        }))
    }

    pub(crate) fn workspace_view_path(view: &Value) -> Option<String> {
        view.pointer("/context/source/worktree")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }
}
