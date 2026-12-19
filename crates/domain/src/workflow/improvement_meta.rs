//! Recursion rules for improving the improvement machinery itself.
//!
//! A *meta asset* is any asset inside the closure of an improvement policy: its proposal,
//! feedback and review workflows, its proposer and reviewer Agents, and the policy itself. A
//! request that targets a meta asset is a *meta request*. These rules stop improvement from
//! rewriting its own judge, escalating its own authority, or running unattended on itself.
use crate::*;
use std::collections::BTreeSet;

/// Default and hard upper bound for recursion depth (an ordinary request has depth 0).
pub const DEFAULT_MAX_DEPTH: u64 = 1;

/// The assets one policy depends on to run an improvement.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PolicyClosure {
    pub assets: BTreeSet<Id>,
}

impl PolicyClosure {
    pub fn of<'a>(assets: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            assets: assets
                .into_iter()
                .filter(|a| !a.is_empty())
                .map(str::to_owned)
                .collect(),
        }
    }
    pub fn contains(&self, asset: &str) -> bool {
        self.assets.contains(asset)
    }
}

/// Rule 2: a policy never targets an asset of its own closure.
pub fn check_not_self_referential(target: &str, own: &PolicyClosure) -> Result<()> {
    require(
        !own.contains(target),
        "改进策略不能以自己闭包内的资产为目标",
    )
}

/// Facts about one request, read by the Host.
#[derive(Debug, Clone, Default)]
pub struct MetaRequest {
    /// Closures of every other enabled policy of the project.
    pub other_closures: Vec<PolicyClosure>,
    /// Closure of the policy that would run this request.
    pub own: PolicyClosure,
    pub target: Id,
    pub depth: u64,
    pub max_depth: u64,
    pub require_human_decision: bool,
    /// The reviewer Agent took part, as proposer, in a request that adopted its own review rules.
    pub reviewer_adopted_by_proposer: bool,
    /// The candidate passes the frozen history of earlier review decisions.
    pub passes_frozen_history: bool,
    pub relaxes_permissions: bool,
    pub relaxes_budget: bool,
    /// Another meta request for this target is in flight.
    pub meta_in_flight_for_target: bool,
    /// The target has an active canary.
    pub canary_active_for_target: bool,
}

impl MetaRequest {
    pub fn is_meta(&self) -> bool {
        self.other_closures.iter().any(|c| c.contains(&self.target))
    }

    /// The seven rules. An ordinary request (target outside every closure) always passes
    /// the meta rules, but still may not target its own closure.
    pub fn check(&self) -> Result<()> {
        check_not_self_referential(&self.target, &self.own)?;
        if !self.is_meta() {
            return Ok(());
        }
        let limit = self
            .max_depth
            .clamp(1, DEFAULT_MAX_DEPTH.max(self.max_depth));
        require(
            self.depth <= limit && self.depth >= 1,
            "元改进的递归深度超出上限",
        )?;
        require(
            self.require_human_decision,
            "元改进必须由人工确认，不能自行采用",
        )?;
        require(
            !self.reviewer_adopted_by_proposer,
            "评审者不能来自由当前提议者参与采用的请求",
        )?;
        require(
            self.passes_frozen_history,
            "元候选必须通过冻结的历史评审决定",
        )?;
        require(
            !self.relaxes_permissions && !self.relaxes_budget,
            "元改进不得放宽权限或预算",
        )?;
        require(
            !self.meta_in_flight_for_target && !self.canary_active_for_target,
            "该目标已有在途的元改进或活动灰度",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ordinary() -> MetaRequest {
        MetaRequest {
            own: PolicyClosure::of(["proposal", "feedback", "reviewer", "proposer"]),
            other_closures: vec![PolicyClosure::of(["other-proposal", "other-reviewer"])],
            target: "business-workflow".into(),
            depth: 0,
            max_depth: DEFAULT_MAX_DEPTH,
            require_human_decision: false,
            passes_frozen_history: true,
            ..MetaRequest::default()
        }
    }

    fn meta() -> MetaRequest {
        MetaRequest {
            target: "other-reviewer".into(),
            depth: 1,
            require_human_decision: true,
            ..ordinary()
        }
    }

    #[test]
    fn an_ordinary_request_is_unaffected_but_never_targets_its_own_closure() {
        assert!(ordinary().check().is_ok());
        assert!(!ordinary().is_meta());
        let mut own = ordinary();
        own.target = "reviewer".into();
        assert!(own.check().is_err());
    }

    #[test]
    fn a_meta_request_passes_only_when_every_rule_holds() {
        assert!(meta().is_meta());
        assert!(meta().check().is_ok());
        type Break = fn(&mut MetaRequest);
        let breakers: [(&str, Break); 8] = [
            ("depth zero", |r| r.depth = 0),
            ("too deep", |r| r.depth = 2),
            ("no human", |r| r.require_human_decision = false),
            ("reviewer adopted by proposer", |r| {
                r.reviewer_adopted_by_proposer = true
            }),
            ("fails history", |r| r.passes_frozen_history = false),
            ("relaxes permissions", |r| r.relaxes_permissions = true),
            ("relaxes budget", |r| r.relaxes_budget = true),
            ("in flight", |r| r.meta_in_flight_for_target = true),
        ];
        for (name, break_it) in breakers {
            let mut request = meta();
            break_it(&mut request);
            assert!(request.check().is_err(), "{name} must be rejected");
        }
        let mut canary = meta();
        canary.canary_active_for_target = true;
        assert!(canary.check().is_err());
    }

    #[test]
    fn depth_can_be_raised_by_the_policy_but_never_to_unbounded() {
        let mut request = meta();
        request.depth = 2;
        request.max_depth = 2;
        assert!(request.check().is_ok());
        request.depth = 3;
        assert!(request.check().is_err());
    }
}
