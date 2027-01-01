//! Derive a single reversible change against the current saved selection.
//! Project Standard overrides remain expressed against the original graph.
use super::*;
use crate::project_standards::{ProjectStandard, StandardOverride, materialize_project_standard};

pub(super) fn current<'a>(
    state: &'a ProjectState,
    project: &str,
) -> Result<&'a ConfigurationRecord> {
    crate::standards::project_configuration(state, project)
        .ok_or_else(|| err("work_configuration_required", "请先保存项目的工作流选择"))
}

fn resolve(
    state: &ProjectState,
    selection: &ConfigurationRecord,
) -> Result<Option<ProjectStandard>> {
    let data = &selection.data;
    let Some(base) = data["standard_ref"].as_str() else {
        return Ok(None);
    };
    let resolved = materialize_project_standard(
        state,
        &selection.definition_id,
        base,
        &data["standard_provenance"]["overrides"],
    )?;
    require(
        data["workflow_ref"] == resolved.entry
            && data["standard_provenance"] == resolved.selection_provenance(),
        "已保存的规范来源或默认入口与当前解析不符",
    )?;
    Ok(Some(resolved))
}

pub(super) fn effective(
    state: &ProjectState,
    selection: &ConfigurationRecord,
    baseline: &str,
) -> Result<ProjectState> {
    // A project whose manager plans every work freely has no workflow of its own. Its findings
    // are diagnosed all the same, a diagnosis changes nothing the project selected.
    if baseline == triage::DIAGNOSIS_WORKFLOW && selection.data["workflow_ref"].is_null() {
        return Ok(state.clone());
    }
    let (catalog, roots) = effective_roots(state, selection)?;
    require(
        roots.iter().any(|r| r == baseline),
        if selection.data["standard_ref"].is_string() {
            "改进基线不属于当前项目规范的有效入口"
        } else {
            "改进基线不是当前项目所选版本"
        },
    )?;
    Ok(catalog)
}

/// The workflow the project works by. A change is proposed against it.
pub(super) fn selected_workflow(selection: &ConfigurationRecord) -> Result<Id> {
    selection.data["workflow_ref"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| {
            err(
                "configuration_required",
                "项目没有选择工作流，不能提出改动。请在项目设置中选择工作流并保存，之后自动继续",
            )
        })
}

pub(super) fn effective_roots(
    state: &ProjectState,
    selection: &ConfigurationRecord,
) -> Result<(ProjectState, Vec<Id>)> {
    let mut catalog = state.clone();
    let roots = if let Some(project) = resolve(state, selection)? {
        catalog.governance.extend(project.sources);
        project.snapshot.root_workflow_refs
    } else {
        vec![selected_workflow(selection)?]
    };
    Ok((catalog, roots))
}

// The saved selection is immutable. Rebase a proposal only when its exact root,
// transitive closure and relevant role/runtime bindings did not change. Compare
// all other settings (including new fields) conservatively.
pub(super) fn unchanged_inputs(
    state: &ProjectState,
    policy: &ImprovementPolicy,
    current: &ConfigurationRecord,
) -> Result<bool> {
    let original = state.configuration(policy.selection_ref.as_deref().unwrap_or_default())?;
    if original.id == current.id {
        return Ok(true);
    }
    if original.scope != current.scope
        || original.definition_id != current.definition_id
        || original.r#type != current.r#type
    {
        return Ok(false);
    }
    let project = |selection: &ConfigurationRecord| -> Result<Value> {
        let effective = effective(state, selection, &policy.baseline_ref)?;
        let graph = resolve_standard_sources(
            &effective,
            std::slice::from_ref(&policy.baseline_ref),
            &selection.scope,
        )?;
        let mut roles = std::collections::BTreeSet::new();
        for node in graph.nodes.iter().filter(|n| n.kind == "workflow") {
            let flow: WorkflowDefinition = effective.configuration(&node.reference)?.decode()?;
            for step in &flow.steps {
                roles.extend(flow.role(step).map(str::to_owned));
                roles.extend(flow.responsible_role(step).map(str::to_owned));
            }
            roles.extend(flow.orchestrator_role_ref);
        }
        if policy.personal().is_some() {
            roles.extend(state.resolve_agent(policy.skill_agent())?.role_ref);
        }
        let mut inputs = crate::runtime_decisions::selected(&selection.data);
        roles.extend(inputs["orchestrator_role_ref"].as_str().map(str::to_owned));
        for key in ["role_agent_bindings", "role_runtime_bindings"] {
            if let Some(bindings) = inputs.get_mut(key).and_then(Value::as_object_mut) {
                bindings.retain(|role, _| roles.contains(role));
                if bindings.is_empty() {
                    inputs.as_object_mut().unwrap().remove(key);
                }
            }
        }
        // effective() resolves the Standard provenance and verifies its default entry.
        inputs["workflow_ref"] = json!(policy.baseline_ref);
        inputs["standard_provenance"] = json!(graph.snapshot_digest);
        Ok(inputs)
    };
    let baseline = project(original)?;
    Ok(project(current).is_ok_and(|now| now == baseline))
}

pub(super) struct Plan {
    pub selection: Value,
    pub preview: Value,
}

fn roles(
    state: &ProjectState,
    current: &Value,
    receipt: &Value,
    rollback: bool,
) -> Result<(Id, Id, Value)> {
    let role = text(receipt, "role_ref")?;
    let (from, to) = if rollback {
        ("agent_ref", "previous_agent_ref")
    } else {
        ("previous_agent_ref", "agent_ref")
    };
    let from = text(receipt, from)?;
    let to = text(receipt, to)?;
    require(
        current["role_agent_bindings"][&role] == from,
        "目标角色已切换到其他 Agent",
    )?;
    let binding: Option<AgentRuntimeBinding> =
        serde_json::from_value(current["role_runtime_bindings"][&role].clone())
            .map_err(|e| err("invalid_configuration", e.to_string()))?;
    let old = state.resolve_agent_with_runtime(&from, binding.as_ref())?;
    let new = state.resolve_agent_with_runtime(&to, binding.as_ref())?;
    require(
        old.role_ref.as_deref() == Some(&role)
            && new.role_ref == old.role_ref
            && old.model_ref == new.model_ref
            && old.harness_ref == new.harness_ref
            && old.tools == new.tools
            && old.instructions == new.instructions
            && old.spec_refs == new.spec_refs,
        "候选改变了角色、运行时、工具、规范或岗位指令，需独立授权",
    )?;
    let mut skills = old.skills.clone();
    let (original, candidate) = if rollback {
        ("skill_ref", "previous_skill_ref")
    } else {
        ("previous_skill_ref", "skill_ref")
    };
    if receipt["previous_skill_ref"] == personal::EMPTY {
        let added = text(receipt, "skill_ref")?;
        if rollback {
            require(skills.pop() == Some(added), "只能回退本次新增的方法")?;
        } else {
            require(!skills.contains(&added), "不能重复装载个人方法")?;
            skills.push(added);
        }
    } else {
        for reference in &mut skills {
            if receipt[original] == *reference {
                *reference = text(receipt, candidate)?;
            }
        }
    }
    require(
        skills == new.skills && old.skills != new.skills,
        "角色候选没有精确替换授权 Skill",
    )?;
    Ok((
        from,
        to,
        json!({"model_ref":old.model_ref,"harness_ref":old.harness_ref,"tools":old.tools,"override":binding}),
    ))
}

pub(super) fn prepare(
    catalog: &ConfigurationCatalogSnapshot,
    request: &str,
    policy: &ConfigurationRecord,
    receipt: &Value,
    rollback: bool,
) -> Result<Plan> {
    let project = policy
        .scope
        .project_id()
        .ok_or_else(|| err("invalid_scope", "改进策略缺少项目"))?;
    let state = &catalog.state;
    let current = current(state, project)?;
    let original = &current.data;
    let mut expected = crate::runtime_decisions::selected(original);
    let selected = resolve(state, current)?;
    let mut before = selected.as_ref().map(|s| s.snapshot.clone());
    let mut after = before.clone();
    let mut prior_override = Value::Null;
    let mut source = Value::Null;
    let role = &receipt["role_ref"];
    let role_change = if let Some(role) = role.as_str() {
        let (from, to, runtime) = roles(state, original, receipt, rollback)?;
        expected["role_agent_bindings"][role] = json!(to);
        Some((from, to, runtime))
    } else {
        None
    };
    let mut change = None;
    if role_change.is_none() || receipt["previous_workflow_ref"].is_string() {
        let candidate = text(receipt, "workflow_ref")?;
        let previous = text(receipt, "previous_workflow_ref")?;
        let (from, to) = if rollback {
            (candidate, previous)
        } else {
            (previous, candidate)
        };
        if let Some(resolved) = selected {
            let base = &resolved.standard.id;
            let base_graph = standard_snapshot(state, base, &policy.scope)?;
            let matching = base_graph
                .root_workflow_refs
                .iter()
                .filter(|id| resolved.rewrites.get(*id).unwrap_or(id).as_str() == from)
                .collect::<Vec<_>>();
            require(
                matching.len() == 1,
                "改进基线须唯一对应当前规范的一个根入口",
            )?;
            let target = matching[0];
            source = json!(target);
            let mut overrides: Vec<StandardOverride> =
                serde_json::from_value(resolved.provenance["overrides"].clone())
                    .map_err(|e| err("invalid_configuration", e.to_string()))?;
            if let Some(pos) = overrides.iter().position(|o| o.source_ref == *target) {
                prior_override = json!(overrides.remove(pos).replacement_ref);
            }
            let replacement = if rollback {
                require(
                    receipt["source_ref"] == *target && prior_override == from,
                    "目标覆盖已被其他修订替换",
                )?;
                receipt["previous_override"].as_str()
            } else {
                Some(to.as_str())
            };
            if let Some(replacement_ref) = replacement {
                overrides.push(StandardOverride {
                    source_ref: target.clone(),
                    replacement_ref: replacement_ref.into(),
                });
            }
            let next = materialize_project_standard(state, project, base, &json!(overrides))?;
            require(
                next.rewrites.get(target).unwrap_or(target) == &to,
                "其他覆盖与候选冲突，无法保证实际采用的是已验收修订",
            )?;
            expected["workflow_ref"] = json!(next.entry);
            expected["standard_provenance"] = next.selection_provenance();
            after = Some(next.snapshot);
        } else {
            require(
                original["workflow_ref"] == from && receipt["source_ref"].is_null(),
                "项目入口已切换",
            )?;
            expected["workflow_ref"] = json!(to);
            before = Some(resolve_standard_sources(
                state,
                std::slice::from_ref(&from),
                &policy.scope,
            )?);
            after = Some(resolve_standard_sources(
                state,
                std::slice::from_ref(&to),
                &policy.scope,
            )?);
        }
        change = Some((from, to, Value::Null));
    }
    let (from, to, runtime) = role_change.or(change).expect("role or workflow");
    let roots = |snapshot: &Option<StandardSnapshot>| {
        snapshot.as_ref().map_or_else(
            || json!([original["workflow_ref"]]),
            |s| json!(s.root_workflow_refs),
        )
    };
    let mut preview = json!({
        "request_id":request,"action":if rollback{"rollback"}else{"adopt"},
        "asset":if role.is_string(){"skill"}else{"workflow"},"from_ref":from,"to_ref":to,"role_ref":role,
        "project_id":project,"selection_id":current.id,"policy_id":policy.definition_id,"policy_revision":policy.revision,
        "policy_digest":policy.content_hash,"evaluation_digest":receipt["verification_digest"],
        "approval_digest":receipt["approval_digest"],
        "candidate_digest":receipt["candidate_digest"],"selection_digest":configuration_hash(&expected),
        "source_ref":source,"previous_override":prior_override,"standard_ref":original["standard_ref"],
        "entry_before":original["workflow_ref"],"entry_after":expected["workflow_ref"],
        "roots_before":roots(&before),"roots_after":roots(&after),"runtime":runtime,
        "closure_before":before.as_ref().map(|s|&s.snapshot_digest),
        "closure_after":after.as_ref().map(|s|&s.snapshot_digest),
        "diff":before.as_ref().zip(after.as_ref()).map(|(a,b)|diff_standard_snapshots(a,b)),
        "permission_changes":[],"catalog_digest":catalog.fingerprint,
        "origins":{"from":catalog.origin(&from),"to":catalog.origin(&to),
            "standard":original["standard_ref"].as_str().and_then(|id|catalog.origin(id))}
    });
    if !rollback && receipt["recheck_original"] == true {
        preview["recheck_original"] = json!(true);
    }
    preview["preview_digest"] = json!(configuration_hash(&preview));
    expected["source_configuration_id"] = json!(current.id);
    if expected["standard_ref"].is_string() {
        expected["standard_overrides"] = expected["standard_provenance"]["overrides"].clone();
    }
    Ok(Plan {
        selection: expected,
        preview,
    })
}

// Independent of the archived request. This proof is immutable and never
// authorizes a second use of the original delegated write.
pub(super) fn fact_id(kind: &str, id: &str) -> String {
    format!("project_improvement_{kind}:{}", configuration_hash(&id))
}

pub(super) fn fact(project: &str, id: &str, kind: &str, data: Value) -> ResourceChange {
    let mut row = record(
        &format!("project_improvement_{kind}"),
        project.into(),
        Scope::project(project),
        kind.into(),
        1,
        None,
        data,
        true,
    );
    row.id = fact_id(kind, id);
    ResourceChange {
        resource: ResourceKey::new("governance", &row.id),
        value: row.to_storage(),
    }
}

pub(super) fn publication(
    engine: &Engine,
    before: &ConfigurationCatalogSnapshot,
    operations: Vec<ConfigurationOperation>,
    actor: &WorkflowActor,
) -> Result<(
    crate::configuration_publication::ConfigurationPublication,
    Vec<Value>,
)> {
    let (candidate, _, outputs) = engine.configuration_candidate_with(
        &before.state,
        &ConfigurationChangeSet { operations },
        actor,
        &BTreeMap::new(),
    )?;
    let after =
        ConfigurationCatalogSnapshot::new(candidate, before.revision, before.repository_ready)?;
    let mut publish = prepare_configuration_publication(engine.store.as_ref(), before, &after)?;
    publish.read_set = publish
        .read_set
        .merge([configuration_transfer_witness(engine.store.as_ref())?])?;
    Ok((publish, outputs))
}

struct Rollback {
    catalog: std::sync::Arc<ConfigurationCatalogSnapshot>,
    policy_row: ResourceSnapshot,
    policy: ConfigurationRecord,
    grant: ImprovementPolicy,
    adopted: ResourceSnapshot,
    receipt: Value,
    plan: Plan,
}

fn require_rollback_operator(
    context: &InvocationContext,
) -> Result<&crate::invocation::OperatorIdentity> {
    context
        .operator_identity()
        .ok_or_else(|| err("permission_denied", "仅已认证的项目操作员可回退"))
}

/// A rollback ready to commit: its witnesses, its writes and the receipt they store.
pub(super) struct PreparedRollback {
    pub reads: ReadSet,
    pub changes: Vec<ResourceChange>,
    pub result: Value,
}

impl Engine {
    fn rollback_basis(&self, project: &str, id: &str) -> Result<Rollback> {
        let read = |kind| one(self.store.as_ref(), "governance", &fact_id(kind, id));
        let adopted = read("adoption")?;
        let proof = restored(self, &adopted)?;
        require(
            proof.scope == Scope::project(project)
                && proof.immutable
                && proof.r#type == "project_improvement_adoption"
                && proof.data["request_id"] == id
                && read("rollback")?.value.is_none(),
            "采用回执不属于当前项目、不可用或已回退",
        )?;
        let receipt = proof.data;
        let policy_id = text(&receipt, "policy_id")?;
        matching::valid_id(&policy_id)?;
        let policy_row = one(
            self.store.as_ref(),
            "governance",
            &policy_key(project, &policy_id),
        )?;
        let policy = restored(self, &policy_row)?;
        let grant: ImprovementPolicy = policy.decode()?;
        require(
            policy.scope == proof.scope
                && policy.definition_id == policy_id
                && grant.policy_id == policy_id
                && !grant.matching.expired(now())
                && policy.r#type == POLICY
                && policy.data["enabled"] == true
                && policy.data["delegation"] == receipt["delegation"]
                && policy.data["selection_ref"] == receipt["selection_id"]
                && policy.data["baseline_ref"] == receipt["workflow_ref"]
                && receipt["policy_revision"]
                    .as_u64()
                    .and_then(|v| v.checked_add(1))
                    == Some(policy.revision),
            "当前策略或采用基线已变化，不能沿用旧授权回退",
        )?;
        let catalog = self.store.configuration_snapshot()?;
        let plan = prepare(&catalog, id, &policy, &receipt, true)?;
        Ok(Rollback {
            catalog,
            policy_row,
            policy,
            grant,
            adopted,
            receipt,
            plan,
        })
    }

    /// A canary adoption that regresses in real use is rolled back by the coordinator itself, not
    /// by a person. It prepares the ordinary rollback, so every precondition (same policy
    /// revision, same adopted selection, no earlier rollback) still holds. The caller commits it
    /// together with the failed use: neither is ever saved without the other.
    pub(super) fn canary_rollback(&self, project: &str, id: &str) -> Result<PreparedRollback> {
        let basis = self.rollback_basis(project, id)?;
        require(
            basis.grant.adoption_mode_is_canary(),
            "只有灰度采用的改进才能自动回退",
        )?;
        let command = Command {
            command_id: format!("canary-rollback:{id}"),
            target: Some(id.to_owned()),
            expected_revision: Some(basis.policy_row.revision),
            payload: json!({"preview_digest":basis.plan.preview["preview_digest"]}),
        };
        let context = InvocationContext::operator(
            Some(project.to_owned()),
            "improvement-coordinator".into(),
            "canary_coordinator",
        );
        self.prepare_rollback(project, id, basis, &command, &context)
    }

    pub(super) fn rollback_preview(&self, project: &str, id: &str) -> Result<Value> {
        Ok(self.rollback_basis(project, id)?.plan.preview)
    }

    pub(crate) fn rollback_improvement(
        &self,
        command: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "回退需要明确项目"))?;
        context.require_project(&project)?;
        require_rollback_operator(context)?;
        if let Some(receipt) = self.store.replay_commit(&command.command_id, fingerprint)? {
            return Ok(receipt.result);
        }
        let id = command
            .target
            .as_deref()
            .ok_or_else(|| err("invalid_params", "回退缺少改进请求"))?;
        let basis = self.rollback_basis(&project, id)?;
        if command.expected_revision != Some(basis.policy_row.revision)
            || command.payload
                != json!({"preview_digest":context.approval_digest(&text(&basis.plan.preview,"preview_digest")?)})
        {
            return Err(err("revision_conflict", "回退预演或策略已变化，请重新核对"));
        }
        let prepared = self.prepare_rollback(&project, id, basis, command, context)?;
        Ok(self
            .store
            .commit_changes(&PreparedChangeSet {
                command_id: command.command_id.clone(),
                fingerprint: fingerprint.into(),
                read_set: prepared.reads,
                changes: prepared.changes,
                result: prepared.result,
                time: now() as i64,
            })?
            .result)
    }

    fn prepare_rollback(
        &self,
        project: &str,
        id: &str,
        basis: Rollback,
        command: &Command,
        context: &InvocationContext,
    ) -> Result<PreparedRollback> {
        let actor = require_rollback_operator(context)?;
        let Rollback {
            catalog,
            policy_row,
            mut policy,
            grant: mut next,
            adopted,
            receipt,
            plan,
        } = basis;
        let owner = crate::work_owners::WorkOwnerFacts::read(self.store.as_ref(), project)?;
        let (mut publish, outputs) = publication(
            self,
            &catalog,
            vec![ConfigurationOperation::SelectProject {
                project_id: project.to_owned(),
                expected_revision: owner.owner.revision,
                selection: plan.selection,
            }],
            context.actor(),
        )?;
        let selection = outputs
            .first()
            .ok_or_else(|| err("storage", "项目回退缺少回执"))?;
        require(
            configuration_hash(&crate::runtime_decisions::selected(&selection["data"]))
                == plan.preview["selection_digest"],
            "回退超出预演范围",
        )?;
        if let Some(skill) = &next.skill {
            require(
                receipt["skill_ref"] == skill.skill_ref
                    && receipt["agent_ref"] == next.skill_agent(),
                "待回退角色不匹配",
            )?;
            next.switch_skill(
                text(&receipt, "previous_agent_ref")?,
                text(&receipt, "previous_skill_ref")?,
            );
        }
        if next.skill.is_none() || receipt["previous_workflow_ref"].is_string() {
            next.baseline_ref = text(&receipt, "previous_workflow_ref")?;
        }
        next.selection_ref = Some(text(selection, "id")?);
        update_record(&mut policy, json!(next));
        let origin = context.prepare_record("workflow.improvement.rollback", command);
        let result = json!({"request_id":id,"actor":actor,"command_context":origin.resource.id,
            "policy_id":policy.definition_id,"policy_revision":policy.revision,"selection_id":selection["id"],
            "previous_selection_id":plan.preview["selection_id"],"adopted_selection_id":receipt["selection_id"],
            "preview_digest":plan.preview["preview_digest"],"from_ref":plan.preview["from_ref"],"to_ref":plan.preview["to_ref"]});
        let rollback = fact(project, id, "rollback", result.clone());
        let guards = publish
            .read_set
            .merge(owner.read_set.versions().iter().cloned().chain([
                version(&policy_row),
                version(&adopted),
                ResourceVersion {
                    resource: origin.resource.clone(),
                    revision: 0,
                },
                ResourceVersion {
                    resource: rollback.resource.clone(),
                    revision: 0,
                },
            ]))?;
        publish.changes.extend([
            origin,
            rollback,
            ResourceChange {
                resource: policy_row.resource,
                value: policy.to_storage(),
            },
        ]);
        Ok(PreparedRollback {
            reads: guards,
            changes: publish.changes,
            result,
        })
    }
}

impl Engine {
    /// A decision signs a preview, never writes a selection. The existing adoption
    /// transaction recomputes that preview and checks all source and policy guards.
    pub(crate) fn decide_improvement(
        &self,
        command: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "需选择项目"))?;
        context.require_project(&project)?;
        let actor = context
            .operator_identity()
            .ok_or_else(|| err("permission_denied", "仅项目操作员可决定采用"))?;
        if let Some(receipt) = self.store.replay_commit(&command.command_id, fingerprint)? {
            return Ok(receipt.result);
        }
        let id = command
            .target
            .as_deref()
            .ok_or_else(|| err("invalid_params", "缺少改进请求"))?;
        let selected = one(self.store.as_ref(), "governance", id)?;
        let mut row = restored(self, &selected)?;
        require(
            row.r#type == REQUEST && row.scope == Scope::project(&project) && row.id == id,
            "非本项目改进请求",
        )?;
        let state = ImprovementRequest::deserialize(&row.data)
            .map_err(|e| err("storage", e.to_string()))?;
        let policy = one(
            self.store.as_ref(),
            "governance",
            &policy_key(&project, &state.policy_id),
        )?;
        let grant = restored(self, &policy)?;
        let config: ImprovementPolicy = grant.decode()?;
        let preview = &row.data["adoption_preview"];
        let decision = text(&command.payload, "decision")?;
        let digest = text(preview, "preview_digest")?;
        require(
            matches!(decision.as_str(), "accept" | "reject")
                && command.payload
                    == json!({"decision":decision,"preview_digest":context.approval_digest(&digest)})
                && state.status == ImprovementStatus::AwaitingDecision
                && command.expected_revision == Some(selected.revision)
                && config.enabled
                && !config.matching.expired(now())
                && config.requires_human_decision()
                && ImprovementPolicy::deserialize(&row.data["policy"])
                    .is_ok_and(|bound| bound.matches_authorization(&grant.data, &row.data))
                && preview["candidate_digest"] == row.data["candidate_digest"]
                && preview["policy_revision"] == policy.revision
                && preview["request_id"] == id,
            "采用决定或授权已失效，请重新查看当前预演",
        )?;
        let catalog = self.store.configuration_snapshot()?;
        require(
            current(&catalog.state, &project)?.id == preview["selection_id"],
            "项目选择已改变",
        )?;
        let provenance = context.prepare_record("workflow.improvement.decide", command);
        let result = json!({"request_id":id,"actor":actor,"decision":decision,"preview_digest":digest,
            "policy_revision":policy.revision,"candidate_digest":preview["candidate_digest"],"command_context":provenance.resource.id});
        let mut data = row.data.clone();
        data["adoption_decision"] = result.clone();
        let event = if decision == "accept" {
            ImprovementEvent::DecisionAccepted
        } else {
            data["outcome"] = json!("rejected");
            data["last_feedback"] =
                json!({"reason":"项目操作员拒绝采用当前候选","decision":result});
            ImprovementEvent::DecisionRejected
        };
        driving::project_state(
            &mut data,
            &state.transition(event, policy.revision, config.max_attempts)?,
        );
        update_record(&mut row, data);
        Ok(self
            .store
            .commit_changes(&PreparedChangeSet {
                command_id: command.command_id.clone(),
                fingerprint: fingerprint.into(),
                read_set: ReadSet::new(vec![
                    version(&selected),
                    version(&policy),
                    ResourceVersion {
                        resource: ResourceKey::new("catalog_clock", "configuration"),
                        revision: catalog.revision,
                    },
                    ResourceVersion {
                        resource: provenance.resource.clone(),
                        revision: 0,
                    },
                ])?,
                changes: vec![
                    ResourceChange {
                        resource: selected.resource,
                        value: self.store.encode_runtime_record(&row)?,
                    },
                    provenance,
                ],
                result,
                time: now() as i64,
            })?
            .result)
    }
}
