//! Operator-scoped discovery and durable invocations from a frozen discussion tool.
mod catalog;
mod drafts;
mod release;
mod targets;
use crate::App;
use devdesk_core::{extension_runtime::now, ports::CapabilityCall};
use devdesk_domain::{Result, configuration_hash as hash, err, require};
use serde_json::{Value, json};

const JOURNAL: &str = "devdesk.assistant.v1";
fn string<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err("invalid_params", format!("需要 {k}")))
}
fn resolve(app: &App, operator: &str, reference: &str) -> Result<Value> {
    let mut rows = catalog::rows(app, operator)?
        .into_iter()
        .filter(|r| r["reference"] == reference);
    let row = rows
        .next()
        .ok_or_else(|| err("stale", "找不到当前能力，请重新检索"))?;
    require(rows.next().is_none(), "能力引用冲突")?;
    Ok(row)
}
fn receipt(v: &Value) -> Value {
    let mut out = json!({"operation_id":v["id"],"reference":v["args"]["reference"],"project_id":v["args"]["project_id"],"status":v["status"],"revision":v["pin"],"result":v["result"]});
    if v["status"] == "awaiting_approval" {
        out["review"] = v["args"].clone();
        out["dependencies"] = v["target"]["assistant_pin"]["bindings"].clone();
        out["materials"] = v["target"]["materials"].clone();
        out["expires"] = v["expires"].clone();
        out["instructions"] = json!(format!(
            "向用户展示完整目标、输入和影响，等待用户单独发送 /approve {}。收到该指令时直接 execute 原操作号，不能重新 prepare。",
            v["id"].as_str().unwrap_or_default()
        ));
    }
    out
}
fn view(app: &App, c: &CapabilityCall<'_>, v: &Value) -> Result<Value> {
    let mut out = receipt(v);
    if v["route"] == "submit"
        && matches!(
            v["status"].as_str(),
            Some("claimed" | "needs_reconciliation")
        )
        && let Some(saved) = crate::services::submission_receipt(app, c.operator, &v["target"])?
    {
        out["status"] = json!("accepted");
        out["result"] = saved;
    }
    if v["route"] == "submit" && out["result"]["request_id"].is_string() {
        let mut p = v["target"].clone();
        p["request_id"] = out["result"]["request_id"].clone();
        out["workbench"] = json!(format!(
            "/?view=services&service={}@{}&project_id={}",
            string(&p, "service")?,
            p["version"],
            string(&p, "project_id")?
        ));
        out["service"] = crate::services::assistant(app, c.operator, "service.get", &p)?;
    }
    if v["route"] == "release" {
        out["deployment"] = release::status(v)?;
    }
    Ok(out)
}

pub(crate) fn invoke(app: &App, c: CapabilityCall<'_>) -> Result<Value> {
    require(
        app.sessions.is_operator(c.operator),
        "当前操作员与原始讨论不一致",
    )?;
    let a = c.arguments;
    let store = &c.engine.store;
    let agent = c
        .session
        .runtime_binding
        .as_ref()
        .and_then(|b| b.agent_configuration.as_ref())
        .ok_or_else(|| err("blocked", "未冻结 Agent"))?;
    let scope = format!(
        "{}:",
        hash(&(
            &c.session.id,
            c.operator,
            &agent.agent_instance_id,
            &agent.agent_revision_id
        ))
    );
    match c.method {
        "capability.search" => catalog::search(&catalog::rows(app, c.operator)?, &c),
        "capability.describe" => resolve(app, c.operator, string(a, "reference")?),
        "capability.prepare" => {
            let row = resolve(app, c.operator, string(a, "reference")?)?;
            let pin = hash(&row);
            let id = hash(&(&scope, c.turn, a, &pin, &c.materials));
            let key = format!("{scope}{id}");
            if let Some(prev) = store.extension_state_get(JOURNAL, &key)? {
                return Ok(receipt(&prev.value));
            }
            let mut v = json!({"id":id,"args":a,"turn":c.turn,"materials":c.materials,"route":row["route"],"pin":pin,"expires":now()+900_000,"status":"prepared"});
            targets::prepare(app, &c, &row, &mut v)?;
            store.extension_state_put(JOURNAL, &key, Some(0), &v)?;
            Ok(receipt(&v))
        }
        "capability.result" if a.get("operation_id").is_none() => {
            let entries = store.extension_state_list(JOURNAL, Some(&scope), 100)?;
            Ok(json!({"items":entries.iter().map(|e|receipt(&e.value)).collect::<Vec<_>>()}))
        }
        "capability.execute" | "capability.result" => {
            let id = string(a, "operation_id")?;
            let key = format!("{scope}{id}");
            let saved = store
                .extension_state_get(JOURNAL, &key)?
                .ok_or_else(|| err("not_found", "本会话无此操作"))?;
            let mut v = saved.value;
            if c.method == "capability.result"
                || !matches!(v["status"].as_str(), Some("prepared" | "awaiting_approval"))
            {
                return view(app, &c, &v);
            }
            require(
                v["expires"].as_u64().unwrap_or(0) > now(),
                "操作已过期，请重新准备",
            )?;
            if v["status"] == "awaiting_approval" {
                if c.approval != Some(id) {
                    return Ok(receipt(&v));
                }
            } else {
                require(v["turn"] == c.turn, "请在当前轮次重新准备")?;
            }
            let row = resolve(app, c.operator, string(&v["args"], "reference")?)?;
            require(v["pin"] == hash(&row), "目标或授权已变化，请重新准备")?;
            targets::authorize(&c, &row)?;
            v["status"] = json!("claimed");
            v["claimed_by"] = json!(c.turn);
            let claim = store.extension_state_put(JOURNAL, &key, Some(saved.revision), &v)?;
            match targets::execute(app, &c, &row, &v) {
                Ok(result) => {
                    v["result"] = result;
                    v["status"] = json!(if row["route"] == "submit" || row["route"] == "release" {
                        "accepted"
                    } else {
                        "completed"
                    });
                }
                Err(e) => {
                    v["status"] = json!("needs_reconciliation");
                    v["result"] = json!({"code":e.code,"message":e.message});
                }
            }
            store.extension_state_put(JOURNAL, &key, Some(claim.revision), &v)?;
            Ok(receipt(&v))
        }
        _ => Err(err("unsupported", "未登记的目录操作")),
    }
}
