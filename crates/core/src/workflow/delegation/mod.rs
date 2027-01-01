//! Durable same-Host handoff. Each commit touches only the local project DB.
//! The stable receiver identity and command keys allow the sender to redeliver.
use crate::{
    Engine, ExtensionRecord, PlatformToolRequest,
    concurrency::*,
    now,
    platform_facts::{one, restored},
    workflow_commits::WorkflowHeaderFacts,
    workflow_resources::version,
};
use devdesk_domain::{
    Result, StepExecution, StepExecutionStatus, configuration_hash, err, require,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

mod observed;
mod person_wait;
mod provider_wait;
mod thread;
pub use provider_wait::hold_for_provider;
pub use thread::{QUESTION_KINDS, REFERENCE_TYPES};
pub(crate) mod service;
pub(crate) use service::attach_service_results;
pub use service::finish_service_stop;
mod prior_basis;
mod retry;
pub(crate) mod reuse;
pub(crate) use observed::observed_watches;
pub use person_wait::{hold_for_person, within_deadline};
pub(crate) use prior_basis::previous_basis;
pub(crate) use retry::{attach_receipts, record_latest};
#[cfg(any(test, feature = "test-fixtures"))]
pub use reuse::reuse_offer_from_idle_step;
pub use reuse::{candidates as reusable_candidates, reuse_offer};

pub const NAMESPACE: &str = "devdesk.workflow.delegation.v1";
/// `{code, message}`: what keeps a ticket from moving although its status says it is under way.
const HELD_UP: &str = "held_up";
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub destination: String,
    pub entry: String,
    pub request_key: String,
    pub revision: u64,
    pub data: Value,
    #[serde(default)]
    pub deadline: Option<u64>,
    #[serde(default)]
    pub budget: Option<u64>,
    #[serde(default)]
    pub target_host: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub name: String,
    pub type_ref: String,
    pub workflow_ref: String,
    pub sources: Vec<String>,
    pub automatic: bool,
    /// A declared mapping for an entity whose request carries origin metadata.
    #[serde(default)]
    pub origin_field: Option<String>,
    #[serde(default)]
    pub result_ports: Vec<String>,
    /// How far the receiving side trusts the other side's evidence. The
    /// operator declares it when publishing; anything not `internal` is external.
    #[serde(default)]
    pub trust: EntryTrust,
    /// Service id to the kind of work it asks for through this entry, as the
    /// destination package declares it (`delegation_kind`). Host-filled at
    /// publish; the entry's protocol interprets the kinds.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub service_kinds: std::collections::BTreeMap<String, String>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryTrust {
    /// Packages of the same operator: evidence either side produced is referenced as is.
    Internal,
    /// Another organization: only Host-issued evidence bound to its platform counts.
    #[default]
    External,
}
fn identifier(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}
pub fn publish(engine: &Engine, entry: Entry, expected: u64) -> Result<Value> {
    require(
        identifier(&entry.name)
            && identifier(&entry.type_ref)
            && identifier(&entry.workflow_ref)
            && entry.sources.len() <= 64
            && entry.sources.iter().all(|s| identifier(s))
            && entry.origin_field.as_deref().is_none_or(identifier)
            && entry.result_ports.iter().all(|s| identifier(s)),
        "委托入口定义无效",
    )?;
    let key = format!("entry:{}", entry.name);
    let value = json!(entry);
    if let Some(row) = get(engine, &key)?
        && row.value == value
    {
        return Ok(json!(row));
    }
    Ok(json!(engine.store.extension_state_put(
        NAMESPACE,
        &key,
        Some(expected),
        &value
    )?))
}
pub fn get(engine: &Engine, key: &str) -> Result<Option<ExtensionRecord>> {
    engine.store.extension_state_get(NAMESPACE, key)
}
pub fn list(engine: &Engine, prefix: &str) -> Result<Vec<ExtensionRecord>> {
    engine
        .store
        .extension_state_list(NAMESPACE, Some(prefix), 500)
}
pub fn item(engine: &Engine, key: &str) -> Result<ExtensionRecord> {
    get(engine, key)?.ok_or_else(|| err("not_found", "找不到这个编号的委托或接单入口。委托编号（delegation_id）以台账为准：调用 query.workflow_delegation 不填参数，返回本流程的全部委托及编号"))
}

/// A recipient may already have reported and been accepted before the
/// controller first waits. In this case the pending list no longer has its ID.
pub(crate) fn guide_controller(snapshot: &mut Value, tools: &[crate::ConfigurationRecord]) {
    if tools
        .iter()
        .any(|t| t.data["qualified_name"] == "query.workflow_delegation")
    {
        let can_adopt = tools
            .iter()
            .any(|t| t.data["qualified_name"] == "workflow.delegation.adopt");
        let review = if can_adopt {
            "reported 时核实该委托回报的完成状态、约定端口、来源及产物证据，匹配后用 workflow.delegation.adopt 签收，参数 delegation_id、expected_revision 取查询结果 revision、report_digest 逐字复制。签收不代表业务或上线审批。"
        } else {
            "reported 仍待授权方核对，勿代签。"
        };
        snapshot["workflow_tool_guidance"]["delegations"] = json!(format!(
            "对已发出的委托，在首次等待前、收到 delegation_update 或其他通知后、接管恢复时，先调用 query.workflow_delegation（devdesk_query_workflow_delegation）。用原回执的 delegation_id 查详情；编号未知时传 {{}}，按 latest_by_key 找最新修订，再传 {{delegation_id}}。pending 为空或没有新事件不代表已签收。核对 status、report_digest 和 report。accepted 才表示已签收，按原计划接纳结果并继续。{review}追问、失败或退回按原请求处理。在途时登记 workflow.controller.wait，禁止循环轮询或重复发件。"
        ));
    }
}

/// Tool calls never have the operator's project-wide delegation view. Resolve
/// the root from the bound step or controller, never from the model's input.
pub fn inspect_bound(
    engine: &Engine,
    project: &str,
    owner: &str,
    instance: &str,
    arguments: &Value,
) -> Result<Value> {
    let member = WorkflowHeaderFacts::read(engine, instance)?;
    let root = &member.instance.root_instance_id;
    require(
        member.instance.project_id == project && member.instance.owner_id == owner,
        "委托查询超出工作范围",
    )?;
    if let Some(id) = arguments.get("delegation_id") {
        let id = id
            .as_str()
            .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| err("invalid_params", "委托标识无效"))?;
        let row = item(engine, &format!("out:{id}"))?;
        return inspect_projection(root, &row);
    }
    Ok(get(engine, &format!("root:{root}"))?
        .map(|r| r.value)
        .unwrap_or_else(|| json!({"pending":[],"latest_by_key":{}})))
}
fn inspect_projection(root: &str, row: &ExtensionRecord) -> Result<Value> {
    require(row.value["root"] == root, "不能查询其他工作委托")?;
    // The recipient's question can cite a *recipient* material ID. A source
    // analyst re-opening a changed requirement needs the source's original
    // upload, not that copy or the operator's identity.
    let answer = |field: &str| {
        let value = &row.value[field];
        value.is_object().then(|| {
            let materials: Vec<_> = value["materials"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| {
                    row.value["source"].is_string()
                        && r["project_id"] == row.value["source"]
                        && r["purpose"]
                            .as_str()
                            .is_some_and(|p| !p.starts_with("holdout:"))
                })
                .collect();
            json!({"question_id":value["question_id"],"intent":value["intent"],
                "input":value["input"],"materials":materials})
        })
    };
    Ok(json!({
        "revision":row.revision, "status":row.value["status"], "question":row.value["question"],
        "report_digest":row.value["report_digest"], "report":row.value["report"],
        "diagnostic":row.value["diagnostic"], "diagnostic_message":row.value["diagnostic_message"],
        (HELD_UP):row.value[HELD_UP], "source_basis":without_file_content(&row.value["source_basis"]),
        "deadline":row.value["deadline"], "provider_wait":row.value["provider_wait"],
        "progress":row.value["progress"], "service":row.value["service_origin"]["service"],
        "service_stop":row.value["service_stop"].as_bool(), "stop_receipt":row.value["stop_receipt"],
        "delivery":row.value["delivery"].as_str(),
        "change_request":answer("change_request"), "last_answer":answer("last_answer"),
        "reuse":row.value["reuse"].as_object().map(|_| json!({"of":row.value["reuse"]["of"],
            "report_digest":row.value["reuse"]["report_digest"],"verified_at":row.value["reuse"]["verified_at"],
            "evidence":row.value["reuse"]["evidence"]})),
        "request_key":row.value["request"]["request_key"],
        "request_revision":row.value["request"]["revision"],
        "thread":thread::view(row)
    }))
}
fn order_id(source: &str, root: &str, spec: &Offer) -> String {
    ticket_id(source, root, &spec.request_key, spec.revision)
}
/// Identify one exact revision in a workflow's immutable delegation history.
pub fn ticket_id(source: &str, root: &str, key: &str, revision: u64) -> String {
    configuration_hash(&("delegation.v1", source, root, key, revision))
}
fn validate(
    spec: &Offer,
    chain: &[String],
    available: u64,
    at: u64,
    expiry: Option<u64>,
) -> Result<(u64, Option<u64>)> {
    require(
        spec.target_host.as_deref().is_none_or(|h| h == "local"),
        "本版本不支持跨 Host 委托",
    )?;
    require(
        identifier(&spec.destination)
            && identifier(&spec.entry)
            && identifier(&spec.request_key)
            && spec.revision > 0
            && spec.data.is_object(),
        "委托请求缺少目标、修订或输入",
    )?;
    require(!chain.contains(&spec.destination), "委托产生等待环")?;
    // Only a deadline somebody stated limits the work. Either side may have to wait for
    // people, so the platform sets none of its own.
    let deadline = spec.deadline.or(expiry);
    require(
        deadline.is_none_or(|stated| at < stated && expiry.is_none_or(|limit| stated <= limit)),
        "委托已超时或超过上级期限",
    )?;
    let budget = spec.budget.unwrap_or(1);
    require(budget > 0 && budget <= available, "委托剩余额度不足")?;
    Ok((budget, deadline))
}
fn key(id: &str) -> ResourceKey {
    ResourceKey::extension_state(NAMESPACE, id)
}
fn value(row: &ResourceSnapshot) -> Value {
    row.value
        .as_ref()
        .map(|v| v["value"].clone())
        .unwrap_or(Value::Null)
}
fn put(row: &ResourceSnapshot, v: Value) -> ResourceChange {
    ResourceChange {
        resource: row.resource.clone(),
        value: json!({"value":v}),
    }
}
fn project(engine: &Engine) -> Result<String> {
    engine
        .store
        .project_id()
        .ok_or_else(|| err("project_required", "工作流委托需要项目"))
}
/// The durable ticket and its command receipt are committed in one transaction.
/// A stopped caller can only have published this exact payload if its immutable
/// digest occupies the derived key. Pin that key even when it is absent.
pub(crate) fn inspect_offer(
    engine: &Engine,
    request: &PlatformToolRequest,
    root: &str,
) -> Result<(ResourceVersion, Option<Value>)> {
    let source = project(engine)?;
    require(
        source == request.project_id
            && request.definition.qualified_name == "workflow.delegation.offer",
        "非本项目委托",
    )?;
    let spec: Offer = serde_json::from_value(request.arguments.clone())
        .map_err(|e| err("invalid_params", e.to_string()))?;
    let id = order_id(&source, root, &spec);
    let digest = configuration_hash(&(&spec, &request.instance_id, request.step_execution_id()));
    let snapshot = engine
        .store
        .read_resources(&[key(&format!("out:{id}"))])?
        .remove(0);
    let ticket = value(&snapshot);
    if snapshot.value.is_some() {
        require(
            ticket["id"] == id
                && ticket["root"] == root
                && ticket["source"] == source
                && ticket["digest"].is_string(),
            "委托登记与原执行不一致",
        )?;
    }
    let receipt = if ticket["digest"] == digest {
        let receipt = engine
            .store
            .replay_commit(&format!("offer:{id}"), &digest)?
            .ok_or_else(|| err("needs_reconciliation", "缺少原子发件凭证"))?;
        require(
            receipt.result["digest"] == digest && receipt.result["delegation_id"] == id,
            "原发件凭证不匹配",
        )?;
        Some(receipt.result)
    } else {
        None
    };
    Ok((version(&snapshot), receipt))
}

/// Optional evidence supplied by the source package, checked atomically with the offer.
pub struct OfferBasis {
    pub value: Value,
    pub guards: Vec<ResourceVersion>,
}

enum PreparedOffer {
    Replay(Value),
    Commit(Box<PreparedChangeSet>),
}

/// L1 callers use the same entry as the workflow handler. The origin is derived
/// from the admitted execution and cannot be supplied by the request data.
pub fn offer(
    engine: &Engine,
    request: &PlatformToolRequest,
    validate_request: impl Fn(&Value) -> Result<Option<OfferBasis>>,
) -> Result<Value> {
    // The coordinator may attach a tool receipt while the destination is
    // validating the request. Re-read every witness and revalidate the same
    // execution, including its signed input. Never reuse an old write set.
    retry_offer(|| {
        let prepared = prepare_offer(engine, request, &validate_request)
            .map_err(|e| e.technical_not_applied())?;
        match prepared {
            PreparedOffer::Replay(result) => Ok(result),
            PreparedOffer::Commit(commit) => Ok(engine.store.commit_changes(&commit)?.result),
        }
    })
}

fn retry_offer(mut attempt: impl FnMut() -> Result<Value>) -> Result<Value> {
    let mut retries = 0;
    loop {
        match attempt() {
            Err(error) if error.retryable_conflict() && retries < 3 => retries += 1,
            result => return result,
        }
    }
}

fn prepare_offer(
    engine: &Engine,
    request: &PlatformToolRequest,
    validate_request: impl FnOnce(&Value) -> Result<Option<OfferBasis>>,
) -> Result<PreparedOffer> {
    let source = project(engine)?;
    let spec: Offer = serde_json::from_value(request.arguments.clone())
        .map_err(|e| err("invalid_params", e.to_string()))?;
    // 复用请求走 `reuse_offer`，普通发件不得夹带。
    require(
        reuse::asked(&spec)?.is_none(),
        "复用须经平台复用路径核验，不能作为普通委托发出",
    )?;
    let member = WorkflowHeaderFacts::read(engine, &request.instance_id)?;

    let step = member
        .instance
        .steps
        .iter()
        .find(|s| s.id == request.step_execution_id())
        .ok_or_else(|| err("invalid_scope", "委托须绑定原步骤"))?;
    require(
        source == request.project_id
            && member.instance.project_id == source
            && member.instance.owner_id == request.owner_id
            && request.definition.qualified_name == "workflow.delegation.offer",
        "委托项目或执行身份不符",
    )?;
    prepare_intent(engine, &member, step, spec, None, validate_request)
}

fn prepare_intent(
    engine: &Engine,
    member: &WorkflowHeaderFacts,
    step: &devdesk_domain::StepExecution,
    spec: Offer,
    service: Option<&Value>,
    validate_request: impl FnOnce(&Value) -> Result<Option<OfferBasis>>,
) -> Result<PreparedOffer> {
    let source = project(engine)?;
    let root = &member.instance.root_instance_id;
    let parent = WorkflowHeaderFacts::read(engine, root)?;
    let id = order_id(&source, root, &spec);
    let digest = configuration_hash(&(&spec, &member.record.id, &step.id));
    let result = json!({"delegation_id":id,"digest":digest,"status":"offered"});
    let command_id = format!("offer:{id}");
    if let Some(receipt) = engine.store.replay_commit(&command_id, &digest)? {
        return Ok(PreparedOffer::Replay(receipt.result));
    }
    require(
        !parent.instance.paused
            && !parent.instance.cancel_requested
            && (step.status == StepExecutionStatus::Running || service.is_some()),
        "原工作已不允许委托",
    )?;
    let rows = engine.store.read_resources(&[
        key(&format!("root:{root}")),
        key(&format!("out:{id}")),
        key(&format!("job:{id}")),
        key(&format!("parent:{}", parent.instance.owner_id)),
    ])?;
    let prior = value(&rows[0]);
    let ancestor = value(&rows[3]);
    if service.is_some() {
        require(
            ancestor.is_null(),
            "受托事项须沿原委托追问，不能另起服务调用",
        )?;
        let previous = &prior["latest_by_key"][&spec.request_key];
        require(
            previous["revision"]
                .as_u64()
                .unwrap_or_default()
                .checked_add(1)
                == Some(spec.revision),
            "服务调用从第一版开始，后继修订须逐版递增",
        )?;
    }
    let mut chain: Vec<String> =
        serde_json::from_value(ancestor["chain"].clone()).unwrap_or_default();
    chain.push(source.clone());
    let at = now();
    let remaining = prior["remaining"]
        .as_u64()
        .or_else(|| ancestor["remaining"].as_u64())
        .unwrap_or(u64::MAX);
    let expiry = ancestor["deadline"].as_u64();
    let (cost, deadline) = validate(&spec, &chain, remaining, at, expiry)?;
    let mut ticket = json!({"id":id,"source_host":"local","target_host":"local","source":source,"root":root,"member":member.record.id,
        "execution":step.id,"node":step.node_id,"plan_revision":member.instance.active_plan_revision_id,"owner":member.instance.owner_id,
        "parent":ancestor["id"],"chain":chain,"remaining":cost-1,"deadline":deadline,"digest":digest,"request":spec,
        "status":"offered","created_at":at,"events":[{"status":"offered","at":at}]});
    if let Some(binding) = service {
        ticket["service_origin"] = binding.clone();
    }
    // Check only a new offer. Replaying an admitted request must not require
    // the receiver to be online or its package to remain at the same version.
    let mut reads = rows.iter().map(version).collect::<Vec<_>>();
    if let Some(basis) = validate_request(&ticket)? {
        // This field comes only from the Host's source authority, never from
        // the delegated input. A replay keeps the original approval.
        ticket["source_basis"] = basis.value;
        reads.extend(basis.guards);
    }
    // Bounded by the root's budget. A consumer can check freshness without
    // scanning a project-wide inbox or trusting a caller-provided sequence.
    let mut latest = prior["latest_by_key"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let mut pending = prior["pending"].as_array().cloned().unwrap_or_default();
    if let Some(previous) = latest.get(&spec.request_key) {
        require(
            previous["entry"] == spec.entry
                && previous["revision"]
                    .as_u64()
                    .is_some_and(|v| v < spec.revision),
            "同一请求不得更换入口或覆盖更高修订",
        )?;
        let previous_id = previous["id"]
            .as_str()
            .ok_or_else(|| err("storage", "前一委托标识不完整"))?;
        let previous_row = engine
            .store
            .read_resources(&[key(&format!("out:{previous_id}"))])?
            .remove(0);
        let previous_ticket = value(&previous_row);
        // Re-issuing after the receiver stopped must not turn the stop into new
        // requirements: the receiver's planner treats request text as work to do.
        // A newly signed definition is a new basis, not a re-issue: its request
        // carries the corrected content.
        if is_stopped(&previous_ticket) && same_signed_basis(&previous_ticket, &ticket) {
            require(
                same_signed_request(&previous_ticket["request"]["data"], &spec.data),
                format!(
                    "重新委托须沿用原已签请求内容，只有 request_revision 可以变化；停止原因留在原委托回执，不要写进请求。与上一修订不同的字段：{}。请用 query.workflow_delegation 读取原委托，把 request.data 原样填入，改法写进 data.previous_attempt（只含 stopped_because 和 how_to_fix 两段文本）",
                    changed_fields(&previous_ticket["request"]["data"], &spec.data)
                ),
            )?;
        }
        if pending.contains(&previous["id"]) {
            let defect = &spec.data["repair_of"];
            require(
                previous_ticket["request"]["destination"] == spec.destination
                    && previous["entry"] == spec.entry
                    && (matches!(
                        previous_ticket["status"].as_str(),
                        Some("cancelled" | "rejected" | "failed")
                    ) || (previous_ticket["status"] == "reported"
                        && defect["delegation_id"] == previous_id
                        && defect["report_digest"] == previous_ticket["report_digest"])),
                "前一委托仍在执行或缺少明确的退修依据",
            )?;
            reads.push(version(&previous_row));
            pending.retain(|t| t != &previous["id"]);
        }
    }
    latest.insert(
        spec.request_key.clone(),
        json!({"id":id,"revision":spec.revision,"entry":spec.entry}),
    );
    if service.is_some() {
        latest.get_mut(&spec.request_key).unwrap()["node"] = json!(step.node_id);
        latest.get_mut(&spec.request_key).unwrap()["member"] = json!(member.record.id);
    }
    pending.push(json!(id));
    reads.push(version(&parent.header));
    if root != &member.record.id {
        reads.push(version(&member.header))
    }
    let step_row = crate::workflow_resources::WorkflowResources::read(
        engine.store.as_ref(),
        &member.record.id,
        &step.id,
    )?;
    if configuration_hash(&step_row.execution) != configuration_hash(step) {
        return Err(err("revision_conflict", "原执行版本发生变化"));
    }
    reads.push(version(&step_row.step));
    let commit = PreparedChangeSet {
        command_id,
        fingerprint: digest,
        read_set: ReadSet::new(reads)?,
        changes: vec![
            put(
                &rows[0],
                json!({"pending":pending,"remaining":remaining-cost,"latest_by_key":latest}),
            ),
            put(&rows[1], ticket),
            put(&rows[2], json!(id)),
        ],
        result,
        time: at as i64,
    };
    Ok(PreparedOffer::Commit(Box::new(commit)))
}

/// Observe exactly the pending set of this root, including new offers racing
/// a wait. A project-wide inbox would let unrelated tickets wake the manager.
fn pending_tickets(engine: &Engine, root: &str) -> Result<(Vec<ResourceVersion>, Vec<Value>)> {
    let row = engine
        .store
        .read_resources(&[key(&format!("root:{root}"))])?
        .remove(0);
    let mut reads = vec![version(&row)];
    let data = value(&row);
    let keys = data["pending"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|id| {
            let id = id
                .as_str()
                .ok_or_else(|| err("storage", "委托等待标识损坏"))?;
            Ok(key(&format!("out:{id}")))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut tickets = Vec::new();
    if !keys.is_empty() {
        for ticket in engine.store.read_resources(&keys)? {
            let data = value(&ticket);
            require(data["root"] == root, "委托等待不属于当前根工作")?;
            tickets.push(data);
            reads.push(version(&ticket));
        }
    }
    Ok((reads, tickets))
}

/// The in-flight delegations a plan change would cut off: pending tickets issued by a step
/// the change affects. Read-only, for the preview; the change itself is decided elsewhere.
pub(crate) fn affected_by_plan_change(
    engine: &Engine,
    root: &str,
    steps: &[StepExecution],
    affected: &BTreeSet<String>,
) -> Result<Vec<Value>> {
    let (_, tickets) = pending_tickets(engine, root)?;
    Ok(tickets_cut_off(steps, affected, &tickets))
}

fn tickets_cut_off(
    steps: &[StepExecution],
    affected: &BTreeSet<String>,
    tickets: &[Value],
) -> Vec<Value> {
    let issuers: BTreeSet<&str> = steps
        .iter()
        .filter(|step| affected.contains(&step.step))
        .map(|step| step.id.as_str())
        .collect();
    tickets
        .iter()
        .filter(|t| t["execution"].as_str().is_some_and(|e| issuers.contains(e)))
        .map(|t| {
            json!({"id":t["id"],"request_key":t["request"]["request_key"],"entry":t["request"]["entry"],
                "destination":t["request"]["destination"],"revision":t["request"]["revision"],
                "status":t["status"],"execution":t["execution"]})
        })
        .collect()
}

/// An opted-in join and its dispatch commit must agree on every report.
pub(crate) fn report_guard(engine: &Engine, root: &str) -> Result<Vec<ResourceVersion>> {
    let (reads, tickets) = pending_tickets(engine, root)?;
    for ticket in tickets {
        require_report(&ticket, root, now())?;
    }
    Ok(reads)
}

fn is_stopped(ticket: &Value) -> bool {
    matches!(
        ticket["status"].as_str(),
        Some("failed" | "cancelled" | "rejected" | "expired")
    )
}

/// The request content a receiver was signed on: everything except the revision counter.
/// A re-issued request keeps the signed content. Besides its revision counter it
/// may only add `previous_attempt`: why the last revision stopped and how the
/// delegating side wants it fixed, kept apart from the requirements so the
/// receiver reads it as a hint, not as new work.
/// The delegation as an agent reads it: files a test case submits are named by
/// `name` and `sha256`; their content (kept in the contract for the trial) is
/// left out, so a query never carries whole images into a conversation.
fn without_file_content(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| key.as_str() != "content_base64")
                .map(|(key, item)| (key.clone(), without_file_content(item)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_file_content).collect()),
        other => other.clone(),
    }
}

#[test]
fn a_delegation_query_names_case_files_without_their_content() {
    let basis = json!({"acceptance_criteria":{"verification":{"cases":[{"files":[
        {"name":"a.png","sha256":"s","content_base64":"QUFB"}]}]}}});
    let seen = without_file_content(&basis);
    assert_eq!(
        seen["acceptance_criteria"]["verification"]["cases"][0]["files"][0],
        json!({"name":"a.png","sha256":"s"})
    );
}

/// Whether two tickets delegate the same signed definition (or neither names one).
fn same_signed_basis(previous: &Value, next: &Value) -> bool {
    previous["source_basis"]["confirmation_id"] == next["source_basis"]["confirmation_id"]
}

fn same_signed_request(previous: &Value, next: &Value) -> bool {
    let strip = |data: &Value| {
        let mut data = data.clone();
        if let Some(object) = data.as_object_mut() {
            object.remove("request_revision");
            object.remove("previous_attempt");
        }
        data
    };
    strip(previous) == strip(next)
        && next.get("previous_attempt").is_none_or(|attempt| {
            attempt.as_object().is_some_and(|fields| {
                fields
                    .keys()
                    .all(|k| matches!(k.as_str(), "stopped_because" | "how_to_fix"))
                    && fields
                        .values()
                        .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
            })
        })
}

/// Names the fields of a re-issued request that no longer say what was signed.
fn changed_fields(previous: &Value, next: &Value) -> String {
    let keys: BTreeSet<&String> = [previous, next]
        .into_iter()
        .filter_map(Value::as_object)
        .flat_map(|fields| fields.keys())
        .collect();
    keys.into_iter()
        .filter(|key| *key != "request_revision" && previous.get(*key) != next.get(*key))
        .map(|key| format!("data.{key}"))
        .collect::<Vec<_>>()
        .join("、")
}

fn reissuable(ticket: &Value, root: &str, execution: &str) -> bool {
    ticket["execution"] == execution && ticket["root"] == root && is_stopped(ticket)
}

/// Whether `execution` issued the latest request of its key and that request
/// stopped without a usable delivery. Only then may the issuing step be run
/// again, so a new revision replaces the stopped one on the same H1 and grant.
pub(crate) fn stopped_origin(
    engine: &Engine,
    root: &str,
    execution: &str,
) -> Result<Option<Vec<ResourceVersion>>> {
    let row = engine
        .store
        .read_resources(&[key(&format!("root:{root}"))])?
        .remove(0);
    let mut reads = vec![version(&row)];
    let index = value(&row);
    let Some(latest) = index["latest_by_key"].as_object() else {
        return Ok(None);
    };
    for item in latest.values() {
        let Some(id) = item["id"].as_str() else {
            continue;
        };
        let ticket = engine
            .store
            .read_resources(&[key(&format!("out:{id}"))])?
            .remove(0);
        let data = value(&ticket);
        if reissuable(&data, root, execution) {
            reads.push(version(&ticket));
            return Ok(Some(reads));
        }
    }
    Ok(None)
}

/// Whether every delegation this root issued has been signed off and none is outstanding.
/// Only then has a join step done its job, so a plan change may amend the join's own call.
pub(crate) fn all_accepted(engine: &Engine, root: &str) -> Result<bool> {
    let row = engine
        .store
        .read_resources(&[key(&format!("root:{root}"))])?
        .remove(0);
    let index = value(&row);
    if index["pending"].as_array().is_some_and(|p| !p.is_empty()) {
        return Ok(false);
    }
    let ids = index["latest_by_key"]
        .as_object()
        .into_iter()
        .flat_map(|latest| latest.values())
        .map(|item| {
            item["id"]
                .as_str()
                .map(|id| key(&format!("out:{id}")))
                .ok_or_else(|| err("storage", "委托缺少编号"))
        })
        .collect::<Result<Vec<_>>>()?;
    if ids.is_empty() {
        return Ok(true);
    }
    Ok(engine
        .store
        .read_resources(&ids)?
        .iter()
        .all(|row| value(row)["status"] == "accepted"))
}

/// Observe only changes that require a manager decision. In particular,
/// routine progress inside a delegated workflow must not launch model turns.
pub(crate) fn watch(engine: &Engine, root: &str) -> Result<(Vec<ResourceVersion>, Vec<Value>)> {
    let (reads, tickets) = pending_tickets(engine, root)?;
    Ok((reads, tickets.iter().map(wait_state).collect()))
}

/// The ticket a manager of `root` names as what it waits for. Its changes already reach that
/// manager as `delegation_update`; this only confirms the ticket is one of its own.
pub(crate) fn wait_target(
    engine: &Engine,
    root: &str,
    id: &str,
) -> Result<Option<ResourceVersion>> {
    let row = engine
        .store
        .read_resources(&[key(&format!("out:{id}"))])?
        .remove(0);
    if row.value.is_none() {
        return Ok(None);
    }
    require(value(&row)["root"] == root, "等待的委托不属于当前根实例")?;
    Ok(Some(version(&row)))
}

/// Records what holds this ticket up: the platform could not hand it over, or the recipient's
/// manager stopped. The ticket keeps its status, since the same work goes on once that is
/// over, but whoever waits for it learns the reason. The same reason again changes nothing.
pub fn report_held_up(
    engine: &Engine,
    record: &ExtensionRecord,
    code: &str,
    message: &str,
) -> Result<ExtensionRecord> {
    let status = record.value["status"]
        .as_str()
        .ok_or_else(|| err("storage", "委托缺少状态"))?;
    update(
        engine,
        record,
        status,
        json!({(HELD_UP):{"code":code,"message":message}}),
    )
}

fn wait_state(ticket: &Value) -> Value {
    let status = match ticket["status"].as_str() {
        Some("offered" | "received" | "admitted" | "starting" | "running" | "answer_pending") => {
            "in_flight"
        }
        Some(other) => other,
        None => "unknown",
    };
    let mut state = json!({"id":ticket["id"],"execution":ticket["execution"],"status":status,
        "service":ticket["service_origin"]["service"],"question":ticket["question"]["id"],"report":(status=="reported").then_some(&ticket["report_digest"])});
    // Absent rather than null: waits registered before this field compare equal.
    if ticket[HELD_UP].is_object() {
        state[HELD_UP] = ticket[HELD_UP].clone();
    }
    state
}

pub(crate) fn waiting_for_recipient(watches: &[Value], id: &str) -> bool {
    let mut matching = watches
        .iter()
        .filter(|item| item["execution"] == id)
        .peekable();
    matching.peek().is_some() && matching.all(|item| item["status"] == "in_flight")
}

fn require_report(ticket: &Value, root: &str, at: u64) -> Result<()> {
    require(ticket["root"] == root, "委托等待不属于当前根工作")?;
    let status = ticket["status"].as_str().unwrap_or("unknown");
    if status != "reported" || !within_deadline(ticket, at) {
        let id = ticket["id"].as_str().unwrap_or_default();
        return Err(err(
            "delegation_pending",
            format!("委托 {id} 状态 {status}，需等待有效回报或处理异常后再派发"),
        ));
    }
    require(
        ticket["report"]["status"] == "completed"
            && ticket["report_digest"] == configuration_hash(&ticket["report"]),
        "委托回报未完成或摘要不一致",
    )
}

pub fn require_settled(engine: &Engine, root: &str) -> Result<()> {
    completion_guard(engine, root).map(|_| ())
}

pub(crate) fn completion_guard(engine: &Engine, root: &str) -> Result<ResourceVersion> {
    let row = engine
        .store
        .read_resources(&[key(&format!("root:{root}"))])?
        .remove(0);
    if value(&row)["pending"]
        .as_array()
        .is_some_and(|ids| !ids.is_empty())
    {
        return Err(err("delegation_pending", "受托工作尚未签收，不能完成"));
    }
    Ok(version(&row))
}

// The receiver can already have advanced to running before a retry arrives.
// Return the admission as committed, independent of the live observation.
pub fn admission_receipt(
    engine: &Engine,
    key: &str,
    expected: u64,
    patch: &Value,
) -> Result<Option<Value>> {
    Ok(engine
        .store
        .replay_commit(
            &format!("admit:{key}:{expected}"),
            &configuration_hash(patch),
        )?
        .and_then(|saved| saved.result.get("admission").cloned()))
}

pub fn update(
    engine: &Engine,
    record: &ExtensionRecord,
    status: &str,
    patch: Value,
) -> Result<ExtensionRecord> {
    let mut next = record.value.clone();
    require(
        !matches!(
            next["status"].as_str(),
            Some("accepted" | "cancelled" | "rejected")
        ),
        "已终结的委托不可修改",
    )?;
    let map = next
        .as_object_mut()
        .ok_or_else(|| err("storage", "委托损坏"))?;
    for (k, v) in patch
        .as_object()
        .ok_or_else(|| err("invalid_params", "缺少变更"))?
    {
        require(
            !matches!(
                k.as_str(),
                "id" | "chain"
                    | "source"
                    | "service_origin"
                    | "source_basis"
                    | "request"
                    | "digest"
                    | "root"
                    | "execution"
                    | "events"
            ),
            "不可更改委托来源",
        )?;
        map.insert(k.clone(), v.clone());
    }
    if next == record.value && next["status"] == status {
        return Ok(record.clone());
    }
    thread::record(&mut next);
    if next["status"] != status
        && patch.get(HELD_UP).is_none()
        && let Some(ticket) = next.as_object_mut()
    {
        // The ticket moved on, so what held it up is over.
        ticket.remove(HELD_UP);
    }
    next["status"] = json!(status);
    let events = next["events"]
        .as_array_mut()
        .ok_or_else(|| err("storage", "缺少委托事件"))?;
    events.push(json!({"status":status,"at":now(),"prior_revision":record.revision,"patch_digest":configuration_hash(&patch)}));
    if status == "ready" {
        // Automatic admission is atomic with receive(). A later human
        // admission must guard the same entry revision and sender authority
        // in the ticket write, including revocation between read and commit.
        let original = &record.value;
        let name = original["request"]["entry"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "缺少委托入口"))?;
        let rows = engine
            .store
            .read_resources(&[key(&record.key), key(&format!("entry:{name}"))])?;
        let at = now();
        require(
            record.key.starts_with("in:")
                && rows[0].revision == record.revision
                && value(&rows[0]) == *original
                && original["request"]["destination"] == project(engine)?
                && may_admit(original, &value(&rows[1]), rows[1].revision, at),
            "入口授权已改变、委托逾期或接单版本不符",
        )?;
        let admission = ExtensionRecord {
            value: next,
            revision: record.revision + 1,
            updated_at: at as i64,
            ..record.clone()
        };
        let saved = engine.store.commit_changes(&PreparedChangeSet {
            command_id: format!("admit:{}:{}", record.key, record.revision),
            fingerprint: configuration_hash(&patch),
            read_set: ReadSet::new(rows.iter().map(version).collect())?,
            changes: vec![put(&rows[0], admission.value.clone())],
            result: json!({"id":original["id"],"admission":admission}),
            time: at as i64,
        })?;
        return serde_json::from_value(saved.result["admission"].clone())
            .map_err(|_| err("storage", "接单回执损坏"));
    }
    engine
        .store
        .extension_state_put(NAMESPACE, &record.key, Some(record.revision), &next)
}

fn may_admit(ticket: &Value, entry: &Value, version: u64, at: u64) -> bool {
    ticket["status"] == "received"
        && within_deadline(ticket, at)
        && ticket["entry_version"] == version
        && ticket["request"]["entry"] == entry["name"]
        && entry["automatic"] == false
        && entry["sources"]
            .as_array()
            .is_some_and(|s| s.contains(&ticket["source"]))
}

pub fn receive(
    engine: &Engine,
    offer: &Value,
    entry: &ExtensionRecord,
    owner: &str,
) -> Result<ExtensionRecord> {
    let id = offer["id"]
        .as_str()
        .ok_or_else(|| err("invalid_params", "缺少委托编号"))?;
    require(
        offer["request"]["destination"] == project(engine)?
            && offer["request"]["entry"] == entry.value["name"]
            && entry.value["sources"]
                .as_array()
                .is_some_and(|s| s.contains(&offer["source"])),
        "入口或来源未授权",
    )?;
    let local = format!("in:{id}");
    if let Some(prior) = get(engine, &local)? {
        require(
            prior.value["digest"] == offer["digest"]
                && prior.value["entry_version"] == entry.revision,
            "受理版本或输入冲突",
        )?;
        return Ok(prior);
    }
    let rows = engine.store.read_resources(&[
        key(&local),
        key(&format!("parent:{owner}")),
        key(&entry.key),
    ])?;
    require(
        rows[2].revision == entry.revision && rows[1].value.is_none(),
        "委托入口版本或工作归属冲突",
    )?;
    let mut next = offer.clone();
    next["target_owner"] = json!(owner);
    next["entry_version"] = json!(entry.revision);
    next["status"] = if entry.value["automatic"] == true {
        json!("ready")
    } else {
        json!("received")
    };
    let commit = PreparedChangeSet {
        command_id: format!("receive:{id}"),
        fingerprint: configuration_hash(&(&offer["digest"], entry.revision)),
        changes: vec![
            put(&rows[0], next),
            put(
                &rows[1],
                json!({"id":id,"chain":offer["chain"],"deadline":offer["deadline"],"remaining":offer["remaining"]}),
            ),
        ],
        read_set: ReadSet::new(rows.iter().map(version).collect())?,
        result: json!({"id":id}),
        time: now() as i64,
    };
    engine.store.commit_changes(&commit)?;
    item(engine, &local)
}

/// Whether the step that issued `ticket` is still part of the active plan. A plan
/// revision that keeps the issuing node leaves its tickets alone; only removing or
/// replacing that step (a new execution under the same node counts as replaced) stops
/// them. A plan change carries an unchanged execution forward under its own id (its
/// `plan_revision_id` stays the older one), so the id is what identifies it. Tickets
/// without a recorded node (issued before tickets carried one) keep the strict rule:
/// the plan revision must be the same.
pub fn issuer_alive(instance: &crate::ConfiguredWorkflowInstance, ticket: &Value) -> bool {
    issuer_in_plan(&instance.active_plan_revision_id, &instance.steps, ticket)
}

fn issuer_in_plan(current: &str, steps: &[StepExecution], ticket: &Value) -> bool {
    if ticket["plan_revision"] == current {
        return true;
    }
    let Some(node) = ticket["node"].as_str().filter(|node| !node.is_empty()) else {
        return false;
    };
    let member = ticket["member"].as_str();
    let execution = ticket["execution"].as_str();
    steps.iter().any(|step| {
        step.node_id == node
            && execution == Some(step.id.as_str())
            && member.is_none_or(|member| step.workflow_instance_id == member)
    })
}

fn active_execution_matches(
    engine: &Engine,
    active: &WorkflowHeaderFacts,
    target_execution: &str,
) -> Result<(bool, Vec<ResourceVersion>)> {
    if target_execution.is_empty() {
        return Ok((false, Vec::new()));
    }
    if active
        .instance
        .steps
        .iter()
        .any(|s| s.id == target_execution)
    {
        return Ok((true, Vec::new()));
    }
    let mut guards = Vec::new();
    for step in &active.instance.steps {
        if step.plan_revision_id != active.instance.active_plan_revision_id {
            continue;
        }
        let mut previous = step.retry_of.clone();
        let mut seen = BTreeSet::new();
        while let Some(id) = previous {
            if !seen.insert(id.clone()) || seen.len() > 32 {
                break;
            }
            let history = one(engine.store.as_ref(), "workflow_history_source", &id)?;
            if history.value.is_none() {
                break;
            }
            let record = restored(engine, &history)?;
            if record.r#type != "workflow_execution_history" || !record.immutable {
                break;
            }
            let old: StepExecution =
                serde_json::from_value(engine.store.restore_runtime_value(&record.data)?)
                    .map_err(|e| err("storage", e.to_string()))?;
            if old.workflow_instance_id != step.workflow_instance_id
                || old.node_id != step.node_id
                || old.round != step.round
                || old.plan_revision_id != step.plan_revision_id
            {
                break;
            }
            guards.push(version(&history));
            if old.id == target_execution {
                return Ok((true, guards));
            }
            previous = old.retry_of;
        }
    }
    Ok((false, guards))
}

/// Reattach observation to a recovered execution on an older Host. No new
/// request, budget, owner, material handoff or workflow launch is permitted.
pub fn resume_observation(
    engine: &Engine,
    record: &ExtensionRecord,
    subject: &str,
    receipt: Value,
    reason: &str,
) -> Result<Value> {
    let original = &record.value;
    let field = |k: &str| {
        original[k]
            .as_str()
            .ok_or_else(|| err("storage", "缺少委托来源"))
    };
    let id = field("id")?;
    let root = field("root")?;
    let rows = engine.store.read_resources(&[
        key(&format!("out:{id}")),
        key(&format!("root:{root}")),
        key(&format!("job:{id}")),
    ])?;
    let active = WorkflowHeaderFacts::read(engine, field("member")?)?;
    let (execution_active, retry_guards) = active_execution_matches(
        engine,
        &active,
        original["execution"].as_str().unwrap_or(""),
    )?;
    let at = now();
    require(
        rows[0].revision == record.revision
            && value(&rows[0]) == *original
            && original["status"] == "failed"
            && original["report"]["status"] == "failed"
            && original["source"] == project(engine)?
            && within_deadline(original, at)
            && value(&rows[1])["pending"]
                .as_array()
                .is_some_and(|items| items.contains(&original["id"]))
            && active.instance.root_instance_id == root
            && issuer_alive(&active.instance, original)
            && !active.instance.paused
            && !active.instance.cancel_requested
            && execution_active,
        "委托已过期、被取代或原工作状态不允许续接",
    )?;
    let mut next = original.clone();
    next["status"] = json!("running");
    next["operator_command"] = receipt;
    next["diagnostic"] = Value::Null;
    let events = next["events"]
        .as_array_mut()
        .ok_or_else(|| err("storage", "缺少委托事件"))?;
    events.push(json!({"status":"running","at":at,"prior_revision":record.revision,"prior_digest":original["report_digest"],"resumed_by":subject,"reason":reason}));
    let mut reads = rows.iter().map(version).collect::<Vec<_>>();
    reads.push(version(&active.header));
    reads.extend(retry_guards);
    let change = PreparedChangeSet {
        command_id: format!("observe:{id}:{}", record.revision),
        fingerprint: configuration_hash(&next["operator_command"]),
        read_set: ReadSet::new(reads)?,
        changes: vec![put(&rows[0], next), put(&rows[2], json!(id))],
        result: json!({"id":id}),
        time: at as i64,
    };
    engine.store.commit_changes(&change)?;
    Ok(json!(item(engine, &record.key)?))
}

pub fn review(
    engine: &Engine,
    id: &str,
    expected: u64,
    subject: &str,
    report_digest: &str,
) -> Result<Value> {
    review_report(engine, id, expected, subject, report_digest, None)
}

/// A controller can accept only its own root's exact completed report. It
/// never obtains the project-wide operator grant or a human decision identity.
pub(crate) struct Adoption<'a> {
    pub root: &'a str,
    pub project: &'a str,
    pub authority: ReadSet,
    pub action: String,
    pub fingerprint: String,
}

fn validate_adoption(ticket: &Value, root: &str, project: &str) -> Result<()> {
    let report = &ticket["report"];
    require(
        ticket["source"] == project
            && ticket["root"] == root
            && report["root"]
                .as_str()
                .is_some_and(|r| !r.is_empty() && ticket["target_root"] == r)
            && (if ticket["service_origin"].is_object() {
                report["kind"] == "domain.service"
                    && report["service"] == ticket["service_origin"]["service"]
                    && report["version"] == ticket["service_origin"]["version"]
                    && report["request_id"] == ticket["target_root"]
                    && report["revision"].as_u64().is_some_and(|r| r > 0)
                    && report["result_digest"] == configuration_hash(&report["result"])
            } else {
                report["outputs"].as_object().is_some_and(|ports| {
                    !ports.is_empty()
                        && ports.values().all(|p| {
                            ["execution_id", "output_id", "input_digest"]
                                .iter()
                                .all(|k| p[*k].as_str().is_some_and(|s| !s.is_empty()))
                        })
                })
            })
            && ticket["report_digest"] == configuration_hash(report),
        "委托回报缺少本根流程的可核验交付",
    )
}

pub(crate) fn review_report(
    engine: &Engine,
    id: &str,
    expected: u64,
    subject: &str,
    report_digest: &str,
    adoption: Option<Adoption<'_>>,
) -> Result<Value> {
    let record = item(engine, &format!("out:{id}"))?;
    let original = &record.value;
    let root = original["root"]
        .as_str()
        .ok_or_else(|| err("storage", "委托根缺失"))?;
    let rows = engine.store.read_resources(&[
        key(&record.key),
        key(&format!("root:{root}")),
        key(&format!("job:{id}")),
    ])?;
    let (command_id, fingerprint) = if let Some(a) = &adoption {
        validate_adoption(original, a.root, a.project)?;
        (a.action.clone(), a.fingerprint.clone())
    } else {
        (
            format!("review:{id}:{expected}"),
            configuration_hash(&(subject, report_digest)),
        )
    };
    if let Some(receipt) = engine.store.replay_commit(&command_id, &fingerprint)? {
        return Ok(receipt.result);
    }
    require(
        record.revision == expected
            && rows[0].revision == expected
            && original["status"] == "reported"
            && original["report"]["status"] == "completed"
            && original["report_digest"] == report_digest
            && within_deadline(original, now()),
        "回报版本、时限或执行状态不允许签收",
    )?;
    let active = WorkflowHeaderFacts::read(engine, original["member"].as_str().unwrap_or(""))?;
    let (execution_active, retry_guards) = active_execution_matches(
        engine,
        &active,
        original["execution"].as_str().unwrap_or(""),
    )?;
    require(
        issuer_alive(&active.instance, original)
            && !active.instance.cancel_requested
            && !active.instance.paused
            && execution_active,
        "原工作已修订或暂停，不能采用",
    )?;
    let mut next = original.clone();
    next["status"] = json!("accepted");
    next["reviewer"] = json!(subject);
    next["accepted_at"] = json!(now());
    let mut gate = value(&rows[1]);
    require(
        gate["pending"]
            .as_array()
            .is_some_and(|items| items.contains(&json!(id))),
        "委托已被后继修订取代",
    )?;
    gate["pending"]
        .as_array_mut()
        .ok_or_else(|| err("storage", "缺少委托等待"))?
        .retain(|k| k != id);
    let mut guards = rows.iter().map(version).collect::<Vec<_>>();
    guards.push(version(&active.header));
    guards.extend(retry_guards);
    // A manager can finish its Turn before registering a ticket watch. Publish
    // the transition in the source root's durable stream in the very same commit.
    let event = ResourceKey::new("event_entry", format!("delegation-accepted:{id}"));
    guards.push(ResourceVersion {
        resource: event.clone(),
        revision: 0,
    });
    let detail = json!({
        "root_instance_id":root, "instance_id":active.record.id,
        "change":{"kind":"delegation.accepted","delegation_id":id,
            "execution_id":original["execution"],"report_digest":report_digest}
    });
    let commit = PreparedChangeSet {
        command_id,
        fingerprint,
        read_set: match &adoption {
            Some(a) => a.authority.clone().merge(guards)?,
            None => ReadSet::new(guards)?,
        },
        changes: vec![
            put(&rows[0], next.clone()),
            put(&rows[1], gate),
            ResourceChange {
                resource: event,
                value: json!({"target":active.record.id,"kind":"workflow.runtime",
                    "time":next["accepted_at"],"detail":detail.to_string()}),
            },
            // Keep the delivery job until the receiver acknowledges adoption.
            put(&rows[2], json!(id)),
        ],
        result: if adoption.is_some() {
            json!({"delegation_id":id,"status":"accepted","report_digest":report_digest,"reviewer":subject})
        } else {
            next
        },
        time: now() as i64,
    };
    Ok(engine.store.commit_changes(&commit)?.result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_ticket_outlives_a_plan_change_that_keeps_the_step_that_issued_it() {
        let definition: devdesk_domain::StepDefinition = serde_json::from_value(json!({
            "key":"call","name":"Call","node_id":"node-1","stage":"do","executor":{"type":"agent"}}))
        .unwrap();
        let kept = crate::workflow_start::queued_execution(
            "member",
            "workflow:1",
            &definition,
            "exec-1".into(),
            "/work".into(),
        );
        let mut replaced = kept.clone();
        replaced.id = "exec-2".into();
        let ticket = json!({"plan_revision":"plan-1","member":"member","node":"node-1","execution":"exec-1"});

        // Same plan: alive, whatever the steps are.
        assert!(issuer_in_plan("plan-1", &[], &ticket));
        // A later plan that carries the same execution forward under its own id.
        assert!(issuer_in_plan(
            "plan-2",
            std::slice::from_ref(&kept),
            &ticket
        ));
        // The issuing step was replaced by a new execution of the same node, or removed.
        assert!(!issuer_in_plan(
            "plan-2",
            std::slice::from_ref(&replaced),
            &ticket
        ));
        assert!(!issuer_in_plan("plan-2", &[], &ticket));
        // A step of another instance with the same node and id is not the issuer.
        let mut foreign = kept.clone();
        foreign.workflow_instance_id = "other".into();
        assert!(!issuer_in_plan("plan-2", &[foreign], &ticket));
        // A ticket from before tickets recorded their node keeps the strict rule.
        let old = json!({"plan_revision":"plan-1","member":"member","execution":"exec-1"});
        assert!(issuer_in_plan("plan-1", &[], &old));
        assert!(!issuer_in_plan("plan-2", std::slice::from_ref(&kept), &old));
    }
    #[test]
    fn a_plan_preview_names_only_the_pending_tickets_of_affected_steps() {
        let definition = |key: &str| -> devdesk_domain::StepDefinition {
            serde_json::from_value(json!({"key":key,"name":key,"node_id":format!("n-{key}"),
                "stage":"do","executor":{"type":"agent"}}))
            .unwrap()
        };
        let step = |key: &str, id: &str| {
            crate::workflow_start::queued_execution(
                "member",
                "workflow:1",
                &definition(key),
                id.into(),
                "/work".into(),
            )
        };
        let steps = [step("implement", "exec-1"), step("review", "exec-2")];
        let ticket = |id: &str, execution: &str, key: &str| {
            json!({"id":id,"execution":execution,"status":"accepted",
                "request":{"request_key":key,"entry":"sdk.domain-package.v2","destination":"p","revision":2}})
        };
        let tickets = [
            ticket("t1", "exec-1", "daily"),
            ticket("t2", "exec-2", "other"),
        ];
        let hit = |keys: &[&str]| {
            let affected = keys.iter().map(|k| k.to_string()).collect();
            tickets_cut_off(&steps, &affected, &tickets)
        };
        assert!(
            hit(&[]).is_empty(),
            "a change that touches neither step cuts nothing"
        );
        let cut = hit(&["implement"]);
        assert_eq!(cut.len(), 1);
        assert_eq!(cut[0]["id"], "t1");
        assert_eq!(cut[0]["request_key"], "daily");
        assert_eq!(cut[0]["revision"], 2);
        assert_eq!(hit(&["implement", "review"]).len(), 2);
        assert!(hit(&["unrelated"]).is_empty());
    }
    #[test]
    fn offer_rechecks_conflicts_without_reissuing_ambiguous_effects() {
        let mut reads = 0;
        let value = retry_offer(|| {
            reads += 1;
            if reads == 1 {
                return Err(err("revision_conflict", "step changed").technical_not_applied());
            }
            Ok(json!({"delegation_id":"same"}))
        })
        .unwrap();
        assert_eq!(reads, 2);
        assert_eq!(value["delegation_id"], "same");

        for (error, expected) in [
            (err("revision_conflict", "persistent contention"), 4),
            (
                err("revision_conflict", "uncertain commit").technical_unknown(),
                1,
            ),
            (err("invalid_scope", "replaced execution"), 1),
        ] {
            let mut reads = 0;
            let returned = retry_offer(|| {
                reads += 1;
                Err(error.clone())
            })
            .unwrap_err();
            assert_eq!(reads, expected);
            assert_eq!(returned.code, error.code);
        }
    }

    #[test]
    fn controller_adoption_is_bound_to_the_exact_local_report() {
        let report = json!({"root":"target","outputs":{"result":{
            "execution_id":"exec","output_id":"result","input_digest":"frozen"}}});
        let mut ticket = json!({"source":"p","root":"local","target_root":"target",
            "report_digest":configuration_hash(&report),"report":report});
        assert!(validate_adoption(&ticket, "local", "p").is_ok());
        assert!(validate_adoption(&ticket, "other", "p").is_err());
        assert!(validate_adoption(&ticket, "local", "other").is_err());
        ticket["report"]["outputs"]["result"]["output_id"] = json!("changed");
        assert!(validate_adoption(&ticket, "local", "p").is_err());
        ticket["report"]["outputs"] = json!({});
        ticket["report_digest"] = json!(configuration_hash(&ticket["report"]));
        assert!(validate_adoption(&ticket, "local", "p").is_err());
    }
    #[test]
    fn controller_adoption_checks_both_provider_identity_and_original_result() {
        let result = json!({"decision":"review"});
        let report = json!({"kind":"domain.service","status":"completed","root":"child",
            "request_id":"child","service":"provider.review","version":1,"revision":2,
            "result_digest":configuration_hash(&result),"result":result});
        let ticket = json!({"source":"project","root":"local","target_root":"child",
            "service_origin":{"service":"provider.review","version":1},
            "report_digest":configuration_hash(&report),"report":report});
        assert!(validate_adoption(&ticket, "local", "project").is_ok());
        for key in ["request_id", "service", "revision", "version", "result"] {
            let mut forged = ticket.clone();
            forged["report"][key] = json!("changed");
            forged["report_digest"] = json!(configuration_hash(&forged["report"]));
            assert!(validate_adoption(&forged, "local", "project").is_err());
        }
    }

    #[test]
    fn controller_and_step_share_only_their_root_projection() {
        let row = ExtensionRecord {
            extension_id: NAMESPACE.into(),
            key: "out:a".into(),
            value: json!({"root":"root1","request":{"request_key":"a","revision":2,
                "data":{"private":"private"}}, "status":"accepted", "report_digest":"hash","service_stop":false,"delivery":"completed"}),
            revision: 4,
            updated_at: 0,
        };
        assert!(inspect_projection("root2", &row).is_err());
        let view = inspect_projection("root1", &row).unwrap();
        assert_eq!(view["status"], "accepted");
        assert_eq!(view["report_digest"], "hash");
        assert_eq!(view["request_revision"], 2);
        assert_eq!(view["service_stop"], false);
        assert_eq!(view["delivery"], "completed");
        assert!(!view.to_string().contains("private"));
    }
    #[test]
    fn changed_requirement_keeps_only_the_sources_last_public_supplement() {
        let row = ExtensionRecord {
            extension_id: NAMESPACE.into(),
            key: "out:a".into(),
            value: json!({"root":"r","source":"origin",
                "last_answer":{"subject":"private","intent":"supplement","question_id":"q1","input":"photo",
                    "materials":[{"project_id":"origin","purpose":"input","material_id":"original"},
                        {"project_id":"target","purpose":"input","material_id":"private-copy"},
                        {"project_id":"origin","purpose":"holdout:sample","material_id":"private-oracle"}]},
                "change_request":{"subject":"private","intent":"change_requirements","question_id":"q2","input":"new scope","materials":[]}}),
            revision: 7,
            updated_at: 0,
        };
        let view = inspect_projection("r", &row).unwrap();
        assert_eq!(
            view["last_answer"]["materials"],
            json!([{"project_id":"origin","purpose":"input","material_id":"original"}])
        );
        assert_eq!(view["last_answer"]["question_id"], "q1");
        assert_eq!(view["change_request"]["question_id"], "q2");
        assert_eq!(view["change_request"]["input"], "new scope");
        assert!(!view.to_string().contains("private"));
        assert!(inspect_projection("other", &row).is_err());
    }
    #[test]
    fn only_unfinished_tickets_of_the_same_execution_defer_recovery() {
        let mut row = json!({"id":"a","execution":"work","status":"offered"});
        let first = wait_state(&row);
        row["status"] = json!("running");
        row["report_digest"] = json!("routine_progress");
        assert_eq!(first, wait_state(&row));
        assert!(waiting_for_recipient(std::slice::from_ref(&first), "work"));
        assert!(!waiting_for_recipient(
            std::slice::from_ref(&first),
            "other"
        ));
        assert!(!waiting_for_recipient(&[], "work"));
        for status in [
            "blocked",
            "failed",
            "waiting_input",
            "reported",
            "rejected",
            "expired",
        ] {
            row["status"] = json!(status);
            assert_ne!(first, wait_state(&row));
            assert!(!waiting_for_recipient(
                &[first.clone(), wait_state(&row)],
                "work"
            ));
        }
    }
    #[test]
    fn a_reissued_request_keeps_the_signed_content_and_only_its_revision_counter_changes() {
        let signed = json!({"title":"t","constraints":"c","request_revision":1,"scope":["a"]});
        assert!(same_signed_request(
            &signed,
            &json!({"title":"t","constraints":"c","request_revision":2,"scope":["a"]})
        ));
        assert!(!same_signed_request(
            &signed,
            &json!({"title":"t","constraints":"c; 先同步主干头","request_revision":2,"scope":["a"]})
        ));
        assert!(!same_signed_request(
            &signed,
            &json!({"title":"t","constraints":"c","request_revision":2,"scope":["a"],"note":"x"})
        )); // The delegating side may say why the last revision stopped and how to fix it.
        assert!(same_signed_request(
            &signed,
            &json!({"title":"t","constraints":"c","request_revision":2,"scope":["a"],
                "previous_attempt":{"stopped_because":"候选缺少 title","how_to_fix":"服务块补上 title"}})
        ));
        assert!(!same_signed_request(
            &signed,
            &json!({"title":"t","constraints":"c","request_revision":2,"scope":["a"],
                "previous_attempt":{"stopped_because":"x","new_scope":"y"}})
        ));
    }
    #[test]
    fn a_refused_reissue_names_the_fields_that_changed() {
        let signed = json!({"title":"t","constraints":"c","request_revision":1,"scope":"a"});
        let next = json!({"title":"t","constraints":"d","request_revision":2,"note":"x"});
        assert_eq!(
            changed_fields(&signed, &next),
            "data.constraints、data.note、data.scope"
        );
    }
    #[test]
    fn a_newly_signed_definition_is_a_new_basis_not_a_reissue() {
        let stopped = json!({"source_basis":{"confirmation_id":"h1-a"}});
        assert!(same_signed_basis(
            &stopped,
            &json!({"source_basis":{"confirmation_id":"h1-a"}})
        ));
        assert!(!same_signed_basis(
            &stopped,
            &json!({"source_basis":{"confirmation_id":"h1-b"}})
        ));
        assert!(same_signed_basis(&json!({}), &json!({})));
    }
    #[test]
    fn only_a_stopped_request_within_the_revision_cap_can_be_reissued() {
        let mut t =
            json!({"root":"r","execution":"implement","status":"failed","request":{"revision":1}});
        assert!(reissuable(&t, "r", "implement"));
        assert!(!reissuable(&t, "other", "implement"));
        assert!(!reissuable(&t, "r", "someone-else"));
        for status in ["cancelled", "rejected", "expired"] {
            t["status"] = json!(status);
            assert!(reissuable(&t, "r", "implement"), "{status}");
        }
        for status in [
            "offered",
            "running",
            "reported",
            "accepted",
            "cancelling",
            "waiting_input",
        ] {
            t["status"] = json!(status);
            assert!(!reissuable(&t, "r", "implement"), "{status}");
        }
        t["status"] = json!("failed");
        t["request"]["revision"] = json!(50);
        assert!(reissuable(&t, "r", "implement"));
    }
    #[test]
    fn join_requires_current_completed_report() {
        let report = json!({"status":"completed","root":"child"});
        let mut row = json!({"id":"ticket","root":"parent","status":"reported","deadline":15,"report_digest":configuration_hash(&report),"report":report});
        assert!(require_report(&row, "parent", 14).is_ok());
        assert!(require_report(&row, "parent", 15).is_err());
        assert!(require_report(&row, "other", 14).is_err());
        for state in [
            "waiting_input",
            "answer_pending",
            "blocked",
            "failed",
            "cancelled",
            "running",
        ] {
            row["status"] = json!(state);
            assert!(require_report(&row, "parent", 14).is_err());
        }
        row["status"] = json!("reported");
        row["report"]["root"] = json!("substitute");
        assert!(require_report(&row, "parent", 14).is_err());
    }

    fn request() -> Offer {
        serde_json::from_value(json!({"destination":"b","entry":"work","request_key":"key","revision":1,"data":{"title":"example"}})).unwrap()
    }
    #[test]
    fn manual_admission_does_not_survive_revocation_regrant_or_expiry() {
        let ticket = json!({"status":"received","entry_version":2,"source":"sender","deadline":9,"request":{"entry":"proof"}});
        let mut entry = json!({"name":"proof","sources":["sender"],"automatic":false});
        assert!(may_admit(&ticket, &entry, 2, 8));
        assert!(!may_admit(&ticket, &entry, 3, 8));
        assert!(!may_admit(&ticket, &entry, 2, 9));
        entry["sources"] = json!(["other"]);
        assert!(!may_admit(&ticket, &entry, 2, 8));
    }
    #[test]
    fn stable_key_never_aliases_revision_or_ancestor() {
        let mut r = request();
        let a = order_id("a", "r", &r);
        r.data["title"] = json!("new");
        assert_eq!(a, order_id("a", "r", &r));
        r.revision += 1;
        assert_ne!(a, order_id("a", "r", &r));
        assert_ne!(order_id("a", "s", &r), order_id("a", "r", &r));
    }
    #[test]
    fn delegation_caps_budget_deadline_and_scope() {
        let mut r = request();
        assert_eq!(
            validate(&r, &["a".into()], 1, 1, Some(10)).unwrap(),
            (1, Some(10))
        );
        assert!(validate(&r, &["b".into()], 1, 1, Some(10)).is_err());
        // no depth limit: a long chain not containing the destination is fine
        assert!(validate(&r, &vec!["a".into(); 9], 1, 1, Some(10)).is_ok());
        r.budget = Some(3);
        assert!(validate(&r, &[], 2, 1, Some(10)).is_err());
        assert_eq!(
            validate(&r, &[], 3, 1, None).unwrap().1,
            None,
            "no deadline of the platform's own"
        );
        r.deadline = Some(11);
        assert!(validate(&r, &[], 3, 1, Some(10)).is_err());
        r.deadline = Some(1);
        assert!(validate(&r, &[], 3, 1, Some(10)).is_err());
        r.deadline = None;
        r.target_host = Some("remote".into());
        assert!(validate(&r, &[], 3, 1, Some(10)).is_err());
    }
}
