//! From a judged finding to a repair, and from the repair back to the runs.
//!
//! Manual handoff is available only for an unclaimed finding. Automatic routing and
//! verified deployment are handled in routing.rs, with no manual deployment override.
use super::{triage::Category, *};
use std::collections::BTreeSet;

/// How often the same place has to work without the trouble before a repair counts as good.
pub(super) const CLEAN_USES: u64 = 3;
const SCHEMA: u64 = 1;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Source {
    project_id: Id,
    finding_id: Id,
    /// 1 for the first repair, one more each time the trouble came back.
    round: u64,
}

/// What leaves the project: the redacted evidence of a finding and its judgement.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Issue {
    schema_version: u64,
    source: Source,
    category: Category,
    signal: String,
    place: String,
    form: String,
    count: u64,
    cause: String,
    proposal: String,
    judged_by: String,
    evidence: Value,
    /// The other findings of the same cause. One repair has to end them all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    members: Vec<Value>,
}

/// An operator accepts one issue under one exact policy of the project that holds the source.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Acceptance {
    issue: Value,
    digest: String,
    #[serde(default)]
    reconcile_feedback_revision: Option<u64>,
}

/// What every repair of this kind has to respect. The platform says it, not the issue.
pub(super) fn requirements(category: Category, release: bool) -> Vec<&'static str> {
    let mut all = vec![
        "复现使用合成数据，不引用客户原件",
        "先写出在当前源码上失败的测试或检查，再修改",
        "问题带有同因成员（members）时，一次修复要让全部成员都不再出现，并逐条说明怎样验证",
        "不得修改问题观察、诊断、题库、权限和审批规则来消除信号",
        "修改内置配置要形成新修订，旧修订保持可读",
        if release {
            "按正式研发流程提交评审。仅由工程服务在明确批准后合入并同步，制品由受托发布服务独立核验。Agent 不得自行合并、签名、发布或重启"
        } else {
            "按正式研发流程交付源码，是否合入由该流程自己的批准步骤决定。Agent 不得自行合并、发布或重启，上线在交付之后另行处理"
        },
    ];
    if category == Category::Process {
        all.extend([
            "只改源文件。生成文件由构建重新产生，提交前核对没有差异",
            "规则要同时覆盖生产方和检查方：写进岗位的技能与自检，也写进检查和报错，缺一边不算完成",
            "业务验收规则只写在需求和验收标准里，不写进技能或流程控制",
        ]);
    }
    all
}

pub(super) fn repairable(data: &Value) -> bool {
    data["status"] == "classified"
        && !data["failure_claim"].is_object()
        && data["disposition"] == "repair"
        && matches!(data["category"].as_str(), Some("platform" | "process"))
}

/// Nobody works on it yet, so a person may say which version has corrected it. A finding that
/// an improvement request has claimed follows that request.
pub(super) fn correctable(data: &Value) -> bool {
    matches!(
        data["status"].as_str(),
        Some("observing" | "classified" | "undiagnosed")
    ) && !data["failure_claim"].is_object()
}

pub(super) fn identity(project: &str, finding: &str, round: u64) -> String {
    configuration_hash(&("finding-repair/v1", project, finding, round))
}

pub(super) fn round(data: &Value) -> u64 {
    data["repairs"].as_array().map_or(0, Vec::len) as u64 + 1
}

/// A new failure reopens a deployed repair or a manually closed round.
pub(super) fn recurred(data: &mut Value, at: u64) -> bool {
    let repair = &data["repair"];
    if !matches!(data["status"].as_str(), Some("watching" | "closed"))
        || repair["deployed_at"]
            .as_u64()
            .or_else(|| repair["closed"]["at"].as_u64())
            .is_none_or(|since| at < since)
    {
        return false;
    }
    if let Some(claim) = data.as_object_mut().and_then(|v| v.remove("failure_claim")) {
        data["repair"]["failure_claim"] = claim;
    }
    data["repair"]["recurred_at"] = json!(at);
    set_aside(data);
    data["status"] = json!("classified");
    true
}

/// The repair of this round is over. What follows, if anything, is a round of its own.
pub(super) fn set_aside(data: &mut Value) {
    let ended = data.as_object_mut().expect("finding").remove("repair");
    let Some(ended) = ended.filter(Value::is_object) else {
        return;
    };
    if !data["repairs"].is_array() {
        data["repairs"] = json!([]);
    }
    data["repairs"].as_array_mut().expect("repairs").push(ended);
}

/// The place worked again without the trouble. Returns whether this changed the finding. A
/// record may be read more than once, so only uses later than the last counted one are new.
pub(super) fn worked(data: &mut Value, uses: &[u64]) -> bool {
    let repair = &data["repair"];
    let Some(since) = repair["deployed_at"].as_u64() else {
        return false;
    };
    let since = repair["last_use"].as_u64().unwrap_or(since);
    let new: BTreeSet<_> = uses.iter().filter(|at| **at > since).collect();
    let Some(last) = new.last().filter(|_| data["status"] == "watching") else {
        return false;
    };
    let clean = data["repair"]["clean"].as_u64().unwrap_or(0) + new.len() as u64;
    data["repair"]["last_use"] = json!(last);
    data["repair"]["clean"] = json!(clean);
    if clean >= CLEAN_USES {
        data["status"] = json!("closed");
    }
    true
}

/// Count distinct subsequent business work, never another execution of the
/// same task. Keep the evidence bounded by the observation threshold.
pub(super) fn confirmed_work(
    data: &mut Value,
    run: &ConfigurationRecord,
    at: u64,
    image: Option<(&str, u64)>,
) -> bool {
    let repair = &data["repair"];
    let proof = &repair["proof"];
    let subject = &proof["subject"];
    let Some(owner) = run.data["owner_id"].as_str().filter(|s| !s.is_empty()) else {
        return false;
    };
    if data["status"] != "watching"
        || proof["first_use"] == run.id
        || run.created_at <= repair["deployed_at"].as_u64().unwrap_or(u64::MAX)
        || at < run.created_at
        || run.refs.contains_key("improvement_request")
        || run.refs.contains_key("improvement_evaluation")
    {
        return false;
    }
    if let Some(host) = subject["host"].as_str() {
        if !image.is_some_and(|(digest, since)| digest == host && run.created_at > since) {
            return false;
        }
    } else {
        // Only the admission of a complete, package-bound delivery can
        // establish this link. Replanning invalidates it, even for the same owner.
        let frozen = run.refs.get("sampled_delivery").is_some_and(|proof| {
            proof["revision"].is_string()
                && proof["revision"] == run.data["active_plan_revision_id"]
                && proof["workflow"] == subject["workflow"]
        });
        if !subject["workflow"].is_string()
            || (run.data["workflow_ref"] != subject["workflow"] && !frozen)
        {
            return false;
        }
        if subject["skill"].is_string() {
            let Some(agent) = subject["agent"].as_str() else {
                return false;
            };
            if !run.data["steps"].as_array().is_some_and(|steps| {
                steps.iter().any(|step| {
                    step["agent_revision_id"] == agent
                        && step["step"] == subject["step"]
                        && step["status"] == "completed"
                })
            }) {
                return false;
            }
        }
    }
    let mut evidence = repair["confirmed_runs"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if evidence
        .iter()
        .any(|r| r["owner_id"] == owner || r["instance_id"] == run.id)
    {
        return false;
    }
    evidence.push(json!({"owner_id":owner,"instance_id":run.id,"at":at,"workflow_ref":run.data["workflow_ref"]}));
    let n = evidence.len() as u64;
    data["repair"]["confirmed_runs"] = json!(evidence);
    data["repair"]["last_use"] = json!(at);
    data["repair"]["clean"] = json!(n);
    if n >= CLEAN_USES {
        data["status"] = json!("closed");
    }
    true
}

/// The steps of a repair a person takes on the finding itself.
pub(super) fn decided(data: &mut Value, step: triage::RepairStep, operator: &Value) -> Result<()> {
    use triage::RepairStep::*;
    match step {
        HandOver {
            project_id,
            request_id,
            digest,
        } => {
            require(
                repairable(data),
                "只有已归类为平台或流程、且需要修复的问题可以转交",
            )?;
            require(
                !project_id.is_empty()
                    && request_id.starts_with(&format!("{REQUEST}:"))
                    && digest.len() == 64,
                "请填写接收项目返回的改进请求",
            )?;
            data["repair"] = json!({"round":round(data),"project_id":project_id,
                "request_id":request_id,"digest":digest,"at":now(),"by":operator});
            data["status"] = json!("repairing");
        }
        Deployed { version } => {
            // Corrected in the source without a request to another project: this round starts here.
            if correctable(data) {
                data["repair"] = json!({"round":round(data),"at":now(),"by":operator});
            } else {
                require(data["status"] == "repairing", "问题没有正在进行的修复")?;
            }
            require(
                !version.trim().is_empty() && version.len() <= 256,
                "请写明修复所在的版本或提交",
            )?;
            data["repair"]["version"] = json!(version.trim());
            data["repair"]["deployed_at"] = json!(now());
            data["repair"]["clean"] = json!(0);
            data["status"] = json!("watching");
        }
        Close { reason } => {
            require(
                matches!(
                    data["status"].as_str(),
                    Some("repairing" | "repair_blocked" | "watching")
                ),
                "问题没有正在进行的修复",
            )?;
            require(
                !reason.trim().is_empty() && reason.len() <= 2048,
                "请写明结束观察的理由",
            )?;
            data["repair"]["closed"] = json!({"at":now(),"by":operator,"reason":reason.trim()});
            data["status"] = json!("closed");
        }
        Return { reason } => {
            require(
                matches!(
                    data["status"].as_str(),
                    Some("repairing" | "repair_blocked")
                ),
                "只有正在修复或修复已停止的问题可以退回待处理",
            )?;
            require(
                !reason.trim().is_empty() && reason.len() <= 2048,
                "请写明退回的理由",
            )?;
            data["repair"]["returned"] = json!({"at":now(),"by":operator,"reason":reason.trim()});
            set_aside(data);
            data["status"] = json!("classified");
        }
    }
    Ok(())
}

impl Engine {
    /// The issue a person hands over, with its digest. `None` while nothing is to repair.
    pub(super) fn finding_issue(
        &self,
        project: &str,
        id: &str,
        data: &Value,
        bundle: &Value,
    ) -> Result<Option<Value>> {
        if !repairable(data) {
            return Ok(None);
        }
        let words = |key: &str| evidence::plain(data[key].as_str().unwrap_or_default());
        let mut issue = json!({"schema_version":SCHEMA,
            "source":{"project_id":project,"finding_id":id,"round":round(data)},
            "category":data["category"],"signal":data["signal"],"place":data["place"],
            "form":words("form"),"count":data["count"],"cause":words("cause"),
            "proposal":words("proposal"),"judged_by":data["judged"]["by"],"evidence":bundle});
        if links::grouped(data) {
            issue["members"] = json!(self.member_issues(project, data)?);
        }
        let digest = configuration_hash(&issue);
        Ok(Some(json!({"issue":issue,"digest":digest})))
    }

    /// Turns an accepted issue into one request of the chosen policy. The same round of the
    /// same finding gives the same request, so a repeated command starts nothing twice.
    pub(super) fn accept_issue(
        &self,
        project: &str,
        target: &str,
        acceptance: Acceptance,
        command: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        let mut digest = configuration_hash(&acceptance.issue);
        require(digest == acceptance.digest, "转交内容与确认的摘要不符")?;
        let issue: Issue = serde_json::from_value(acceptance.issue.clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        require(
            issue.schema_version == SCHEMA
                && issue.source.round > 0
                && issue
                    .source
                    .finding_id
                    .starts_with(&format!("{}:", observer::FINDING))
                && !issue.cause.trim().is_empty()
                && matches!(issue.category, Category::Platform | Category::Process),
            "只有平台类和流程类问题可以转交修复",
        )?;
        let stored = one(
            self.store.as_ref(),
            "governance",
            &policy_key(project, target),
        )?;
        if stored.value.is_none() || command.expected_revision != Some(stored.revision) {
            return Err(err("revision_conflict", "接收策略不存在或已更新，请刷新"));
        }
        let policy: ImprovementPolicy = restored(self, &stored)?.decode()?;
        require(
            policy.enabled
                && policy.matching.accepts_findings()
                && policy.platform.is_some()
                && !policy.matching.expired(now()),
            "所选策略没有启用，或没有授权接收问题",
        )?;
        let source = &issue.source;
        let identity = identity(&source.project_id, &source.finding_id, source.round);
        let id = format!("{REQUEST}:{identity}");
        let existing = one(self.store.as_ref(), "governance", &id)?;
        let provenance = context.prepare_record("workflow.improvement.experience", command);
        let mut reads = vec![ResourceVersion {
            resource: provenance.resource.clone(),
            revision: 0,
        }];
        let mut changes = vec![];
        let mut feedback_request_id = None;
        if existing.value.is_some() {
            let original = restored(self, &existing)?;
            let accepted = &original.data;
            // The first acceptance of a round stands. When the source never recorded it and
            // the issue moved on since, the answer names what was accepted, by its digest,
            // so the source can still record that. Nothing new is accepted with it.
            let same = accepted["origin"]["digest"] == digest
                && accepted["origin"]["issue"] == acceptance.issue
                && accepted["granted_policy_revision"] == stored.revision;
            if accepted["origin"]["kind"] != "finding_repair"
                || accepted["policy_ref"] != stored.resource.id
                || !same && acceptance.reconcile_feedback_revision.is_some()
            {
                return Err(err(
                    "revision_conflict",
                    "本轮问题已按另一策略或不同材料接收，请核对原改进请求",
                ));
            }
            digest = text(&accepted["origin"], "digest")?;
            // Once an immutable pack has replaced the hot rows, witness the
            // pack itself. This also protects an ordinary duplicate receipt.
            let archive = if let (Some(work), Some(root)) = (
                accepted["delivery_work"]["id"].as_str(),
                accepted["delivery_execution_id"].as_str(),
            ) {
                let pack = one(
                    self.store.as_ref(),
                    "work_archive",
                    &json!([project, work, root]).to_string(),
                )?;
                pack.value.is_some().then_some(pack)
            } else {
                None
            };
            reads.push(version(archive.as_ref().unwrap_or(&existing)));
            if let Some(revision) = acceptance.reconcile_feedback_revision {
                require(archive.is_some(), "请等待原交付归档后再核对反馈")?;
                feedback_request_id = Some(self.reconcile_feedback(
                    &original,
                    revision,
                    &stored,
                    &provenance.resource.id,
                    &mut reads,
                    &mut changes,
                )?);
            }
        } else {
            require(
                acceptance.reconcile_feedback_revision.is_none(),
                "原转交不存在，不能补发反馈",
            )?;
            let catalog = self.store.configuration_snapshot()?;
            require(
                policy.selection_ref.as_deref()
                    == Some(adoption::current(&catalog.state, project)?.id.as_str()),
                "接收项目配置已变化，请确认当前设置并重新授权转交",
            )?;
            reads.push(ResourceVersion {
                resource: ResourceKey::new("catalog_clock", "configuration"),
                revision: catalog.revision,
            });
            let origin = json!({"kind":"finding_repair","issue":acceptance.issue,"digest":digest,
                "requirements":requirements(issue.category,policy.release().is_some()),
                "accepted_by":context.operator_identity(),
                "command_context":provenance.resource.id});
            let finding = &source.finding_id;
            let (change, guards) =
                self.improvement_request(&(stored, policy), &identity, &origin, finding, finding)?;
            reads.extend(guards);
            changes.push(change);
        }
        let mut result = json!({"request_id":id,"digest":digest,
            "created":existing.value.is_none(),"command_context":provenance.resource.id});
        if let Some(feedback) = feedback_request_id {
            result["feedback_request_id"] = json!(feedback);
        }
        changes.push(provenance);
        Ok(self
            .store
            .commit_changes(&PreparedChangeSet {
                command_id: command.command_id.clone(),
                fingerprint: fingerprint.to_owned(),
                read_set: ReadSet::new(reads)?,
                changes,
                result,
                time: now() as i64,
            })?
            .result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use triage::RepairStep;

    #[test]
    fn verified_observation_requires_the_new_image_and_three_distinct_owners() {
        let mut finding = json!({"status":"watching","repair":{"deployed_at":11,"proof":{"subject":{"host":"image"}}}});
        let mut run = record(
            "workflow_instance",
            "run".into(),
            Scope::project("p"),
            "business".into(),
            1,
            None,
            json!({"owner_id":"a","workflow_ref":"w:1"}),
            false,
        );
        run.created_at = 12;
        assert!(!confirmed_work(&mut finding, &run, 14, None));
        assert!(!confirmed_work(&mut finding, &run, 14, Some(("wrong", 10))));
        assert!(!confirmed_work(&mut finding, &run, 14, Some(("image", 13))));
        let image = Some(("image", 10));
        assert!(confirmed_work(&mut finding, &run, 14, image));
        run.id = "retry".into();
        assert!(!confirmed_work(&mut finding, &run, 15, image));
        for owner in ["b", "c"] {
            assert_eq!(finding["status"], "watching");
            run.id = owner.into();
            run.data["owner_id"] = json!(owner);
            assert!(confirmed_work(&mut finding, &run, 16, image));
        }
        assert_eq!(finding["status"], "closed");
        assert_eq!(finding["repair"]["clean"], 3);
    }

    #[test]
    fn planned_delivery_has_to_retain_the_admitted_revision_for_each_observation() {
        let mut finding = json!({"status":"watching","repair":{"deployed_at":10,"proof":{"subject":{"workflow":"workflow:2"}}}});
        let mut run = record(
            "workflow_instance",
            "work".into(),
            Scope::project("p"),
            "business".into(),
            1,
            None,
            json!({"owner_id":"a","workflow_ref":"runtime-plan-a:1","active_plan_revision_id":"plan-2"}),
            false,
        );
        run.created_at = 12;
        assert!(!confirmed_work(&mut finding, &run, 14, None));
        run.refs.insert(
            "sampled_delivery".into(),
            json!({"workflow":"workflow:2","revision":"plan-1"}),
        );
        assert!(!confirmed_work(&mut finding, &run, 14, None));
        run.refs.insert(
            "sampled_delivery".into(),
            json!({"workflow":"workflow:1","revision":"plan-2"}),
        );
        assert!(!confirmed_work(&mut finding, &run, 14, None));
        run.refs.insert(
            "sampled_delivery".into(),
            json!({"workflow":"workflow:2","revision":"plan-2"}),
        );
        // Emulate the column store. A wire field outside refs is lost on
        // INSERT even though direct in-memory serialization still sees it.
        let stored = run.to_storage();
        assert_eq!(
            stored["refs"]["sampled_delivery"],
            run.refs["sampled_delivery"]
        );
        assert!(stored.get("sampled_delivery").is_none());
        let run = ConfigurationRecord::from_storage(stored).unwrap();
        assert!(confirmed_work(&mut finding, &run, 14, None));
        assert!(!confirmed_work(&mut finding, &run, 15, None));
    }

    #[test]
    fn skill_observations_require_the_exact_step_and_agent_on_the_new_root() {
        let mut finding = json!({"status":"watching","repair":{"deployed_at":10,"proof":{
            "subject":{"skill":"method:2","agent":"role:2","step":"check","workflow":"work:2"}}}});
        let mut run = record(
            "workflow_instance",
            "run".into(),
            Scope::project("p"),
            "business".into(),
            1,
            None,
            json!({
            "owner_id":"a","workflow_ref":"work:1","steps":[{"step":"check","agent_revision_id":"role:1","status":"completed"}]}),
            false,
        );
        run.created_at = 12;
        assert!(!confirmed_work(&mut finding, &run, 14, None));
        run.data["workflow_ref"] = json!("work:2");
        assert!(!confirmed_work(&mut finding, &run, 14, None));
        run.data["steps"][0]["agent_revision_id"] = json!("role:2");
        assert!(confirmed_work(&mut finding, &run, 14, None));
    }

    fn classified() -> Value {
        json!({"status":"classified","disposition":"repair","category":"platform",
            "signal":"call_refused","place":"tool:spec.lint","count":4})
    }
    fn hand_over() -> RepairStep {
        RepairStep::HandOver {
            project_id: "p2".into(),
            request_id: format!("{REQUEST}:1"),
            digest: "a".repeat(64),
        }
    }

    #[test]
    fn only_platform_and_process_troubles_that_need_a_repair_are_handed_over() {
        for (key, value) in [
            ("category", "agent"),
            ("category", "external"),
            ("category", "unknown"),
            ("disposition", "none"),
            ("status", "observing"),
        ] {
            let mut data = classified();
            data[key] = json!(value);
            assert!(
                decided(&mut data, hand_over(), &Value::Null).is_err(),
                "{value}"
            );
        }
        let mut data = classified();
        decided(&mut data, hand_over(), &Value::Null).unwrap();
        assert_eq!(data["status"], "repairing");
        assert!(decided(&mut data, hand_over(), &Value::Null).is_err());
    }

    #[test]
    fn closing_without_deployment_does_not_claim_a_release_or_hide_new_failures() {
        let mut data = classified();
        decided(&mut data, hand_over(), &Value::Null).unwrap();
        let close = RepairStep::Close {
            reason: "停止本轮修复".into(),
        };
        decided(&mut data, close, &Value::Null).unwrap();
        assert!(data["repair"].get("deployed_at").is_none());
        let at = data["repair"]["closed"]["at"].as_u64().unwrap();
        recurred(&mut data, at - 1);
        assert_eq!(data["status"], "closed");
        recurred(&mut data, at + 1);
        assert_eq!(data["status"], "classified");
        assert_eq!(round(&data), 2);
    }

    #[test]
    fn a_stopped_repair_can_be_handed_over_again_as_a_new_round() {
        let back = || RepairStep::Return {
            reason: "接收项目的请求已停止".into(),
        };
        let mut data = classified();
        assert!(decided(&mut data, back(), &Value::Null).is_err());
        decided(&mut data, hand_over(), &Value::Null).unwrap();
        let first = identity("p", "f", round(&data));
        decided(&mut data, back(), &Value::Null).unwrap();
        assert_eq!(data["status"], "classified");
        assert!(data["repairs"][0]["returned"]["reason"].is_string());
        // The round names the request, so the next hand-over is not answered by the stopped one.
        assert_ne!(first, identity("p", "f", round(&data)));
        decided(&mut data, hand_over(), &Value::Null).unwrap();
        assert_eq!(data["repair"]["round"], 2);
        let version = "abc123".to_owned();
        decided(&mut data, RepairStep::Deployed { version }, &Value::Null).unwrap();
        assert!(decided(&mut data, back(), &Value::Null).is_err());
    }

    #[test]
    fn a_repair_closes_after_clean_uses_and_reopens_when_the_trouble_returns() {
        let mut data = classified();
        decided(&mut data, hand_over(), &Value::Null).unwrap();
        // Still the old version: neither a use nor a trouble says anything about the repair.
        assert!(!worked(&mut data, &[u64::MAX]));
        recurred(&mut data, u64::MAX);
        assert_eq!(data["status"], "repairing");
        let version = "abc123".to_owned();
        decided(&mut data, RepairStep::Deployed { version }, &Value::Null).unwrap();
        let since = data["repair"]["deployed_at"].as_u64().unwrap();
        assert!(!worked(&mut data, &[since - 1]));
        recurred(&mut data, since - 1);
        assert!(worked(&mut data, &[since + 1, since + 2]));
        assert!(!worked(&mut data, &[since + 1, since + 2]), "read twice");
        assert_eq!(data["status"], "watching");
        assert!(worked(&mut data, &[since + 3]));
        assert_eq!(data["status"], "closed");
        recurred(&mut data, since + 4);
        assert_eq!(data["status"], "classified");
        assert!(data["repair"].is_null());
        assert_eq!(data["repairs"][0]["version"], "abc123");
        assert_eq!(round(&data), 2);
    }

    #[test]
    fn a_process_repair_has_to_cover_who_writes_and_who_checks() {
        let both = |category| {
            requirements(category, false)
                .iter()
                .any(|line| line.contains("生产方和检查方"))
        };
        assert!(both(Category::Process));
        assert!(!both(Category::Platform));
        assert!(
            requirements(Category::Platform, true)
                .iter()
                .any(|line| line.contains("明确批准后合入并同步"))
        );
        assert!(
            requirements(Category::Platform, false)
                .iter()
                .any(|line| line.contains("由该流程自己的批准步骤决定"))
        );
    }
}
