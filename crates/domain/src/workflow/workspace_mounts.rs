//! A workspace snapshot in a step's inputs is a reference: without a mount the
//! Agent sees an identifier and an empty directory. The base workflow shows
//! which deliveries are mountable, so the compiler supplies the mount a planner
//! left out instead of letting a step judge files it never received.
use super::*;

/// Every delivery `doc` mounts for one of its own steps.
fn mounted_deliveries(doc: &WorkflowDefinition) -> BTreeSet<Id> {
    doc.steps
        .iter()
        .filter_map(|step| {
            let name = step.access.workspace_input.as_ref()?;
            delivered(doc, step.inputs.get(name)?)
        })
        .collect()
}

/// The delivery a binding hands over as a whole. One field of it is data.
fn delivered(doc: &WorkflowDefinition, binding: &InputBinding) -> Option<Id> {
    let InputBinding::Source { source } = binding else {
        return None;
    };
    if !source.pointer.is_empty() {
        return None;
    }
    let port = if source.step == "$input" {
        doc.inputs.get(&source.port)
    } else {
        doc.steps
            .iter()
            .find(|producer| producer.key == source.step)
            .and_then(|producer| producer.outputs.get(&source.port))
    };
    port.map(|port| port.delivery_ref.clone())
}

impl ComposeContract {
    /// Record every delivery `doc` mounts for one of its own steps.
    pub fn learn_workspaces(&mut self, doc: &WorkflowDefinition) {
        self.workspace_deliveries.extend(mounted_deliveries(doc));
    }
}

impl WorkflowDefinition {
    /// Mount the workspace an Agent step added to this workflow receives. A change may not
    /// choose the access of a step, so nobody else can say that its files are needed.
    pub(crate) fn mount_for_added(&self, step: &mut StepDefinition) -> Result<()> {
        if !matches!(step.executor, StepExecutor::Agent { .. })
            || step.access.workspace_input.is_some()
            || step.access.workspace_input_internal
        {
            return Ok(());
        }
        let known = mounted_deliveries(self);
        let found: Vec<&String> = step
            .inputs
            .iter()
            .filter(|(_, binding)| delivered(self, binding).is_some_and(|d| known.contains(&d)))
            .map(|(name, _)| name)
            .collect();
        match found.as_slice() {
            [] => {}
            [only] => step.access.workspace_input = Some((*only).clone()),
            many => {
                return Err(err(
                    "invalid_workflow",
                    format!(
                        "新增步骤 {} 收到多个工作区快照（{}），一个步骤只能挂载一个。请只绑定要读取的那一个，其余改为绑定需要的字段",
                        step.key,
                        many.iter()
                            .map(|name| name.as_str())
                            .collect::<Vec<_>>()
                            .join("、")
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// The input names of `step` that carry a mountable workspace.
fn candidates(
    step: &Value,
    deliveries: &BTreeMap<String, String>,
    contract: &ComposeContract,
) -> Vec<String> {
    step["inputs"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, binding)| {
            let source = &binding["source"];
            let port = source["port"].as_str().unwrap_or_default();
            let delivery = match source["step"].as_str() {
                Some("$input") => contract.inputs.get(port).map(|p| p.delivery_ref.as_str()),
                Some(key) if port == "result" => deliveries.get(key).map(String::as_str),
                _ => None,
            };
            source["pointer"].as_str().unwrap_or_default().is_empty()
                && delivery.is_some_and(|d| contract.workspace_deliveries.contains(d))
        })
        .map(|(name, _)| name.clone())
        .collect()
}

/// Mount the workspace an Agent step received. A choice between several is the
/// planner's: an input it declared itself outranks one a dependency supplied.
pub(super) fn derive(
    steps: &mut [Value],
    nodes: &[ProposedNode],
    contract: &ComposeContract,
) -> Result<()> {
    if contract.workspace_deliveries.is_empty() {
        return Ok(());
    }
    let deliveries: BTreeMap<String, String> = steps
        .iter()
        .filter_map(|step| {
            Some((
                step["key"].as_str()?.to_owned(),
                step["outputs"]["result"]["delivery_ref"]
                    .as_str()?
                    .to_owned(),
            ))
        })
        .collect();
    for step in steps.iter_mut() {
        if step["executor"]["type"] != "agent" || step["access"]["workspace_input"].is_string() {
            continue;
        }
        let found = candidates(step, &deliveries, contract);
        let declared: Vec<&String> = nodes
            .iter()
            .filter(|node| step["key"] == node.key.as_str())
            .flat_map(|node| {
                found
                    .iter()
                    .filter(|name| node.inputs.contains_key(name.as_str()))
            })
            .collect();
        let chosen = match (found.as_slice(), declared.as_slice()) {
            ([], _) => continue,
            ([only], _) => only,
            (_, [only]) => *only,
            _ => {
                return Err(err(
                    "invalid_workflow",
                    format!(
                        "节点 {} 收到多个工作区快照（{}），请用 workspace_input 写明挂载哪一个。只传快照引用时，该节点读不到任何文件",
                        step["key"].as_str().unwrap_or_default(),
                        found.join("、")
                    ),
                ));
            }
        };
        let mount = json!(chosen);
        step["access"]["workspace_input"] = mount;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> WorkflowDefinition {
        serde_json::from_value(json!({
            "schema_version":6,"orchestrator_role_ref":"role-lead:1",
            "stages":[{"key":"do","name":"Do"}],
            "steps":[
                {"key":"snapshot","name":"s","stage":"do","executor":{"type":"tool","tool_ref":"tool-snapshot:1","arguments":{}},
                 "outputs":{"result":{"delivery_ref":"delivery-snapshot:1"}}},
                {"key":"check","name":"c","stage":"do","executor":{"type":"agent","role_ref":"role-qa:1"},"dependencies":["snapshot"],
                 "inputs":{"files":{"type":"source","source":{"step":"snapshot","port":"result"}}},
                 "access":{"workspace_input":"files"},
                 "outputs":{"result":{"delivery_ref":"delivery-note:1"}}}
            ],
            "outputs":{"result":{"step":"check","port":"result"}}
        }))
        .unwrap()
    }

    fn compose(nodes: Value) -> Result<WorkflowDefinition> {
        let mut contract = ComposeContract {
            allowed_tools: BTreeSet::from(["tool-snapshot:1".into()]),
            tool_default_deliveries: BTreeMap::from([(
                "tool-snapshot:1".into(),
                "delivery-snapshot:1".into(),
            )]),
            ..Default::default()
        };
        contract.learn_workspaces(&base());
        assert_eq!(
            contract.workspace_deliveries,
            BTreeSet::from(["delivery-snapshot:1".into()])
        );
        let proposal: AgentPlanProposal = serde_json::from_value(
            json!({"reason":"review the plan","nodes":nodes,"result":"review"}),
        )
        .unwrap();
        proposal.compose_with_contract(
            "role-lead:1",
            &BTreeMap::from([
                ("role-lead:1".into(), "agent-lead:1".into()),
                ("role-qa:1".into(), "agent-qa:1".into()),
            ]),
            "delivery-note:1",
            &contract,
        )
    }

    fn mount(workflow: &WorkflowDefinition, key: &str) -> Option<String> {
        workflow
            .steps
            .iter()
            .find(|s| s.key == key)
            .unwrap()
            .access
            .workspace_input
            .clone()
    }

    #[test]
    fn an_agent_step_added_by_a_change_gets_the_workspace_it_receives() {
        let added = |inputs: Value| -> WorkflowChangeOperation {
            serde_json::from_value(json!({"type":"upsert_step","step":{
                "key":"author","name":"a","stage":"do","dependencies":["snapshot"],
                "executor":{"type":"agent","role_ref":"role-qa:1"},"inputs":inputs,
                "outputs":{"result":{"delivery_ref":"delivery-note:1"}}}}))
            .unwrap()
        };
        let files = json!({"type":"source","source":{"step":"snapshot","port":"result"}});
        let mut doc = base();
        doc.apply_graph_operation(&added(json!({"workspace":files})))
            .unwrap();
        assert_eq!(mount(&doc, "author").as_deref(), Some("workspace"));
        let field = json!({"type":"source","source":{"step":"snapshot","port":"result","pointer":"/revision"}});
        let mut doc = base();
        doc.apply_graph_operation(&added(json!({"revision":field})))
            .unwrap();
        assert_eq!(mount(&doc, "author"), None);
        let refused = base()
            .apply_graph_operation(&added(json!({"before":files,"after":files})))
            .unwrap_err();
        assert!(
            refused.message.contains("after、before"),
            "{}",
            refused.message
        );
    }

    fn snapshot(key: &str) -> Value {
        json!({"key":key,"dependencies":[],"tool_ref":"tool-snapshot:1"})
    }

    #[test]
    fn a_plan_review_that_only_received_the_snapshot_reference_gets_it_mounted() {
        let review = |inputs: Value| {
            json!({"key":"review","dependencies":["baseline","plan"],"role_ref":"role-qa:1",
                "task":"Review the plan against the files","inputs":inputs})
        };
        let plan = json!({"key":"plan","dependencies":[],"role_ref":"role-lead:1","task":"Write the plan"});
        let named = compose(json!([
            snapshot("baseline"),
            plan,
            review(
                json!({"workspace":{"type":"source","source":{"step":"baseline","port":"result"}}})
            )
        ]));
        // The declared name and the implied dependency name carry the same snapshot.
        let named = named.unwrap();
        assert_eq!(mount(&named, "review").as_deref(), Some("workspace"));
        assert_eq!(mount(&named, "plan"), None);
        let implied = compose(json!([snapshot("baseline"), plan, review(json!({}))])).unwrap();
        assert_eq!(mount(&implied, "review").as_deref(), Some("baseline"));
        // One field of a snapshot is data, not a workspace.
        let field = compose(json!([snapshot("baseline"), plan, review(
            json!({"baseline":{"type":"source","source":{"step":"baseline","port":"result","pointer":"/revision"}}})
        )]))
        .unwrap();
        assert_eq!(mount(&field, "review"), None);
    }

    #[test]
    fn several_snapshots_need_an_explicit_choice() {
        let nodes = |mount: Option<&str>| {
            let mut review = json!({"key":"review","dependencies":["before","after"],"role_ref":"role-qa:1","task":"Compare"});
            if let Some(mount) = mount {
                review["workspace_input"] = json!(mount);
            }
            json!([snapshot("before"), snapshot("after"), review])
        };
        let refused = compose(nodes(None)).unwrap_err();
        assert!(refused.message.contains("after、before"));
        assert!(refused.message.contains("workspace_input"));
        assert_eq!(
            mount(&compose(nodes(Some("after"))).unwrap(), "review").as_deref(),
            Some("after")
        );
    }
}
