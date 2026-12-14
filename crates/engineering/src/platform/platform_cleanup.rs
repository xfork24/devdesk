//! Test disposal has its own once-only grant. Missing acknowledgements use
//! read-only inspection and never trigger another cleanup operation.
use crate::runtime_support::*;
impl Eng<'_> {
    // Shutdown may have disposed of a stopped container between inspection and
    // admission. Only a previous immutable kernel observation can recover it.
    // The ordinary result and business-version guards still apply at admission.
    pub(crate) fn sealed_test_observation(
        &self,
        effect: &ConfigurationRecord,
        test: &ports::TestRequest,
    ) -> Result<Option<Value>> {
        let store = self.store.as_ref();
        let cleanup = one(
            store,
            "governance",
            &format!("platform-test-cleanup:{}", effect.id),
        )?;
        if cleanup.value.is_none() {
            return Ok(None);
        }
        let cleanup = restored(self.0, &cleanup)?;
        require(
            cleanup.r#type == "platform_test_cleanup"
                && cleanup.definition_id == effect.id
                && cleanup.scope == effect.scope
                && cleanup.data["issuer"] == "kernel_platform"
                && cleanup.data["request"] == json!(test)
                && test.operation_id == effect.definition_id,
            "清理凭证不属于原测试",
        )?;
        if cleanup.data["status"] != "completed" {
            return Ok(None);
        }
        let call = restored(self.0, &one(store, "governance", &effect.definition_id)?)?;
        let rows = one(
            store,
            "workflow_inspection_observations",
            &effect.definition_id,
        )?;
        let ids: Vec<String> = serde_json::from_value(rows.value.unwrap_or_else(|| json!([])))
            .map_err(|e| err("storage", e.to_string()))?;
        let mut sealed = None;
        for id in ids {
            let observation = restored(self.0, &one(store, "governance", &id)?)?;
            let result = &observation.data["value"]["result"];
            let Some(receipt) = result.pointer("/Ok/Platform/receipt") else {
                continue;
            };
            let attempt = restored(
                self.0,
                &one(store, "governance", &observation.definition_id)?,
            )?;
            verify_test_observation(effect, &call, &attempt, &observation)?;
            require(
                sealed.as_ref().is_none_or(|old| old == receipt),
                "原测试有冲突的完成回执",
            )?;
            sealed = Some(receipt.clone());
        }
        Ok(sealed)
    }

    pub(crate) fn prepare_platform_test_cleanup(
        &self,
        effect: &ConfigurationRecord,
        test: &ports::TestRequest,
        proof: &ResourceVersion,
    ) -> Result<()> {
        let selected = one(self.store.as_ref(), "governance", &proof.resource.id)?;
        require(
            selected.revision == proof.revision
                && selected.value.as_ref().is_some_and(|r| {
                    r["type"] == "platform_effect_observation" && r["definition_id"] == effect.id
                }),
            "测试清理需要原操作的原始观察",
        )?;
        let raw = selected.value.as_ref().unwrap();
        let result: Result<Option<Value>> = serde_json::from_value(raw["data"]["result"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let value =
            result?.ok_or_else(|| err("precondition_required", "测试清理缺少完成或停止证明"))?;
        let completed = serde_json::from_value::<TestResult>(value.clone()).is_ok_and(|r| {
            r.operation_id == test.operation_id
                && r.candidate == test.candidate
                && r.environment == test.environment
                && r.origin == Origin::External
        });
        require(
            completed
                || (matches!(raw["data"]["phase"].as_str(), Some("stop" | "stop-proof"))
                    && value["stopped"] == true),
            "测试清理需要原执行的实际完成或停止证明",
        )?;
        let key = ResourceKey::new("governance", format!("platform-test-cleanup:{}", effect.id));
        let previous = one(self.store.as_ref(), "governance", &key.id)?;
        if previous.value.is_some() {
            return Ok(());
        }
        let mut row = record(
            "platform_test_cleanup",
            effect.id.clone(),
            effect.scope.clone(),
            "清理已观察的测试执行".into(),
            1,
            None,
            json!({"status":"prepared","request":test,"proof":proof,"issuer":"kernel_platform"}),
            false,
        );
        row.id = key.id.clone();
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("platform-cleanup-prepare:{}", effect.id),
            fingerprint: configuration_hash(&row.data),
            read_set: ReadSet::new(vec![version(&previous), proof.clone()])?,
            changes: vec![ResourceChange {
                resource: key,
                value: row.to_storage(),
            }],
            result: json!({"id":row.id}),
            time: now() as i64,
        })?;
        Ok(())
    }
    pub(crate) fn drive_platform_test_cleanup(&self) -> Result<()> {
        for status in ["prepared", "running"] {
            for original in self.pending_runtime_records("platform_test_cleanup", status)? {
                let mut row = restored(self.0, &original)?;
                let request: ports::TestRequest =
                    serde_json::from_value(row.data["request"].clone())
                        .map_err(|e| err("storage", e.to_string()))?;
                let intent_key = ResourceKey::new(
                    "governance",
                    format!("platform-test-cleanup-grant:{}", row.id),
                );
                let mut grant = record(
                    "platform_test_cleanup_grant",
                    row.id.clone(),
                    row.scope.clone(),
                    "测试清理执行资格".into(),
                    1,
                    None,
                    json!({"status":"granted","request":request,"proof":row.data["proof"]}),
                    true,
                );
                grant.id = intent_key.id.clone();
                let mut guard = version(&original);
                let fresh = if status == "prepared" {
                    let mut data = row.data.clone();
                    data["status"] = json!("running");
                    update_record(&mut row, data);
                    let outcome = self.store.submit_changes(&PreparedChangeSet {
                        command_id: intent_key.id.clone(),
                        fingerprint: configuration_hash(&grant.data),
                        read_set: ReadSet::new(vec![
                            guard.clone(),
                            ResourceVersion {
                                resource: intent_key.clone(),
                                revision: 0,
                            },
                        ])?,
                        changes: vec![
                            ResourceChange {
                                resource: guard.resource.clone(),
                                value: row.to_storage(),
                            },
                            ResourceChange {
                                resource: intent_key,
                                value: grant.to_storage(),
                            },
                        ],
                        result: json!({"id":row.id}),
                        time: now() as i64,
                    })?;
                    if !outcome.applied {
                        continue;
                    }
                    guard.revision += 1;
                    true
                } else {
                    grant = restored(
                        self,
                        &one(self.store.as_ref(), "governance", &intent_key.id)?,
                    )?;
                    require(
                        grant.data["request"] == json!(request),
                        "原测试清理不能替换请求",
                    )?;
                    false
                };
                let result = if fresh {
                    self.tests()
                        .cleanup_test(&request)
                        .map(|_| Some(json!({"cleaned":true})))
                } else {
                    match self.platform_observed(&grant, "cleanup")? {
                        Some((_, Ok(Some(value)))) if value["cleaned"] == true => Ok(Some(value)),
                        _ => self
                            .tests()
                            .inspect_test_cleanup(&request)
                            .and_then(|done| {
                                if done {
                                    Ok(Some(json!({"cleaned":true,"inspected":true})))
                                } else {
                                    Err(err(
                                        "needs_reconciliation",
                                        "原清理结果未知，不重新移除容器",
                                    ))
                                }
                            }),
                    }
                }
                .and_then(|mut receipt| {
                    if let Some(code) = &request.code
                        && let Some(id) = crate::trial_workspaces::trial_id(&code.source)
                    {
                        self.git()
                            .release_trial(code, &request.candidate, id, fresh)?;
                        if let Some(result) = receipt.as_mut() {
                            result["trial_released"] = json!(id);
                        }
                    }
                    Ok(receipt)
                });
                let observed = self.platform_observe(
                    &grant,
                    if fresh { "cleanup" } else { "cleanup-proof" },
                    &result,
                )?;
                let mut data = row.data.clone();
                data["status"] = json!(if result.is_ok() {
                    "completed"
                } else {
                    "needs_reconciliation"
                });
                data["observation_id"] = json!(observed.resource.id);
                data["error"] = json!(result.as_ref().err());
                update_record(&mut row, data);
                self.store.commit_changes(&PreparedChangeSet {
                    command_id: format!("platform-cleanup-finish:{}:{}", row.id, guard.revision),
                    fingerprint: configuration_hash(&(&guard, &observed)),
                    read_set: ReadSet::new(vec![guard.clone(), observed])?,
                    changes: vec![ResourceChange {
                        resource: guard.resource,
                        value: row.to_storage(),
                    }],
                    result: json!({"id":row.id}),
                    time: now() as i64,
                })?;
            }
        }
        Ok(())
    }
}

fn verify_test_observation(
    effect: &ConfigurationRecord,
    call: &ConfigurationRecord,
    attempt: &ConfigurationRecord,
    observation: &ConfigurationRecord,
) -> Result<()> {
    let result = &observation.data["value"]["result"];
    let digest = configuration_hash(&(
        "workflow-reconciliation-observation/v1",
        &attempt.id,
        result,
    ));
    require(
        call.r#type == "platform_call"
            && call.id == effect.definition_id
            && call.scope == effect.scope
            && call.data["effect_id"] == effect.id
            && attempt.r#type == "workflow_reconciliation_attempt"
            && attempt.scope == effect.scope
            && attempt.immutable
            && attempt.data["issuer"] == "kernel_reconciliation"
            && attempt.data["resolution"] == "inspect"
            && attempt.data["call_id"] == call.id
            && attempt.data["instance_id"] == call.data["request"]["instance_id"]
            && attempt.data["execution_id"] == effect.definition_id
            && observation.r#type == "workflow_reconciliation_observation"
            && observation.definition_id == attempt.id
            && observation.immutable
            && observation.scope == effect.scope
            && observation.data["issuer"] == "kernel_reconciliation"
            && observation.data["attempt_id"] == attempt.id
            && observation.id == format!("workflow-reconciliation-observation:{digest}"),
        "历史测试观察与原执行不一致",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sealed_test_observation_checks_origin_and_exact_contents() {
        let row = |kind: &str, id: &str, definition: &str, data: Value| {
            let mut row = devdesk_core::extension_runtime::record(
                kind,
                definition.into(),
                Scope::project("project"),
                id.into(),
                1,
                None,
                data,
                true,
            );
            row.id = id.into();
            row
        };
        let effect = row("platform_effect_intent", "effect", "call", json!({}));
        let call = row(
            "platform_call",
            "call",
            "task",
            json!({"effect_id":"effect","request":{"instance_id":"task"}}),
        );
        let attempt = row(
            "workflow_reconciliation_attempt",
            "attempt",
            "request",
            json!({"call_id":"call","execution_id":"call","instance_id":"task","issuer":"kernel_reconciliation","resolution":"inspect"}),
        );
        let result = json!({"Ok":{"Platform":{"receipt":{"operation_id":"call","passed":false}}}});
        let digest =
            configuration_hash(&("workflow-reconciliation-observation/v1", "attempt", &result));
        let observation = row(
            "workflow_reconciliation_observation",
            &format!("workflow-reconciliation-observation:{digest}"),
            "attempt",
            json!({"attempt_id":"attempt","issuer":"kernel_reconciliation","value":{"result":result}}),
        );
        let check = |a: &ConfigurationRecord, o: &ConfigurationRecord| {
            verify_test_observation(&effect, &call, a, o)
        };
        check(&attempt, &observation).unwrap();
        for field in [
            "issuer",
            "call_id",
            "instance_id",
            "execution_id",
            "resolution",
        ] {
            let mut foreign = attempt.clone();
            foreign.data[field] = json!("different");
            assert!(check(&foreign, &observation).is_err());
        }
        let mut changed = observation.clone();
        changed.data["value"]["result"]["Ok"]["Platform"]["receipt"]["passed"] = json!(true);
        assert!(check(&attempt, &changed).is_err());
        let mut other = observation.clone();
        other.scope = Scope::project("other");
        assert!(check(&attempt, &other).is_err());
        let mut mutable = observation.clone();
        mutable.immutable = false;
        assert!(check(&attempt, &mutable).is_err());
    }
}
