//! Logical dependencies are resolved only against an operator's frozen pair
//! of service contracts. A handler may never choose a project or a credential.
use super::*;

fn key(scope: &str, service: &Value, version: &Value, source: &Value, org: &Value) -> String {
    hash(&(scope, service, version, source, org))
}

pub(super) fn admin(
    tx: &Tx<'_>,
    w: &Workspace,
    a: &Access,
    method: &str,
    p: &Value,
) -> Result<Value> {
    let (digest, def) = definition(w, p)?;
    let enabled = p["enabled"].as_bool().ok_or_else(invalid)?;
    let organization = p
        .get("organization")
        .map(|_| text(p, "organization"))
        .transpose()?;
    let source = p.get("source").map(|_| text(p, "source")).transpose()?;
    if method == "service.target" {
        let domain = text(p, "target_domain")?;
        require(
            def["catalog"] == true && source.is_some(),
            "目标未声明或缺少来源",
        )?;
        let item = json!({"scope":a.scope,"domain":domain,"source":source,"organization":organization,"enabled":enabled});
        tx.put(
            "target",
            &hash(&(&a.scope, source, organization, domain)),
            &item,
        )?;
        return Ok(item);
    }
    let project = text(p, "target_project_id")?;
    let service = text(p, "target_service")?;
    let version = p["target_version"].as_u64().ok_or_else(invalid)?;
    let key = key(
        &a.scope,
        &p["target_service"],
        &p["target_version"],
        &p["source"],
        &p["organization"],
    );
    let old = tx.get("binding", &key)?.filter(|v| !v.is_null());
    if !enabled {
        if let Some(prior) = old
            && prior["target"]["project_id"] != project
        {
            return Err(denied());
        }
        tx.put("binding", &key, &Value::Null)?;
        return Ok(json!({"enabled":false}));
    }
    let target = json!({"project_id":project,"service":service,"version":version});
    let (provider, contract) = definition(w, &target)?;
    require(
        project != text(p, "project_id")?
            && contract["handler"].is_string()
            && contract["internal"] == true
            && permits(&def, &target),
        "目标不接受此依赖",
    )?;
    let b = json!({"binding_id":uid(),"review":p["review"]==true,"source":source,"organization":organization,"consumer":digest,
        "digest":provider,"target":target,"scope":a.scope,"enabled":true,"subject":a.subject});
    if let Some(old) = old {
        if ["target", "consumer", "digest", "review"]
            .iter()
            .all(|k| old[*k] == b[*k])
        {
            return Ok(old);
        }
        require(
            p["expected_binding_id"] == old["binding_id"],
            "已有其他绑定，需先核对原授权",
        )?;
    }
    tx.put("binding", &key, &b)?;
    Ok(b)
}
/// The operator bindings a consumer service needs, one per declared dependency:
/// `bound`, `missing`, or `stale` when either package was reinstalled or changed
/// version since the binding was approved (the binding then names the old
/// package digests and has to be authorized again with its `binding_id`, unless
/// `carry_over` may take it along). `entry` is the delegation entry the bound
/// service serves, if it serves one.
pub(super) fn status(tx: &Tx<'_>, w: &Workspace, consumer: &Value) -> Result<Vec<Value>> {
    let scope = super::scope(consumer)?;
    let (digest, def) = definition(w, consumer)?;
    let mut out = Vec::new();
    for dep in def["dependencies"].as_array().into_iter().flatten() {
        let found = tx
            .get(
                "binding",
                &key(
                    &scope,
                    &dep["service"],
                    &dep["version"],
                    &Value::Null,
                    &Value::Null,
                ),
            )?
            .filter(|b| !b.is_null());
        let (state, binding_id, project, entry) = match &found {
            None => ("missing", Value::Null, Value::Null, Value::Null),
            Some(b) => {
                let current = definition(w, &b["target"]).ok();
                let fresh = b["consumer"] == digest
                    && current.as_ref().is_some_and(|(d, _)| b["digest"] == *d);
                (
                    if fresh { "bound" } else { "stale" },
                    b["binding_id"].clone(),
                    b["target"]["project_id"].clone(),
                    current.map_or(Value::Null, |(_, def)| def["delegation_entry"].clone()),
                )
            }
        };
        out.push(
            json!({"service":dep["service"],"version":dep["version"],"status":state,
            "binding_id":binding_id,"target_project_id":project,"entry":entry}),
        );
    }
    Ok(out)
}

fn permits(def: &Value, e: &Value) -> bool {
    def["dependencies"].as_array().is_some_and(|deps| {
        deps.iter()
            .any(|d| d["service"] == e["service"] && d["version"] == e["version"])
    })
}
/// A binding whose target package was reinstalled: recoverable by re-authorizing.
pub(super) use devdesk_core::service_runtime::transition::BINDING_STALE;

pub(super) fn binding(tx: &Tx<'_>, w: &Workspace, r: &Value, e: &Value) -> Result<(Value, Value)> {
    let scope = text(r, "scope")?;
    if !permits(&r["contract"], e) {
        return Err(denied());
    }
    let find = |source: &Value| {
        tx.get(
            "binding",
            &key(
                scope,
                &e["service"],
                &e["version"],
                source,
                &r["organization"],
            ),
        )
    };
    let b = match find(&r["source"])? {
        Some(v) => v,
        None => find(&Value::Null)?.ok_or_else(denied)?,
    };
    if b.is_null() || b["scope"] != scope || b["organization"] != r["organization"] {
        return Err(denied());
    }
    // The binding authorizes this service of this project. It counts for a request
    // that started before the consumer's package changed once the operator has
    // authorized it again; until then the request waits, like for a changed target.
    let current = definition(w, r)?.0;
    if b["consumer"] != current {
        return Err(err(
            BINDING_STALE,
            "本服务的领域包已换版，等待重新授权服务绑定",
        ));
    }
    let (d, def) = definition(w, &b["target"])?;
    require(def["internal"] == true, "内部服务已换版，请重新授权")?;
    // The target package was reinstalled: the binding waits for the operator's
    // re-authorization. The request waits with it instead of failing.
    if b["digest"] != d {
        return Err(err(BINDING_STALE, "内部服务已换版，等待重新授权服务绑定"));
    }
    w.domain_packages()?
        .require_project_admission(text(&b["target"], "project_id")?, false)?;
    Ok((b, def))
}
pub(super) fn destination(w: &Workspace, r: &Value, service: &str, version: u64) -> Result<String> {
    let db = Ledger::open(w)?;
    let (b, _) = binding(
        &db.read(),
        w,
        r,
        &json!({"service":service,"version":version}),
    )?;
    Ok(text(&b["target"], "project_id")?.to_owned())
}
fn allowed(
    tx: &Tx<'_>,
    scope: &str,
    source: &str,
    org: Option<&str>,
    domain: &str,
) -> Result<bool> {
    Ok(tx
        .get("target", &hash(&(scope, source, org, domain)))?
        .is_some_and(|v| v["enabled"] == true))
}
pub(super) fn check_target(w: &Workspace, r: &Value, domain: &str) -> Result<()> {
    if allowed(
        &Ledger::open(w)?.read(),
        text(r, "scope")?,
        text(r, "source")?,
        r["organization"].as_str(),
        domain,
    )? {
        Ok(())
    } else {
        Err(denied())
    }
}

pub(super) fn targets(tx: &Tx<'_>, w: &Workspace, a: &Access, p: &Value) -> Result<Value> {
    let packages = w.domain_packages()?;
    let (caller, _) = packages
        .project_binding(text(p, "project_id")?)?
        .ok_or_else(denied)?;
    let items = packages.extension_targets(&caller, None)?;
    let mut rows = vec![];
    for item in items.as_array().ok_or_else(invalid)? {
        let id = text(item, "id")?;
        if item["active"] != true
            || !allowed(tx, &a.scope, &a.source, a.organization.as_deref(), id)?
        {
            continue;
        }
        let digest = text(item, "digest")?;
        let full = packages.extension_targets(&caller, Some(digest))?;
        let mut businesses = vec![];
        for b in full["businesses"].as_array().into_iter().flatten() {
            let services = b["services"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| {
                    full["services"].as_array().is_some_and(|all| {
                        all.iter().any(|d| {
                            d["id"] == s["id"]
                                && d["version"] == s["version"]
                                && d["internal"] != true
                        })
                    })
                })
                .map(|s| json!({"id":s["id"],"version":s["version"]}))
                .collect::<Vec<_>>();
            businesses.push(json!({"id":b["id"],"title":b["title"],"services":services}));
        }
        rows.push(json!({"id":id,"title":item["title"].as_str().unwrap_or(id),"baseline_ref":digest,"businesses":businesses}));
    }
    Ok(json!({"targets":rows}))
}
pub(super) fn validate_target(
    tx: &Tx<'_>,
    w: &Workspace,
    a: &Access,
    p: &Value,
    def: &Value,
) -> Result<()> {
    if def["catalog"] != true {
        return Ok(());
    }
    if tx
        .get("submission", &hash(&(&a.owner, text(p, "request_key")?)))?
        .is_some()
    {
        return Ok(());
    }
    let i = &p["input"];
    let target = &i["target"];
    if let Some(prev) = i["previous_request_id"].as_str() {
        let other = tx.load(prev)?;
        if other["owner"] != a.owner
            || other["scope"] != a.scope
            || other["status"] != "completed"
            || other["result"]["business_id"] != target["business_id"]
        {
            return Err(denied());
        }
    }
    if matches!(i["intent"].as_str(), Some("modify" | "add")) {
        let digest = text(target, "baseline_ref")?;
        let list = targets(tx, w, a, p)?;
        let selected = list["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["baseline_ref"] == digest)
            .ok_or_else(denied)?;
        let exists = selected["businesses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["id"] == target["business_id"]);
        require(
            exists == (i["intent"] == "modify"),
            "业务标识与增设或修改意图不匹配",
        )?;
        // The reports an adjustment answers exist, come from the caller's own
        // organization (the operator may name any), and — for a change to a
        // business — are about one of that business's services.
        let business = selected["businesses"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|b| b["id"] == target["business_id"]);
        for id in i["feedback_ids"].as_array().into_iter().flatten() {
            let report = super::feedback::get(tx, id.as_str().unwrap_or_default())?
                .ok_or_else(|| err("invalid_params", format!("反馈 {id} 不存在")))?;
            if !a.local && report["organization"] != json!(a.organization) {
                return Err(denied());
            }
            let about = business.is_none_or(|b| {
                b["services"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|s| s["id"] == report["service"])
            });
            require(
                about,
                format!("反馈 {id} 不是关于业务 {} 的服务", target["business_id"]),
            )?;
        }
    }
    Ok(())
}
