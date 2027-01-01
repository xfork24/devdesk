//! Disposable dependency frontier. The authoritative instance has already been
//! read. No decision, permission, command input or read-set witness is cached.
use crate::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct DriverIndexes(crate::runtime_callbacks::RuntimeCursor<BTreeMap<Id, Frontier>>);

struct Node {
    id: Id,
    key: Id,
    node: Id,
    status: StepExecutionStatus,
    // None means missing definition or unresolved dependency.
    dependencies: Option<Vec<usize>>,
    successors: Vec<usize>,
}

struct Frontier {
    project: Id,
    workflow: Id,
    graph: Vec<(Id, Vec<Id>)>,
    plan: Id,
    control: u64,
    nodes: Vec<Node>,
    candidates: BTreeSet<(Id, usize)>,
}

fn done(status: &StepExecutionStatus) -> bool {
    matches!(
        status,
        StepExecutionStatus::Completed | StepExecutionStatus::Skipped
    )
}

impl Frontier {
    fn build(instance: &ConfiguredWorkflowInstance) -> Self {
        let definitions = instance
            .plan
            .document
            .steps
            .iter()
            .map(|s| (&s.node_id, s))
            .collect::<BTreeMap<_, _>>();
        let positions = instance
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| (&s.step, i))
            .collect::<BTreeMap<_, _>>();
        let mut nodes: Vec<Node> = instance
            .steps
            .iter()
            .map(|s| Node {
                id: s.id.clone(),
                key: s.step.clone(),
                node: s.node_id.clone(),
                status: s.status.clone(),
                dependencies: definitions.get(&s.node_id).and_then(|d| {
                    d.dependencies
                        .iter()
                        .map(|k| positions.get(k).copied())
                        .collect()
                }),
                successors: Vec::new(),
            })
            .collect();
        for i in 0..nodes.len() {
            if let Some(deps) = nodes[i].dependencies.clone() {
                for j in deps {
                    nodes[j].successors.push(i);
                }
            }
        }
        let mut index = Self {
            project: instance.project_id.clone(),
            workflow: instance.plan.workflow_revision_id.clone(),
            graph: instance
                .plan
                .document
                .steps
                .iter()
                .map(|s| (s.node_id.clone(), s.dependencies.clone()))
                .collect(),
            plan: instance.active_plan_revision_id.clone(),
            control: instance.control_version,
            nodes,
            candidates: Default::default(),
        };
        for i in 0..index.nodes.len() {
            index.refresh(i);
        }
        index
    }

    fn refresh(&mut self, i: usize) {
        let node = &self.nodes[i];
        let possible = match node.status {
            StepExecutionStatus::Queued => node
                .dependencies
                .as_ref()
                .is_some_and(|deps| deps.iter().all(|j| done(&self.nodes[*j].status))),
            StepExecutionStatus::WaitingConfirmation
            | StepExecutionStatus::AwaitingAcceptance
            | StepExecutionStatus::Failed
            | StepExecutionStatus::Cancelled
            | StepExecutionStatus::WaitingInput
            | StepExecutionStatus::NeedsReconciliation => true,
            _ => false,
        };
        if possible {
            self.candidates.insert((node.id.clone(), i));
        } else {
            self.candidates.remove(&(node.id.clone(), i));
        }
    }

    // The immutable plan revision fixes all edges. Replacements, retries,
    // reshuffling and changes of control invalidate the positional mapping.
    fn update(&mut self, instance: &ConfiguredWorkflowInstance) -> bool {
        if self.plan.is_empty()
            || self.plan != instance.active_plan_revision_id
            || self.project != instance.project_id
            || self.workflow != instance.plan.workflow_revision_id
            || self.control != instance.control_version
            || self.graph.len() != instance.plan.document.steps.len()
            || self
                .graph
                .iter()
                .zip(&instance.plan.document.steps)
                .any(|((id, deps), s)| id != &s.node_id || deps != &s.dependencies)
            || self.nodes.len() != instance.steps.len()
        {
            return false;
        }
        let mut dirty = Vec::new();
        for (i, (old, new)) in self.nodes.iter_mut().zip(&instance.steps).enumerate() {
            if old.id != new.id || old.node != new.node_id || old.key != new.step {
                return false;
            }
            if old.status != new.status {
                dirty.push(i);
                if done(&old.status) != done(&new.status) {
                    dirty.extend_from_slice(&old.successors);
                }
                old.status = new.status.clone();
            }
        }
        for i in dirty {
            self.refresh(i);
        }
        true
    }
}

impl Engine {
    pub(crate) fn driver_candidates<'a>(
        &self,
        member: &'a crate::workflow_commits::WorkflowHeaderFacts,
    ) -> Vec<&'a StepExecution> {
        let _span = self.store.observe_query("driver.frontier");
        let instance = &member.instance;
        // Only the handoff of a disposable index takes the engine lock.
        let old = self.driver_indexes.0.lock().remove(&member.record.id);
        let index = old
            .and_then(|mut index| {
                let _span = self.store.observe_query("driver.frontier_update");
                index.update(instance).then_some(index)
            })
            .unwrap_or_else(|| {
                let _span = self.store.observe_query("driver.frontier_build");
                Frontier::build(instance)
            });
        let result = index
            .candidates
            .iter()
            .map(|(_, i)| &instance.steps[*i])
            .collect::<Vec<_>>();
        #[cfg(debug_assertions)]
        {
            let defs = instance
                .plan
                .document
                .steps
                .iter()
                .map(|s| (&s.node_id, s))
                .collect::<BTreeMap<_, _>>();
            let state = instance
                .steps
                .iter()
                .map(|s| (&s.step, &s.status))
                .collect::<BTreeMap<_, _>>();
            let mut expected = instance
                .steps
                .iter()
                .filter(|s| match s.status {
                    StepExecutionStatus::Queued => defs.get(&s.node_id).is_some_and(|d| {
                        d.dependencies
                            .iter()
                            .all(|k| state.get(k).is_some_and(|v| done(v)))
                    }),
                    StepExecutionStatus::WaitingConfirmation
                    | StepExecutionStatus::AwaitingAcceptance
                    | StepExecutionStatus::Failed
                    | StepExecutionStatus::Cancelled
                    | StepExecutionStatus::WaitingInput
                    | StepExecutionStatus::NeedsReconciliation => true,
                    _ => false,
                })
                .map(|s| &s.id)
                .collect::<Vec<_>>();
            expected.sort();
            debug_assert_eq!(expected, result.iter().map(|s| &s.id).collect::<Vec<_>>());
        }
        if index.nodes.len() <= 1024
            && index.graph.len() <= 1024
            && index
                .graph
                .iter()
                .map(|(_, deps)| deps.len())
                .sum::<usize>()
                <= 4096
        {
            let mut entries = self.driver_indexes.0.lock();
            let evicted = (entries.len() >= 16 && !entries.contains_key(&member.record.id))
                .then(|| entries.pop_first());
            let replaced = entries.insert(member.record.id.clone(), index);
            drop(entries);
            drop((evicted, replaced));
        }
        result
    }
}
