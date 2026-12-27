//! Admission is a decision about one sealed suite, never a claim about future work.
use crate::*;
use serde_json::json;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvaluationPlan {
    pub reviewer_ref: Id,
    pub review_workflow_ref: Id,
    pub repetitions: usize,
    pub max_tokens: u64,
    pub max_elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_limit: Option<CostLimit>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CostLimit {
    pub currency: String,
    pub max_micros: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EvaluationClass {
    Original,
    Holdout,
    Retained,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EvaluationDecision {
    Eligible,
    Rejected,
    Blocked,
    Inconclusive,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluationSample {
    pub ordinal: usize,
    pub case: String,
    pub run_id: Id,
    pub subject: Id,
    pub task_digest: String,
    pub inputs_digest: String,
    pub environment_digest: String,
    pub passed: bool,
    pub elapsed_ms: u64,
    pub interventions: u64,
    pub tokens: Option<u64>,
    pub cost_micros: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct EvaluationReport {
    pub decision: EvaluationDecision,
    pub reason: &'static str,
    pub cases: Vec<Value>,
    pub tokens: Option<u64>,
    pub cost_micros: Option<u64>,
    pub currency: Option<String>,
    pub elapsed_ms: u64,
    pub interventions: u64,
}

impl EvaluationPlan {
    pub fn validate_limits(&self) -> Result<()> {
        require(
            (3..=12).contains(&self.repetitions)
                && self.max_elapsed_ms > 0
                && !self.reviewer_ref.is_empty()
                && !self.review_workflow_ref.is_empty()
                && self.cost_limit.as_ref().is_none_or(|v| {
                    v.currency.len() == 3 && v.currency.bytes().all(|b| b.is_ascii_uppercase())
                }),
            "须登记独立评审、有效的计量预算和每侧 3 至 12 次重复",
        )
    }

    pub fn validate(&self, cases: &[ImprovementVerificationCase]) -> Result<()> {
        use EvaluationClass::*;
        let mut tasks = BTreeSet::new();
        let mut keys = BTreeSet::new();
        let count = |kind| cases.iter().filter(|v| v.class == Some(kind)).count();
        self.validate_limits()?;
        require(
            (5..=16).contains(&cases.len())
                && count(Original) == 1
                && count(Holdout) >= 2
                && count(Retained) >= 2
                && cases[0].class == Some(Original)
                && cases.iter().all(|v| {
                    !v.key.is_empty()
                        && keys.insert(&v.key)
                        && tasks.insert(configuration_hash(&v.inputs))
                        && (1..=8).contains(&v.checks.len())
                        && match v.class {
                            Some(Original) => v.baseline_passes == Some(false),
                            Some(Retained) => v.baseline_passes == Some(true),
                            Some(Holdout) => true,
                            None => false,
                        }
                }),
            "配对评价须封存一个原失败、至少两个独立留出和两个既有通过例，逐侧重复 3 至 12 次并登记预算",
        )
    }

    /// Alternate the first subject of each pair, including across task boundaries.
    pub fn slot(&self, ordinal: usize) -> (usize, bool) {
        let pair = ordinal / 2;
        (pair / self.repetitions, pair % 2 == ordinal % 2)
    }

    pub fn compare(
        &self,
        cases: &[ImprovementVerificationCase],
        subjects: [&str; 2],
        samples: [&[EvaluationSample]; 2],
    ) -> Result<EvaluationReport> {
        use EvaluationDecision::*;
        self.validate(cases)?;
        let n = self.repetitions;
        let expected = cases.len() * n;
        require(
            subjects[0] != subjects[1] && samples.iter().all(|rows| rows.len() == expected),
            "评价须同时保留基线和候选的完整样本",
        )?;
        let mut ids = BTreeSet::new();
        let mut report = EvaluationReport {
            decision: Eligible,
            reason: "reproduced_and_resolved",
            cases: vec![],
            tokens: Some(0),
            cost_micros: self.cost_limit.as_ref().map(|_| 0),
            currency: self.cost_limit.as_ref().map(|c| c.currency.clone()),
            elapsed_ms: 0,
            interventions: 0,
        };
        let mut inconsistent = false;
        let mut regression = false;
        let mut failures = 0;
        for (index, case) in cases.iter().enumerate() {
            let digest = configuration_hash(case);
            let first = &samples[0][index * n];
            let mut comparison = json!({"case":case.key,"class":case.class,"task_digest":digest});
            for (side, rows) in samples.iter().enumerate() {
                let group = &rows[index * n..(index + 1) * n];
                for (repeat, row) in group.iter().enumerate() {
                    require(
                        row.case == case.key
                            && row.task_digest == digest
                            && row.subject == subjects[side]
                            && !row.run_id.is_empty()
                            && ids.insert(&row.run_id)
                            && row.ordinal / 2 == index * n + repeat
                            && self.slot(row.ordinal) == (index, side == 0),
                        "样本被挑选、重放、改序或未绑定确切任务及被测版本",
                    )?;
                    inconsistent |= row.inputs_digest.is_empty()
                        || row.environment_digest.is_empty()
                        || row.inputs_digest != first.inputs_digest
                        || row.environment_digest != first.environment_digest;
                    report.tokens = add(report.tokens, row.tokens);
                    report.cost_micros = add(report.cost_micros, row.cost_micros);
                    report.elapsed_ms = report
                        .elapsed_ms
                        .checked_add(row.elapsed_ms)
                        .ok_or_else(|| err("invalid_evidence", "评价耗时溢出"))?;
                    report.interventions = report.interventions.saturating_add(row.interventions);
                }
                let successes = group.iter().filter(|v| v.passed).count();
                if side == 0 {
                    if index == 0 {
                        failures = n - successes;
                    } else if case.class == Some(EvaluationClass::Retained) {
                        inconsistent |= successes != n;
                    }
                } else {
                    regression |= successes != n;
                }
                comparison[if side == 0 { "baseline" } else { "candidate" }] = json!({
                    "successes":successes,"attempts":n,"rate":display_rate(successes as f64 / n as f64),
                    "wilson_95":wilson(successes,n),
                    "tokens":group.iter().try_fold(0u64,|a,r|a.checked_add(r.tokens?)),
                    "cost_micros":group.iter().fold(self.cost_limit.as_ref().map(|_|0),|a,r|add(a,r.cost_micros)),
                    "elapsed_ms":group.iter().map(|r|r.elapsed_ms).sum::<u64>(),
                    "interventions":group.iter().fold(0u64,|a,r|a.saturating_add(r.interventions))});
            }
            report.cases.push(comparison);
        }
        (report.decision, report.reason) = if report.tokens.is_none()
            || (self.cost_limit.is_some() && report.cost_micros.is_none())
        {
            (Blocked, "missing_metering")
        } else if report.elapsed_ms > self.max_elapsed_ms
            || report.tokens.is_some_and(|v| v > self.max_tokens)
            || self
                .cost_limit
                .as_ref()
                .zip(report.cost_micros)
                .is_some_and(|(c, v)| v > c.max_micros)
        {
            (Rejected, "budget_exceeded")
        } else if report.interventions != 0 || inconsistent {
            (Inconclusive, "conditions_changed")
        } else if failures == 0 {
            (Rejected, "baseline_already_passes")
        } else if failures * 3 < n * 2 {
            (Inconclusive, "intermittent_baseline")
        } else if regression {
            (Rejected, "candidate_regression")
        } else {
            (Eligible, "reproduced_and_resolved")
        };
        Ok(report)
    }
}

fn add(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    a?.checked_add(b?)
}

// The signed report survives multiple JSON round trips. Limit only the
// display precision, never the integer counts used to decide admission.
fn display_rate(value: f64) -> f64 {
    (value * 1e8).round() / 1e8
}
fn wilson(passes: usize, trials: usize) -> [f64; 2] {
    let z = 1.959963984540054;
    let n = trials as f64;
    let p = passes as f64 / n;
    let k = z * z / n;
    let center = p + k / 2.;
    let width = z * ((p * (1. - p) + k / 4.) / n).sqrt();
    [
        ((center - width) / (1. + k)).max(0.),
        ((center + width) / (1. + k)).min(1.),
    ]
    .map(display_rate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn review_metrics_survive_persistence_and_replay() {
        for n in 3..=12 {
            for passed in 0..=n {
                let metrics = json!({"rate":display_rate(passed as f64 / n as f64),"wilson_95":wilson(passed,n)});
                let replayed: Value =
                    serde_json::from_slice(&serde_json::to_vec(&metrics).unwrap()).unwrap();
                assert_eq!(replayed, metrics, "{passed}/{n}");
            }
        }
    }
    #[test]
    fn paired_evaluation_accounts_for_all_repeats_and_rejects_cherry_picking() {
        use EvaluationDecision::*;
        let mut plan = EvaluationPlan {
            reviewer_ref: "independent:1".into(),
            review_workflow_ref: "review:1".into(),
            repetitions: 3,
            max_tokens: 30,
            max_elapsed_ms: 300,
            cost_limit: Some(CostLimit {
                currency: "USD".into(),
                max_micros: 60,
            }),
        };
        let mut cases:Vec<ImprovementVerificationCase>=(0..5).map(|k|serde_json::from_value(json!({
            "key":format!("case-{k}"),"class":match k {0=>"original",1|2=>"holdout",_=>"retained"},
            "inputs":{"value":k},"checks":[{"step":"verify","port":"result","pointer":"","equals":true}],
            "baseline_passes":k!=0})).unwrap()).collect();
        let subjects = ["base:1", "candidate:1"];
        let mut rows: [Vec<EvaluationSample>; 2] = Default::default();
        for ordinal in 0..30 {
            let (index, baseline) = plan.slot(ordinal);
            let side = usize::from(!baseline);
            rows[side].push(EvaluationSample {
                ordinal,
                case: cases[index].key.clone(),
                run_id: ordinal.to_string(),
                subject: subjects[side].into(),
                task_digest: configuration_hash(&cases[index]),
                inputs_digest: index.to_string(),
                environment_digest: "same".into(),
                passed: !baseline || index != 0,
                elapsed_ms: 10,
                interventions: 0,
                tokens: Some(1),
                cost_micros: Some(2),
            });
        }
        macro_rules! report {
            () => {
                plan.compare(&cases, subjects, [&rows[0], &rows[1]])
            };
        }
        let proof = report!().unwrap();
        assert_eq!(proof.decision, Eligible);
        assert_eq!(proof.cases.len(), 5);
        assert_eq!(proof.cost_micros, Some(60));
        assert!(
            (proof.cases[0]["candidate"]["wilson_95"][0]
                .as_f64()
                .unwrap()
                - 0.4385)
                .abs()
                < 0.001
        );
        rows[0].swap(0, 1);
        assert!(report!().is_err());
        rows[0].swap(0, 1);
        rows[1][3].task_digest = rows[1][0].task_digest.clone();
        assert!(report!().is_err());
        rows[1][3].task_digest = configuration_hash(&cases[1]);
        rows[0][0].passed = true;
        assert_eq!(report!().unwrap().decision, Eligible);
        rows[0][1].passed = true;
        assert_eq!(report!().unwrap().decision, Inconclusive);
        rows[0][2].passed = true;
        assert_eq!(report!().unwrap().decision, Rejected);
        for row in &mut rows[0][0..3] {
            row.passed = false;
        }
        rows[1][7].passed = false;
        assert_eq!(report!().unwrap().decision, Rejected);
        rows[1][7].passed = true;
        rows[1][7].interventions = 1;
        assert_eq!(report!().unwrap().decision, Inconclusive);
        rows[1][7].interventions = 0;
        rows[1][7].environment_digest = "changed".into();
        assert_eq!(report!().unwrap().decision, Inconclusive);
        rows[1][7].environment_digest = "same".into();
        rows[1][7].cost_micros = Some(3);
        assert_eq!(report!().unwrap().decision, Rejected);
        rows[1][7].cost_micros = None;
        assert_eq!(report!().unwrap().decision, Blocked);
        plan.cost_limit = None;
        let trial = report!().unwrap();
        assert_eq!((trial.decision, trial.cost_micros), (Eligible, None));
        rows[1][7].tokens = None;
        assert_eq!(report!().unwrap().decision, Blocked);
        rows[1][7].run_id = rows[0][0].run_id.clone();
        assert!(report!().is_err());
        rows[1].pop();
        assert!(report!().is_err());
        cases[2].inputs = cases[1].inputs.clone();
        assert!(plan.validate(&cases).is_err());
    }
}
