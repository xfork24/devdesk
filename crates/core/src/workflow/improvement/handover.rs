//! Findings repaired in another project of this Host, under the standing grant of that project.
//!
//! The two projects never commit together. The receiving one answers the same round of the same
//! finding with the same request, so a handover cut off in between is simply done again. The
//! Host only carries the issue, the receipt and later the outcome from one to the other.
use super::*;

/// Who handed a finding over: the grant of the project that holds the source, not a person.
const AUTHORITY: &str = "source_grant";

/// Whether the platform reports the end of this repair itself. A source that was delivered but
/// has no release of its own still waits for a person to put it into use.
pub(super) fn followed(data: &Value) -> bool {
    let repair = &data["repair"];
    matches!(
        repair["by"]["kind"].as_str(),
        Some("project_policy" | AUTHORITY)
    ) && !repair["delivered"].is_object()
}

/// When the round to repair began.
pub(super) fn opened(data: &Value) -> u64 {
    let at = if repair::round(data) > 1 {
        &data["last"]
    } else {
        &data["first"]
    };
    at.as_u64().unwrap_or(0)
}

fn handed_over(project: &str, data: &Value) -> Option<(Id, Id)> {
    let repair = &data["repair"];
    let target = repair["project_id"].as_str().filter(|to| *to != project)?;
    let request = repair["request_id"].as_str()?;
    (data["status"] == "repairing").then(|| (target.to_owned(), request.to_owned()))
}

/// Whether another project may be asked to repair this finding.
fn offered(data: &Value) -> bool {
    repair::repairable(data)
        && !matches!(
            data["signal"].as_str(),
            Some("result_unknown" | "operator_stepped_in")
        )
}

/// Records what became of the request. Returns whether the finding did not know it yet.
pub(super) fn take_outcome(data: &mut Value, outcome: &Value) -> Result<bool> {
    if data["status"] != "repairing" {
        return Ok(false);
    }
    match outcome["kind"].as_str() {
        // Nothing was missing, so nothing is left to repair. It opens again if it comes back.
        Some("stopped") if outcome["reason_code"] == "existing_capability" => {
            data["status"] = json!("closed");
            data["repair"]["closed"] = json!({"at":now(),"reason":outcome["reason"],
                "by":{"kind":"improvement_request","id":outcome["request_id"]}});
        }
        Some("stopped") => {
            data["status"] = json!("repair_blocked");
            data["repair"]["stop"] = json!({"request_revision":outcome["request_revision"],
                "reason_code":outcome["reason_code"]});
        }
        Some("delivered") if !data["repair"]["delivered"].is_object() => {
            data["repair"]["delivered"] =
                json!({"request_revision":outcome["request_revision"],"at":now()});
        }
        Some("deployed") => {
            repair::decided(
                data,
                triage::RepairStep::Deployed {
                    version: text(outcome, "version")?,
                },
                &outcome["by"],
            )?;
            data["repair"]["proof"] = outcome["by"].clone();
        }
        _ => return Ok(false),
    }
    Ok(true)
}

impl Engine {
    /// The next findings of one status, a page at a time, each under the name of its reader.
    fn next_findings(
        &self,
        reader: &str,
        status: &str,
    ) -> Result<Vec<(Id, ResourceSnapshot, Value)>> {
        let cursor = format!("improvement-{reader}:{status}");
        let after = self.runtime_callback_cursors.lock().remove(&cursor);
        let page = self
            .store
            .runtime_record_page(observer::FINDING, status, after.as_deref())?;
        if let Some(next) = page.next_after {
            self.runtime_callback_cursors.lock().insert(cursor, next);
        }
        let mut found = vec![];
        for id in page.ids {
            let row = one(self.store.as_ref(), "governance", &id)?;
            let data = restored(self, &row)?.data;
            if data["status"] == status {
                found.push((id, row, data));
            }
        }
        Ok(found)
    }

    /// The findings of this project that another one may take, as they would leave it. `takes`
    /// names since when the project holding the source of a category accepts them, if it does.
    pub fn outgoing_findings(
        &self,
        takes: &dyn Fn(&str) -> Result<Option<u64>>,
    ) -> Result<Vec<Value>> {
        let Some(project) = self.store.project_id() else {
            return Ok(vec![]);
        };
        let settings = self.rsi_preferences(&project)?;
        if !settings.observe || !settings.diagnose {
            return Ok(vec![]);
        }
        let mut out = vec![];
        for (id, _, data) in self.next_findings("handover", "classified")? {
            if !offered(&data) || self.cause_in_repair(&project, &data)? {
                continue;
            }
            let category = text(&data, "category")?;
            let since = takes(&category)?;
            let accepted = |data: &Value| since.is_some_and(|since| opened(data) > since);
            if !accepted(&data) {
                continue;
            }
            // One cause is one request. The same finding speaks for the others every time, so a
            // handover that was cut off is repeated under the same name.
            let others = self.same_cause(&project, &data)?;
            if others.iter().any(|other| {
                other.id < id
                    && other.data["category"] == category
                    && offered(&other.data)
                    && accepted(&other.data)
            }) {
                continue;
            }
            let bundle = self.finding_evidence(&project, &data)?;
            if let Some(mut offer) = self.finding_issue(&project, &id, &data, &bundle)? {
                offer["finding_id"] = json!(id);
                offer["round"] = json!(repair::round(&data));
                offer["opened"] = json!(opened(&data));
                offer["category"] = json!(category);
                out.push(offer);
            }
        }
        Ok(out)
    }

    /// Since when this project takes the findings of others by itself. A grant that is limited
    /// to checks of its own calls, or that names an earlier configuration, takes none.
    pub fn takes_findings_since(&self) -> Result<Option<u64>> {
        Ok(self
            .standing_grant()?
            .and_then(|(_, policy)| policy.delegation?["route_since"].as_u64()))
    }

    fn standing_grant(&self) -> Result<Option<matching::Policy>> {
        let Some(project) = self.store.project_id() else {
            return Ok(None);
        };
        let settings = self.rsi_preferences(&project)?;
        let Some((stored, policy)) = self.source_grant(&project, &settings)? else {
            return Ok(None);
        };
        let snapshot = self.store.configuration_snapshot()?;
        let selected = adoption::current(&snapshot.state, &project)?;
        if let Some(target) = &policy.platform {
            match target.binding(self, &project) {
                Ok(_) => {}
                Err(error) if error.retryable_conflict() => return Err(error),
                // A package that changed needs the operator again, `receiver_view` says so.
                Err(_) => return Ok(None),
            }
        }
        Ok((!policy.source_scope()
            && policy.platform.is_some()
            && policy.delegation.is_some()
            && policy.selection_ref.as_ref() == Some(&selected.id)
            && selected.data["orchestration"]["mode"] == "agent-auto")
            .then_some((stored, policy)))
    }

    /// Turns the finding of another project into a request of this one. `None` when the grant
    /// no longer covers it. The same round always gets the request it got before.
    pub fn take_finding(&self, offer: &Value) -> Result<Option<Value>> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "需要项目"))?;
        let issue = &offer["issue"];
        let digest = text(offer, "digest")?;
        require(digest == configuration_hash(issue), "转交内容与摘要不符")?;
        let source = &issue["source"];
        let finding = text(source, "finding_id")?;
        let round = source["round"]
            .as_u64()
            .ok_or_else(|| err("invalid_params", "转交内容缺少轮次"))?;
        let identity = repair::identity(&text(source, "project_id")?, &finding, round);
        let existing = one(
            self.store.as_ref(),
            "governance",
            &format!("{REQUEST}:{identity}"),
        )?;
        if existing.value.is_some() {
            return Ok(Some(receipt(&project, &restored(self, &existing)?)?));
        }
        let Some(grant) = self.standing_grant()? else {
            return Ok(None);
        };
        let (stored, policy) = &grant;
        let Some(delegation) = &policy.delegation else {
            return Ok(None);
        };
        if offer["opened"].as_u64() <= delegation["route_since"].as_u64() {
            return Ok(None);
        }
        let category = serde_json::from_value(issue["category"].clone())
            .map_err(|_| err("invalid_params", "未知修复类型"))?;
        let origin = json!({"kind":"finding_repair","issue":issue,"digest":digest,
            "requirements":repair::requirements(category,policy.release().is_some()),"automatic":true,
            "command_context":delegation["command_context"]});
        let prefs = one(
            self.store.as_ref(),
            "governance",
            &format!("rsi_preferences:{project}"),
        )?;
        let catalog = self.store.configuration_snapshot()?;
        let (change, guards) =
            self.improvement_request(&grant, &identity, &origin, &finding, &finding)?;
        let id = change.resource.id.clone();
        let mut reads = vec![
            version(&prefs),
            ResourceVersion {
                resource: ResourceKey::new("catalog_clock", "configuration"),
                revision: catalog.revision,
            },
        ];
        reads.extend(guards);
        let fingerprint = configuration_hash(&(&id, catalog.revision, stored.revision));
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("improvement-handover:{fingerprint}"),
            fingerprint,
            read_set: ReadSet::new(reads)?,
            changes: vec![change],
            result: json!({"request_id":id}),
            time: now() as i64,
        })?;
        let accepted = restored(self, &one(self.store.as_ref(), "governance", &id)?)?;
        Ok(Some(receipt(&project, &accepted)?))
    }

    /// The finding remembers the request another project opened for it.
    pub fn finding_taken(&self, offer: &Value, receipt: &Value) -> Result<()> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "需要项目"))?;
        let row = one(
            self.store.as_ref(),
            "governance",
            &text(offer, "finding_id")?,
        )?;
        let mut data = restored(self, &row)?.data;
        // A person decided about it meanwhile. The request then belongs to no open round.
        if !repair::repairable(&data) || offer["round"] != json!(repair::round(&data)) {
            return Ok(());
        }
        let (mut reads, mut changes) = (vec![], vec![]);
        let by = json!({"kind":AUTHORITY,"policy_revision":receipt["policy_revision"],
            "command_context":receipt["command_context"]});
        repair::decided(
            &mut data,
            triage::RepairStep::HandOver {
                project_id: text(receipt, "project_id")?,
                request_id: text(receipt, "request_id")?,
                digest: text(receipt, "digest")?,
            },
            &by,
        )?;
        let members = self.joined_members(&project, &data)?;
        self.member_changes(&project, members, &mut reads, &mut changes)?;
        self.save_finding(&project, &row, data, reads, changes)
    }

    /// Asks the receiving projects how the handed over repairs ended, and records it.
    pub fn follow_handed_over(
        &self,
        ask: &dyn Fn(&str, &str) -> Result<Option<Value>>,
    ) -> Result<()> {
        let Some(project) = self.store.project_id() else {
            return Ok(());
        };
        for (_, row, mut data) in self.next_findings("handover", "repairing")? {
            if let Some((target, request)) = handed_over(&project, &data)
                && let Some(outcome) = ask(&target, &request)?
                && take_outcome(&mut data, &outcome)?
            {
                self.save_finding(&project, &row, data, vec![], vec![])?;
            }
        }
        Ok(())
    }

    /// How a request for a repair ended, as the finding it came from records it.
    pub fn finding_outcome(&self, request: &str) -> Result<Option<Value>> {
        let Some(project) = self.store.project_id() else {
            return Ok(None);
        };
        let stored = one(self.store.as_ref(), "governance", request)?;
        if stored.value.is_none() {
            return Ok(None);
        }
        let request = restored(self, &stored)?;
        if request.scope != Scope::project(&project) || request.r#type != REQUEST {
            return Ok(None);
        }
        Ok(self.repair_outcome(&request))
    }
}

fn receipt(project: &str, request: &ConfigurationRecord) -> Result<Value> {
    let origin = &request.data["origin"];
    require(origin["kind"] == "finding_repair", "改进请求不是转交的问题")?;
    Ok(
        json!({"project_id":project,"request_id":request.id,"digest":origin["digest"],
        "policy_revision":request.data["granted_policy_revision"],
        "command_context":origin["command_context"]}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repairing(kind: &str) -> Value {
        json!({"status":"repairing","repair":{"round":1,"project_id":"source","request_id":"r",
            "by":{"kind":kind}}})
    }

    #[test]
    fn a_delivered_source_waits_for_a_person_and_a_stopped_request_ends_the_repair() {
        let mut data = repairing(AUTHORITY);
        assert!(followed(&data));
        let delivered = json!({"kind":"delivered","request_revision":3});
        assert!(take_outcome(&mut data, &delivered).unwrap());
        assert!(!followed(&data), "putting it into use is left to a person");
        assert!(!take_outcome(&mut data, &delivered).unwrap(), "said once");
        let stopped = json!({"kind":"stopped","request_revision":4,"reason_code":"rejected"});
        assert!(take_outcome(&mut data, &stopped).unwrap());
        assert_eq!(data["status"], "repair_blocked");
        assert!(!take_outcome(&mut data, &stopped).unwrap());
        assert!(!followed(&repairing("operator")));
        // What exists already settles it: the finding ends, and opens again if it comes back.
        let mut data = repairing("project_policy");
        let settled = json!({"kind":"stopped","request_revision":4,"request_id":"r",
            "reason_code":"existing_capability","reason":"现有流程已覆盖"});
        assert!(take_outcome(&mut data, &settled).unwrap());
        assert_eq!(data["status"], "closed");
        assert_eq!(data["repair"]["closed"]["reason"], "现有流程已覆盖");
        let at = data["repair"]["closed"]["at"].as_u64().unwrap();
        assert!(repair::recurred(&mut data, at + 1));
        assert_eq!(data["status"], "classified");
    }

    #[test]
    fn a_release_in_use_starts_the_observation_with_its_proof() {
        let mut data = repairing(AUTHORITY);
        let by = json!({"kind":"verified_use","subject":{"host":"new"}});
        let outcome = json!({"kind":"deployed","version":"abc","by":by});
        assert!(take_outcome(&mut data, &outcome).unwrap());
        assert_eq!(data["status"], "watching");
        assert_eq!(data["repair"]["version"], "abc");
        assert_eq!(data["repair"]["proof"], by);
    }

    #[test]
    fn only_a_repair_in_another_project_is_asked_about() {
        let data = repairing("operator");
        assert!(handed_over("business", &data).is_some());
        assert!(handed_over("source", &data).is_none());
    }
}
