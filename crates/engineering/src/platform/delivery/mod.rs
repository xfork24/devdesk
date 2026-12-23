//! Frozen source publication, PR preparation, observed merge and local sync.
//! Every physical stage retains its own grant and raw observation.
use crate::REPOSITORY_DELIVERY_EVIDENCE;
use crate::{
    platform_plan::EngineeringPlatformAction, platform_publish::PublishAction, runtime_support::*,
};
use devdesk_domain::OperationEvidence;
mod migration;
mod projection;
pub(crate) use projection::{PROJECTION_PREFLIGHT_NOT_APPLIED, PROJECTION_REF_NOT_APPLIED};
pub(crate) const DELIVERY_PARENT_REF_NOT_APPLIED: &str = "delivery_parent_ref_not_applied";
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) enum DeliveryAction {
    Target {
        context: RepositoryContext,
        expected: String,
        workspace: Id,
        operation: Id,
    },
    Source {
        context: RepositoryContext,
        revision: String,
        operation: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_remote: Option<String>,
    },
    Open {
        context: RepositoryContext,
        source: String,
        target: String,
        workspace: Id,
        operation: Id,
        delivery: Id,
        state: ResourceSnapshot,
    },
    OpenSource {
        context: RepositoryContext,
        source: String,
        target: String,
        workspace: Id,
        operation: Id,
        delivery: Id,
        state: ResourceSnapshot,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        projection: Option<DeliveryProjection>,
    },
    Merge {
        context: RepositoryContext,
        publication: Box<DeliveryPublication>,
        operation: Id,
        state: ResourceSnapshot,
    },
    Sync {
        context: RepositoryContext,
        publication: Box<DeliveryPublication>,
        receipt: Box<ChangeRequestReceipt>,
        operation: Id,
    },
}
impl DeliveryAction {
    pub(crate) fn requires_domain_ci(&self) -> bool {
        matches!(self, Self::Merge { publication, .. } | Self::Sync { publication, .. }
            if publication.projection.as_ref().is_some_and(|p| p.domain_package_path.is_some()))
    }
}
/// The SDK refused the candidate before any external action. Nothing was applied, and the
/// refusal is deterministic, so reconciliation may settle it as not applied.
pub(crate) const CANDIDATE_REFUSED: &str = "candidate_check_failed";

/// Marks a candidate check that reached no verdict.
pub(crate) const CANDIDATE_UNDECIDED: &str = "candidate_check_undecided";

/// A refusal is about the candidate and sends it back. A check that could not
/// finish keeps its own code: the step fails as technical and is retried.
pub(crate) fn candidate_refused(error: Error) -> Error {
    if undecided(&error) {
        return error
            .with_context(CANDIDATE_UNDECIDED, json!({"retry":"this step"}))
            .technical_not_applied();
    }
    let mut refused = err(CANDIDATE_REFUSED, error.message.clone()).technical_not_applied();
    refused.context = error.context;
    refused
}

pub(crate) fn undecided(error: &Error) -> bool {
    error
        .execution_failure
        .is_some_and(|failure| failure.kind == ExecutionFailureKind::Technical)
}

pub(crate) fn delivery_merge_request(
    context: &RepositoryContext,
    publication: &DeliveryPublication,
) -> Result<ChangeRequestMergeRequest> {
    Ok(ChangeRequestMergeRequest {
        request: ChangeRequestParams {
            repository: context.workspace.repository.clone(),
            project: context.project.clone(),
            merge: publication
                .pull_request
                .marker
                .split(":merge=")
                .nth(1)
                .and_then(|v| v.strip_suffix(" -->"))
                .ok_or_else(|| err("storage", "PR marker 无效"))?
                .into(),
            head_branch: publication.pull_request.head_branch.clone(),
            base_branch: context.target.branch.clone(),
            candidate: publication.pull_request.head.clone(),
            expected_target: publication.target_revision.clone(),
            number: Some(publication.pull_request.number),
            projection: publication.projection.clone(),
        },
        tree: publication.tree.clone(),
        merge_revision: (publication.pull_request.head_branch == publication.source_branch)
            .then(|| publication.revision.clone()),
    })
}
fn operation(
    id: &str,
    context: &RepositoryContext,
    action: RepositoryAction,
) -> RepositoryOperation {
    RepositoryOperation {
        id: id.into(),
        project_id: context.project.clone(),
        action,
        status: RepositoryOperationStatus::Dispatched,
        receipt: None,
        reason: String::new(),
        revision: 1,
    }
}
pub(crate) fn delivery_source_operation(
    id: &str,
    context: &RepositoryContext,
    revision: &str,
    expected_remote: Option<String>,
) -> RepositoryOperation {
    operation(
        id,
        context,
        RepositoryAction::PublishRef {
            merge: id.into(),
            context: context.clone(),
            branch: context.source.branch.clone(),
            revision: revision.into(),
            expected: expected_remote,
            stage: PublishStage::Source,
        },
    )
}
impl Eng<'_> {
    fn delivery_step_result(
        &self,
        resources: &WorkflowResources,
        key: &str,
        plan: &mut PlatformPlan,
    ) -> Result<Value> {
        let execution = resources
            .instance
            .steps
            .iter()
            .find(|e| e.step == key)
            .ok_or_else(|| err("storage", "交付政策的步骤不存在"))?;
        require(
            execution.status == StepExecutionStatus::Completed,
            "交付要求的步骤尚未接纳",
        )?;
        let mut selection = FactSelection::default();
        let source = PortSource {
            step: key.into(),
            port: "result".into(),
            pointer: String::new(),
        };
        selection.source(&source);
        let selected = resources.selected_facts(self.store.as_ref(), &selection)?;
        plan.basis = plan
            .basis
            .merge(selected.reads.versions().iter().cloned())?;
        selected
            .facts
            .value(&source)
            .cloned()
            .ok_or_else(|| err("blocked", "交付缺少已封存结果"))
    }

    fn prepare_delivery_evidence(
        &self,
        binding: &OperationEvidence,
        request: &PlatformToolRequest,
        resources: &WorkflowResources,
        context: &RepositoryContext,
        plan: &mut PlatformPlan,
    ) -> Result<()> {
        let operation = &request.definition.qualified_name;
        let names = binding
            .checks
            .get(operation)
            .ok_or_else(|| err("configuration_required", "操作缺少冻结的领域证据声明"))?;
        let facts = self.operation_facts(
            binding,
            names,
            resources,
            plan,
            Some(&request.arguments["publication"]),
        )?;
        if names.contains("children") {
            self.delivery_children_gate(resources, plan)?;
        }
        // What the Git extension knows about this operation beyond its arguments.
        let platform = json!({
            "source_branch":context.source.branch,
            "destination":if context.target.owner == context.project { "mainline" } else { "parent_work" },
        });
        plan.domain_checks.push(DomainEvidenceCheck {
            handler: binding.verifier.clone(),
            input: self.operation_evidence_input(
                REPOSITORY_DELIVERY_EVIDENCE,
                operation,
                binding,
                resources,
                &request.owner_id,
                Some(&request.arguments),
                &platform,
                facts,
            )?,
        });
        Ok(())
    }

    pub(crate) fn prepare_delivery_action(
        &self,
        request: &PlatformToolRequest,
        resources: &WorkflowResources,
        plan: &mut PlatformPlan,
    ) -> Result<PlatformAction> {
        let document = &resources.instance.plan.document;
        let binding = document
            .operation_evidence
            .get(REPOSITORY_DELIVERY_EVIDENCE);
        let dynamic_auto = resources.instance.plan.document_override
            && resources.instance.workflow_ref.starts_with("runtime-plan-");
        if binding.is_none() && !dynamic_auto {
            return Err(err("blocked", "工具需要冻结的交付证据合同"));
        }
        let (context, workspace, reads) = self.platform_native_grant(request, resources)?;
        plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
        require(
            context.source.owner == request.owner_id
                && context.source.owner != context.target.owner,
            "精简交付需要实际工作归属及上级目标",
        )?;
        let state = one(
            self.store.as_ref(),
            "governance",
            &format!("workflow-delivery:{}", resources.record.id),
        )?;
        plan.basis = plan.basis.merge([version(&state)])?;
        let source = text(&request.arguments["workspace"], "revision")?;
        if let Some(binding) = binding {
            self.prepare_delivery_evidence(binding, request, resources, &context, plan)?;
        }

        let op = stable_object_id(
            self.store.as_ref(),
            &request.execution_id,
            "delivery-operation",
        )?;
        let action = match request.definition.handler_id() {
            "workspace.target" => {
                let target = crate::repository::awaited_workspace(
                    self,
                    &request.project_id,
                    &context.target.owner,
                )?;
                plan.basis = plan.basis.merge([version(&target)])?;
                let target: RepositoryWorktree = serde_json::from_value(
                    target
                        .value
                        .ok_or_else(|| err("resource_pending", "上级 worktree 未就绪"))?,
                )
                .map_err(|e| err("storage", e.to_string()))?;
                self.platform_plan_fence(plan, request, &context.target.worktree)?;
                plan.head = Some(read_revision(
                    self.store.as_ref(),
                    &context.project,
                    &if context.target.owner == context.project {
                        format!("main:{}", context.project)
                    } else {
                        context.target.owner.clone()
                    },
                )?);
                let expected = text(
                    plan.head
                        .as_ref()
                        .unwrap()
                        .value
                        .as_ref()
                        .map(|row| &row["data"])
                        .ok_or_else(|| {
                            // Recorded in one commit with the working copy: it never follows later.
                            err(
                                "workspace_failed",
                                "上级工作副本没有记录代码版本。请先核对仓库接入，再重试本步骤",
                            )
                        })?,
                    "revision",
                )?;
                DeliveryAction::Target {
                    context,
                    expected,
                    workspace: target.id,
                    operation: op,
                }
            }

            "git.source.publish" => {
                self.platform_plan_fence(plan, request, &context.source.worktree)?;
                let checkpoint = &request.arguments["workspace"];
                let expected_remote = if let Some(rebase) = checkpoint.get("source_rebase") {
                    let previous = text(rebase, "previous_revision")?;
                    require(
                        context.source.owner != context.target.owner
                            && context.source.branch != context.workspace.mainline
                            && context.target.owner != context.project
                            && rebase["branch"] == context.source.branch
                            && self.git().commit_parents(&context, &source)?
                                == vec![text(rebase, "target_revision")?],
                        "源分支重发需要已核对的单父冲突检查点",
                    )?;
                    plan.basis = plan.basis.merge([self.platform_receipt_proof(
                        &resources.instance.root_instance_id,
                        "workspace.checkpoint",
                        checkpoint,
                    )?])?;
                    Some(previous)
                } else {
                    None
                };
                DeliveryAction::Source {
                    context,
                    revision: source,
                    operation: op,
                    expected_remote,
                }
            }
            "git.delivery.open" => {
                let target = &request.arguments["target"];
                require(
                    target["owner_id"] == context.target.owner,
                    "PR base 必须为实际工作上级",
                )?;
                let proof = self
                    .platform_receipt_proof(
                        &resources.instance.root_instance_id,
                        "workspace.target",
                        target,
                    )
                    .or_else(|_| {
                        self.platform_receipt_proof(
                            &resources.instance.root_instance_id,
                            "workspace.current",
                            target,
                        )
                    })?;
                plan.basis = plan.basis.merge([proof])?;
                DeliveryAction::OpenSource {
                    projection: if context.target.owner == context.project {
                        let projection = DeliveryProjection {
                            source_revision: source.clone(),
                            target_revision: text(target, "revision")?,
                            domain_package_path: self.delegated_package_path(
                                &request.owner_id,
                                &text(target, "revision")?,
                                plan,
                            )?,
                            validation_paths: serde_json::from_value(
                                request
                                    .arguments
                                    .get("validation_paths")
                                    .cloned()
                                    .unwrap_or(json!(["tests/.devdesk", "evidence/.devdesk"])),
                            )
                            .map_err(|e| err("invalid_params", e.to_string()))?,
                        };
                        projection.validate()?;
                        Some(projection)
                    } else {
                        None
                    },
                    context,
                    source,
                    target: text(target, "revision")?,
                    workspace: workspace.id,
                    operation: op,
                    delivery: resources.record.id.clone(),
                    state,
                }
            }
            "git.delivery.merge" => {
                let publication: DeliveryPublication =
                    serde_json::from_value(request.arguments["publication"].clone())
                        .map_err(|e| err("invalid_params", e.to_string()))?;
                require(
                    publication.owner_id == request.owner_id
                        && publication.source_revision == source
                        && publication.source_branch == context.source.branch
                        && publication.pull_request.base_branch == context.target.branch,
                    "PR 项目、源版本或上级归属不符",
                )?;
                plan.basis = plan.basis.merge([self.platform_receipt_proof(
                    &resources.instance.root_instance_id,
                    "git.delivery.open",
                    &json!(publication),
                )?])?;
                let saved = restored(self.0, &state)?;
                require(
                    saved.data["publication"] == json!(publication),
                    "交付已被后继候选替换",
                )?;
                if context.target.owner != context.project {
                    let owner = WorkOwnerFacts::read(self.store.as_ref(), &request.owner_id)?;
                    let belongs_to_target = extract_entity(&owner.owner, &context.project)?
                        .is_some_and(|entity| {
                            entity["origin"]["owner_id"] == context.target.owner
                                || entity["relations"].as_object().is_some_and(|relations| {
                                    relations.values().any(|targets| {
                                        targets.as_array().is_some_and(|ids| {
                                            ids.iter().any(|id| id == &context.target.owner)
                                        })
                                    })
                                })
                        });
                    require(
                        owner.owner.resource.kind == "governance" && belongs_to_target,
                        "交付上级必须是工作项的实际归属",
                    )?;
                    plan.basis = plan
                        .basis
                        .merge(owner.read_set.versions().iter().cloned())?;
                }
                self.platform_plan_fence(plan, request, &context.target.worktree)?;
                plan.head = Some(read_revision(
                    self.store.as_ref(),
                    &context.project,
                    &if context.target.owner == context.project {
                        format!("main:{}", context.project)
                    } else {
                        context.target.owner.clone()
                    },
                )?);
                if saved.data["synchronized"] == true {
                    let receipt = &saved.data["completion"];
                    self.require_completed_delivery_retry(request, resources, receipt, plan)?;
                    require(
                        self.git().workspace_revision(&context)? == publication.source_revision
                            && plan
                                .head
                                .as_ref()
                                .unwrap()
                                .value
                                .as_ref()
                                .is_some_and(|v| v["data"]["revision"] == receipt["revision"])
                            && self.git().delivery_sync_ready(
                                &context,
                                &publication.target_revision,
                                &text(receipt, "revision")?,
                            )?,
                        "原交付已完成，但当前本地目标不再是已核对的同步版本",
                    )?;
                    // A new explicit retry adopts the original physical result.
                    // It never executes status publication, merge or checkout.
                    return Ok(PlatformAction::Value(receipt.clone()));
                }
                if !plan
                    .head
                    .as_ref()
                    .unwrap()
                    .value
                    .as_ref()
                    .is_some_and(|v| v["data"]["revision"] == publication.target_revision)
                {
                    return Err(err("stale_target", "本地目标已变化，必须重新回归和审核")
                        .technical_not_applied());
                }
                DeliveryAction::Merge {
                    context,
                    publication: Box::new(publication),
                    operation: op,
                    state,
                }
            }
            _ => return Err(err("unsupported", "未知精简交付动作")),
        };
        EngineeringPlatformAction::Delivery(Box::new(action))
            .into_platform_action(request.definition.handler_id())
    }
    pub(crate) fn delivery_admission_change(
        &self,
        action: &DeliveryAction,
        receipt: &Value,
    ) -> Result<Option<ResourceChange>> {
        let (state, data) = match action {
            DeliveryAction::Open { state, .. } | DeliveryAction::OpenSource { state, .. } => {
                (state, json!({"publication":receipt,"synchronized":false}))
            }
            DeliveryAction::Merge {
                state, publication, ..
            } => (
                state,
                json!({"publication":publication,"completion":receipt,"synchronized":true}),
            ),
            _ => return Ok(None),
        };
        let mut row = if state.value.is_some() {
            restored(self.0, state)?
        } else {
            let mut row = record(
                "workflow_delivery",
                match action {
                    DeliveryAction::Open { delivery, .. }
                    | DeliveryAction::OpenSource { delivery, .. } => delivery.clone(),
                    _ => String::new(),
                },
                Scope::project(match action {
                    DeliveryAction::Open { context, .. }
                    | DeliveryAction::OpenSource { context, .. }
                    | DeliveryAction::Merge { context, .. } => &context.project,
                    _ => unreachable!(),
                }),
                "精简交付状态".into(),
                1,
                None,
                json!({}),
                false,
            );
            row.id = state.resource.id.clone();
            row
        };
        if state.value.is_some() {
            update_record(&mut row, data);
        } else {
            row.data = data;
            row.content_hash = content_digest(&row.refs, &row.data);
        }
        Ok(Some(ResourceChange {
            resource: state.resource.clone(),
            value: row.to_storage(),
        }))
    }
    pub(crate) fn unapplied_delivery_parent_ref(
        &self,
        effect: &ConfigurationRecord,
        action: &DeliveryAction,
    ) -> Result<Option<ReadSet>> {
        let (DeliveryAction::Open {
            context,
            target,
            operation: delivery_operation,
            ..
        }
        | DeliveryAction::OpenSource {
            context,
            target,
            operation: delivery_operation,
            projection: None,
            ..
        }) = action
        else {
            return Ok(None);
        };
        if context.target.owner == context.project
            || context.target.branch == context.workspace.mainline
            || context.target.branch == context.source.branch
        {
            return Ok(None);
        }
        let stages = [
            "parent-ref",
            "protection",
            "candidate",
            "candidate-ref",
            "pr",
            "source-pr",
        ]
        .map(|name| {
            ResourceKey::new(
                "governance",
                format!("platform-publish-stage:{}:{name}", effect.id),
            )
        });
        let rows = self.store.read_resources(&stages)?;
        require(
            rows.len() == stages.len() && rows.iter().zip(&stages).all(|(r, k)| &r.resource == k),
            "PR 发布阶段读取不完整",
        )?;
        if rows[0].value.is_none() || rows[1..].iter().any(|row| row.value.is_some()) {
            return Ok(None);
        }
        let stage = restored(self.0, &rows[0])?;
        let phase: PublishAction = serde_json::from_value(stage.data["action"].clone())
            .map_err(|error| err("storage", error.to_string()))?;
        let matching_ref = match phase {
            PublishAction::Repository(op) => {
                op.project_id == context.project
                    && matches!(
                        &op.action,
                        RepositoryAction::PublishRef {
                            merge, context: frozen, branch, revision, expected: None, stage: PublishStage::DeliveryBase,
                        } if merge == delivery_operation && json!(frozen) == json!(context)
                            && branch == &context.target.branch && revision == target
                    )
            }
            _ => false,
        };
        require(
            stage.r#type == "platform_publish_stage"
                && stage.immutable
                && stage.definition_id == effect.id
                && stage.data["parent_effect"] == effect.id
                && matching_ref,
            "父分支核对与原发布授权不符",
        )?;
        let Some((observed, Err(_))) = self.platform_observed(&stage, "result")? else {
            return Ok(None);
        };
        if let Some(actual) = self.git().observe_delivery_target(context)?
            && actual != *target
        {
            return Err(err(
                "delivery_parent_ref_conflict",
                format!(
                    "远端父分支 {} 指向 {}，原 PR 要求 {}",
                    context.target.branch, actual, target
                ),
            ));
        }
        // No candidate or PR operation was granted. An exact parent ref is
        // safe to reuse, and an absent ref can be created with the same lease.
        Ok(Some(ReadSet::new(
            rows.iter().map(version).chain([observed]).collect(),
        )?))
    }

    pub(crate) fn drive_delivery(
        &self,
        effect: &ConfigurationRecord,
        action: &DeliveryAction,
        inspect: bool,
    ) -> Result<Option<Value>> {
        let stage = |name: &str, action: PublishAction| {
            self.platform_publish_stage(effect, name, action, inspect)
        };
        let publish_parent =
            |context: &RepositoryContext, op: &str, target: &str| -> Result<bool> {
                if context.target.owner == context.project {
                    return Ok(true);
                }
                let not_applied = || {
                    err(
                        DELIVERY_PARENT_REF_NOT_APPLIED,
                        "父分支发布失败，候选和 PR 尚未开始，可按原提交重试 PR 步骤",
                    )
                    .technical_not_applied()
                };
                if inspect
                    && self
                        .unapplied_delivery_parent_ref(effect, action)?
                        .is_some()
                {
                    return Err(not_applied());
                }
                let id = stable_object_id(self.store.as_ref(), op, "base")?;
                let operation = operation(
                    &id,
                    context,
                    RepositoryAction::PublishRef {
                        merge: op.into(),
                        context: context.clone(),
                        branch: context.target.branch.clone(),
                        revision: target.into(),
                        expected: None,
                        stage: PublishStage::DeliveryBase,
                    },
                );
                let result = stage("parent-ref", PublishAction::Repository(Box::new(operation)));
                if result.is_err()
                    && !inspect
                    && self
                        .unapplied_delivery_parent_ref(effect, action)
                        .is_ok_and(|proof| proof.is_some())
                {
                    return Err(not_applied());
                }
                Ok(result?.is_some())
            };
        match action {
            DeliveryAction::Target {
                context,
                expected,
                workspace,
                operation: op,
            } => {
                let Some(value) = stage(
                    "target-read",
                    PublishAction::DeliveryTargetHead {
                        context: context.clone(),
                        expected: expected.clone(),
                    },
                )?
                else {
                    return Ok(None);
                };
                let revision = text(&value, "revision")?;
                if &revision != expected {
                    if !self
                        .git()
                        .delivery_sync_ready(context, expected, &revision)?
                    {
                        return Ok(None);
                    }
                    let id = stable_object_id(self.store.as_ref(), op, "baseline-sync")?;
                    let sync_action = |operation| PublishAction::DeliverySync {
                        context: context.clone(),
                        expected: expected.clone(),
                        revision: revision.clone(),
                        operation,
                    };
                    let original = stage("baseline-sync", sync_action(id));
                    let sync = match original {
                        Ok(Some(value)) if value["synchronized"] == true => value,
                        _ if inspect => return Ok(None),
                        _ => {
                            let recovery = stable_object_id(
                                self.store.as_ref(),
                                op,
                                "baseline-sync-recovery",
                            )?;
                            match stage("baseline-sync-recovery", sync_action(recovery)) {
                                Ok(Some(value)) => value,
                                _ => return Ok(None),
                            }
                        }
                    };
                    if sync["synchronized"] != true {
                        return Ok(None);
                    }
                }
                Ok(Some(
                    json!({"workspace_id":workspace,"revision":revision,"owner_id":context.target.owner,"operation_id":op}),
                ))
            }
            DeliveryAction::Source {
                context,
                revision,
                operation: op,
                expected_remote,
            } => {
                // The preflight belongs before the first external write.
                // Once a source stage exists only reconcile its real receipt.
                if !inspect
                    && let Some(reader) = &self.domain_reader
                    && one(
                        self.store.as_ref(),
                        "governance",
                        &format!("platform-publish-stage:{}:source", effect.id),
                    )?
                    .value
                    .is_none()
                {
                    reader
                        .check_delivery_candidate(self.0, &context.source.owner, revision)
                        .map_err(candidate_refused)?;
                }
                let operation =
                    delivery_source_operation(op, context, revision, expected_remote.clone());
                stage("source", PublishAction::Repository(Box::new(operation)))
            }
            DeliveryAction::Open {
                context,
                source,
                target,
                workspace,
                operation: op,
                delivery,
                state,
            } => {
                // New parent branches may not have a remote ref yet. Mainline
                // refs are never created or advanced by this action.
                if !publish_parent(context, op, target)? {
                    return Ok(None);
                }
                if stage(
                    "protection",
                    PublishAction::DeliveryTarget {
                        context: context.clone(),
                    },
                )?
                .is_none()
                {
                    return Ok(None);
                }
                self.git().fetch_delivery_target(context, target)?;
                let candidate_op = operation(
                    op,
                    context,
                    RepositoryAction::Candidate {
                        merge: op.clone(),
                        context: context.clone(),
                        source: source.clone(),
                        target: target.clone(),
                        session: op.clone(),
                    },
                );
                let Some(value) = stage(
                    "candidate",
                    PublishAction::Repository(Box::new(candidate_op)),
                )?
                else {
                    return Ok(None);
                };
                let RepositoryReceipt::Candidate { revision } = serde_json::from_value(value)
                    .map_err(|e| err("adapter_contract", e.to_string()))?
                else {
                    return Err(err("adapter_contract", "候选回执类型不符"));
                };
                require(
                    self.git().commit_parents(context, &revision)? == vec![target.clone()],
                    "交付候选必须为确切目标的直接子提交",
                )?;
                let previous = state
                    .value
                    .as_ref()
                    .map(|_| restored(self.0, state))
                    .transpose()?;
                let previous = previous.as_ref().map(|r| &r.data["publication"]);
                let branch = self.delivery_candidate_branch(
                    effect,
                    "candidate-ref",
                    context,
                    delivery,
                    inspect,
                )?;
                let id = stable_object_id(self.store.as_ref(), op, "candidate-ref")?;
                let publish = operation(
                    &id,
                    context,
                    RepositoryAction::PublishRef {
                        merge: delivery.clone(),
                        context: context.clone(),
                        branch: branch.clone(),
                        revision: revision.clone(),
                        expected: previous
                            .and_then(|v| v["revision"].as_str())
                            .map(str::to_owned),
                        stage: PublishStage::DeliveryCandidate,
                    },
                );
                if stage(
                    "candidate-ref",
                    PublishAction::Repository(Box::new(publish)),
                )?
                .is_none()
                {
                    return Ok(None);
                }
                let request = ChangeRequestParams {
                    repository: context.workspace.repository.clone(),
                    project: context.project.clone(),
                    merge: delivery.clone(),
                    head_branch: branch,
                    base_branch: context.target.branch.clone(),
                    candidate: revision.clone(),
                    expected_target: target.clone(),
                    number: previous.and_then(|v| v["pull_request"]["number"].as_u64()),
                    projection: None,
                };
                let Some(value) = stage("pr", PublishAction::DeliveryPullRequest(request))? else {
                    return Ok(None);
                };
                let pull_request: ChangeRequestReceipt = serde_json::from_value(value)
                    .map_err(|e| err("adapter_contract", e.to_string()))?;
                require(
                    pull_request.repository == context.workspace.repository
                        && pull_request.head == revision
                        && pull_request.base_branch == context.target.branch
                        && pull_request.marker
                            == format!(
                                "<!-- devdesk:project={}:merge={} -->",
                                context.project, delivery
                            ),
                    "PR 回执不属于当前冻结交付",
                )?;
                let tree = self.git().commit_tree(context, &revision)?;
                Ok(Some(json!(DeliveryPublication {
                    source_revision: source.clone(),
                    source_branch: context.source.branch.clone(),
                    target_revision: target.clone(),
                    revision,
                    tree,
                    workspace_id: workspace.clone(),
                    owner_id: context.source.owner.clone(),
                    operation_id: op.clone(),
                    pull_request,
                    projection: None,
                })))
            }
            DeliveryAction::OpenSource {
                context,
                source,
                target,
                workspace,
                operation: op,
                delivery,
                state,
                projection,
            } => {
                if projection.is_some() {
                    return self.drive_delivery_projection(effect, action, inspect);
                }
                if !inspect {
                    self.git()
                        .check_delivery_conflict(context, source, target)
                        .map_err(Error::technical_not_applied)?;
                }
                if !publish_parent(context, op, target)? {
                    return Ok(None);
                }
                let previous = state
                    .value
                    .as_ref()
                    .map(|_| restored(self.0, state))
                    .transpose()?;
                let previous = previous.as_ref().map(|row| &row.data["publication"]);
                let request = ChangeRequestParams {
                    repository: context.workspace.repository.clone(),
                    project: context.project.clone(),
                    merge: delivery.clone(),
                    head_branch: context.source.branch.clone(),
                    base_branch: context.target.branch.clone(),
                    candidate: source.clone(),
                    expected_target: target.clone(),
                    number: previous
                        .filter(|p| p["pull_request"]["head_branch"] == context.source.branch)
                        .and_then(|p| p["pull_request"]["number"].as_u64()),
                    projection: None,
                };
                let Some(value) = stage(
                    "source-pr",
                    PublishAction::DeliveryPullRequest(request.clone()),
                )?
                else {
                    return Ok(None);
                };
                let pull_request: ChangeRequestReceipt = serde_json::from_value(value)
                    .map_err(|e| err("adapter_contract", e.to_string()))?;
                require(
                    pull_request.head == *source
                        && pull_request.head_branch == context.source.branch
                        && pull_request.base_branch == context.target.branch
                        && pull_request.repository == context.workspace.repository
                        && pull_request.marker == request.marker(),
                    "源分支 PR 回执与冻结版本不符",
                )?;
                let request = ChangeRequestParams {
                    number: Some(pull_request.number),
                    ..request
                };
                let Some(value) =
                    stage("pr-test-merge", PublishAction::DeliveryCandidate(request))?
                else {
                    return Ok(None);
                };
                let candidate: ChangeRequestMergeCandidate = serde_json::from_value(value)
                    .map_err(|e| err("adapter_contract", e.to_string()))?;
                require(
                    candidate.source_revision == *source && candidate.target_revision == *target,
                    "PR 候选源或目标版本已变化",
                )?;
                self.git()
                    .fetch_delivery_commit(context, &candidate.revision)?;
                require(
                    self.git().commit_parents(context, &candidate.revision)?
                        == vec![target.clone(), source.clone()]
                        && self.git().commit_tree(context, &candidate.revision)? == candidate.tree,
                    "PR 候选父提交或 tree 不符",
                )?;
                // A package that the SDK would refuse must stop here, before review sign-off
                // and approval, not at the merge. The refusal is final and nothing was applied.
                if !inspect && let Some(reader) = &self.domain_reader {
                    reader
                        .check_delivery_candidate(
                            self.0,
                            &context.source.owner,
                            &candidate.revision,
                        )
                        .map_err(candidate_refused)?;
                }
                Ok(Some(json!(DeliveryPublication {
                    source_revision: source.clone(),
                    source_branch: context.source.branch.clone(),
                    target_revision: target.clone(),
                    revision: candidate.revision,
                    tree: candidate.tree,
                    workspace_id: workspace.clone(),
                    owner_id: context.source.owner.clone(),
                    operation_id: op.clone(),
                    pull_request,
                    projection: None,
                })))
            }
            DeliveryAction::Merge {
                context,
                publication,
                operation: op,
                ..
            } => {
                require(
                    self.git().workspace_revision(context)? == publication.source_revision,
                    "源工作版本已变化，旧交付失效",
                )?;
                let request = delivery_merge_request(context, publication)?;
                // After a grant only observe its original receipt. Do not mistake a
                // later candidate check for proof that a prior merge never happened.
                let granted = action.requires_domain_ci()
                    && one(
                        self.store.as_ref(),
                        "governance",
                        &format!("platform-publish-stage:{}:merge", effect.id),
                    )?
                    .value
                    .is_some();
                // Never repeat validation during reconciliation of an already
                // granted merge. Inspecting its remote effect must remain possible.
                // Nothing is staged before the first remote stage. A candidate the SDK refuses
                // is therefore proven not applied, also for a run that recorded it as unknown.
                let untouched = one(
                    self.store.as_ref(),
                    "governance",
                    &format!("platform-publish-stage:{}:test-status", effect.id),
                )?
                .value
                .is_none();
                // The test-status grant already proves SDK validation for this
                // frozen candidate. Polling Actions must not rebuild the package.
                if (untouched || (!inspect && !action.requires_domain_ci()))
                    && let Some(reader) = &self.domain_reader
                {
                    reader
                        .check_delivery_candidate(
                            self.0,
                            &context.source.owner,
                            &publication.revision,
                        )
                        .map_err(candidate_refused)?;
                }
                if stage(
                    "test-status",
                    PublishAction::DeliveryStatus(request.clone()),
                )?
                .is_none()
                {
                    return Ok(None);
                }
                if !granted
                    && !self
                        .pull_requests()
                        .ok_or_else(|| err("unsupported", "缺少 PR 适配器"))?
                        .delivery_merge_ready(&request)?
                {
                    return Ok(None);
                }
                let Some(value) = stage("merge", PublishAction::DeliveryMerge(request))? else {
                    return Ok(None);
                };
                let receipt: ChangeRequestReceipt = serde_json::from_value(value)
                    .map_err(|e| err("adapter_contract", e.to_string()))?;
                require(
                    receipt.merged
                        && receipt.repository == context.workspace.repository
                        && receipt.head == publication.pull_request.head
                        && receipt.number == publication.pull_request.number
                        && receipt.base_branch == context.target.branch
                        && receipt.marker == publication.pull_request.marker,
                    "远端合入回执归属或源版本不符",
                )?;
                self.drive_delivery(
                    effect,
                    &DeliveryAction::Sync {
                        context: context.clone(),
                        publication: publication.clone(),
                        receipt: Box::new(receipt),
                        operation: op.clone(),
                    },
                    inspect,
                )
            }
            DeliveryAction::Sync {
                context,
                publication,
                receipt,
                operation: op,
            } => {
                let revision = receipt
                    .merge_commit
                    .as_ref()
                    .ok_or_else(|| err("adapter_contract", "远端缺少合入 SHA"))?;
                let ci = if action.requires_domain_ci() {
                    // A fast-forward keeps the tested SHA and its successful run. A merge
                    // that made a new commit waits for the target branch's own run. Preserve
                    // the merge receipt on failure so reconciliation can resume here
                    // without another write.
                    let result = self
                        .pull_requests()
                        .ok_or_else(|| err("unsupported", "缺少 PR 适配器"))?
                        .domain_delivery_ci(receipt, revision)
                        .map_err(|error| {
                            err(
                                "needs_reconciliation",
                                format!(
                                    "远端已合入 {revision}，交付暂停。{}。请核对原合入并继续同步",
                                    error.message
                                ),
                            )
                            .technical_unknown()
                            .with_context("domain target CI", json!({"cause":error}))
                        })?;
                    let Some(proof) = result else { return Ok(None) };
                    Some(proof)
                } else {
                    None
                };
                let id = stable_object_id(self.store.as_ref(), op, "sync")?;
                if !self.git().delivery_sync_ready(
                    context,
                    &publication.target_revision,
                    revision,
                )? {
                    return Ok(None);
                }
                let original = stage(
                    "sync",
                    PublishAction::DeliverySync {
                        context: context.clone(),
                        expected: publication.target_revision.clone(),
                        revision: revision.clone(),
                        operation: id,
                    },
                );
                let synchronized = match original {
                    Ok(Some(value)) if value["synchronized"] == true => value,
                    _ if inspect => return Ok(None),
                    _ => {
                        // This is a fresh, once-only checkout/sync authorization
                        // after positive local inspection, never another merge.
                        let recovery = stable_object_id(self.store.as_ref(), op, "sync-recovery")?;
                        match stage(
                            "sync-recovery",
                            PublishAction::DeliverySync {
                                context: context.clone(),
                                expected: publication.target_revision.clone(),
                                revision: revision.clone(),
                                operation: recovery,
                            },
                        ) {
                            Ok(Some(value)) => value,
                            _ => return Ok(None),
                        }
                    }
                };
                require(
                    synchronized["synchronized"] == true && synchronized["revision"] == *revision,
                    "本地同步未完成",
                )?;
                let mut completion = json!({"revision":revision,"publication":publication,"pull_request":receipt,"synchronized":true,"sync":synchronized,"operation_id":op});
                if let Some(proof) = ci {
                    completion["github_actions"] = proof;
                }
                Ok(Some(completion))
            }
        }
    }
}
