//! Platform changes enter a pre-authorized delivery workflow and retain its sealed receipt.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PlatformTarget {
    pub(super) entity_type_ref: Id,
    #[serde(default)]
    pub(super) package_digest: Option<String>,
    pub(super) delivery_workflow_ref: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) release: Option<release::ReleaseGrant>,
}

impl PlatformTarget {
    pub(super) fn validate(
        &self,
        catalog: &ProjectState,
        scope: &Scope,
        proposal: &ConfigurationRecord,
    ) -> Result<()> {
        let delivery = reference(catalog, &self.delivery_workflow_ref, "workflow", scope)?;
        require(
            delivery.data["outputs"]["result"].is_object(),
            "交付流程须声明正式结果",
        )?;
        let workflow = catalog.resolve_workflow_source(proposal)?;
        let registration = workflow.steps.iter().find(|step| step.key == "register");
        require(
            registration.is_some_and(|step| {
                matches!(&step.executor, StepExecutor::Tool { tool_ref, arguments, .. }
                    if catalog.configuration(tool_ref).is_ok_and(|tool|
                        tool.data["qualified_name"] == "entities.create")
                    && matches!(arguments.get("type_ref"), Some(InputBinding::Constant { value })
                        if value == &self.entity_type_ref))
            }),
            "平台改进必须预先绑定立项对象与正式交付流程",
        )
    }

    pub(super) fn binding(
        &self,
        engine: &Engine,
        project: &str,
    ) -> Result<crate::DomainWorkflowBinding> {
        let binding = engine
            .domain_reader
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "平台改进需要已激活的交付领域包"))?
            .workflow_binding(project, &self.entity_type_ref, &self.delivery_workflow_ref)?
            .ok_or_else(|| err("configuration_required", "交付对象类型未登记此工作流"))?;
        require(
            self.package_digest
                .as_ref()
                .is_none_or(|digest| *digest == binding.digest),
            "平台交付领域包已变化，请重新授权",
        )?;
        Ok(binding)
    }

    pub(super) fn registered_work(&self, receipt: &Value) -> Result<Value> {
        let row = receipt["created"]
            .as_array()
            .filter(|rows| rows.len() == 1)
            .and_then(|rows| rows.first())
            .filter(|row| {
                row["type_ref"] == self.entity_type_ref && row["work_ref"]["kind"] == "entity"
            })
            .ok_or_else(|| err("invalid_output", "平台改进缺少授权立项的独立回执"))?;
        Ok(row["work_ref"].clone())
    }
}

// The planner is a separate principal. Its submission can recover a delivery
// only through the immutable reservation written by the coordinator.
impl ImprovementLaunch {
    pub(crate) fn reserve_delivery(
        &self,
        commit: &mut WorkflowCommit<'_>,
        plan: &ConfigurationRecord,
        controller: &str,
        instance: &str,
        expires_at: u64,
    ) -> Result<()> {
        let mut data = self.request.data.clone();
        require(
            self.run == ImprovementRun::Delivery
                && data["status"] == "delivering"
                && data["delivery_execution_id"].is_null()
                && data["delivery_planning"].is_null()
                && data["delivery_work"]["id"] == plan.definition_id
                && data["policy_revision"] == self.policy.revision
                && data["policy"]["selection_ref"] == plan.data["configuration"]
                && data["policy"]["platform"]["delivery_workflow_ref"] == self.workflow_ref,
            "改进请求与全自动交付规划不匹配",
        )?;
        // Planning turns already belong to the future root, including a manager
        // replaced before admission. Charge the root once, before the first turn.
        allocation::reserve(&mut data, instance, ImprovementRun::Delivery)?;
        data["delivery_planning"] = json!({
            "request_id":plan.id, "request_digest":plan.content_hash, "controller_id":controller,
            "instance_id":instance,"expires_at":expires_at,
            "baseline_ref":self.workflow_ref, "selection_ref":plan.data["configuration"]
        });
        commit.replace_record(&self.selected, self.request.clone(), data)
    }

    pub(crate) fn resume_delivery(
        engine: &Engine,
        commit: &mut WorkflowCommit<'_>,
        proposal: &crate::auto_planning::Proposal,
        project: &str,
        work: &str,
        request_id: &str,
    ) -> Result<Self> {
        let selected = one(engine.store.as_ref(), "governance", request_id)?;
        let request = restored(engine, &selected)?;
        let data = &request.data;
        let link = &data["delivery_planning"];
        let policy = one(
            engine.store.as_ref(),
            "governance",
            &policy_key(project, &text(data, "policy_id")?),
        )?;
        let current: ImprovementPolicy = restored(engine, &policy)?.decode()?;
        let target = current
            .platform
            .as_ref()
            .ok_or_else(|| err("permission_denied", "委托不允许源码交付"))?;
        let binding = target.binding(engine, project)?;
        require(
            request.r#type == REQUEST
                && request.scope == Scope::project(project)
                && data["status"] == "delivering"
                && data["delivery_execution_id"].is_null()
                && data["delivery_work"]["id"] == work
                && data["delivery_work"]["project"] == project
                && current.enabled
                && !current.matching.expired(now())
                && data["policy_revision"] == policy.revision
                && data["policy"] == json!(current)
                && link["selection_ref"] == data["policy"]["selection_ref"]
                && link["baseline_ref"] == target.delivery_workflow_ref
                && link["request_id"] == proposal.request["request_id"]
                && link["request_digest"] == proposal.request["request_digest"]
                && link["instance_id"] == proposal.instance
                && link["controller_id"] == proposal.controller.resource.id
                && json!(proposal.domain) == json!(binding),
            "规划已失效或不属于原改进交付授权",
        )?;
        commit.witness([version(&selected), version(&policy)])?;
        Ok(Self {
            selected,
            request,
            policy,
            workflow_ref: target.delivery_workflow_ref.clone(),
            run: ImprovementRun::Delivery,
        })
    }
}

// A pre-reservation planner used to be absent from the ledger. Archived
// requests are immutable. After the operator rechecks the exact handover,
// admit at most one notification, never another proposal or delivery.
fn missing_planner_turns(data: &Value, role: &str) -> Result<Vec<Id>> {
    let plan = &data["delivery_planning"];
    let receipt = &data["delivery_receipt"];
    let root = text(plan, "instance_id")?;
    let entry = data["allocations"]
        .as_array()
        .and_then(|a| a.last())
        .ok_or_else(|| err("blocked", "缺少交付预留"))?;
    require(
        data["asset"] == "platform"
            && data["status"] == "blocked"
            && data["reason_code"] == "invalid_evidence"
            && data["outcome"] == "delivered"
            && data["feedback_execution_id"].is_null()
            && data["feedback_output"].is_null()
            && data["policy"]["budget"].is_null()
            && data["policy"]["platform"]["release"].is_null()
            && data["delivery_execution_id"] == root
            && entry["root_instance_id"] == root
            && entry["phase"] == ImprovementRun::Delivery.field()
            && entry["state"] == "needs_reconciliation"
            && entry["outcome"] == "completed"
            && receipt["planning"] == *plan
            && receipt["work"] == data["delivery_work"]
            && receipt["delivery"]["output_id"].is_string()
            && receipt["result"].is_object(),
        "仅允许核对已交付且尚未反馈的无预算旧规划",
    )?;
    let reserved = entry["turns"]
        .as_array()
        .ok_or_else(|| err("blocked", "缺少预留轮次"))?;
    let observed = entry["observations"]
        .as_array()
        .ok_or_else(|| err("blocked", "缺少交付观测"))?;
    let start = entry["reserved_at"]
        .as_u64()
        .ok_or_else(|| err("blocked", "缺少预留时间"))?;
    let mut ids = BTreeSet::new();
    let mut planners = vec![];
    for turn in observed {
        let id = text(turn, "turn_id")?;
        require(ids.insert(id.clone()), "观测轮次重复")?;
        if !reserved.contains(&turn["turn_id"]) {
            require(
                turn["role_ref"] == role && turn["started_at"].as_u64().is_some_and(|t| t <= start),
                "差异包含交付开始后的轮次或其他角色",
            )?;
            planners.push(id);
        }
    }
    require(
        !planners.is_empty() && ids.len() == planners.len() + reserved.len(),
        "预留与观测不能逐一对应",
    )?;
    Ok(planners)
}

impl Engine {
    pub(super) fn reconcile_feedback(
        &self,
        original: &ConfigurationRecord,
        revision: u64,
        policy: &ResourceSnapshot,
        context: &str,
        reads: &mut Vec<ResourceVersion>,
        changes: &mut Vec<ResourceChange>,
    ) -> Result<Id> {
        let d = &original.data;
        let project = original
            .scope
            .project_id()
            .ok_or_else(|| err("blocked", "缺少项目"))?;
        require(
            original.revision == revision
                && d["policy_revision"] == policy.revision
                && original.r#type == REQUEST
                && self.store.project_id().as_deref() == Some(project),
            "原交付版本或项目已变化",
        )?;
        let controller = text(&d["delivery_planning"], "controller_id")?;
        let row = one(self.store.as_ref(), "governance", &controller)?;
        let manager = restored(self, &row)?;
        require(
            manager.r#type == "workflow_controller"
                && manager.scope == original.scope
                && manager.data["status"] == "closed"
                && manager.data["root_instance_id"] == d["delivery_execution_id"],
            "原主管尚未完成",
        )?;
        let missing = missing_planner_turns(d, &text(&manager.data, "role_ref")?)?;
        let id = format!(
            "{REQUEST}:{}",
            configuration_hash(&("delivery-feedback/v1", &original.id))
        );
        let previous = one(self.store.as_ref(), "governance", &id)?;
        if previous.value.is_some() {
            let prior = restored(self, &previous)?;
            require(
                prior.data["origin"]["request_id"] == original.id
                    && prior.data["origin"]["revision"] == revision,
                "补发与原交付不符",
            )?;
            return Ok(id);
        }
        let catalog = self.store.configuration_snapshot()?;
        require(
            d["policy"]["selection_ref"] == adoption::current(&catalog.state, project)?.id,
            "原交付配置已变更",
        )?;
        reads.extend([
            version(policy),
            version(&previous),
            ResourceVersion {
                resource: ResourceKey::new("catalog_clock", "configuration"),
                revision: catalog.revision,
            },
        ]);
        // The old ledger is evidence, not a fresh allowance. Recheck every
        // omitted turn against its immutable session and the final usage view.
        let mut params = json!({"view":"usage","project_id":project,
            "root_instance_id":d["delivery_execution_id"],"limit":100});
        let mut turns = vec![];
        let totals = loop {
            let page = self.store.conversation_query("query.sessions", &params)?;
            turns.extend(
                page["turns"]
                    .as_array()
                    .ok_or_else(|| err("blocked", "缺少原始用量"))?
                    .iter()
                    .cloned(),
            );
            if page["next_cursor"].is_null() {
                break page["scope_totals"].clone();
            }
            params["cursor"] = page["next_cursor"].clone();
        };
        let entry = d["allocations"]
            .as_array()
            .and_then(|v| v.last())
            .expect("validated");
        let observed = entry["observations"].as_array().expect("validated");
        require(
            observed.len() == turns.len()
                && observed.iter().all(|o| {
                    turns.iter().any(|t| {
                        t["turn_id"] == o["turn_id"]
                            && t["started"] == o["started_at"]
                            && t["finished"].is_u64()
                    })
                }),
            "原交付用量尚未核清",
        )?;
        for turn in turns
            .iter()
            .filter(|t| missing.iter().any(|id| t["turn_id"] == *id))
        {
            let source = one(
                self.store.as_ref(),
                "governance",
                &format!("formal-session-source:{}", text(turn, "session_id")?),
            )?;
            let bound = restored(self, &source)?;
            require(
                bound.immutable
                    && bound.r#type == "controller_session"
                    && bound.scope == original.scope
                    && bound.data["controller_id"] == controller,
                "缺少原规划会话绑定",
            )?;
        }
        let mut data = json!({"origin":{"kind":"delivery_feedback","request_id":original.id,"revision":revision,
            "command_context":context,"planner_turns":missing,"usage":totals},
            "rounds":[],"outcome":"delivered"});
        for key in [
            "source_id",
            "cause_id",
            "policy",
            "policy_ref",
            "granted_policy_revision",
            "verification_digest",
            "asset_key",
            "delivery_receipt",
        ] {
            data[key] = d[key].clone();
        }
        let state =
            ImprovementRequest::deserialize(d).map_err(|e| err("storage", e.to_string()))?;
        driving::project_state(
            &mut data,
            &ImprovementRequest {
                status: ImprovementStatus::Notifying,
                reason_code: None,
                ..state
            },
        );
        let mut notification = record(
            REQUEST,
            project.into(),
            original.scope.clone(),
            "原交付反馈".into(),
            1,
            None,
            data,
            false,
        );
        notification.id = id.clone();
        changes.push(ResourceChange {
            resource: previous.resource,
            value: self.store.encode_runtime_record(&notification)?,
        });
        Ok(id)
    }
}

#[cfg(test)]
#[test]
fn feedback_recovery_excludes_releases_budgeted_or_unexplained_turns() {
    let plan = json!({"instance_id":"root","controller_id":"manager"});
    let d = json!({"asset":"platform","status":"blocked","reason_code":"invalid_evidence","outcome":"delivered",
        "delivery_execution_id":"root","delivery_planning":plan,"delivery_work":{"id":"work"},
        "delivery_receipt":{"planning":plan,"delivery":{"output_id":"out"},"result":{},"work":{"id":"work"}},
        "allocations":[{"root_instance_id":"root","phase":"delivery_execution_id","state":"needs_reconciliation",
            "outcome":"completed","reserved_at":10,"turns":["dev"],"observations":[
                {"turn_id":"manager-1","role_ref":"planner","started_at":1},
                {"turn_id":"dev","role_ref":"implementer","started_at":20}]}]});
    assert_eq!(missing_planner_turns(&d, "planner").unwrap(), ["manager-1"]);
    for (field, value) in [
        ("feedback_execution_id", json!("sent")),
        ("status", json!("finished")),
        ("outcome", json!("rejected")),
        ("policy", json!({"budget":{"max_runs":4}})),
        ("policy", json!({"platform":{"release":{}}})),
        ("delivery_execution_id", json!("other")),
    ] {
        let mut altered = d.clone();
        altered[field] = value;
        assert!(missing_planner_turns(&altered, "planner").is_err());
    }
    for (path, value) in [
        ("/allocations/0/observations/0/started_at", json!(11)),
        ("/allocations/0/observations/0/role_ref", json!("developer")),
        ("/allocations/0/observations/1/turn_id", json!("manager-1")),
        ("/allocations/0/turns", json!(["dev", "missing"])),
        ("/delivery_receipt/planning/instance_id", json!("other")),
    ] {
        let mut altered = d.clone();
        *altered.pointer_mut(path).unwrap() = value;
        assert!(missing_planner_turns(&altered, "planner").is_err());
    }
}
