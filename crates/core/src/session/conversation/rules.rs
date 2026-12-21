//! Business rules come only from a completed analyst reply. A confirmation
//! names the digest the operator saw, never a client-supplied document.
use crate::{
    concurrency::*, governance::record, platform_facts::one, workflow_resources::version, *,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    goal: String,
    questions: Vec<String>,
    rules: Vec<Rule>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    id: Id,
    object: Id,
    role: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role_ref: Option<Id>,
    from: Id,
    to: Id,
    needs: Vec<Id>,
    permission: String,
    decision_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reviewers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    minimum_approvals: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    escalation: Option<String>,
    delivery: Id,
    accept: String,
    reject: String,
    exception: String,
    positive: String,
    negative: String,
    source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    material: Option<Material>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    within_minutes: Option<u32>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Material {
    version: String,
    owner: String,
    scope: String,
    expires_at: Option<u64>,
}

impl Rule {
    fn matches_role(&self, reference: &str, rules: &Value) -> bool {
        self.role_ref.as_ref().map_or_else(
            || {
                parse_source_reference(reference).is_ok_and(|(id, _)| id == self.role)
                    || rules["domain_id"]
                        .as_str()
                        .zip(rules["domain_revision"].as_u64())
                        .is_some_and(|(domain, revision)| {
                            reference == format!("{domain}.role.{}:{revision}", self.role)
                        })
            },
            |required| required == reference,
        )
    }
}

pub(crate) fn validate_bindings(rules: &Value, bindings: &BTreeMap<Id, Id>) -> Result<()> {
    if rules.is_null() {
        return Ok(());
    }
    let draft: Draft = serde_json::from_value(rules["draft"].clone())
        .map_err(|e| err("storage", e.to_string()))?;
    for rule in draft.rules {
        require(
            bindings
                .keys()
                .filter(|id| rule.matches_role(id, rules))
                .count()
                == 1,
            format!(
                "规则 {} 的角色 {} 未唯一匹配项目授权，请核对角色版本并重新确认",
                rule.id, rule.role
            ),
        )?;
    }
    Ok(())
}

fn label(value: &str) -> bool {
    value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value.len() <= 48
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_-".contains(&c))
}

fn known(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "unknown"
            | "tbd"
            | "?"
            | "？"
            | "未知"
            | "未定"
            | "待定"
            | "待确认"
            | "待澄清"
            | "无"
            | "null"
    )
}

fn compile<'a>(reply: &str, turns: impl Iterator<Item = &'a Value> + Clone) -> Result<Value> {
    const MARK: &str = "```devdesk-rules";
    let (_, body) = reply
        .split_once(MARK)
        .ok_or_else(|| err("incomplete", "请分析师补充业务规则草稿"))?;
    let (body, tail) = body
        .split_once("```")
        .ok_or_else(|| err("incomplete", "规则代码块没有结束"))?;
    require(
        body.len() <= 65536 && !tail.contains(MARK),
        "每轮只能提交一份不超过 64 KiB 的业务规则",
    )?;
    let draft: Draft = serde_json::from_str(body)
        .map_err(|e| err("invalid_rules", format!("规则格式错误 {e}")))?;
    let mut issues = draft.questions.clone();
    let mut sources = BTreeMap::new();
    let mut transitions = BTreeSet::new();
    let mut roles = BTreeMap::new();
    let mut graph = vec![];
    if draft.rules.is_empty() || !known(&draft.goal) {
        issues.push("请说明目标并至少确定一条规则".into());
    }
    for r in &draft.rules {
        let mut report = |reason: &str| issues.push(format!("{} · {reason}", r.id));
        if ![&r.id, &r.object, &r.from, &r.to, &r.delivery]
            .into_iter()
            .all(|s| label(s))
            || !label(&r.role)
        {
            report("标识须以小写字母开头，限小写字母、数字、连字符及下划线，最长 48 位");
        }
        if roles
            .insert(&r.role, &r.role_ref)
            .is_some_and(|v| v != &r.role_ref)
        {
            report("同一业务角色的执行版本不一致");
        }
        if let Some(reference) = &r.role_ref {
            let supplied = turns.clone().any(|t| {
                t["status"] == "completed"
                    && human_input(t)
                    && t["input"].as_str().is_some_and(|s| {
                        // Only one terminal punctuation mark may follow a complete revision.
                        // Dots and colons inside a token remain part of the identifier.
                        s.split(|c: char| !(c.is_ascii_alphanumeric() || "_-.:".contains(c)))
                            .any(|part| part.strip_suffix(['.', ':']).unwrap_or(part) == reference)
                    })
            });
            if !supplied || parse_source_reference(reference).is_err() {
                report("请提供材料中明确指定的角色版本");
            }
        }
        // Within this subset each source state has a single successful exit.
        // Failure and exception outcomes are recorded separately.
        if !transitions.insert((&r.object, &r.from)) || r.from == r.to {
            report("状态转换重复或冲突");
        }
        if !matches!(r.permission.as_str(), "read" | "propose" | "write")
            || r.decision_by.as_ref().is_some_and(|d| !known(d))
            || (r.permission == "write" && r.decision_by.is_none())
        {
            report("请确认业务权限和人工决定人");
        }
        if r.reviewers.as_ref().is_some_and(|ids| {
            r.decision_by.is_none()
                || !(1..=32).contains(&ids.len())
                || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
                || ids.iter().any(|id| !known(id))
        }) || r.minimum_approvals.is_some_and(|n| {
            n == 0
                || r.reviewers
                    .as_ref()
                    .is_none_or(|ids| n as usize > ids.len())
        }) || r
            .escalation
            .as_ref()
            .is_some_and(|id| !known(id) || r.within_minutes.is_none() || r.decision_by.is_none())
        {
            report("请确认独立会签人员、人数及超时升级人");
        }
        if [&r.accept, &r.reject, &r.exception, &r.positive, &r.negative]
            .into_iter()
            .any(|s| !known(s))
            || r.accept.trim() == r.reject.trim()
            || r.positive.trim() == r.negative.trim()
        {
            report("请区分验收、拒绝、例外和正反例");
        }
        if r.needs.iter().collect::<BTreeSet<_>>().len() != r.needs.len() {
            report("前置规则重复");
        }
        if let Some(m) = &r.material {
            if !known(&m.version)
                || !known(&m.owner)
                || !matches!(m.scope.as_str(), "local" | "package")
            {
                report("请核对材料版本、责任人和允许使用的范围");
            }
            if m.expires_at
                .is_some_and(|at| at <= now() || at > 8_640_000_000_000_000)
            {
                report("材料使用期限无效或已到期，请更新授权");
            }
        }
        if r.within_minutes.is_some_and(|v| !(1..=525600).contains(&v)) {
            report("请明确不超过一年的处理时限");
        }
        // State dependencies constrain clarification, generation and execution alike.
        let mut required: BTreeSet<_> = r.needs.iter().cloned().collect();
        required.extend(
            draft
                .rules
                .iter()
                .filter(|p| p.object == r.object && p.to == r.from)
                .map(|p| p.id.clone()),
        );
        graph.push((r.id.clone(), required.into_iter().collect()));
        let mut origins = turns.clone().filter(|t| {
            !r.source.trim().is_empty()
                && t["status"] == "completed"
                && human_input(t)
                && t["input"].as_str().is_some_and(|s| s.contains(&r.source))
        });
        if let Some(turn) = origins.next() {
            if origins.next().is_some() {
                report("多个轮次含相同引文，请补充能唯一定位的材料原文");
            }
            sources.insert(
                &r.id,
                json!({"turn_id":text(turn, "id")?,"input_digest":text(turn, "input_digest")?}),
            );
        } else {
            report("材料引文不在本次讨论中，请提供原文");
        }
    }
    let order = topological(&graph).unwrap_or_else(|_| {
        issues.push("规则标识重复、缺少前置规则或存在循环依赖".into());
        vec![]
    });
    let obligations: BTreeMap<_, _> = graph.into_iter().collect();
    Ok(
        json!({"version":1,"draft":draft,"sources":sources,"order":order,"issues":issues,"dependencies":obligations}),
    )
}

// Display-only context. Group by ID without dropping duplicates in invalid drafts.
fn changes(old: &Value, current: &Value, turn: &Value) -> Value {
    fn grouped(draft: &Value) -> BTreeMap<&str, Vec<&Value>> {
        let mut rules = BTreeMap::new();
        for rule in draft["rules"].as_array().into_iter().flatten() {
            if let Some(id) = rule["id"].as_str() {
                rules.entry(id).or_insert_with(Vec::new).push(rule);
            }
        }
        rules
    }
    let left = grouped(old);
    let right = grouped(current);
    let ids = left
        .keys()
        .chain(right.keys())
        .filter(|id| left.get(*id) != right.get(*id))
        .copied()
        .collect::<BTreeSet<_>>();
    let mut affected = ids.clone();
    loop {
        let size = affected.len();
        for (&id, rules) in &right {
            for rule in rules {
                if rule["needs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|d| d.as_str().is_some_and(|k| affected.contains(&k)))
                    || affected.iter().any(|key| {
                        right
                            .get(key)
                            .into_iter()
                            .flatten()
                            .any(|p| p["object"] == rule["object"] && p["to"] == rule["from"])
                    })
                {
                    affected.insert(id);
                }
            }
        }
        if affected.len() == size {
            break;
        }
    }
    json!({"turn_id":turn,"rule_ids":ids,"affected":affected,"goal":old["goal"]!=current["goal"],"questions":old["questions"]!=current["questions"]})
}

fn comparisons(history: &Value, basis: &Value, turns: &[Value]) -> (Option<Value>, Option<Value>) {
    let current = &basis["rules"]["draft"];
    let receipt = &history["confirmed"];
    let prior = &receipt["basis"];
    let signed = (prior["session_id"] == basis["session_id"]
        && prior["project_id"] == basis["project_id"]
        && receipt["digest"] == configuration_hash(prior))
    .then(|| {
        let mut delta = changes(&prior["rules"]["draft"], current, &prior["turn_id"]);
        delta["digest"] = receipt["digest"].clone();
        delta
    });
    let event = &history["draft"];
    let draft = event["content"].as_str().and_then(|reply| {
        let earlier = turns.iter().filter(|t| t["id"] != basis["turn_id"]);
        let compiled = compile(reply, earlier).ok()?;
        let old = &compiled["draft"];
        // Incomplete but readable drafts can be compared. Never reveal withdrawn material.
        old["rules"]
            .as_array()?
            .iter()
            .all(|r| !compiled["sources"][r["id"].as_str().unwrap_or("")].is_null())
            .then(|| changes(old, current, &event["turn_id"]))
    });
    (signed, draft)
}

fn analyst_role(state: &ProjectState, role: Option<&str>) -> bool {
    role.and_then(|id| state.configuration(id).ok())
        .is_some_and(|r| {
            r.r#type == "role" && r.definition_id == "builtin-devdesk-role-domain-analyst"
        })
}

pub(super) fn analyst(state: &ProjectState, agent: &str) -> bool {
    let role = state
        .configuration(agent)
        .ok()
        .and_then(|a| a.refs.get("role_ref"))
        .and_then(Value::as_str);
    analyst_role(state, role)
}

pub(crate) const READ_HARNESS: &str = "builtin-permission-harness-read-only:2";
pub(crate) const READ_SANDBOX: &str = "builtin-permission-sandbox-read-only:1";

/// Opening a discussion, reporting its policy and sending the next input must
/// agree. Following writable workspace defaults here would start a successor.
pub fn discussion_permission_lock(
    state: &ProjectState,
    agent: &AgentComposition,
) -> Result<VersionedPermissionLock> {
    let mut selection = permission_selection(state)?;
    if analyst_role(state, agent.role_ref.as_deref()) {
        require(
            agent.tools.is_empty()
                || matches!(agent.tools.as_slice(),[t] if crate::agent_messages::is_agent_message_reference(state, t)),
            "分析师只能绑定经授权的问答通信",
        )?;
        selection.harness = PermissionSelection::Profile {
            permission_revision_id: READ_HARNESS.into(),
        };
        selection.sandbox = PermissionSelection::Profile {
            permission_revision_id: READ_SANDBOX.into(),
        };
    }
    resolve_permission_lock(state, &agent.harness_ref, &selection)
}

fn human_input(turn: &Value) -> bool {
    turn["client_message_id"]
        .as_str()
        .is_some_and(|id| !id.is_empty() && !id.starts_with("agent-mail:"))
}

struct Preview {
    view: Value,
    guards: Vec<ResourceVersion>,
    receipt: ResourceKey,
}

impl Engine {
    fn business_rules(&self, sid: &str, preview: bool) -> Result<Preview> {
        let store = self.store.as_ref();
        let prior = one(store, "session_latest_turn", sid)?;
        let turn = prior
            .value
            .as_ref()
            .ok_or_else(|| err("not_found", "尚无讨论轮次"))?;
        let tid = text(turn, "id")?;
        let detail = store.conversation_query(
            if preview {
                "query.discussion_rules"
            } else {
                "query.session"
            },
            &json!({
                "id":sid,"events_turn_id":tid,"compact_completed_events":true,"limit":100
            }),
        )?;
        let session = &detail["session"];
        let binding = &session["runtime_binding"];
        let agent = &binding["agent_configuration"]["agent_revision_id"];
        let catalog = store.configuration_snapshot()?;
        let is_analyst = agent.as_str().is_some_and(|id| analyst(&catalog.state, id));
        let project = store.project_id();
        require(
            is_analyst
                && session["id"] == sid
                && session["agent"] == *agent
                && binding["work_type"] == "discussion"
                && binding["tool_policy"] == "read_only"
                && (binding["agent_configuration"]["tool_revisions"] == json!([])
                    || (project.is_some()
                        && binding["agent_configuration"]["tool_revisions"]
                            .as_array()
                            .is_some_and(|tools| {
                                matches!(tools.as_slice(), [tool]
                                if tool.as_str().is_some_and(|id| {
                                    crate::agent_messages::is_agent_message_reference(
                                        &catalog.state,
                                        id,
                                    )
                                }))
                            })))
                && detail["formal_execution"] == false
                && detail["controller"].is_null()
                && (session["scope"] == "global") == project.is_none()
                && project
                    .as_ref()
                    .is_none_or(|pid| session["project_id"] == *pid),
            "只能使用当前范围内领域业务分析师的独立讨论",
        )?;
        let turns = detail["turns"]
            .as_array()
            .ok_or_else(|| err("storage", "缺少讨论轮次"))?;
        require(
            turn["status"] == "completed"
                && human_input(turn)
                && detail["active_turn"].is_null()
                && turns
                    .iter()
                    .any(|t| t["id"] == tid && t["session_id"] == sid),
            "请等待分析师完成最新一轮讨论",
        )?;
        let events = detail["events"]
            .as_array()
            .ok_or_else(|| err("storage", "缺少讨论事件"))?;
        let reply = events
            .iter()
            .rev()
            .find(|e| e["kind"] == "assistant" && e["turn_id"] == tid)
            .ok_or_else(|| err("not_found", "尚无分析师回复"))?;
        let compiled = compile(&text(reply, "content")?, turns.iter())?;
        let identity = configuration_hash(&(&project, sid));
        let basis = json!({"project_id":project,"session_id":sid,"turn_id":tid,"event_id":reply["id"],
            "domain_id": format!("rules-{}", &identity[..24]), "domain_revision":detail["next_cursor"],
            "agent_ref":agent,"binding_digest":binding["configuration_digest"],"rules":compiled});
        let digest = configuration_hash(&basis);
        let saved = one(store, "governance", &format!("discussion-rules:{tid}"))?;
        let (changes, draft_changes) = comparisons(&detail["rule_history"], &basis, turns);
        let session_row = one(store, "session", sid)?;
        require(
            session_row
                .value
                .as_ref()
                .is_some_and(|s| s["revision"] == session["revision"]),
            "会话绑定已变化，请刷新",
        )?;
        let mut guards = vec![version(&prior), version(&saved), version(&session_row)];
        for id in compiled["sources"]
            .as_object()
            .into_iter()
            .flat_map(|s| s.values())
            .map(|s| text(s, "turn_id"))
            .chain([Ok(tid.clone())])
            .collect::<Result<BTreeSet<_>>>()?
        {
            let deletion = one(
                store,
                "governance",
                &format!("discussion-turn-deleted:{id}"),
            )?;
            require(deletion.value.is_none(), "讨论材料已撤回")?;
            guards.push(version(&deletion));
        }
        let deletion = one(
            store,
            "governance",
            &format!("discussion-session-deleted:{sid}"),
        )?;
        require(
            deletion.value.is_none()
                && prior.revision == one(store, "session_latest_turn", sid)?.revision,
            "讨论已变化，请刷新",
        )?;
        guards.push(version(&deletion));
        let confirmation = saved.value.as_ref().map(|row| &row["data"]);
        require(
            confirmation.is_none_or(|data| data["digest"] == digest && data["basis"] == basis),
            "已确认版本与当前材料不符",
        )?;
        Ok(Preview {
            view: json!({"basis":basis,"digest":digest,"revision":prior.revision,
            "changes":changes,"draft_changes":draft_changes,"confirmation":confirmation.map(|data|&data["operator"])}),
            guards,
            receipt: saved.resource,
        })
    }

    pub(crate) fn confirmed_rules(
        &self,
        reference: &RuleReference,
        project: &str,
        operator: Option<&Value>,
    ) -> Result<(Value, Vec<ResourceVersion>)> {
        let Preview { view, guards, .. } = self.business_rules(&reference.session_id, false)?;
        let basis = &view["basis"];
        require(
            !project.is_empty()
                && basis["project_id"] == project
                && view["digest"] == reference.digest
                && view["confirmation"].is_object()
                && operator.is_none_or(|who| view["confirmation"] == *who)
                && basis["rules"]["issues"] == json!([]),
            "请使用同一项目内由当前操作员确认且仍有效的业务规则",
        )?;
        let rules = json!({"confirmation_id":format!("discussion-rules:{}",text(basis,"turn_id")?),
            "domain_id":basis["domain_id"],"domain_revision":basis["domain_revision"],
            "reference":reference,"draft":basis["rules"]["draft"]});
        require(
            rules.to_string().len() <= 32768,
            "规则超过单次交接预算，请按目标拆分",
        )?;
        Ok((rules, guards))
    }

    pub(crate) fn preview_rules(&self, params: &Value) -> Result<Value> {
        self.business_rules(&text(params, "id")?, true)
            .map(|preview| preview.view)
    }

    pub(crate) fn confirm_rules(
        &self,
        method: &str,
        c: &Command,
        ctx: &InvocationContext,
    ) -> Result<Value> {
        ctx.require_scope(self.store.project_id().as_deref())?;
        require(
            ctx.can_sign_human_decision() && !c.command_id.trim().is_empty(),
            "确认业务规则需要已认证的人工操作员",
        )?;
        let fingerprint = configuration_hash(&(method, c, ctx, ctx.operator_identity()));
        if let Some(receipt) = self.store.replay_commit(&c.command_id, &fingerprint)? {
            return Ok(receipt.result);
        }
        let sid = c
            .target
            .as_deref()
            .ok_or_else(|| err("invalid_params", "缺少分析师讨论"))?;
        let Preview {
            view,
            mut guards,
            receipt,
        } = self.business_rules(sid, false)?;
        require(
            view["basis"]["rules"]["issues"] == json!([]),
            "请先解决规则冲突和待决问题",
        )?;
        require(view["confirmation"].is_null(), "本轮已有确认")?;
        if view["revision"].as_u64() != c.expected_revision
            || c.payload != json!({"digest":view["digest"]})
        {
            return Err(err("revision_conflict", "业务规则已变化，请重新核对"));
        }
        let mut row = record(
            "discussion_rules",
            sid.into(),
            self.store
                .project_id()
                .as_ref()
                .map_or(Scope::global(), Scope::project),
            "已确认业务规则".into(),
            1,
            None,
            json!({"basis":view["basis"],"digest":view["digest"],
            "operator":ctx.operator_identity(),"command_id":c.command_id}),
            true,
        );
        row.id = receipt.id.clone();
        let result =
            json!({"id":row.id,"turn_id":view["basis"]["turn_id"],"digest":view["digest"]});
        let audit = ctx.prepare_record(method, c);
        guards.push(ResourceVersion {
            resource: audit.resource.clone(),
            revision: 0,
        });
        Ok(self
            .store
            .commit_changes(&PreparedChangeSet {
                command_id: c.command_id.clone(),
                fingerprint,
                read_set: ReadSet::new(guards)?,
                changes: vec![
                    ResourceChange {
                        resource: receipt,
                        value: row.to_storage(),
                    },
                    audit,
                ],
                result,
                time: now() as i64,
            })?
            .result)
    }
}

// Generated plans use "result" internally. Rename every edge together.
// Never remap a previously installed workflow.
fn bind_generated_ports(workflow: &mut WorkflowDefinition, draft: &Draft) -> Result<()> {
    for rule in &draft.rules {
        if rule.delivery == "result" {
            continue;
        }
        let step = workflow
            .steps
            .iter_mut()
            .find(|s| s.key == rule.id)
            .ok_or_else(|| {
                err(
                    "invalid_workflow",
                    format!("缺少已确认规则节点 {}", rule.id),
                )
            })?;
        let result = step
            .outputs
            .remove("result")
            .ok_or_else(|| err("invalid_workflow", "原交付端口缺失"))?;
        require(
            step.outputs.insert(rule.delivery.clone(), result).is_none(),
            "重复交付端口",
        )?;
        let inputs = workflow
            .steps
            .iter_mut()
            .flat_map(|s| s.inputs.values_mut())
            .filter_map(|i| {
                if let InputBinding::Source { source } = i {
                    Some(source)
                } else {
                    None
                }
            });
        for source in inputs.chain(workflow.outputs.values_mut()) {
            if source.step == rule.id && source.port == "result" {
                source.port.clone_from(&rule.delivery);
            }
        }
    }
    Ok(())
}

const EXPIRY: &str = "business-material-expires:";

pub(crate) fn require_current(doc: &WorkflowDefinition) -> Result<()> {
    for step in &doc.steps {
        for expiry in step.tags.iter().filter_map(|s| s.strip_prefix(EXPIRY)) {
            require(
                expiry.parse::<u64>().is_ok_and(|v| v > now()),
                format!("规则 {} 的材料授权已到期，请更新授权并重新确认", step.key),
            )?;
        }
    }
    Ok(())
}

pub(crate) fn validate_revision(
    before: &WorkflowDefinition,
    after: &WorkflowDefinition,
    rules: &Value,
) -> Result<()> {
    if rules.is_null() {
        return Ok(());
    }
    let mut checked = after.clone();
    // Both documents are compiled. A rule's existing output reader was
    // supplied by the compiler, not requested by this revision. Compare the
    // complete access first and keep the real plan and its locks untouched.
    for step in &mut checked.steps {
        if before.steps.iter().any(|prior| {
            prior.key == step.key && prior.executor == step.executor && prior.access == step.access
        }) {
            step.access.tool_refs.clear();
        }
    }
    constrain(&mut checked, rules, false)?;
    for required in rules["draft"]["rules"].as_array().into_iter().flatten() {
        let step =
            |doc: &WorkflowDefinition| doc.steps.iter().position(|s| s.key == required["id"]);
        let prior = step(before).ok_or_else(|| err("storage", "原计划缺失确认义务"))?;
        let next = step(after).ok_or_else(|| err("invalid_workflow", "修订删除了确认义务"))?;
        let (prior, next) = (&before.steps[prior], &after.steps[next]);
        require(
            prior.node_id == next.node_id
                && prior.outputs == next.outputs
                && prior.tags == next.tags
                && prior.spec_refs == next.spec_refs
                && prior.completion == next.completion
                && prior.confirmation == next.confirmation
                && prior
                    .inputs
                    .iter()
                    .all(|(key, input)| next.inputs.get(key) == Some(input))
                && next.task_instructions.as_deref().is_some_and(|v| {
                    prior
                        .task_instructions
                        .as_deref()
                        .is_some_and(|prior| v.contains(prior))
                }),
            format!("修订不可替换规则 {} 的输入、交付或签核依据", prior.key),
        )?;
    }
    require(
        before.operation_evidence == after.operation_evidence,
        "修订不可更换已确认的操作证据",
    )?;
    Ok(())
}

/// This subset binds logical obligations to existing node keys and complete
/// output ports. An unknown authority is a clarification, never an implicit grant.
pub(crate) fn constrain(
    workflow: &mut WorkflowDefinition,
    rules: &Value,
    generated: bool,
) -> Result<()> {
    if rules.is_null() {
        return Ok(());
    }
    let draft: Draft = serde_json::from_value(rules["draft"].clone())
        .map_err(|e| err("storage", e.to_string()))?;
    if generated {
        bind_generated_ports(workflow, &draft)?;
    }
    for rule in &draft.rules {
        let i = workflow
            .steps
            .iter()
            .position(|s| s.key == rule.id)
            .ok_or_else(|| {
                err(
                    "invalid_workflow",
                    format!("缺少已确认规则节点 {}", rule.id),
                )
            })?;
        let step = &workflow.steps[i];
        let role = workflow
            .role(step)
            .ok_or_else(|| err("invalid_workflow", "规则需要明确的 Agent 角色"))?;
        let ancestors = workflow.ancestors(step);
        let linked = draft
            .rules
            .iter()
            .filter(|previous| previous.object == rule.object && previous.to == rule.from);
        require(
            matches!(step.executor, StepExecutor::Agent { .. })
                && rule.matches_role(role, rules)
                && step.condition == CompletionRule::Always
                && !step.allow_completion_override
                && step
                    .outputs
                    .get(&rule.delivery)
                    .is_some_and(|port| port.required)
                && rule
                    .needs
                    .iter()
                    .chain(linked.map(|r| &r.id))
                    .all(|k| ancestors.contains(k.as_str())),
            format!("规则 {} 的角色、前置状态、必经条件或交付端口不符", rule.id),
        )?;
        let step = &mut workflow.steps[i];
        if let Some(expiry) = rule.material.as_ref().and_then(|m| m.expires_at) {
            let tag = format!("{EXPIRY}{expiry}");
            if !step.tags.contains(&tag) {
                step.tags.push(tag);
            }
        }
        if let Some(minutes) = rule.within_minutes {
            let ceiling = u64::from(minutes) * 60;
            if generated {
                step.budget.timeout_seconds = step.budget.timeout_seconds.min(ceiling);
            }
            require(
                step.budget.timeout_seconds <= ceiling,
                format!("规则 {} 的执行预算超过业务时限", rule.id),
            )?;
        }
        for previous in draft
            .rules
            .iter()
            .filter(|r| rule.needs.contains(&r.id) || r.object == rule.object && r.to == rule.from)
        {
            require(step.inputs.values().any(|v|matches!(v,InputBinding::Source{source}
                if source.step==previous.id && source.port==previous.delivery && source.pointer.is_empty())),
                format!("规则 {} 未绑定前置交付 {}.{}",rule.id,previous.id,previous.delivery))?;
        }
        // A business write describes a human decision. It never grants an Agent write access.
        require(
            step.access.writable_paths.is_empty()
                && step.access.tool_refs.is_empty()
                && step.access.workspace_input.is_none()
                && !step.access.workspace_input_internal,
            format!("规则 {} 不允许引入工具或工作区写入", rule.id),
        )?;
        if rule.decision_by.is_some() {
            if generated {
                step.confirmation = ConfirmationPolicy::Human;
            }
            require(
                step.confirmation == ConfirmationPolicy::Human,
                format!("规则 {} 缺少人工决定", rule.id),
            )?;
        }
        let instructions = step
            .task_instructions
            .as_mut()
            .ok_or_else(|| err("invalid_workflow", "规则步骤缺少执行说明"))?;
        instructions.push_str(&format!(
            "\n\n已确认的业务规则（不得扩大授权）\n{}",
            json!(rule)
        ));
    }
    crate::agent_messages::check_allocation(workflow, &rules["peer"])?;
    workflow.validate()?;
    require_current(workflow)
}

#[test]
fn confirmed_rules_bind_obligations_to_required_outputs_predecessors_and_human_decisions() {
    let doc:WorkflowDefinition=serde_json::from_value(json!({"schema_version":6,"stages":[{"key":"work","name":"资料"}],
        "steps":[{"key":"draft","name":"编制","stage":"work","executor":{"type":"agent","role_ref":"author:1"},
                 "task_instructions":"编制","outputs":{"result":{"delivery_ref":"text:1"}}},
            {"key":"review","name":"复核","stage":"work","dependencies":["draft"],"inputs":{"draft":{"type":"source","source":{"step":"draft","port":"result"}}},"executor":{"type":"agent","role_ref":"reader:2"},
             "task_instructions":"复核","outputs":{"result":{"delivery_ref":"text:1"}},"confirmation":"human"}]})).unwrap();
    let rules = json!({"draft":{"goal":"复核材料","questions":[],"rules":[
        {"id":"draft","object":"case","role":"author","role_ref":"author:1","from":"submitted","to":"prepared","needs":[],"permission":"propose",
        "delivery":"result","accept":"完整","reject":"不完整","exception":"退回","positive":"完整表","negative":"缺页","source":"原文"},
        {"id":"review","object":"case","role":"reviewer","role_ref":"reader:2","from":"prepared","to":"approved","needs":["draft"],"permission":"write","decision_by":"project_operator",
        "delivery":"result","accept":"有署名","reject":"无署名","exception":"退回","positive":"已署名","negative":"空白","source":"原文"}]}});
    let reply = format!("```devdesk-rules\n{}\n```", rules["draft"]);
    let issues = |material: &str| {
        let source = json!({"input":material,"client_message_id":"operator-input","status":"completed",
        "id":"user-turn","input_digest":"input-hash"});
        compile(&reply, std::iter::once(&source)).unwrap()["issues"].clone()
    };
    for text in [
        "原文 author:1 reader:2",
        "原文 author:1. Next reader:2.",
        "原文 author:1: 编制，reader:2: 复核。",
        "原文（author:1），审阅者 `reader:2`。",
    ] {
        assert_eq!(issues(text), json!([]), "{text}");
    }
    for other in "reader:21 reader:02 reader:2.1 reader:2:1 reader:2b reader:2-extra reader:2_note \
                  reader:2.other reader:2:other other.reader:2 other:reader:2 other-reader:2 \
                  reader:2reader:3 .reader:2 :reader:2 reader:2.. reader:2.:"
        .split_whitespace()
    {
        for suffix in ["", ".", ":"] {
            let text = format!("原文 author:1 {other}{suffix}");
            assert_ne!(issues(&text), json!([]), "{text}");
        }
    }
    let mut changed = rules["draft"].clone();
    changed["rules"][0]["material"] =
        json!({"version":"v1","owner":"编辑","scope":"local","expires_at":1});
    let delta = changes(&rules["draft"], &changed, &json!("prior"));
    assert_eq!(delta["affected"], json!(["draft", "review"]));
    let material = json!({"input":"原文 author:1 reader:2","client_message_id":"operator-input","status":"completed","id":"user-turn","input_digest":"input-hash"});
    let analyze = |draft: &Value| {
        compile(
            &reply.replace(&rules["draft"].to_string(), &draft.to_string()),
            std::iter::once(&material),
        )
        .unwrap()
    };
    assert_ne!(analyze(&changed)["issues"], json!([]));
    changed["rules"][0]["material"]["expires_at"] = Value::Null;
    assert_eq!(analyze(&changed)["issues"], json!([]));
    changed["rules"][1]["to"] = json!("submitted");
    assert_ne!(analyze(&changed)["issues"], json!([]));
    let mut absent = doc.clone();
    absent.steps.pop();
    assert!(
        constrain(&mut absent, &rules, true)
            .unwrap_err()
            .message
            .contains("缺少已确认规则节点 review")
    );
    let mut ok = doc.clone();
    let mut bindings = BTreeMap::from([
        ("author:1".into(), "a:1".into()),
        ("reader:2".into(), "b:1".into()),
    ]);
    validate_bindings(&rules, &bindings).unwrap();
    bindings.remove("reader:2");
    bindings.insert("reader:3".into(), "b:1".into());
    assert!(validate_bindings(&rules, &bindings).is_err());
    constrain(&mut ok, &rules, false).unwrap();
    // Revision validation receives compiled steps, unlike the original draft.
    let mut compiled = ok.clone();
    compiled.steps[0].access.tool_refs = vec!["builtin-tool-workflow-outputs-read:3".into()];
    let mut revised = compiled.clone();
    revised.steps[0]
        .task_instructions
        .as_mut()
        .unwrap()
        .push_str("，核对最新回执");
    validate_revision(&compiled, &revised, &rules).unwrap();
    assert!(validate_revision(&ok, &revised, &rules).is_err());
    let mut elevated = revised.clone();
    elevated.steps[0].access.tool_refs.push("extra:1".into());
    assert!(validate_revision(&compiled, &elevated, &rules).is_err());
    revised.steps[0].access.writable_paths.push(".".into());
    assert!(validate_revision(&compiled, &revised, &rules).is_err());
    let mut joint = rules.clone();
    joint["peer"] =
        json!({"local_allocation":{"agent_steps":2,"human_decisions":1,"tool_steps":0}});
    constrain(&mut ok.clone(), &joint, false).unwrap();
    for key in ["agent_steps", "human_decisions"] {
        let mut blocked = joint.clone();
        blocked["peer"]["local_allocation"][key] = json!(0);
        assert_eq!(
            constrain(&mut ok.clone(), &blocked, false)
                .unwrap_err()
                .code,
            "agent_budget_exhausted"
        );
        assert!(validate_revision(&ok, &ok, &blocked).is_err());
        validate_revision(&ok, &ok, &joint).unwrap();
    }
    assert!(
        ok.steps[1]
            .task_instructions
            .as_ref()
            .unwrap()
            .contains("有署名")
    );
    for (path, field) in [
        ("/steps/1/confirmation", json!("automatic")),
        ("/steps/1/dependencies", json!([])),
        ("/steps/1/outputs/result/required", json!(false)),
        ("/steps/1/executor/role_ref", json!("author:1")),
        ("/steps/1/executor/role_ref", json!("reader:3")),
        ("/steps/1/allow_completion_override", json!(true)),
        ("/steps/1/key", json!("other")),
    ] {
        let mut d = json!(doc);
        *d.pointer_mut(path).unwrap() = field;
        let mut d = serde_json::from_value(d).unwrap();
        assert!(constrain(&mut d, &rules, false).is_err(), "{path}");
    }
    let mut wrong = doc.clone();
    wrong.steps[1].inputs.clear();
    assert!(constrain(&mut wrong, &rules, false).is_err());
    let mut renamed = rules.clone();
    renamed["draft"]["rules"][0]["delivery"] = json!("receipt");
    let mut named = doc.clone();
    constrain(&mut named, &renamed, true).unwrap();
    assert!(named.steps[0].outputs.contains_key("receipt"));
    validate_revision(&named, &named, &renamed).unwrap();
    let mut skipped = named.clone();
    skipped.steps[1].confirmation = ConfirmationPolicy::Automatic;
    assert!(validate_revision(&named, &skipped, &renamed).is_err());
    named.steps[0].tags.push(format!("{EXPIRY}1"));
    assert!(require_current(&named).is_err());
    ok = doc;
    ok.steps[1].confirmation = ConfirmationPolicy::Automatic;
    constrain(&mut ok, &rules, true).unwrap();
    assert_eq!(ok.steps[1].confirmation, ConfirmationPolicy::Human);
}
