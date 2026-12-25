//! Start saved domain work. Only an independently operated publisher may adopt the result.
use super::*;
use crate::workspace::RequestOrigin;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

fn queue() -> Option<PathBuf> {
    std::env::var_os("DEVDESK_ASSISTANT_DELIVERY").map(PathBuf::from)
}
fn read(path: &Path) -> Result<Value> {
    let bytes = fs::read(path).map_err(|_| err("storage", "无法读取交付记录"))?;
    serde_json::from_slice(&bytes).map_err(|_| err("storage", "交付记录损坏"))
}
fn publish(dir: &Path, name: &str, body: &Value) -> Result<()> {
    let write = || -> std::io::Result<()> {
        let temp = dir.join(format!(".{}", uuid::Uuid::new_v4()));
        let mut f = fs::File::create_new(&temp)?;
        f.write_all(body.to_string().as_bytes())?;
        f.sync_all()?;
        fs::hard_link(&temp, dir.join(name))?;
        fs::remove_file(temp)?;
        fs::File::open(dir)?.sync_all()
    };
    write().map_err(|_| err("storage", "交付记录写入未确认，请先核对原操作"))
}

fn row(app: &App, subject: &str) -> Result<Option<Value>> {
    let Some(dir) = queue() else { return Ok(None) };
    let path = dir.join("authority.json");
    if !path.exists() {
        return Ok(None);
    }
    require(
        dir.is_absolute() && dir.canonicalize().ok().as_ref() == Some(&dir) && !path.is_symlink(),
        "授权目录无效",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        require(
            dir.metadata()
                .is_ok_and(|m| m.permissions().mode() & 0o077 == 0),
            "需要私有交付目录",
        )?;
    }
    let g = read(&path)?;
    if g["operator"] != subject || g["expires"].as_u64().unwrap_or_default() <= now() {
        return Ok(None);
    }
    let Some(mut row) = drafts::describe(app, &g)? else {
        return Ok(None);
    };
    let w = app.workspace()?;
    let project = string(&g, "project")?;
    let engine = w.project_engine(Some(project))?;
    let meta = engine.store.project_metadata()?;
    let principal = app.sessions.operator_for_discussion(subject)?;
    let cfg = w
        .dispatch_http_rpc(
            "query.project_configuration",
            json!({"domain_epoch":row["epoch"],"project_id":project}),
            RequestOrigin::Operator(principal),
        )?
        .value;
    let actual = &cfg["configuration"];
    require(
        meta.execution_mode == "live"
            && meta.workspace_definition.is_some()
            && json!(meta.workspace_definition) == g["destination"]
            && row["epoch"] == g["epoch"]
            && actual["id"] == string(&g, "configuration")?
            && actual["data"]["standard_ref"] == string(&g, "standard")?
            && actual["data"]["workflow_ref"] == string(&g, "workflow")?
            && hash(&actual["data"]) == string(&g, "settings_digest")?,
        "项目、执行配置、测试或交付目标已变化",
    )?;
    row["reference"] = json!("work:delivery");
    row["route"] = json!("delivery");
    row["title"] = json!("DevDesk 正式研发与受控部署");
    row["contract"] = json!(
        "input 仅含 title 和 initial_requirement 两个非空字符串。按项目已保存的配置创建一项正式工作并立即启动。写明验收条件、原需求及适用的修改建议。不代为批准、合入或发布。按原操作号跟进。"
    );
    row["authority"] = json!({"project":project,"configuration":g["configuration"],"standard":g["standard"],"workflow":g["workflow"],"destination":g["destination"],"mode":actual["data"]["orchestration"]["mode"],"target":g["target"],"expires":g["expires"]});
    Ok(Some(row))
}
pub(super) fn register(app: &App, subject: &str, rows: &mut Vec<Value>) {
    match row(app,subject){
        Ok(Some(r))=>rows.push(r),
        Ok(None)=>(),
        Err(e)=>rows.push(json!({"reference":"work:delivery","layer":"L1","title":"正式研发未就绪","route":"inspect_only","description":e.message})),
    }
}
pub(super) fn prepare(app: &App, r: &Value, v: &mut Value) -> Result<()> {
    let data = v["args"]["input"].clone();
    drafts::plan(app, r, v, &json!([data]))?;
    v["release"] = r["authority"].clone();
    v["expires"] = json!(
        v["expires"]
            .as_u64()
            .unwrap_or_default()
            .min(r["authority"]["expires"].as_u64().unwrap_or_default())
    );
    Ok(())
}
pub(super) fn execute(app: &App, c: &CapabilityCall<'_>, r: &Value, v: &Value) -> Result<Value> {
    let dir = queue().ok_or_else(|| err("blocked", "正式交付未启用"))?;
    let id = string(v, "id")?;
    let item = &v["drafts"][0];
    let principal = app.sessions.operator_for_discussion(c.operator)?;
    let origin = RequestOrigin::Operator(principal);
    let cur = row(app, c.operator)?;
    require(
        cur.as_ref() == Some(r) && !app.workspace()?.draining(),
        "项目授权已变化或正在排空",
    )?;
    let mut req = json!({"id":id,"authority":r["revision"],"project":r["project"],"epoch":r["epoch"],"configuration":r["authority"]["configuration"],"entity":item["entity_id"],"session":c.session.id,"turn":c.turn,"operator":c.operator,"target":r["authority"]["target"],"requirement_digest":hash(&item["data"])});
    publish(&dir, &format!("{id}.intent"), &req)?;
    let entity = crate::domains::dispatch(app, "domain.entity.put", item.clone(), origin)?;
    require(
        entity["id"] == item["entity_id"] && entity["revision"] == 1,
        "创建工作时发生冲突",
    )?;
    let command = json!({"project_id":r["project"],"epoch":r["epoch"],"entity_id":entity["id"],"expected_revision":entity["revision"],"command_id":format!("start-{id}"),"inputs":{},"work_configuration_ref":req["configuration"]});
    let launch = crate::domains::dispatch(app, "domain.workflow.start", command, origin)?;
    require(
        launch["owner_id"] == entity["id"]
            && launch["project_id"] == r["project"]
            && launch["execution_id"].is_string(),
        "正式启动回执不匹配",
    )?;
    req["execution"] = launch["execution_id"].clone();
    publish(&dir, &format!("{id}.request"), &req)?;
    Ok(req)
}
pub(super) fn observe(app: &App, v: &Value, out: &mut Value) -> Result<()> {
    let id = string(v, "id")?;
    let Some(dir) = queue() else { return Ok(()) };
    let file = dir.join(format!("{id}.request"));
    let request = if file.exists() {
        read(&file)?
    } else {
        v["result"].clone()
    };
    if request["execution"].is_null() {
        out["entity_id"] = v["drafts"][0]["entity_id"].clone();
        return Ok(());
    }
    require(
        request["id"] == id
            && request["entity"] == v["drafts"][0]["entity_id"]
            && request["project"] == v["release"]["project"],
        "交付与原操作不符",
    )?;
    let engine = app
        .workspace()?
        .project_engine(Some(string(&request, "project")?))?;
    let summary = engine
        .store
        .workflow_management_summary(string(&request, "execution")?, 0)?;
    require(
        summary.record.data.owner_id == request["entity"],
        "工作归属变化",
    )?;
    out["workflow"] = json!({"id":summary.record.id,"status":summary.record.data.status,"paused":summary.record.data.paused,"children":summary.children,"delivery":summary.delivery});
    let status = dir.join(format!("{id}.status"));
    if status.exists() {
        let record = read(&status)?;
        require(
            record["id"] == id && record["execution"] == request["execution"],
            "发布回执不符",
        )?;
        out["deployment"] = record;
    }
    Ok(())
}
