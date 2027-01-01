//! Troubles the platform found by itself, and what the operator may decide about them.
//! Discovery, diagnosis and automatic repair stay with the Host. This only reads their
//! records and prepares the same operator commands the improvement pages send.
use super::*;
use crate::workspace::RequestOrigin;
use devdesk_domain::RsiPreferences;

const QUERY: &str = "query.workflow_improvement";
const DECIDE: &str = "workflow.improvement.experience";
const CONFIGURE: &str = "workflow.improvement.configure";
const VIEWS: &[&str] = &[
    "findings",
    "finding",
    "experience",
    "executions",
    "execution",
    "work_counts",
    "lessons",
    "coverage",
    "policies",
    "receiver",
    "source_projects",
];
const DECISIONS: &[&str] = &["judge", "diagnose", "learn", "deployed", "close"];

/// How a plan reads the state it is made from. The Host answers it, a test may too.
type Ask<'a> = &'a dyn Fn(&str, Value) -> Result<Value>;

pub(super) fn register(rows: &mut Vec<Value>) {
    for (operation, title, contract) in [
        (
            "overview",
            "自我改进 · 各项目发现的问题",
            "input 传空对象。按项目列出平台自动发现的问题：waiting 等人决定，agent 正在观察或诊断，in_progress 修复中或观察是否复发。只读，不用批准。检查最近有没有问题时先查这里。",
        ),
        (
            "inspect",
            "自我改进 · 查看问题、诊断和改进记录",
            "input 为 {project_id, view} 加可选的 id、status、after、limit。view 可取 findings（status 为 waiting、agent、in_progress、watching 等）、finding（传 id，返回证据、转交内容和教训草稿）、experience（项目的改进设置）、executions、execution、work_counts、lessons、coverage、policies、receiver（项目能否接收源码修复）、source_projects（平台类和流程类问题各由哪个源码项目修复）。只读，不用批准。",
        ),
        (
            "preferences",
            "自我改进 · 修改项目的改进设置",
            "input 为 {project_id, changes}。changes 只写要改的字段：observe 自动发现，diagnose 自动诊断，background_diagnosis 业务运行时也诊断，auto_learn 岗位问题自动记为经验，auto_reflect 自动反思，auto_adopt 自动采用个人方法，provide 与 receive 跨项目共享，diagnosis_agent_ref 诊断 Agent。需用户批准。",
        ),
        (
            "decide",
            "自我改进 · 对一个问题作决定",
            "input 为 {project_id, finding_id, decision}。decision 按 action 填写：judge 带 category（platform、process、agent、external、unknown）、disposition（repair 或 none）和 reason；diagnose 重新诊断；learn 带 title 和 lesson；deployed 带 version，说明修复所在的版本或提交，没有转交、直接在源码修好的问题也这样标记，复发会自动重新打开；close 带 reason。先用 inspect 读完证据，再给出有依据的决定。需用户批准。",
        ),
        (
            "hand_over",
            "自我改进 · 把问题交给源码项目修复",
            "input 为 {project_id, finding_id}。用于归类为 platform 或 process 且待修复的问题。同因的问题会一起转交。源码项目由平台按仓库确定，不用指定，确定不了时会说明原因。对方项目只收到脱敏后的问题说明和证据，由它的研发流程修改、测试并交付。首次转交会同时保存对方的接收策略。需用户批准。",
        ),
    ] {
        rows.push(json!({"reference":format!("improvement:{operation}"),"layer":"L0","title":title,
            "description":contract,"route":"improvement","operation":operation,"contract":contract}));
    }
}

fn only(input: &Value, allowed: &[&str]) -> Result<()> {
    require(
        input
            .as_object()
            .is_some_and(|o| o.keys().all(|k| allowed.contains(&k.as_str()))),
        format!("input 只接受 {}", allowed.join("、")),
    )
}

/// The exact request, frozen before anyone approves it. Reading needs no approval.
fn plan(ask: Ask<'_>, operation: &str, id: &str, input: &Value) -> Result<Value> {
    match operation {
        "overview" => {
            only(input, &[])?;
            Ok(json!({"kind":"overview"}))
        }
        "inspect" => {
            only(
                input,
                &["project_id", "view", "id", "status", "after", "limit"],
            )?;
            string(input, "project_id")?;
            let view = string(input, "view")?;
            require(
                VIEWS.contains(&view),
                format!("view 可取 {}", VIEWS.join("、")),
            )?;
            Ok(json!({"kind":"read","params":input}))
        }
        "preferences" => preferences(ask, id, input),
        "decide" => decide(ask, id, input),
        "hand_over" => hand_over(ask, id, input),
        _ => Err(err("unsupported", "未登记的改进操作")),
    }
}

fn preferences(ask: Ask<'_>, id: &str, input: &Value) -> Result<Value> {
    only(input, &["project_id", "changes"])?;
    let project = string(input, "project_id")?;
    let changes = input["changes"]
        .as_object()
        .filter(|o| !o.is_empty())
        .ok_or_else(|| err("invalid_params", "changes 至少写一项要改的设置"))?;
    let current = ask(QUERY, json!({"project_id":project,"view":"experience"}))?;
    let mut data = current["data"].clone();
    require(
        !changes.contains_key("repair_project"),
        "源码项目由平台按仓库确定，不能手动指定",
    )?;
    for (key, value) in changes {
        data[key] = value.clone();
    }
    if let Some(fields) = data.as_object_mut() {
        fields.retain(|_, value| !value.is_null());
    }
    serde_json::from_value::<RsiPreferences>(data.clone())
        .map_err(|e| err("invalid_params", format!("改进设置无效：{e}")))?;
    Ok(
        json!({"kind":"change","method":DECIDE,"before":current["data"],"params":{
        "project_id":project,"command_id":id,"target":project,
        "expected_revision":current["revision"],"payload":{"preferences":data}}}),
    )
}

fn finding(ask: Ask<'_>, input: &Value) -> Result<Value> {
    ask(
        QUERY,
        json!({"project_id":string(input, "project_id")?,"view":"finding","id":string(input, "finding_id")?}),
    )
}

fn decision_params(project: &str, command: &str, finding: &Value, decision: Value) -> Value {
    json!({"project_id":project,"command_id":command,"target":finding["id"],
        "expected_revision":finding["revision"],"payload":{"finding":decision}})
}

fn decide(ask: Ask<'_>, id: &str, input: &Value) -> Result<Value> {
    only(input, &["project_id", "finding_id", "decision"])?;
    let decision = &input["decision"];
    let action = decision["action"].as_str().unwrap_or_default();
    require(
        DECISIONS.contains(&action),
        format!(
            "decision.action 可取 {}。转交源码项目请用 improvement:hand_over",
            DECISIONS.join("、")
        ),
    )?;
    let found = finding(ask, input)?;
    let project = string(input, "project_id")?;
    Ok(
        json!({"kind":"change","method":DECIDE,"finding":found["data"],
        "params":decision_params(project, id, &found, decision.clone())}),
    )
}

fn hand_over(ask: Ask<'_>, id: &str, input: &Value) -> Result<Value> {
    only(input, &["project_id", "finding_id"])?;
    let found = finding(ask, input)?;
    let issue = &found["repair"];
    require(
        issue["digest"].is_string(),
        "这个问题目前不能转交：需要归类为 platform 或 process，并且等待修复",
    )?;
    let sources = ask(
        QUERY,
        json!({"project_id":string(input, "project_id")?,"view":"source_projects"}),
    )?;
    let source = &sources[string(&found["data"], "category")?];
    let target = source["project_id"].as_str().ok_or_else(|| {
        let reason = source["reason"].as_str().unwrap_or("找不到源码项目");
        err("configuration_required", reason)
    })?;
    let receiver = ask(QUERY, json!({"project_id":target,"view":"receiver"}))?;
    if let Some(reason) = receiver["reason"].as_str() {
        return Err(err("configuration_required", reason));
    }
    let mut out = json!({"kind":"hand_over","source":input["project_id"],"target":target,
        "repository":source["repository"],
        "receiver":{"title":receiver["title"],"policy_id":receiver["policy_id"],"revision":receiver["revision"]},
        "issue":issue,"finding":{"id":found["id"],"revision":found["revision"]}});
    if receiver["ready"] != true {
        let mut policy = receiver["policy"].clone();
        policy["selection_ref"] = receiver["selection_ref"].clone();
        out["accepting_policy"] = json!({"project_id":target,"command_id":format!("{id}-policy"),
            "target":target,"expected_revision":receiver["revision"],"payload":policy});
    }
    Ok(out)
}

/// The receiving project accepts first and names its request. Then the finding remembers it.
/// The finding may have moved on while the plan waited for approval: the same content is handed
/// over under its present revision, another content needs another approval.
fn deliver(ask: Ask<'_>, id: &str, plan: &Value) -> Result<Value> {
    let source = string(plan, "source")?;
    let present = ask(
        QUERY,
        json!({"project_id":source,"view":"finding","id":plan["finding"]["id"]}),
    )?;
    if present["repair"]["digest"] != plan["issue"]["digest"] {
        return Err(err(
            "revision_conflict",
            "等待批准期间这个问题的内容或状态已改变，没有转交。请重新查看后再准备",
        ));
    }
    let mut revision = plan["receiver"]["revision"].clone();
    if plan["accepting_policy"].is_object() {
        revision = ask(CONFIGURE, plan["accepting_policy"].clone())?["revision"].clone();
    }
    let accepted = ask(
        DECIDE,
        json!({"project_id":plan["target"],"command_id":format!("{id}-accept"),
            "target":plan["receiver"]["policy_id"],"expected_revision":revision,
            "payload":{"repair":plan["issue"]}}),
    )?;
    let request = string(&accepted, "request_id")?;
    let linked = ask(
        DECIDE,
        decision_params(
            source,
            &format!("{id}-link"),
            &present,
            json!({"action":"hand_over","project_id":plan["target"],"request_id":request,
                "digest":accepted["digest"]}),
        ),
    )?;
    Ok(json!({"request_id":request,"receiving_project":plan["target"],"finding":linked}))
}

/// What a reader needs to choose the next question, without the stored evidence.
fn brief(row: &Value) -> Value {
    let data = &row["data"];
    let mut out = json!({"finding_id":row["id"]});
    for key in [
        "status",
        "category",
        "disposition",
        "signal",
        "cause",
        "form",
        "place",
        "count",
        "last",
    ] {
        if !data[key].is_null() {
            out[key] = data[key].clone();
        }
    }
    for key in ["diagnosis_wait", "source_block"] {
        if !row[key].is_null() {
            out[key] = row[key]["reason"].clone();
        }
    }
    out
}

fn overview(ask: Ask<'_>, projects: &[(String, Value)]) -> Value {
    let rows: Vec<_> = projects
        .iter()
        .map(|(project, title)| {
            let mut out = json!({"project_id":project,"title":title});
            for status in ["waiting", "agent", "in_progress"] {
                match ask(
                    QUERY,
                    json!({"project_id":project,"view":"findings","status":status}),
                ) {
                    Ok(page) => {
                        out[status] = catalog::items(&page["items"]).map(brief).collect();
                    }
                    // One unreadable project must not hide the troubles of the others.
                    Err(e) => out["unavailable"] = json!({"code":e.code,"message":e.message}),
                }
            }
            out
        })
        .collect();
    json!({"projects":rows})
}

fn call(app: &App, operator: &str, method: &str, mut params: Value) -> Result<Value> {
    let w = app.workspace()?;
    let project = string(&params, "project_id")?;
    if params["domain_epoch"].is_null()
        && let Some((_, epoch)) = w.domain_packages()?.project_binding(project)?
    {
        params["domain_epoch"] = json!(epoch);
    }
    let origin = RequestOrigin::Operator(app.sessions.operator_for_discussion(operator)?);
    Ok(w.dispatch_http_rpc(method, params, origin)?.value)
}

pub(super) fn prepare(app: &App, c: &CapabilityCall<'_>, r: &Value, v: &mut Value) -> Result<()> {
    let ask = |method: &str, params: Value| call(app, c.operator, method, params);
    let id = string(v, "id")?.to_owned();
    let mut planned = plan(&ask, string(r, "operation")?, &id, &v["args"]["input"])?;
    if planned["kind"] == "change" {
        // What is approved belongs to the domain version it was read under.
        let project = string(&planned["params"], "project_id")?;
        let w = app.workspace()?;
        if let Some((_, epoch)) = w.domain_packages()?.project_binding(project)? {
            planned["params"]["domain_epoch"] = json!(epoch);
        }
    }
    if !matches!(planned["kind"].as_str(), Some("read" | "overview")) {
        v["status"] = json!("awaiting_approval");
    }
    v["target"] = planned;
    Ok(())
}

pub(super) fn execute(app: &App, c: &CapabilityCall<'_>, v: &Value) -> Result<Value> {
    let ask = |method: &str, params: Value| call(app, c.operator, method, params);
    let target = &v["target"];
    match string(target, "kind")? {
        "overview" => {
            let w = app.workspace()?;
            let domains = crate::domains::services_overview(&w, w.domain_packages()?)?;
            let projects: std::collections::BTreeMap<_, _> = catalog::items(&domains["domains"])
                .flat_map(|d| catalog::items(&d["projects"]))
                .filter_map(|p| Some((p["project_id"].as_str()?.to_owned(), p["title"].clone())))
                .collect();
            Ok(overview(&ask, &projects.into_iter().collect::<Vec<_>>()))
        }
        "read" => ask(QUERY, target["params"].clone()),
        "change" => ask(string(target, "method")?, target["params"].clone()),
        "hand_over" => deliver(&ask, string(v, "id")?, target),
        _ => Err(err("unsupported", "未登记的改进操作")),
    }
}

#[cfg(test)]
#[path = "improvement_tests.rs"]
mod tests;
