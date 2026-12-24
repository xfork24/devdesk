//! A project service that refused a call did nothing. Said with the refusal, that ends the
//! call; left open, the call keeps its step from being accepted, retried or taken back.
use super::*;

impl Engine {
    /// The same error, marked as having done nothing when the service can prove it.
    pub(super) fn proven_refusal(
        &self,
        request: &PlatformToolRequest,
        error: devdesk_domain::Error,
    ) -> devdesk_domain::Error {
        let proven = error.execution_failure.is_none()
            && self.domain_reader.as_ref().is_some_and(|port| {
                port.project_service_refused(self, request, &error)
                    .unwrap_or(false)
            });
        if proven {
            error.technical_not_applied()
        } else {
            error
        }
    }

    /// Ends the calls of Agents that an earlier Host left open although the service had
    /// refused them. Reads the recorded answer and the service's own records; runs nothing.
    pub fn settle_refused_calls(&self) -> Result<()> {
        let mut after = None;
        loop {
            let page = self.store.runtime_record_page(
                "platform_call",
                "needs_reconciliation",
                after.as_deref(),
            )?;
            for id in page.ids {
                match self.settle_refused_call(&id) {
                    Err(error) if error.code == "revision_conflict" => {}
                    result => result?,
                }
            }
            match page.next_after {
                Some(next) => after = Some(next),
                None => return Ok(()),
            }
        }
    }

    fn settle_refused_call(&self, id: &str) -> Result<()> {
        let call = PlatformCall::read(self, id)?;
        let Some(effect) = call.row.data["effect_id"].as_str() else {
            return Ok(());
        };
        // A step that is a tool call is reconciled as a whole.
        if call.request.caller.is_none() {
            return Ok(());
        }
        let selected = one(self.store.as_ref(), "governance", effect)?;
        let effect = restored(self, &selected)?;
        let plan: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let PlatformAction::ProjectService { request } = &plan.action else {
            return Ok(());
        };
        if plan.fence.is_some() || effect.definition_id != call.row.id {
            return Ok(());
        }
        let Some((observed, Err(error))) = self.platform_observed(&effect, "result")? else {
            return Ok(());
        };
        let error = self.proven_refusal(request, error);
        if error
            .execution_failure
            .is_none_or(|failure| failure.effect != ExecutionFailureEffect::NotApplied)
        {
            return Ok(());
        }
        let mut data = call.row.data.clone();
        data["status"] = json!("failed");
        data["remote_effect"] = json!("not_applied");
        data["error"] = json!(error);
        call.commit(
            self,
            "refused",
            ReadSet::new(vec![version(&selected), observed])?,
            vec![],
            data,
        )
        .map(|_| ())
    }
}
