//! Pin H2 and H3 to the actual build delivery. A deterministic rebuild can
//! produce the same archive bytes from a different engineering revision.
use super::*;
use devdesk_core::workflow_delegation as ledger;
use devdesk_domain::{StepExecution, domain_entity_key};

/// Report static candidate mismatches before requesting a human signature, all of them
/// at once and with the value to copy, so that one correction settles them.
/// Live guards and the frozen-input check still run at the commit boundary.
pub(super) fn release_fields(candidate: &Value, plan: &Value) -> Result<()> {
    let wrong = [
        ("build_id", &candidate["build_id"], "build_id"),
        (
            "archive_sha256",
            &candidate["archive"]["sha256"],
            "archive.sha256",
        ),
        (
            "requirements_confirmation",
            &candidate["requirements"],
            "requirements",
        ),
        ("domain", &candidate["domain"], "domain"),
        (
            "review_digest",
            &candidate["review_digest"],
            "review_digest",
        ),
        ("baseline", &candidate["baseline"], "baseline"),
        ("title", &candidate["title"], "title"),
    ]
    .into_iter()
    .filter(|(key, actual, _)| actual.is_null() || **actual != plan[*key])
    .map(|(key, actual, source)| match actual.as_str() {
        Some(value) => format!("{key} 应为 candidate.{source} 的原值「{value}」"),
        None => format!("{key} 应与 candidate.{source} 完全相同"),
    })
    .collect::<Vec<_>>();
    require(
        wrong.is_empty(),
        format!(
            "上线方案以下字段须原样复制受测候选，不得拼接或改写，说明文字写入 summary：{}。请仅退回上线方案，其余字段保持不变",
            wrong.join("；")
        ),
    )
}

pub(super) fn bound(
    engine: &Engine,
    h: &WorkflowHeaderFacts,
    decision: &StepExecution,
) -> Result<ExtensionRecord> {
    let manifest = restored(
        engine,
        &one(
            engine.store.as_ref(),
            "governance",
            &format!("workflow-inputs:{}", decision.id),
        )?,
    )?;
    require(
        manifest.immutable
            && manifest.r#type == "workflow_input_manifest"
            && manifest.data["execution_id"] == decision.id,
        "签署缺少原执行的冻结输入",
    )?;
    let preparations = devdesk_core::tool_selection("package.prepare.holdout")?;
    let mut matched = None;
    for step in &h.instance.steps {
        if step.status != StepExecutionStatus::Completed
            || !h.instance.plan.document.steps.iter().any(|s| s.key == step.step && matches!(
                &s.executor, devdesk_domain::StepExecutor::Tool{tool_ref,..} if preparations.contains(tool_ref)
            ))
        {
            continue;
        }
        let key = format!("build:{}:{}", h.record.id, step.id);
        let Some(row) = engine.store.extension_state_get(NS, &key)? else {
            continue;
        };
        let Some(output) = step.outputs.get("result") else {
            continue;
        };
        if !receives_signed_value(&manifest.data, output, &configuration_hash(&row.value)) {
            continue;
        }
        let original = restored(engine, &one(engine.store.as_ref(), "governance", output)?)?;
        require(
            matched.is_none()
                && row.value["build_id"] == key
                && original.immutable
                && original.r#type == "workflow_output"
                && original.data["execution_id"] == step.id
                && original.data["value"] == row.value,
            "签署必须对应唯一且完整的原构建交付",
        )?;
        matched = Some(row);
    }
    matched.ok_or_else(|| err("invalid_params", "签署未绑定本次有效的试装候选，请重新核对"))
}

pub(super) fn accepted(
    engine: &Engine,
    h: &WorkflowHeaderFacts,
    tag: &str,
    candidate: &Value,
) -> Result<()> {
    let decision = h
        .instance
        .steps
        .iter()
        .find(|s| {
            s.status == StepExecutionStatus::Completed
                && h.instance
                    .plan
                    .document
                    .steps
                    .iter()
                    .any(|d| d.key == s.step && d.tags.iter().any(|t| t == tag))
        })
        .ok_or_else(|| err("invalid_params", "缺少已完成的候选签署步骤"))?;
    require(
        bound(engine, h, decision)?.value == *candidate,
        "已签构建交付与当前候选不同，请重新验收",
    )
}

// Read the versions *before* validating. If an offer arrives or a repair
// replaces this revision during a signature, its commit must conflict.
pub(super) fn guards(engine: &Engine, root: &str, route: &Value) -> Result<Vec<ResourceVersion>> {
    let mut keys = vec![format!("root:{root}")];
    if route["route"] == "delegated" {
        keys.push(format!("out:{}", text(route, "delegation_id")?));
    }
    let mut reads = Vec::with_capacity(keys.len());
    for key in keys {
        let revision = ledger::get(engine, &key)?.map_or(0, |row| row.revision);
        reads.push(ResourceVersion {
            resource: ResourceKey::extension_state(ledger::NAMESPACE, &key),
            revision,
        });
    }
    if route["route"] == "delegated" {
        let ticket = ledger::item(engine, &format!("out:{}", text(route, "delegation_id")?))?.value;
        let basis = &ticket["source_basis"];
        if basis.get("authorization_digest").is_some() {
            reads.push(ResourceVersion {
                resource: ResourceKey::new(
                    "governance",
                    domain_entity_key(text(&ticket, "source")?, text(basis, "confirmation_id")?),
                ),
                revision: 1,
            });
        }
    }
    ledger::require_settled(engine, root)?;
    super::super::handoff::require_current(engine, root, route)?;
    Ok(reads)
}
// The approval screen also presents free text. A signed pilot is selected by
// the frozen baseline, never by the identity of the build or trial project.
// The caller already guards the ticket revision for the signature commit.
pub(super) fn check_release_summary(
    engine: &Engine,
    source: &str,
    candidate: &Value,
    decision: &Value,
) -> Result<()> {
    let summary = decision["summary"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let pilot = candidate["baseline"]["pilot"].as_str();
    let check = |project: &str| {
        require(
            project.is_empty()
                || Some(project) == pilot
                || !summary.contains(&project.to_ascii_lowercase()),
            "上线摘要引用了非试点的接入、试装或受托项目编号。请退回运营岗，根据实际目标重写。新建试点签署前没有项目编号",
        )
    };
    check(source)?;
    if let Some(trial) = candidate["trial"]["trial"]["project_id"]
        .as_str()
        .or_else(|| candidate["trial"]["project"].as_str())
    {
        check(trial)?;
    }
    let route = &candidate["implementation"];
    if route["route"] == "delegated" {
        let ticket = ledger::item(engine, &format!("out:{}", text(route, "delegation_id")?))?;
        check(text(&ticket.value["request"], "destination")?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::handoff;
    use devdesk_core::id;

    #[test]
    fn release_title_is_the_target_name_not_a_description() {
        let c = json!({"title":"业务试点","archive":{"sha256":"abc"},"review_digest":"review","requirements":"h1","domain":"domain","baseline":{},"build_id":"b"});
        let mut p = json!({"title":"业务试点","archive_sha256":"abc","review_digest":"review","requirements_confirmation":"h1","domain":"domain","baseline":{},"build_id":"b","summary":"上线方案"});
        release_fields(&c, &p).unwrap();
        // Both mistakes of one plan are named together, with what belongs there.
        let mut twice = p.clone();
        twice["title"] = json!("业务试点 上线方案");
        twice["requirements_confirmation"] = json!("h1；b");
        let refused = release_fields(&c, &twice).unwrap_err().message;
        assert!(
            refused.contains("requirements_confirmation 应为 candidate.requirements 的原值「h1」")
        );
        assert!(refused.contains("title 应为 candidate.title 的原值「业务试点」"));
        assert!(!refused.contains("build_id 应"), "{refused}");
        p["title"] = json!("业务试点 上线方案");
        assert!(
            release_fields(&c, &p)
                .unwrap_err()
                .message
                .contains("title")
        );
        p["title"] = c["title"].clone();
        for key in [
            "archive_sha256",
            "review_digest",
            "requirements_confirmation",
            "domain",
            "baseline",
            "build_id",
        ] {
            let mut changed = p.clone();
            changed[key] = json!("other");
            assert!(
                release_fields(&c, &changed)
                    .unwrap_err()
                    .message
                    .contains(key)
            );
        }
    }

    #[test]
    fn candidate_repair_during_signature_invalidates_the_commit() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let project=workspace.create_project(
            crate::workspace::RequestOrigin::Fixture,
            devdesk_core::Command {
                command_id:id(), target:None, expected_revision:None,
                payload:json!({"title":"fixture/candidate","repository":"fixture/candidate","mainline":"main"}),
            },
            |_| Ok(()),
        ).unwrap();
        let engine = workspace.project_engine(project["id"].as_str()).unwrap();
        let flow = id();
        let direct = json!({"route":"direct","delegation_id":""});
        let old = configuration_hash(&("original", &flow));
        let current = configuration_hash(&("repair", &flow));
        let stale = json!({"route":"delegated","delegation_id":old});
        let mut before = guards(&engine, &flow, &direct).unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].revision, 0);
        let report = json!({"status":"completed","package":{"request_revision":1}});
        let prior = json!({"id":old,"root":flow,"source":project["id"],"status":"accepted","report":report,
            "report_digest":configuration_hash(&report),"request":{"entry":handoff::ENTRY,"destination":"receiver","request_key":"task","revision":1}});
        engine
            .store
            .extension_state_put(ledger::NAMESPACE, &format!("out:{old}"), Some(0), &prior)
            .unwrap();
        let preview = json!({"implementation":stale, "baseline":{"pilot":null},
            "trial":{"trial":{"project_id":"trial-project"}}});
        let check = |candidate: &Value, summary: &str| {
            check_release_summary(
                &engine,
                "source-project",
                candidate,
                &json!({"summary":summary}),
            )
        };
        for wrong in ["SOURCE-project", "Trial-Project", "RECEIVER"] {
            assert!(check(&preview, &format!("目标项目 {wrong}")).is_err());
        }
        check(&preview, "新建试点，签署后核对实际编号").unwrap();
        let update = json!({"implementation":direct,"baseline":{"pilot":"pilot-project"}});
        check(&update, "已核对原试点 pilot-project").unwrap();
        let entry =
            json!({"name":handoff::ENTRY,"origin_field":"origin","result_ports":["result"]});
        let ticket = json!({"id":current,"source":project["id"],"root":flow,"request":{
            "entry":handoff::ENTRY,"destination":"receiver","request_key":"task","revision":2,
            "data":{"request_revision":2,"repair_of":{"delegation_id":old,"report_digest":prior["report_digest"],"defect":"missing subtotal on the last page"}}}});
        #[cfg(feature = "builtin-engineering")]
        {
            handoff::validate(&engine, &ticket, &entry).unwrap();
            for (pointer, value) in [
                ("/root", json!(id())),
                ("/source", json!(id())),
                ("/request/destination", json!(id())),
                ("/request/request_key", json!(id())),
                (
                    "/request/data/repair_of/report_digest",
                    json!(configuration_hash(&"wrong")),
                ),
                ("/request/data/repair_of/defect", json!("  ")),
            ] {
                let mut invalid = ticket.clone();
                *invalid.pointer_mut(pointer).unwrap() = value;
                assert!(
                    handoff::validate(&engine, &invalid, &entry).is_err(),
                    "{pointer}"
                );
            }
        }
        #[cfg(not(feature = "builtin-engineering"))]
        {
            assert_eq!(
                handoff::validate(&engine, &ticket, &entry)
                    .unwrap_err()
                    .code,
                "extension_unavailable"
            );
        }
        let state = json!({"latest_by_key":{"task":{"id":current,"revision":2,"entry":handoff::ENTRY}},"pending":[]});
        engine
            .store
            .extension_state_put(ledger::NAMESPACE, &format!("root:{flow}"), Some(0), &state)
            .unwrap();
        assert!(guards(&engine, &flow, &direct).is_err());
        assert!(
            guards(&engine, &flow, &stale)
                .unwrap_err()
                .message
                .contains("当前有效")
        );
        let resource = ResourceKey::extension_state(NS, "test-receipt");
        before.push(ResourceVersion {
            resource: resource.clone(),
            revision: 0,
        });
        let error = engine
            .store
            .commit_changes(&PreparedChangeSet {
                command_id: id(),
                fingerprint: configuration_hash(&ticket),
                read_set: ReadSet::new(before).unwrap(),
                changes: vec![ResourceChange {
                    resource,
                    value: json!({"value":{"signed":true}}),
                }],
                result: json!({}),
                time: now() as i64,
            })
            .unwrap_err();
        assert_eq!(error.code, "revision_conflict");
        assert!(
            engine
                .store
                .extension_state_get(NS, "test-receipt")
                .unwrap()
                .is_none()
        );
    }
}
