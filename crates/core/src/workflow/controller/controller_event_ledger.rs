//! Which events a wake-up handed to its manager, who had to move, on which revision each
//! rests, and what the turn did with them. One record per wake-up that carried events.
use crate::{
    controller_events::event_owner,
    governance::record,
    platform_facts::{one, restored},
    workflow_commits::WorkflowCommit,
    workflow_resources::version,
    *,
};

fn key(controller_id: &str, event: &Value) -> String {
    format!("{controller_id}:{}", event["id"])
}

/// The delivered page, each event with its owner and the key that makes handling it
/// a second time recognisable.
pub(crate) fn owned(events: &[Value], controller_id: &str) -> Vec<Value> {
    events
        .iter()
        .map(|event| {
            let mut event = event.clone();
            event["owner"] = json!(event_owner(&event["source"]["change"]));
            event["idempotency_key"] = json!(key(controller_id, &event));
            event
        })
        .collect()
}

fn delivery_id(client: &str) -> String {
    format!("controller-events:{client}")
}

impl Engine {
    pub(crate) fn record_event_delivery(
        &self,
        commit: &mut WorkflowCommit<'_>,
        row: &ConfigurationRecord,
        controller: &WorkflowController,
        client: &str,
        events: &[Value],
    ) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let items = events
            .iter()
            .map(|event| {
                let source = &event["source"];
                json!({"event_id":event["id"],"idempotency_key":key(&row.id, event),
                    "kind":source["change"]["kind"],"owner":event_owner(&source["change"]),
                    "instance_id":source["instance_id"],"basis_revision":source["source_revision"]})
            })
            .collect::<Vec<_>>();
        let mut delivery = record(
            "controller_event_delivery",
            row.id.clone(),
            row.scope.clone(),
            "主管收到的流程事件".into(),
            1,
            None,
            json!({"wakeup_id":client,"epoch":controller.epoch,"items":items,"outcome":null}),
            false,
        );
        delivery.id = delivery_id(client);
        commit.insert_record(&delivery)
    }

    /// Closes the record of the turn that just ended with what it did.
    pub(crate) fn settle_event_delivery(
        &self,
        commit: &mut WorkflowCommit<'_>,
        controller_id: &str,
        controller: &WorkflowController,
        turn: &Value,
    ) -> Result<()> {
        let Some(client) = turn["client_message_id"].as_str() else {
            return Ok(());
        };
        let selected = one(self.store.as_ref(), "governance", &delivery_id(client))?;
        let Some(raw) = &selected.value else {
            return Ok(());
        };
        if raw["definition_id"] != controller_id || !raw["data"]["outcome"].is_null() {
            return Ok(());
        }
        let delivery = restored(self, &selected)?;
        let calls = if controller.checkpoint["turn"]["turn_id"] == turn["id"] {
            controller.checkpoint["turn"]["calls"].clone()
        } else {
            json!([])
        };
        let acted = calls
            .as_array()
            .is_some_and(|calls| calls.iter().any(|call| call["code"].is_null()));
        let mut data = delivery.data.clone();
        data["outcome"] = json!({"status":if acted {"acted"} else if controller.wait_turn_id.as_deref() == turn["id"].as_str() {"waiting"} else {"no_action"},"turn_id":turn["id"],"calls":calls});
        commit.witness([version(&selected)])?;
        commit.replace_record(&selected, delivery, data)
    }
}
