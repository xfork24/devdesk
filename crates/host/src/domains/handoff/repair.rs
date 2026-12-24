//! Resolve a repair against the immutable delivery immediately preceding
//! the requested revision, never the moving tip of the outbox.
use super::*;
use devdesk_core::PlatformToolRequest;

fn intent(args: &Value, previous: &Value, defect: &str) -> Result<Value> {
    let prior = &previous["request"];
    require(
        prior["entry"] == SERVICE_ENTRY
            && prior["destination"] == args["destination"]
            && prior["request_key"] == args["request_key"]
            && prior["revision"].as_u64().and_then(|v| v.checked_add(1))
                == args["revision"].as_u64()
            && !defect.trim().is_empty(),
        "修复须沿用同一工程目标和请求键，逐版递增并给出可复现 defect",
    )?;
    let basis = if previous["status"] == "accepted"
        && previous["report"]["status"] == "completed"
        && previous["report_digest"] == configuration_hash(&previous["report"])
    {
        previous
    } else {
        require(
            previous["status"] == "cancelled"
                && previous["service_stop"] == true
                && matches!(
                    previous["delivery"].as_str(),
                    Some("planning_cancelled" | "not_started")
                )
                && previous["report"].is_null()
                && previous["report_digest"].is_null(),
            "原修订尚未签收或未确认停止，不能推导修复依据",
        )?;
        &prior["data"]["repair_of"]
    };
    let id = if previous["status"] == "accepted" {
        &basis["id"]
    } else {
        &basis["delegation_id"]
    };
    let supplied = &args["data"]["repair_of"];
    let result = json!({"delegation_id":id,"report_digest":basis["report_digest"],"defect":defect});
    require(
        id.as_str().is_some_and(is_digest)
            && basis["report_digest"].as_str().is_some_and(is_digest)
            && (supplied.is_null()
                || supplied
                    .as_object()
                    .is_some_and(|m| m.iter().all(|(k, v)| result.get(k) == Some(v)))),
        "所填修复凭据与原交付回执不符，请复核原始委托",
    )?;
    Ok(result)
}

/// The fields the delegating agent writes itself, checked before anything is
/// looked up. All that are missing are named in one refusal.
fn written(data: &Value) -> Result<()> {
    let filled = |value: &Value| value.as_str().is_some_and(|s| !s.trim().is_empty());
    let mut missing = Vec::new();
    if (data.get("defect").is_some() || data.get("repair_of").is_some())
        && !filled(data.get("defect").unwrap_or(&data["repair_of"]["defect"]))
    {
        missing.push("修复须填写 data.defect 或 data.repair_of.defect，写成一段非空文本，说明原问题和预期。系统从已签收回报补齐 delegation_id 和 report_digest");
    }
    if data["materials"] != json!([]) {
        missing
            .push("data.materials 必须显式提供空数组 []，只允许公开合成说明，禁止转交原件和留样");
    }
    if !filled(&data["acceptance"]) {
        missing.push(
            "data.acceptance 须为非空文本，请逐项说明公开验收条件，不能转交测试清单或留验数据",
        );
    }
    require(missing.is_empty(), missing.join("；"))
}

pub(in crate::domains) fn resolve(
    engine: &Engine,
    request: &PlatformToolRequest,
) -> Result<PlatformToolRequest> {
    let mut request = request.clone();
    let args = &mut request.arguments;
    // A repair names the defect it fixes; the contract then requires a
    // service the destination package declares as a repair.
    let data = &args["data"];
    if args["entry"] != SERVICE_ENTRY {
        return Ok(request);
    }
    written(data)?;
    if data.get("defect").is_none() && data.get("repair_of").is_none() {
        return Ok(request);
    }
    let defect = data
        .get("defect")
        .unwrap_or(&data["repair_of"]["defect"])
        .as_str()
        .unwrap_or_default();
    let number = args["revision"]
        .as_u64()
        .filter(|n| *n > 1)
        .ok_or_else(|| err("invalid_params", "修复必须递增原请求修订"))?;
    let key = args["request_key"]
        .as_str()
        .ok_or_else(|| err("invalid_params", "缺少原请求键"))?;
    let id = ledger::ticket_id(&request.project_id, &request.instance_id, key, number - 1);
    let previous = ledger::item(engine, &format!("out:{id}"))?.value;
    require(
        previous["id"] == id
            && previous["root"] == request.instance_id
            && previous["source"] == request.project_id,
        "原委托不属于当前事项",
    )?;
    let repair = intent(args, &previous, defect)?;
    args["data"]["repair_of"] = repair;
    args["data"].as_object_mut().unwrap().remove("defect");
    // The normal offer validator still checks H1, authority, original report
    // and every intervening revision before it can commit.
    Ok(request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_offer_names_everything_its_author_still_has_to_write() {
        let refused = |data: Value| written(&data).unwrap_err().message;
        // A defect given as an object, no material list and no acceptance text.
        let all = refused(json!({"defect":{"field":"plant_area"}}));
        for field in ["data.defect", "data.materials", "data.acceptance"] {
            assert!(all.contains(field), "{all}");
        }
        let first = refused(json!({"materials":[{"id":"sheet"}],"acceptance":"  "}));
        assert!(first.contains("data.materials") && first.contains("data.acceptance"));
        assert!(!first.contains("data.defect"));
        assert!(written(&json!({"materials":[],"acceptance":"公开三用例通过"})).is_ok());
        let repair = json!({"materials":[],"acceptance":"公开三用例通过","repair_of":{"defect":"尾字被切掉"}});
        assert!(written(&repair).is_ok());
    }

    #[test]
    fn recover_receipt_without_changing_origin_or_accepting_pending_work() {
        let report = json!({"status":"completed"});
        let mut prev = json!({"id":"d".repeat(64),"status":"accepted","report":report,
            "report_digest":configuration_hash(&report),"request":{"entry":SERVICE_ENTRY,"revision":1,
            "request_key":"order","destination":"team"}});
        let mut req = json!({"revision":2,"request_key":"order","destination":"team","data":{}});
        let repair = intent(&req, &prev, "missing bounds").unwrap();
        assert_eq!(repair["delegation_id"], prev["id"]);
        req["data"]["repair_of"] = json!({"report_digest":"f".repeat(64)});
        assert!(intent(&req, &prev, "missing bounds").is_err());
        req["data"] = json!({});
        prev["status"] = json!("reported");
        assert!(intent(&req, &prev, "missing bounds").is_err());
        prev["status"] = json!("cancelled");
        prev["report"] = Value::Null;
        prev["report_digest"] = Value::Null;
        prev["service_stop"] = json!(true);
        prev["delivery"] = json!("not_started");
        prev["request"]["data"]["repair_of"] = repair.clone();
        assert_eq!(intent(&req, &prev, "missing bounds").unwrap(), repair);
        req["destination"] = json!("other");
        assert!(intent(&req, &prev, "missing bounds").is_err());
    }
}
