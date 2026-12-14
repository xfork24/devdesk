//! The request owns execution facts. A policy revision grants authority, never progress.
use crate::*;
use std::collections::BTreeMap;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImprovementVerificationCase {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<EvaluationClass>,
    pub inputs: BTreeMap<String, Value>,
    pub checks: Vec<ImprovementOutputCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_passes: Option<bool>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImprovementOutputCheck {
    pub step: String,
    pub port: String,
    pub pointer: String,
    pub equals: Value,
}

/// A stable project-local name, independent of both project and policy revisions.
pub const DEFAULT_IMPROVEMENT_POLICY: &str = "default";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ImprovementRequest {
    pub policy_id: Id,
    pub policy_revision: u64,
    pub asset: ImprovementAsset,
    pub attempt: u64,
    pub status: ImprovementStatus,
    pub reason_code: Option<ImprovementReason>,
}

#[derive(Debug, Copy, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImprovementStatus {
    Pending,
    Proposing,
    Delivering,
    AwaitingDeliveryRecovery,
    AwaitingRelease,
    Verifying,
    AwaitingDecision,
    Using,
    Notifying,
    Finished,
    Blocked,
}

#[derive(Debug, Copy, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImprovementReason {
    DeliveryInterrupted,
    ExistingCapability,
    PolicyChanged,
    PolicyExpired,
    SelectionChanged,
    ExecutionFailed,
    Cancelled,
    InvalidEvidence,
    AttemptsExhausted,
    BudgetExhausted,
    BaselineMismatch,
    EvaluationStopped,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ImprovementRun {
    Proposal,
    Delivery,
    Baseline,
    Verification,
    Review,
    Use,
    Feedback,
}

impl ImprovementRun {
    pub fn field(self) -> &'static str {
        match self {
            Self::Proposal => "proposal_execution_id",
            Self::Delivery => "delivery_execution_id",
            Self::Baseline => "baseline_execution_id",
            Self::Review => "review_execution_id",
            Self::Verification => "verification_execution_id",
            Self::Use => "use_execution_id",
            Self::Feedback => "feedback_execution_id",
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ImprovementEvent {
    Launch(ImprovementRun),
    Registered,
    Transferred,
    DiagnosisRecorded,
    Interrupted,
    Recovered,
    Delivered,
    ReleaseProgress,
    ReleaseRequired,
    GapConfirmed,
    EvidenceReady,
    ReleaseApproved,
    RerunConfirmed,
    Published,
    CaseChecked,
    EvaluationClosed,
    BaselineMismatch,
    Rejected,
    AdoptionPrepared,
    DecisionRequested,
    DecisionAccepted,
    DecisionRejected,
    Adopted,
    Used,
    Acknowledged,
    Stop(ImprovementReason),
}

#[derive(Debug, Copy, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImprovementHandler {
    Coordinator,
    Proposer,
    Delivery,
    Recovery,
    Release,
    Evaluator,
    Operator,
    None,
}

/// Derived in the same commit as the state and receipts. This projection grants no rights.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ImprovementLifecycle<'a> {
    pub handler: ImprovementHandler,
    pub can_advance: bool,
    pub can_cancel: bool,
    pub can_write: bool,
    pub archivable: bool,
    pub observed_execution_id: Option<&'a str>,
}

impl ImprovementStatus {
    pub const ACTIVE: [Self; 9] = [
        Self::Pending,
        Self::Proposing,
        Self::Delivering,
        Self::AwaitingDeliveryRecovery,
        Self::AwaitingRelease,
        Self::Verifying,
        Self::AwaitingDecision,
        Self::Using,
        Self::Notifying,
    ];

    pub fn lifecycle(self, facts: &Value) -> ImprovementLifecycle<'_> {
        use ImprovementHandler as Handler;
        use ImprovementRun as Run;
        let (handler, run) = match self {
            Self::Pending => (Handler::Coordinator, None),
            Self::Proposing => (Handler::Proposer, Some(Run::Proposal)),
            Self::Delivering => (Handler::Delivery, Some(Run::Delivery)),
            Self::AwaitingRelease => (Handler::Release, None),
            Self::AwaitingDeliveryRecovery => (Handler::Recovery, Some(Run::Delivery)),
            Self::AwaitingDecision => (Handler::Operator, None),
            Self::Verifying => (
                Handler::Evaluator,
                Some(if facts[Run::Review.field()].is_string() {
                    Run::Review
                } else if facts[Run::Baseline.field()].is_string() {
                    Run::Baseline
                } else {
                    Run::Verification
                }),
            ),
            Self::Using => (Handler::Coordinator, Some(Run::Use)),
            Self::Notifying => (Handler::Proposer, Some(Run::Feedback)),
            Self::Finished | Self::Blocked => (Handler::None, None),
        };
        let archivable = handler == Handler::None;
        let can_advance = !archivable
            && !matches!(
                handler,
                Handler::Recovery | Handler::Release | Handler::Operator
            );
        ImprovementLifecycle {
            handler,
            can_advance,
            can_cancel: !archivable,
            // Feedback and observation may append evidence, but cannot publish an asset.
            can_write: can_advance
                && self != Self::Notifying
                && facts["policy"]["diagnosis"].is_null(),
            archivable,
            observed_execution_id: run.and_then(|r| facts[r.field()].as_str()),
        }
    }
}

impl ImprovementRequest {
    /// Only this table changes phase, attempt, reason or authority. The caller witnesses the
    /// selected request and policy as well as each consumed receipt in the same transaction.
    pub fn transition(
        mut self,
        event: ImprovementEvent,
        revision: u64,
        limit: u64,
    ) -> Result<Self> {
        use ImprovementEvent::*;
        use ImprovementReason as Reason;
        use ImprovementRun as Run;
        use ImprovementStatus::*;
        let revoked = self.policy_revision != revision;
        require(
            ImprovementStatus::ACTIVE.contains(&self.status)
                && self.policy_revision > 0
                && (1..=limit).contains(&self.attempt)
                && revoked == (event == Stop(Reason::PolicyChanged)),
            "改进请求已终止、授权已变化或轮次超限",
        )?;
        let platform = self.asset == ImprovementAsset::Platform;
        self.status = match (self.status, event) {
            (
                _,
                Stop(
                    reason @ (Reason::PolicyChanged
                    | Reason::PolicyExpired
                    | Reason::SelectionChanged
                    | Reason::ExecutionFailed
                    | Reason::Cancelled
                    | Reason::BudgetExhausted
                    | Reason::InvalidEvidence),
                ),
            ) => {
                self.reason_code = Some(reason);
                Blocked
            }
            (Pending, Launch(Run::Proposal)) => Proposing,
            (Proposing, Transferred)
                if self.asset == ImprovementAsset::Workflow && self.attempt < limit =>
            {
                self.attempt += 1;
                Pending
            }
            (Pending | Proposing, DiagnosisRecorded)
                if self.asset == ImprovementAsset::Workflow =>
            {
                Finished
            }
            (Proposing, Registered) if platform => Delivering,
            (Delivering, Launch(Run::Delivery)) if platform => Delivering,
            (Delivering, Interrupted) if platform => {
                self.reason_code = Some(Reason::DeliveryInterrupted);
                AwaitingDeliveryRecovery
            }
            (AwaitingDeliveryRecovery, Recovered) if platform => {
                self.reason_code = None;
                Delivering
            }
            (Delivering, Delivered) if platform => Notifying,
            (Delivering, ReleaseRequired) if platform => AwaitingRelease,
            (AwaitingRelease, Stop(Reason::ExistingCapability)) if platform => {
                self.reason_code = Some(Reason::ExistingCapability);
                Blocked
            }
            (AwaitingRelease, GapConfirmed) if platform => Pending,
            (AwaitingRelease, ReleaseProgress) if platform => AwaitingRelease,
            (AwaitingRelease, EvidenceReady) if platform => Verifying,
            (Verifying, Launch(Run::Review) | CaseChecked) if platform => Verifying,
            (Verifying, ReleaseApproved) if platform => AwaitingRelease,
            (AwaitingRelease, RerunConfirmed) if platform => Notifying,
            (Proposing, Published) if !platform => Verifying,
            (
                Verifying,
                Launch(Run::Baseline | Run::Verification | Run::Review)
                | CaseChecked
                | AdoptionPrepared,
            ) if !platform => Verifying,
            (Verifying, DecisionRequested) if !platform => AwaitingDecision,
            (AwaitingDecision, DecisionAccepted) if !platform => Verifying,
            (AwaitingDecision, DecisionRejected) if !platform => Notifying,
            (Verifying, EvaluationClosed) => {
                self.reason_code = Some(Reason::EvaluationStopped);
                Notifying
            }
            (Verifying, BaselineMismatch) if !platform => {
                self.reason_code = Some(Reason::BaselineMismatch);
                Notifying
            }
            (Proposing | Verifying, Rejected) if !platform => {
                if self.attempt < limit {
                    self.attempt += 1;
                    Pending
                } else {
                    self.reason_code = Some(Reason::AttemptsExhausted);
                    Notifying
                }
            }
            (Verifying, Adopted) if !platform => {
                self.policy_revision = revision
                    .checked_add(1)
                    .ok_or_else(|| err("revision_conflict", "策略版本超限"))?;
                Using
            }
            (Using, Launch(Run::Use)) if !platform => Using,
            (Using, Used) if !platform => Notifying,
            (Notifying, Launch(Run::Feedback)) => Notifying,
            (Notifying, Acknowledged) => Finished,
            _ => return Err(err("invalid_params", "改进事件与当前阶段或资产不匹配")),
        };
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ImprovementEvent::*;
    use ImprovementReason as Reason;
    use ImprovementRun as Run;
    use ImprovementStatus::*;
    use serde_json::json;

    fn request(asset: ImprovementAsset) -> ImprovementRequest {
        ImprovementRequest {
            policy_id: DEFAULT_IMPROVEMENT_POLICY.into(),
            policy_revision: 1,
            asset,
            attempt: 1,
            status: Pending,
            reason_code: None,
        }
    }

    #[test]
    fn improvement_state_table_replays_every_prefix_including_policy_loss_and_cancellation() {
        use ImprovementAsset::*;
        for (asset, steps) in [
            (
                Platform,
                vec![
                    (Registered, Delivering),
                    (Launch(Run::Delivery), Delivering),
                    (Interrupted, AwaitingDeliveryRecovery),
                    (Recovered, Delivering),
                    (Delivered, Notifying),
                ],
            ),
            (
                Skill,
                vec![
                    (Published, Verifying),
                    (Launch(Run::Baseline), Verifying),
                    (CaseChecked, Verifying),
                    (Launch(Run::Verification), Verifying),
                    (CaseChecked, Verifying),
                    (Adopted, Using),
                    (Launch(Run::Use), Using),
                    (Used, Notifying),
                ],
            ),
            (
                Workflow,
                vec![
                    (Rejected, Pending),
                    (Launch(Run::Proposal), Proposing),
                    (Published, Verifying),
                    (Rejected, Notifying),
                ],
            ),
        ] {
            let mut current = request(asset);
            let mut attempt = 1;
            for (event, next) in [(Launch(Run::Proposal), Proposing)]
                .into_iter()
                .chain(steps)
                .chain([(Launch(Run::Feedback), Notifying), (Acknowledged, Finished)])
            {
                let restored = ImprovementRequest::deserialize(&json!(current)).unwrap();
                let revision = current.policy_revision;
                assert_eq!(restored, current);
                assert!(restored.clone().transition(event, revision + 1, 2).is_err());
                assert_eq!(
                    current.status.lifecycle(&Value::Null).can_advance,
                    current.status != AwaitingDeliveryRecovery
                );
                for (cause, witness) in [
                    (Reason::PolicyChanged, revision + 1),
                    (Reason::Cancelled, revision),
                ] {
                    let stopped = restored
                        .clone()
                        .transition(Stop(cause), witness, 2)
                        .unwrap();
                    assert_eq!(stopped.status, Blocked);
                    assert_eq!(stopped.reason_code, Some(cause));
                    assert!(stopped.transition(event, revision, 2).is_err());
                }
                current = restored.transition(event, revision, 2).unwrap();
                assert_eq!(current.status, next);
                attempt += u64::from(next == Pending);
                assert_eq!(current.attempt, attempt);
            }
            assert_eq!(current.policy_revision, if asset == Skill { 2 } else { 1 });
            assert_eq!(
                current.reason_code,
                (asset == Workflow).then_some(Reason::AttemptsExhausted)
            );
            assert!(
                current
                    .clone()
                    .transition(Acknowledged, current.policy_revision, 2)
                    .is_err()
            );
        }
        for status in [Finished, Blocked] {
            let lifecycle = status.lifecycle(&Value::Null);
            assert!(lifecycle.archivable);
            assert!(!lifecycle.can_advance && !lifecycle.can_cancel && !lifecycle.can_write);
        }
    }
}
