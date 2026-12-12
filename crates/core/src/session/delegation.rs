//! Delivery facts are derived from the original messages and receipt ledger.
//! A report is terminal for its sender, never authority to accept on the other side.
use super::*;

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
