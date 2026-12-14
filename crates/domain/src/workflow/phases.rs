//! Planning units are separate from evidence-bearing operations. An authored
//! phase permits one dispatch but never grants a new executor or bypasses a vote.
use super::*;
use serde_json::json;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhaseDispatch {
    pub primary: Id,
    pub reviews: Vec<Id>,
}

impl WorkflowDefinition {
    pub fn has_phases(&self) -> bool {
        self.stages.iter().any(|stage| stage.dispatch.is_some())
    }

    pub fn phase_dependencies(&self, key: &str) -> BTreeSet<String> {
        let owners: BTreeMap<_, _> = self.steps.iter().map(|s| (&s.key, &s.stage)).collect();
        self.steps
            .iter()
            .filter(|s| s.stage == key)
            .flat_map(|s| &s.dependencies)
            .filter_map(|d| owners.get(d).copied())
            .filter(|owner| *owner != key)
            .cloned()
            .collect()
    }

    pub(super) fn validate_phases(&self) -> Result<()> {
        if !self.has_phases() {
            return Ok(());
        }
        let operations: BTreeMap<_, _> = self.steps.iter().map(|s| (&s.key, s)).collect();
        let mut graph = vec![];
        for stage in &self.stages {
            let contract = stage
                .dispatch
                .as_ref()
                .ok_or_else(|| err("invalid_workflow", "所有阶段都需声明派发合同"))?;
            let members: Vec<_> = self.steps.iter().filter(|s| s.stage == stage.key).collect();
            require(
                !members.is_empty() && members.len() <= 32 && !operations.contains_key(&stage.key),
                "阶段与操作标识重合或超出派发上限",
            )?;
            let primary = operations
                .get(&contract.primary)
                .filter(|s| s.stage == stage.key)
                .ok_or_else(|| err("invalid_workflow", "阶段主责操作不存在"))?;
            let mut reviews = BTreeSet::new();
            require(!contract.reviews.is_empty(), "阶段需要独立验收")?;
            for key in &contract.reviews {
                let review = operations
                    .get(key)
                    .ok_or_else(|| err("invalid_workflow", "阶段验收操作不存在"))?;
                let role = self
                    .role(review)
                    .ok_or_else(|| err("invalid_workflow", "阶段验收必须由独立 Agent 执行"))?;
                require(
                    reviews.insert(key)
                        && review.stage == stage.key
                        && self.role(primary) != Some(role)
                        && self.responsible_role(primary) != Some(role)
                        && review.condition == CompletionRule::Always
                        && !review.outputs.is_empty()
                        && self.ancestors(review).contains(contract.primary.as_str()),
                    "阶段验收需要独立岗位、主责交付和可核对的产物",
                )?;
            }
            graph.push((
                stage.key.clone(),
                self.phase_dependencies(&stage.key).into_iter().collect(),
            ));
        }
        topological(&graph)?;
        Ok(())
    }

    /// One item per planning unit. A stage's task supplement is routed only
    /// to its explicitly declared primary agent, never to its reviewer.
    pub fn planning_units(&self) -> Vec<Value> {
        if !self.has_phases() {
            return self.steps.iter().map(|s|json!({"key":s.key,"name":s.name,"dependencies":s.dependencies,"agent":matches!(s.executor,StepExecutor::Agent{..}),"confirmation":s.confirmation})).collect();
        }
        self.stages.iter().filter_map(|s| {
            let dispatch = s.dispatch.as_ref()?;
            let primary = self.steps.iter().find(|step| step.key==dispatch.primary)?;
            let confirmations = self.steps.iter().filter(|step| step.stage == s.key && step.confirmation == ConfirmationPolicy::Human).map(|step| &step.key).collect::<Vec<_>>();
            Some(json!({"key":s.key, "name":s.name, "dependencies":self.phase_dependencies(&s.key),
                "agent":matches!(primary.executor, StepExecutor::Agent{..}),
                "confirmation":if confirmations.is_empty() {"automatic"} else {"human"},
                "decisions":confirmations,"reviews":dispatch.reviews}))
        }).collect()
    }

    /// Resolve only catalogued phase names. Existing operation/execution keys
    /// remain available for recovery and historical runs.
    pub fn dispatch_operations(&self, keys: Vec<Id>) -> Result<Vec<Id>> {
        let mut result = vec![];
        for key in keys {
            if self
                .stages
                .iter()
                .any(|s| s.key == key && s.dispatch.is_some())
            {
                result.extend(
                    self.steps
                        .iter()
                        .filter(|s| s.stage == key)
                        .map(|s| s.key.clone()),
                );
            } else {
                result.push(key);
            }
            require(result.len() <= 32, "展开后超出一次派发的操作上限")?;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> WorkflowDefinition {
        serde_json::from_value(json!({"schema_version":6,"stages":[
            {"key":"prepare","name":"Preparation", "dispatch":{"primary":"draft","reviews":["review"]}},
            {"key":"publish","name":"Delivery","dispatch":{"primary":"ready","reviews":["check"]}}],
            "steps":[
            {"stage":"prepare","key":"draft","name":"Draft","executor":{"type":"agent","role_ref":"author:1"},
            "task_instructions":"Draft","outputs":{"result":{"delivery_ref":"doc:1"}}},
            {"stage":"prepare","key":"review","name":"Review","executor":{"type":"agent","role_ref":"reviewer:1"},
            "task_instructions":"Review","confirmation":"human","dependencies":["draft"],"outputs":{"result":{"delivery_ref":"doc:1"}}},
            {"stage":"publish","key":"ready","name":"Ready","executor":{"type":"agent","role_ref":"author:1"},
            "task_instructions":"Deliver","dependencies":["review"],"outputs":{"result":{"delivery_ref":"doc:1"}}},
            {"stage":"publish","key":"check","name":"Check","executor":{"type":"agent","role_ref":"reviewer:1"},
            "task_instructions":"Check","dependencies":["ready"],"outputs":{"result":{"delivery_ref":"doc:1"}}}
            ]})).unwrap()
    }
    #[test]
    fn manager_plans_and_dispatches_phases_but_does_not_change_operations_or_decisions() {
        let doc = document();
        let units = doc.planning_units();
        assert_eq!(units.len(), 2);
        assert_eq!(units[0]["decisions"], json!(["review"]));
        assert_eq!(units[1]["dependencies"], json!(["prepare"]));
        let mut proposal: AgentPlanProposal =
            serde_json::from_value(json!({"reason":"test","nodes":[
            {"key":"prepare","dependencies":[],"task":"Guide the author"},
            {"key":"publish","dependencies":["prepare"]}]}))
            .unwrap();
        let refined = proposal.refine(doc.clone()).unwrap();
        assert_eq!(
            refined.dispatch_operations(vec!["prepare".into()]).unwrap(),
            ["draft", "review"]
        );
        assert_eq!(refined.steps[1..], doc.steps[1..]);
        assert!(
            refined.steps[0]
                .task_instructions
                .as_ref()
                .unwrap()
                .contains("Guide the author")
        );
        proposal.nodes[1].dependencies.clear();
        assert!(proposal.refine(doc.clone()).is_err());
        proposal.nodes.pop();
        assert!(proposal.refine(doc).is_err());
    }
    #[test]
    fn phase_cannot_approve_itself_or_lose_the_independent_reviewer() {
        let mut doc = document();
        doc.steps[1].executor = doc.steps[0].executor.clone();
        assert!(doc.validate().is_err());
        let mut doc = document();
        doc.stages[0].dispatch.as_mut().unwrap().reviews.clear();
        assert!(doc.validate().is_err());
        let mut doc = document();
        doc.steps[1].dependencies.clear();
        assert!(doc.validate().is_err());
    }
}
