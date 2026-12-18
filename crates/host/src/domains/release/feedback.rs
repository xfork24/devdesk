//! Route a released workbook to the intake that actually delivered it. The
//! browser cannot nominate a different source project, actor, agent or file.
use super::*;

pub(super) fn register(source: &Engine, target: &Engine, job: &Value) -> Result<()> {
    let digest = text(&job["candidate"]["manifest"], "plan_digest")?;
    require(is_digest(digest), "发布规则摘要无效")?;
    let key = format!("origin:{digest}");
    let origin = json!({"project":source.store.project_id(),"root":job["root"],"release_id":job["release_id"]});
    let previous = target.store.extension_state_get(NS, &key)?;
    if previous.as_ref().is_some_and(|r| r.value == origin) {
        return Ok(());
    }
    // The write occurs under the pilot's release gate. A concurrent reader
    // must independently see the matching handed_over record at the source.
    target.store.extension_state_put(
        NS,
        &key,
        Some(previous.map_or(0, |r| r.revision)),
        &origin,
    )?;
    Ok(())
}

fn analyst(intake: &WorkflowHeaderFacts) -> Result<&str> {
    let h1 = intake
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.tags.iter().any(|t| t == "required-decision:requirements"))
        .ok_or_else(|| err("not_found", "没有原需求签署步骤"))?;
    intake
        .instance
        .steps
        .iter()
        .find(|s| s.step == h1.key && s.status == StepExecutionStatus::Completed)
        .and_then(|s| s.agent_revision_id.as_deref())
        .ok_or_else(|| {
            err(
                "not_found",
                "原需求步骤没有可联系的分析师，请从原项目选择团队成员",
            )
        })
}

/// Validate the immutable delivery and its signed provenance in both
/// projects. A material digest without a successful submission is insufficient.
struct Intake {
    source: Arc<Engine>,
    epoch: u64,
    link: Value,
    original: Value,
    details: Value,
    day: String,
    agent: Option<String>,
}

/// A feedback draft has its own descriptive title. Resolve its deployment
/// target from the frozen intake and the original delivered workbook. Never
/// use the editable draft title as authority to switch pilot projects.
pub(super) fn revision_target(
    workspace: &Workspace,
    engine: &Engine,
    run: &str,
    domain: &str,
) -> Result<Option<(String, String)>> {
    let intake = WorkflowHeaderFacts::read(engine, run)?;
    let previous = intake
        .instance
        .inputs
        .get("request")
        .and_then(|brief| brief["previous"].as_str())
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    let Some(link) = previous.filter(|v| {
        matches!(v["category"].as_str(), Some("rule" | "defect")) && v.get("release_id").is_some()
    }) else {
        return Ok(None);
    };
    let release = text(&link, "release_id")?;
    require(is_digest(release), "关联发布编号无效")?;
    let job = engine
        .store
        .extension_state_get(NS, &format!("job:{release}"))?
        .ok_or_else(|| err("not_found", "找不到本项目的原交接记录"))?
        .value;
    let project = text(&job, "project")?;
    require(
        job["state"] == "handed_over"
            && job["root"] == link["root"]
            && job["candidate"]["domain"] == domain
            && link["project"] == project,
        "关联修订与原交接目标不符",
    )?;
    workspace.require_listed_project(project)?;
    let target = workspace.project_engine(Some(project))?;
    let original = Intake::load(
        workspace,
        &target,
        project,
        text(&link, "workbook")?,
        text(&link, "sha256")?,
        text(&link, "category")?,
    )?;
    require(
        original.details == link && original.source.store.project_id() == engine.store.project_id(),
        "关联修订与原成品来源不符",
    )?;
    Ok(Some((
        project.to_owned(),
        target.store.project_metadata()?.title,
    )))
}

impl Intake {
    fn load(
        workspace: &Workspace,
        target: &Engine,
        project: &str,
        workbook: &str,
        sha: &str,
        category: &str,
    ) -> Result<Self> {
        let output = target.read_domain_entity(workbook)?;
        let data = &output["data"];
        let digest = text(data, "plan_digest")?;
        require(
            is_digest(digest)
                && data["verified"] == true
                && data["sha256"] == sha
                && data["output"]["sha256"] == sha
                && data["output"]["project_id"] == project,
            "请选择已核验且摘要一致的原成品",
        )?;
        let execution = text(&output["origin"], "root_id")?;
        let report = WorkflowHeaderFacts::read(target, execution)?;
        let link = target
            .store
            .extension_state_get(NS, &format!("origin:{digest}"))?
            .ok_or_else(|| err("not_found", "该规则尚无可回溯的交接，请先核对原接入项目"))?
            .value;
        let source_id = text(&link, "project")?;
        require(source_id != project, "原接入项目与试点项目不得相同")?;
        workspace.require_listed_project(source_id)?;
        let packages = workspace.domain_packages()?;
        let (_, epoch) = packages
            .project_binding(source_id)?
            .ok_or_else(|| err("domain_inactive", "原接入项目未启用"))?;
        let source = workspace.project_engine(Some(source_id))?;
        let job = source
            .store
            .extension_state_get(NS, &format!("job:{}", text(&link, "release_id")?))?
            .ok_or_else(|| err("not_found", "原接入项目不存在该次发布"))?
            .value;
        require(
            job["state"] == "handed_over"
                && job["root"] == link["root"]
                && job["project"] == project
                && job["candidate"]["manifest"]["plan_digest"] == digest
                && report.instance.status == StepExecutionStatus::Completed
                && report.instance.workflow_ref == job["configuration"]["workflow_ref"]
                && json!(report.instance.plan.standard_ref) == job["configuration"]["standard_ref"]
                && report.instance.owner_id == output["origin"]["owner_id"],
            "原交接尚未完成或成品执行与原签署不符",
        )?;
        let intake = WorkflowHeaderFacts::read(&source, text(&job, "root")?)?;
        let original = source.read_domain_entity(&intake.instance.owner_id)?;
        let details = json!({
            "root":job["root"],"source_matter":original["id"],"release_id":job["release_id"],
            "project":project,"batch":report.instance.owner_id,"execution":execution,"workbook":workbook,
            "sha256":sha,"archive_sha256":job["installed_digest"],"plan_digest":digest,"category":category,
            "standard_ref":report.instance.plan.standard_ref
        });
        let day = text(data, "day")?.to_owned();
        let agent = if category == "method" {
            Some(analyst(&intake)?.to_owned())
        } else {
            None
        };
        Ok(Self {
            source,
            epoch,
            link,
            original,
            details,
            day,
            agent,
        })
    }

    // Human feedback begins a discussion. A subsequent improvement must
    // cite admissible role experience and follow the ordinary RSI policy.
    fn discuss(
        &self,
        workspace: &Workspace,
        origin: workspace::RequestOrigin<'_>,
        id: &str,
        agent: &str,
        revision: &Value,
        description: &str,
    ) -> Result<Value> {
        let source_id = text(&self.link, "project")?;
        let session=workspace.dispatch_http_rpc("session.open",json!({
            "project_id":source_id, "domain_epoch":self.epoch,
            "command_id":format!("feedback-open-{id}"),"expected_revision":revision,
            "target":source_id,"payload":{"agent":agent,"force_new":true,"work_type":"discussion"}
        }),origin)?.value;
        let sid = text(&session, "id")?;
        let input = format!(
            "请讨论如何改进需求分析方法。保留现行规则与人审，不执行变更。\n来源 {}\n用户反馈\n{description}",
            self.details
        );
        let turn=workspace.dispatch_http_rpc("conversation.send",json!({
            "project_id":source_id, "domain_epoch":self.epoch,
            "command_id":format!("feedback-send-{id}"),"expected_revision":session["revision"],
            "target":sid,"payload":{"client_message_id":id,"input":input}
        }),origin)?.value;
        Ok(
            json!({"state":"discussion","source_project":source_id,"session_id":sid,"turn_id":turn["id"],"category":"method"}),
        )
    }

    fn draft(
        &self,
        app: &App,
        origin: workspace::RequestOrigin<'_>,
        id: &str,
        label: &str,
        description: &str,
    ) -> Result<Value> {
        let source_id = text(&self.link, "project")?;
        let matter = uuid::Uuid::parse_str(&id[..32])
            .map_err(storage)?
            .to_string();
        let request = format!(
            "{label}，请核对原接入决定与影响范围。请另行确认所需材料和变更，保留已交接历史。\n用户反馈\n{description}"
        );
        dispatch(
            app,
            "domain.entity.put",
            json!({
                "project_id":source_id,"epoch":self.epoch,
                "type_ref":self.original["type_ref"],"entity_id":matter,
                "command_id":format!("feedback-create-{id}"),"expected_revision":0,
                "data":{"title":format!("{label} · {}",self.day),"request":request,"day":self.day,
                    "previous":self.details.to_string(),"materials":[],"references":[],
                    "destination":self.original["data"]["destination"]}
            }),
            origin,
        )?;
        Ok(
            json!({"state":"draft","source_project":source_id,"matter":matter,"category":self.details["category"]}),
        )
    }
}

pub(crate) fn submit(
    app: &App,
    workspace: &Workspace,
    p: &Value,
    origin: workspace::RequestOrigin<'_>,
) -> Result<Value> {
    let project = text(p, "project_id")?;
    let context = origin.context(Some(project.into()))?;
    let operator = context
        .operator_identity()
        .filter(|o| o.grant.is_none())
        .ok_or_else(|| err("permission_denied", "反馈转交须由主工作台操作员确认"))?;
    let category = text(p, "category")?;
    let label = match category {
        "rule" => "规则修订",
        "defect" => "工具缺陷",
        "method" => "分析方法反馈",
        _ => return Err(err("invalid_params", "请明确反馈类别")),
    };
    let description = text(p, "description")?;
    let workbook = text(p, "workbook_id")?;
    let command = text(p, "command_id")?;
    require(
        description.chars().count() <= 2048
            && uuid::Uuid::parse_str(workbook).is_ok()
            && uuid::Uuid::parse_str(command).is_ok()
            && is_digest(text(p, "sha256")?),
        "反馈说明过长或标识无效",
    )?;
    let packages = workspace.domain_packages()?;
    let target = workspace.project_engine(Some(project))?;
    let key = format!("feedback:{}", configuration_hash(&command));
    let fingerprint = configuration_hash(&(
        project,
        workbook,
        &p["sha256"],
        category,
        description,
        &operator.subject_id,
    ));
    let epoch = p["domain_epoch"].as_u64();
    let action = |_| {
        packages.require_project_admission(project, false)?;
        let prior = target.store.extension_state_get(NS, &key)?;
        if let Some(row) = &prior {
            require(
                row.value["fingerprint"] == fingerprint,
                "同一反馈编号已用于其他操作",
            )?;
            if row.value["response"].is_object() {
                return Ok(row.value["response"].clone());
            }
        }

        let intake = Intake::load(
            workspace,
            &target,
            project,
            workbook,
            text(p, "sha256")?,
            category,
        )?;
        // Persist the command identity first. If delivery is interrupted,
        // both destination commands replay with the same IDs and revision.
        let request = if let Some(row) = prior {
            row
        } else {
            let pending = json!({
                "fingerprint":fingerprint,"source":intake.link,
                "source_revision":intake.source.store.project_metadata()?.revision,"created_at":now()
            });
            target
                .store
                .extension_state_put(NS, &key, Some(0), &pending)?
        };
        require(request.value["source"] == intake.link, "反馈原交接已变化")?;
        let id = configuration_hash(&(project, command));
        let response = if let Some(agent) = &intake.agent {
            intake.discuss(
                workspace,
                origin,
                &id,
                agent,
                &request.value["source_revision"],
                description,
            )?
        } else {
            intake.draft(app, origin, &id, label, description)?
        };
        let mut value = request.value;
        value["response"] = response.clone();
        target
            .store
            .extension_state_put(NS, &key, Some(request.revision), &value)?;
        Ok(response)
    };
    workspace.with_public_project(Some(project), epoch, action)
}
