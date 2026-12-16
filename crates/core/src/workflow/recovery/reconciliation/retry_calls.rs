//! Retiring a call releases its local slot. It does not attest that an
//! external effect was absent, or erase the original request or receipt.
use super::*;

impl WorkflowCommit<'_> {
    pub(super) fn retire_interrupted_calls(
        &mut self,
        resources: &WorkflowResources,
        calls: &ResourceSnapshot,
        session: &str,
        turn: &str,
        request_id: &str,
    ) -> Result<()> {
        let store = self.engine.store.as_ref();
        let live = one(store, "session_live_workers", session)?;
        self.witness([version(&live)])?;
        if !live
            .value
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        {
            return Err(err("retry_writer_active", "正在停止原执行器"));
        }
        for row in calls
            .value
            .as_ref()
            .and_then(Value::as_array)
            .ok_or_else(|| err("storage", "缺少原调用集合"))?
        {
            let selected = one(store, "governance", &text(row, "id")?)?;
            let call = restored(self.engine, &selected)?;
            let mut data = call.data.clone();
            let caller = &data["request"]["caller"];
            require(
                call.r#type == "platform_call"
                    && call.scope == resources.record.scope
                    && data["issuer"] == "kernel_platform"
                    && data["request"]["instance_id"] == resources.record.id
                    && caller["execution_id"] == resources.execution.id
                    && caller["session_id"] == session
                    && caller["turn_id"] == turn,
                "工具调用不属于本次重试的原会话",
            )?;
            let worker = one(store, "tool_worker", &text(caller, "operation_id")?)?;
            self.witness([version(&selected), version(&worker)])?;
            if worker.revision != 0 || data["status"] != "needs_reconciliation" {
                return Err(err("retry_writer_active", "正在停止原工具调用"));
            }
            data["status"] = json!("cancelled");
            data["finished"] = json!(now());
            data["retry_abandoned_by"] = json!(request_id);
            self.replace_record(&selected, call, data)?;
        }
        Ok(())
    }
}
