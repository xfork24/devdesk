//! Delivery facts are derived from the original messages and receipt ledger.
//! A report is terminal for its sender, never authority to accept on the other side.
use super::*;

/// Per-delegation seats in this project's admitted graph. The other Host
/// neither grants nor pays for these. Per-call limits and pricing stay local.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Allocation {
    agent_steps: u32,
    tool_steps: u32,
    human_decisions: u32,
}

impl Allocation {
    pub fn validate(&self) -> Result<()> {
        require(
            [self.agent_steps, self.tool_steps, self.human_decisions]
                .into_iter()
                .all(|n| n <= 4096),
            "本方预留超出计划规模",
        )
    }
}

pub(crate) fn check_allocation(plan: &WorkflowDefinition, peer: &Value) -> Result<()> {
    let Some(value) = peer.get("local_allocation").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let cap: Allocation =
        serde_json::from_value(value.clone()).map_err(|e| err("storage", e.to_string()))?;
    let (mut agents, mut tools, mut reviews) = (0, 0, 0);
    for step in &plan.steps {
        match step.executor {
            StepExecutor::Agent { .. } => agents += 1,
            StepExecutor::Tool { .. } => tools += 1,
            StepExecutor::Control => (),
            StepExecutor::Workflow { .. } => {
                return Err(err(
                    "agent_budget_exhausted",
                    "委托需将子流程展开后按本地预留核对",
                ));
            }
        }
        reviews += u32::from(step.confirmation == ConfirmationPolicy::Human);
    }
    if agents > cap.agent_steps || tools > cap.tool_steps || reviews > cap.human_decisions {
        return Err(err(
            "agent_budget_exhausted",
            format!(
                "本方预留不足，计划需要 {agents} 个 Agent 步骤、{tools} 个工具步骤和 {reviews} 个人工决定"
            ),
        ));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Agreement {
    pub goal: String,
    pub version: u64,
    acceptance: String,
    deliverables: Vec<String>,
    allowed_effects: Vec<String>,
    pub deadline: u64,
}
impl Agreement {
    pub fn check(&self, time: u64, expires: u64, budget: &PeerBudget) -> Result<()> {
        let labels = |list: &[String]| {
            list.len() <= 16
                && list.iter().all(|v| !v.trim().is_empty() && v.len() <= 256)
                && list.iter().collect::<std::collections::BTreeSet<_>>().len() == list.len()
        };
        require(
            self.version > 0
                && self.deadline > time
                && self.deadline <= expires
                && budget.allow_delegation
                && budget.max_turns >= 2
                && budget.max_messages >= 3
                && [&self.goal, &self.acceptance]
                    .iter()
                    .all(|v| !v.trim().is_empty() && v.len() <= 2048)
                && !self.deliverables.is_empty()
                && labels(&self.deliverables)
                && labels(&self.allowed_effects),
            "委托须有明确目标、交付单元、验收条件、有效期限与执行额度",
        )
    }
}
pub(super) fn entries(row: &ConfigurationRecord, ch: &PeerChannel) -> Vec<Value> {
    use PeerAction::*;
    let data = &row.data;
    let incoming =
        |m: &PeerReceipt| ch.peers[1].host == "local" || m.recipient == ch.peers[0].session_id;
    let proof = |m: &PeerReceipt| &data[if incoming(m) { "inbox" } else { "outbox" }][&m.id];
    let delivered = |m: &PeerReceipt| {
        ch.peers[1].host == "local" || incoming(m) || proof(m)["state"] == "received"
    };
    let time = now();
    ch.messages
        .iter()
        .filter(|m| m.message.kind == Delegate)
        .map(|m| {
            let replies = || {
                ch.messages
                    .iter()
                    .filter(|r| r.message.reply_to.as_ref() == Some(&m.id))
            };
            let accept =
                replies().find(|r| r.message.kind == Accept && r.stopped.is_none() && delivered(r));
            let partial: Vec<_> = replies()
                .filter(|r| r.message.kind == Progress && r.stopped.is_none() && delivered(r))
                .map(|r| &r.id)
                .collect();
            let report =
                replies().find(|r| r.message.kind == Result && r.stopped.is_none() && delivered(r));
            let review = report.and_then(|r| proof(r)["review"]["decision"]["accepted"].as_bool());
            let status = if let Some(accepted) = review {
                if accepted { "signed" } else { "returned" }
            } else if replies().any(|r| r.message.kind == Cancel) {
                "cancelled"
            } else if replies().any(|r| r.message.kind == Reject && delivered(r)) {
                "rejected"
            } else if ch.revoked_at.is_some() {
                "revoked"
            } else if time >= ch.expires_at {
                "expired"
            } else if m.stopped.is_some() || replies().any(|r| r.stopped.is_some()) {
                "stopped"
            } else if report.is_some() {
                "delivered"
            } else if !partial.is_empty() {
                "partial"
            } else if accept.is_some() {
                "accepted"
            } else if delivered(m) {
                "offered"
            } else {
                "pending"
            };
            json!({"id":m.id,"goal":data["contract"]["goal"].as_str().unwrap_or(&m.message.text),
            "version":data["contract"]["version"].as_u64().unwrap_or(1),"deadline":ch.expires_at,
            "status":status,"acceptance_id":accept.map(|r|&r.id),"partial_ids":partial,
            "result_id":report.map(|r|&r.id),"digest":proof(m)["digest"],
            "result_digest":report.map(|r|&proof(r)["digest"]),
            "sender":m.sender,"recipient":m.recipient})
        })
        .collect()
}

/// Cross-project export is an allowlist. Text, attachments, account grants
/// and raw tool inputs never enter the comparison document.
pub(super) fn audit(
    row: &ConfigurationRecord,
    ch: &PeerChannel,
    peer: Option<&Value>,
) -> Result<Value> {
    let data = &row.data;
    let mut records = Vec::new();
    for m in &ch.messages {
        let out = &data["outbox"][&m.id];
        let incoming = &data["inbox"][&m.id];
        let proof = if incoming.is_object() { incoming } else { out };
        records.push(json!({"id":m.id,"kind":m.message.kind,"reply_to":m.message.reply_to,
            "direction":if ch.peers[1].host=="local"{"local"}else if incoming.is_object(){"incoming"}else{"outgoing"},
            "digest":proof["digest"],"sent_at":incoming["sent_at"].as_u64().unwrap_or(m.sent_at),
            "received_at":proof["at"],"turn_id":m.turn_id,"call_id":m.call_id,
            "admission":m.admitted_turn,"stopped":m.stopped,"state":proof["state"],
            "reviewed_at":proof["review"]["at"],"accepted":proof["review"]["decision"]["accepted"]}));
    }
    let mut result = json!({"channel_id":row.id,"binding":data["binding"],
        "contract_digest":data["contract"].is_object().then(||configuration_hash(&data["contract"])),
        "expires_at":ch.expires_at,"revoked_at":ch.revoked_at,"records":records});
    if let Some(other) = peer {
        crate::read_models::fields(other, &["binding", "id", "digest"])?;
        let id = text(other, "id")?;
        let digest = text(other, "digest")?;
        require(
            other["binding"] == data["binding"] && other["binding"].is_string(),
            "通信授权不匹配",
        )?;
        let item = records
            .iter()
            .find(|r| r["id"] == id)
            .ok_or_else(|| err("not_found", "缺少本端原件"))?;
        require(item["digest"] == digest, "双边摘要不一致")?;
        result["comparison"] =
            json!({"id":id,"digest_matches":true,"receipt_recorded":item["received_at"].is_u64()});
    }
    Ok(result)
}
