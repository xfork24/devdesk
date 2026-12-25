//! The operator exports a bounded source snapshot. Only an external supervisor
//! can check out, build and promote it. No executable or path comes from chat.
use super::*;
use std::{fs, io::Write, path::PathBuf};

fn root() -> Option<PathBuf> {
    std::env::var_os("DEVDESK_ASSISTANT_PILOT").map(PathBuf::from)
}
fn read(path: PathBuf) -> Result<Value> {
    let bytes = fs::read(path).map_err(|_| err("unavailable", "无法读取发布交接记录"))?;
    serde_json::from_slice(&bytes).map_err(|_| err("invalid_params", "交接记录无效"))
}
fn grant(operator: &str) -> Result<Option<Value>> {
    let Some(dir) = root() else { return Ok(None) };
    let path = dir.join("grant.json");
    if !path.exists() {
        return Ok(None);
    }
    let g = read(path)?;
    if g["operator"] != operator || g["expires"].as_u64().unwrap_or_default() <= now() {
        return Ok(None);
    }
    require(
        matches!(g["recipe"].as_str(), Some("host" | "extension")) && g["sources"].is_object(),
        "无效试点配方",
    )?;
    Ok(Some(g))
}
pub(super) fn register(app: &App, rows: &mut Vec<Value>, operator: &str) -> Result<()> {
    if let Some(g) = grant(operator)? {
        if let Some(row) = drafts::describe(app, &g)? {
            rows.push(row);
        }
        if g["sources"].as_object().is_none_or(|s| s.is_empty()) {
            return Ok(());
        }
        for (name, title, input) in [
            (
                "source",
                "读取授权 DevDesk 源码快照",
                "传空对象 {}，返回可修改文件。",
            ),
            (
                "release",
                "修改 DevDesk 源码并申请试点部署",
                "input 传 path、before、after 三个字符串。将 path 中唯一出现的 before 替换为 after。只提交最小差异，提交之后须由外部评审并部署。",
            ),
        ] {
            rows.push(json!({"reference":format!("devdesk:{name}"),"title":title,"layer":"L1","route":name,"project":g["project"],"base":g["base"],"recipe":g["recipe"],"revision":hash(&g),"contract":input,"files":g["sources"].as_object().unwrap().keys().collect::<Vec<_>>() }));
        }
    }
    Ok(())
}
pub(super) fn status(v: &Value) -> Result<Value> {
    if let Some(dir) = root() {
        let path = dir.join(format!("{}.status", string(v, "id")?));
        if path.exists() {
            let r = read(path)?;
            require(r["id"] == v["id"], "发布回执不匹配")?;
            return Ok(r);
        }
    }
    Ok(json!({"status":"awaiting_dispatch"}))
}
fn checked(operator: &str, r: &Value) -> Result<Value> {
    let g = grant(operator)?.ok_or_else(|| err("permission_denied", "试点授权已撤销"))?;
    require(hash(&g) == r["revision"], "试点基线已变化")?;
    Ok(g)
}
fn review(g: &Value, input: &Value) -> Result<()> {
    require(
        input.as_object().is_some_and(|v| v.len() == 3),
        "只接受 path、before、after",
    )?;
    let file = string(&g["sources"], string(input, "path")?)?;
    let before = string(input, "before")?;
    let after = input["after"]
        .as_str()
        .ok_or_else(|| err("invalid_params", "需要替换文本"))?;
    require(
        before != after && before.len() + after.len() <= 16384 && file.matches(before).count() == 1,
        "修改必须精确匹配一处且不超过 16 KiB",
    )
}
pub(super) fn prepare(app: &App, operator: &str, r: &Value, v: &mut Value) -> Result<()> {
    let g = checked(operator, r)?;
    if r["route"] == "release" {
        review(&g, &v["args"]["input"])?;
        v["release"] = json!({"base":g["base"],"project":g["project"],"recipe":g["recipe"]});
        if g.get("drafts").is_some() {
            let target =
                drafts::describe(app, &g)?.ok_or_else(|| err("stale", "受托研发项目已换版"))?;
            let items = json!([{"title":format!("DevDesk · {}",string(&v["args"]["input"],"path")?),"initial_requirement":json!({"base":g["base"],"change":v["args"]["input"],"operation_id":v["id"]}).to_string()}]);
            drafts::plan(app, &target, v, &items)?;
        }
        v["status"] = json!("awaiting_approval");
    }
    Ok(())
}
pub(super) fn execute(app: &App, c: &CapabilityCall<'_>, r: &Value, v: &Value) -> Result<Value> {
    let g = checked(c.operator, r)?;
    if r["route"] == "source" {
        return Ok(json!({"base":g["base"],"sources":g["sources"]}));
    }
    review(&g, &v["args"]["input"])?;
    let dir = root().ok_or_else(|| err("permission_denied", "试点关闭"))?;
    let id = string(v, "id")?;
    let work = drafts::create(app, c.operator, v)?;
    let record = json!({"work":work,"id":id,"grant":hash(&g),"base":g["base"],"recipe":g["recipe"],"project":g["project"],"session":c.session.id,"turn":c.turn,"operator":c.operator,"change":v["args"]["input"]});
    let publish = || -> std::io::Result<()> {
        let tmp = dir.join(format!("{id}.tmp"));
        let mut f = fs::File::create_new(&tmp)?;
        f.write_all(record.to_string().as_bytes())?;
        f.sync_all()?;
        fs::hard_link(&tmp, dir.join(format!("{id}.request")))?;
        fs::remove_file(tmp)?;
        fs::File::open(&dir)?.sync_all()
    };
    publish().map_err(|_| err("storage", "未确认交接，请核对外部日志"))?;
    Ok(
        json!({"status":"awaiting_review","work":work,"request":id,"project":g["project"],"base":g["base"],"recipe":g["recipe"]}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_edit_only() {
        let g = json!({"sources":{"file":"foo bar foo"}});
        let mut a = json!({"path":"file","before":"bar","after":"test"});
        assert!(review(&g, &a).is_ok());
        a["before"] = json!("foo");
        assert!(review(&g, &a).is_err());
        a["path"] = json!("../file");
        assert!(review(&g, &a).is_err());
    }
}
