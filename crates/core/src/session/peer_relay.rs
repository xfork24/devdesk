//! The original 2-party channel owns both delivery and work. Its remote half
//! uses a local durable outbox, so a transport failure never schedules a retry
//! of the Agent's work or turns a send into a successful delivery.
use super::*;
use peer_transport::{Acknowledgement as Ack, Exchange, Letter, Packet, PeerLink};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Remote {
    pub peer: PeerAddress,
    #[serde(default)]
    allow_excerpts: bool,
    #[serde(default)]
    exports: Vec<Export>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Export {
    source: PeerMaterial,
    excerpt: String,
}

pub(super) fn pending(data: &Value) -> bool {
    data["withdraw"] == "pending"
        || data["outbox"]
            .as_object()
            .is_some_and(|m| m.values().any(|v| v["state"] == "pending"))
}

/// A remote result remains a report. Only its originator can record
/// whether this precise signed delivery satisfies the local criteria.
pub(super) fn review_result(
    engine: &Engine,
    row: &mut ConfigurationRecord,
    ch: &PeerChannel,
    sid: &str,
    review: &Value,
    command: &str,
) -> Result<()> {
    crate::read_models::fields(review, &["message_id", "digest", "accepted", "reason"])?;
    ch.authorized(now())?;
    let id = text(review, "message_id")?;
    if review["accepted"] == true {
        let entry = ch
            .messages
            .iter()
            .find(|m| m.id == id && m.message.kind == PeerAction::Result && m.recipient == sid)
            .ok_or_else(|| err("invalid_params", "未找到该会话收到的交付"))?;
        engine.require_remote_sender(row, ch, entry)?;
    }
    let operator = row.data["operator"].clone();
    let proof = &mut row.data["inbox"][&id];
    require(
        (ch.peers[1].host == "local" || ch.peers[0].session_id == sid)
            && proof["digest"].is_string()
            && proof["digest"] == review["digest"]
            && proof["review"].is_null()
            && review["accepted"].is_boolean()
            && text(review, "reason").is_ok()
            && ch.messages.iter().any(|m| {
                m.id == id
                    && m.message.kind == PeerAction::Result
                    && m.recipient == sid
                    && m.stopped.is_none()
                    && ch.messages.iter().any(|original| {
                        Some(&original.id) == m.message.reply_to.as_ref()
                            && original.sender == sid
                            && original.message.kind == PeerAction::Delegate
                            && original.stopped.is_none()
                    })
            }),
        "请核验本会话尚未签收的原委托结果和确切摘要",
    )?;
    proof["review"] =
        json!({"decision":review,"at":now(),"command_id":command,"operator":operator});
    Ok(())
}

fn approved_text(body: &str) -> bool {
    !body.trim().is_empty() && body.len() <= 2048 && !body.contains(['/', '\\', '\0'])
}

fn packet(
    row: &ConfigurationRecord,
    ch: &PeerChannel,
    id: &str,
    digest: &str,
    operation: Exchange,
) -> Result<Packet> {
    let dst = &ch.peers[1];
    Ok(Packet {
        project_id: dst.project_id.clone(),
        session_id: dst.session_id.clone(),
        binding: text(&row.data, "binding")?,
        id: id.into(),
        digest: digest.into(),
        operation,
    })
}

impl Engine {
    fn link(&self, ch: &PeerChannel) -> Result<Arc<PeerLink>> {
        if ch.peers[1].host.starts_with("project/") {
            let target = &ch.peers[1].project_id;
            let project = self
                .store
                .project_id()
                .ok_or_else(|| err("invalid_scope", "缺少本地项目"))?;
            require(
                ch.peers[0].project_id == project
                    && ch.peers[1].host == format!("project/{target}")
                    && *target != project,
                "本机通信项目不一致",
            )?;
            let routes = self
                .extension_service::<peer_transport::ProjectRoutes>()
                .ok_or_else(|| err("peer_disabled", "未启用本机项目通信"))?;
            return Ok((routes.0)(&project, target));
        }
        let link = match self.extension_service::<peer_transport::PeerRoutes>() {
            Some(routes) => routes.0.get(&ch.peers[1].host).cloned(),
            None => self.extension_service::<PeerLink>(),
        }
        .ok_or_else(|| err("peer_disabled", "跨 Host 通信扩展未启用"))?;
        let [local, remote] = link.0.hosts();
        require(
            !local.is_empty()
                && !remote.is_empty()
                && local != remote
                && local != "local"
                && remote != "local"
                && ch.peers[1].host == remote,
            "通信对端身份不符",
        )?;
        Ok(link)
    }

    pub(super) fn bind_remote(
        &self,
        remote: Remote,
        ch: &PeerChannel,
        data: &mut Value,
    ) -> Result<()> {
        let [here, _] = self.link(ch)?.0.hosts();
        let peer = &ch.peers[1];
        require(
            ch.peers[0].project_id != peer.project_id
                && [
                    &peer.project_id,
                    &peer.session_id,
                    &peer.agent_instance_id,
                    &peer.agent_revision_id,
                ]
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 256)
                && ch.budget.spend.is_none(),
            "远端需指定独立项目和受限角色，暂不支持跨 Host 费用池",
        )?;
        require(
            remote.exports.len() <= 3 && (remote.allow_excerpts || remote.exports.is_empty()),
            "未经授权的材料范围",
        )?;
        for offer in &remote.exports {
            require(
                approved_text(&offer.excerpt)
                    && offer.source.session_id == ch.peers[0].session_id
                    && offer.source.project_id == ch.peers[0].project_id,
                "仅可授权本会话明确引用的文字节选",
            )?;
        }
        let mut pair = ch.peers.clone();
        pair[0].host = here.clone();
        pair.sort_by(|a, b| a.host.cmp(&b.host));
        data["host"] = json!(here);
        data["binding"] = json!(configuration_hash(&(
            peer_transport::VERSION,
            pair,
            ch.expires_at,
            &ch.budget,
            remote.allow_excerpts
        )));
        if data["contract"].is_object() {
            data["binding"] = json!(configuration_hash(&(&data["binding"], &data["contract"])));
        }
        data["allow_excerpts"] = json!(remote.allow_excerpts);
        data["exports"] = json!(remote.exports);
        Ok(())
    }

    // Only correlate a local planning request with a delivered and accepted
    // delegation. The remote channel never supplies rules, credentials or rights.
    pub(crate) fn planning_peer(
        &self,
        project: &str,
        link: &Value,
        operator: Option<&Value>,
    ) -> Result<(Value, Vec<ResourceVersion>)> {
        crate::read_models::fields(link, &["session_id", "message_id", "digest"])?;
        let sid = text(link, "session_id")?;
        let id = text(link, "message_id")?;
        let (row, basis) = self.peer_record(project, &sid)?;
        let ledger = channel(&row, project)?;
        ledger.authorized(now())?;
        self.current_peer_grant(&row)?;
        require(
            (ledger.peers[1].host == "local" || ledger.peers[0].session_id == sid)
                && operator.is_none_or(|op| same_operator(&row.data["operator"], op)),
            "需要本地通信授权人选择跨端记录",
        )?;
        let local = ledger.peers[1].host == "local";
        let delivered = |entry: &PeerReceipt| {
            let proof = if entry.sender == sid {
                &row.data["outbox"][&entry.id]
            } else {
                &row.data["inbox"][&entry.id]
            };
            entry.stopped.is_none()
                && proof["digest"].is_string()
                && (entry.sender != sid || proof["state"] == "received")
        };
        let message = ledger
            .messages
            .iter()
            .find(|r| r.id == id && delivered(r))
            .ok_or_else(|| err("permission_denied", "跨端消息未确认送达"))?;
        let incoming = message.sender != sid;
        let proof = &row.data[if incoming { "inbox" } else { "outbox" }][&id];
        require(proof["digest"] == link["digest"], "交接消息摘要不匹配")?;
        let delegation = match message.message.kind {
            PeerAction::Delegate => &id,
            PeerAction::Result
                if incoming
                    && proof["review"]["decision"]["accepted"] == true
                    && proof["review"]["decision"]["digest"] == link["digest"] =>
            {
                message
                    .message
                    .reply_to
                    .as_ref()
                    .ok_or_else(|| err("invalid_params", "结果缺少原委托"))?
            }
            _ => {
                return Err(err(
                    "permission_denied",
                    "只能关联已接单的委托或本地已签收的结果",
                ));
            }
        };
        let response = |r: &PeerReceipt| r.message.reply_to.as_ref() == Some(delegation);
        let accepted = ledger
            .messages
            .iter()
            .find(|r| response(r) && r.message.kind == PeerAction::Accept && delivered(r))
            .ok_or_else(|| err("permission_denied", "缺少双方已确认的接单回执"))?;
        require(
            !ledger.messages.iter().any(|r| {
                response(r) && matches!(r.message.kind, PeerAction::Cancel | PeerAction::Reject)
            }),
            "委托已取消或拒绝",
        )?;
        if !local {
            self.require_remote_sender(&row, &ledger, if incoming { message } else { accepted })?;
        }
        self.peer_spend(&row, &ledger)?;
        let mut guards = self.peer_sources(&ledger, Some(accepted))?;
        guards.push(version(&basis));
        Ok((
            json!({"binding":row.data["binding"],"delegation_id":delegation,"acceptance_id":accepted.id,"session_id":sid,
            "message_id":id,"digest":link["digest"],"kind":message.message.kind,"contract":row.data["contract"],"local_allocation":row.data["local_allocation"]}),
            guards,
        ))
    }

    /// Re-open the original delegation, never a newer message in the same channel.
    /// These versions join the actual step, turn or tool dispatch write set.
    pub(crate) fn workflow_peer_guard(
        &self,
        root: &str,
        tool: Option<&ExternalTool>,
    ) -> Result<Vec<ResourceVersion>> {
        let proof = one(
            self.store.as_ref(),
            "governance",
            &format!("workflow-plan-admission:{root}"),
        )?;
        if proof.value.is_none() {
            return Ok(vec![]);
        }
        let row = restored(self, &proof)?;
        let prior = &row.data["request"]["rules"]["peer"];
        if prior.is_null() {
            return Ok(vec![]);
        }
        require(
            row.immutable && row.r#type == "workflow_plan_admission" && row.definition_id == root,
            "受托原始规划依据无效",
        )?;
        if let Some(tool) = tool
            && tool.effect != "read_only"
            && let Some(allowed) = prior["contract"]["allowed_effects"].as_array()
        {
            require(
                allowed.iter().any(|v| v == &tool.qualified_name),
                "委托条款未允许该工具产生外部作用",
            )?;
        }
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("invalid_scope", "委托缺少本地项目"))?;
        let reference = json!({"session_id":prior["session_id"],"message_id":prior["message_id"],"digest":prior["digest"]});
        let (current, mut guards) = self.planning_peer(&project, &reference, None)?;
        require(*prior == current, "受托工作已变更，请人工核对原委托")?;
        guards.push(version(&proof));
        Ok(guards)
    }

    fn wire_letter(
        &self,
        row: &ConfigurationRecord,
        ch: &PeerChannel,
        entry: &PeerReceipt,
    ) -> Result<Letter> {
        let exports: Vec<Export> = serde_json::from_value(row.data["exports"].clone())
            .map_err(|_| err("storage", "材料授权不可用"))?;
        let mut excerpts = vec![];
        for source in &entry.message.materials {
            let offer = exports
                .iter()
                .find(|e| e.source == *source)
                .ok_or_else(|| err("permission_denied", "材料未获跨端传输授权"))?;
            let turn = restored_turn(self, &source.turn_id)?;
            require(
                turn["input"]
                    .as_str()
                    .is_some_and(|body| body.contains(&offer.excerpt)),
                "授权节选与原始输入不符",
            )?;
            excerpts.push(offer.excerpt.clone());
        }
        require(
            approved_text(&entry.message.text) && approved_text(&entry.message.message_id),
            "跨端消息只允许简短文字，不传路径",
        )?;
        let origin = ch
            .messages
            .iter()
            .find(|m| m.admitted_turn.as_ref() == Some(&entry.turn_id))
            .map(|m| m.id.clone());
        Ok(Letter {
            message: entry.message.clone(),
            turn_id: entry.turn_id.clone(),
            call_id: entry.call_id.clone(),
            sent_at: entry.sent_at,
            origin,
            excerpts,
        })
    }

    pub(super) fn enqueue_remote(
        &self,
        row: &mut ConfigurationRecord,
        ch: &PeerChannel,
    ) -> Result<()> {
        let link = self.link(ch)?;
        require(row.data["host"] == link.0.hosts()[0], "本端身份已变化")?;
        let entry = ch
            .messages
            .last()
            .ok_or_else(|| err("storage", "缺少待发消息"))?;
        let letter = self.wire_letter(row, ch, entry)?;
        let bytes = letter.excerpts.iter().map(String::len).sum::<usize>();
        check_budget(row, ch, bytes)?;
        row.data["outbox"][&entry.id] =
            json!({"digest":configuration_hash(&letter),"state":"pending","bytes":bytes});
        Ok(())
    }

    fn remote_commit(
        &self,
        mut row: ConfigurationRecord,
        basis: &ResourceSnapshot,
        ch: &PeerChannel,
        guards: Vec<ResourceVersion>,
    ) -> Result<()> {
        save(&mut row, ch);
        let fingerprint = configuration_hash(&row.data);
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("peer-sync:{}:{fingerprint}", basis.revision),
            fingerprint,
            read_set: ReadSet::new(guards)?.merge([version(basis)])?,
            changes: vec![change(&row)],
            result: json!({"id":row.id}),
            time: now() as i64,
        })?;
        Ok(())
    }

    /// Only the mounted Host transport invokes this, after authenticating the
    /// sender. A message can only address an already pinned local discussion.
    pub fn receive_peer_packet(&self, source: &str, request: Packet) -> Result<Ack> {
        let project = &request.project_id;
        require(
            self.store.project_id().as_ref() == Some(project),
            "通信目标项目不匹配",
        )?;
        let (mut row, basis) = self.peer_record(project, &request.session_id)?;
        let mut ch = channel(&row, project)?;
        let [here, remote] = self.link(&ch)?.0.hosts();
        require(
            source == remote
                && row.data["host"] == here
                && row.data["binding"] == request.binding
                && ch.peers[0].session_id == request.session_id,
            "通信端点或授权不一致",
        )?;
        if matches!(request.operation, Exchange::Revoke) {
            if ch.revoked_at.is_none() {
                ch.revoked_at = Some(now());
                ch.stop_pending("remote_revoked");
                row.data["revoked_by_host"] = json!(source);
                self.remote_commit(row, &basis, &ch, vec![])?;
            }
            return Ok(Ack::Revoked);
        }
        let received = &row.data["inbox"][&request.id];
        if !matches!(request.operation, Exchange::Authorize) && !received.is_null() {
            require(
                received["digest"] == request.digest,
                "同一消息标识对应不同载荷",
            )?;
            if let Exchange::Deliver(letter) = &request.operation {
                require(
                    configuration_hash(letter) == request.digest,
                    "重复投递摘要不符",
                )?;
            }
            return Ok(Ack::Received(
                received["at"]
                    .as_u64()
                    .ok_or_else(|| err("storage", "收件回执不完整"))?,
            ));
        }
        ch.authorized(now())?;
        self.current_peer_grant(&row)?;
        let (local, session, input) = self.peer_session(project, &request.session_id)?;
        require(endpoint(&local, project)? == ch.peers[0], "通信角色已变化")?;
        let letter = match request.operation {
            Exchange::Lookup => return Ok(Ack::Missing),
            Exchange::Authorize => {
                let original = ch
                    .messages
                    .iter()
                    .find(|m| {
                        m.id == request.id
                            && m.sender == ch.peers[0].session_id
                            && m.stopped.is_none()
                    })
                    .ok_or_else(|| err("permission_denied", "原始消息已撤回"))?;
                require(
                    row.data["outbox"][&request.id]["digest"] == request.digest,
                    "跨端原件不符",
                )?;
                require(
                    !ch.messages.iter().any(|m| {
                        m.message.kind == PeerAction::Cancel
                            && (m.message.reply_to.as_ref() == Some(&original.id)
                                || (original.message.reply_to.is_some()
                                    && m.message.reply_to == original.message.reply_to))
                    }),
                    "委托已取消",
                )?;
                if original.message.kind == PeerAction::Suggestion {
                    require(!learning::withdrawn(&ch, &request.id), "原建议已撤回")?;
                }
                self.peer_sources(&ch, Some(original))?;
                self.peer_spend(&row, &ch)?;
                return Ok(Ack::Authorized);
            }
            Exchange::Deliver(v) => v,
            Exchange::Revoke => unreachable!(),
        };
        let sender = &ch.peers[1];
        require(
            configuration_hash(&letter) == request.digest
                && configuration_hash(&(&sender.session_id, &letter.message.message_id))
                    == request.id
                && !letter.turn_id.is_empty()
                && !letter.call_id.is_empty()
                && letter.sent_at < ch.expires_at
                && approved_text(&letter.message.text)
                && approved_text(&letter.message.message_id)
                && (letter.excerpts.is_empty() || row.data["allow_excerpts"] == true)
                && letter.excerpts.len() == letter.message.materials.len()
                && letter.excerpts.iter().all(|s| approved_text(s))
                && letter.message.materials.iter().all(|m| {
                    m.project_id == sender.project_id && m.session_id == sender.session_id
                }),
            "跨端消息来源、摘要或材料不符",
        )?;
        // Attested admission of an earlier, locally known item is the only
        // allowed source of a remote answer or delegation result.
        if let Some(id) = &letter.origin {
            let parent = ch
                .messages
                .iter_mut()
                .find(|m| {
                    m.id == *id
                        && m.stopped.is_none()
                        && (m.queued_for.as_ref() == Some(&sender.session_id)
                            || m.admitted_turn.as_ref() == Some(&letter.turn_id))
                })
                .ok_or_else(|| err("permission_denied", "远端轮次未关联已投递请求"))?;
            parent.queued_for = None;
            parent.admitted_turn = Some(letter.turn_id.clone());
        } else {
            require(
                matches!(
                    letter.message.kind,
                    PeerAction::Question
                        | PeerAction::Suggestion
                        | PeerAction::Delegate
                        | PeerAction::Cancel
                ),
                "答复缺少受理依据",
            )?;
        }
        let sender = sender.session_id.clone();
        let stamp = now();
        ch.append(
            &sender,
            &letter.turn_id,
            &letter.call_id,
            letter.message,
            stamp,
        )?;
        let bytes = letter.excerpts.iter().map(String::len).sum::<usize>();
        check_budget(&row, &ch, bytes)?;
        let mut guards = self.peer_sources(&ch, ch.messages.last())?;
        guards.extend([version(&session), version(&input)]);
        row.data["inbox"][&request.id] = json!({"digest":request.digest,"at":stamp,"sent_at":letter.sent_at,"bytes":bytes,"excerpts":letter.excerpts});
        self.remote_commit(row, &basis, &ch, guards)?;
        Ok(Ack::Received(stamp))
    }
}

fn restored_turn(e: &Engine, tid: &str) -> Result<Value> {
    let source = one(e.store.as_ref(), "turn", tid)?;
    e.store
        .restore_runtime_value(&source.value.ok_or_else(|| err("not_found", "原件缺失"))?)
}
fn check_budget(row: &ConfigurationRecord, ch: &PeerChannel, bytes: usize) -> Result<()> {
    if ch
        .messages
        .last()
        .is_some_and(|m| m.message.kind == PeerAction::Cancel && bytes == 0)
    {
        return Ok(());
    }
    let used = ["inbox", "outbox"]
        .into_iter()
        .filter_map(|k| row.data[k].as_object())
        .flat_map(|m| m.values())
        .filter_map(|v| v["bytes"].as_u64())
        .sum::<u64>() as usize;
    require(
        bytes
            + used
            + ch.messages
                .iter()
                .map(|m| json!(m.message).to_string().len())
                .sum::<usize>()
            <= ch.budget.max_bytes,
        "消息与材料超过跨端额度",
    )
}

impl Engine {
    pub(super) fn require_remote_sender(
        &self,
        row: &ConfigurationRecord,
        ch: &PeerChannel,
        entry: &PeerReceipt,
    ) -> Result<()> {
        if ch.peers[1].host == "local" {
            return Ok(());
        }
        let id =
            if entry.message.kind == PeerAction::Accept && entry.sender == ch.peers[0].session_id {
                entry
                    .message
                    .reply_to
                    .as_ref()
                    .ok_or_else(|| err("storage", "接单缺少委托"))?
            } else {
                &entry.id
            };
        let digest = text(&row.data["inbox"][id], "digest")?;
        let link = self.link(ch)?;
        require(row.data["host"] == link.0.hosts()[0], "通信身份已变化")?;
        match link
            .0
            .exchange(&packet(row, ch, id, &digest, Exchange::Authorize)?)
        {
            Ok(Ack::Authorized) => Ok(()),
            Err(_) => Err(err("session_busy", "对端尚未证实授权")),
            _ => Err(err("permission_denied", "对端已撤销材料或本次委托")),
        }
    }

    pub(super) fn flush_remote(
        &self,
        mut row: ConfigurationRecord,
        basis: &ResourceSnapshot,
        mut ch: PeerChannel,
    ) -> Result<()> {
        let key = format!("peer-retry:{}", row.id);
        if self
            .runtime_cursor_get(&key)?
            .and_then(|v| v.parse::<u64>().ok())
            .is_some_and(|v| v > now())
        {
            return Err(err("session_busy", "等待对端核对"));
        }
        let withdraw = row.data["withdraw"] == "pending";
        let mut guards = vec![];
        let mut attempt = || -> Result<(Id, Ack)> {
            let link = self.link(&ch)?;
            require(row.data["host"] == link.0.hosts()[0], "本端通信身份已变化")?;
            if withdraw {
                return Ok((
                    String::new(),
                    link.0
                        .exchange(&packet(&row, &ch, "", "", Exchange::Revoke)?)?,
                ));
            }
            let entry = ch
                .messages
                .iter()
                .find(|m| row.data["outbox"][&m.id]["state"] == "pending")
                .ok_or_else(|| err("storage", "发件意图缺失"))?;
            let id = &entry.id;
            let digest = text(&row.data["outbox"][id], "digest")?;
            let mut probe = packet(&row, &ch, id, &digest, Exchange::Lookup)?;
            let mut ack = link.0.exchange(&probe)?;
            if ack == Ack::Missing {
                if ch.authorized(now()).is_err() || entry.stopped.is_some() {
                    return Ok((id.clone(), Ack::Rejected("withdrawn".into())));
                }
                if let Err(e) = self.current_peer_grant(&row) {
                    if e.code == "session_busy" {
                        return Err(e);
                    }
                    return Ok((id.clone(), Ack::Rejected("assignment_withdrawn".into())));
                }
                // No database transaction spans I/O. Recheck source material and
                // the local channel revision after reconciling a lost receipt.
                let sources = match self.peer_sources(&ch, Some(entry)) {
                    Ok(s) => s,
                    Err(e)
                        if matches!(
                            e.code.as_str(),
                            "storage" | "storage_busy" | "revision_conflict"
                        ) =>
                    {
                        return Err(e);
                    }
                    Err(e) => return Ok((id.clone(), Ack::Rejected(e.code))),
                };
                let letter = self.wire_letter(&row, &ch, entry)?;
                require(configuration_hash(&letter) == digest, "待投递消息已变化")?;
                if one(self.store.as_ref(), "governance", &row.id)?.revision != basis.revision {
                    return Err(err("revision_conflict", "通信状态已变化"));
                }
                probe.operation = Exchange::Deliver(Box::new(letter));
                ack = link.0.exchange(&probe)?;
                guards = sources;
            }
            Ok((id.clone(), ack))
        };
        match attempt() {
            Ok((_, Ack::Revoked)) if withdraw => row.data["withdraw"] = json!("confirmed"),
            Ok((id, Ack::Received(at))) if !withdraw => {
                let intent = &mut row.data["outbox"][&id];
                intent["state"] = json!("received");
                intent["at"] = json!(at);
            }
            Ok((id, Ack::Rejected(code))) if !withdraw => {
                let intent = &mut row.data["outbox"][&id];
                intent["state"] = json!("rejected");
                intent["reason"] = json!(code);
                if let Some(stopped) = ch.messages.iter_mut().find(|m| m.id == id) {
                    stopped.queued_for = None;
                    stopped.stopped = Some(code);
                }
            }
            fail => {
                self.runtime_cursor_set(&key, (now() + 1000).to_string())?;
                let code = fail.err().map_or_else(|| "peer_unknown".into(), |e| e.code);
                let time = now();
                let first = row.data["reconciliation"]["since"].as_u64().unwrap_or(time);
                let deadline = ch.expires_at.min(first.saturating_add(60_000));
                let action = if withdraw { "revoke" } else { "lookup" };
                let reconciliation = json!({"since":first,"action":action,"deadline":deadline,
                    "requires_escalation":time>=deadline,"owner":row.data["operator"]["subject_id"],
                    "message_id":if withdraw{None}else{ch.messages.iter().find(|m|row.data["outbox"][&m.id]["state"]=="pending").map(|m|&m.id)}});
                if row.data["unconfirmed"] != code || row.data["reconciliation"] != reconciliation {
                    row.data["unconfirmed"] = json!(code);
                    row.data["reconciliation"] = reconciliation;
                    self.remote_commit(row, basis, &ch, vec![])?;
                }
                return Err(err("session_busy", "等待对端核对"));
            }
        }
        self.runtime_cursor_remove(&key)?;
        row.data["unconfirmed"] = Value::Null;
        if let Some(mut receipt) = row.data.as_object_mut().unwrap().remove("reconciliation") {
            receipt["resolved_at"] = json!(now());
            row.data["last_reconciliation"] = receipt;
        }
        self.remote_commit(row, basis, &ch, guards)
    }
}
