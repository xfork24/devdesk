//! Optional transport for packages whose source is a Rust workflow with a
//! delegation step. The operator selects the provider. Neither the website nor
//! a reducer can substitute a destination or introduce a material reference.
use super::*;
use devdesk_core::workflow_delegation as ledger;

pub(super) fn execute(
    app: &App,
    r: &mut Value,
    method: &str,
    fixed: &Value,
    p: &Value,
) -> Result<Value> {
    let w = app.workspace()?;
    match (text(fixed, "binding")?, method) {
        ("delegate", "domain.entity.put") => {
            let db = Ledger::open(&w)?;
            let (b, d) = registry::binding(&db.read(), &w, r, fixed)?;
            require(
                d["delegation_entry"].is_string()
                    && r["remaining_budget"].as_u64().unwrap_or(0) > 0
                    && !r["chain"]
                        .as_array()
                        .ok_or_else(denied)?
                        .contains(&b["target"]["project_id"]),
                "受托入口不存在或调用受限",
            )?;
            let id = runner::command(r, "offer")?;
            let mut data = p["data"].clone();
            if !data.is_object() || data.get("materials").is_some() {
                return Err(denied());
            }
            if let Some(ids) = p["files"].as_array() {
                let refs = ids
                    .iter()
                    .map(|fid| requests::find(r, fid).map(|f| f["reference"].clone()))
                    .collect::<Result<Vec<_>>>()?;
                data["materials"] = json!(refs);
            }
            let result = workflow::invoke(
                app,
                r,
                method,
                json!({"entity_id":id,"expected_revision":0,"type_ref":text(fixed,"type_ref")?,
                "data":{"destination":b["target"]["project_id"],"data":data}}),
            )?;
            r["jobs"]
                .as_array_mut()
                .ok_or_else(invalid)?
                .push(json!(id));
            r["offers"][&id] =
                json!({"binding":b["binding_id"],"dependency":fixed,"revision":result["revision"]});
            Ok(json!({"entity_id":id}))
        }
        ("delegate_start", "domain.workflow.start") => {
            let id = text(p, "entity_id")?;
            let pending = &r["offers"][id];
            let (b, _) =
                registry::binding(&Ledger::open(&w)?.read(), &w, r, &pending["dependency"])?;
            require(
                pending["binding"] == b["binding_id"] && pending["root"].is_null(),
                "委托绑定已变化或已启动",
            )?;
            let result = workflow::invoke(
                app,
                r,
                method,
                json!({"entity_id":id,"expected_revision":pending["revision"],"workflow_ref":text(fixed,"workflow_ref")?,"mode":"rust"}),
            )?;
            let root = json!(text(&result, "execution_id")?);
            r["offers"][id]["root"] = root.clone();
            r["workflows"]
                .as_array_mut()
                .ok_or_else(invalid)?
                .push(root.clone());
            Ok(json!({"execution_id":root}))
        }
        _ => Err(denied()),
    }
}

// The service may accept only a report issued to its own source workflow, with
// explicit operator permission. Controller-owned decisions stay with the Agent.
pub(super) fn review(
    tx: &Tx<'_>,
    w: &Workspace,
    r: &Value,
    c: &Value,
    edge: &Value,
    e: &Value,
) -> Result<()> {
    let t = &c["ticket"];
    if t.is_null() {
        return Ok(());
    }
    let id = text(t, "delegation_id")?;
    let source = w.project_engine(Some(text(r, "project_id")?))?;
    let record = ledger::item(&source, &format!("out:{id}"))?;
    let out = &record.value;
    require(
        out["root"] == t["workflow_id"]
            && out["source"] == r["project_id"]
            && out["report_digest"].is_string()
            && out["report_digest"] == c["report_digest"],
        "受托回报与原票不符",
    )?;
    if out["status"] == "accepted" {
        return Ok(());
    }
    let (binding, _) = registry::binding(tx, w, r, edge)?;
    require(
        binding["review"] == true
            && out["source_basis"].is_null()
            && e["report_digest"] == out["report_digest"]
            && r["offers"].as_object().is_some_and(|offers| {
                offers
                    .values()
                    .any(|v| v["root"] == out["root"] && v["binding"] == binding["binding_id"])
            }),
        "需要主管按原回报签收",
    )?;
    ledger::review(
        &source,
        id,
        record.revision,
        &format!("service:{}", text(r, "service")?),
        text(out, "report_digest")?,
    )?;
    Ok(())
}
