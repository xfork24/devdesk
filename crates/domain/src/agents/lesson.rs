//! Distilled personal lessons: small, many, retrieved per task. A lesson is not a personal
//! method: it is never inlined into the Skill, only offered as read-only context.
//!
//! This module is the pure part: shape, validation, status rules and ranking. Storage and
//! injection live in the core and adapter crates.
use crate::*;
use std::collections::{BTreeMap, BTreeSet};

/// Harmful outcomes suspend a lesson once it has been used enough to judge.
pub const SUSPEND_MIN_USES: u64 = 5;
pub const SUSPEND_HARMFUL_RATE: f64 = 0.4;

#[derive(Debug, Copy, Clone, Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum LessonStatus {
    Candidate,
    Active,
    Suspended,
    Superseded,
    Retired,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Applicability {
    #[serde(default)]
    pub tags: Vec<String>,
    /// Literal trigger words matched against the task text.
    #[serde(default)]
    pub terms: Vec<String>,
    #[serde(default)]
    pub step_keys: Vec<String>,
    #[serde(default)]
    pub workflow_defs: Vec<String>,
    #[serde(default)]
    pub failure_codes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anti_conditions: Option<String>,
}

/// Evidence is only an id reference. The source snapshot is never summarized or compared.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LessonEvidence {
    pub snapshot_id: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_execution_id: Option<Id>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AgentLesson {
    pub lesson_id: Id,
    pub subject: Id,
    pub origin_agent_instance_id: Id,
    pub role_ref: Id,
    pub project_id: Id,
    pub title: String,
    pub lesson: String,
    #[serde(default)]
    pub applicability: Applicability,
    pub evidence: Vec<LessonEvidence>,
    pub confidence: f64,
    pub status: LessonStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<Id>,
    #[serde(default)]
    pub portable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promoted_to: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_request_id: Option<Id>,
    pub created_at: u64,
    pub updated_at: u64,
}

impl AgentLesson {
    /// Structural gate for a proposed lesson: evidence and no path or secret
    /// patterns (a lesson is shown to other turns, so it must not carry locators).
    pub fn validate(&self) -> Result<()> {
        let chars = |s: &str| s.chars().count();
        require(
            chars(self.title.trim()) > 0 && chars(self.lesson.trim()) > 0,
            "lesson 的标题或正文为空",
        )?;
        require(
            !self.subject.is_empty() && !self.lesson_id.is_empty() && !self.project_id.is_empty(),
            "lesson 缺少身份",
        )?;
        require(
            !self.evidence.is_empty() && self.evidence.iter().all(|e| !e.snapshot_id.is_empty()),
            "lesson 至少需要一个证据快照",
        )?;
        require(
            (0.0..=1.0).contains(&self.confidence) && self.confidence.is_finite(),
            "lesson 置信度须在 0 到 1 之间",
        )?;
        let bounded = |items: &[String]| items.iter().all(|s| !s.trim().is_empty());
        let a = &self.applicability;
        require(
            [
                &a.tags,
                &a.terms,
                &a.step_keys,
                &a.workflow_defs,
                &a.failure_codes,
            ]
            .iter()
            .all(|items| bounded(items)),
            "lesson 适用条件含空条目",
        )?;
        require(
            !contains_locator_or_secret(&self.title)
                && !contains_locator_or_secret(&self.lesson)
                && a.anti_conditions
                    .as_deref()
                    .is_none_or(|s| !contains_locator_or_secret(s)),
            "lesson 含路径或密钥样式的内容",
        )
    }

    /// New lessons start as candidates. Only a person's approval makes one active: a model's
    /// own confidence, or how much it cites, says nothing about whether the lesson is right.
    pub fn initial_status(&self, human_approved: bool) -> LessonStatus {
        if human_approved {
            LessonStatus::Active
        } else {
            LessonStatus::Candidate
        }
    }
}

/// Where an absolute path starts. `/acceptance/5` names a field of a document instead, and a
/// lesson about writing that document has to be able to say it.
const FILE_ROOTS: [&str; 20] = [
    "Applications",
    "Library",
    "System",
    "Users",
    "Volumes",
    "bin",
    "dev",
    "etc",
    "home",
    "mnt",
    "opt",
    "private",
    "proc",
    "root",
    "run",
    "srv",
    "tmp",
    "usr",
    "var",
    "workspace",
];

/// Absolute or home paths, URLs with credentials and common secret shapes.
fn contains_locator_or_secret(text: &str) -> bool {
    let lowered = text.to_lowercase();
    text.split_whitespace().any(|word| {
        let word = word.trim_matches(|c: char| "\"'`(),;。，".contains(c));
        word.strip_prefix('/')
            .and_then(|path| path.split_once('/'))
            .is_some_and(|(root, _)| FILE_ROOTS.contains(&root))
            || word.starts_with("~/")
            || word.starts_with("file://")
            || word.len() >= 3
                && word.as_bytes()[1] == b':'
                && matches!(word.as_bytes()[2], b'\\' | b'/')
            || word.starts_with("sk-") && word.len() >= 20
            || word.starts_with("ghp_")
            || word.starts_with("AKIA") && word.len() >= 16
            || word.contains("://") && word.contains('@')
    }) || ["password=", "secret=", "token=", "api_key=", "-----begin"]
        .iter()
        .any(|pattern| lowered.contains(pattern))
}

#[derive(Debug, Copy, Clone, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum LessonVerdict {
    Helpful,
    Neutral,
    Harmful,
}

#[derive(Debug, Copy, Clone, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeSource {
    StepResult,
    Review,
    Human,
    AgentTool,
}

/// Immutable fact: this lesson was offered to this dispatch.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LessonUse {
    pub use_id: Id,
    pub lesson_id: Id,
    pub session_id: Id,
    pub turn_id: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_execution_id: Option<Id>,
}

/// Immutable fact: how one use turned out. One outcome per use.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LessonOutcome {
    pub use_id: Id,
    pub lesson_id: Id,
    pub verdict: LessonVerdict,
    pub source: OutcomeSource,
}

#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LessonStats {
    pub used: u64,
    pub helpful: u64,
    pub harmful: u64,
}

impl LessonStats {
    pub fn record(&mut self, verdict: LessonVerdict) {
        match verdict {
            LessonVerdict::Helpful => self.helpful += 1,
            LessonVerdict::Harmful => self.harmful += 1,
            LessonVerdict::Neutral => {}
        }
    }

    /// Whether the evidence of use says this lesson should stop being offered.
    pub fn should_suspend(&self) -> bool {
        self.used >= SUSPEND_MIN_USES
            && (self.harmful as f64) / (self.used as f64) >= SUSPEND_HARMFUL_RATE
    }

    /// Lower bound of the 95% Wilson interval for the helpful rate; 0 when never used.
    pub fn wilson_lower(&self) -> f64 {
        if self.used == 0 {
            return 0.0;
        }
        let (n, p, z) = (
            self.used as f64,
            self.helpful as f64 / self.used as f64,
            1.96,
        );
        let denominator = 1.0 + z * z / n;
        let centre = p + z * z / (2.0 * n);
        let margin = z * ((p * (1.0 - p) + z * z / (4.0 * n)) / n).sqrt();
        ((centre - margin) / denominator).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone, Default)]
pub struct LessonQuery {
    pub task: String,
    pub step_key: Option<String>,
    pub failure_code: Option<String>,
    pub role_ref: Option<Id>,
    pub workflow_def: Option<String>,
    /// Maximum number of lessons.
    pub k: usize,
    /// Rough token budget for the rendered block (1 token ~ 2 chars of Chinese or 4 of Latin).
    pub token_budget: usize,
    pub now: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LessonRef {
    pub lesson_id: Id,
    pub title: String,
    pub lesson: String,
}

/// Tokens of a text: lowercase alphanumeric words plus overlapping CJK bigrams.
fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut cjk: Vec<char> = Vec::new();
    let flush_cjk = |cjk: &mut Vec<char>, out: &mut Vec<String>| {
        match cjk.len() {
            0 => {}
            1 => out.push(cjk[0].to_string()),
            _ => out.extend(cjk.windows(2).map(|w| w.iter().collect::<String>())),
        }
        cjk.clear();
    };
    for c in text.chars() {
        if ('\u{4e00}'..='\u{9fff}').contains(&c) {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            cjk.push(c);
        } else if c.is_alphanumeric() || c == '_' {
            flush_cjk(&mut cjk, &mut out);
            word.extend(c.to_lowercase());
        } else {
            flush_cjk(&mut cjk, &mut out);
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
        }
    }
    flush_cjk(&mut cjk, &mut out);
    if !word.is_empty() {
        out.push(word);
    }
    out
}

fn estimated_tokens(text: &str) -> usize {
    let cjk = text
        .chars()
        .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
        .count();
    cjk / 2 + (text.chars().count() - cjk) / 4 + 1
}

/// Rank the given active lessons for one dispatch. The candidates must already be filtered to
/// the subject and project; this function re-checks status and role, applies the anti
/// condition and the budget, and keeps one slot for a lesson without enough samples.
pub fn rank_lessons(
    candidates: &[(AgentLesson, LessonStats)],
    query: &LessonQuery,
) -> Vec<LessonRef> {
    let mut query_tokens = tokens(&query.task);
    query_tokens.extend(query.step_key.iter().flat_map(|s| tokens(s)));
    query_tokens.extend(query.failure_code.iter().flat_map(|s| tokens(s)));
    let query_tokens: BTreeSet<String> = query_tokens.into_iter().collect();
    let task_lower = query.task.to_lowercase();
    let eligible: Vec<_> = candidates
        .iter()
        .filter(|(lesson, _)| {
            lesson.status == LessonStatus::Active
                && query
                    .role_ref
                    .as_ref()
                    .is_none_or(|r| r == &lesson.role_ref)
                && lesson
                    .applicability
                    .anti_conditions
                    .as_deref()
                    .is_none_or(|anti| {
                        anti.trim().is_empty() || !task_lower.contains(&anti.to_lowercase())
                    })
        })
        .collect();
    let documents: Vec<Vec<String>> = eligible
        .iter()
        .map(|(lesson, _)| {
            let a = &lesson.applicability;
            let mut doc = tokens(&lesson.title);
            doc.extend(tokens(&lesson.lesson));
            for text in a.tags.iter().chain(&a.terms) {
                doc.extend(tokens(text));
            }
            doc
        })
        .collect();
    let n = documents.len() as f64;
    let average = (documents.iter().map(Vec::len).sum::<usize>() as f64 / n.max(1.0)).max(1.0);
    let mut document_frequency: BTreeMap<&str, f64> = BTreeMap::new();
    for doc in &documents {
        for token in doc.iter().collect::<BTreeSet<_>>() {
            if query_tokens.contains(token) {
                *document_frequency.entry(token).or_default() += 1.0;
            }
        }
    }
    let mut scored: Vec<(f64, &(AgentLesson, LessonStats))> = Vec::new();
    for (index, item) in eligible.iter().enumerate() {
        let (lesson, stats) = item;
        let doc = &documents[index];
        let mut bm25 = 0.0;
        for token in &query_tokens {
            let tf = doc.iter().filter(|t| *t == token).count() as f64;
            if tf == 0.0 {
                continue;
            }
            let df = document_frequency
                .get(token.as_str())
                .copied()
                .unwrap_or(1.0);
            let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
            bm25 += idf * (tf * 2.2) / (tf + 1.2 * (0.25 + 0.75 * doc.len() as f64 / average));
        }
        let a = &lesson.applicability;
        let literal = a
            .terms
            .iter()
            .filter(|term| !term.is_empty() && task_lower.contains(&term.to_lowercase()))
            .count() as f64;
        let step = query
            .step_key
            .as_ref()
            .is_some_and(|k| a.step_keys.contains(k)) as u8 as f64;
        let failure = query
            .failure_code
            .as_ref()
            .is_some_and(|c| a.failure_codes.contains(c)) as u8 as f64;
        let workflow = query
            .workflow_def
            .as_ref()
            .is_some_and(|w| a.workflow_defs.contains(w)) as u8 as f64;
        let relevance = bm25 + literal + 2.0 * step + 2.0 * failure + workflow;
        if relevance <= 0.0 {
            continue;
        }
        let age_days = query.now.saturating_sub(lesson.updated_at) as f64 / 86_400_000.0;
        let recency = (-age_days / 180.0).exp();
        let quality = 1.0 + 0.5 * stats.wilson_lower() + 0.3 * lesson.confidence;
        scored.push((relevance * quality * (0.5 + 0.5 * recency), item));
    }
    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.1.0.lesson_id.cmp(&b.1.0.lesson_id))
    });
    let k = query.k.min(8);
    let mut picked: Vec<&(AgentLesson, LessonStats)> =
        scored.iter().take(k).map(|(_, item)| *item).collect();
    // Exploration: when everything chosen is well sampled, swap the last slot for the best
    // lesson that has not been used enough to be judged.
    const FEW: u64 = 3;
    if k > 0
        && picked.len() == k
        && picked.iter().all(|(_, stats)| stats.used >= FEW)
        && let Some((_, fresh)) = scored
            .iter()
            .skip(k)
            .find(|(_, (_, stats))| stats.used < FEW)
    {
        picked[k - 1] = fresh;
    }
    let mut budget = query.token_budget;
    let mut out = Vec::new();
    for (lesson, _) in picked {
        let cost = estimated_tokens(&lesson.title) + estimated_tokens(&lesson.lesson);
        if cost > budget {
            continue;
        }
        budget -= cost;
        out.push(LessonRef {
            lesson_id: lesson.lesson_id.clone(),
            title: lesson.title.clone(),
            lesson: lesson.lesson.clone(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lesson(id: &str, text: &str, tags: &[&str]) -> AgentLesson {
        AgentLesson {
            lesson_id: id.into(),
            subject: "s".into(),
            origin_agent_instance_id: "i".into(),
            role_ref: "role".into(),
            project_id: "p".into(),
            title: format!("{id} title"),
            lesson: text.into(),
            applicability: Applicability {
                tags: tags.iter().map(|t| t.to_string()).collect(),
                ..Applicability::default()
            },
            evidence: vec![LessonEvidence {
                snapshot_id: "snap".into(),
                session_id: None,
                turn_id: None,
                step_execution_id: None,
            }],
            confidence: 0.5,
            status: LessonStatus::Active,
            supersedes: None,
            portable: false,
            promoted_to: None,
            origin_request_id: None,
            created_at: 0,
            updated_at: 1_000,
        }
    }

    fn query(task: &str) -> LessonQuery {
        LessonQuery {
            task: task.into(),
            k: 3,
            token_budget: 800,
            now: 1_000,
            ..LessonQuery::default()
        }
    }

    #[test]
    fn validation_enforces_limits_evidence_and_rejects_locators_and_secrets() {
        let mut l = lesson("a", "当导入表格时先核对列名，因为列名常变化", &[]);
        assert!(l.validate().is_ok());
        l.lesson = "x".repeat(100_000);
        assert!(l.validate().is_ok());
        l.lesson = "末尾追加写 /acceptance/5，不写 /acceptance/-".into();
        l.validate().expect("a place in a document is not a path");
        l.lesson = "见 /Users/someone/project/secret.txt".into();
        assert!(l.validate().is_err());
        l.lesson = "使用 sk-abcdefghijklmnopqrstuv 调用".into();
        assert!(l.validate().is_err());
        l.lesson = "password=hunter2".into();
        assert!(l.validate().is_err());
        l.lesson = "ok".into();
        l.evidence.clear();
        assert!(l.validate().is_err());
        let mut l = lesson("a", "ok", &[]);
        l.confidence = 1.5;
        assert!(l.validate().is_err());
    }

    #[test]
    fn only_a_person_makes_a_lesson_active() {
        let mut l = lesson("a", "ok", &[]);
        l.confidence = 1.0;
        l.evidence.push(l.evidence[0].clone());
        assert_eq!(l.initial_status(false), LessonStatus::Candidate);
        assert_eq!(l.initial_status(true), LessonStatus::Active);
    }

    #[test]
    fn ranking_prefers_the_matching_lesson_and_hides_inactive_ones() {
        let pile = lesson("pile", "核对桩基记录的桩号和承载力", &["桩基"]);
        let other = lesson("mail", "发送邮件前核对收件人", &["邮件"]);
        let mut suspended = lesson("old", "核对桩基记录的桩号", &["桩基"]);
        suspended.status = LessonStatus::Suspended;
        let items = vec![
            (other, LessonStats::default()),
            (pile, LessonStats::default()),
            (suspended, LessonStats::default()),
        ];
        let ranked = rank_lessons(&items, &query("请处理这份桩基记录"));
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].lesson_id, "pile");
        assert!(rank_lessons(&items, &query("完全无关 zzz")).is_empty());
    }

    #[test]
    fn of_two_equal_lessons_the_fresher_one_comes_first() {
        const DAY: u64 = 86_400_000;
        let aged = |id: &str, days: u64| {
            let mut l = lesson(id, "核对桩基记录的桩号", &["桩基"]);
            l.title = "核对".into();
            l.updated_at = (1_000 - days) * DAY;
            (l, LessonStats::default())
        };
        let mut query = query("请处理这份桩基记录");
        query.now = 1_000 * DAY;
        let ranked = rank_lessons(&[aged("a", 400), aged("b", 3)], &query);
        assert_eq!(ranked[0].lesson_id, "b");
    }

    #[test]
    fn step_failure_and_anti_condition_affect_eligibility() {
        let mut l = lesson("a", "retry only after checking the receipt", &[]);
        l.applicability.step_keys = vec!["deliver".into()];
        l.applicability.failure_codes = vec!["timeout".into()];
        l.applicability.anti_conditions = Some("dry run".into());
        let items = vec![(l, LessonStats::default())];
        let mut q = query("upload");
        assert!(rank_lessons(&items, &q).is_empty());
        q.step_key = Some("deliver".into());
        q.failure_code = Some("timeout".into());
        assert_eq!(rank_lessons(&items, &q).len(), 1);
        q.task = "upload as dry run".into();
        assert!(rank_lessons(&items, &q).is_empty());
    }

    #[test]
    fn proven_lessons_rank_higher_and_the_budget_and_role_bound_the_result() {
        let a = lesson("a", "check the report totals", &[]);
        let b = lesson("b", "check the report totals", &[]);
        let items = vec![
            (
                a,
                LessonStats {
                    used: 20,
                    helpful: 1,
                    harmful: 10,
                },
            ),
            (
                b,
                LessonStats {
                    used: 20,
                    helpful: 18,
                    harmful: 0,
                },
            ),
        ];
        let mut q = query("report totals");
        let ranked = rank_lessons(&items, &q);
        assert_eq!(ranked[0].lesson_id, "b");
        q.token_budget = 1;
        assert!(rank_lessons(&items, &q).is_empty());
        q.token_budget = 800;
        q.role_ref = Some("another".into());
        assert!(rank_lessons(&items, &q).is_empty());
    }

    #[test]
    fn one_slot_explores_a_lesson_without_enough_samples() {
        let mut items = Vec::new();
        for id in ["a", "b", "c"] {
            items.push((
                lesson(id, "check the totals carefully", &[]),
                LessonStats {
                    used: 30,
                    helpful: 29,
                    harmful: 0,
                },
            ));
        }
        items.push((
            lesson("fresh", "check the totals", &[]),
            LessonStats::default(),
        ));
        let ranked = rank_lessons(&items, &query("totals"));
        assert_eq!(ranked.len(), 3);
        assert!(ranked.iter().any(|r| r.lesson_id == "fresh"));
    }

    #[test]
    fn stats_suspend_only_after_enough_uses_and_wilson_is_bounded() {
        let mut stats = LessonStats::default();
        for _ in 0..4 {
            stats.used += 1;
            stats.record(LessonVerdict::Harmful);
        }
        assert!(!stats.should_suspend());
        stats.used += 1;
        stats.record(LessonVerdict::Helpful);
        assert!(stats.should_suspend());
        assert_eq!(LessonStats::default().wilson_lower(), 0.0);
        let good = LessonStats {
            used: 100,
            helpful: 100,
            harmful: 0,
        };
        assert!(good.wilson_lower() > 0.95 && good.wilson_lower() <= 1.0);
    }

    #[test]
    fn serialization_round_trips_and_rejects_unknown_fields() {
        let l = lesson("a", "ok", &["t"]);
        let value = serde_json::to_value(&l).unwrap();
        assert_eq!(
            serde_json::from_value::<AgentLesson>(value.clone()).unwrap(),
            l
        );
        let mut bad = value;
        bad["surprise"] = serde_json::json!(1);
        assert!(serde_json::from_value::<AgentLesson>(bad).is_err());
    }
}

/// What an extractor may ask for. The extractor only proposes; the Host applies the gated
/// result, so a lesson never appears without a checked evidence reference.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum LessonOperation {
    Add {
        lesson: ProposedLesson,
    },
    /// Replace a lesson by a revised one; the old one becomes `superseded`.
    Update {
        lesson_id: Id,
        lesson: ProposedLesson,
    },
    Retire {
        lesson_id: Id,
        reason: String,
    },
    /// Fold several lessons into one new lesson; the originals become `superseded`.
    Merge {
        lesson_ids: Vec<Id>,
        lesson: ProposedLesson,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ProposedLesson {
    pub title: String,
    pub lesson: String,
    #[serde(default)]
    pub applicability: Applicability,
    pub evidence: Vec<LessonEvidence>,
    pub confidence: f64,
    #[serde(default)]
    pub portable: bool,
}

/// The extractor's whole output for one run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LessonProposal {
    pub operations: Vec<LessonOperation>,
}

impl LessonProposal {
    /// Shape checks that need no stored state: unique targets, and each proposed
    /// lesson valid once it is given an identity (see [`ProposedLesson::into_lesson`]).
    pub fn validate(&self) -> Result<()> {
        require(!self.operations.is_empty(), "lesson 提议需要至少一项操作")?;
        let mut targets = BTreeSet::new();
        for operation in &self.operations {
            let ids: Vec<&Id> = match operation {
                LessonOperation::Add { .. } => vec![],
                LessonOperation::Update { lesson_id, .. }
                | LessonOperation::Retire { lesson_id, .. } => vec![lesson_id],
                LessonOperation::Merge { lesson_ids, .. } => {
                    require(lesson_ids.len() >= 2, "合并需要至少 2 条 lesson")?;
                    lesson_ids.iter().collect()
                }
            };
            for id in ids {
                require(
                    targets.insert(id.clone()),
                    "同一条 lesson 在一次提议中只能被操作一次",
                )?;
            }
            match operation {
                LessonOperation::Retire { reason, .. } => {
                    require(!reason.trim().is_empty(), "退役需要说明原因")?
                }
                LessonOperation::Add { lesson }
                | LessonOperation::Update { lesson, .. }
                | LessonOperation::Merge { lesson, .. } => lesson
                    .clone()
                    .into_lesson(&LessonIdentity::probe())?
                    .validate()?,
            }
        }
        Ok(())
    }
}

/// Identity the Host gives a proposed lesson. The extractor never chooses ids, subject, project or
/// the origin instance.
#[derive(Debug, Clone)]
pub struct LessonIdentity {
    pub lesson_id: Id,
    pub subject: Id,
    pub origin_agent_instance_id: Id,
    pub role_ref: Id,
    pub project_id: Id,
    pub origin_request_id: Option<Id>,
    pub now: u64,
}

impl LessonIdentity {
    fn probe() -> Self {
        Self {
            lesson_id: "probe".into(),
            subject: "probe".into(),
            origin_agent_instance_id: "probe".into(),
            role_ref: "probe".into(),
            project_id: "probe".into(),
            origin_request_id: None,
            now: 0,
        }
    }
}

impl ProposedLesson {
    pub fn into_lesson(self, identity: &LessonIdentity) -> Result<AgentLesson> {
        let lesson = AgentLesson {
            lesson_id: identity.lesson_id.clone(),
            subject: identity.subject.clone(),
            origin_agent_instance_id: identity.origin_agent_instance_id.clone(),
            role_ref: identity.role_ref.clone(),
            project_id: identity.project_id.clone(),
            title: self.title.trim().to_owned(),
            lesson: self.lesson.trim().to_owned(),
            applicability: self.applicability,
            evidence: self.evidence,
            confidence: self.confidence,
            status: LessonStatus::Candidate,
            supersedes: None,
            portable: self.portable,
            promoted_to: None,
            origin_request_id: identity.origin_request_id.clone(),
            created_at: identity.now,
            updated_at: identity.now,
        };
        Ok(lesson)
    }
}

impl AgentLesson {
    /// A lesson is only as good as its sources: every evidence snapshot must be one the Host
    /// knows belongs to this subject and project.
    pub fn evidence_belongs_to(&self, known: &BTreeSet<Id>) -> bool {
        !self.evidence.is_empty() && self.evidence.iter().all(|e| known.contains(&e.snapshot_id))
    }

    /// Evidence that no longer exists suspends the lesson; there is nothing left to check it
    /// against.
    pub fn without_live_evidence(&self, live: &BTreeSet<Id>) -> bool {
        !self.evidence.iter().any(|e| live.contains(&e.snapshot_id))
    }
}

#[cfg(test)]
mod operation_tests {
    use super::*;

    fn proposed(text: &str) -> ProposedLesson {
        ProposedLesson {
            title: "T".into(),
            lesson: text.into(),
            applicability: Applicability::default(),
            evidence: vec![LessonEvidence {
                snapshot_id: "snap".into(),
                session_id: None,
                turn_id: None,
                step_execution_id: None,
            }],
            confidence: 0.6,
            portable: false,
        }
    }

    #[test]
    fn a_proposal_is_bounded_unambiguous_and_each_lesson_valid() {
        let ok = LessonProposal {
            operations: vec![
                LessonOperation::Add {
                    lesson: proposed("核对列名"),
                },
                LessonOperation::Retire {
                    lesson_id: "old".into(),
                    reason: "过时".into(),
                },
            ],
        };
        assert!(ok.validate().is_ok());
        assert!(LessonProposal { operations: vec![] }.validate().is_err());
        let twice = LessonProposal {
            operations: vec![
                LessonOperation::Retire {
                    lesson_id: "x".into(),
                    reason: "a".into(),
                },
                LessonOperation::Update {
                    lesson_id: "x".into(),
                    lesson: proposed("b"),
                },
            ],
        };
        assert!(twice.validate().is_err());
        let bad = LessonProposal {
            operations: vec![LessonOperation::Add {
                lesson: proposed("见 /home/a/b/c"),
            }],
        };
        assert!(bad.validate().is_err());
        let merge = LessonProposal {
            operations: vec![LessonOperation::Merge {
                lesson_ids: vec!["only-one".into()],
                lesson: proposed("x"),
            }],
        };
        assert!(merge.validate().is_err());
        let blank = LessonProposal {
            operations: vec![LessonOperation::Retire {
                lesson_id: "x".into(),
                reason: " ".into(),
            }],
        };
        assert!(blank.validate().is_err());
    }

    #[test]
    fn the_extractor_cannot_smuggle_identity_or_status() {
        let value = serde_json::json!({"operations":[{"op":"add","lesson":{
            "title":"t","lesson":"x","evidence":[{"snapshot_id":"s"}],"confidence":0.5,
            "status":"active"}}]});
        assert!(serde_json::from_value::<LessonProposal>(value).is_err());
        let value = serde_json::json!({"operations":[{"op":"add","lesson":{
            "title":"t","lesson":"x","evidence":[{"snapshot_id":"s"}],"confidence":0.5,
            "subject":"someone-else"}}]});
        assert!(serde_json::from_value::<LessonProposal>(value).is_err());
    }

    #[test]
    fn evidence_must_be_known_and_losing_all_of_it_suspends() {
        let l = proposed("x").into_lesson(&LessonIdentity::probe()).unwrap();
        let known: BTreeSet<Id> = ["snap".to_owned()].into();
        assert!(l.evidence_belongs_to(&known));
        assert!(!l.evidence_belongs_to(&BTreeSet::new()));
        assert!(!l.without_live_evidence(&known));
        assert!(l.without_live_evidence(&BTreeSet::new()));
    }
}
