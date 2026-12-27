//! Project-local policy membership and deterministic, read-only trigger matching.
use super::*;
use std::collections::BTreeSet;

pub(super) type Policy = (ResourceSnapshot, ImprovementPolicy);
pub(super) const DIRECTORY: &str = "workflow_improvement_directory";

pub(super) fn default_id() -> Id {
    DEFAULT_IMPROVEMENT_POLICY.into()
}
pub(super) fn is_default(id: &str) -> bool {
    id == DEFAULT_IMPROVEMENT_POLICY
}
pub(super) fn valid_id(id: &str) -> Result<()> {
    if (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
    {
        Ok(())
    } else {
        Err(err(
            "invalid_params",
            "策略 ID 为 1–64 个字母、数字、点、下划线或短横线",
        ))
    }
}
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum Specificity {
    #[default]
    Team,
    Role,
    Asset,
}
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Source {
    WorkflowFailure,
    Discussion,
    /// A finding of the observer. No event of a business run matches it.
    Finding,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub(super) struct Rule {
    scope: Specificity,
    #[serde(skip_serializing_if = "Option::is_none")]
    role_ref: Option<Id>,
    sources: Vec<Source>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) accept_handoff: bool,
    /// Explicit permission to open development work from this project's own judgements.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) auto_route: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure_kind: Option<ExecutionFailureKind>,
    priority: u16,
    pub(super) threshold: u16,
    pub(super) cooldown_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at: Option<u64>,
}
impl Default for Rule {
    fn default() -> Self {
        Self {
            scope: Specificity::Team,
            role_ref: None,
            sources: vec![Source::WorkflowFailure, Source::Discussion],
            accept_handoff: false,
            auto_route: false,
            failure_kind: None,
            priority: 0,
            threshold: 1,
            cooldown_ms: 0,
            expires_at: None,
        }
    }
}
impl Rule {
    /// Whether a person may hand findings of the observer to this policy.
    pub(super) fn accepts_findings(&self) -> bool {
        self.sources.contains(&Source::Finding)
    }
    /// Such a policy waits for no failure of a run, so it names none.
    pub(super) fn only_findings(&self) -> bool {
        self.sources == [Source::Finding]
    }
    pub(super) fn implicit(&self) -> bool {
        self == &Self::default()
    }
    pub(super) fn expired(&self, at: u64) -> bool {
        self.expires_at.is_some_and(|deadline| at >= deadline)
    }
    pub(super) fn validate(&self, role: Option<&str>) -> Result<()> {
        require(
            !self.auto_route
                || (self.only_findings()
                    && self.scope == Specificity::Team
                    && self.failure_kind.is_none()
                    && self.threshold == 1
                    && self.cooldown_ms == 0
                    && !self.accept_handoff),
            "自动转交只允许按本项目已归类事项逐项立项",
        )?;
        require(
            !self.sources.is_empty()
                && self.sources.len() <= 2
                && (self.sources.len() == 1 || self.sources[0] != self.sources[1])
                && (1..=1000).contains(&self.threshold)
                && self.cooldown_ms <= 31_536_000_000
                && !self.expired(now())
                && match self.scope {
                    Specificity::Role => role.is_some() && role == self.role_ref.as_deref(),
                    _ => self.role_ref.is_none(),
                },
            "策略须绑定正确的提案角色、不同的触发来源及有效阈值、冷却期和授权期限",
        )
    }
}

#[derive(Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Trigger {
    Periodic {
        workflow_ref: Id,
        step: Id,
        agent_ref: Id,
    },
    WorkflowFailure {
        workflow_ref: Id,
        step: Id,
        code: Id,
        kind: ExecutionFailureKind,
        role_ref: Option<Id>,
    },
    Handoff {
        asset: ImprovementAsset,
        role_ref: Id,
    },
    Discussion {
        proposer_ref: Id,
        role_ref: Id,
    },
}
impl ImprovementPolicy {
    pub(super) fn asset_key(&self) -> String {
        if self.diagnosis.is_some() {
            return format!("diagnosis:{}", self.baseline_ref);
        }
        match (&self.skill, &self.platform) {
            (Some(target), _) => match &target.personal {
                Some(method) => format!(
                    "method:{}:{}:{}",
                    self.skill_agent(),
                    method.method_id,
                    target.skill_ref
                ),
                None => format!("skill:{}", target.skill_ref),
            },
            (_, Some(target)) => format!(
                "platform:{}:{}:{}",
                target.entity_type_ref,
                target.delivery_workflow_ref,
                target.package_digest.as_deref().unwrap_or_default()
            ),
            _ => format!("workflow:{}", self.baseline_ref),
        }
    }
    fn applies(&self, trigger: &Trigger, at: u64) -> bool {
        let rule = &self.matching;
        if self.collecting()
            && !matches!(trigger, Trigger::WorkflowFailure {code,..} if code==sampling::FAILURE)
        {
            return false;
        }
        if !self.enabled || rule.expired(at) {
            return false;
        }
        let (source, role) = match trigger {
            Trigger::Periodic {
                workflow_ref,
                step,
                agent_ref,
            } => {
                return self
                    .personal()
                    .is_some_and(|p| p.auto_reflect && p.periodic_tasks.is_some())
                    && self.skill_agent() == agent_ref
                    && &self.baseline_ref == workflow_ref
                    && self
                        .skill
                        .as_ref()
                        .is_some_and(|s| &s.evaluation_step == step);
            }
            Trigger::WorkflowFailure {
                workflow_ref,
                step,
                code,
                kind,
                role_ref,
            } => {
                if self.personal().is_some_and(|p| !p.auto_reflect)
                    || workflow_ref != &self.baseline_ref
                    || (self.diagnosis.is_none()
                        && (step != &self.failure_step || code != &self.failure_code))
                    || rule.failure_kind.is_some_and(|expected| expected != *kind)
                {
                    return false;
                }
                (Source::WorkflowFailure, role_ref.as_ref())
            }
            Trigger::Handoff { asset, role_ref } => {
                if !rule.accept_handoff
                    || *asset != self.asset()
                    || self.skill.is_some()
                    || self.diagnosis.is_some()
                    || (self.platform.is_none() && !self.manager()["agent_ref"].is_string())
                {
                    return false;
                }
                (Source::Discussion, Some(role_ref))
            }
            Trigger::Discussion {
                proposer_ref,
                role_ref,
            } => {
                if self.personal().is_some() && proposer_ref != self.skill_agent() {
                    return false;
                }
                if proposer_ref != &self.proposer_ref
                    && proposer_ref != self.skill_agent()
                    && self.manager()["agent_ref"].as_str() != Some(proposer_ref.as_str())
                {
                    return false;
                }
                (Source::Discussion, Some(role_ref))
            }
        };
        rule.sources.contains(&source)
            && rule
                .role_ref
                .as_ref()
                .is_none_or(|required| Some(required) == role)
    }
    fn rank(&self) -> (Specificity, u16) {
        (self.matching.scope, self.matching.priority)
    }
}
pub(super) struct Group<'a> {
    pub(super) selected: Option<&'a Policy>,
    pub(super) detail: Value,
    pub(super) diagnostic: bool,
}

pub(super) fn groups<'a>(policies: &'a [Policy], trigger: &Trigger) -> Vec<Group<'a>> {
    let mut groups = BTreeMap::<String, Vec<&Policy>>::new();
    let at = now();
    for policy in policies.iter().filter(|(_, p)| p.applies(trigger, at)) {
        groups.entry(policy.1.asset_key()).or_default().push(policy);
    }
    let fields = match trigger {
        Trigger::Periodic { .. } => {
            json!(["project_id", "execution_id", "agent_ref", "asset_revision"])
        }
        Trigger::WorkflowFailure { .. } => {
            json!(["project_id", "execution_id", "source_ref", "asset_revision"])
        }
        Trigger::Discussion { .. } | Trigger::Handoff { .. } => {
            json!(["project_id", "turn_id", "snapshot_ids", "asset_revision"])
        }
    };
    let mut out = vec![];
    for (asset, mut rows) in groups {
        // Stable ordering is for display only. A lexical ID cannot break an authorization tie.
        rows.sort_by_key(|(_, policy)| std::cmp::Reverse(policy.rank()));
        let best = rows[0].1.rank();
        let mut tied = rows
            .iter()
            .take_while(|(_, p)| p.rank() == best)
            .map(|(_, p)| p.policy_id.as_str())
            .collect::<Vec<_>>();
        let selected = (tied.len() == 1).then_some(rows[0]);
        if selected.is_some() {
            tied.clear();
        }
        let matches = rows.iter().map(|(row, p)| {
            json!({"policy_id":p.policy_id,"revision":row.revision,"priority":p.matching.priority,
                "reason":p.matching.scope,"threshold":p.matching.threshold,
                "cooldown_ms":p.matching.cooldown_ms,"expires_at":p.matching.expires_at})
        }).collect::<Vec<_>>();
        let detail = json!({"asset_key":asset,"matches":matches,"dedup_fields":fields,
            "selected":selected.map(|(_, p)| &p.policy_id),"decision_required":tied});
        out.push(Group {
            selected,
            detail,
            diagnostic: rows[0].1.diagnosis.is_some(),
        });
    }
    // Existing installations explicitly allow parallel, separately delegated
    // assets. Only an active opt-in to automatic routing changes that contract.
    if matches!(trigger, Trigger::WorkflowFailure { .. })
        && policies
            .iter()
            .any(|(_, p)| p.enabled && p.matching.auto_route && !p.matching.expired(at))
    {
        guard_failure_ownership(&mut out);
    }
    out
}

// Ranking is local to an asset. A high priority in one scope gives no
// permission to choose that asset over another one for the same execution.
fn guard_failure_ownership(groups: &mut [Group<'_>]) {
    if groups.iter().filter(|g| !g.diagnostic).count() <= 1 {
        return;
    }
    let candidates = groups
        .iter()
        .filter(|g| !g.diagnostic)
        .flat_map(|g| {
            g.detail["selected"].as_str().into_iter().chain(
                g.detail["decision_required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            )
        })
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    for group in groups.iter_mut().filter(|g| !g.diagnostic) {
        group.selected = None;
        group.detail["selected"] = Value::Null;
        group.detail["decision_required"] = json!(candidates);
        group.detail["conflict"] = json!("multiple_repair_assets");
    }
}

impl Engine {
    // Only membership is shared. Reconfiguring one policy never bumps another policy's version.
    pub(super) fn policy_names(&self, project: &str) -> Result<(ResourceSnapshot, BTreeSet<Id>)> {
        let row = one(
            self.store.as_ref(),
            "governance",
            &format!("{DIRECTORY}:{project}"),
        )?;
        let ids = if row.value.is_some() {
            let stored = restored(self, &row)?;
            require(
                stored.r#type == DIRECTORY && stored.scope == Scope::project(project),
                "改进策略目录不属于当前项目",
            )?;
            stored.decode()?
        } else {
            BTreeSet::new()
        };
        Ok((row, ids))
    }
    pub(super) fn policies(&self, project: &str) -> Result<(ReadSet, Vec<Policy>)> {
        let (directory, mut ids) = self.policy_names(project)?;
        ids.insert(default_id());
        let keys = ids
            .iter()
            .map(|id| ResourceKey::new("governance", policy_key(project, id)))
            .collect::<Vec<_>>();
        let rows = self.store.read_resources(&keys)?;
        require(
            rows.len() == keys.len()
                && rows
                    .iter()
                    .zip(&keys)
                    .all(|(row, key)| &row.resource == key),
            "策略集合读取不完整",
        )?;
        let reads = ReadSet::new(
            std::iter::once(version(&directory))
                .chain(rows.iter().map(version))
                .collect(),
        )?;
        let mut policies = vec![];
        for (id, row) in ids.into_iter().zip(rows) {
            if row.value.is_none() && is_default(&id) {
                continue;
            }
            let stored = restored(self, &row)?;
            let policy: ImprovementPolicy = stored.decode()?;
            require(
                stored.r#type == POLICY
                    && stored.scope == Scope::project(project)
                    && stored.definition_id == id
                    && policy.policy_id == id
                    && row.revision == stored.revision,
                "改进策略身份或版本不一致",
            )?;
            policies.push((row, policy));
        }
        Ok((reads, policies))
    }

    pub(super) fn policy_view(&self, project: &str, params: &Value) -> Result<Value> {
        let (_, policies) = self.policies(project)?;
        if params["view"] == "match" {
            let trigger = Trigger::deserialize(&params["trigger"])
                .map_err(|e| err("invalid_params", e.to_string()))?;
            return Ok(
                json!({"groups":groups(&policies,&trigger).into_iter().map(|g|g.detail).collect::<Vec<_>>() }),
            );
        }
        let limit = params["limit"].as_u64().unwrap_or(20).clamp(1, 100) as usize;
        let after = params["after"].as_str().unwrap_or("");
        let mut items = policies
            .iter()
            .filter(|(_, p)| p.policy_id.as_str() > after)
            .take(limit + 1)
            .map(|(row, p)| {
                json!({"policy_id":p.policy_id,"revision":row.revision,"enabled":p.enabled,
                "proposer_ref":p.proposer_ref,"asset_key":p.asset_key(),"matching":p.matching,
                "skill_agent_ref":p.skill.as_ref().map(|_|p.skill_agent()),"manager_agent_ref":p.manager()["agent_ref"]})
            })
            .collect::<Vec<_>>();
        let next = (items.len() > limit).then(|| items[limit - 1]["policy_id"].clone());
        items.truncate(limit);
        Ok(json!({"items":items,"next_after":next}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_may_coexist_but_competing_repair_assets_defer() {
        let group = |name: &str, diagnostic: bool| Group {
            selected: None,
            detail: json!({"selected":name,"decision_required":[]}),
            diagnostic,
        };
        let mut groups = vec![group("diagnose", true), group("method", false)];
        guard_failure_ownership(&mut groups);
        assert_eq!(groups[1].detail["selected"], "method");
        groups.push(group("workflow", false));
        guard_failure_ownership(&mut groups);
        assert_eq!(groups[0].detail["selected"], "diagnose");
        for group in &groups[1..] {
            assert!(group.detail["selected"].is_null());
            assert_eq!(
                group.detail["decision_required"],
                json!(["method", "workflow"])
            );
        }
    }
}
