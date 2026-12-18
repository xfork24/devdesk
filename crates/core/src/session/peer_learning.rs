//! Only an explicit local approval can share a bounded improvement summary.
//! Peer mail never carries an executable candidate, a test case or a grant.
use super::*;
use crate::read_models::fields;

const PREFIX: &str = "learning.v1:";

fn decode(m: &PeerReceipt) -> Option<Value> {
    if m.message.kind != PeerAction::Suggestion
        || m.turn_id != m.call_id
        || !m.turn_id.starts_with("command-context:")
        || !m.message.materials.is_empty()
        || m.stopped.is_some()
    {
        return None;
    }
    serde_json::from_str(m.message.text.strip_prefix(PREFIX)?).ok()
}

pub(super) fn entries(row: &ConfigurationRecord, ch: &PeerChannel) -> Vec<Value> {
    ch.messages
        .iter()
        .filter_map(|m| {
            let value = decode(m)?;
            let inbound = m.recipient == ch.peers[0].session_id;
            let proof = &row.data[if inbound { "inbox" } else { "outbox" }][&m.id];
            Some(
                json!({"id":m.id,"incoming":inbound,"digest":proof["digest"],"record":value,
            "delivery":if inbound{json!("received")}else{proof["state"].clone()}}),
            )
        })
        .collect()
}

pub(super) fn withdrawn(ch: &PeerChannel, id: &str) -> bool {
    ch.messages
        .iter()
        .filter_map(decode)
        .any(|r| r["action"] == "withdraw" && r["offer_id"] == id)
}

fn summary(item: &Value, key: &str) -> Result<String> {
    let value = text(item, key)?;
    require(
        value.len() <= 320
            && !value
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\' | '"')),
        "仅允许明确批准的简短文字摘要",
    )?;
    Ok(value)
}

fn offer(
    row: &ConfigurationRecord,
    ch: &PeerChannel,
    id: &str,
    incoming: bool,
    digest: &Value,
) -> Result<Value> {
    let original = ch
        .messages
        .iter()
        .find(|m| m.id == id && (m.recipient == ch.peers[0].session_id) == incoming)
        .and_then(decode)
        .ok_or_else(|| err("not_found", "找不到指定方向的原始建议"))?;
    let proof = &row.data[if incoming { "inbox" } else { "outbox" }][id];
    require(
        original["action"] == "offer" && digest.is_string() && proof["digest"] == *digest,
        "改进建议摘要不符",
    )?;
    fields(
        &original,
        &[
            "action",
            "result_id",
            "result_digest",
            "issue",
            "obligation",
            "difference",
            "scope",
        ],
    )?;
    for key in ["issue", "obligation", "difference", "scope"] {
        summary(&original, key)?;
    }
    if incoming {
        let result = text(&original, "result_id")?;
        require(
            row.data["outbox"][&result]["state"] == "received"
                && row.data["outbox"][&result]["digest"] == original["result_digest"]
                && ch.messages.iter().any(|m| {
                    m.id == result && m.message.kind == PeerAction::Result && m.stopped.is_none()
                }),
            "建议未关联本项目已交付的原始结果",
        )?;
    }
    Ok(original)
}

impl Engine {
    pub(super) fn share_learning(
        &self,
        row: &mut ConfigurationRecord,
        ch: &mut PeerChannel,
        sid: &str,
        command: &Command,
    ) -> Result<Vec<ResourceVersion>> {
        ch.authorized(now())?;
        require(
            ch.peers[1].host != "local" && ch.peers[0].session_id == sid,
            "改进共享需要两个独立项目",
        )?;
        fields(&command.payload, &["learning"])?;
        let body = &command.payload["learning"];
        let action = text(body, "action")?;
        let mut guards = self.peer_sources(ch, None)?;
        let event = if action == "offer" {
            fields(
                body,
                &[
                    "action",
                    "result_id",
                    "result_digest",
                    "issue",
                    "obligation",
                    "difference",
                    "scope",
                ],
            )?;
            let id = text(body, "result_id")?;
            let proof = &row.data["inbox"][&id];
            require(
                proof["review"]["decision"]["accepted"] == true
                    && proof["digest"] == body["result_digest"],
                "只可分享已签收原件的改进建议",
            )?;
            for key in ["issue", "obligation", "difference", "scope"] {
                summary(body, key)?;
            }
            body.clone()
        } else {
            let id = text(body, "offer_id")?;
            let digest = &body["digest"];
            offer(row, ch, &id, action != "withdraw", digest)?;
            let prior = || {
                ch.messages
                    .iter()
                    .filter_map(decode)
                    .filter(|v| v["offer_id"] == id)
            };
            let mut event = json!({"action":action,"offer_id":id,"digest":digest});
            if action == "feedback" {
                fields(body, &["action", "offer_id", "digest", "request_id"])?;
                let request = text(body, "request_id")?;
                let project = &ch.peers[0].project_id;
                let current = one(self.store.as_ref(), "governance", &request)?;
                let observed =
                    self.query_workflow_improvement(&json!({"project_id":project,"id":request}))?;
                let data = &observed["data"];
                let source = &data["policy"]["delegation"]["peer_suggestion"];
                require(
                    current.revision == observed["revision"]
                        && source["link"]["message_id"] == id
                        && source["link"]["digest"] == *digest
                        && source["binding"] == row.data["binding"]
                        && (data["use_receipt"].is_object()
                            || observed["rollback"].is_object()
                            || data["outcome"] == "rejected"),
                    "反馈需要实际使用、拒绝或回退的本地依据",
                )?;
                guards.push(version(&current));
                event["outcome"] = if observed["rollback"].is_object() {
                    json!("rolled_back")
                } else {
                    data["outcome"].clone()
                };
                event["evidence_digest"] = json!(configuration_hash(&(
                    &data["use_receipt"],
                    &data["evaluation_report"],
                    &observed["rollback"]
                )));
                require(!prior().any(|v| v == event), "该结果已反馈")?;
            } else {
                fields(body, &["action", "offer_id", "digest", "reason"])?;
                require(
                    matches!(
                        action.as_str(),
                        "withdraw" | "reject" | "clarify" | "evaluate"
                    ) && !withdrawn(ch, &id)
                        && (action == "withdraw"
                            || !prior().any(|v| {
                                matches!(v["action"].as_str(), Some("reject" | "evaluate"))
                            })),
                    "原建议已撤回或已处置",
                )?;
                event["reason"] = json!(summary(body, "reason")?);
            }
            event
        };
        // Operator-origin mail references the immutable command_context rather
        // than inventing a model turn, tool execution, or billable activity.
        let digest = configuration_hash(&command.command_id);
        let context = format!("command-context:{digest}");
        let message = PeerMessage {
            message_id: format!("learning-{digest}"),
            kind: PeerAction::Suggestion,
            text: format!("{PREFIX}{event}"),
            materials: vec![],
            reply_to: None,
        };
        ch.append(sid, &context, &context, message, now())?;
        self.enqueue_remote(row, ch)?;
        Ok(guards)
    }

    pub(crate) fn peer_suggestion(
        &self,
        project: &str,
        link: &Value,
    ) -> Result<(Value, Vec<ResourceVersion>)> {
        fields(link, &["session_id", "message_id", "digest"])?;
        let sid = text(link, "session_id")?;
        let id = text(link, "message_id")?;
        let (row, basis) = self.peer_record(project, &sid)?;
        let ch = channel(&row, project)?;
        ch.authorized(now())?;
        self.current_peer_grant(&row)?;
        require(
            ch.peers[1].host != "local" && ch.peers[0].session_id == sid && !withdrawn(&ch, &id),
            "跨项目建议已撤回或不属于本项目",
        )?;
        let item = offer(&row, &ch, &id, true, &link["digest"])?;
        let decision = ch
            .messages
            .iter()
            .find(|m| {
                m.sender == sid
                    && decode(m).is_some_and(|v| {
                        v["offer_id"] == id
                            && v["action"] == "evaluate"
                            && v["digest"] == link["digest"]
                    })
            })
            .ok_or_else(|| err("permission_denied", "接收方未选择独立评价"))?;
        let message = ch
            .messages
            .iter()
            .find(|m| m.id == id)
            .ok_or_else(|| err("storage", "建议原件缺失"))?;
        self.require_remote_sender(&row, &ch, message)?;
        let mut guards = self.peer_sources(&ch, Some(message))?;
        guards.push(version(&basis));
        // Model regeneration can replace the installed package before the
        // selected project configuration changes. Pin both authorities.
        let revision = self
            .domain_reader
            .as_ref()
            .map(|reader| reader.project_package_revision(project))
            .transpose()?
            .flatten();
        Ok((
            json!({"link":link,"binding":row.data["binding"],"offer":item,"decision":decision.id,
            "target_package":revision,
            "source_project":ch.peers[1].project_id}),
            guards,
        ))
    }
}
