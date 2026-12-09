//! A platform action's actual, finite authorization facts and original updates.
use crate::{
    concurrency::*,
    domain_entities::workspace_target_owner,
    governance::record,
    material_commands::stable_object_id,
    work_owners::WorkOwnerFacts,
    workflow_resources::{WorkflowResources, version},
    *,
};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum PlatformAction {
    Delivery(Box<crate::platform_delivery::DeliveryAction>),
    Value(Value),
    DomainRead {
        project: Id,
        handler: String,
        input: Value,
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
    Test(ports::TestRequest),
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
    Extension {
        extension_id: String,
        handler: String,
        request: Box<PlatformToolRequest>,
        plan: Value,
    },
}
/// A fact the kernel seals for a verifier: the accepted result of one step, bound to that
/// step's execution and, when there is one, to the platform call or the Human decision behind
/// it. A package describes the same shape in the input Schema of its verifier.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvidenceFact {
    pub step: String,
    pub execution_id: Id,
    pub input_digest: String,
    pub output_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_revision: Option<String>,
    pub result: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_operation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_confirmation: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct DomainEvidenceCheck {
    pub handler: Id,
    pub input: Value,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct PlatformPlan {
    /// One verifier call per contract that guards the operation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domain_checks: Vec<DomainEvidenceCheck>,
    pub action: PlatformAction,
    pub basis: ReadSet,
    pub changes: Vec<ResourceChange>,
    pub head: Option<ResourceSnapshot>,
    pub fence: Option<ConfigurationRecord>,
    pub permit: Option<WorkflowActionPermit>,
}
pub(crate) fn one(store: &dyn EngineeringStore, kind: &str, id: &str) -> Result<ResourceSnapshot> {
    let key = ResourceKey::new(kind, id);
    let mut rows = store.read_resources(std::slice::from_ref(&key))?;
    require(
        rows.len() == 1 && rows[0].resource == key,
        "平台资源读取身份不符",
    )?;
    Ok(rows.remove(0))
}
pub(crate) fn restored(engine: &Engine, row: &ResourceSnapshot) -> Result<ConfigurationRecord> {
    serde_json::from_value(
        engine.store.restore_runtime_record(
            row.value
                .as_ref()
                .ok_or_else(|| err("not_found", "原平台事实缺失"))?,
        )?,
    )
    .map_err(|e| err("storage", e.to_string()))
}
impl Engine {
    fn platform_native_context(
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
                .then(|| crate::domain_entities::extract(&facts.owner, &request.project_id).ok())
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
            || (request.definition.qualified_name == "workspace.current"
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
        let source = one(
            self.store.as_ref(),
            "repository_worktree_owner",
            &json!([request.project_id, owner]).to_string(),
        )?;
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
            source_value.kind,
        )?;
        let target = one(
            self.store.as_ref(),
            "repository_worktree_owner",
            &json!([request.project_id, target_owner]).to_string(),
        )?;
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
    pub(crate) fn platform_receipt_proof(
        &self,
        root: &str,
        handler: &str,
        receipt: &Value,
    ) -> Result<ResourceVersion> {
        let proof = one(
            self.store.as_ref(),
            "platform_receipt",
            &json!([root, handler, configuration_hash(receipt)]).to_string(),
        )?;
        let row = proof
            .value
            .as_ref()
            .ok_or_else(|| err("scope_violation", "参数缺少该流程根的真实平台回执"))?;
        require(
            row["type"] == "platform_call"
                && row["data"]["receipt"] == *receipt
                && row["data"]["status"] == "succeeded"
                && row["data"]["root_instance_id"] == root
                && row["data"]["handler"] == handler,
            "平台回执字面事实不符",
        )?;
        Ok(version(&proof))
    }
    pub(crate) fn platform_native_grant(
        &self,
        request: &PlatformToolRequest,
        resources: &WorkflowResources,
    ) -> Result<(RepositoryContext, RepositoryWorktree, ReadSet)> {
        let grant = &request.arguments["workspace"];
        let id = text(grant, "workspace_id")?;
        let workspace = one(self.store.as_ref(), "repository_worktree", &id)?;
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
        // A synthetic Git candidate is a real immutable revision issued
        // by this root. It authorizes testing that exact commit, without
        // granting it as a writable snapshot/head for other operations.
        .chain(
            matches!(
                request.definition.qualified_name.as_str(),
                "tests.run" | "tests.project"
            )
            .then_some("git.candidate"),
        )
        .chain(
            matches!(
                request.definition.qualified_name.as_str(),
                "tests.run" | "tests.project"
            )
            .then_some("git.delivery.open"),
        ) {
            // Workspace grants may include optional diff metadata. The exact
            // issued receipt is immutable; the projection predicate below
            // selects by workspace/revision rather than inventing a receipt.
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
    pub(crate) fn prepare_platform_plan(
        &self,
        request: &PlatformToolRequest,
    ) -> Result<PlatformPlan> {
        if request.definition.implementation == "platform"
            && let Some(domain) = &self.domain_reader
            && let Some(group) = extensions::group_of_handler(&request.definition.qualified_name)
        {
            let group = group.reference();
            if !domain.extension_enabled(&request.project_id, &group)? {
                return Err(err(
                    "extension_unavailable",
                    format!("当前项目未启用平台处理器所属的扩展组 {group}"),
                ));
            }
        }
        let resources = WorkflowResources::read(
            self.store.as_ref(),
            &request.instance_id,
            request.step_execution_id(),
        )?;
        require(
            resources.instance.owner_id == request.owner_id
                && resources.instance.project_id == request.project_id,
            "平台原工作归属不符",
        )?;
        let mut plan = PlatformPlan {
            domain_checks: Vec::new(),
            action: PlatformAction::Value(Value::Null),
            basis: resources.reads.clone(),
            changes: vec![],
            head: None,
            fence: None,
            permit: None,
        };
        let p = &request.arguments;
        let operation = request
            .runtime
            .as_ref()
            .map(|r| r.operation_id.clone())
            .unwrap_or(stable_object_id(
                self.store.as_ref(),
                &request.execution_id,
                "platform-effect",
            )?);
        // A domain tool is one handler of the active package; the arguments are its input.
        if request.definition.implementation == "domain" {
            plan.action = PlatformAction::DomainRead {
                project: request.project_id.clone(),
                handler: request
                    .definition
                    .handler
                    .clone()
                    .ok_or_else(|| err("invalid_configuration", "领域工具缺少处理器"))?,
                input: p.clone(),
            };
        } else {
            plan.action = match request.definition.qualified_name.as_str() {
                "materials.capture" => PlatformAction::Value(
                    json!({"inputs":p,"captured_at":now(),"operation_id":request.execution_id}),
                ),
                "entities.create" => {
                    let (value, reads, changes) =
                        self.native_platform_entities_create(request, &resources)?;
                    plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
                    plan.changes = changes;
                    PlatformAction::Value(value)
                }
                "spec.lint" => {
                    let (value, reads) = self.native_platform_lint(request, &resources)?;
                    plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
                    PlatformAction::Value(value)
                }
                "workflow.outputs.read" => {
                    let (value, reads) = self.native_platform_outputs(request, &resources)?;
                    plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
                    PlatformAction::Value(value)
                }
                "workspace.current" => {
                    let (context, workspace, reads) =
                        self.platform_native_context(request, p["owner_id"].as_str())?;
                    plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
                    PlatformAction::WorkspaceCurrent { context, workspace }
                }
                "workspace.target" | "git.source.publish" | "git.delivery.open"
                | "git.delivery.merge" => {
                    self.prepare_delivery_action(request, &resources, &mut plan)?
                }
                "workspace.snapshot"
                | "workspace.checkpoint"
                | "tests.run"
                | "tests.project"
                | "git.candidate"
                | "git.advance"
                | "git.publish" => {
                    let (context, workspace, reads) =
                        self.platform_native_grant(request, &resources)?;
                    plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
                    match request.definition.qualified_name.as_str() {
                        "workspace.snapshot" | "workspace.checkpoint" => {
                            self.platform_plan_fence(&mut plan, request, &context.source.worktree)?;
                            plan.head = Some(one(
                                self.store.as_ref(),
                                "head",
                                &if context.source.owner == request.project_id {
                                    format!("main:{}", request.project_id)
                                } else {
                                    context.source.owner.clone()
                                },
                            )?);
                            let allowed_paths: Vec<String> =
                                serde_json::from_value(p["allowed_paths"].clone())
                                    .map_err(|e| err("invalid_params", e.to_string()))?;
                            let protected_paths: Vec<String> = serde_json::from_value(
                                p.get("protected_paths").cloned().unwrap_or(json!([])),
                            )
                            .map_err(|e| err("invalid_params", e.to_string()))?;
                            require(
                                !allowed_paths.is_empty()
                                    && allowed_paths.len() <= WORKFLOW_STEP_LIMIT
                                    && protected_paths.len() <= WORKFLOW_STEP_LIMIT,
                                "快照原路径集合超出预算",
                            )?;
                            let scope_base = if let Some(base) = p.get("diff_base") {
                                require(
                                    base["workspace_id"] == p["workspace"]["workspace_id"],
                                    "范围 Diff 必须使用同一工作空间",
                                )?;
                                let mut original = request.clone();
                                original.arguments["workspace"] = base.clone();
                                let (_, _, reads) =
                                    self.platform_native_grant(&original, &resources)?;
                                plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
                                Some(text(base, "revision")?)
                            } else {
                                None
                            };
                            let expected = text(&p["workspace"], "revision")?;
                            let conflict_resolution =
                                if request.definition.qualified_name == "workspace.checkpoint" {
                                    self.checkpoint_conflict_resolution(
                                        &resources, &mut plan, &expected,
                                    )?
                                } else {
                                    None
                                };
                            let scope_base = conflict_resolution
                                .as_ref()
                                .map(|resolution| resolution.target_revision.clone())
                                .or(scope_base);
                            PlatformAction::Snapshot {
                                operation: RepositoryOperation {
                                    id: operation.clone(),
                                    project_id: request.project_id.clone(),
                                    action: if request.definition.qualified_name
                                        == "workspace.checkpoint"
                                    {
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
                                            run: operation,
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
                        }
                        "tests.run" | "tests.project" => {
                            let configuration = resources.instance.inputs.get("test_configuration");
                            if request.definition.qualified_name == "tests.project"
                                && configuration
                                    .and_then(|c| c.get("regression"))
                                    .is_some_and(Value::is_null)
                            {
                                PlatformAction::Value(
                                    json!({"operation_id":operation,"candidate":text(&p["workspace"], "revision")?,"status":"succeeded","skipped":true,"reason":"no_regression_configured","summary":"未配置项目回归测试，按项目配置直接通过","expected_failure":false,"assertion_failed":false,"writer_revoked":true,"exit_code":0,"counts":{"tests":0,"passed":0,"failed":0},"execution":null,"environment":null}),
                                )
                            } else {
                                let runtime = request.runtime.clone().ok_or_else(|| {
                                    err("configuration_required", "测试工具缺少冻结环境")
                                })?;
                                let mut recipe =
                                    if request.definition.qualified_name == "tests.project" {
                                        configuration.ok_or_else(|| {
                                            err("configuration_required", "项目回归缺少冻结配置")
                                        })?["regression"]
                                            .clone()
                                    } else {
                                        p["recipe"].clone()
                                    };
                                if let Some(configuration) = configuration {
                                    if request.definition.qualified_name == "tests.run" {
                                        require(
                                            recipe["runner"] == configuration["independent_runner"],
                                            "独立测试执行器必须匹配冻结项目配置",
                                        )?;
                                    }
                                    if let Some(image) =
                                        recipe.get("image").and_then(Value::as_str).filter(|_| {
                                            request.definition.qualified_name == "tests.run"
                                        })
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
                                        extensions::test_reporter(
                                            domain,
                                            &context.project,
                                            &recipe.runner,
                                        )
                                    })
                                    .transpose()?
                                    .flatten();
                                PlatformAction::Test(ports::TestRequest {
                                    reporter,
                                    operation_id: runtime.operation_id.clone(),
                                    session_id: None,
                                    candidate: text(&p["workspace"], "revision")?,
                                    environment: runtime.id.clone(),
                                    origin: Origin::External,
                                    code: Some(context),
                                    runtime: Some(runtime),
                                    recipe: Some(recipe),
                                    expect_assertion_failure: p["expect_assertion_failure"] == true,
                                })
                            }
                        }
                        "git.candidate" => PlatformAction::Candidate {
                            context,
                            source: text(&p["workspace"], "revision")?,
                            target: text(p, "target_revision")?,
                            operation,
                            workspace: workspace.id,
                        },
                        "git.advance" => {
                            let candidate = &p["candidate"];
                            plan.basis = plan.basis.merge([self.platform_receipt_proof(
                                &resources.instance.root_instance_id,
                                "git.candidate",
                                candidate,
                            )?])?;
                            let (permit, reads) =
                                self.platform_native_permit(request, &resources)?;
                            plan.permit = Some(permit);
                            plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
                            self.platform_plan_fence(&mut plan, request, &context.target.worktree)?;
                            plan.head = Some(one(
                                self.store.as_ref(),
                                "head",
                                &if context.target.owner == request.project_id {
                                    format!("main:{}", request.project_id)
                                } else {
                                    context.target.owner.clone()
                                },
                            )?);
                            PlatformAction::Advance {
                                context,
                                expected: text(candidate, "target_revision")?,
                                candidate: text(candidate, "revision")?,
                                operation,
                            }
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
                            if let Some(reused) = crate::publication_retry::completed_publication(
                                self.store.as_ref(),
                                request,
                                &resources.execution,
                                &resources.instance.root_instance_id,
                                &context,
                            )? {
                                plan.basis =
                                    plan.basis.merge(reused.reads.versions().iter().cloned())?;
                                reused.action
                            } else {
                                PlatformAction::Publish {
                                    context,
                                    expected: text(candidate, "target_revision")?,
                                    candidate: text(candidate, "revision")?,
                                    operation: request.execution_id.clone(),
                                    operations:
                                        operations.value.as_ref().unwrap()["data"]["operations"]
                                            .clone(),
                                }
                            }
                        }
                    }
                }
                handler => {
                    let Some(ext) = crate::extension_for_handler(handler) else {
                        return Err(err("unsupported", "平台执行工具未声明该处理器"));
                    };
                    let ctx = crate::ExtensionContext {
                        store: self.store.as_ref(),
                        artifacts: self.artifacts.as_ref(),
                        domain_reader: self.domain_reader.as_deref(),
                        project_id: Some(&request.project_id),
                    };
                    let prepared = ext.prepare_tool(&ctx, request)?;
                    if !prepared.read_set.versions().is_empty() {
                        plan.basis = plan
                            .basis
                            .merge(prepared.read_set.versions().iter().cloned())?;
                    }
                    plan.changes.extend(prepared.changes);
                    PlatformAction::Extension {
                        extension_id: ext.id().to_owned(),
                        handler: handler.to_owned(),
                        request: Box::new(request.clone()),
                        plan: prepared.plan,
                    }
                }
            };
        }
        // Evidence the workflow declares for this operation besides the repository delivery
        // contract, which the engineering part prepares with what it knows about the repository.
        let operation = request.definition.qualified_name.as_str();
        for (contract, binding) in &resources.instance.plan.document.operation_evidence {
            if contract == REPOSITORY_DELIVERY_EVIDENCE || !binding.checks.contains_key(operation) {
                continue;
            }
            let check =
                self.prepare_operation_evidence(contract, binding, request, &resources, &mut plan)?;
            plan.domain_checks.push(check);
        }
        if let Some(head) = &plan.head {
            require(head.value.is_some(), "代码头尚未登记")?;
            plan.basis = plan.basis.merge([version(head)])?;
        }
        Ok(plan)
    }
    pub(crate) fn platform_plan_fence(
        &self,
        plan: &mut PlatformPlan,
        request: &PlatformToolRequest,
        worktree: &str,
    ) -> Result<()> {
        let writers = one(
            self.store.as_ref(),
            "conversation_writers",
            &request.project_id,
        )?;
        if !writers
            .value
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|rows| !rows.iter().any(|w| w["worktree"] == worktree))
        {
            return Err(err(
                "resource_pending",
                "目标工作空间仍有活动写者或未核对的外部操作",
            ));
        }
        plan.basis = plan.basis.merge([version(&writers)])?;
        let mut fence = record(
            "platform_workspace_fence",
            request.execution_id.clone(),
            Scope::project(&request.project_id),
            "平台工作空间操作资格".into(),
            1,
            None,
            json!({"status":"active","worktree":worktree,"call_id":request.execution_id,"origin":"kernel_platform"}),
            false,
        );
        fence.id = format!("platform-workspace-fence:{}", request.execution_id);
        plan.fence = Some(fence);
        Ok(())
    }
}
