//! A missing evidence item: what is missing, where it comes from, what ends it
//! and who has to act. A build and a candidate check answer with every gap at
//! once, and only a gap the delivery itself caused sends the delivery back.
use super::rules::{Rule, step_evidence};
use super::*;

/// Who can end a gap. `step_evidence` in the registry names the usual owner of
/// an item; a check that knows better says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::domains) enum Owner {
    /// The implementing side changes the delivered service.
    Delivery,
    /// The platform's run or its configuration: retry, nobody reworks anything.
    Platform,
    /// The delegating side's signed contract or cases.
    Delegating,
    /// The pilot who places the first order.
    Pilot,
}

impl Owner {
    pub fn id(self) -> &'static str {
        match self {
            Self::Delivery => "delivery",
            Self::Platform => "platform",
            Self::Delegating => "delegating",
            Self::Pilot => "pilot",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Delivery => "研发交付",
            Self::Platform => "平台",
            Self::Delegating => "委托方",
            Self::Pilot => "试点人员",
        }
    }

    /// An owner the registry does not name is a mistake in it. Nobody's work is
    /// sent back for that.
    pub fn of(item: &Value) -> Self {
        [Self::Delivery, Self::Delegating, Self::Pilot]
            .into_iter()
            .find(|owner| item["owner"] == owner.id())
            .unwrap_or(Self::Platform)
    }
}

/// Why a check found nothing, and who answers for it when that is not the
/// item's usual owner.
#[derive(Debug)]
pub(super) struct Lack {
    detail: String,
    owner: Option<Owner>,
}

impl Lack {
    pub fn by(owner: Owner, detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            owner: Some(owner),
        }
    }
}

impl From<String> for Lack {
    fn from(detail: String) -> Self {
        Self {
            detail,
            owner: None,
        }
    }
}

impl From<&str> for Lack {
    fn from(detail: &str) -> Self {
        detail.to_owned().into()
    }
}

/// One missing item, with the sentence that names its source and what ends it.
#[derive(Debug, Clone)]
pub(in crate::domains) struct Gap {
    pub id: &'static str,
    pub title: &'static str,
    pub owner: Owner,
    pub detail: String,
    pub line: String,
}

impl Gap {
    pub(super) fn new(item: &'static Value, lack: Lack) -> Self {
        let cell = |name: &str| item[name].as_str().unwrap_or_default();
        let Lack { detail, owner } = lack;
        let owner = owner.unwrap_or_else(|| Owner::of(item));
        let shown = if detail.is_empty() {
            String::new()
        } else {
            format!("，{}", detail.trim_end_matches('。'))
        };
        Self {
            id: cell("id"),
            title: cell("title"),
            owner,
            line: format!(
                "[{}] {}（{}）{shown}。责任方：{}。来源：{}。解除：{}",
                cell("rule"),
                cell("title"),
                cell("id"),
                owner.title(),
                cell("source"),
                cell("unblocked_by")
            ),
            detail,
        }
    }

    /// A gap for a reason outside the list's own check.
    pub fn stated(step: &str, id: &str, detail: String) -> Option<Self> {
        step_evidence(step)
            .iter()
            .find(|item| item["id"] == id)
            .map(|item| Self::new(item, detail.into()))
    }

    /// Only the operator can end it, so an unchanged retry gives the same answer.
    fn configured(&self) -> bool {
        matches!(self.id, "acceptance.trust" | "acceptance.page")
    }
}

/// Every missing item in one text, so nobody discovers them one at a time.
pub(super) fn refusal(gaps: &[Gap]) -> String {
    let lines: Vec<String> = gaps
        .iter()
        .enumerate()
        .map(|(i, gap)| format!("{}）{}", i + 1, gap.line))
        .collect();
    format!("缺少 {} 项凭据。{}。", gaps.len(), lines.join("；"))
}

pub(super) fn unconfigured(message: String) -> Error {
    err("configuration_required", message).technical_not_applied()
}

/// Who has to act first. The platform's gaps alone are never anybody's rework.
fn answering(gaps: &[Gap]) -> Owner {
    [Owner::Delivery, Owner::Delegating]
        .into_iter()
        .find(|owner| gaps.iter().any(|gap| gap.owner == *owner))
        .unwrap_or(Owner::Platform)
}

/// What the platform did not do can be tried again, once the operator
/// configured it where that is what is missing.
fn retry(gaps: &[Gap], message: String) -> Error {
    if gaps.iter().any(Gap::configured) {
        return unconfigured(message);
    }
    err("trial_unavailable", message).technical_not_applied()
}

/// E8 for a finished build. What the delivered service never did is its defect,
/// whatever else is missing beside it. Public cases that cannot show an item
/// are changed by the delegating side, not by a retry or by the developer.
pub(super) fn require_complete(gaps: &[Gap]) -> Result<()> {
    if gaps.is_empty() {
        return Ok(());
    }
    let message = Rule::E8.issue(refusal(gaps));
    Err(match answering(gaps) {
        Owner::Delivery => err(devdesk_core::UPSTREAM_DEFECT_CODE, message).technical_not_applied(),
        Owner::Delegating => err("signed_cases_insufficient", message).technical_not_applied(),
        _ => retry(gaps, message),
    })
}

/// E11 for the implementing side's candidate check, which judges by the same
/// list before it issues the receipt a build relies on. Only an error without a
/// technical failure refuses the candidate.
pub(in crate::domains) fn require_checkpoint(gaps: &[Gap]) -> Result<()> {
    if gaps.is_empty() {
        return Ok(());
    }
    let message = Rule::E11.issue(refusal(gaps));
    let refused = |advice: &str| err("invalid_params", format!("{message}{advice}"));
    Err(match answering(gaps) {
        Owner::Delivery => refused("责任方为研发交付的缺项改好后重新提交，其余缺项不用改代码"),
        Owner::Delegating => {
            refused("这不是代码缺陷，不要改实现。请用 needs_input 请委托方补齐公开用例")
        }
        _ => retry(gaps, message),
    })
}
