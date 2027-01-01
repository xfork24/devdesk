use super::*;

#[test]
fn kernel_negative_observation_needs_matching_call_and_explicit_disposition() {
    let error = err("needs_reconciliation", "worker timeout").technical_not_applied();
    let mut call = json!({
        "issuer":"kernel_platform","status":"needs_reconciliation",
        "remote_effect":"not_applied","observation_id":"receipt","error":error
    });
    assert!(kernel_observed_not_applied(&call, "receipt", &error));
    assert!(!kernel_observed_not_applied(&call, "other", &error));
    for key in ["issuer", "status", "remote_effect", "error"] {
        let mut changed = call.clone();
        changed[key] = json!("unknown");
        assert!(!kernel_observed_not_applied(&changed, "receipt", &error));
    }
    let unknown = err("needs_reconciliation", "worker timeout");
    call["error"] = json!(unknown);
    assert!(!kernel_observed_not_applied(&call, "receipt", &unknown));
}

/// A session that may write in its workspace and has no platform or domain tool.
fn writing_session() -> Session {
    serde_json::from_value(json!({
        "id": "session", "owner_id": "owner", "agent": "reviewer",
        "harness": "opencode", "sandbox": "docker", "origin": "external",
        "runtime_binding": {
            "agent_configuration": {
                "agent_instance_id": "reviewer-instance", "agent_revision_id": "reviewer:1",
                "composition_hash": "composition", "model_revision_id": "model:1",
                "harness_revision_id": "harness:1", "model_provider": "provider",
                "model_parameters": {}, "tool_revisions": [], "integration_lock": {}
            },
            "permissions": isolated_test_permissions(),
            "installation": {
                "id": "installation", "key": {"provider": "opencode", "version": "1", "os": "linux", "arch": "aarch64"},
                "artifact": {"kind": "docker_image", "image_id": "image"}, "source": "test", "license": "test"
            },
            "adapter_version": "1", "model": "model", "configuration_digest": "configuration",
            "work_type": "workflow", "tool_policy": "workspace_write"
        }
    })).unwrap()
}

fn ledger(value: Value) -> ResourceSnapshot {
    ResourceSnapshot {
        resource: ResourceKey::new("step_platform_effects", "execution"),
        revision: 1,
        value: Some(value),
    }
}

#[test]
fn an_unused_domain_tool_does_not_need_a_person() {
    let mut session = writing_session();
    let binding = session.runtime_binding.as_mut().unwrap();
    let agent = binding.agent_configuration.as_mut().unwrap();
    let lock = agent.integration_lock.as_mut().unwrap();
    lock.domain_tools.push(record(
        "tool",
        "order".into(),
        Scope::global(),
        "Order".into(),
        1,
        None,
        json!({"qualified_name": "example.order.place", "handler": "example.order.place"}),
        true,
    ));
    let cut_off = json!({
        "turn": {"id": "turn", "session_id": "session", "status": "failed", "consumed": true,
            "cancel_requested": false, "finished": 10, "session_has_workspace": true},
        "stop_proofs": [{"turn_id": "turn", "session_id": "session", "writer_revoked": true}]
    });
    let may = |made: Value| {
        stopped_agent_may_start_over(&session, &cut_off, &ledger(json!([])), &ledger(made))
    };
    assert!(may(json!([])));
    assert!(may(json!(["material.process"])));
    assert!(!may(json!(["example.order.place"])));
}

#[test]
fn cancelled_agent_needs_exact_stop_proof_and_no_business_write_access() {
    let mut session = writing_session();
    let observation = json!({
        "turn": {"id": "turn", "session_id": "session", "status": "cancelled", "cancel_requested": true,
            "finished": 10, "consumed": false, "session_has_workspace": false},
        "runtime": [],
        "stop_proofs": [{"turn_id": "turn", "session_id": "session", "writer_revoked": true}]
    });
    assert!(stopped_agent_failure_without_effect(&session, &observation));
    let mut interrupted = observation.clone();
    interrupted["turn"]["status"] = json!("needs_reconciliation");
    interrupted["turn"]["cancel_requested"] = json!(false);
    interrupted["turn"]["session_has_workspace"] = json!(true);
    assert!(stopped_agent_can_preserve_workspace(&session, &interrupted));
    // An interrupted dispatch has no completed provider result to timestamp.
    let mut unresolved = interrupted.clone();
    unresolved["turn"]["finished"] = Value::Null;
    assert!(!stopped_agent_can_preserve_workspace(&session, &unresolved));
    unresolved["failure"] = json!({"code":"conversation_dispatch_unresolved"});
    unresolved["stop_proofs"][0]["operation_id"] = json!("original-worker");
    unresolved["stop_proofs"][0]["execution_id"] = json!("execution");
    assert!(stopped_agent_can_preserve_workspace(&session, &unresolved));
    for (pointer, value) in [
        ("/turn/consumed", json!(true)),
        ("/turn/status", json!("running")),
        ("/stop_proofs/0/writer_revoked", json!(false)),
        ("/stop_proofs/0/turn_id", json!("other-turn")),
        ("/failure/code", json!("unrelated")),
    ] {
        let mut changed = unresolved.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        assert!(!stopped_agent_can_preserve_workspace(&session, &changed));
    }
    let mut no_calls = session.clone();
    no_calls.runtime_binding.as_mut().unwrap().tool_policy = ToolPolicy::ReadOnly;
    let mut original = interrupted.clone();
    original["turn"]["session_has_workspace"] = json!(false);
    assert!(stopped_read_only_turn_without_calls(
        &no_calls, &original, 0
    ));
    assert!(!stopped_read_only_turn_without_calls(
        &no_calls, &original, 1
    ));
    assert!(!stopped_read_only_turn_without_calls(
        &session, &original, 0
    ));
    original["stop_proofs"][0]["writer_revoked"] = json!(false);
    assert!(!stopped_read_only_turn_without_calls(
        &no_calls, &original, 0
    ));
    let mut live = interrupted.clone();
    live["stop_proofs"][0]["writer_revoked"] = json!(false);
    assert!(!stopped_agent_can_preserve_workspace(&session, &live));
    for (field, value) in [
        ("status", json!("needs_reconciliation")),
        ("cancel_requested", json!(false)),
        ("session_has_workspace", json!(true)),
        ("id", json!("other-turn")),
    ] {
        let mut changed = observation.clone();
        changed["turn"][field] = value;
        assert!(!stopped_agent_failure_without_effect(&session, &changed));
    }
    let lock = session
        .runtime_binding
        .as_mut()
        .unwrap()
        .agent_configuration
        .as_mut()
        .unwrap()
        .integration_lock
        .as_mut()
        .unwrap();
    // Material files are sealed under the execution's own command: a stopped
    // Agent may start over, though it cannot be said to have changed nothing.
    lock.platform_tools.push(record(
        "tool",
        "material".into(),
        Scope::global(),
        "Material".into(),
        1,
        None,
        json!({"qualified_name": "material.process"}),
        true,
    ));
    assert!(stopped_agent_can_preserve_workspace(&session, &interrupted));
    assert!(!stopped_agent_failure_without_effect(
        &session,
        &observation
    ));
    let lock = session
        .runtime_binding
        .as_mut()
        .unwrap()
        .agent_configuration
        .as_mut()
        .unwrap()
        .integration_lock
        .as_mut()
        .unwrap();
    lock.platform_tools.push(record(
        "tool",
        "publish".into(),
        Scope::global(),
        "Publish".into(),
        1,
        None,
        json!({"qualified_name": "git.source.publish"}),
        true,
    ));
    assert!(!stopped_agent_failure_without_effect(
        &session,
        &observation
    ));
    assert!(!stopped_agent_can_preserve_workspace(&session, &unresolved));
    assert!(!stopped_agent_can_preserve_workspace(
        &session,
        &interrupted
    ));
    // It may publish. What it did before it was cut off decides.
    let may = |open: Value, made: Value, seen: &Value| {
        stopped_agent_may_start_over(&session, seen, &ledger(open), &ledger(made))
    };
    let reads = json!(["query.workflow_delegation", "workflow.outputs.read"]);
    assert!(may(json!([]), json!([]), &interrupted));
    assert!(may(json!([]), reads.clone(), &interrupted));
    assert!(may(json!([]), json!(["material.process"]), &interrupted));
    assert!(!may(json!([]), json!(["git.source.publish"]), &interrupted));
    assert!(!may(json!([]), json!([""]), &interrupted));
    assert!(!may(json!([{"id":"open"}]), reads.clone(), &interrupted));
    assert!(!may(json!([]), reads, &live));
}

#[test]
fn requested_retry_accepts_proven_technical_cancellations_but_not_an_unknown_decision() {
    let mut execution: StepExecution = serde_json::from_value(json!({
        "id": "execution", "workflow_instance_id": "workflow", "workflow_revision_id": "workflow:1",
        "path": "/review", "step": "review", "round": 1, "sequence": 1,
        "status": "needs_reconciliation", "input_digest": "digest", "inputs": {}, "outputs": {}, "reason": ""
    })).unwrap();
    record_stopped_agent_failure(
        &mut execution,
        &json!({"id":"turn","status":"cancelled","finished":10}),
        true,
    )
    .unwrap();
    assert_eq!(execution.status, StepExecutionStatus::Cancelled);
    assert!(can_retry_after_reconciliation(&execution));

    let failure = execution.failure.as_mut().unwrap();
    failure.code = "human_effect_decision".into();
    assert!(can_retry_after_reconciliation(&execution));
    let failure = execution.failure.as_mut().unwrap();
    failure.effect = ExecutionFailureEffect::Unknown;
    assert!(!can_retry_after_reconciliation(&execution));
    let failure = execution.failure.as_mut().unwrap();
    failure.effect = ExecutionFailureEffect::NotApplied;
    failure.code = "provider_unavailable".into();
    assert!(can_retry_after_reconciliation(&execution));
}

#[test]
fn unadmitted_tool_requires_original_unconsumed_preparation() {
    let c = Command {
        command_id: "cmd".into(),
        target: Some("target".into()),
        expected_revision: Some(1),
        payload: json!({"arg":1}),
    };
    let grant = json!({"status":"prepared","command":c,"fingerprint":command_fingerprint("workflow.tool.execute",&c),
        "request":{"instance_id":"w","execution_id":"e"}});
    assert!(original_preparation(&grant, &c, "w", "e"));
    assert!(!original_preparation(&grant, &c, "other", "e"));
    assert!(!original_preparation(&grant, &c, "w", "other"));
    for key in ["call_id", "status", "command", "fingerprint", "request"] {
        let mut changed = grant.clone();
        changed[key] = json!("committed");
        assert!(!original_preparation(&changed, &c, "w", "e"));
    }
}

#[test]
fn whoever_decides_after_a_broken_turn_is_told_what_ended_it() {
    let said = |content: &str| end_of_turn(Some(&json!({ "content": content })));
    let error = |code, message| serde_json::to_string(&err(code, message)).unwrap();
    let full = said(&error(WORKER_OUT_OF_MEMORY, "内存用到了上限")).unwrap();
    assert!(full.starts_with("中断原因：内存用到了上限。"), "{full}");
    let gone = said(&error("needs_reconciliation", "协议 worker 已退出")).unwrap();
    assert_eq!(gone, "中断原因：协议 worker 已退出");
    let host = said("host_shutdown_stopped_writer_outcome_unknown").unwrap();
    assert!(ended_with_host(
        INTERRUPTED_AGENT,
        &format!("原执行已停止。{host}")
    ));
    assert!(!ended_with_host(INTERRUPTED_AGENT, &gone));
    assert!(!ended_with_host("blocked", &host));
    assert_eq!(said("some other status"), None);
    assert_eq!(end_of_turn(None), None);
}
