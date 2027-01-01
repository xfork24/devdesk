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

/// How a verification check judges the output it points at. `equals` is the original and
/// the default, so existing policies keep their exact meaning and serialized form.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckOp {
    /// The value at `pointer` equals `equals`.
    #[default]
    Equals,
    /// A value exists at `pointer`: not null, and not an empty string, array or object.
    Present,
    /// The value at `pointer` validates against the JSON Schema held in `equals`.
    SchemaValid,
    /// `step` completed and did not fail with the code in `equals`. `port` and `pointer` are
    /// not read: this judges the step, not an output.
    StepCompletesWithout,
}

impl CheckOp {
    fn is_equals(&self) -> bool {
        *self == CheckOp::Equals
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImprovementOutputCheck {
    pub step: String,
    pub port: String,
    pub pointer: String,
    #[serde(default, skip_serializing_if = "CheckOp::is_equals")]
    pub op: CheckOp,
    #[serde(default)]
    pub equals: Value,
}

impl ImprovementOutputCheck {
    /// The comparisons that need nothing but the value. `SchemaValid` needs a validator and
    /// `StepCompletesWithout` needs the step, so they return `None` here.
    pub fn judge_value(&self, value: &Value) -> Option<bool> {
        match self.op {
            CheckOp::Equals => Some(value == &self.equals),
            CheckOp::Present => Some(match value {
                Value::Null => false,
                Value::String(s) => !s.trim().is_empty(),
                Value::Array(a) => !a.is_empty(),
                Value::Object(o) => !o.is_empty(),
                _ => true,
            }),
            CheckOp::SchemaValid | CheckOp::StepCompletesWithout => None,
        }
    }

    /// What the check needs from its own fields to be meaningful.
    pub fn validate(&self) -> Result<()> {
        match self.op {
            CheckOp::Equals | CheckOp::Present => Ok(()),
            CheckOp::SchemaValid => require(
                self.equals.is_object(),
                "schema_valid 检查需要在 equals 中给出 JSON Schema 对象",
            ),
            CheckOp::StepCompletesWithout => require(
                self.equals
                    .as_str()
                    .is_some_and(|code| !code.trim().is_empty()),
                "step_completes_without 检查需要在 equals 中给出错误码",
            ),
        }
    }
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
    NotReproduced,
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
    Recheck,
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
            Self::Recheck => "recheck_execution_id",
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
    /// An extractor's gated lesson operations were applied (or found nothing to record).
    LessonsRecorded,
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
    Rechecked,
    Used,
    /// The use failed and the same commit returned the policy to its previous selection.
    UseRolledBack,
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
            Self::Using
                if facts["adoption"]["recheck_original"] == true
                    && facts["recheck_receipt"]["passed"] != true =>
            {
                (Handler::Evaluator, Some(Run::Recheck))
            }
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
                && facts["policy"]["diagnosis"].is_null()
                && facts["policy"]["lesson"].is_null(),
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
            // The proposer found that what exists already settles it. Nobody has to confirm that.
            (Proposing, Stop(reason @ Reason::ExistingCapability)) => {
                self.reason_code = Some(reason);
                Blocked
            }
            (Proposing, LessonsRecorded) if self.asset == ImprovementAsset::Workflow => Finished,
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
            (
                AwaitingRelease,
                Stop(reason @ (Reason::ExistingCapability | Reason::NotReproduced)),
            ) if platform => {
                self.reason_code = Some(reason);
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
            (Verifying, DecisionRequested) => AwaitingDecision,
            (AwaitingDecision, DecisionAccepted) => Verifying,
            (AwaitingDecision, DecisionRejected) => Notifying,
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
            (Using, Launch(Run::Recheck) | Rechecked) if self.asset == ImprovementAsset::Skill => {
                Using
            }
            (Using, Launch(Run::Use)) if !platform => Using,
            (Using, Used) if !platform => Notifying,
            (Using, UseRolledBack) if !platform => {
                self.policy_revision = revision
                    .checked_add(1)
                    .ok_or_else(|| err("revision_conflict", "策略版本超限"))?;
                Notifying
            }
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

    /// Every `(asset, status, event)` either moves to a state the table names or is rejected;
    /// stopping with the right witness is always legal while active; a terminal request accepts
    /// nothing; and no transition ever changes the asset or the policy it runs under.
    #[test]
    fn state_table_is_total_deterministic_and_never_changes_authority() {
        use ImprovementAsset::*;
        let runs = [
            Run::Proposal,
            Run::Delivery,
            Run::Baseline,
            Run::Verification,
            Run::Recheck,
            Run::Use,
            Run::Feedback,
        ];
        let reasons = [
            Reason::DeliveryInterrupted,
            Reason::ExistingCapability,
            Reason::NotReproduced,
            Reason::PolicyChanged,
            Reason::PolicyExpired,
            Reason::SelectionChanged,
            Reason::ExecutionFailed,
            Reason::Cancelled,
            Reason::InvalidEvidence,
            Reason::AttemptsExhausted,
            Reason::BudgetExhausted,
            Reason::BaselineMismatch,
            Reason::EvaluationStopped,
        ];
        let mut events: Vec<ImprovementEvent> = runs.iter().map(|r| Launch(*r)).collect();
        events.extend([
            Registered,
            Transferred,
            DiagnosisRecorded,
            LessonsRecorded,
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
            Rechecked,
            Used,
            UseRolledBack,
            Acknowledged,
        ]);
        let mut accepted = 0;
        for asset in [Workflow, Skill, Platform] {
            for status in ImprovementStatus::ACTIVE
                .into_iter()
                .chain([Finished, Blocked])
            {
                let mut base = request(asset);
                base.status = status;
                for event in events
                    .iter()
                    .copied()
                    .chain(reasons.iter().map(|r| Stop(*r)))
                {
                    let witness =
                        base.policy_revision + u64::from(event == Stop(Reason::PolicyChanged));
                    let first = base.clone().transition(event, witness, 2);
                    let second = base.clone().transition(event, witness, 2);
                    assert_eq!(
                        first.is_ok(),
                        second.is_ok(),
                        "{asset:?} {status:?} {event:?}"
                    );
                    match first {
                        Ok(next) => {
                            accepted += 1;
                            assert!(ImprovementStatus::ACTIVE.contains(&status));
                            assert_eq!(next.asset, asset);
                            assert_eq!(next.policy_id, base.policy_id);
                            // Only adoption and its rollback (which rewrite the grant) and loss of the policy
                            // may change the revision a request runs under.
                            match event {
                                Adopted | UseRolledBack => {
                                    assert_eq!(next.policy_revision, base.policy_revision + 1)
                                }
                                Stop(Reason::PolicyChanged) => {}
                                _ => assert_eq!(
                                    next.policy_revision, base.policy_revision,
                                    "{asset:?} {status:?} {event:?}"
                                ),
                            }
                            assert_eq!(next, second.unwrap());
                        }
                        Err(_) => {
                            // Stop is legal for every active status and only for the reasons that
                            // can end a request from outside.
                            if let Stop(reason) = event
                                && ImprovementStatus::ACTIVE.contains(&status)
                            {
                                let stoppable = matches!(
                                    reason,
                                    Reason::PolicyChanged
                                        | Reason::PolicyExpired
                                        | Reason::SelectionChanged
                                        | Reason::ExecutionFailed
                                        | Reason::Cancelled
                                        | Reason::BudgetExhausted
                                        | Reason::InvalidEvidence
                                );
                                assert!(!stoppable, "{status:?} must accept Stop({reason:?})");
                            }
                        }
                    }
                }
            }
        }
        assert!(accepted > 30, "the table must admit real transitions");
    }

    #[test]
    fn lessons_are_recorded_only_after_a_proposal_and_never_publish_an_asset() {
        use ImprovementAsset::*;
        let proposing = request(Workflow)
            .transition(Launch(Run::Proposal), 1, 2)
            .unwrap();
        assert_eq!(proposing.status, Proposing);
        let done = proposing.clone().transition(LessonsRecorded, 1, 2).unwrap();
        assert_eq!(done.status, Finished);
        assert!(request(Workflow).transition(LessonsRecorded, 1, 2).is_err());
        assert!(
            request(Skill)
                .transition(Launch(Run::Proposal), 1, 2)
                .unwrap()
                .transition(LessonsRecorded, 1, 2)
                .is_err()
        );
        for asset in [Workflow, Skill, ImprovementAsset::Platform] {
            let settled = request(asset)
                .transition(Launch(Run::Proposal), 1, 2)
                .unwrap()
                .transition(Stop(Reason::ExistingCapability), 1, 2)
                .unwrap();
            assert_eq!(settled.status, Blocked);
            assert_eq!(settled.reason_code, Some(Reason::ExistingCapability));
        }
        let with_grant = json!({"policy":{"lesson":{"max_per_run":3}}});
        assert!(!Verifying.lifecycle(&with_grant).can_write);
        assert!(Verifying.lifecycle(&json!({"policy":{}})).can_write);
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

#[cfg(test)]
mod check_op_tests {
    use super::*;
    use serde_json::json;

    fn check(op: &str, equals: Value) -> ImprovementOutputCheck {
        serde_json::from_value(
            json!({"step":"s","port":"p","pointer":"/x","op":op,"equals":equals}),
        )
        .unwrap()
    }

    #[test]
    fn a_check_without_op_is_the_original_equals_and_serializes_unchanged() {
        let original = json!({"step":"s","port":"p","pointer":"/x","equals":{"ok":true}});
        let parsed: ImprovementOutputCheck = serde_json::from_value(original.clone()).unwrap();
        assert_eq!(parsed.op, CheckOp::Equals);
        assert_eq!(
            serde_json::to_value(&parsed).unwrap(),
            original,
            "no op is written for equals"
        );
        assert_eq!(parsed.judge_value(&json!({"ok":true})), Some(true));
        assert_eq!(parsed.judge_value(&json!({"ok":false})), Some(false));
        // equals null is still an equals check, not a missing field.
        let null_check: ImprovementOutputCheck =
            serde_json::from_value(json!({"step":"s","port":"p","pointer":"","equals":null}))
                .unwrap();
        assert_eq!(null_check.judge_value(&Value::Null), Some(true));
        assert_eq!(null_check.judge_value(&json!(0)), Some(false));
    }

    #[test]
    fn present_means_a_real_value_not_just_a_key() {
        let present = check("present", Value::Null);
        for (value, expected) in [
            (json!(null), false),
            (json!(""), false),
            (json!("  "), false),
            (json!([]), false),
            (json!({}), false),
            (json!("x"), true),
            (json!(0), true),
            (json!(false), true),
            (json!([1]), true),
            (json!({"a":1}), true),
        ] {
            assert_eq!(present.judge_value(&value), Some(expected), "{value}");
        }
    }

    #[test]
    fn the_other_ops_need_more_than_the_value_and_validate_their_own_fields() {
        let schema = check("schema_valid", json!({"type":"object"}));
        assert_eq!(
            schema.judge_value(&json!({})),
            None,
            "needs a schema validator"
        );
        assert!(schema.validate().is_ok());
        assert!(
            check("schema_valid", json!("not a schema"))
                .validate()
                .is_err()
        );
        let step = check("step_completes_without", json!("domain_handler_rejected"));
        assert_eq!(
            step.judge_value(&json!(1)),
            None,
            "judges the step, not a value"
        );
        assert!(step.validate().is_ok());
        for bad in [json!(null), json!(""), json!(3)] {
            assert!(check("step_completes_without", bad).validate().is_err());
        }
        assert!(
            serde_json::from_value::<ImprovementOutputCheck>(
                json!({"step":"s","port":"p","pointer":"","op":"nope","equals":1})
            )
            .is_err()
        );
    }
}
