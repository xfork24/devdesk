//! The typed view of an improvement request's stored facts.
//!
//! The request is stored as one JSON object that grew field by field, and the driver reads
//! it by string key in several hundred places. This type names the fields the driver relies
//! on, keeps everything else untouched in `extra`, and round-trips the stored form exactly
//! (the golden tests pin that), so call sites can move over one at a time without changing
//! what is on disk.
use crate::*;
use serde::{Deserialize, Deserializer};
use serde_json::Map;

/// `None` = key missing, `Some(None)` = explicit `null`, `Some(Some(v))` = a value. The
/// request header writes `reason_code: null`, and the stored form must come back identical.
fn nullable<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct ImprovementRequestData {
    // Header (also in `ImprovementRequest`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<ImprovementAsset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ImprovementStatus>,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason_code: Option<Option<ImprovementReason>>,
    // Identity and subject.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_agent_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_workflow_ref: Option<String>,
    // The execution each run slot launched, written once per slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recheck_execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback_execution_id: Option<String>,
    /// Every key not named above, byte for byte.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ImprovementRequestData {
    pub fn read(facts: &Value) -> Result<Self> {
        serde_json::from_value(facts.clone())
            .map_err(|e| err("storage", format!("改进请求记录损坏: {e}")))
    }

    /// The execution a slot launched, if any.
    pub fn execution_of(&self, run: ImprovementRun) -> Option<&str> {
        match run {
            ImprovementRun::Proposal => &self.proposal_execution_id,
            ImprovementRun::Delivery => &self.delivery_execution_id,
            ImprovementRun::Baseline => &self.baseline_execution_id,
            ImprovementRun::Verification => &self.verification_execution_id,
            ImprovementRun::Review => &self.review_execution_id,
            ImprovementRun::Recheck => &self.recheck_execution_id,
            ImprovementRun::Use => &self.use_execution_id,
            ImprovementRun::Feedback => &self.feedback_execution_id,
        }
        .as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A request as the driver stores it after a full pass: header, subject, slots, receipts
    /// and bookkeeping. Pinned so the typed view can never change the stored form.
    fn stored() -> Value {
        json!({
            "policy_id":"default","policy_revision":3,"asset":"workflow","attempt":2,
            "status":"awaiting_decision","reason_code":null,"lifecycle":"awaiting_decision",
            "policy_ref":"improvement-policy:default:3","cause_id":"c-1",
            "candidate_ref":"workflow:cand:2","candidate_digest":"d1",
            "candidate_agent_ref":"agent:1","candidate_workflow_ref":"workflow:cand:2",
            "proposal_execution_id":"e-p","baseline_execution_id":"e-b",
            "verification_execution_id":"e-v","review_execution_id":"e-r",
            "use_execution_id":"e-u","delivery_execution_id":"e-d","feedback_execution_id":"e-f",
            "origin":{"kind":"workflow_failure","failure":{"kind":"business"}},
            "baseline_verification":[{"case":"a","passed":false}],
            "verification":[{"case":"a","passed":true}],
            "independent_review":{"approve":true},
            "evaluation_report":{"outcome":"passed"},
            "allocations":{"proposal":2},"reserved_turns":6,
            "adoption_preview":{"hash":"h"},"adoption":null,
            "last_feedback":{"at":1},"last_command_id":"cmd-1",
            "release":{"state":"none"},"provenance":{"source":"x"},
            "request_digest":"rd","history_digest":"hd","delegation":{"grant":"g"}
        })
    }

    #[test]
    fn the_stored_form_round_trips_exactly() {
        let before = stored();
        let typed = ImprovementRequestData::read(&before).unwrap();
        assert_eq!(serde_json::to_value(&typed).unwrap(), before);
    }

    #[test]
    fn named_fields_are_typed_and_the_rest_is_kept_whole() {
        let typed = ImprovementRequestData::read(&stored()).unwrap();
        assert_eq!(typed.policy_revision, Some(3));
        assert_eq!(typed.attempt, Some(2));
        assert_eq!(typed.status, Some(ImprovementStatus::AwaitingDecision));
        assert_eq!(
            typed.reason_code,
            Some(None),
            "an explicit null stays an explicit null"
        );
        assert_eq!(typed.candidate_digest.as_deref(), Some("d1"));
        assert_eq!(typed.execution_of(ImprovementRun::Review), Some("e-r"));
        assert_eq!(typed.execution_of(ImprovementRun::Feedback), Some("e-f"));
        for kept in [
            "origin",
            "verification",
            "adoption",
            "release",
            "lifecycle",
            "delegation",
        ] {
            assert!(typed.extra.contains_key(kept), "{kept} stays in extra");
        }
        assert!(
            !typed.extra.contains_key("attempt"),
            "typed keys are not duplicated"
        );
    }

    #[test]
    fn missing_keys_stay_missing_and_a_reason_stays_a_reason() {
        let minimal = json!({"attempt":1});
        let typed = ImprovementRequestData::read(&minimal).unwrap();
        assert_eq!(typed.reason_code, None);
        assert_eq!(typed.execution_of(ImprovementRun::Proposal), None);
        assert_eq!(serde_json::to_value(&typed).unwrap(), minimal);
        let with_reason = json!({"reason_code":"attempts_exhausted","status":"blocked"});
        let typed = ImprovementRequestData::read(&with_reason).unwrap();
        assert_eq!(
            typed.reason_code,
            Some(Some(ImprovementReason::AttemptsExhausted))
        );
        assert_eq!(serde_json::to_value(&typed).unwrap(), with_reason);
    }

    #[test]
    fn a_header_written_by_the_driver_reads_back_typed() {
        let header = ImprovementRequest {
            policy_id: "default".into(),
            policy_revision: 4,
            asset: ImprovementAsset::Skill,
            attempt: 1,
            status: ImprovementStatus::Proposing,
            reason_code: None,
        };
        let mut facts = json!({"origin":{"kind":"manual"}});
        facts
            .as_object_mut()
            .unwrap()
            .extend(json!(header).as_object().unwrap().clone());
        let typed = ImprovementRequestData::read(&facts).unwrap();
        assert_eq!(typed.policy_revision, Some(4));
        assert_eq!(typed.asset, Some(ImprovementAsset::Skill));
        assert_eq!(typed.status, Some(ImprovementStatus::Proposing));
        assert_eq!(typed.reason_code, Some(None));
        assert_eq!(serde_json::to_value(&typed).unwrap(), facts);
    }

    #[test]
    fn every_run_slot_reads_the_key_the_driver_writes() {
        for run in [
            ImprovementRun::Proposal,
            ImprovementRun::Delivery,
            ImprovementRun::Baseline,
            ImprovementRun::Verification,
            ImprovementRun::Review,
            ImprovementRun::Recheck,
            ImprovementRun::Use,
            ImprovementRun::Feedback,
        ] {
            let facts = json!({ run.field(): "exec-1" });
            let typed = ImprovementRequestData::read(&facts).unwrap();
            assert_eq!(typed.execution_of(run), Some("exec-1"), "{}", run.field());
            assert!(
                typed.extra.is_empty(),
                "{} must be a typed field",
                run.field()
            );
        }
    }

    #[test]
    fn a_wrongly_typed_field_is_reported_not_ignored() {
        assert!(ImprovementRequestData::read(&json!({"attempt":"two"})).is_err());
        assert!(ImprovementRequestData::read(&json!({"status":"made_up"})).is_err());
    }
}
