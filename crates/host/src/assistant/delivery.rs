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
    require(
        path.symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 1_048_576),
        "交付记录必须是限长普通文件",
    )?;
    let bytes = fs::read(path).map_err(|_| err("storage", "无法读取交付记录"))?;
    serde_json::from_slice(&bytes).map_err(|_| err("storage", "交付记录损坏"))
}
fn publish(dir: &Path, name: &str, body: &Value) -> Result<()> {
    let write = || -> std::io::Result<()> {
        let temp = dir.join(format!(".{}", uuid::Uuid::new_v4()));
        let mut f = fs::File::create_new(&temp)?;
        f.write_all(body.to_string().as_bytes())?;
        f.sync_all()?;
        let claim = fs::hard_link(&temp, dir.join(name));
        fs::remove_file(temp)?;
        claim?;
        fs::File::open(dir)?.sync_all()
    };
    write().map_err(|_| err("storage", "交付记录写入未确认，请先核对原操作"))
}

fn active_grant(dir: &Path, subject: &str) -> Result<Option<Value>> {
    let path = dir.join("authority.json");
    if !path.exists() {
        return Ok(None);
    }
    require(
        dir.is_absolute() && dir.canonicalize().as_deref().ok() == Some(dir) && !path.is_symlink(),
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
    require(
        g.get("drafts_only").is_none_or(|scope| scope == true),
        "无效的草稿授权范围",
    )?;
    Ok(Some(g))
}

fn entries(app: &App, subject: &str) -> Result<Vec<Value>> {
    let Some(dir) = queue() else {
        return Ok(vec![]);
    };
    let Some(g) = active_grant(&dir, subject)? else {
        return Ok(vec![]);
    };
    let Some(mut row) = drafts::describe(app, &g)? else {
        return Ok(vec![]);
    };
    require(
        row["epoch"] == g["epoch"],
        "领域包代次已变化，请核对项目绑定的包版本",
    )?;
    let mut draft = row.clone();
    draft["expires"] = g["expires"].clone();
    draft["title"] = json!(format!("{} · 仅登记草稿", string(&row, "title")?));
    if g["drafts_only"] == true {
        return Ok(vec![draft]);
    }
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
            && json!(meta.workspace_definition) == g["destination"],
        "项目运行方式或交付目标已变化",
    )?;
    require(
        actual["id"] == string(&g, "configuration")?
            && actual["data"]["standard_ref"] == string(&g, "standard")?
            && actual["data"]["workflow_ref"] == string(&g, "workflow")?
            && hash(&actual["data"]) == string(&g, "settings_digest")?,
        "项目执行配置或测试已变化，请重新登记授权",
    )?;
    row["reference"] = json!("work:delivery");
    row["route"] = json!("delivery");
    row["title"] = json!("DevDesk 正式研发与受控部署");
    row["contract"] = json!(
        "input 仅含 title 和 initial_requirement 两个非空字符串。按项目已保存的配置创建一项正式工作并立即启动。写明验收条件、原需求及适用的修改建议。遵守本次授权的测试范围。不代为批准、合入或发布。按原操作号跟进。交付时据实列出改动原因、设计和实现、提交文件、针对性验收与结果、未完成的检查（包括全量测试）及待人工处理事项。"
    );
    row["authority"] = json!({"project":project,"configuration":g["configuration"],"standard":g["standard"],"workflow":g["workflow"],"destination":g["destination"],"mode":actual["data"]["orchestration"]["mode"],"target":g["target"],"expires":g["expires"]});
    Ok(vec![draft, row])
}
pub(super) fn register(app: &App, subject: &str, rows: &mut Vec<Value>) {
    match entries(app, subject) {
        Ok(authorized) => rows.extend(authorized),
        Err(e) => rows.push(json!({"reference":"work:delivery","layer":"L1","title":"正式研发未就绪","route":"inspect_only","description":e.message})),
    }
}
pub(super) fn prepare(app: &App, r: &Value, v: &mut Value) -> Result<()> {
    let data = &v["args"]["input"];
    let expires = if r["route"] == "drafts" {
        require(
            data.as_object()
                .is_some_and(|d| d.len() == 1 && d.contains_key("items")),
            "草稿只接受 items",
        )?;
        let items = data["items"].clone();
        drafts::plan(app, r, v, &items)?;
        &r["expires"]
    } else {
        let items = json!([data]);
        drafts::plan(app, r, v, &items)?;
        v["release"] = r["authority"].clone();
        &r["authority"]["expires"]
    };
    v["expires"] = json!(
        v["expires"]
            .as_u64()
            .unwrap_or_default()
            .min(expires.as_u64().unwrap_or_default())
    );
    Ok(())
}
pub(super) fn execute(app: &App, c: &CapabilityCall<'_>, r: &Value, v: &Value) -> Result<Value> {
    let dir = queue().ok_or_else(|| err("blocked", "正式交付未启用"))?;
    let id = string(v, "id")?;
    let cur = entries(app, c.operator)?;
    require(
        cur.contains(r) && !app.workspace()?.draining(),
        "项目授权已变化或正在排空",
    )?;
    if r["route"] == "drafts" {
        return drafts::create(app, c.operator, v);
    }
    let item = &v["drafts"][0];
    let principal = app.sessions.operator_for_discussion(c.operator)?;
    let origin = RequestOrigin::Operator(principal);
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
pub(super) fn observe(app: &App, c: &CapabilityCall<'_>, v: &Value, out: &mut Value) -> Result<()> {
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
            && request["project"] == v["release"]["project"]
            && request["configuration"] == v["release"]["configuration"]
            && request["session"] == c.session.id
            && request["operator"] == c.operator
            && request["turn"] == v["claimed_by"]
            && request["target"] == v["release"]["target"]
            && request["requirement_digest"] == hash(&v["drafts"][0]["data"])
            && (v["result"].is_null() || v["result"] == request),
        "交付与原操作不符",
    )?;
    if file.exists() {
        let mut intent = read(&dir.join(format!("{id}.intent")))?;
        intent["execution"] = request["execution"].clone();
        require(intent == request, "交付记录与原始受理意图不符")?;
    }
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
    let driver = engine.store.workflow_driver_summary(&summary.record.id)?;
    out["workflow"]["waiting"] = json!(driver.waiting);
    out["workflow"]["waiting_more"] = json!(driver.waiting_more);
    out["workflow"]["approval_pending"] =
        json!(driver.workflow_approval_pending || driver.runtime_approval_pending);
    out["workflow"]["question_pending"] = json!(driver.runtime_question_pending);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_and_delivery_grants_require_a_current_operator_and_private_queue() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let file = dir.join("authority.json");
        assert!(active_grant(&dir, "alice").unwrap().is_none());
        let mut g = json!({"operator":"alice","expires":now()+60_000});
        for scope in [None, Some(true), Some(false)] {
            if let Some(value) = scope {
                g["drafts_only"] = json!(value);
            }
            fs::write(&file, g.to_string()).unwrap();
            assert!(active_grant(&dir, "bob").unwrap().is_none());
            if scope == Some(false) {
                assert!(active_grant(&dir, "alice").is_err());
            } else {
                assert_eq!(active_grant(&dir, "alice").unwrap().as_ref(), Some(&g));
            }
        }
        g["drafts_only"] = json!(true);
        g["expires"] = json!(now());
        fs::write(file, g.to_string()).unwrap();
        assert!(active_grant(&dir, "alice").unwrap().is_none());
    }

    #[test]
    fn competing_delivery_claims_preserve_the_original_intent() {
        let dir = tempfile::tempdir().unwrap();
        let original = json!({"operation": "a", "target": 42});
        publish(dir.path(), "claim.intent", &original).unwrap();
        assert!(publish(dir.path(), "claim.intent", &json!({"operation": "b"})).is_err());
        let file = dir.path().join("claim.intent");
        assert_eq!(read(&file).unwrap(), original);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            let alias = dir.path().join("alias");
            std::os::unix::fs::symlink(file, &alias).unwrap();
            assert!(read(&alias).is_err());
        }
    }

    #[test]
    fn delivery_preview_and_receipt_share_the_frozen_project() {
        let mut entry = json!({"id":"op","route":"delivery","args":{"reference":"work:delivery"},
            "drafts":[{"project_id":"p"}],"status":"awaiting_approval","release":{"project":"p"}});
        let review = receipt(&entry);
        assert_eq!(review["project_id"], "p");
        assert_eq!(review["release"], entry["release"]);
        entry["status"] = json!("accepted");
        let saved = receipt(&entry);
        assert_eq!(saved["project_id"], "p");
        assert!(saved.get("instructions").is_none());
    }
}
