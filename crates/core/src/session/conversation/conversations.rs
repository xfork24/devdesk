//! Bounded conversation query dispatch. Business writes have native commands.
use crate::{concurrency::ResourceKey, platform_facts::one, *};
use std::collections::BTreeMap;

pub(crate) fn controller_input_attribution_id(input_id: &str) -> String {
    format!("controller-input-attribution:{input_id}")
}

pub(crate) fn controller_input_identity_id(input_id: &str) -> String {
    format!("{}:identity", controller_input_attribution_id(input_id))
}

fn recorded_sender(value: &Value) -> Option<Value> {
    match value["kind"].as_str()? {
        "user" => Some(json!({"kind":"user"})),
        "agent" => value["name"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
            .map(|name| json!({"kind":"agent","name":name})),
        _ => None,
    }
}

impl Engine {
    pub(crate) fn conversation_query(&self, method: &str, p: &Value) -> Option<Result<Value>> {
        if method == "query.discussion_rules" {
            return Some(self.preview_rules(p));
        }
        matches!(method, "query.sessions" | "query.session").then(|| {
            let mut value = self.store.conversation_query(method, p)?;
            if method == "query.session"
                && let Some(root) = value["controller"]["data"]["root_instance_id"].as_str()
            {
                value["approval_context"] = json!(self.controller_approval_context(root)?);
            }
            if method == "query.session"
                && let Some(controller) = value["controller"]["id"].as_str().map(str::to_owned)
                && let Some(events) = value["events"].as_array_mut()
            {
                self.controller_dialogue(&controller, events)?;
            }
            Ok(value)
        })
    }

    fn controller_dialogue(&self, controller: &str, events: &mut [Value]) -> Result<()> {
        let mut agents = BTreeMap::<String, Option<String>>::new();
        let mut catalog = None;
        let project = self.store.project_id();
        for event in events.iter_mut().filter(|event| event["kind"] == "user") {
            let Some(input) = event["content"]
                .as_str()
                .and_then(|content| serde_json::from_str::<Value>(content).ok())
                .filter(|input| {
                    input["controller_id"] == controller
                        && input["renderer_version"]
                            .as_str()
                            .is_some_and(|version| version.starts_with("orchestration-task/"))
                })
            else {
                continue;
            };
            let mut messages = vec![];
            if let Some(user_messages) = input["user_messages"]
                .as_array()
                .filter(|rows| !rows.is_empty())
            {
                let refs = self.controller_message_input_refs(
                    controller,
                    event,
                    &input,
                    user_messages.len(),
                )?;
                for (index, text) in user_messages.iter().enumerate() {
                    let Some(text) = text.as_str().filter(|text| !text.trim().is_empty()) else {
                        continue;
                    };
                    let sender = recorded_sender(&input["user_message_sources"][index]);
                    let recorded =
                        if let Some(id) = refs.as_ref().and_then(|refs| refs[index].as_str()) {
                            self.controller_input_message(controller, id, text, sender.as_ref())?
                        } else {
                            None
                        };
                    messages.push(recorded.unwrap_or_else(|| json!({"text":text,"sender":sender})));
                }
            }
            // The operator's words this turn read while it ran belong to the same place.
            messages.extend(self.controller_messages_read_in_turn(controller, event)?);
            if input["recovery_reminder"].is_object() {
                messages.push(json!({
                    "text":"提醒团队主管核对待恢复步骤。",
                    "sender":{"kind":"host"}
                }));
            }
            for source in input["events"].as_array().into_iter().flatten() {
                let source_event = &source["source"];
                let change = &source_event["change"];
                let receipt = match (input["root_instance_id"].as_str(), source["id"].as_u64()) {
                    (Some(root), Some(id)) if source_event["root_instance_id"] == root => one(
                        self.store.as_ref(),
                        "controller_dialogue_event",
                        &json!([root, id]).to_string(),
                    )?
                    .value
                    .unwrap_or_default(),
                    _ => Value::Null,
                };
                if let Some(message) = self.controller_step_reply(source_event, &receipt)?
                    && !messages.contains(&message)
                {
                    messages.push(message);
                }
                for row in change["changes"].as_array().into_iter().flatten() {
                    let execution = &row["execution"];
                    let Some(session_id) = execution["session_id"].as_str() else {
                        continue;
                    };
                    let Some(turn_id) = execution["turn_id"].as_str() else {
                        continue;
                    };
                    let Some(reason) = execution["reason"]
                        .as_str()
                        .filter(|reason| !reason.trim().is_empty())
                    else {
                        continue;
                    };
                    if !matches!(
                        execution["status"].as_str(),
                        Some("waiting_input" | "awaiting_acceptance")
                    ) {
                        continue;
                    }
                    if !agents.contains_key(session_id) {
                        let session =
                            crate::platform_facts::one(self.store.as_ref(), "session", session_id)?
                                .value;
                        let agent = session
                            .as_ref()
                            .filter(|session| session["project_id"].as_str() == project.as_deref())
                            .and_then(|session| session["agent"].as_str());
                        let name = if let Some(agent) = agent {
                            if catalog.is_none() {
                                catalog = Some(self.store.configuration_snapshot()?);
                            }
                            catalog
                                .as_ref()
                                .and_then(|catalog| catalog.state.configuration(agent).ok())
                                .map(|agent| agent.name.clone())
                        } else {
                            None
                        };
                        agents.insert(session_id.into(), name);
                    }
                    if let Some(name) = agents.get(session_id).and_then(Option::as_deref)
                        && !messages.iter().any(|message| {
                            message["session_id"] == session_id
                                && message["turn_id"] == turn_id
                                && message["text"] == reason
                        })
                    {
                        messages.push(json!({"text":reason,"sender":{"kind":"agent","name":name},
                                "session_id":session_id,"turn_id":turn_id,"time":receipt["time"]}));
                    }
                }
            }
            event["controller_messages"] = json!(messages);
        }
        Ok(())
    }

    fn controller_messages_read_in_turn(
        &self,
        controller: &str,
        event: &Value,
    ) -> Result<Vec<Value>> {
        let (Some(turn), Some(since)) = (event["turn_id"].as_str(), event["time"].as_u64()) else {
            return Ok(vec![]);
        };
        let selected = one(
            self.store.as_ref(),
            "controller_user_inputs",
            &json!([controller, since]).to_string(),
        )?;
        let mut messages = vec![];
        for row in selected
            .value
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let row = self.store.restore_runtime_value(row)?;
            if row["data"]["consumed_turn_id"] == turn
                && let (Some(id), Some(text)) = (row["id"].as_str(), row["data"]["input"].as_str())
            {
                messages.extend(self.controller_input_message(controller, id, text, None)?);
            }
        }
        Ok(messages)
    }

    fn controller_message_input_refs(
        &self,
        controller: &str,
        event: &Value,
        input: &Value,
        count: usize,
    ) -> Result<Option<Vec<Value>>> {
        let (Some(epoch), Some(turn), Some(session), Some(delivery)) = (
            input["epoch"].as_u64(),
            event["turn_id"].as_str(),
            event["session_id"].as_str(),
            input["delivery_id"].as_str(),
        ) else {
            return Ok(None);
        };
        let intent = one(
            self.store.as_ref(),
            "controller_turn_input",
            &json!([controller, epoch, turn]).to_string(),
        )?;
        Ok(intent.value.and_then(|intent| {
            let command = &intent["data"]["command"];
            let payload = &command["payload"];
            if intent["definition_id"] != controller
                || command["target"] != session
                || payload["client_message_id"] != delivery
            {
                return None;
            }
            payload["controller_input_refs"]
                .as_array()
                .filter(|refs| refs.len() == count && count <= 8)
                .cloned()
        }))
    }

    fn controller_input_message(
        &self,
        controller: &str,
        id: &str,
        text: &str,
        sender: Option<&Value>,
    ) -> Result<Option<Value>> {
        let keys = [
            ResourceKey::new("governance", id),
            ResourceKey::new("governance", controller_input_attribution_id(id)),
            ResourceKey::new("governance", controller_input_identity_id(id)),
        ];
        let records = self.store.read_resources(&keys)?;
        let [input, attribution, identity] = records.as_slice() else {
            return Err(err("storage", "历史聊天来源读取不完整"));
        };
        let Some(input) = input
            .value
            .as_ref()
            .filter(|row| row["type"] == "controller_input" && row["definition_id"] == controller)
        else {
            return Ok(None);
        };
        let input = self.store.restore_runtime_value(input)?;
        if input["data"]["input"] != text {
            return Ok(None);
        }
        let attributed = attribution.value.as_ref().filter(|row| {
            row["type"] == "controller_input_attribution"
                && row["definition_id"] == id
                && row["immutable"] == true
        });
        let identity = identity.value.as_ref().filter(|row| {
            row["type"] == "controller_input_attribution"
                && row["definition_id"] == id
                && row["immutable"] == true
                && attributed.is_some_and(|prior| row["supersedes"] == prior["id"])
        });
        let source = sender.cloned().or_else(|| {
            identity
                .or(attributed)
                .and_then(|row| recorded_sender(&row["data"]["message_source"]))
                .or_else(|| recorded_sender(&input["data"]["message_source"]))
                .or_else(|| {
                    (input["data"]["actor"]["kind"] == "human").then(|| json!({"kind":"user"}))
                })
        });
        Ok(Some(
            json!({"id":format!("controller-input:{id}"),"text":text,"sender":source,"time":input["created_at"]}),
        ))
    }

    fn controller_step_reply(&self, event: &Value, receipt: &Value) -> Result<Option<Value>> {
        let (Some(command), Some(time)) = (
            receipt["human_input_command_id"].as_str(),
            receipt["submitted_at"].as_u64(),
        ) else {
            return Ok(None);
        };
        let key = format!("command-context:{}", configuration_hash(&command));
        let context = one(self.store.as_ref(), "governance", &key)?;
        let Some(context) = context.value.as_ref().filter(|row| {
            row["type"] == "command_context"
                && row["definition_id"] == command
                && row["name"] == "workflow.step.input"
                && row["data"]["context"]["actor"]["kind"] == "human"
                && row["data"]["target"] == event["instance_id"]
        }) else {
            return Ok(None);
        };
        let context = self.store.restore_runtime_value(context)?;
        let Some(request) = context["data"]["request_digest"]
            .as_str()
            .and_then(|value| serde_json::from_str::<Value>(value).ok())
            .filter(|request| {
                request[0] == "workflow.step.input" && request[1] == event["instance_id"]
            })
        else {
            return Ok(None);
        };
        let payload = &request[3];
        let Some(text) = payload["input"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
        else {
            return Ok(None);
        };
        let Some(execution) = payload["execution_id"].as_str() else {
            return Ok(None);
        };
        let matches = event["change"]["changes"]
            .as_array()
            .is_some_and(|changes| {
                changes
                    .iter()
                    .any(|row| row["execution"]["execution_id"] == execution)
            });
        Ok(matches.then(|| json!({"id":format!("workflow-step-input:{command}"),"text":text,"sender":{"kind":"user"},"time":time})))
    }
}
