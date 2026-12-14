//! Resume an explicitly frozen local computation under its original grant.
//! This hook is only used after a lost in-flight observation. Historical
//! reconciliation and arbitrary project services never enter this path.
use super::*;

impl PlatformCall {
    pub(super) fn local_computation_key(
        &self,
        engine: &Engine,
        plan: &PlatformPlan,
    ) -> Option<String> {
        let PlatformAction::ProjectService { request } = &plan.action else {
            return None;
        };
        if request.caller.is_some()
            || request.runtime.is_some()
            || request.definition.implementation != "platform"
            || request.definition_ref.is_none()
            || !plan.changes.is_empty()
            || plan.fence.is_some()
            || plan.head.is_some()
            || plan.permit.is_some()
            || !plan.domain_checks.is_empty()
        {
            return None;
        }
        let port = engine.domain_reader.as_ref()?;
        let runtime = port.local_computation_fingerprint(request)?;
        let package = port.project_package_revision(&request.project_id).ok()??;
        Some(configuration_hash(&(
            "local-computation/v1",
            request,
            package,
            runtime,
            &self.row.data["workflow_authority"],
            &self.row.data["preflight"],
        )))
    }

    pub(super) fn resume_local_computation(
        &self,
        engine: &Engine,
        effect: &ConfigurationRecord,
        plan: &PlatformPlan,
    ) -> Result<Option<Value>> {
        let (active, suspended, _) = self.active(engine)?;
        if suspended {
            return Ok(None);
        }
        let key = self.local_computation_key(engine, plan);
        let expected = effect.data["local_computation"].as_str();
        let PlatformAction::ProjectService { request } = &plan.action else {
            return Err(err("needs_reconciliation", "本地计算不属于原项目服务"));
        };
        require(
            active
                && expected.is_some()
                && key.as_deref() == expected
                && effect.data["issuer"] == "kernel_platform"
                && effect.data["status"] == "granted"
                && effect.data["request_digest"] == configuration_hash(&self.request)
                && effect.data["request_digest"] == configuration_hash(request)
                && effect.data["call_version"] == json!(self.guard)
                && self.row.data["effect_id"] == effect.id
                && self.row.scope == effect.scope,
            "原执行、授权或本地计算版本已变化，须核对原始回执",
        )?;
        engine.platform_preflight(request, Some(&self.row.data["preflight"]))?;
        // Check the very same dependency snapshot before any local work.
        // receive() also commits with this basis, fencing concurrent changes.
        let basis = plan.basis.versions();
        let keys: Vec<_> = basis.iter().map(|r| r.resource.clone()).collect();
        let current = engine.store.read_resources(&keys)?;
        require(
            current.len() == basis.len()
                && current.iter().zip(basis).all(|(r, v)| version(r) == *v),
            "原本地计算依据已改变，须核对原始回执",
        )?;
        let value = engine
            .domain_reader
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目服务未启用"))?
            .project_service(engine, request)?;
        require(
            self.local_computation_key(engine, plan) == key && self.active(engine)?.0,
            "恢复期间计算版本或授权已变化",
        )?;
        Ok(Some(value))
    }
}
