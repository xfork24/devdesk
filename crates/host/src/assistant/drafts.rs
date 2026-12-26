//! Only the pre-approved, project-bound draft type may receive a new item.
//! This grants no authority to sign, to overwrite a draft or to start a workflow.
use super::*;
use uuid::Uuid;

pub(super) fn describe(app: &App, grant: &Value) -> Result<Option<Value>> {
    let Some(target) = grant.get("drafts") else {
        return Ok(None);
    };
    let project = string(grant, "project")?;
    let reference = string(target, "type_ref")?;
    let w = app.workspace()?;
    let packages = w.domain_packages()?;
    let Some((domain, epoch)) = packages.project_binding(project)? else {
        return Ok(None);
    };
    let Some(def) = packages.entity_type(project, reference)? else {
        return Ok(None);
    };
    if def.package_digest != target["digest"] {
        return Ok(None);
    }
    Ok(Some(json!({
      "reference":"work:drafts","route":"drafts","layer":"L1","domain":domain,
      "title":target["title"],"project":project,"type_ref":reference,
      "epoch":epoch,"package":def.package_digest,"revision":hash(grant),
      "contract":"input.items 为按依赖顺序排列的 1 至 8 个对象，每项只有 title 和 initial_requirement。按顺序建立前置关联。针对单项服务需求，同一层的职责放在同一项中。L1 以前置的可复用操作为交付目标，不扩大为通用模型平台。L2 把领域包、服务、业务规则和验收写在同一项中。禁止增加未要求的功能或媒介。只登记草稿，不启动工作或批准部署。",
    })))
}

pub(super) fn plan(app: &App, r: &Value, v: &mut Value, items: &Value) -> Result<()> {
    let list = items
        .as_array()
        .filter(|a| (1..=8).contains(&a.len()))
        .ok_or_else(|| err("invalid_params", "需要 1 到 8 个工作条目"))?;
    let project = string(r, "project")?;
    let reference = string(r, "type_ref")?;
    let epoch = r["epoch"]
        .as_u64()
        .ok_or_else(|| err("stale", "项目版本缺失"))?;
    let w = app.workspace()?;
    let packages = w.domain_packages()?;
    let mut plans = vec![];
    let mut previous = None;
    for (index, data) in list.iter().enumerate() {
        require(
            data.as_object().is_some_and(|o| o.len() == 2)
                && string(data, "title")?.len() <= 600
                && string(data, "initial_requirement")?.len() <= 16000,
            "只能登记标题和原始需求",
        )?;
        packages.validate_entity(project, epoch, (reference, data), |digest, _, _, _, _| {
            require(digest == r["package"], "项目已换版")?;
            Ok(Value::Null)
        })?;
        let key = format!("{}-{index}", string(v, "id")?);
        let id = Uuid::new_v5(&Uuid::NAMESPACE_OID, key.as_bytes()).to_string();
        let relations = previous.map_or(json!({}), |p: String| json!({"predecessor":[p]}));
        plans.push(json!({"command_id":key,"entity_id":id,"project_id":project,"epoch":epoch,"type_ref":reference,"expected_revision":0,"data":data,"relations":relations}));
        previous = Some(id);
    }
    v["drafts"] = json!(plans);
    v["status"] = json!("awaiting_approval");
    Ok(())
}
pub(super) fn create(app: &App, operator: &str, v: &Value) -> Result<Value> {
    let principal = app.sessions.operator_for_discussion(operator)?;
    let origin = crate::workspace::RequestOrigin::Operator(principal);
    let mut receipts = vec![];
    for item in catalog::items(&v["drafts"]) {
        let saved = crate::domains::dispatch(app, "domain.entity.put", item.clone(), origin)?;
        require(
            saved["id"] == item["entity_id"] && saved["revision"] == 1,
            "创建草稿时发生冲突",
        )?;
        receipts.push(json!({"entity_id":item["entity_id"],"project_id":item["project_id"],"title":item["data"]["title"],"relations":item["relations"]}));
    }
    Ok(json!({"drafts":receipts,"workflow_started":false}))
}
