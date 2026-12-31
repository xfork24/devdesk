//! A standing local grant is independent of the diagnosis. The source finding and
//! the receiver share one project transaction. No background operator is impersonated.
use super::*;

pub(super) const CLAIM: &str = "improvement_failure_claim";
const IN_REPAIR: &str = "同一根因的问题正在修复，平台不会再立一次项";
pub(super) fn failure_key(id: &str) -> String {
    format!("{CLAIM}:{id}")
}

fn attaches(source: &Value, claim: &Value, request: &Value, id: &str) -> bool {
    source["status"] == "attached"
        && source["origin"]["kind"] == "workflow_failure"
        && source["origin"]["execution_id"] == claim["execution_id"]
        && source["request_id"] == id
        && source["cause_id"].is_string()
        && source["cause_id"] == request["cause_id"]
}

// A stopped local request cannot acquire a deployment receipt later. Keep
// its identity on the finding, without re-routing the same observation.
fn record_stop(data: &mut Value, request: &ConfigurationRecord) -> bool {
    if data["status"] != "repairing"
        || data["repair"]["by"]["kind"] != "project_policy"
        || data["repair"]["request_id"] != request.id
        || request.data["status"] != "blocked"
    {
        return false;
    }
    data["status"] = json!("repair_blocked");
    data["repair"]["stop"] = json!({
        "request_revision":request.revision,
        "reason_code":request.data["reason_code"],
    });
    true
}

fn applied(data: &Value) -> Option<&str> {
    if data["status"] != "finished"
        || !data["feedback_output"]["output_id"].is_string()
        || !data["use_receipt"].is_object()
    {
        return None;
    }
    let candidate = data["candidate_ref"].as_str().filter(|v| !v.is_empty())?;
    match data["outcome"].as_str()? {
        "rerun_confirmed"
            if data["use_receipt"]["passed"] == true
                && data["release"]["adoption"]["subject"] == candidate
                && data["release"]["rerun"]["subject"] == candidate
                && data["release"]["candidate"]["sha256"] == candidate =>
        {
            data["release"]["candidate"]["source"].as_str()
        }
        "accepted" => {
            let receipt = &data["use_receipt"];
            if data["adoption"]["recheck_original"] == true
                && (data["recheck_receipt"]["passed"] != true
                    || data["recheck_receipt"][if data["adoption"]["skill_ref"].is_string() {
                        "skill_ref"
                    } else {
                        "workflow_ref"
                    }] != candidate
                    || data["recheck_receipt"]["run_id"] == receipt["run_id"])
            {
                return None;
            }
            let field = if data["adoption"]["skill_ref"].is_string() {
                "skill_ref"
            } else {
                "workflow_ref"
            };
            let matched = receipt["passed"] == true
                || (receipt.get("passed").is_none()
                    && receipt["decision_id"].is_string()
                    && receipt["decision_id"] == data["use_decision_id"]);
            (matched
                && receipt["run_id"].is_string()
                && receipt[field] == candidate
                && data["adoption"][field] == candidate)
                .then_some(candidate)
        }
        _ => None,
    }
}

// Explain only a provable stop. Passing this check does not imply that
// source binding, reproduction or an independent pair evaluation succeeded.
fn source_block(data: &Value, delegation: &Value) -> Option<&'static str> {
    if !repair::repairable(data) {
        return Some("此事项不符合源码修复条件");
    }
    let opened = if repair::round(data) > 1 {
        &data["last"]
    } else {
        &data["first"]
    };
    if opened.as_u64().unwrap_or(0) <= delegation["route_since"].as_u64().unwrap_or(u64::MAX) {
        return Some("本轮问题发生在自动转交授权之前，不能追溯立项");
    }
    if discovery::discovery_grant(delegation) {
        if data["category"] == "process" {
            return Some(
                "本机源码授权只验证平台能力目录。此流程问题未关联可独立验证的交接失败，尚未自动立项",
            );
        }
        if data["signal"] != "call_refused"
            || !data["place"]
                .as_str()
                .is_some_and(|s| s.starts_with("tool:"))
        {
            return Some("当前源码授权只覆盖平台调用拒绝后的能力目录检查，此问题尚未自动立项");
        }
    }
    None
}

impl Engine {
    fn source_grant(
        &self,
        project: &str,
        settings: &RsiPreferences,
    ) -> Result<Option<matching::Policy>> {
        let grant = one(
            self.store.as_ref(),
            "governance",
            &policy_key(project, receiver::RECEIVER),
        )?;
        Ok(
            if settings.observe
                && grant.value.is_some()
                && settings.diagnose
                && !settings.repaired_elsewhere(project)
            {
                let policy: ImprovementPolicy = restored(self, &grant)?.decode()?;
                (policy.enabled
                    && policy.matching.auto_route
                    && !policy.matching.expired(now())
                    && !policy.proposer_outdated()?)
                .then_some((grant, policy))
            } else {
                None
            },
        )
    }

    /// Why this project is not the one that holds the source of the finding.
    fn held_elsewhere(&self, project: &str, data: &Value) -> Result<Option<String>> {
        let Some(reader) = &self.domain_reader else {
            return Ok(None);
        };
        match reader.check_source_project(project, data["category"].as_str().unwrap_or_default()) {
            Ok(()) => Ok(None),
            Err(error) if error.retryable_conflict() => Err(error),
            Err(error) => Ok(Some(error.message)),
        }
    }

    pub(super) fn describe_source_blocks(&self, project: &str, items: &mut [Value]) -> Result<()> {
        let mut pending = items
            .iter_mut()
            .filter(|v| repair::repairable(&v["data"]))
            .peekable();
        if pending.peek().is_none() {
            return Ok(());
        }
        let settings = self.rsi_preferences(project)?;
        let grant = self.source_grant(project, &settings)?;
        for row in pending {
            let reason = match grant.as_ref().and_then(|(_, p)| p.delegation.as_ref()) {
                Some(auth) => match source_block(&row["data"], auth) {
                    Some(reason) => Some(reason.to_owned()),
                    None if self.cause_in_repair(project, &row["data"])? => Some(IN_REPAIR.into()),
                    None => self.held_elsewhere(project, &row["data"])?,
                },
                None => Some(
                    "当前没有生效的本项目源码自动转交授权，或授权内容已过期，尚未自动立项".into(),
                ),
            };
            if let Some(reason) = reason {
                row["source_block"] = json!({"reason":reason});
            }
        }
        Ok(())
    }

    pub(super) fn route_local_findings(&self) -> Result<()> {
        let Some(project) = self.store.project_id() else {
            return Ok(());
        };
        let prefs = one(
            self.store.as_ref(),
            "governance",
            &format!("rsi_preferences:{project}"),
        )?;
        let settings: RsiPreferences = if prefs.value.is_some() {
            restored(self, &prefs)?.decode()?
        } else {
            RsiPreferences::default()
        };
        if !settings.observe {
            return Ok(());
        }
        // Revocation stops new work. It cannot invalidate an already recorded
        // attribution, or keep a completed request from reporting its outcome.
        let authorized = self.source_grant(&project, &settings)?;
        for status in ["repairing", "classified"] {
            let cursor = format!("improvement-route:{status}");
            let after = self.runtime_callback_cursors.lock().remove(&cursor);
            let page =
                self.store
                    .runtime_record_page(observer::FINDING, status, after.as_deref())?;
            if let Some(next) = page.next_after {
                self.runtime_callback_cursors.lock().insert(cursor, next);
            }
            for id in page.ids {
                let row = one(self.store.as_ref(), "governance", &id)?;
                let data = restored(self, &row)?.data;
                if data["status"] != status {
                    continue;
                }
                let progress = if status == "repairing" {
                    self.observe_applied_request(&project, &row, data)
                } else {
                    self.route_one(&project, authorized.as_ref(), &prefs, &row, data)
                };
                if let Err(e) = progress
                    && !e.retryable_conflict()
                {
                    eprintln!("improvement route {id}: {}", e.code);
                }
            }
        }
        Ok(())
    }

    fn route_one(
        &self,
        project: &str,
        grant: Option<&matching::Policy>,
        prefs: &ResourceSnapshot,
        row: &ResourceSnapshot,
        mut data: Value,
    ) -> Result<()> {
        if data["disposition"] != "repair"
            || data["signal"] == "result_unknown"
            || data["signal"] == "operator_stepped_in"
            || !matches!(
                data["category"].as_str(),
                Some("platform" | "process" | "agent")
            )
        {
            return Ok(());
        }
        let mut reads = vec![version(prefs)];
        let mut changes = vec![];
        let finding = &row.resource.id;
        let (request_id, digest, source, authority) = if data["failure_claim"].is_object() {
            let claim = &data["failure_claim"];
            // No fallback when a more specific grant is waiting for a decision or cooldown.
            let Some([request]) = claim["requests"].as_array().map(Vec::as_slice) else {
                return Ok(());
            };
            let Some(id) = request.as_str() else {
                return Ok(());
            };
            let existing = one(self.store.as_ref(), "governance", id)?;
            if existing.value.is_none() {
                return Ok(());
            }
            let request = restored(self, &existing)?;
            if request.scope != Scope::project(project)
                || request.r#type != REQUEST
                || request.data["policy"]["diagnosis"].is_object()
                || !claim["execution_id"].is_string()
                || !request.data["policy"]["delegation"]["command_context"].is_string()
            {
                return Ok(());
            }
            if request.data["origin"]["execution_id"] != claim["execution_id"] {
                // A repeated execution attaches to the open request for its cause.
                // Prove the link from the immutable source, never from the cursor alone.
                let mut linked = false;
                for source in claim["sources"].as_array().into_iter().flatten() {
                    let Some(key) = source.as_str() else { continue };
                    let row = one(self.store.as_ref(), "governance", key)?;
                    if row.value.is_none() {
                        continue;
                    }
                    let evidence = restored(self, &row)?;
                    if evidence.r#type == sources::SOURCE
                        && evidence.scope == request.scope
                        && attaches(&evidence.data, claim, &request.data, id)
                    {
                        reads.push(version(&row));
                        linked = true;
                        break;
                    }
                }
                if !linked {
                    return Ok(());
                }
            }
            reads.push(version(&existing));
            (
                id.to_owned(),
                configuration_hash(claim),
                "failure_policy",
                json!({"kind":"project_policy","policy_revision":request.data["granted_policy_revision"],
                "command_context":request.data["policy"]["delegation"]["command_context"]}),
            )
        } else {
            let Some(grant) = grant else { return Ok(()) };
            let (stored, policy) = grant;
            let delegation = policy
                .delegation
                .as_ref()
                .ok_or_else(|| err("storage", "自动转交缺少授权"))?;
            if source_block(&data, delegation).is_some()
                || self.cause_in_repair(project, &data)?
                || self.held_elsewhere(project, &data)?.is_some()
            {
                return Ok(());
            }
            let snapshot = self.store.configuration_snapshot()?;
            let selected = adoption::current(&snapshot.state, project)?;
            if policy.selection_ref.as_ref() != Some(&selected.id)
                || selected.data["orchestration"]["mode"] != "agent-auto"
            {
                return Ok(());
            }
            let target = policy
                .platform
                .as_ref()
                .ok_or_else(|| err("storage", "缺少源码交付目标"))?;
            target.binding(self, project)?;
            let derived;
            let grant = if policy.source_scope() {
                let Some(bound) = self.discovery_policy(project, policy, &data, finding)? else {
                    return Ok(());
                };
                derived = (stored.clone(), bound);
                &derived
            } else {
                grant
            };
            let bundle = self.finding_evidence(project, &data)?;
            let Some(offer) = self.finding_issue(project, finding, &data, &bundle)? else {
                return Ok(());
            };
            let digest = text(&offer, "digest")?;
            let identity = repair::identity(project, finding, repair::round(&data));
            let category = serde_json::from_value(data["category"].clone())
                .map_err(|_| err("storage", "未知修复类型"))?;
            let origin = json!({"kind":"finding_repair","issue":offer["issue"],"digest":digest,
                "requirements":repair::requirements(category,policy.release().is_some()),"automatic":true,
                "command_context":delegation["command_context"]});
            let (change, guards) =
                self.improvement_request(grant, &identity, &origin, finding, finding)?;
            if one(self.store.as_ref(), "governance", &change.resource.id)?
                .value
                .is_some()
            {
                return Ok(());
            }
            reads.push(ResourceVersion {
                resource: ResourceKey::new("catalog_clock", "configuration"),
                revision: snapshot.revision,
            });
            let [_policy, new_request] = guards;
            reads.push(version(stored));
            reads.push(new_request);
            let id = change.resource.id.clone();
            changes.push(change);
            (
                id,
                digest,
                "source_repair",
                json!({"kind":"project_policy","policy_revision":stored.revision,
                "command_context":delegation["command_context"]}),
            )
        };
        data["repair"] = json!({"round":repair::round(&data),"project_id":project,"request_id":request_id,
            "digest":digest,"at":now(),"by":authority,"route":source});
        data["status"] = json!("repairing");
        if source == "source_repair" {
            let members = self.joined_members(project, &data)?;
            self.member_changes(project, members, &mut reads, &mut changes)?;
        }
        self.save_finding(project, row, data, reads, changes)
    }

    fn observe_applied_request(
        &self,
        project: &str,
        row: &ResourceSnapshot,
        mut data: Value,
    ) -> Result<()> {
        let repair = &data["repair"];
        if repair["project_id"] != project || repair["by"]["kind"] != "project_policy" {
            return Ok(());
        }
        let id = text(repair, "request_id")?;
        let stored = one(self.store.as_ref(), "governance", &id)?;
        if stored.value.is_none() {
            return Ok(());
        }
        let request = restored(self, &stored)?;
        if request.scope != Scope::project(project) || request.r#type != REQUEST {
            return Ok(());
        }
        if record_stop(&mut data, &request) {
            return self.save_finding(project, row, data, vec![version(&stored)], vec![]);
        }
        let Some(revision) = applied(&request.data) else {
            return Ok(());
        };
        let facts = &request.data;
        let subject = if facts["outcome"] == "rerun_confirmed" {
            // Start the process-local witness before any future run can count.
            let _ = self.artifacts.host_image();
            json!({"host":facts["candidate_ref"]})
        } else {
            json!({"workflow":facts["adoption"]["workflow_ref"],
                "agent":facts["adoption"]["agent_ref"],"skill":facts["adoption"]["skill_ref"],
                "step":facts["policy"]["skill"]["evaluation_step"]})
        };
        let actor = json!({"kind":"verified_use","request_id":id,"request_revision":request.revision,
            "feedback":facts["feedback_output"]["output_id"], "subject":subject,
            "first_use":facts["use_receipt"]["run_id"]});
        repair::decided(
            &mut data,
            triage::RepairStep::Deployed {
                version: revision.into(),
            },
            &actor,
        )?;
        data["repair"]["proof"] = actor;
        self.save_finding(project, row, data, vec![version(&stored)], vec![])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_blocked_request_stops_its_own_finding_without_claiming_deployment() {
        let mut finding = json!({"status":"repairing","repair":{"by":{"kind":"project_policy"},
            "request_id":"local","round":1}});
        let mut request = record(
            REQUEST,
            "project".into(),
            Scope::project("project"),
            "request".into(),
            1,
            None,
            json!({"status":"awaiting_release"}),
            false,
        );
        request.id = "local".into();
        assert!(!record_stop(&mut finding, &request));
        request.data = json!({"status":"blocked","reason_code":"not_reproduced"});
        request.id = "other".into();
        assert!(!record_stop(&mut finding, &request));
        request.id = "local".into();
        assert!(record_stop(&mut finding, &request));
        assert_eq!(finding["status"], "repair_blocked");
        assert_eq!(finding["repair"]["stop"]["reason_code"], "not_reproduced");
        assert_eq!(finding["repair"]["request_id"], "local");
        assert!(finding["repair"]["deployed_at"].is_null());
        assert!(!repair::repairable(&finding));
        assert!(!record_stop(&mut finding, &request));
    }

    #[test]
    fn classified_repairs_report_the_exact_source_scope_without_widening_it() {
        let mut finding = json!({"category":"process","signal":"rework","place":"step:review",
            "status":"classified","disposition":"repair","first":11,"last":20});
        let mut grant = json!({"source_scope":"handler_rpc_discovery","route_since":10});
        assert!(source_block(&finding, &grant).unwrap().contains("流程"));
        assert!(source_block(&finding, &json!({"route_since":10})).is_none());
        finding["category"] = json!("platform");
        assert!(source_block(&finding, &grant).unwrap().contains("调用拒绝"));
        finding["signal"] = json!("call_refused");
        finding["place"] = json!("tool:reader");
        assert!(source_block(&finding, &grant).is_none());
        grant["route_since"] = json!(11);
        assert!(source_block(&finding, &grant).unwrap().contains("追溯"));
        finding["repairs"] = json!([{}]);
        assert!(source_block(&finding, &grant).is_none());
        finding["failure_claim"] = json!({});
        assert!(source_block(&finding, &grant).is_some());
    }

    #[test]
    fn repeated_execution_requires_the_attached_source_of_the_same_request() {
        let claim = json!({"execution_id":"repeat"});
        let request = json!({"cause_id":"cause"});
        let mut source = json!({"origin":{"execution_id":"repeat","kind":"workflow_failure"},"status":"attached","request_id":"open","cause_id":"cause"});
        assert!(attaches(&source, &claim, &request, "open"));
        assert!(!attaches(&source, &claim, &request, "other"));
        assert!(!attaches(
            &source,
            &claim,
            &json!({"cause_id":"other"}),
            "open"
        ));
        source["origin"]["execution_id"] = json!("other");
        assert!(!attaches(&source, &claim, &request, "open"));
    }
    #[test]
    fn a_reserved_failure_never_offers_another_handoff_or_lesson() {
        let mut finding = json!({"status":"classified","category":"process","disposition":"repair","failure_claim":{"requests":[]}});
        assert!(!repair::repairable(&finding));
        finding["category"] = json!("agent");
        assert!(!learn::learnable(&finding));
        finding["failure_claim"] = Value::Null;
        assert!(learn::learnable(&finding));
    }
    #[test]
    fn only_confirmed_actual_use_and_feedback_start_observation() {
        let mut data = json!({"status":"finished","candidate_ref":"new:1","feedback_output":{"output_id":"ack"},
            "adoption":{"workflow_ref":"new:1"},"outcome":"accepted",
            "use_receipt":{"run_id":"work","workflow_ref":"new:1","passed":true}});
        assert_eq!(applied(&data), Some("new:1"));
        data["adoption"] = json!({"skill_ref":"new:1"});
        assert_eq!(applied(&data), None);
        data["use_receipt"] =
            json!({"run_id":"new-business","skill_ref":"new:1","decision_id":"current"});
        assert_eq!(applied(&data), None);
        data["use_decision_id"] = json!("current");
        assert_eq!(applied(&data), Some("new:1"));
        data["use_receipt"]["passed"] = json!(false);
        assert_eq!(applied(&data), None);
        data["outcome"] = json!("delivered");
        data["use_receipt"]["passed"] = json!(true);
        data["release"] = json!({"candidate":{"sha256":"new:1","source":"revision"},
            "adoption":{"subject":"new:1"},"rerun":{"subject":"new:1"}});
        assert_eq!(applied(&data), None);
        data["outcome"] = json!("rerun_confirmed");
        assert_eq!(applied(&data), Some("revision"));
        data["feedback_output"] = Value::Null;
        assert_eq!(applied(&data), None);
    }
}
