//! Shared imports and zero-cost `Engine`/`WorkflowCommit` wrappers for the
//! software-engineering L1 engine extension.
pub(crate) use crate::ports;
pub(crate) use crate::repository::*;
pub(crate) use crate::repository_ledger::*;
pub(crate) use crate::testing::*;
pub(crate) use devdesk_core::{
    Command, ConfiguredWorkflowInstance, Engine, EnginePlatformOutcome, HookDispatcher,
    InvocationContext, PlatformToolRequest, ProjectStore, ReconciliationKind,
    WorkspaceRecoveryAuthority,
    concurrency::*,
    extension_runtime::{
        ConversationCaptureFacts, DomainEvidenceCheck, FactSelection, NativeConversationInput,
        PlatformAction, PlatformPlan, WorkOwnerFacts, WorkflowCommit, WorkflowHeaderFacts,
        WorkflowResources, agent_output_envelope, extract_entity, live_workflow_chain, now, one,
        public_binding, reconciliation_business_basis, record, restored, stable_object_id,
        update_record, version, workspace_target_owner,
    },
    handler_registry::{
        handler_semantics, registered_group_for_hook, registered_group_for_resource,
    },
};
pub(crate) use devdesk_domain::*;
pub(crate) use serde::{Deserialize, Serialize};
pub(crate) use serde_json::{Value, json};
pub(crate) use std::ops::{Deref, DerefMut};
pub(crate) use std::sync::Arc;

#[derive(Clone, Copy)]
pub(crate) struct Eng<'a>(pub &'a Engine);

impl Eng<'_> {
    pub(crate) fn services(&self) -> Arc<crate::ports::EngineeringServices> {
        crate::ports::engineering_services(self.0)
    }

    pub(crate) fn git(&self) -> Arc<dyn crate::ports::Git> {
        Arc::clone(&self.services().git)
    }

    pub(crate) fn tests(&self) -> Arc<dyn crate::ports::Tests> {
        Arc::clone(&self.services().tests)
    }

    pub(crate) fn pull_requests(&self) -> Option<Arc<dyn crate::ports::PullRequests>> {
        self.services().pull_requests.clone()
    }
}

impl Deref for Eng<'_> {
    type Target = Engine;
    fn deref(&self) -> &Engine {
        self.0
    }
}

pub(crate) struct EngCommit<'a, 'b>(pub &'a mut WorkflowCommit<'b>);

impl<'b> Deref for EngCommit<'_, 'b> {
    type Target = WorkflowCommit<'b>;
    fn deref(&self) -> &WorkflowCommit<'b> {
        self.0
    }
}

impl<'b> DerefMut for EngCommit<'_, 'b> {
    fn deref_mut(&mut self) -> &mut WorkflowCommit<'b> {
        self.0
    }
}

pub(crate) fn text(v: &Value, k: &str) -> Result<String> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| err("invalid_params", format!("缺少 {k}")))
}

/// The title and body a package writes for a delivery publication; `None` when it binds no policy.
pub(crate) fn pull_request_creation(
    domain: &Arc<dyn devdesk_core::ports::DomainReader>,
    request: &ChangeRequestParams,
) -> Result<Option<ChangeRequestCreation>> {
    let Some(group) = registered_group_for_hook("pull_request_creation") else {
        return Ok(None);
    };
    let Some(value) = domain.hook(
        &request.project,
        &group,
        "pull_request_creation",
        json!({"request": request, "marker": request.marker()}),
    )?
    else {
        return Ok(None);
    };
    let creation: ChangeRequestCreation =
        serde_json::from_value(value).map_err(|error| err("domain_contract", error.to_string()))?;
    creation.validate(request)?;
    Ok(Some(creation))
}

/// The reporter a package publishes for a test runner; `None` when it publishes none.
pub(crate) fn test_reporter(
    domain: &Arc<dyn devdesk_core::ports::DomainReader>,
    project: &str,
    runner: &TestRunner,
) -> Result<Option<ports::TestReporter>> {
    let Some(group) = registered_group_for_resource("reporters") else {
        return Ok(None);
    };
    let named = |runner: &TestRunner| {
        let key = json!(runner);
        domain.resource(project, &group, "reporters", key.as_str().unwrap_or(""))
    };
    let Some((digest, content)) = named(runner)? else {
        return Ok(None);
    };
    if *runner != TestRunner::Mixed {
        return Ok(Some(ports::TestReporter { digest, content }));
    }
    let (_, node) = named(&TestRunner::NodeTest)?.ok_or_else(|| {
        err(
            "configuration_required",
            "领域包提供了 mixed 的报告器，但缺少它需要的 node_test 报告器",
        )
    })?;
    let content = crate::testing::mixed_reporter(&content, &node);
    Ok(Some(ports::TestReporter {
        digest: MaterialRef::digest(content.as_bytes()),
        content,
    }))
}

/// The test entries a package recognizes in a tracked snapshot; `None` when it binds no policy.
pub(crate) fn project_test_discovery(
    domain: &Arc<dyn devdesk_core::ports::DomainReader>,
    git: &dyn ports::Git,
    project: &str,
    mainline: &str,
) -> Result<Option<VerificationDiscovery>> {
    let Some(group) = registered_group_for_hook("test_discovery") else {
        return Ok(None);
    };
    let Some((path, revision)) = git.registered_revision(project, mainline)? else {
        return Ok(domain
            .has_hook(project, &group, "test_discovery")?
            .then(VerificationDiscovery::default));
    };
    let Some(value) = domain.hook(
        project,
        &group,
        "test_discovery",
        json!({"path": path, "revision": revision}),
    )?
    else {
        return Ok(None);
    };
    let result: VerificationDiscovery =
        serde_json::from_value(value).map_err(|error| err("domain_contract", error.to_string()))?;
    require(
        result.revision.as_deref() == Some(revision.as_str()),
        "测试入口改变了原 Git 修订",
    )?;
    result.configuration.validate()?;
    Ok(Some(result))
}
