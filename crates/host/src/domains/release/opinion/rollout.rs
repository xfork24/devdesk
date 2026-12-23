//! H3: only what can have moved since H2, and what the first order settles.
use super::*;

pub(super) fn judge(
    workspace: &Workspace,
    engine: &Engine,
    h: &WorkflowHeaderFacts,
    step: &StepExecution,
    plan: &Value,
) -> Result<Findings> {
    let mut found = Findings::default();
    let own = step.step.as_str();
    let candidate = match candidates::bound(engine, h, step) {
        Ok(row) => row.value,
        Err(error) if unreadable(&error) => return Err(error),
        Err(error) => {
            let title = "方案与受测候选一致";
            found.block("release.candidate", title, "failed", &error.message, own);
            return Ok(found);
        }
    };
    found.check(
        "release.candidate",
        "方案与受测候选一致",
        candidates::release_fields(&candidate, plan),
        "构建、归档、审查和目标与候选逐项相同",
        own,
    );
    let examined = since_acceptance(&mut found, workspace, engine, h, &candidate, own)?;
    conditions(&mut found, plan, own);
    if found.blocking.is_empty() {
        found
            .reasons
            .push("H2 之后候选、基线和在途请求均未变化".into());
        if candidate["plan"]["rollback_on_failure"] == true {
            found.reasons.push("首单不符合约定时自动回退".into());
        }
    }
    found.reviewers.extend(reviewer(h, own));
    found.reviewers.extend(reviewer(h, &examined));
    Ok(found)
}

/// What can have moved since H2 for `candidate`. Returns the step that decided H2.
fn since_acceptance(
    found: &mut Findings,
    workspace: &Workspace,
    engine: &Engine,
    h: &WorkflowHeaderFacts,
    candidate: &Value,
    own: &str,
) -> Result<String> {
    let steps = &h.instance.plan.document.steps;
    let tag = "required-decision:acceptance";
    let examined = tagged(steps, tag, own);
    let accepted = approved(engine, &h.record.id, tag)
        .and_then(|_| candidates::accepted(engine, h, tag, candidate));
    found.check(
        "release.acceptance",
        "H2 仍然有效",
        settled(accepted)?,
        "H2 签署有效，且对应同一候选",
        &examined,
    );
    let baseline = fingerprint(
        workspace,
        text(candidate, "domain")?,
        text(candidate, "title")?,
    )
    .and_then(|now| {
        require(
            now == candidate["baseline"],
            "项目范围、活动版本或所选配置在预演后已变化，须重新构建并验收",
        )
    });
    let build = builder(steps, &examined);
    found.check(
        "release.baseline",
        "线上基线没有变化",
        settled(baseline)?,
        "目标项目、活动版本和配置与预演时相同",
        &build,
    );
    let signed = candidate["signature"] == "trusted";
    found.check(
        "release.trust",
        "发布签名受信",
        require(signed, "候选的发布签名不受信，请负责人配置后重新构建"),
        "归档由受信密钥签名",
        &build,
    );
    if candidate["plan"]["kind"] == "service" {
        let idle = crate::services::release::preflight(
            &candidate["baseline"],
            &candidate["plan"],
            &crate::services::release::in_flight(workspace, &candidate["baseline"])?,
            &candidate["steady_services"],
        );
        // Requests end on their own; no step has anything to deliver again.
        found.check(
            "release.in_flight",
            "切换不影响在途请求",
            idle.map_err(|mut e| {
                e.message = format!("{}。请求办结后自动继续，不需要返工", e.message);
                e
            }),
            "将被替换的服务没有在途请求，也没有其他客户的授权",
            "",
        );
        found
            .deferred
            .push(json!({"item":"正式服务的首单、取件和目录发现",
            "owner_step":tagged(steps, "release-handover:verified", own)}));
    }
    Ok(examined)
}

/// The same checks before the plan exists, for the step that writes it. The
/// signature of H2 and the live baseline are the Host's to know: without them
/// here the author could only report them as missing.
pub(super) fn facts(
    workspace: &Workspace,
    engine: &Engine,
    h: &WorkflowHeaderFacts,
    own: &str,
) -> Result<Value> {
    let tag = "required-decision:acceptance";
    let examined = tagged(&h.instance.plan.document.steps, tag, own);
    let Some(decided) = h
        .instance
        .steps
        .iter()
        .find(|s| s.step == examined && s.status == StepExecutionStatus::Completed)
    else {
        return Ok(
            json!({"checks":[],"blocking":[{"id":"release.acceptance","reason":"H2 尚未签署"}]}),
        );
    };
    let candidate = match candidates::bound(engine, h, decided) {
        Ok(row) => row.value,
        Err(error) if unreadable(&error) => return Err(error),
        Err(error) => {
            return Ok(json!({"checks":[],
                "blocking":[{"id":"release.acceptance","reason":error.message}]}));
        }
    };
    let mut found = Findings::default();
    since_acceptance(&mut found, workspace, engine, h, &candidate, own)?;
    let signed = confirmation(engine, decided)?.1.unwrap_or_default();
    let report = signed_output(engine, h, tag).map(|(_, report)| report);
    let unseen: Vec<Value> = report
        .as_ref()
        .ok()
        .and_then(|report| report["opinions"].as_array())
        .into_iter()
        .flatten()
        .filter(|opinion| opinion["verdict"] == "not_reviewed")
        .map(|opinion| json!({"id":opinion["id"],"evidence":opinion["evidence"]}))
        .collect();
    Ok(json!({
        "meaning":"平台此刻的核对结果，提交和签署 H3 时会再核对一次。checks 里通过的事项不必索取凭据，也不写进 open。acceptance.accepted_open 是 H2 决定人看过并接受的未核实项，不再要求处置结论，其中首单由 handover 核对。",
        "checks":found.criteria,"blocking":found.blocking,"deferred":found.deferred,
        "acceptance":{"decision_id":signed["id"],"decided_by":signed["data"]["actor"]["kind"],
            "at":signed["data"]["at"],"accepted_open":unseen}
    }))
}

fn settled(held: Result<()>) -> Result<Result<()>> {
    match held {
        Err(error) if unreadable(&error) => Err(error),
        other => Ok(other),
    }
}

fn builder(steps: &[StepDefinition], examined: &str) -> String {
    steps
        .iter()
        .find(|s| s.key == examined)
        .into_iter()
        .flat_map(|s| &s.dependencies)
        .find(|key| {
            steps
                .iter()
                .any(|s| s.key == **key && matches!(s.executor, StepExecutor::Tool { .. }))
        })
        .map_or(examined, String::as_str)
        .to_owned()
}

pub(super) fn conditions(found: &mut Findings, plan: &Value, step: &str) {
    let open: Vec<String> = plan["open"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            item.as_str()
                .map_or_else(|| item.to_string(), str::to_owned)
        })
        .collect();
    found.check(
        "release.open",
        "没有未满足的上线条件",
        require(
            open.is_empty(),
            format!("上线条件仍未满足：{}", open.join("；")),
        ),
        "运营岗没有列出未满足的条件",
        step,
    );
}
