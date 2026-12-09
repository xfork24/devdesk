//! The source work retains validation materials. Only its reviewed code
//! projection is published as a mainline PR, after all source gates have passed.
use super::*;

pub(crate) const PROJECTION_PREFLIGHT_NOT_APPLIED: &str = "projection_preflight_not_applied";
pub(crate) const PROJECTION_REF_NOT_APPLIED: &str = "projection_ref_not_applied";

impl Engine {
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
        let stage = restored(self, &reference)?;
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
        let rejected =
            error.code == "blocked" && error.message == "精确 lease 推送未成功，需核对远端目标";
        let lost_acknowledgement =
            error.code == "needs_reconciliation" && error.message.starts_with("Git push：");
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
            || !branch.starts_with("devdesk/candidates/")
        {
            return Ok(None);
        }
        let mut candidate = context.clone();
        candidate.target.branch = branch;
        if self.git.observe_delivery_target(&candidate)?.is_some() {
            return Ok(None);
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
            .delivery_evidence_step("children")
            .ok_or_else(|| err("configuration_required", "正式交付需要冻结的子工作汇合步骤"))?;
        self.delivery_step_result(resources, key, plan)?;
        let parent = resources
            .instance
            .steps
            .iter()
            .find(|step| step.step == key)
            .ok_or_else(|| err("storage", "子工作汇合执行缺失"))?;
        let collection = one(self.store.as_ref(), "workflow_children_source", &parent.id)?;
        plan.basis = plan.basis.merge([version(&collection)])?;
        let ids = collection
            .value
            .as_ref()
            .and_then(|row| row["data"]["children"].as_array())
            .ok_or_else(|| err("blocked", "子工作流程集合尚未封存"))?;
        require(ids.len() <= WORKFLOW_STEP_LIMIT, "子工作流程集合超出预算")?;
        for id in ids {
            let id = id
                .as_str()
                .ok_or_else(|| err("storage", "子工作流程身份无效"))?;
            let child = crate::workflow_commits::WorkflowHeaderFacts::read(self, id)?;
            require(
                child.instance.parent_execution_id.as_deref() == Some(parent.id.as_str())
                    && child.instance.status == StepExecutionStatus::Completed,
                "所有子工作必须完成实施和测试并合入父工作，才能生成正式 candidates",
            )?;
            let delivery = one(
                self.store.as_ref(),
                "governance",
                &format!("workflow-delivery:{id}"),
            )?;
            let saved = restored(self, &delivery)?;
            require(
                saved.data["synchronized"] == true,
                "子工作合入父工作尚未完成本地同步",
            )?;
            plan.basis = plan
                .basis
                .merge([version(&child.header), version(&delivery)])?;
        }
        Ok(())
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
        if let Err(error) = self.git.fetch_delivery_target(context, target) {
            return Err(
                if !inspect && self.projection_before_publication(effect)?.is_some() {
                    error.technical_not_applied()
                } else {
                    error
                },
            );
        }
        let id = crate::material_commands::stable_object_id(
            self.store.as_ref(),
            op,
            "delivery-projection",
        )?;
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
            self.git.commit_parents(context, &revision)? == vec![target.clone()],
            "交付投影未绑定冻结目标",
        )?;
        let previous = state
            .value
            .as_ref()
            .map(|_| restored(self, state))
            .transpose()?;
        let previous = previous.as_ref().map(|row| &row.data["publication"]);
        let branch = self.delivery_candidate_branch(
            effect,
            "projected-ref",
            &context.project,
            delivery,
            inspect,
        )?;
        let id =
            crate::material_commands::stable_object_id(self.store.as_ref(), op, "projected-ref")?;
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
            tree: self.git.commit_tree(context, &revision)?,
            revision,
            workspace_id: workspace.clone(),
            owner_id: context.source.owner.clone(),
            operation_id: op.clone(),
            pull_request,
            projection: Some(projection.clone()),
        })))
    }
}
