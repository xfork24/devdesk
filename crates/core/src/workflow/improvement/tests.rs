use super::*;
fn fixture() -> (ConfigurationRecord, ImprovementPolicy, &'static str) {
    let path = "/steps/0/executor/arguments/workspace/source/port";
    let base = record(
        "workflow",
        "base".into(),
        Scope::project("trial"),
        "Trial".into(),
        1,
        None,
        json!({"steps":[{"key":"validate","executor":{"type":"tool","arguments":{"workspace":{"source":{"port":"old"}}}},"confirmation":"human"}]}),
        true,
    );
    let policy = ImprovementPolicy {
        enabled: true,
        policy_id: matching::default_id(),
        matching: Default::default(),
        delegation: None,
        baseline_ref: base.id.clone(),
        skill: None,
        platform: None,
        selection_ref: None,
        proposer_ref: "agent:1".into(),
        proposal_workflow_ref: "propose:1".into(),
        required_skill_refs: vec![],
        failure_step: "validate".into(),
        failure_code: "domain_handler_rejected".into(),
        structure: None,
        editable_fields: BTreeMap::from([(path.into(), vec![json!("candidate")])]),
        feedback_workflow_ref: "ack:1".into(),
        verification_cases: vec![],
        evaluation: None,
        max_attempts: 2,
        budget: None,
        diagnosis: None,
        require_human_decision: false,
        adoption_mode: AdoptionMode::Auto,
    };
    (base, policy, path)
}

#[test]
fn t01_same_event_can_target_distinct_frozen_assets_without_cross_asset_ties() {
    let (_, workflow, _) = fixture();
    let mut skill = workflow.clone();
    skill.policy_id = "skill".into();
    skill.skill = Some(
        serde_json::from_value(json!({
            "skill_ref":"method:3","evaluation_step":"test","evaluation_port":"report",
            "failure_evidence_step":"test","failure_evidence_port":"report"
        }))
        .unwrap(),
    );
    skill.editable_fields.clear();
    skill.matching =
        serde_json::from_value(json!({"sources":["workflow_failure"],"failure_kind":"business"}))
            .unwrap();
    let policies = [workflow, skill].map(|p| {
        (
            ResourceSnapshot {
                resource: ResourceKey::new("governance", policy_key("p", &p.policy_id)),
                revision: 2,
                value: None,
            },
            p,
        )
    });
    let trigger = |kind| Trigger::WorkflowFailure {
        workflow_ref: policies[0].1.baseline_ref.clone(),
        step: "validate".into(),
        code: "domain_handler_rejected".into(),
        kind,
        role_ref: None,
    };
    let both = groups(&policies, &trigger(ExecutionFailureKind::Business));
    assert_eq!(both.len(), 2);
    assert_ne!(both[0].detail["asset_key"], both[1].detail["asset_key"]);
    assert!(both.iter().all(|g| g.selected.is_some()));
    let mut enrolled = policies.to_vec();
    let mut routing = policies[0].clone();
    routing.1.policy_id = receiver::RECEIVER.into();
    routing.1.matching =
        serde_json::from_value(json!({"sources":["finding"],"auto_route":true})).unwrap();
    enrolled.push(routing);
    let blocked = groups(&enrolled, &trigger(ExecutionFailureKind::Business));
    assert_eq!(blocked.len(), 2);
    assert!(
        blocked
            .iter()
            .all(|g| g.selected.is_none() && g.detail["conflict"] == "multiple_repair_assets")
    );
    assert!(
        groups(&enrolled, &trigger(ExecutionFailureKind::Technical))[0]
            .selected
            .is_some()
    );
    assert_eq!(
        groups(&policies, &trigger(ExecutionFailureKind::Technical)).len(),
        1
    );
    let discussion = Trigger::Discussion {
        proposer_ref: "agent:1".into(),
        role_ref: "role:1".into(),
    };
    assert_eq!(groups(&policies, &discussion).len(), 1);
}

#[test]
fn candidate_changes_only_explicit_values_on_the_frozen_base() {
    let (base, policy, path) = fixture();
    let mut candidate = Candidate {
        baseline_ref: base.id.clone(),
        diagnosis: "stale source".into(),
        expected_behavior: "test exact candidate".into(),
        replacements: vec![Replacement {
            path: path.into(),
            value: json!("candidate"),
        }],
    };
    let updated = candidate.apply(&policy, &base).unwrap();
    assert_eq!(updated.pointer(path), Some(&json!("candidate")));
    assert_eq!(updated["steps"][0]["confirmation"], "human");
    candidate.replacements[0].value = json!("unapproved");
    assert!(candidate.apply(&policy, &base).is_err());
    candidate.replacements[0].path = "/steps/0/confirmation".into();
    candidate.replacements[0].value = json!("candidate");
    assert!(candidate.apply(&policy, &base).is_err());
    candidate.replacements[0].path = path.into();
    candidate.baseline_ref = "different:1".into();
    assert!(candidate.apply(&policy, &base).is_err());
}

/// Replay a deterministic rejection loop. Faults try to consume the previous attempt,
/// a revoked grant or an obsolete resource version before each real observation.
fn replay(seed: u64, faults: bool) -> Vec<Value> {
    let limit = seed % 3 + 1;
    let key = policy_key("project", "trial");
    let mut data = json!({"policy_ref":key, "policy":{"max_attempts":limit}, "rounds":[]});
    project_state(
        &mut data,
        &ImprovementRequest {
            policy_id: "trial".into(),
            policy_revision: 3,
            asset: ImprovementAsset::Workflow,
            attempt: 1,
            status: ImprovementStatus::Pending,
            reason_code: None,
        },
    );
    let mut request = record(
        REQUEST,
        "project".into(),
        Scope::project("project"),
        "test".into(),
        1,
        None,
        data,
        false,
    );
    request.id = "request".into();
    let policy = ResourceSnapshot {
        resource: ResourceKey::new("governance", &key),
        revision: 3,
        value: None,
    };
    let mut effects = BTreeSet::new();
    let mut prefixes = vec![request.data.clone()];
    let mut events = vec![];
    for attempt in 1..=limit {
        events.push(Event::Launch(Run::Proposal));
        if (seed >> attempt) & 1 == 1 {
            events.extend([Event::Published, Event::Launch(Run::Verification)]);
        }
        events.push(Event::Rejected);
    }
    events.extend([Event::Launch(Run::Feedback), Event::Acknowledged]);
    let mut previous = String::new();
    for event in events {
        let row = ResourceSnapshot {
            resource: ResourceKey::new("governance", &request.id),
            revision: request.revision,
            value: Some(request.to_storage()),
        };
        let command = command_id(&request, event);
        if faults {
            request = ConfigurationRecord::from_storage(row.value.clone().unwrap()).unwrap();
            let mut stale = row.clone();
            stale.revision -= 1;
            let mut revoked = policy.clone();
            revoked.revision += 1;
            for (resource, grant, key) in [
                (&row, &policy, &previous),
                (&stale, &policy, &command),
                (&row, &revoked, &command),
            ] {
                assert!(
                    transition(&request, resource, grant, event, request.data.clone(), key)
                        .is_err(),
                    "seed {seed} {event:?}"
                );
            }
            if event != Event::Acknowledged {
                assert!(
                    transition(
                        &request,
                        &row,
                        &policy,
                        Event::Acknowledged,
                        request.data.clone(),
                        &command
                    )
                    .is_err()
                );
            }
            let stopped = transition(
                &request,
                &row,
                &revoked,
                Event::Stop(Reason::PolicyChanged),
                request.data.clone(),
                &command_id(&request, Event::Stop(Reason::PolicyChanged)),
            )
            .unwrap();
            assert_eq!(stopped.data["lifecycle"]["archivable"], true);
            assert_eq!(stopped.data["lifecycle"]["can_write"], false);
        }
        let mut facts = request.data.clone();
        if let Event::Launch(slot) = event {
            facts[slot.field()] = json!(format!("run-{}", request.revision));
        } else if event == Event::Rejected {
            facts["verification_execution_id"] = Value::Null;
        }
        let updated = transition(&request, &row, &policy, event, facts.clone(), &command).unwrap();
        assert!(
            effects.insert(command.clone()),
            "duplicate effect {command}"
        );
        if faults {
            assert!(transition(&updated, &row, &policy, event, facts, &command).is_err());
        }
        request = updated;
        previous = command;
        prefixes.push(request.data.clone());
    }
    assert_eq!(request.data["status"], "finished");
    assert_eq!(request.data["attempt"], limit);
    assert_eq!(request.data["reason_code"], "attempts_exhausted");
    prefixes
}

#[test]
fn improvement_replay_preserves_every_prefix_across_restarts_conflicts_and_late_receipts() {
    for seed in 0..32 {
        assert_eq!(
            replay(seed, false),
            replay(seed, true),
            "replay seed {seed}"
        );
    }
}

#[test]
fn personal_triggers_keep_feedback_independent_of_automation() {
    for auto_reflect in [false, true] {
        for auto_adopt in [false, true] {
            let (_, mut policy, _) = fixture();
            policy.skill=Some(serde_json::from_value(json!({"skill_ref":"@new","evaluation_step":"validate","evaluation_port":"report","personal":{"method_id":"clarify","auto_reflect":auto_reflect,"auto_adopt":auto_adopt,"periodic_tasks":10}})).unwrap());
            let actual = policy.skill_agent().to_owned();
            let flow = policy.baseline_ref.clone();
            let rules = [(
                ResourceSnapshot {
                    resource: ResourceKey::new("governance", "policy"),
                    revision: 1,
                    value: None,
                },
                policy,
            )];
            let discussion = |agent: &str| Trigger::Discussion {
                proposer_ref: agent.into(),
                role_ref: "role:1".into(),
            };
            let failure = Trigger::WorkflowFailure {
                workflow_ref: flow.clone(),
                step: "validate".into(),
                code: "domain_handler_rejected".into(),
                kind: ExecutionFailureKind::Business,
                role_ref: None,
            };
            let periodic = |agent: &str| Trigger::Periodic {
                workflow_ref: flow.clone(),
                step: "validate".into(),
                agent_ref: agent.into(),
            };
            assert_eq!(groups(&rules, &discussion(&actual)).len(), 1);
            assert!(groups(&rules, &discussion("other:1")).is_empty());
            assert_eq!(groups(&rules, &failure).len(), usize::from(auto_reflect));
            assert_eq!(
                groups(&rules, &periodic(&actual)).len(),
                usize::from(auto_reflect)
            );
            assert!(groups(&rules, &periodic("other:1")).is_empty());
        }
    }
}

#[test]
fn workflow_handoff_requires_a_specific_manager_and_authorized_source() {
    let (_, mut policy, _) = fixture();
    let matches = |p: ImprovementPolicy, asset| {
        let rules = [(
            ResourceSnapshot {
                resource: ResourceKey::new("governance", "policy"),
                revision: 1,
                value: None,
            },
            p,
        )];
        groups(
            &rules,
            &Trigger::Handoff {
                asset,
                role_ref: "author:1".into(),
            },
        )
        .len()
    };
    policy.matching.accept_handoff = true;
    assert_eq!(matches(policy.clone(), ImprovementAsset::Workflow), 0);
    policy.delegation = Some(json!({"manager":{"agent_ref":"manager:1"}}));
    assert_eq!(matches(policy.clone(), ImprovementAsset::Workflow), 1);
    assert_eq!(matches(policy.clone(), ImprovementAsset::Platform), 0);
    policy.matching =
        serde_json::from_value(json!({"scope":"role","role_ref":"other:1","accept_handoff":true}))
            .unwrap();
    assert_eq!(matches(policy.clone(), ImprovementAsset::Workflow), 0);
    policy.matching =
        serde_json::from_value(json!({"scope":"role","role_ref":"author:1","accept_handoff":true}))
            .unwrap();
    assert_eq!(matches(policy.clone(), ImprovementAsset::Workflow), 1);
    policy.matching =
        serde_json::from_value(json!({"sources":["workflow_failure"],"accept_handoff":true}))
            .unwrap();
    assert_eq!(matches(policy, ImprovementAsset::Workflow), 0);
}

#[test]
fn platform_handoff_is_separate_from_workflow_feedback_and_requires_its_own_receipt() {
    let (_, mut workflow, _) = fixture();
    workflow.delegation = Some(json!({"manager":{"agent_ref":"manager:1"}}));
    workflow.matching.accept_handoff = true;
    let mut platform = workflow.clone();
    platform.policy_id = "parser".into();
    platform.platform = Some(serde_json::from_value(json!({
        "entity_type_ref":"repair:1", "delivery_workflow_ref":"delivery:1", "package_digest":"frozen"
    })).unwrap());
    let mut policies = [workflow, platform].map(|p| {
        (
            ResourceSnapshot {
                resource: ResourceKey::new("governance", policy_key("project", &p.policy_id)),
                revision: 1,
                value: None,
            },
            p,
        )
    });
    let trigger = |asset| Trigger::Handoff {
        asset,
        role_ref: "author:1".into(),
    };
    let missing_rule = trigger(ImprovementAsset::Workflow);
    let parser_defect = trigger(ImprovementAsset::Platform);
    let selected = |rules: &[matching::Policy], t: &Trigger| {
        groups(rules, t)
            .into_iter()
            .map(|g| g.selected.unwrap().1.policy_id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        selected(&policies, &missing_rule),
        vec![matching::default_id()]
    );
    assert_eq!(selected(&policies, &parser_defect), vec!["parser"]);
    let target = policies[1].1.platform.as_ref().unwrap();
    let entry = json!({"type_ref":"repair:1","work_ref":{"kind":"entity","id":"single"}});
    let receipt = json!({"created":[entry]});
    assert_eq!(target.registered_work(&receipt).unwrap(), entry["work_ref"]);
    assert!(
        target
            .registered_work(&json!({"created":[entry,entry]}))
            .is_err()
    );
    assert!(
        target
            .registered_work(
                &json!({"created":[{"type_ref":"business:1","work_ref":entry["work_ref"]}]})
            )
            .is_err()
    );
    policies[1].1.enabled = false;
    assert!(selected(&policies, &parser_defect).is_empty());
    assert_eq!(
        selected(&policies, &missing_rule),
        vec![matching::default_id()]
    );
}

#[test]
fn human_decision_is_required_for_any_asset_only_when_asked() {
    let (_, mut policy, _) = fixture();
    assert!(!policy.requires_human_decision());
    policy.require_human_decision = true;
    assert!(policy.requires_human_decision());
    // The frozen policy of an unchanged configuration keeps its exact bytes.
    policy.require_human_decision = false;
    assert!(
        !serde_json::to_value(&policy)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("require_human_decision")
    );
    assert!(
        serde_json::from_value::<ImprovementPolicy>(json!({
            "enabled": true, "baseline_ref": "base:1", "proposer_ref": "agent:1",
            "max_attempts": 2, "require_human_decision": true
        }))
        .unwrap()
        .requires_human_decision()
    );
}

#[test]
fn adoption_mode_gates_publication_and_keeps_old_policies_byte_stable() {
    let (_, mut policy, _) = fixture();
    let plain = serde_json::to_value(&policy).unwrap();
    assert!(!plain.as_object().unwrap().contains_key("adoption_mode"));
    for (mode, human) in [
        (AdoptionMode::Auto, false),
        (AdoptionMode::Human, true),
        (AdoptionMode::Canary, false),
    ] {
        policy.adoption_mode = mode;
        assert_eq!(policy.requires_human_decision(), human, "{mode:?}");
        assert_eq!(
            policy.adoption_mode_is_canary(),
            mode == AdoptionMode::Canary
        );
        let again: ImprovementPolicy =
            serde_json::from_value(serde_json::to_value(&policy).unwrap()).unwrap();
        assert_eq!(again.adoption_mode, mode);
    }
    assert!(
        serde_json::from_value::<ImprovementPolicy>(json!({
            "enabled": true, "baseline_ref": "base:1", "proposer_ref": "agent:1",
            "max_attempts": 2, "adoption_mode": "bogus"
        }))
        .is_err()
    );
}

#[test]
fn only_live_deliveries_follow_a_continuous_unchanged_grant() {
    let original = json!({"enabled":true,"selection_ref":"p:1","platform":{"delivery_workflow_ref":"f:1","package_digest":"abc"},
        "delegation":{"project_id":"p","delegator":"user","configured_revision":1},"budget":{"max_turns":5},
        "matching":{"threshold":1,"auto_route":true}});
    let request = json!({"policy":original,"policy_ref":"p","policy_revision":1,"delivery_execution_id":"root"});
    let mut current = original.clone();
    current["selection_ref"] = json!("p:2");
    // The operator confirmed the grant again after the package was upgraded.
    current["platform"]["package_digest"] = json!("upgraded");
    // The operator no longer lets new findings in without asking.
    current["matching"] = json!({"threshold":1});
    current["delegation"]["configured_revision"] = json!(2);
    current["delegation"]["delivery_grant_since"] = json!(1);
    let check = |request: &Value, policy: &Value| {
        effective_policy_revision(
            request,
            &ResourceSnapshot {
                resource: ResourceKey::new("governance", "p"),
                revision: 2,
                value: Some(json!({"data":policy})),
            },
        )
    };
    assert_eq!(check(&request, &current), 1);
    let mut unstarted = request.clone();
    unstarted["delivery_execution_id"] = Value::Null;
    assert_eq!(check(&unstarted, &current), 2);
    for (ptr, changed) in [
        ("/enabled", json!(false)),
        ("/budget/max_turns", json!(3)),
        ("/matching/threshold", json!(2)),
        ("/platform/delivery_workflow_ref", json!("f:2")),
        ("/delegation/delivery_grant_since", json!(2)),
        ("/delegation/delegator", json!("other")),
    ] {
        let mut revoked = current.clone();
        *revoked.pointer_mut(ptr).unwrap() = changed;
        assert_eq!(check(&request, &revoked), 2, "{ptr}");
    }
}

#[test]
fn recheck_requires_an_independent_execution_of_the_same_case_within_the_remaining_budget() {
    let plan = EvaluationPlan {
        reviewer_ref: "separate".into(),
        review_workflow_ref: "review".into(),
        repetitions: 3,
        max_elapsed_ms: 100,
        max_tokens: 100,
        cost_limit: None,
    };
    let mut facts = json!({"adoption":{"recheck_original":true,"skill_ref":"skill:2"},
        "verification":[{"measurement":{"run_id":"before","case":"original","task_digest":"case","inputs_digest":"inputs","environment_digest":"env","subject":"skill:2"}}],
        "evaluation_report":{"tokens":95,"elapsed_ms":95},"recheck_execution_id":"after"});
    let mut receipt = json!({"measurement":facts["verification"][0]["measurement"]});
    for (field, value) in [
        ("run_id", json!("after")),
        ("tokens", json!(5)),
        ("elapsed_ms", json!(5)),
        ("interventions", json!(0)),
        ("passed", json!(true)),
    ] {
        receipt["measurement"][field] = value;
    }
    assert!(recheck_pending(&facts));
    assert!(recheck_matches(&facts, &receipt, &plan));
    let mut workflow = facts.clone();
    workflow["adoption"] = json!({"workflow_ref":"flow:2","recheck_original":true});
    assert!(!recheck_matches(&workflow, &receipt, &plan));
    workflow["verification"][0]["measurement"]["subject"] = json!("flow:2");
    let mut replay = receipt.clone();
    replay["measurement"]["subject"] = json!("flow:2");
    assert!(recheck_matches(&workflow, &replay, &plan));
    replay["measurement"]["run_id"] = json!("before");
    assert!(!recheck_matches(&workflow, &replay, &plan));
    for (field, value) in [
        ("run_id", json!("before")),
        ("inputs_digest", json!("different")),
        ("subject", json!("other")),
        ("environment_digest", json!("other")),
        ("tokens", json!(6)),
        ("elapsed_ms", json!(6)),
        ("tokens", Value::Null),
        ("passed", json!(false)),
        ("interventions", json!(1)),
    ] {
        let mut changed = receipt.clone();
        changed["measurement"][field] = value;
        assert!(!recheck_matches(&facts, &changed, &plan), "{field}");
    }
    assert_eq!(
        ImprovementStatus::Using
            .lifecycle(&facts)
            .observed_execution_id,
        Some("after")
    );
    facts["recheck_receipt"] = json!({"passed":true});
    assert!(!recheck_pending(&facts));
    assert!(
        ImprovementStatus::Using
            .lifecycle(&facts)
            .observed_execution_id
            .is_none()
    );
}
