//! The source work retains validation materials. Only its reviewed code
//! projection is published as a mainline PR, after all source gates have passed.
use super::*;

pub(crate) const PROJECTION_PREFLIGHT_NOT_APPLIED: &str = "projection_preflight_not_applied";
pub(crate) const PROJECTION_REF_NOT_APPLIED: &str = "projection_ref_not_applied";

/// Classify a failed projection push that may be retried with a fresh create-only lease:
/// `(rejected before any write, acknowledgement lost after the write)`.
fn push_outcome(error: &Error) -> (bool, bool) {
    let rejected = error.code == "blocked"
        && matches!(
            error.message.as_str(),
            "精确 lease 推送未成功，需核对远端目标" | "远端目标已变化，精确 lease 拒绝覆盖"
        );
    let lost_acknowledgement =
        error.code == "needs_reconciliation" && error.message.starts_with("Git push：");
    (rejected, lost_acknowledgement)
}

/// A new service signed without a baseline is not pinned to a commit; one signed on a
/// baseline only accepts delivery of exactly that commit.
fn baseline_admits(ticket: &Value, target: &str) -> bool {
    ticket["service_baseline"].is_null() || ticket["service_baseline"] == target
}

impl Eng<'_> {
    // Only a receiver-side delegation can opt a Feature into SDK scaffolding.
    // A domain.json in an ordinary repository can be unrelated product data.
    pub(super) fn delegated_package_path(
        &self,
        owner: &str,
        target: &str,
        plan: &mut PlatformPlan,
    ) -> Result<Option<String>> {
        let mut read = |key: &str| -> Result<Value> {
            let key =
                ResourceKey::extension_state(devdesk_core::workflow_delegation::NAMESPACE, key);
            let row = self.store.read_resources(&[key])?.remove(0);
            plan.basis = plan.basis.merge([version(&row)])?;
            Ok(row.value.unwrap_or_default()["value"].take())
        };
        let parent = read(&format!("parent:{owner}"))?;
        let Some(id) = parent["id"].as_str() else {
            return Ok(None);
        };
        let ticket = read(&format!("in:{id}"))?;
        if !matches!(
            ticket["request"]["entry"].as_str(),
            Some("sdk.domain-package.v1" | "sdk.domain-package.v2")
        ) {
            return Ok(None);
        }
        require(
            ticket["target_owner"] == owner && ticket["id"] == id,
            "委托交付归属不符",
        )?;
        if ticket["request"]["entry"] == "sdk.domain-package.v2" {
            require(
                ticket["service_binding"].is_string() && baseline_admits(&ticket, target),
                "目标提交与受托服务的签署或修复基线不符，请核对变更",
            )?;
        }
        Ok(Some(
            ticket["request"]["data"]["implementation_context"]["package_path"]
                .as_str()
                .unwrap_or(".")
                .to_owned(),
        ))
    }

    fn projection_before_publication(
        &self,
        effect: &ConfigurationRecord,
    ) -> Result<Option<ReadSet>> {
        let mut reads = Vec::new();
        for name in ["projected-source", "projected-ref", "projected-pr"] {
            let stage = one(
                self.store.as_ref(),
                "governance",
                &format!("platform-publish-stage:{}:{name}", effect.id),
            )?;
            if stage.value.is_some() {
                return Ok(None);
            }
            reads.push(version(&stage));
        }
        Ok(Some(ReadSet::new(reads)?))
    }

    pub(crate) fn unapplied_projection_preflight(
        &self,
        effect: &ConfigurationRecord,
    ) -> Result<Option<ReadSet>> {
        let Some((observation, Err(error))) = self.platform_observed(effect, "result")? else {
            return Ok(None);
        };
        if !matches!(
            error.code.as_str(),
            "git_command_failed" | "needs_reconciliation"
        ) || !(error.message.starts_with("Git ls-remote")
            || error.message.starts_with("Git fetch"))
        {
            return Ok(None);
        }
        self.projection_before_publication(effect)?
            .map(|reads| reads.merge([observation]))
            .transpose()
    }

    pub(crate) fn unapplied_projection_ref(
        &self,
        effect: &ConfigurationRecord,
        context: &RepositoryContext,
        delivery: &str,
    ) -> Result<Option<ReadSet>> {
        let pr = one(
            self.store.as_ref(),
            "governance",
            &format!("platform-publish-stage:{}:projected-pr", effect.id),
        )?;
        let reference = one(
            self.store.as_ref(),
            "governance",
            &format!("platform-publish-stage:{}:projected-ref", effect.id),
        )?;
        if pr.value.is_some() || reference.value.is_none() {
            return Ok(None);
        }
        let stage = restored(self.0, &reference)?;
        require(
            stage.r#type == "platform_publish_stage"
                && stage.immutable
                && stage.definition_id == effect.id
                && stage.data["parent_effect"] == effect.id,
            "候选分支缺少原发布阶段",
        )?;
        let Some((observation, Err(error))) = self.platform_observed(&stage, "result")? else {
            return Ok(None);
        };
        // A timed-out push may have reached the remote. In both cases below,
        // recovery requires a fresh remote read and a create-only original
        // lease. The successor cannot overwrite a ref created by a late push.
        // The second message comes from the check made before any write: nothing was pushed.
        let (rejected, lost_acknowledgement) = push_outcome(&error);
        if !rejected && !lost_acknowledgement {
            return Ok(None);
        }
        let action: PublishAction = serde_json::from_value(stage.data["action"].clone())
            .map_err(|error| err("storage", error.to_string()))?;
        let PublishAction::Repository(operation) = action else {
            return Ok(None);
        };
        let RepositoryAction::PublishRef {
            context: original,
            merge,
            branch,
            revision,
            expected: None,
            stage: PublishStage::DeliveryProjection,
            ..
        } = operation.action
        else {
            return Ok(None);
        };
        if operation.project_id != context.project
            || json!(original) != json!(context)
            || merge != delivery
            || !DeliveryBranch::is(&branch, WorkspaceSlotKind::Candidate)
        {
            return Ok(None);
        }
        let mut candidate = context.clone();
        candidate.target.branch = branch;
        if let Some(head) = self.git().observe_delivery_target(&candidate)? {
            // A branch from an earlier attempt of this same delivery is not this push's
            // doing: it projects the same frozen target. Anything else may be a late push.
            self.git().fetch_delivery_target(&candidate, &head)?;
            if self.git().commit_parents(&candidate, &head)?
                != self.git().commit_parents(context, &revision)?
            {
                return Ok(None);
            }
        }
        Ok(Some(ReadSet::new(vec![
            version(&reference),
            version(&pr),
            observation,
        ])?))
    }

    pub(super) fn delivery_children_gate(
        &self,
        resources: &WorkflowResources,
        plan: &mut PlatformPlan,
    ) -> Result<()> {
        let key = resources
            .instance
            .plan
            .document
            .require_delivery_evidence_step("children")?;
        self.delivery_step_result(resources, key, plan)?;
        self.delivery_members(
            &WorkflowHeaderFacts {
                record: resources.record.clone(),
                instance: resources.instance.clone(),
                header: resources.header.clone(),
            },
            &mut plan.basis,
            None,
        )?;
        Ok(())
    }

    /// Include every invocation of the delivery child workflow. Incremental
    /// repairs retain the original group and contribute a new sealed group.
    pub(crate) fn delivery_members(
        &self,
        workflow: &WorkflowHeaderFacts,
        reads: &mut ReadSet,
        frozen: Option<&ReadSet>,
    ) -> Result<Vec<WorkflowHeaderFacts>> {
        let instance = &workflow.instance;
        let document = &instance.plan.document;
        let key = document.require_delivery_evidence_step("children")?;
        let Some(StepExecutor::Workflow {
            workflow_ref: reference,
            ..
        }) = document
            .steps
            .iter()
            .find(|s| s.key == key)
            .map(|s| &s.executor)
        else {
            return Err(err("configuration_required", "缺少受控子流程调用"));
        };
        let mut members = Vec::new();
        let mut owners = std::collections::BTreeSet::new();
        for step in document.steps.iter().filter(|s| matches!(&s.executor, StepExecutor::Workflow { workflow_ref, .. } if workflow_ref == reference)) {
            let latest = workflow.step(self.0, &step.key)?;
            *reads = reads.merge(latest.reads.versions().iter().cloned())?;
            let parent = latest.execution;
            require(parent.status==StepExecutionStatus::Completed,"原任务和增量修复都必须完成汇合")?;
            let group = one(self.store.as_ref(), "workflow_children_source", &parent.id)?;
            let ids = group
                .value
                .as_ref()
                .filter(|r| r["type"] == "workflow_children" && r["immutable"] == true)
                .and_then(|r| r["data"]["children"].as_array())
                .ok_or_else(|| err("blocked", "缺少冻结的子流程集合"))?;
            require(
                !ids.is_empty() && ids.len() + members.len() <= WORKFLOW_STEP_LIMIT,
                "子流程集合为空或超过预算",
            )?;
            *reads = reads.merge([version(&group)])?;
            require(
                frozen.is_none_or(|f| f.versions().contains(&version(&group))),
                "子流程集合与该候选发布时不符",
            )?;
            for id in ids {
                let id = id
                    .as_str()
                    .ok_or_else(|| err("storage", "子流程身份无效"))?;
                let child = WorkflowHeaderFacts::read(self.0, id)?;
                let delivery = one(
                    self.store.as_ref(),
                    "governance",
                    &format!("workflow-delivery:{id}"),
                )?;
                require(
                    child.instance.project_id == instance.project_id
                        && child.instance.root_instance_id == instance.root_instance_id
                        && child.instance.parent_execution_id.as_deref()
                            == Some(parent.id.as_str())
                        && owners.insert(child.instance.owner_id.clone())
                        && child.instance.status == StepExecutionStatus::Completed
                        && restored(self.0, &delivery)?.data["synchronized"] == true
                        && frozen.is_none_or(|f| {
                            [version(&child.header), version(&delivery)]
                                .iter()
                                .all(|v| f.versions().contains(v))
                        }),
                    "子流程重复、尚未完成同步或与该候选发布时的冻结执行不符",
                )?;
                *reads = reads.merge([version(&child.header), version(&delivery)])?;
                members.push(child);
            }
        }
        Ok(members)
    }
    pub(super) fn drive_delivery_projection(
        &self,
        effect: &ConfigurationRecord,
        action: &DeliveryAction,
        inspect: bool,
    ) -> Result<Option<Value>> {
        let DeliveryAction::OpenSource {
            context,
            source,
            target,
            workspace,
            operation: op,
            delivery,
            state,
            projection: Some(projection),
        } = action
        else {
            return Err(err("storage", "缺少冻结交付投影"));
        };
        require(
            context.target.owner == context.project
                && projection.source_revision == *source
                && projection.target_revision == *target,
            "交付投影归属或源/目标版本不符",
        )?;
        let stage = |name: &str, action| self.platform_publish_stage(effect, name, action, inspect);
        if inspect && self.unapplied_projection_preflight(effect)?.is_some() {
            return Err(err(
                PROJECTION_PREFLIGHT_NOT_APPLIED,
                "目标读取失败时尚未创建交付投影、远端分支或 PR，可按冻结流程重试",
            )
            .technical_not_applied());
        }
        if let Err(error) = self.git().fetch_delivery_target(context, target) {
            return Err(
                if !inspect && self.projection_before_publication(effect)?.is_some() {
                    error.technical_not_applied()
                } else {
                    error
                },
            );
        }
        let id = stable_object_id(self.store.as_ref(), op, "delivery-projection")?;
        let candidate = operation(
            &id,
            context,
            RepositoryAction::ProjectDelivery {
                context: context.clone(),
                projection: projection.clone(),
            },
        );
        let Some(value) = stage(
            "projected-source",
            PublishAction::Repository(Box::new(candidate)),
        )?
        else {
            return Ok(None);
        };
        let RepositoryReceipt::Candidate { revision } =
            serde_json::from_value(value).map_err(|e| err("adapter_contract", e.to_string()))?
        else {
            return Err(err("adapter_contract", "交付投影缺少版本回执"));
        };
        require(
            self.git().commit_parents(context, &revision)? == vec![target.clone()],
            "交付投影未绑定冻结目标",
        )?;
        // The SDK check that would refuse the merge runs here, before the branch or the PR
        // exist, so a package it refuses never reaches review sign-off or approval.
        if !inspect && let Some(reader) = &self.domain_reader {
            reader
                .check_delivery_candidate(self.0, &context.source.owner, &revision)
                .map_err(super::candidate_refused)?;
        }
        let previous = state
            .value
            .as_ref()
            .map(|_| restored(self.0, state))
            .transpose()?;
        let previous = previous.as_ref().map(|row| &row.data["publication"]);
        let branch =
            self.delivery_candidate_branch(effect, "projected-ref", context, delivery, inspect)?;
        let id = stable_object_id(self.store.as_ref(), op, "projected-ref")?;
        let publish = operation(
            &id,
            context,
            RepositoryAction::PublishRef {
                merge: delivery.clone(),
                context: context.clone(),
                branch: branch.clone(),
                revision: revision.clone(),
                expected: previous
                    .filter(|p| p["pull_request"]["head_branch"] == branch)
                    .and_then(|p| p["pull_request"]["head"].as_str())
                    .map(str::to_owned),
                stage: PublishStage::DeliveryProjection,
            },
        );
        let published = stage(
            "projected-ref",
            PublishAction::Repository(Box::new(publish)),
        );
        match published {
            Err(_) | Ok(None)
                if self
                    .unapplied_projection_ref(effect, context, delivery)?
                    .is_some() =>
            {
                return Err(err(
                    PROJECTION_REF_NOT_APPLIED,
                    "远端候选分支当前不存在，原操作尚未申请创建 PR，可按冻结流程重试",
                )
                .technical_not_applied());
            }
            result => {
                if result?.is_none() {
                    return Ok(None);
                }
            }
        }
        let request = ChangeRequestParams {
            repository: context.workspace.repository.clone(),
            project: context.project.clone(),
            merge: delivery.clone(),
            head_branch: branch.clone(),
            base_branch: context.target.branch.clone(),
            candidate: revision.clone(),
            expected_target: target.clone(),
            number: previous
                .filter(|p| {
                    p["pull_request"]["head_branch"] == branch
                        && p["pull_request"]["base_branch"] == context.target.branch
                        && p["pull_request"]["merged"] == false
                })
                .and_then(|p| p["pull_request"]["number"].as_u64()),
            projection: Some(projection.clone()),
        };
        let Some(value) = stage(
            "projected-pr",
            PublishAction::DeliveryPullRequest(request.clone()),
        )?
        else {
            return Ok(None);
        };
        let pull_request: ChangeRequestReceipt =
            serde_json::from_value(value).map_err(|e| err("adapter_contract", e.to_string()))?;
        require(
            pull_request.head == revision
                && pull_request.head_branch == branch
                && pull_request.base_branch == context.target.branch
                && pull_request.marker == request.marker()
                && pull_request.repository == context.workspace.repository,
            "投影 PR 与冻结交付不符",
        )?;
        Ok(Some(json!(DeliveryPublication {
            source_revision: source.clone(),
            source_branch: context.source.branch.clone(),
            target_revision: target.clone(),
            tree: self.git().commit_tree(context, &revision)?,
            revision,
            workspace_id: workspace.clone(),
            owner_id: context.source.owner.clone(),
            operation_id: op.clone(),
            pull_request,
            projection: Some(projection.clone()),
        })))
    }
}

#[cfg(test)]
mod baseline_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_rejected_or_unacknowledged_push_may_be_retried_with_a_fresh_lease() {
        let blocked = |m: &str| err("blocked", m);
        assert_eq!(
            push_outcome(&blocked("精确 lease 推送未成功，需核对远端目标")),
            (true, false)
        );
        assert_eq!(
            push_outcome(&blocked("远端目标已变化，精确 lease 拒绝覆盖")),
            (true, false)
        );
        assert_eq!(
            push_outcome(&err("needs_reconciliation", "Git push：连接中断")),
            (false, true)
        );
        assert_eq!(push_outcome(&blocked("其他阻塞")), (false, false));
        assert_eq!(
            push_outcome(&err("needs_reconciliation", "别的错误")),
            (false, false)
        );
    }

    #[test]
    fn a_service_without_a_signed_baseline_is_not_pinned_to_a_commit() {
        let target = "a".repeat(40);
        let other = "b".repeat(40);
        assert!(baseline_admits(&json!({"service_baseline": null}), &target));
        assert!(baseline_admits(&json!({}), &target));
        assert!(baseline_admits(
            &json!({"service_baseline": target}),
            &target
        ));
        assert!(!baseline_admits(
            &json!({"service_baseline": other}),
            &target
        ));
    }
}
