//! Explicit display facts for one instance. No aggregate runtime restoration.
use crate::read_models::{
    WorkflowDetailQuery, WorkflowDetailView, WorkflowDisplay, WorkflowReadingView,
    WorkflowSessionActor,
};
use crate::*;
use std::collections::BTreeMap;

pub(crate) fn session_actor_brief(
    catalog: &WorkflowDisplay,
    actor: &WorkflowSessionActor,
) -> Value {
    let name = catalog.name(&actor.agent_ref);
    json!({"kind":"agent","session_id":actor.session_id,"agent_revision_id":actor.agent_ref,
        "agent_instance_id":actor.agent_instance_id,"name":name.unwrap_or(&actor.agent_ref),
        "role_ref":catalog.role(&actor.agent_ref)})
}

impl Engine {
    /// What the steps of a run and of its child runs are asking a person right now. While a
    /// manager still has to check whether a person is needed at all, the question stays inside
    /// the team. Once the manager asks, its wording for the person counts, not the step's own.
    pub fn workflow_open_questions(&self, root: &str) -> Result<Vec<String>> {
        let mut questions = Vec::new();
        let mut cursor = String::new();
        loop {
            let page = self.native_workflow_members(root, &cursor)?;
            let Some(last) = page.last() else {
                return Ok(questions);
            };
            cursor.clone_from(last);
            for id in &page {
                questions.extend(crate::workflow_control_reads::reread(|| {
                    let run = crate::workflow_commits::WorkflowHeaderFacts::read(self, id)?;
                    let mut asked = Vec::new();
                    for step in &run.instance.steps {
                        if step.status == StepExecutionStatus::WaitingInput {
                            asked.extend(self.open_question(&run, &step.id)?);
                        }
                    }
                    Ok(asked)
                })?);
            }
        }
    }

    fn open_question(
        &self,
        run: &crate::workflow_commits::WorkflowHeaderFacts,
        step: &str,
    ) -> Result<Option<String>> {
        let resources = run.step(self, step)?;
        let execution = &resources.execution;
        if execution.status != StepExecutionStatus::WaitingInput
            || !self.native_step_readiness(run, &resources)?["recovery"].is_null()
        {
            return Ok(None);
        }
        let decisions =
            crate::platform_facts::one(self.store.as_ref(), "workflow_step_decisions", step)?;
        let asked = crate::workflow_readiness::asked_person(&decisions, run, &resources)
            .and_then(|request| request["interaction"]["requested_action"].as_str());
        let question = asked.unwrap_or(&execution.reason).trim();
        Ok((!question.is_empty()).then(|| question.to_owned()))
    }

    pub(crate) fn workflow_instance_detail(&self, p: &Value) -> Result<Value> {
        if p["view"] == "reason" {
            crate::read_models::fields(p, &["project_id", "id", "execution_id", "view"])?;
            let project = crate::read_models::identifier(p, "project_id")?;
            require(
                self.store.project_id().as_deref() == Some(&project),
                "工作流不属于当前项目",
            )?;
            let id = crate::read_models::identifier(p, "id")?;
            let execution = p
                .get("execution_id")
                .map(|_| crate::read_models::identifier(p, "execution_id"))
                .transpose()?;
            return self.store.workflow_reason(&id, execution.as_deref());
        }
        if p["view"] == "qualification" {
            crate::read_models::fields(p, &["project_id", "id", "execution_id", "view"])?;
            let project = crate::read_models::identifier(p, "project_id")?;
            require(
                self.store.project_id().as_deref() == Some(&project),
                "工作流不属于当前项目",
            )?;
            let root = crate::workflow_commits::WorkflowHeaderFacts::read(
                self,
                &crate::read_models::identifier(p, "id")?,
            )?;
            let execution = crate::read_models::identifier(p, "execution_id")?;
            let resources = root.step(self, &execution)?;
            let ready = self.native_step_readiness(&root, &resources)?;
            let driver = crate::platform_facts::one(
                self.store.as_ref(),
                "workflow_driver_root",
                &root.instance.root_instance_id,
            )?;
            let human_can_accept = driver
                .value
                .as_ref()
                .is_none_or(|r| !agent_driver(&r["data"]["mode"]));
            let confirmation = if let Some(id) = ready["confirmation_ref"].as_str() {
                crate::platform_facts::one(self.store.as_ref(), "governance", id)?
                    .value
                    .map(|r| r["data"].clone())
            } else {
                None
            };
            let manual_technical_retry = resources
                .execution
                .failure
                .as_ref()
                .is_some_and(WorkflowFailure::automatic_retry_safe)
                || crate::configured_runtime::can_manually_retry_unpaged_input(
                    &resources.execution,
                )
                || crate::workflow_recovery::interrupted_agent_retry_safe(&resources.execution);
            let confirmation_blocked_reason = ready["confirmation_blocked_reason"].clone();
            return Ok(
                json!({"id":root.record.id,"execution_id":execution,"step_revision":resources.step.revision,"completion_status":{execution.clone():{"satisfied":ready["completion_satisfied"],"pending":false,"human_satisfied":ready["human_satisfied"],"human_can_accept":human_can_accept,"confirmation":confirmation,"confirmation_blocked_reason":confirmation_blocked_reason,"recovery":ready["recovery"],"manager_assigned":ready["manager_assigned"],"manual_technical_retry":manual_technical_retry}},"advisory":true}),
            );
        }
        let query = WorkflowDetailQuery::parse(p)?;
        if let Some(project) = p["project_id"].as_str() {
            require(
                self.store.project_id().as_deref() == Some(project),
                "工作流不属于当前项目",
            )?;
        }
        let Some(selected) = self.store.workflow_detail(&query)? else {
            return Ok(json!({"record":null}));
        };
        let row = &selected.record;
        let runtime = &row.data;
        if query.view == WorkflowDetailView::History {
            return Ok(
                json!({"cursor":selected.cursor,"record":{"id":row.id,"revision":row.revision},"history":selected.history,
                "next_history_before":selected.next_history_before,"history_more":selected.next_history_before.is_some()}),
            );
        }
        let catalog = &selected.display;
        let plan: WorkflowDefinition = serde_json::from_value(selected.plan_document.clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let steps = runtime["steps"]
            .as_array()
            .ok_or_else(|| err("storage", "流程缺少执行步骤"))?;
        let mut facts = WorkflowFacts::default();
        for (name, value) in runtime["inputs"].as_object().into_iter().flatten() {
            facts
                .values
                .insert(("$input".into(), name.clone()), value.clone());
        }
        let mut confirmations = BTreeMap::new();
        for execution in steps {
            let key = text(execution, "step")?;
            let id = text(execution, "id")?;
            for (port, output_id) in execution["outputs"].as_object().into_iter().flatten() {
                let Some(output) = selected
                    .outputs
                    .iter()
                    .find(|o| Some(o.id.as_str()) == output_id.as_str())
                else {
                    if query.view == WorkflowDetailView::Status {
                        continue;
                    }
                    return Err(err("not_found", "当前执行产物缺失"));
                };
                require(
                    output.r#type == "workflow_output"
                        && output.scope == row.scope
                        && output.data["execution_id"] == id,
                    "产物来源不属于当前执行",
                )?;
                facts
                    .values
                    .insert((key.clone(), port.clone()), output.data["value"].clone());
            }
            if query.view != WorkflowDetailView::Status
                && matches!(
                    execution["status"].as_str(),
                    Some("completed" | "waiting_confirmation" | "awaiting_acceptance")
                )
            {
                facts.executions.insert(
                    key.clone(),
                    ExecutionFact {
                        operation_id: id.clone(),
                        input_digest: execution["input_digest"].as_str().unwrap_or("").into(),
                        identity_root: execution["agent_revision_id"]
                            .as_str()
                            .map(|id| match catalog {
                                WorkflowDisplay::Catalog(c) => c.state.agent_identity(id),
                                WorkflowDisplay::Labels(_) => {
                                    Err(err("storage", "流程详情缺少完整源目录"))
                                }
                            })
                            .transpose()?,
                        started: execution["started"].as_u64().unwrap_or(0),
                        finished: execution["finished"].as_u64().unwrap_or(0),
                        outcome: "succeeded".into(),
                    },
                );
            }
            if let Some(confirmation) = selected.confirmations.iter().rev().find(|r| {
                r.definition_id == id
                    && r.data["input_digest"] == execution["input_digest"]
                    && r.data["outputs"] == execution["outputs"]
            }) {
                facts.approvals.insert(key);
                confirmations.insert(id, confirmation);
            }
        }
        for material in &selected.materials {
            facts.values.insert(
                ("$material".into(), material.id.clone()),
                material.data["value"].clone(),
            );
        }
        let mut completion_status = BTreeMap::new();
        let mut actors = BTreeMap::new();
        let mut source_publication_rework = BTreeMap::new();
        let mut step_reconciliations = BTreeMap::new();
        let mut output_names = BTreeMap::new();
        for execution in steps {
            let id = text(execution, "id")?;
            if execution["status"] == "needs_reconciliation"
                && let Some(reconciliation) =
                    execution["runtime_context"]["reconciliation_request_id"].as_str()
            {
                let selected =
                    crate::platform_facts::one(self.store.as_ref(), "governance", reconciliation)?;
                if let Some(record) = selected.value.as_ref().filter(|record| {
                    record["type"] == "workflow_reconciliation"
                        && record["definition_id"] == id
                        && record["data"]["instance_id"] == row.id
                }) {
                    let data = &record["data"];
                    step_reconciliations.insert(id.clone(), json!({
                        "status":data["status"],"error":{"code":data["error"]["code"],"message":data["error"]["message"]}
                    }));
                }
            }
            let step = plan
                .steps
                .iter()
                .find(|s| Some(s.key.as_str()) == execution["step"].as_str())
                .ok_or_else(|| err("storage", "当前执行步骤不在冻结计划中"))?;
            for (port, output) in execution["outputs"].as_object().into_iter().flatten() {
                if let Some(output_id) = output.as_str()
                    && let Some(declaration) = step.outputs.get(port)
                    && let Some(delivery) = catalog.delivery_name(&declaration.delivery_ref)
                {
                    output_names.insert(output_id, delivery);
                }
            }
            if execution["status"] == "needs_reconciliation"
                && crate::delivery_evidence_step(&plan, crate::EvidencePurpose::Publication)
                    == Some(step.key.as_str())
            {
                let root = crate::workflow_commits::WorkflowHeaderFacts::read(self, &row.id)?;
                let resources = root.step(self, &id)?;
                for ext in crate::registered_engine_extensions() {
                    if let Ok(Some(recovery)) =
                        ext.inspect_step_detail_recovery(self, &root, &resources)
                        && !recovery.is_null()
                    {
                        source_publication_rework.insert(id.clone(), recovery);
                        break;
                    }
                }
            }
            let confirmation = confirmations.get(&id);
            let waived = selected.waivers.iter().any(|w| {
                w.data["plan_revision_id"] == runtime["active_plan_revision_id"]
                    && w.data["node_id"] == step.node_id
                    && w.data["requirement"] == "confirmation"
            });
            let satisfied = if query.view == WorkflowDetailView::Status {
                selected.rule_hints.get(&id).copied().flatten()
            } else {
                Some(step.completion.evaluate(&facts))
            };
            completion_status.insert(id.clone(),json!({"satisfied":satisfied,"pending":satisfied.is_none(),"human_satisfied":step.confirmation!=ConfirmationPolicy::Human || confirmation.is_some() || waived,"confirmation":confirmation.map(|r|&r.data)}));
            if execution["status"] == "running"
                && matches!(step.executor, StepExecutor::Tool { .. })
                && let Some(waiting) = self.step_waits_for(&row.id, &id)?
            {
                completion_status
                    .entry(id.clone())
                    .and_modify(|state| state["waiting"] = waiting);
            }
            let actor = execution["session_id"]
                .as_str()
                .and_then(|s| selected.actors.get(s))
                .map(|s| session_actor_brief(catalog, s))
                .unwrap_or_else(|| {
                    let definition = json!(step);
                    unstarted_execution_actor(
                        catalog,
                        execution,
                        &definition,
                        &runtime["plan"]["definitions"],
                    )
                });
            actors.insert(id, actor);
        }
        let outputs = if query.view == WorkflowDetailView::Detail {
            selected
                .outputs
                .iter()
                .map(|o| (o.id.clone(), o.data.clone()))
                .collect::<BTreeMap<_, _>>()
        } else {
            BTreeMap::new()
        };
        let mut display = row.clone();
        if query.view == WorkflowDetailView::Status {
            display.data.as_object_mut().unwrap().remove("inputs");
            display.data["plan"] = json!({"document":status_plan(&selected.plan_document)});
        }
        let visible_record = if query.view == WorkflowDetailView::Status {
            json!({"id":display.id,"name":display.name,"revision":display.revision,"data":display.data})
        } else {
            json!(display)
        };
        Ok(
            json!({"cursor":selected.cursor,"record":visible_record,"runtime":display.data,"plan":if query.view==WorkflowDetailView::Status {status_plan(&selected.plan_document)} else {selected.plan_document},
            "outputs":outputs,"output_names":output_names,"children":selected.children,"children_more":selected.children_more,"next_child_offset":selected.next_child_offset,
            "step_total":selected.step_total,"next_step_offset":selected.next_step_offset,"step_offset":selected.step_offset,"child_offset":selected.child_offset,"focus":selected.focus,"step_revisions":selected.step_revisions,"step_reconciliations":step_reconciliations,"completion_status":completion_status,"actors":actors,"history":selected.history,
            "history_more":selected.next_history_before.is_some(),"next_history_before":selected.next_history_before,"source_publication_rework":source_publication_rework,
            "representation":if query.view==WorkflowDetailView::Status {"workflow_status"} else {"workflow_detail"}}),
        )
    }
}

fn status_plan(document: &Value) -> Value {
    let steps=document["steps"].as_array().into_iter().flatten().map(|step| {
        let inputs=step["inputs"].as_object().into_iter().flatten().map(|(name,binding)|(name.clone(),json!({"source":binding["source"]}))).collect::<BTreeMap<_,_>>();
        json!({"node_id":step["node_id"],"key":step["key"],"name":step["name"],"stage":step["stage"],
            "executor":{"type":step["executor"]["type"],"role_ref":step["executor"]["role_ref"],"tool_ref":step["executor"]["tool_ref"]},"inputs":inputs,"confirmation":step["confirmation"]})
    }).collect::<Vec<_>>();
    let stages=document["stages"].as_array().into_iter().flatten().map(|stage|json!({"key":stage["key"],"name":stage["name"],"description":stage["description"].as_str().map(|s|s.chars().take(180).collect::<String>())})).collect::<Vec<_>>();
    json!({"stages":stages,"steps":steps})
}

// --- Merged from workflow_materials.rs ---
impl Engine {
    pub(crate) fn workflow_materials(&self, p: &Value) -> Result<Value> {
        self.store
            .workflow_reading(crate::read_models::WorkflowReadingView::Materials, p)
    }
}

// --- Merged from workflow_reading.rs ---
pub(crate) fn unstarted_execution_actor(
    catalog: &WorkflowDisplay,
    execution: &Value,
    step: &Value,
    definitions: &Value,
) -> Value {
    let kind = step["executor"]["type"].as_str().unwrap_or("unknown");
    let tool_ref = step["executor"]["tool_ref"].as_str().unwrap_or("");
    let missing = execution["session_id"].is_string();
    let status = if missing {
        "未保留会话"
    } else {
        "尚未启动"
    };
    let assigned_agent_name = execution["agent_revision_id"]
        .as_str()
        .and_then(|id| {
            definitions[id]["name"]
                .as_str()
                .or_else(|| catalog.name(id))
        })
        .map(|name| format!("{name}（{status}）"));
    let name: String = definitions[tool_ref]["name"]
        .as_str()
        .or_else(|| catalog.name(tool_ref))
        .map(str::to_owned)
        .unwrap_or_else(|| match kind {
            "agent" => assigned_agent_name.unwrap_or_else(|| format!("Agent {status}")),
            "workflow" => "子流程".into(),
            "control" => "流程控制".into(),
            "tool" => tool_ref.into(),
            _ => "未记录执行方式".into(),
        });
    json!({"kind":kind,"name":name,"session_missing":missing,"assigned_agent_ref":execution["agent_revision_id"],"role_ref":step["executor"]["role_ref"]})
}
impl Engine {
    pub(crate) fn workflow_contexts(&self, p: &Value) -> Result<Value> {
        self.store
            .workflow_reading(WorkflowReadingView::Contexts, p)
    }
    pub(crate) fn workflow_executions(&self, p: &Value) -> Result<Value> {
        self.store
            .workflow_reading(WorkflowReadingView::Executions, p)
    }
    pub(crate) fn workflow_record(&self, p: &Value) -> Result<Value> {
        self.store.workflow_reading(WorkflowReadingView::Record, p)
    }
}
