//! Resolve a repair against the immutable delivery immediately preceding
//! the requested revision, never the moving tip of the outbox.
use super::*;
use devdesk_core::PlatformToolRequest;
use devdesk_domain::Problems;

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

/// Text the receiving team reads. Each may be left out except the title, none may be empty.
const TEXTS: [&str; 9] = [
    "title",
    "initial_requirement",
    "objectives",
    "scope",
    "constraints",
    "decisions",
    "model_ref",
    "examples",
    "deliverables",
];

/// What the Host adds itself, or what would move the work somewhere else.
const RESERVED: [&str; 7] = [
    "origin",
    "repository_ref",
    "target_branch",
    "blueprint",
    "contract",
    "public_blueprint",
    "acceptance_criteria",
];

/// What belongs to one revision only and is never taken over from the revision a repair follows.
const PER_REVISION: [&str; 5] = [
    "request_revision",
    "previous_attempt",
    "repair_of",
    "reuse_of",
    "defect",
];

fn filled(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.trim().is_empty())
}

fn repairs(data: &Value) -> bool {
    data.get("defect").is_some() || data.get("repair_of").is_some()
}

/// The fields the delegating agent writes itself, checked before anything is
/// looked up. All that are missing or wrong are named in one refusal.
fn written(args: &Value) -> Result<()> {
    let data = &args["data"];
    let mut problems = Problems::default();
    let mut wrong = |message: String| problems.add(err("blocked", message));
    if !filled(&data["service"]) {
        wrong("委托依据缺少 service：data.service 填受托包声明的服务，新建用 delivery 类，修改用 change 类，修复用 repair 类".into());
    }
    if repairs(data) && !filled(data.get("defect").unwrap_or(&data["repair_of"]["defect"])) {
        wrong("修复须填写 data.defect 或 data.repair_of.defect，写成一段非空文本，说明原问题和预期。系统从已签收回报补齐 delegation_id 和 report_digest".into());
    }
    if data["request_revision"] != args["revision"] {
        wrong(format!(
            "data.request_revision 须等于本次 revision（{}）",
            args["revision"]
        ));
    }
    if data["materials"] != json!([]) {
        wrong(
            "data.materials 必须显式提供空数组 []，只允许公开合成说明，禁止转交原件和留样".into(),
        );
    }
    if !filled(&data["acceptance"]) {
        wrong(
            "data.acceptance 须为非空文本，请逐项说明公开验收条件，不能转交测试清单或留验数据"
                .into(),
        );
    }
    let texts: Vec<String> = TEXTS
        .iter()
        .filter(|key| match data.get(**key) {
            None => **key == "title",
            Some(value) => !filled(value),
        })
        .map(|key| format!("data.{key}"))
        .collect();
    if !texts.is_empty() {
        wrong(format!(
            "{} 须为非空文本，不能是数组或对象{}",
            texts.join("、"),
            if texts[0] == "data.title" {
                "，其中 title 必填"
            } else {
                "，没有内容时整个字段不填"
            }
        ));
    }
    let reserved: Vec<String> = RESERVED
        .iter()
        .filter(|key| data.get(**key).is_some())
        .map(|key| format!("data.{key}"))
        .collect();
    if !reserved.is_empty() {
        wrong(format!(
            "请移除 {}，契约、公开蓝图、验收标准和源码位置由平台按签署依据附加",
            reserved.join("、")
        ));
    }
    problems.settle()
}

/// A repair changes the defect and nothing else the receiver was told, so what its author left
/// out is what the revision before it said. The service is kept only when that revision was a
/// repair as well.
fn completed(data: &Value, previous: &Value) -> Value {
    let mut data = data.clone();
    let prior = &previous["request"]["data"];
    if let (Some(fields), Some(kept)) = (data.as_object_mut(), prior.as_object()) {
        for (key, value) in kept {
            if PER_REVISION.contains(&key.as_str())
                || (key == "service" && prior.get("repair_of").is_none())
            {
                continue;
            }
            fields.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    data
}

/// The delivery a repair follows: the revision just before it under the same request key.
fn predecessor(engine: &Engine, request: &PlatformToolRequest) -> Result<Value> {
    let args = &request.arguments;
    let number = args["revision"]
        .as_u64()
        .filter(|n| *n > 1)
        .ok_or_else(|| {
            err(
                "invalid_params",
                format!(
                    "修复必须递增原请求修订：revision 填原委托修订加 1，本次为 {}",
                    args["revision"]
                ),
            )
        })?;
    let key = args["request_key"]
        .as_str()
        .ok_or_else(|| err("invalid_params", "缺少原请求键"))?;
    let id = ledger::ticket_id(&request.project_id, &request.instance_id, key, number - 1);
    let previous = ledger::item(engine, &format!("out:{id}"))
        .map_err(|mut error| {
            if error.code == "not_found" {
                error.message = format!(
                    "找不到要修复的委托：本事项下没有 request_key={key}、revision={} 的委托。请用 query.workflow_delegation 的 latest_by_key 核对请求键和最新修订",
                    number - 1
                );
            }
            error
        })?
        .value;
    require(
        previous["id"] == id
            && previous["root"] == request.instance_id
            && previous["source"] == request.project_id,
        "原委托不属于当前事项",
    )?;
    Ok(previous)
}

pub(in crate::domains) fn resolve(
    engine: &Engine,
    request: &PlatformToolRequest,
) -> Result<PlatformToolRequest> {
    let mut request = request.clone();
    let args = &mut request.arguments;
    if args["entry"] != SERVICE_ENTRY {
        return Ok(request);
    }
    if args["data"].is_object() && args["data"].get("request_revision").is_none() {
        args["data"]["request_revision"] = args["revision"].clone();
    }
    // A repair names the defect it fixes; the contract then requires a
    // service the destination package declares as a repair.
    if !repairs(&args["data"]) {
        written(args)?;
        return Ok(request);
    }
    let previous = match predecessor(engine, &request) {
        Ok(previous) => previous,
        Err(error) => {
            // What is missing in the text is named with it, not one call later.
            let mut problems = Problems::default();
            problems.add(error);
            problems.check(written(&request.arguments));
            return problems.settle().map(|()| request);
        }
    };
    let args = &mut request.arguments;
    args["data"] = completed(&args["data"], &previous);
    written(args)?;
    let data = &args["data"];
    let defect = data
        .get("defect")
        .unwrap_or(&data["repair_of"]["defect"])
        .as_str()
        .unwrap_or_default();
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
        let offer = |data: Value| json!({"revision":2,"data":data});
        let refused = |data: Value| written(&offer(data)).unwrap_err().message;
        // A defect given as an object, no material list and no acceptance text.
        let all =
            refused(json!({"defect":{"field":"plant_area"},"objectives":["a"],"contract":{}}));
        for field in [
            "data.service",
            "data.defect",
            "data.request_revision",
            "data.materials",
            "data.acceptance",
            "data.title、data.objectives",
            "data.contract",
        ] {
            assert!(all.contains(field), "{field}: {all}");
        }
        let complete = json!({"service":"team.fix","title":"t","request_revision":2,
            "materials":[],"acceptance":"公开三用例通过"});
        assert!(written(&offer(complete.clone())).is_ok());
        let mut some = complete.clone();
        some["materials"] = json!([{"id":"sheet"}]);
        some["acceptance"] = json!("  ");
        let some = refused(some);
        assert!(some.contains("data.materials") && some.contains("data.acceptance"));
        assert!(!some.contains("data.defect") && !some.contains("data.title"));
        let mut repair = complete;
        repair["repair_of"] = json!({"defect":"尾字被切掉"});
        assert!(written(&offer(repair)).is_ok());
    }

    #[test]
    fn a_repair_takes_what_it_leaves_out_from_the_revision_it_follows() {
        let mut previous = json!({"request":{"data":{"service":"team.new","title":"日报",
            "objectives":"汇总","acceptance":"公开三用例通过","materials":[],"request_revision":1,
            "previous_attempt":{"how_to_fix":"x"},"reuse_of":{"delegation_id":"d"}}}});
        let mut args = json!({"revision":2,
            "data":{"service":"team.fix","defect":"尾字被切掉","request_revision":2}});
        args["data"] = completed(&args["data"], &previous);
        assert_eq!(
            args["data"],
            json!({"service":"team.fix","defect":"尾字被切掉","request_revision":2,"title":"日报",
                "objectives":"汇总","acceptance":"公开三用例通过","materials":[]})
        );
        written(&args).unwrap();
        // The service of new work is no repair service: the author still names one.
        let unnamed = completed(&json!({"defect":"尾字被切掉"}), &previous);
        assert!(unnamed.get("service").is_none());
        previous["request"]["data"]["repair_of"] = json!({"defect":"首字被切掉"});
        previous["request"]["data"]["service"] = json!("team.fix");
        let again = completed(&json!({"defect":"尾字被切掉","title":"改过"}), &previous);
        assert_eq!(
            (&again["service"], &again["title"]),
            (&json!("team.fix"), &json!("改过"))
        );
        assert!(again.get("repair_of").is_none());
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
