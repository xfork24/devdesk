//! Whose authority a silent run carries, and what a decision taken under it has to
//! prove. A person grants it once; it has no expiry and ends only when a person
//! revokes it. A decision under a grant is a manager's own act on someone's behalf:
//! it is never stored, read or shown as that person's signature.
use crate::*;
use serde_json::Value;
use std::collections::BTreeSet;

/// A decision step with this tag accepts a person only, whatever the run was granted.
/// Text after a further colon says which outside rule demands it.
pub const HUMAN_ONLY_TAG: &str = "decision-authority:human";

/// The rule that keeps a step for a person, or `None` when a grant may cover it.
pub fn human_only(tags: &[String]) -> Option<&str> {
    tags.iter().find_map(|tag| {
        let rest = tag.strip_prefix(HUMAN_ONLY_TAG)?;
        if rest.is_empty() {
            return Some("流程声明本步骤只能由人决定");
        }
        rest.strip_prefix(':').map(str::trim)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    Silent,
}

/// The run a delegated root received its authority from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantOrigin {
    pub project_id: Id,
    pub root_instance_id: Id,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalGrant {
    pub mode: ApprovalMode,
    /// Operator identity exactly as a human signature records it.
    pub granted_by: Value,
    pub granted_at: u64,
    pub request_id: Id,
    pub covers_delegations: bool,
    #[serde(default)]
    pub revoked_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_by: Option<Value>,
    /// Set only on the view a delegated root has of its delegator's grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherited_from: Option<GrantOrigin>,
}

impl ApprovalGrant {
    /// Whether the grant authorised a decision taken at `at`.
    pub fn authorises(&self, at: u64) -> bool {
        self.granted_by["subject_id"]
            .as_str()
            .is_some_and(|subject| !subject.trim().is_empty())
            && self.granted_at <= at
            && self.revoked_at.is_none_or(|revoked| at < revoked)
    }

    /// The same authority as the work delegated from `origin` sees it.
    pub fn inherited(self, origin: GrantOrigin) -> Option<Self> {
        self.covers_delegations.then(|| Self {
            inherited_from: self.inherited_from.clone().or(Some(origin)),
            ..self
        })
    }
}

/// The three parties of a silent decision, as stable agent identities.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecisionParties {
    pub producers: BTreeSet<Id>,
    pub reviewers: BTreeSet<Id>,
    pub decider: Id,
}

impl DecisionParties {
    /// The first rule of the separation of duties the parties break.
    pub fn conflict(&self) -> Option<&'static str> {
        if self.decider.trim().is_empty() {
            return Some("缺少作决定的主管身份");
        }
        if self.producers.is_empty() {
            return Some("无法确认产出岗的身份");
        }
        if self.reviewers.is_empty() {
            return Some("没有独立评审岗的结论");
        }
        if !self.producers.is_disjoint(&self.reviewers) {
            return Some("产出岗与独立评审岗是同一个 Agent");
        }
        if self.producers.contains(&self.decider) {
            return Some("产出岗与作决定的主管是同一个 Agent");
        }
        self.reviewers
            .contains(&self.decider)
            .then_some("独立评审岗与作决定的主管是同一个 Agent")
    }
}

/// Why `opinion` does not allow a decision on the output it names, or `None`.
/// `later_step` tells whether a named step can still check a deferred item.
pub fn opinion_refusal(
    opinion: &Value,
    subject: &Value,
    later_step: impl Fn(&str) -> bool,
) -> Option<String> {
    for key in ["root_instance_id", "execution_id", "output_id", "revision"] {
        if opinion["subject"][key].is_null() || opinion["subject"][key] != subject[key] {
            return Some("验收意见不属于当前交付版本".into());
        }
    }
    if opinion["conclusion"] != "accept" {
        return Some(format!(
            "验收意见的结论不是接纳：{}",
            opinion_reasons(opinion).join("；")
        ));
    }
    let list = |key: &str| opinion[key].as_array().map_or(&[][..], Vec::as_slice);
    if !list("blocking").is_empty() {
        return Some("验收意见仍有阻断项".into());
    }
    let deferred = list("deferred");
    for row in deferred {
        let text = row["item"].as_str().unwrap_or_default();
        if text.trim().is_empty() || !later_step(row["owner_step"].as_str().unwrap_or_default()) {
            return Some(format!("可递延事项没有后续步骤负责核对：{text}"));
        }
    }
    let criteria = list("criteria");
    if criteria.is_empty() {
        return Some("验收意见没有列出任何判据".into());
    }
    criteria
        .iter()
        .find(|row| !covered(row, deferred))
        .map(|row| {
            let id = row["id"].as_str().unwrap_or("（无编号）");
            format!("判据 {id} 没有通过的结论和依据，也没有交给后续步骤")
        })
}

/// A criterion is answered by evidence, or handed to a later step by its own id.
fn covered(row: &Value, deferred: &[Value]) -> bool {
    let id = row["id"].as_str().unwrap_or_default();
    if id.is_empty() {
        return false;
    }
    match row["verdict"].as_str() {
        Some("passed") => row["evidence"]
            .as_array()
            .is_some_and(|evidence| !evidence.is_empty()),
        Some("not_reviewed") => deferred.iter().any(|item| {
            item["item"]
                .as_str()
                .and_then(|text| text.strip_prefix(id))
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric()))
        }),
        _ => false,
    }
}

/// The stated reasons of an opinion, in its own words.
pub fn opinion_reasons(opinion: &Value) -> Vec<String> {
    opinion["reasons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|reason| reason.as_str().map(str::to_owned))
        .collect()
}

/// The part of an opinion a decision is bound to. When it was computed is not.
pub fn opinion_basis(opinion: &Value) -> Value {
    let mut basis = opinion.clone();
    if let Some(fields) = basis.as_object_mut() {
        fields.remove("computed_at");
    }
    basis
}

/// Whether a stored confirmation is a decision its grant authorised, on exactly this
/// execution's output. Anything a person signed is not one.
pub fn delegate_signature(decision: &Value, grant: &ApprovalGrant, step: &StepExecution) -> bool {
    let actor = &decision["actor"];
    let opinion = &decision["opinion"];
    actor["kind"] == "delegate"
        && ["agent_instance", "controller_id", "session_id"]
            .iter()
            .all(|key| actor[*key].as_str().is_some_and(|id| !id.is_empty()))
        && actor["on_behalf_of"] == grant.granted_by
        && decision["at"]
            .as_u64()
            .is_some_and(|at| grant.authorises(at))
        && decision["execution_id"] == step.id
        && decision["input_digest"] == step.input_digest
        && decision["outputs"] == serde_json::json!(step.outputs)
        && decision["override_completion"] != true
        && opinion["conclusion"] == "accept"
        && opinion["blocking"].as_array().is_some_and(Vec::is_empty)
        && opinion["subject"]["execution_id"] == step.id
        && step
            .outputs
            .values()
            .any(|output| opinion["subject"]["output_id"] == *output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn grant() -> ApprovalGrant {
        serde_json::from_value(json!({"mode":"silent",
            "granted_by":{"subject_id":"keeper","source":"host"},"granted_at":10,
            "request_id":"request","covers_delegations":true,"revoked_at":null}))
        .unwrap()
    }
    fn subject() -> Value {
        json!({"root_instance_id":"root","execution_id":"run","output_id":"out","revision":1})
    }
    fn opinion() -> Value {
        json!({"schema_version":1,"decision_point":"check","subject":subject(),
            "criteria":[{"id":"K1","verdict":"passed","evidence":["回执"]}],
            "blocking":[],"deferred":[],"conclusion":"accept","reasons":["通过"],
            "reviewers":[{"role":"r","agent_revision_id":"checker:1","execution_id":"review"}],
            "computed_at":20})
    }
    fn step() -> StepExecution {
        serde_json::from_value(json!({"id":"run","workflow_instance_id":"root",
            "workflow_revision_id":"w","path":"p","step":"check","round":1,"sequence":1,
            "status":"waiting_confirmation","input_digest":"d","inputs":{},
            "outputs":{"result":"out"},"agent_revision_id":"maker:1","session_id":null,
            "turn_id":null,"tool_call_id":null,"started":null,"finished":null,"reason":""}))
        .unwrap()
    }
    fn signature() -> Value {
        json!({"execution_id":"run","input_digest":"d","outputs":{"result":"out"},"at":20,
            "override_completion":false,"opinion":opinion(),
            "actor":{"kind":"delegate","agent_instance":"manager:1","controller_id":"c",
                "session_id":"s","on_behalf_of":{"subject_id":"keeper","source":"host"}}})
    }

    #[test]
    fn a_grant_has_no_expiry_and_ends_at_its_revocation() {
        let mut grant = grant();
        assert!(!grant.authorises(9));
        assert!(grant.authorises(u64::MAX - 1));
        grant.revoked_at = Some(50);
        assert!(grant.authorises(49));
        assert!(!grant.authorises(50));
        grant.revoked_at = None;
        grant.granted_by = json!({"subject_id":" "});
        assert!(!grant.authorises(20));
    }

    #[test]
    fn delegated_work_names_the_first_run_its_authority_came_from() {
        let from = |project: &str| GrantOrigin {
            project_id: project.into(),
            root_instance_id: format!("{project}-root"),
        };
        let once = grant().inherited(from("a")).unwrap();
        let twice = once.inherited(from("b")).unwrap();
        assert_eq!(twice.inherited_from, Some(from("a")));
        let mut own = grant();
        own.covers_delegations = false;
        assert!(own.inherited(from("a")).is_none());
    }

    #[test]
    fn a_step_says_itself_that_only_a_person_may_decide_it() {
        let tags = |tag: &str| vec!["other".to_owned(), tag.to_owned()];
        assert!(human_only(&tags("decision-authority:human")).is_some());
        assert_eq!(
            human_only(&tags("decision-authority:human:章程第四条")),
            Some("章程第四条")
        );
        assert_eq!(human_only(&tags("decision-authority:humane")), None);
        assert_eq!(human_only(&tags("required-decision:release")), None);
    }

    #[test]
    fn producer_reviewer_and_decider_are_three_identities() {
        let parties = |producer: &str, reviewer: &str, decider: &str| DecisionParties {
            producers: BTreeSet::from([producer.to_owned()]),
            reviewers: BTreeSet::from([reviewer.to_owned()]),
            decider: decider.into(),
        };
        assert_eq!(parties("maker", "checker", "manager").conflict(), None);
        for (wrong, part) in [
            (parties("maker", "maker", "manager"), "产出岗与独立评审岗"),
            (parties("maker", "checker", "maker"), "产出岗与作决定的主管"),
            (
                parties("maker", "checker", "checker"),
                "独立评审岗与作决定的主管",
            ),
            (parties("maker", "checker", ""), "缺少作决定的主管身份"),
        ] {
            assert!(wrong.conflict().unwrap().contains(part), "{part}");
        }
        let mut alone = parties("maker", "checker", "manager");
        alone.reviewers.clear();
        assert!(alone.conflict().unwrap().contains("没有独立评审岗"));
    }

    #[test]
    fn only_a_complete_accepting_opinion_on_this_output_allows_a_decision() {
        let refusal = |opinion: &Value| opinion_refusal(opinion, &subject(), |s| s == "later");
        assert_eq!(refusal(&opinion()), None);
        for (pointer, value, part) in [
            ("/subject/output_id", json!("older"), "不属于当前交付版本"),
            ("/subject/revision", json!(2), "不属于当前交付版本"),
            ("/conclusion", json!("reject"), "不是接纳"),
            ("/conclusion", json!("needs_decision"), "不是接纳"),
            ("/blocking", json!([{"id":"B"}]), "阻断项"),
            ("/criteria", json!([]), "没有列出任何判据"),
            ("/criteria/0/verdict", json!("failed"), "判据 K1"),
            ("/criteria/0/verdict", json!("not_reviewed"), "判据 K1"),
            ("/criteria/0/evidence", json!([]), "判据 K1"),
            (
                "/deferred",
                json!([{"item":"K1：稍后核对","owner_step":"gone"}]),
                "没有后续步骤",
            ),
        ] {
            let mut wrong = opinion();
            *wrong.pointer_mut(pointer).unwrap() = value;
            let said = refusal(&wrong).unwrap_or_default();
            assert!(said.contains(part), "{pointer}: {said}");
        }
        let mut later = opinion();
        later["criteria"][0]["verdict"] = json!("not_reviewed");
        later["deferred"] = json!([{"item":"K1：稍后核对","owner_step":"later"}]);
        assert_eq!(refusal(&later), None);
        later["deferred"][0]["item"] = json!("K12：另一项");
        assert!(refusal(&later).unwrap().contains("判据 K1"));
    }

    #[test]
    fn a_signature_stands_only_with_its_grant_its_output_and_its_opinion() {
        let (step, grant) = (step(), grant());
        assert!(delegate_signature(&signature(), &grant, &step));
        for (pointer, value) in [
            ("/actor/kind", json!("human")),
            ("/actor/on_behalf_of/subject_id", json!("other")),
            ("/actor/controller_id", json!("")),
            ("/at", json!(5)),
            ("/input_digest", json!("changed")),
            ("/outputs/result", json!("changed")),
            ("/override_completion", json!(true)),
            ("/opinion/conclusion", json!("needs_decision")),
            ("/opinion/subject/output_id", json!("older")),
            ("/opinion/blocking", json!([{"id":"B"}])),
        ] {
            let mut forged = signature();
            *forged.pointer_mut(pointer).unwrap() = value;
            assert!(!delegate_signature(&forged, &grant, &step), "{pointer}");
        }
        let mut revoked = grant.clone();
        revoked.revoked_at = Some(20);
        assert!(!delegate_signature(&signature(), &revoked, &step));
        revoked.revoked_at = Some(21);
        assert!(delegate_signature(&signature(), &revoked, &step));
    }
}
