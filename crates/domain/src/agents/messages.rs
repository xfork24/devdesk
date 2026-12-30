//! Bounded, bilateral discussions. Acknowledging a letter, accepting a
//! delegation and finishing the admitted work are three different facts.
use crate::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerAddress {
    pub host: Id,
    pub project_id: Id,
    pub session_id: Id,
    pub agent_instance_id: Id,
    pub agent_revision_id: Id,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerAction {
    Question,
    Answer,
    Suggestion,
    Delegate,
    Accept,
    Reject,
    Progress,
    Result,
    Cancel,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerMaterial {
    pub project_id: Id,
    pub session_id: Id,
    pub turn_id: Id,
    pub input_digest: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerMessage {
    pub message_id: Id,
    pub kind: PeerAction,
    pub text: String,
    pub reply_to: Option<Id>,
    #[serde(default)]
    pub materials: Vec<PeerMaterial>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PeerReceipt {
    pub id: Id,
    pub sender: Id,
    pub recipient: Id,
    pub turn_id: Id,
    pub call_id: Id,
    pub sent_at: u64,
    pub message: PeerMessage,
    // The peer's inbox is committed with the send. Only messages requiring a
    // model turn occupy the local delivery queue.
    pub queued_for: Option<Id>,
    pub admitted_turn: Option<Id>,
    pub admitted_at: Option<u64>,
    pub stopped: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerBudget {
    pub max_messages: usize,
    pub max_turns: usize,
    pub max_bytes: usize,
    pub allow_delegation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend: Option<PeerSpend>,
}
/// Optional conservative admission cap on the two sessions together. Unpriced
/// providers can instead be limited by the mandatory automatic-turn budget.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerSpend {
    pub currency: String,
    pub max_micros: u64,
}
impl PeerBudget {
    pub fn validate(&self) -> Result<()> {
        require(
            self.max_messages >= 2
                && self.max_turns <= self.max_messages
                && self.spend.as_ref().is_none_or(|s| {
                    s.currency.len() == 3
                        && s.currency.bytes().all(|c| c.is_ascii_uppercase())
                        && s.max_micros > 0
                })
                && self.max_bytes >= 1,
            "通信额度无效",
        )
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleReference {
    pub session_id: Id,
    pub digest: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct PeerChannel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<RuleReference>,
    pub peers: [PeerAddress; 2],
    pub expires_at: u64,
    pub budget: PeerBudget,
    pub revoked_at: Option<u64>,
    pub messages: Vec<PeerReceipt>,
}

impl PeerChannel {
    pub fn authorized(&self, now: u64) -> Result<()> {
        if self.revoked_at.is_some() || now >= self.expires_at {
            return Err(err("permission_denied", "通信授权已过期或撤销"));
        }
        Ok(())
    }
    pub fn peer(&self, sender: &str) -> Result<&PeerAddress> {
        match &self.peers {
            [a, b] if a.session_id == sender => Ok(b),
            [a, b] if b.session_id == sender => Ok(a),
            _ => Err(err("permission_denied", "当前会话不属于此通信范围")),
        }
    }
    pub fn waiting(&self) -> bool {
        self.messages.iter().any(|m| m.queued_for.is_some())
    }
    pub fn stop_pending(&mut self, reason: &str) {
        for m in &mut self.messages {
            if m.queued_for.take().is_some() {
                m.stopped = Some(reason.to_owned())
            }
        }
    }
    fn responses<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a PeerReceipt> {
        self.messages
            .iter()
            .filter(move |r| r.message.reply_to.as_deref() == Some(id))
    }
    pub fn append(
        &mut self,
        sender: &str,
        turn: &str,
        call: &str,
        message: PeerMessage,
        now: u64,
    ) -> Result<Id> {
        use PeerAction::*;
        self.authorized(now)?;
        let recipient = self.peer(sender)?.session_id.clone();
        let id = configuration_hash(&(sender, &message.message_id));
        require(
            !message.message_id.trim().is_empty()
                && !message.text.trim().is_empty()
                && !self.messages.iter().any(|r| r.id == id),
            "消息 ID 或正文不合法",
        )?;
        // An automatic turn receives only the response rights of the item
        // admitted to it. Plain text cannot authorize a new task or a relay.
        if let Some(origin) = self
            .messages
            .iter()
            .find(|r| r.admitted_turn.as_deref() == Some(turn))
        {
            let reply = message.reply_to.as_ref();
            require(
                origin.stopped.is_none()
                    && match origin.message.kind {
                        Question => message.kind == Answer && reply == Some(&origin.id),
                        Delegate => {
                            matches!(message.kind, Accept | Reject) && reply == Some(&origin.id)
                        }
                        Accept => {
                            matches!(message.kind, Progress | Result)
                                && reply == origin.message.reply_to.as_ref()
                        }
                        _ => false,
                    },
                format!(
                    "通信轮次仅可答复其获准处理的原消息，reply_to 填 {}",
                    if origin.message.kind == Accept {
                        origin.message.reply_to.as_ref().unwrap_or(&origin.id)
                    } else {
                        &origin.id
                    }
                ),
            )?;
        }
        let used: usize = self
            .messages
            .iter()
            .map(|m| &m.message)
            .chain([&message])
            .map(|m| serde_json::json!(m).to_string().len())
            .sum();
        // One outstanding delegation can always be stopped, even at the budget boundary.
        require(
            (message.kind == Cancel && message.materials.is_empty())
                || (self.messages.len() < self.budget.max_messages
                    && used <= self.budget.max_bytes),
            "通信额度已用完",
        )?;
        if matches!(message.kind, Question | Delegate | Accept) {
            require(
                self.messages
                    .iter()
                    .filter(|m| m.queued_for.is_some() || m.admitted_turn.is_some())
                    .count()
                    < self.budget.max_turns,
                "自动讨论轮次预算已用完",
            )?;
        }
        let queued_for = match message.kind {
            Question | Suggestion | Delegate => {
                require(message.reply_to.is_none(), "新话题不能伪造回复目标")?;
                if message.kind == Delegate {
                    require(self.budget.allow_delegation, "当前范围没有委托授权")?;
                    require(
                        !self.messages.iter().any(|m| {
                            m.message.kind == Delegate
                                && m.stopped.is_none()
                                && !self.responses(&m.id).any(|r| {
                                    r.stopped.is_some()
                                        || matches!(r.message.kind, Reject | Result | Cancel)
                                })
                        }),
                        "已有待处理委托，不允许循环委托",
                    )?;
                }
                (message.kind != Suggestion).then_some(recipient.clone())
            }
            _ => {
                let reference = message
                    .reply_to
                    .as_deref()
                    .ok_or_else(|| err("invalid_params", "缺少原消息引用"))?;
                let target = self
                    .messages
                    .iter()
                    .find(|m| m.id == reference)
                    .ok_or_else(|| err("not_found", "找不到对应消息"))?;
                let is_delegate = target.message.kind == Delegate;
                let accepted = self.responses(reference).find(|r| r.message.kind == Accept);
                let terminal = self
                    .responses(reference)
                    .any(|r| matches!(r.message.kind, Reject | Result | Cancel | Answer));
                require(!terminal && target.stopped.is_none(), "原请求已结束")?;
                let permitted = match message.kind {
                    Answer => target.message.kind == Question && target.recipient == sender,
                    Cancel => is_delegate && target.sender == sender,
                    Accept | Reject => {
                        is_delegate && target.recipient == sender && accepted.is_none()
                    }
                    Progress | Result => {
                        is_delegate
                            && target.recipient == sender
                            && accepted.is_some_and(|r| r.admitted_turn.as_deref() == Some(turn))
                    }
                    _ => false,
                };
                require(permitted, "无权响应此消息或工作尚未正式接纳")?;
                if message.kind == Cancel {
                    for pending in self.messages.iter_mut().filter(|r| {
                        r.id == reference || r.message.reply_to.as_deref() == Some(reference)
                    }) {
                        if pending.queued_for.take().is_some() || pending.admitted_turn.is_some() {
                            pending.stopped = Some("cancelled".into())
                        }
                    }
                } else if matches!(message.kind, Answer | Accept | Reject)
                    && let Some(row) = self.messages.iter_mut().find(|r| r.id == reference)
                {
                    row.queued_for = None;
                }
                (message.kind == Accept).then(|| sender.to_owned())
            }
        };
        self.messages.push(PeerReceipt {
            id: id.clone(),
            sender: sender.to_owned(),
            recipient,
            turn_id: turn.to_owned(),
            call_id: call.to_owned(),
            sent_at: now,
            message,
            queued_for,
            admitted_turn: None,
            admitted_at: None,
            stopped: None,
        });
        Ok(id)
    }
}
