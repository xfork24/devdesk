//! Engineering platform tool planning, execution, reconciliation, validation,
//! admission, unapplied-error verification, and controller recovery guidance.
use crate::{
    platform_delivery::{
        CANDIDATE_REFUSED, CANDIDATE_UNDECIDED, DELIVERY_PARENT_REF_NOT_APPLIED, DeliveryAction,
        PROJECTION_PREFLIGHT_NOT_APPLIED, PROJECTION_REF_NOT_APPLIED,
    },
    remote_ci::RemoteCiCandidate,
    repository::awaited_workspace,
    runtime_support::*,
    testing::regression::RegressionBinding,
};

use devdesk_core::{HandlerContract, ReconciliationKind, ToolSemantics};
use devdesk_domain::ToolCategory;

/// The branch moved on before a seal began, so the frozen seal can never succeed.
pub(crate) const CHECKPOINT_SOURCE_MOVED: &str = "checkpoint_source_moved";
const DATA: &[ToolCategory] = &[ToolCategory::DataPlane];
const INTERNAL: &[ToolCategory] = &[ToolCategory::Internal];
const NETWORK: ToolSemantics = ToolSemantics {
    requires_network: true,
    ..ToolSemantics::standard()
};

devdesk_core::handler_registrations! {
    /// `engineering.git/1`: the handlers planned below. The group's identity, kernel inputs and
    /// hooks are in `kernel/engineering-git/extension.json`.
    pub(crate) const HANDLERS = [
        "github.repository.prepare" => HandlerContract::external(DATA).with(NETWORK),
        "workspace.current" => HandlerContract::pure(DATA),
        "workspace.snapshot" => HandlerContract::workspace_write(DATA).with(ToolSemantics {
            produces_workspace_snapshot: true,
            ..ToolSemantics::standard()
        }),
        "workspace.checkpoint" => HandlerContract::workspace_write(DATA).with(ToolSemantics {
            produces_workspace_snapshot: true,
            preserves_workspace_continuation: true,
            ..ToolSemantics::standard()
        }),
        "workspace.target" => HandlerContract::workspace_write(DATA),
        "git.source.publish" => HandlerContract::external(DATA).with(ToolSemantics {
            reconciliation: ReconciliationKind::StatePublication,
            ..ToolSemantics::standard()
        }),
        "git.delivery.open" => HandlerContract::external(DATA).with(ToolSemantics {
            reconciliation: ReconciliationKind::DeliveryStart,
            ..ToolSemantics::standard()
        }),
        "git.delivery.checks" => HandlerContract::external(DATA).with(NETWORK),
        "git.delivery.merge" => HandlerContract::external(DATA).with(ToolSemantics {
            reconciliation: ReconciliationKind::DeliveryFinalize,
            ..ToolSemantics::standard()
        }),
        "git.candidate" => HandlerContract::external(INTERNAL),
        "git.advance" => HandlerContract::external(INTERNAL),
        "git.publish" => HandlerContract::external(INTERNAL).with(ToolSemantics {
            requires_network: true,
            reconciliation: ReconciliationKind::RemotePublish,
            ..ToolSemantics::standard()
        }),
    ];
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum EngineeringPlatformAction {
    Delivery(Box<DeliveryAction>),
    /// Reads what GitHub Actions concluded for a published candidate. It writes nothing.
    RemoteChecks {
        #[serde(flatten)]
        request: ports::RemoteChecksRequest,
        #[serde(flatten)]
        candidate: RemoteCiCandidate,
    },
    Repository {
        request: RepositoryRequest,
        operation: String,
    },
    Trial {
        source: CodeLocation,
        workspace: Id,
        operation: RepositoryOperation,
    },
    WorkspaceCurrent {
        context: RepositoryContext,
        workspace: RepositoryWorktree,
    },
    Snapshot {
        operation: RepositoryOperation,
        workspace: RepositoryWorktree,
        include_diff: bool,
        scope_base: Option<String>,
    },
    Test {
        #[serde(flatten)]
        request: ports::TestRequest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        test_base: Option<String>,
        /// Project regressions only; absent in plans frozen before trees were recorded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        binding: Option<RegressionBinding>,
    },
    Candidate {
        context: RepositoryContext,
        source: String,
        target: String,
        operation: Id,
        workspace: Id,
    },
    Advance {
        context: RepositoryContext,
        expected: String,
        candidate: String,
        operation: Id,
    },
    Publish {
        context: RepositoryContext,
        expected: String,
        candidate: String,
        operation: Id,
        operations: Value,
    },
    ReusedPublication {
        context: RepositoryContext,
        expected: String,
        candidate: String,
        receipt: Value,
        source_call_id: Id,
        source_observation_id: Id,
    },
}

impl EngineeringPlatformAction {
    pub(crate) fn is_read_only(&self) -> bool {
        matches!(
            self,
            Self::WorkspaceCurrent { .. }
                | Self::ReusedPublication { .. }
                | Self::RemoteChecks { .. }
        )
    }

    pub(crate) fn is_staged(&self) -> bool {
        // Staged actions are polled until they have a result.
        matches!(
            self,
            Self::Publish { .. } | Self::Delivery(_) | Self::RemoteChecks { .. }
        )
    }

    pub(crate) fn into_platform_action(self, handler: &str) -> Result<PlatformAction> {
        let read_only = self.is_read_only();
        let staged = self.is_staged();
        Ok(PlatformAction::EngineExtension {
            extension_id: crate::ENGINEERING_GIT.to_owned(),
            handler: handler.to_owned(),
            read_only,
            staged,
            plan: serde_json::to_value(&self).map_err(|e| err("storage", e.to_string()))?,
        })
    }

    pub(crate) fn from_value(plan: &Value) -> Result<Self> {
        serde_json::from_value(plan.clone()).map_err(|e| err("storage", e.to_string()))
    }

    pub(crate) fn from_platform_action(action: &PlatformAction) -> Result<Option<Self>> {
        let PlatformAction::EngineExtension {
            extension_id, plan, ..
        } = action
        else {
            return Ok(None);
        };
        if extension_id != crate::ENGINEERING_GIT {
            return Ok(None);
        }
        Self::from_value(plan).map(Some)
    }
}

impl Eng<'_> {
    pub(crate) fn platform_native_context(
        &self,
        request: &PlatformToolRequest,
        owner: Option<&str>,
    ) -> Result<(RepositoryContext, RepositoryWorktree, ReadSet)> {
        let owner = owner.unwrap_or(&request.owner_id);
        let owner = if owner == "$project" {
            request.project_id.as_str()
        } else {
            owner
        };
        let original = WorkOwnerFacts::read(self.store.as_ref(), &request.owner_id)?;
        let selected = WorkOwnerFacts::read(self.store.as_ref(), owner)?;
        require(
            original.project == request.project_id && selected.project == request.project_id,
            "平台工作空间跨项目",
        )?;
        let entity_of = |facts: &WorkOwnerFacts| -> Option<Value> {
            (facts.owner.resource.kind == "governance")
                .then(|| extract_entity(&facts.owner, &request.project_id).ok())
                .flatten()
                .flatten()
        };
        let relates_to = |facts: &WorkOwnerFacts, target: &str| -> bool {
            entity_of(facts).is_some_and(|entity| {
                entity["origin"]["owner_id"].as_str() == Some(target)
                    || entity["relations"].as_object().is_some_and(|relations| {
                        relations.values().any(|targets| {
                            targets
                                .as_array()
                                .is_some_and(|ids| ids.iter().any(|id| id == target))
                        })
                    })
            })
        };
        let selected_entity = entity_of(&selected);
        let within = owner == request.owner_id
            || owner == request.project_id
            || relates_to(&selected, &request.owner_id)
            || (request.definition.handler_id() == "workspace.current"
                && relates_to(&original, owner));
        require(within, "工作空间不属于实际执行范围")?;
        let project = one(self.store.as_ref(), "project", &request.project_id)?;
        let project_value: Project = serde_json::from_value(
            project
                .value
                .clone()
                .ok_or_else(|| err("not_found", "项目缺失"))?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let source = awaited_workspace(self, &request.project_id, owner)?;
        let source_value: RepositoryWorktree = serde_json::from_value(
            source
                .value
                .clone()
                .ok_or_else(|| err("resource_pending", "工作空间尚未就绪"))?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let target_owner = workspace_target_owner(
            selected_entity.as_ref(),
            &request.project_id,
            source_value.kind == WorkspaceSlotKind::Child,
        )?;
        let target = awaited_workspace(self, &request.project_id, target_owner)?;
        let target_value: RepositoryWorktree = serde_json::from_value(
            target
                .value
                .clone()
                .ok_or_else(|| err("resource_pending", "目标工作空间尚未就绪"))?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let reads = original
            .read_set
            .merge(selected.read_set.versions().iter().cloned())?
            .merge([version(&project), version(&source), version(&target)])?;
        Ok((
            RepositoryContext {
                project: request.project_id.clone(),
                workspace: project_value
                    .workspace_definition
                    .ok_or_else(|| err("configuration_required", "项目未绑定仓库"))?,
                source: CodeLocation {
                    owner: owner.into(),
                    branch: source_value.branch.clone(),
                    worktree: source_value.path.clone(),
                },
                target: CodeLocation {
                    owner: target_owner.into(),
                    branch: target_value.branch,
                    worktree: target_value.path,
                },
                origin: Origin::External,
            },
            source_value,
            reads,
        ))
    }

    pub(crate) fn platform_native_grant(
        &self,
        request: &PlatformToolRequest,
        resources: &WorkflowResources,
    ) -> Result<(RepositoryContext, RepositoryWorktree, ReadSet)> {
        let grant = &request.arguments["workspace"];
        let evidence = request.definition.handler_id() == "tests.run";
        if let Some(witness) = self.skill_trial_witness(resources, evidence)? {
            return self.trial_grant(request, resources, witness);
        }
        require(
            grant.get("trial_id").is_none(),
            "对照副本不得作为正式代码授权",
        )?;
        let id = text(grant, "workspace_id")?;
        let workspace = read_workspace(self.store.as_ref(), &request.project_id, &id)?;
        let worktree: RepositoryWorktree = serde_json::from_value(
            workspace
                .value
                .clone()
                .ok_or_else(|| err("not_found", "原工作空间缺失"))?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let (context, actual, mut reads) =
            self.platform_native_context(request, Some(&worktree.owner_id))?;
        require(
            actual.id == id && worktree.project_id == request.project_id,
            "原工作空间身份或归属不符",
        )?;
        let mut accepted = None;
        for handler in [
            "workspace.current",
            "workspace.snapshot",
            "workspace.checkpoint",
        ]
        .into_iter()
        .chain(
            matches!(
                request.definition.handler_id(),
                "tests.run" | "tests.project"
            )
            .then_some("git.candidate"),
        )
        .chain(
            matches!(
                request.definition.handler_id(),
                "tests.run" | "tests.project"
            )
            .then_some("git.delivery.open"),
        ) {
            let key = json!([
                resources.instance.root_instance_id,
                id,
                text(grant, "revision")?,
                handler
            ])
            .to_string();
            let row = one(self.store.as_ref(), "platform_workspace_grant", &key)?;
            if let Some(raw) = &row.value {
                require(
                    raw["type"] == "platform_call"
                        && raw["data"]["status"] == "succeeded"
                        && raw["data"]["root_instance_id"] == resources.instance.root_instance_id
                        && raw["data"]["handler"] == handler
                        && raw["data"]["receipt"]["workspace_id"] == id
                        && raw["data"]["receipt"]["revision"] == grant["revision"],
                    "工作空间真实回执不符",
                )?;
                accepted = Some(version(&row));
                break;
            }
        }
        reads = reads.merge([
            version(&workspace),
            accepted.ok_or_else(|| {
                err(
                    "scope_violation",
                    "工作空间引用缺少当前流程根的真实平台来源",
                )
            })?,
        ])?;
        Ok((context, worktree, reads))
    }

    fn platform_native_permit(
        &self,
        request: &PlatformToolRequest,
        resources: &WorkflowResources,
    ) -> Result<(WorkflowActionPermit, ReadSet)> {
        let candidate = &request.arguments["candidate"];
        let revision = text(candidate, "revision")?;
        let mut requirements = std::collections::BTreeMap::new();
        let mut decisions = Vec::new();
        let mut reads = resources.reads.clone();
        for requirement in resources
            .instance
            .plan
            .document
            .action_requirements
            .get(&request.definition.qualified_name)
            .into_iter()
            .flatten()
        {
            let satisfied = match requirement.as_str() {
                "tests" => {
                    let test = &request.arguments["test_receipt"];
                    if test["candidate"] == revision
                        && test["status"] == "succeeded"
                        && test["expected_failure"] == false
                    {
                        reads = reads.merge([self.platform_receipt_proof(
                            &resources.instance.root_instance_id,
                            "tests.run",
                            test,
                        )?])?;
                        true
                    } else {
                        false
                    }
                }
                "confirmation" => {
                    let mut satisfied = false;
                    for execution in resources
                        .instance
                        .steps
                        .iter()
                        .filter(|e| e.inputs.values().any(|v| v == candidate))
                    {
                        let step = one(
                            self.store.as_ref(),
                            "workflow_step",
                            &json!([resources.record.id, execution.id]).to_string(),
                        )?;
                        let actual = self.store.restore_runtime_value(
                            step.value
                                .as_ref()
                                .ok_or_else(|| err("not_found", "确认的原执行缺失"))?,
                        )?;
                        require(actual == json!(execution), "确认原执行在准备期间已变化")?;
                        let confirmations =
                            one(self.store.as_ref(), "workflow_confirmations", &execution.id)?;
                        reads = reads.merge([version(&step), version(&confirmations)])?;
                        satisfied |= confirmations
                            .value
                            .as_ref()
                            .and_then(Value::as_array)
                            .is_some_and(|rows| {
                                rows.iter().any(|r| {
                                    r["data"]["input_digest"] == execution.input_digest
                                        && r["data"]["outputs"] == json!(execution.outputs)
                                })
                            });
                    }
                    satisfied
                }
                _ => {
                    return Err(err(
                        "unsupported",
                        format!("未知平台业务要求 {requirement}"),
                    ));
                }
            };
            if satisfied {
                requirements.insert(requirement.clone(), "satisfied".into());
                continue;
            }
            let waiver = one(
                self.store.as_ref(),
                "workflow_waiver",
                &json!([
                    resources.instance.active_plan_revision_id,
                    resources.execution.node_id,
                    requirement
                ])
                .to_string(),
            )?;
            let row = waiver.value.as_ref().ok_or_else(|| {
                err(
                    "business_requirement_missing",
                    format!("操作要求未满足：{requirement}"),
                )
            })?;
            reads = reads.merge([version(&waiver)])?;
            decisions.push(text(row, "id")?);
            requirements.insert(requirement.clone(), "waived".into());
        }
        Ok((
            WorkflowActionPermit {
                instance_id: request.instance_id.clone(),
                plan_revision_id: resources.instance.active_plan_revision_id.clone(),
                candidate_digest: configuration_hash(candidate),
                target_revision: text(candidate, "target_revision")?,
                requirements,
                decision_refs: decisions,
            },
            reads,
        ))
    }

    pub(crate) fn prepare_engineering_platform_plan(
        &self,
        request: &PlatformToolRequest,
        resources: &WorkflowResources,
        operation: &str,
        plan: &mut PlatformPlan,
    ) -> Result<Option<PlatformAction>> {
        let p = &request.arguments;
        let handler = request.definition.handler_id();
        let action = match handler {
            "github.repository.prepare" => {
                // A step without its own binding uses the frozen root intake.
                let selected = RepositoryRequest::from_frozen(
                    p,
                    crate::repository::frozen_source(
                        resources.execution.inputs.get("repository_request"),
                        resources.instance.inputs.get("request"),
                    ),
                )?;
                EngineeringPlatformAction::Repository {
                    request: selected,
                    operation: operation.to_owned(),
                }
                .into_platform_action(handler)?
            }
            "workspace.snapshot" if p.get("trial_owner_id").is_some() => self
                .prepare_trial(request, resources, operation, plan)?
                .into_platform_action(handler)?,
            "workspace.current" => {
                let (context, workspace, reads) =
                    self.platform_native_context(request, p["owner_id"].as_str())?;
                plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
                EngineeringPlatformAction::WorkspaceCurrent { context, workspace }
                    .into_platform_action(handler)?
            }
            "git.delivery.checks" => {
                let publication = &p["publication"];
                plan.basis = plan.basis.merge([self.platform_receipt_proof(
                    &resources.instance.root_instance_id,
                    "git.delivery.open",
                    publication,
                )?])?;
                let published: DeliveryPublication = serde_json::from_value(publication.clone())
                    .map_err(|e| err("invalid_params", e.to_string()))?;
                require(
                    published.owner_id == request.owner_id,
                    "远端 CI 只能读取本流程发布的候选",
                )?;
                let (context, _, _) = self.platform_native_context(request, None)?;
                let commit = published.pull_request.head.clone();
                let mut has_workflows = false;
                for revision in [&commit, &published.target_revision] {
                    has_workflows |=
                        self.git()
                            .has_path(&context, revision, ".github/workflows")?;
                }
                let candidate = RemoteCiCandidate {
                    candidate: published.revision,
                    candidate_tree: published.tree,
                    commit_tree: self.git().commit_tree(&context, &commit)?,
                };
                EngineeringPlatformAction::RemoteChecks {
                    request: ports::RemoteChecksRequest {
                        repository: published.pull_request.repository,
                        commit,
                        has_workflows,
                    },
                    candidate,
                }
                .into_platform_action(handler)?
            }
            "workspace.target" | "git.source.publish" | "git.delivery.open"
            | "git.delivery.merge" => self.prepare_delivery_action(request, resources, plan)?,
            "workspace.snapshot"
            | "workspace.checkpoint"
            | "tests.run"
            | "tests.project"
            | "git.candidate"
            | "git.advance"
            | "git.publish" => {
                let (context, workspace, reads) = self.platform_native_grant(request, resources)?;
                plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
                match handler {
                    "workspace.snapshot" | "workspace.checkpoint" => {
                        self.platform_plan_fence(plan, request, &context.source.worktree)?;
                        if p["workspace"]["trial_id"].is_null() {
                            plan.head = Some(read_revision(
                                self.store.as_ref(),
                                &request.project_id,
                                &if context.source.owner == request.project_id {
                                    format!("main:{}", request.project_id)
                                } else {
                                    context.source.owner.clone()
                                },
                            )?);
                        } else {
                            require(
                                p["include_diff"] == true && p.get("diff_base").is_none(),
                                "对照检查点需要完整相邻变化",
                            )?;
                        }
                        let allowed_paths: Vec<String> =
                            serde_json::from_value(p["allowed_paths"].clone())
                                .map_err(|e| err("invalid_params", e.to_string()))?;
                        let protected_paths: Vec<String> = serde_json::from_value(
                            p.get("protected_paths").cloned().unwrap_or(json!([])),
                        )
                        .map_err(|e| err("invalid_params", e.to_string()))?;
                        require(!allowed_paths.is_empty(), "快照原路径集合不能为空")?;
                        let scope_base = if let Some(base) = p.get("diff_base") {
                            require(
                                base["workspace_id"] == p["workspace"]["workspace_id"],
                                "范围 Diff 必须使用同一工作空间",
                            )?;
                            let mut original = request.clone();
                            original.arguments["workspace"] = base.clone();
                            let (_, _, reads) = self.platform_native_grant(&original, resources)?;
                            plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
                            Some(text(base, "revision")?)
                        } else {
                            None
                        };
                        let expected = text(&p["workspace"], "revision")?;
                        let conflict_resolution = if handler == "workspace.checkpoint" {
                            self.checkpoint_conflict_resolution(resources, plan, &expected)?
                        } else {
                            None
                        };
                        let scope_base = conflict_resolution
                            .as_ref()
                            .map(|resolution| resolution.target_revision.clone())
                            .or(scope_base);
                        EngineeringPlatformAction::Snapshot {
                            operation: RepositoryOperation {
                                id: operation.to_owned(),
                                project_id: request.project_id.clone(),
                                action: if handler == "workspace.checkpoint" {
                                    let interfaces = p
                                        .get("interfaces")
                                        .map(TestInterface::parse_list)
                                        .transpose()?
                                        .unwrap_or_default();
                                    RepositoryAction::Checkpoint {
                                        context,
                                        expected,
                                        allowed_paths,
                                        protected_paths,
                                        interfaces,
                                        conflict_resolution,
                                    }
                                } else {
                                    RepositoryAction::Snapshot {
                                        run: operation.to_owned(),
                                        context,
                                        expected,
                                        allowed_paths,
                                        protected_paths,
                                    }
                                },
                                status: RepositoryOperationStatus::Dispatched,
                                receipt: None,
                                reason: String::new(),
                                revision: 1,
                            },
                            workspace,
                            include_diff: p["include_diff"] == true,
                            scope_base,
                        }
                        .into_platform_action(handler)?
                    }
                    "tests.run" | "tests.project" => {
                        let configuration = resources.instance.inputs.get("test_configuration");
                        if handler == "tests.project"
                            && configuration
                                .is_none_or(|c| c.get("regression").is_none_or(Value::is_null))
                        {
                            PlatformAction::Value(json!({
                                "operation_id":operation, "candidate":text(&p["workspace"], "revision")?,
                                "status":"succeeded","skipped":true,"waived":false,
                                "reason":"no_regression_configured",
                                "summary":"项目未配置回归，已跳过",
                                "expected_failure":false,"assertion_failed":false,"writer_revoked":true,
                                "exit_code":null,"counts":{"tests":0,"passed":0,"failed":0},"execution":null,"environment":null
                            }))
                        } else {
                            let runtime = request.runtime.clone().ok_or_else(|| {
                                err("configuration_required", "测试工具缺少冻结环境")
                            })?;
                            let mut recipe = if handler == "tests.project" {
                                configuration.ok_or_else(|| {
                                    err("configuration_required", "项目回归缺少冻结配置")
                                })?["regression"]
                                    .clone()
                            } else {
                                p["recipe"].clone()
                            };
                            if let Some(configuration) = configuration {
                                if handler == "tests.run" {
                                    require(
                                        recipe["runner"] == configuration["independent_runner"],
                                        "独立测试执行器必须匹配冻结项目配置",
                                    )?;
                                }
                                if let Some(image) = recipe
                                    .get("image")
                                    .and_then(Value::as_str)
                                    .filter(|image| !image.is_empty())
                                {
                                    require(
                                        runtime.sandbox.image.as_deref() == Some(image),
                                        "测试配方镜像与冻结运行环境不同",
                                    )?;
                                }
                            }
                            recipe["image"] =
                                json!(runtime.sandbox.image.as_ref().ok_or_else(|| err(
                                    "configuration_required",
                                    "测试镜像未冻结"
                                ))?);
                            let recipe: VerificationRecipe = serde_json::from_value(recipe)
                                .map_err(|e| err("invalid_params", e.to_string()))?;
                            recipe.validate()?;
                            let reporter = self
                                .domain_reader
                                .as_ref()
                                .map(|domain| {
                                    test_reporter(domain, &context.project, &recipe.runner)
                                })
                                .transpose()?
                                .flatten();
                            let subject = &p["workspace"];
                            let candidate = text(subject, "revision")?;
                            let test_base =
                                if handler == "tests.run" && subject["trial_id"].is_string() {
                                    let base = text(&subject["changes"], "base_revision")?;
                                    require(
                                        subject["changes"]["revision"] == candidate
                                            && subject["owner_id"] == context.source.owner
                                            && subject["source_rebase"].is_null(),
                                        "对照测试需要同一任务的原始检查点",
                                    )?;
                                    self.git().verify_test_checkpoint(
                                        &context,
                                        &base,
                                        &candidate,
                                        &recipe.files,
                                    )?;
                                    Some(base)
                                } else {
                                    None
                                };
                            let expect_assertion_failure = p["expect_assertion_failure"] == true;
                            let baseline = if handler == "tests.run"
                                && expect_assertion_failure
                                && test_base.is_none()
                            {
                                let mut reads = ReadSet::default();
                                let baseline = self.red_baseline(
                                    resources,
                                    subject,
                                    &recipe.files,
                                    &mut reads,
                                )?;
                                plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
                                baseline
                            } else {
                                None
                            };
                            let test = ports::TestRequest {
                                baseline,
                                reporter,
                                operation_id: runtime.operation_id.clone(),
                                session_id: None,
                                candidate,
                                environment: runtime.id.clone(),
                                origin: Origin::External,
                                code: Some(context.clone()),
                                runtime: Some(runtime),
                                recipe: Some(recipe),
                                expect_assertion_failure,
                            };
                            let binding = if handler == "tests.project" {
                                self.regression_binding(&context, &test)?
                            } else {
                                None
                            };
                            let earlier = match &binding {
                                Some(binding) => {
                                    self.reusable_regression(resources, &context, &test, binding)?
                                }
                                None => None,
                            };
                            if let Some((receipt, proof)) = earlier {
                                plan.basis = plan.basis.merge([proof])?;
                                return Ok(Some(PlatformAction::Value(receipt)));
                            }
                            EngineeringPlatformAction::Test {
                                test_base,
                                binding,
                                request: test,
                            }
                            .into_platform_action(handler)?
                        }
                    }
                    "git.candidate" => EngineeringPlatformAction::Candidate {
                        context,
                        source: text(&p["workspace"], "revision")?,
                        target: text(p, "target_revision")?,
                        operation: operation.to_owned(),
                        workspace: workspace.id,
                    }
                    .into_platform_action(handler)?,
                    "git.advance" => {
                        let candidate = &p["candidate"];
                        plan.basis = plan.basis.merge([self.platform_receipt_proof(
                            &resources.instance.root_instance_id,
                            "git.candidate",
                            candidate,
                        )?])?;
                        let (permit, reads) = self.platform_native_permit(request, resources)?;
                        plan.permit = Some(permit);
                        plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
                        self.platform_plan_fence(plan, request, &context.target.worktree)?;
                        plan.head = Some(read_revision(
                            self.store.as_ref(),
                            &request.project_id,
                            &if context.target.owner == request.project_id {
                                format!("main:{}", request.project_id)
                            } else {
                                context.target.owner.clone()
                            },
                        )?);
                        EngineeringPlatformAction::Advance {
                            context,
                            expected: text(candidate, "target_revision")?,
                            candidate: text(candidate, "revision")?,
                            operation: operation.to_owned(),
                        }
                        .into_platform_action(handler)?
                    }
                    _ => {
                        let candidate = &p["candidate"];
                        let accepted = &p["accepted"];
                        require(
                            accepted["revision"] == candidate["revision"]
                                && accepted["previous"] == candidate["target_revision"],
                            "发布需要确切候选的本地接纳",
                        )?;
                        plan.basis = plan.basis.merge([self.platform_receipt_proof(
                            &resources.instance.root_instance_id,
                            "git.advance",
                            accepted,
                        )?])?;
                        let operations =
                            one(self.store.as_ref(), "governance", &request.execution_id)?;
                        plan.basis = plan.basis.merge([version(&operations)])?;
                        if let Some(reused) = crate::delivery_recovery::completed_publication(
                            self.store.as_ref(),
                            request,
                            &resources.execution,
                            &resources.instance.root_instance_id,
                            &context,
                        )? {
                            plan.basis =
                                plan.basis.merge(reused.reads.versions().iter().cloned())?;
                            reused.action.into_platform_action(handler)?
                        } else {
                            EngineeringPlatformAction::Publish {
                                context,
                                expected: text(candidate, "target_revision")?,
                                candidate: text(candidate, "revision")?,
                                operation: request.execution_id.clone(),
                                operations: operations.value.as_ref().unwrap()["data"]
                                    ["operations"]
                                    .clone(),
                            }
                            .into_platform_action(handler)?
                        }
                    }
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(action))
    }

    pub(crate) fn execute_engineering_platform_action(
        &self,
        effect: &ConfigurationRecord,
        action_plan: &Value,
        fresh: bool,
        active: bool,
    ) -> Result<EnginePlatformOutcome> {
        let action = EngineeringPlatformAction::from_value(action_plan)?;
        let terminal = |result| EnginePlatformOutcome {
            phase: "result",
            result,
        };
        match &action {
            EngineeringPlatformAction::Repository { request, operation } => Ok(terminal(
                self.pull_requests()
                    .ok_or_else(|| err("unsupported", "宿主未配置 GitHub 适配器"))?
                    .prepare_repository(request, operation, fresh)
                    .map(Some),
            )),
            EngineeringPlatformAction::RemoteChecks { request, candidate } => {
                let result = if active {
                    self.pull_requests()
                        .ok_or_else(|| err("unsupported", "宿主未配置 GitHub 适配器"))?
                        .remote_checks(&effect.definition_id, request)
                        .map(|receipt| {
                            receipt.map(|receipt| candidate.receipt(&request.commit, receipt))
                        })
                } else {
                    if let Some(github) = self.pull_requests() {
                        github.stop_remote_checks(&effect.definition_id);
                    }
                    Err(err("cancelled", "流程已停止，不再等待远端 CI"))
                };
                // Waiting is not an observation. The next poll asks again.
                let phase = if matches!(result, Ok(None)) {
                    "start"
                } else {
                    "result"
                };
                Ok(EnginePlatformOutcome { phase, result })
            }
            EngineeringPlatformAction::Publish { .. } => {
                Ok(terminal(self.drive_platform_publish(effect, &action)))
            }
            EngineeringPlatformAction::Delivery(delivery) => {
                let result =
                    self.drive_delivery(effect, delivery, delivery.requires_domain_ci() && !active);
                // A terminal null observation would be replayed forever by recovery.
                if delivery.requires_domain_ci() && matches!(result, Ok(None)) {
                    return Ok(EnginePlatformOutcome {
                        phase: "start",
                        result,
                    });
                }
                Ok(terminal(result))
            }
            EngineeringPlatformAction::Test {
                request: test,
                binding,
                ..
            } => {
                let bind = |result| RegressionBinding::bind(binding.as_ref(), result);
                if fresh {
                    let result = self.tests().poll_test(test).map(bind);
                    let phase = if matches!(&result, Ok(None)) {
                        "start"
                    } else {
                        "result"
                    };
                    Ok(EnginePlatformOutcome { phase, result })
                } else {
                    let result = match self.tests().inspect_test(test)? {
                        ports::TestExecutionObservation::Completed { result } => {
                            Ok(bind(Some(result)))
                        }
                        ports::TestExecutionObservation::Running { timed_out }
                            if !active || timed_out =>
                        {
                            if !self.stop_platform_test(effect, test)? {
                                return Ok(terminal(Ok(None)));
                            }
                            Err(err(
                                if timed_out {
                                    "test_timeout"
                                } else {
                                    "cancelled"
                                },
                                "原测试 worker 已取得实际停止证明",
                            ))
                        }
                        ports::TestExecutionObservation::Running { .. } => Ok(None),
                        ports::TestExecutionObservation::Stopped => {
                            Err(err("cancelled", "原测试执行已停止"))
                        }
                        ports::TestExecutionObservation::Unknown
                        | ports::TestExecutionObservation::NotStarted => Err(err(
                            "needs_reconciliation",
                            "原测试已有一次派发资格但结果不明，不重新启动",
                        )),
                    };
                    Ok(terminal(result))
                }
            }
            EngineeringPlatformAction::ReusedPublication { receipt, .. } => {
                Ok(terminal(Ok(Some(receipt.clone()))))
            }
            EngineeringPlatformAction::Trial {
                operation,
                source,
                workspace,
            } => Ok(terminal(
                self.execute_trial(operation, source, workspace, fresh),
            )),
            EngineeringPlatformAction::WorkspaceCurrent { context, workspace } => {
                Ok(terminal(if fresh {
                    self.git().workspace_revision(context).map(|revision| {
                        Some(json!({
                            "workspace_id": workspace.id,
                            "revision": revision,
                            "owner_id": workspace.owner_id,
                        }))
                    })
                } else {
                    Err(err(
                        "needs_reconciliation",
                        "不重新读取可变工作空间来冒充原观察",
                    ))
                }))
            }
            EngineeringPlatformAction::Snapshot {
                operation,
                workspace,
                include_diff,
                scope_base,
            } => Ok(terminal((|| {
                let receipt = if fresh {
                    self.git().repository_operation(operation)?
                } else {
                    self.git()
                        .inspect_repository_operation(operation)?
                        .ok_or_else(|| {
                            err("needs_reconciliation", "原快照缺少实际完成证明，不重新封存")
                        })?
                };
                let RepositoryReceipt::Snapshot { revision } = receipt else {
                    return Err(err("adapter_contract", "快照回执类型不符"));
                };
                let (context, diff_base) = match &operation.action {
                    RepositoryAction::Snapshot {
                        context, expected, ..
                    } => (context, expected),
                    RepositoryAction::Checkpoint {
                        context,
                        expected,
                        conflict_resolution,
                        ..
                    } => (
                        context,
                        conflict_resolution
                            .as_ref()
                            .map_or(expected, |r| &r.target_revision),
                    ),
                    _ => return Err(err("storage", "原快照意图类型不符")),
                };
                let source_files = self.git().changed_files(context, diff_base, &revision)?;
                let mut out = json!({"workspace_id":workspace.id,"revision":revision,"owner_id":workspace.owner_id,"source_files":source_files});
                if let Some(id) = crate::trial_workspaces::trial_id(&context.source) {
                    out["trial_id"] = json!(id);
                }
                if let RepositoryAction::Checkpoint {
                    conflict_resolution: Some(resolution),
                    ..
                } = &operation.action
                    && resolution.rebase
                {
                    out["source_rebase"] = json!({"previous_revision":resolution.source_revision,
                        "target_revision":resolution.target_revision,"branch":context.source.branch});
                }
                if *include_diff {
                    out["changes"] = json!({"base_revision":diff_base,"revision":revision,"diff":self.git().diff(context,diff_base,&revision)?});
                }
                if let Some(base) = scope_base {
                    out["scope_changes"] = json!({"base_revision":base,"revision":revision,"source_files":self.git().changed_files(context,base,&revision)?,"diff":self.git().diff(context,base,&revision)?});
                }
                // Sealing has already succeeded. Keep the checkpoint even if
                // the delegated package needs repair and expose the reason to
                // its independent reviewer. Never run new work on reconciliation.
                if fresh
                    && active
                    && matches!(&operation.action, RepositoryAction::Checkpoint { .. })
                    && let Some(reader) = &self.domain_reader
                {
                    match reader.delivery_checkpoint_report(
                        self.0,
                        &context.source.owner,
                        &revision,
                    ) {
                        Ok(Some(report)) => out["acceptance_report"] = report,
                        Ok(None) => (),
                        Err(error) => {
                            out["acceptance_report"] = unaccepted_report(&revision, &error)
                        }
                    }
                }
                Ok(Some(out))
            })())),
            EngineeringPlatformAction::Candidate {
                context,
                source,
                target,
                operation,
                workspace,
            } => Ok(terminal((|| {
                let revision = if fresh {
                    self.git().preflight_advance(context, target)?;
                    self.git().candidate(context, source, target, operation)?
                } else {
                    let op = RepositoryOperation {
                        id: operation.clone(),
                        project_id: context.project.clone(),
                        action: RepositoryAction::Candidate {
                            merge: operation.clone(),
                            context: context.clone(),
                            source: source.clone(),
                            target: target.clone(),
                            session: operation.clone(),
                        },
                        status: RepositoryOperationStatus::Dispatched,
                        receipt: None,
                        reason: String::new(),
                        revision: 1,
                    };
                    let Some(RepositoryReceipt::Candidate { revision }) =
                        self.git().inspect_repository_operation(&op)?
                    else {
                        return Err(err(
                            "needs_reconciliation",
                            "原候选缺少物理 marker，不重新构造",
                        ));
                    };
                    revision
                };
                let parents = self.git().commit_parents(context, &revision)?;
                require(
                    parents == vec![target.clone()],
                    "候选实际父提交与冻结目标不符",
                )?;
                Ok(Some(
                    json!({"revision":revision,"source_revision":source,"target_revision":target,"parents":parents,"source_files":self.git().changed_files(context,target,&revision)?,"diff":self.git().diff(context,target,&revision)?,"workspace_id":workspace,"owner_id":context.source.owner,"operation_id":operation}),
                ))
            })())),
            EngineeringPlatformAction::Advance {
                context,
                expected,
                candidate,
                operation,
            } => Ok(terminal((|| {
                let revision = if fresh {
                    let actual = self.git().workspace_revision(&RepositoryContext {
                        source: context.target.clone(),
                        ..context.clone()
                    })?;
                    self.git().preflight_advance(context, expected)?;
                    self.git()
                        .advance(context, &actual, expected, candidate, operation)?
                } else {
                    match self.git().inspect_advance(context, operation)? {
                        AdvanceObservation::Applied { revision } => revision,
                        _ => {
                            return Err(err(
                                "needs_reconciliation",
                                "原推进缺少已同步的物理完成证明，不重新 CAS",
                            ));
                        }
                    }
                };
                require(&revision == candidate, "Git 推进未观察到确切候选")?;
                Ok(Some(
                    json!({"revision":revision,"previous":expected,"operation_id":operation}),
                ))
            })())),
        }
    }

    pub(crate) fn reconcile_engineering_platform_action(
        &self,
        effect: &ConfigurationRecord,
        action_plan: &Value,
    ) -> Result<Result<Option<Value>>> {
        let action = EngineeringPlatformAction::from_value(action_plan)?;
        match &action {
            EngineeringPlatformAction::ReusedPublication { receipt, .. } => {
                Ok(Ok(Some(receipt.clone())))
            }
            EngineeringPlatformAction::WorkspaceCurrent { context, workspace } => {
                Ok(self.git().workspace_revision(context).map(|revision| {
                    Some(json!({
                        "workspace_id": workspace.id,
                        "revision": revision,
                        "owner_id": workspace.owner_id,
                    }))
                }))
            }
            EngineeringPlatformAction::Test {
                request, binding, ..
            } => Ok(match self.tests().inspect_test(request)? {
                ports::TestExecutionObservation::Completed { result } => {
                    Ok(RegressionBinding::bind(binding.as_ref(), Some(result)))
                }
                ports::TestExecutionObservation::Running { .. } => Ok(None),
                ports::TestExecutionObservation::NotStarted
                    if effect.definition_id == request.operation_id
                        && self.sealed_test_observation(effect, request)?.is_none()
                        && self.tests().verify_unstarted_export(request)? =>
                {
                    Err(err(
                        "test_export_not_dispatched",
                        "原测试在源码导出阶段终止，未派发",
                    )
                    .technical_not_applied())
                }
                _ => self
                    .sealed_test_observation(effect, request)?
                    .map(Some)
                    .ok_or_else(|| {
                        err(
                            "needs_reconciliation",
                            "原测试缺少实际完成回执；核对不重新启动测试",
                        )
                    }),
            }),
            EngineeringPlatformAction::Publish { .. } => {
                Ok(self.inspect_platform_publication(effect, &action))
            }
            EngineeringPlatformAction::Delivery(delivery) => {
                Ok(self.drive_delivery(effect, delivery, true))
            }
            _ => Ok(self
                .execute_engineering_platform_action(effect, action_plan, false, true)?
                .result),
        }
    }

    pub(crate) fn validate_engineering_platform_result(
        &self,
        action_plan: &Value,
        receipt: &Value,
    ) -> Result<()> {
        let action = EngineeringPlatformAction::from_value(action_plan)?;
        if let EngineeringPlatformAction::RemoteChecks { request, candidate } = &action {
            require(
                receipt["commit"] == request.commit
                    && receipt["repository"] == request.repository
                    && candidate.accepts(receipt),
                "远端 CI 回执与冻结的 PR 头提交或合入候选不符",
            )?;
        }
        if let EngineeringPlatformAction::Repository { request, operation } = &action {
            request.validate_receipt(operation, receipt)?;
        }
        if let EngineeringPlatformAction::Trial {
            source,
            workspace,
            operation,
        } = &action
        {
            let RepositoryAction::CreateWorktree { base, .. } = &operation.action else {
                return Err(err("storage", "试验副本操作类型不符"));
            };
            require(
                *receipt
                    == json!({"workspace_id":workspace,"owner_id":source.owner,"revision":base,"trial_id":operation.id}),
                "原试验副本回执不符",
            )?;
        }
        if let EngineeringPlatformAction::Test {
            request, binding, ..
        } = action
        {
            require(
                binding.is_none_or(|b| {
                    receipt["tree"] == b.tree
                        && receipt["environment_digest"] == b.environment_digest
                }),
                "回归回执改变了冻结的源码树或执行环境",
            )?;
            let observed: TestResult = serde_json::from_value(receipt.clone())
                .map_err(|e| err("adapter_contract", e.to_string()))?;
            require(
                observed.operation_id == request.operation_id
                    && observed.candidate == request.candidate
                    && observed.environment == request.environment
                    && observed.origin == Origin::External,
                "测试回执改变了原操作、候选或冻结环境",
            )?;
        }
        Ok(())
    }

    pub(crate) fn admit_engineering_platform_result(
        &self,
        effect: &ConfigurationRecord,
        action_plan: &Value,
        observation: &ResourceVersion,
        receipt: &Value,
    ) -> Result<Vec<ResourceChange>> {
        let action = EngineeringPlatformAction::from_value(action_plan)?;
        let mut changes = Vec::new();
        match &action {
            EngineeringPlatformAction::Test { request: test, .. } => {
                self.prepare_platform_test_cleanup(effect, test, observation)?;
            }
            EngineeringPlatformAction::Delivery(delivery) => {
                if let Some(change) = self.delivery_admission_change(delivery, receipt)? {
                    changes.push(change);
                }
            }
            _ => {}
        }
        Ok(changes)
    }

    pub(crate) fn stop_platform_test(
        &self,
        effect: &ConfigurationRecord,
        test: &ports::TestRequest,
    ) -> Result<bool> {
        let key = ResourceKey::new("governance", format!("platform-test-stop:{}", effect.id));
        let previous = one(self.store.as_ref(), "governance", &key.id)?;
        if previous.value.is_some() {
            if let Some((proof, Ok(Some(value)))) = self.platform_observed(effect, "stop")?
                && value["stopped"] == true
            {
                self.prepare_platform_test_cleanup(effect, test, &proof)?;
                return Ok(true);
            }
            if matches!(
                self.tests().inspect_test(test)?,
                ports::TestExecutionObservation::Stopped
            ) {
                let result = Ok(Some(json!({"stopped":true,"inspected":true})));
                let proof = self.platform_observe(effect, "stop-proof", &result)?;
                self.prepare_platform_test_cleanup(effect, test, &proof)?;
                return Ok(true);
            }
            return Ok(false);
        }
        let mut row = record(
            "platform_test_stop_intent",
            effect.id.clone(),
            effect.scope.clone(),
            "停止原测试 worker".into(),
            1,
            None,
            json!({"request":test,"issuer":"kernel_platform"}),
            true,
        );
        row.id = key.id.clone();
        let outcome = self.store.submit_changes(&PreparedChangeSet {
            command_id: key.id.clone(),
            fingerprint: configuration_hash(&row.data),
            read_set: ReadSet::new(vec![
                version(&previous),
                ResourceVersion {
                    resource: ResourceKey::new("governance", &effect.id),
                    revision: effect.revision,
                },
            ])?,
            changes: vec![ResourceChange {
                resource: key,
                value: row.to_storage(),
            }],
            result: json!({"id":row.id}),
            time: now() as i64,
        })?;
        if !outcome.applied {
            return Ok(false);
        }
        let result = self
            .tests()
            .stop_test(test)
            .map(|stopped| Some(json!({"stopped":stopped})));
        let observed = self.platform_observe(effect, "stop", &result)?;
        if result
            .as_ref()
            .is_ok_and(|r| r.as_ref().is_some_and(|r| r["stopped"] == true))
        {
            self.prepare_platform_test_cleanup(effect, test, &observed)?;
        }
        result.map(|r| r.as_ref().is_some_and(|r| r["stopped"] == true))
    }

    pub(crate) fn is_unapplied_engineering_error(action_plan: &Value, error: &Error) -> bool {
        let Ok(action) = EngineeringPlatformAction::from_value(action_plan) else {
            return false;
        };
        let delivery = matches!(&action, EngineeringPlatformAction::Delivery(action) if matches!(
            (action.as_ref(), error.code.as_str()),
            (DeliveryAction::Source { .. }, CANDIDATE_REFUSED)
                | (DeliveryAction::Merge { .. }, "stale_target" | CANDIDATE_REFUSED | "domain_ci_blocked")
                | (DeliveryAction::Open { .. }, "obsolete_protection_preflight" | DELIVERY_PARENT_REF_NOT_APPLIED)
                | (DeliveryAction::OpenSource { projection: None, .. }, DELIVERY_PARENT_REF_NOT_APPLIED | "stale_target" | "delivery_conflict" | CANDIDATE_REFUSED)
                | (DeliveryAction::OpenSource { projection: Some(_), .. }, PROJECTION_PREFLIGHT_NOT_APPLIED | PROJECTION_REF_NOT_APPLIED | "stale_target" | "delivery_conflict" | CANDIDATE_REFUSED)
        ));
        let undecided = matches!(&action, EngineeringPlatformAction::Delivery(_))
            && error
                .context
                .iter()
                .any(|c| c.operation == CANDIDATE_UNDECIDED);
        let checkpoint = matches!(&action, EngineeringPlatformAction::Snapshot { operation, .. }
            if matches!(&operation.action, RepositoryAction::Checkpoint { .. })
                && matches!(error.code.as_str(), "checkpoint_not_applied" | CHECKPOINT_SOURCE_MOVED));
        let repository = matches!(&action, EngineeringPlatformAction::Repository { .. })
            && matches!(
                error.code.as_str(),
                "repository_creation_rejected" | "repository_prepare_not_applied"
            );
        let export = matches!(&action, EngineeringPlatformAction::Test { .. })
            && error.code == "test_export_not_dispatched";
        (delivery || undecided || checkpoint || repository || export)
            && error.execution_failure.as_ref().is_some_and(|failure| {
                failure.kind == ExecutionFailureKind::Technical
                    && failure.effect == ExecutionFailureEffect::NotApplied
            })
    }

    pub(crate) fn verify_unapplied_engineering_action(
        &self,
        effect: &ConfigurationRecord,
        action_plan: &Value,
        error: &Error,
    ) -> Result<ReadSet> {
        let action = EngineeringPlatformAction::from_value(action_plan)?;
        let mut proof = ReadSet::default();
        if error.code == "test_export_not_dispatched" {
            let EngineeringPlatformAction::Test { request, .. } = &action else {
                return Err(err("needs_reconciliation", "非测试执行"));
            };
            require(
                effect.definition_id == request.operation_id
                    && self.sealed_test_observation(effect, request)?.is_none()
                    && self.tests().verify_unstarted_export(request)?,
                "测试未派发证据已变化，请重新核对",
            )?;
        }
        if matches!(
            error.code.as_str(),
            "repository_creation_rejected" | "repository_prepare_not_applied"
        ) && let EngineeringPlatformAction::Repository { request, operation } = &action
        {
            let observed = self
                .pull_requests()
                .ok_or_else(|| err("unsupported", "GitHub 适配器不可用"))?
                .prepare_repository(request, operation, false);
            require(
                observed
                    .is_err_and(|error| Self::is_unapplied_engineering_error(action_plan, &error)),
                "原仓库操作的未写入证明已变化，需要重新核对",
            )?;
        }
        if matches!(
            error.code.as_str(),
            "checkpoint_not_applied" | CHECKPOINT_SOURCE_MOVED
        ) && let EngineeringPlatformAction::Snapshot { operation, .. } = &action
        {
            require(
                self.git()
                    .inspect_repository_operation(operation)
                    .is_err_and(|observed| {
                        Self::is_unapplied_engineering_error(action_plan, &observed)
                    }),
                "原封存的未应用证明已变化，请重新核对",
            )?;
        }
        if (error.code == CANDIDATE_REFUSED
            || error
                .context
                .iter()
                .any(|c| c.operation == CANDIDATE_UNDECIDED))
            && let EngineeringPlatformAction::Delivery(delivery) = &action
            && matches!(delivery.as_ref(), DeliveryAction::Source { .. })
        {
            let grant = one(
                self.store.as_ref(),
                "governance",
                &format!("platform-publish-stage:{}:source", effect.id),
            )?;
            require(
                grant.value.is_none(),
                "源码发布已获执行许可，请先核对原操作",
            )?;
            proof = proof.merge([version(&grant)])?;
        }
        if error.code == DELIVERY_PARENT_REF_NOT_APPLIED
            && let EngineeringPlatformAction::Delivery(delivery) = &action
        {
            let verified = self
                .unapplied_delivery_parent_ref(effect, delivery)?
                .ok_or_else(|| err("revision_conflict", "父分支的核对结果已变化，请重新检查"))?;
            proof = proof.merge(verified.versions().iter().cloned())?;
        }
        if error.code == PROJECTION_PREFLIGHT_NOT_APPLIED {
            let verified = self
                .unapplied_projection_preflight(effect)?
                .ok_or_else(|| {
                    err(
                        "revision_conflict",
                        "交付投影的未发布证明已变化，请重新核对",
                    )
                })?;
            proof = proof.merge(verified.versions().iter().cloned())?;
        }
        if error.code == PROJECTION_REF_NOT_APPLIED
            && let EngineeringPlatformAction::Delivery(delivery_action) = &action
            && let DeliveryAction::OpenSource {
                context, delivery, ..
            } = delivery_action.as_ref()
        {
            let verified = self
                .unapplied_projection_ref(effect, context, delivery)?
                .ok_or_else(|| err("revision_conflict", "远端候选分支证明已变化，请重新核对"))?;
            proof = proof.merge(verified.versions().iter().cloned())?;
        }
        Ok(proof)
    }
}

/// What a checkpoint states when its candidate has no passed report. `passed` is
/// null when the check could not finish: that is no finding about the candidate.
fn unaccepted_report(revision: &str, error: &Error) -> Value {
    let verdict = if crate::platform_delivery::undecided(error) {
        Value::Null
    } else {
        json!(false)
    };
    let mut report = json!({"passed":verdict,"revision":revision,"code":error.code,
        "reason":error.message.chars().take(2000).collect::<String>()});
    for note in error
        .context
        .iter()
        .filter(|c| c.operation == "acceptance_notes")
    {
        for (key, value) in note.details.as_object().into_iter().flatten() {
            report[key] = value.clone();
        }
    }
    report
}

pub(crate) fn augment_controller_recovery_guidance(snapshot: &mut Value, instances: &[Value]) {
    if snapshot.get("failure_reporting").is_some() {
        snapshot["failure_reporting"] = json!(
            "执行或核对失败时，读取实际阻塞的最深子步骤，报告最新错误码、诊断、核对结果、实际尝试次数和下一步。确定未写入的技术故障按步骤额度重试。结果未知时先检查原操作。源发布例外：workflow.inspect 返回 source_publication_recovery.retry_allowed=true 时，用原 execution_id 和同一次读取的版本调用 workflow.step.retry，等待结果事件后再读取状态。该重试只允许创建绑定原提交且不存在的开发分支。pending=true 时等待；human_required=true 时停止重试，说明额度、最后一次错误及原分支和提交，让用户从团队主管待办或流程步骤确认返工。其他未知结果仅核对原操作。涉及凭据助手版本、签名、钥匙串权限或 GitHub Token 时按 Host 诊断报告，禁止索取凭据。"
        );
    }
    if instances.iter().any(|i| {
        i["delivery_reworked"] == true
            || i["steps"].as_array().into_iter().flatten().any(|s| {
                matches!(
                    s["recovery"]["kind"].as_str(),
                    Some("delivery_conflict" | "delivery_target_refresh")
                )
            })
    }) {
        snapshot["delivery_recovery"] = json!(
            "Use the exact failed execution and current versions from workflow.inspect. For delivery_target_refresh, call workflow.step.retry to reread the target, preserve the owned PR, test the new candidate and obtain new approval. If Git then proves a conflict, the Software Architect owns impact assessment. For delivery_conflict with architect_assessment absent, call workflow.step.rework on the failed PR step without a rework object to request the original Software Architect's read-only assessment. Wait for the assessment to finish using a deadline and then inspect the same failed execution. If an authorized rework operation appears, use it and dispatch the returned execution in its workflow instance. Follow architect_assessment.verdict.plan for the approved strategy, assigned role, entry step and requested tests. A conflict or unknown external effect can stop the earlier delegation. After rework or reconciliation, inspect the current ready steps in that same instance. If there is no current active delegation covering them, grant a new segment or dispatch them before waiting. A recovered source publication does not itself dispatch the next target check. Once all steps are accepted, complete the recovered instance with workflow.complete unless an active full delegation owns completion. The parent cannot advance from finished steps alone. Follow the original test and approval gates. If ownership or business intent is still unclear, report the Architect's rationale and obtain the exact missing decision. Never retry an unchanged conflict, reuse candidate approvals, or bypass reconciliation of an unknown write."
        );
    }
}

#[cfg(test)]
mod candidate_report_tests {
    use super::*;

    #[test]
    fn an_undecided_check_is_retried_and_a_refusal_goes_back() {
        let context: RepositoryContext = serde_json::from_value(json!({"project":"p",
            "workspace":{"repository":"o/r","path":"r","mainline":"main"},"origin":"external",
            "source":{"owner":"o","branch":"b","worktree":"w"},"target":{"owner":"p","branch":"main","worktree":"t"}}))
        .unwrap();
        let plan = json!(EngineeringPlatformAction::Delivery(Box::new(
            DeliveryAction::Source {
                context,
                revision: "a".repeat(40),
                expected_remote: None,
                operation: "op".into(),
            }
        )));
        let down = crate::platform_delivery::candidate_refused(
            err("dependency_unavailable", "no answer").technical_not_applied(),
        );
        assert_eq!(down.code, "dependency_unavailable");
        assert!(Eng::is_unapplied_engineering_error(&plan, &down));
        let refused =
            crate::platform_delivery::candidate_refused(err("invalid_params", "[R3] modes"));
        assert_eq!(refused.code, CANDIDATE_REFUSED);
        assert!(Eng::is_unapplied_engineering_error(&plan, &refused));
        // The same code from another cause proves nothing about this action.
        let other = err("dependency_unavailable", "remote").technical_not_applied();
        assert!(!Eng::is_unapplied_engineering_error(&plan, &other));
    }

    #[test]
    fn an_unfinished_check_is_no_finding_and_a_refusal_is() {
        let notes = json!({"review_ids":["R1"],"addenda":[{"version":1}]});
        let down = err("dependency_unavailable", "未得出结论")
            .technical_not_applied()
            .with_context("acceptance_notes", notes.clone());
        let report = unaccepted_report("r", &down);
        assert!(report["passed"].is_null());
        assert_eq!(report["addenda"], notes["addenda"]);
        let refused = unaccepted_report("r", &err("invalid_params", "[R3] service.modes"));
        assert_eq!(refused["passed"], false);
        assert_eq!(refused["reason"], "[R3] service.modes");
    }
}
