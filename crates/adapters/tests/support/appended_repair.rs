//! 已合入的工作被整体评审驳回：主管只用平台给出的动作追加修复，第一轮和以后各轮都不需要人。
use super::manager_actions::{Move, Script, call, drive, inspect, managed_with, offered, records};
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const DELIVER: &str = "fixture.deliver";
const ANALYST: &str = "software-development.role-analyst:2";
const REVIEWER: &str = "software-development.role-reviewer:2";
const JUDGE: &str = "Judge the merged whole.";
const GAP: &str = "空输入时少一行";

/// 合入一次就不能再做的外部交付。
struct Delivery(AtomicUsize);
impl PlatformExtension for Delivery {
    fn id(&self) -> &str {
        "fixture.delivery"
    }
    fn descriptors(&self) -> Vec<ExtensionDescriptor> {
        vec![ExtensionDescriptor {
            id: "fixture.delivery".into(),
            version: 1,
            handlers: vec![RegisteredHandler {
                name: DELIVER.into(),
                semantics: ToolSemantics {
                    reconciliation: ReconciliationKind::DeliveryFinalize,
                    ..ToolSemantics::standard()
                },
            }],
            core_inputs: vec![],
            core_input_selections: vec![],
            hooks: vec![],
            resources: vec![],
            provided_inputs: vec![],
            protected_workspace_paths: vec![],
            privileged: false,
            satisfies: vec![],
        }]
    }
    fn execute_tool(
        &self,
        _: &ExtensionContext<'_>,
        _: &PlatformToolRequest,
        _: &Value,
    ) -> Result<ExtensionToolResult> {
        let merged = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(ExtensionToolResult::Completed(json!({"merged":merged})))
    }
}

fn agent(key: &str, role: &str, task: &str, extra: Value) -> Value {
    let mut step = manager_actions::agent_step(key, role, extra);
    step["task_instructions"] = json!(task);
    step
}

fn capture(key: &str, after: &[&str]) -> Value {
    json!({"key":key,"name":key,"stage":"work","dependencies":after,
        "executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
            "arguments":{"material":{"type":"constant","value":{"state":key}}}},
        "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}})
}

/// 读取当前状态、规划、评审规划、交付，再对合入后的整体评审。
fn graph(e: &Engine) -> Value {
    let tool: SourceDefinition = serde_json::from_value(json!({
        "type":"tool","identity":DELIVER,"revision":1,"scope":"global","name":"Deliver",
        "data":{"qualified_name":DELIVER,"handler":DELIVER,"implementation":"platform",
            "input_schema":{"type":"object"},"output_schema":{"type":"object"},"capabilities":[]}
    }))
    .unwrap();
    e.store
        .seed_fixture_state(None, &mut |state| {
            state.governance.push(tool.clone().into_record()?);
            Ok(Value::Null)
        })
        .unwrap();
    let draft = cmd(
        e,
        "workflow.create",
        None,
        json!({"name":"part","document":{
        "schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
            agent("part", "software-development.role-developer:2", "Build the part.", json!({})),
            {"key":"merge","name":"merge","stage":"work","dependencies":["part"],
                "executor":{"type":"tool","tool_ref":format!("{DELIVER}:1")},
                "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}}]}}),
    )
    .unwrap();
    let child = cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let approve = |step: &str, value: bool| json!({"op":"equals","source":{"step":step,"port":"result","pointer":"/approve"},"value":value});
    let from =
        |step: &str| json!({"type":"source","source":{"step":step,"port":"result","pointer":""}});
    json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
        capture("read", &[]),
        agent("plan", ANALYST, "Plan the work.",
            json!({"dependencies":["read"],"inputs":{"state":from("read")}})),
        agent("check", REVIEWER, "Check the plan.",
            json!({"dependencies":["plan"],"inputs":{"plan":from("plan")},"completion":approve("check", true)})),
        {"key":"build","name":"build","stage":"work","dependencies":["check"],
            "executor":{"type":"workflow","workflow_ref":child["id"]}},
        capture("gather", &["build"]),
        agent("judge", REVIEWER, JUDGE,
            json!({"dependencies":["gather"],"inputs":{"plan":from("plan")},"completion":approve("judge", true)})),
        // 有人工确认的步骤时，主管自行改计划须经人签署。照声明追加修复属于返工，不需要。
        agent("sign", REVIEWER, "Prepare the sign-off.",
            json!({"dependencies":["judge"],"inputs":{"verdict":from("judge")},"confirmation":"human"}))],
        "review_policies":{
            "check":{"review_step":"check","rejected_when":approve("check", false),"rework_policy":"planning","allow_human_approval":false},
            "judge":{"review_step":"judge","rejected_when":approve("judge", false),"rework_policy":"delivery","allow_human_approval":false}},
        "rework_policies":{
            "planning":{"entry_step":"plan","allowed_targets":["producer_step"],"max_reworks":2},
            "delivery":{"entry_step":"gather","allowed_targets":["producer_step"],"max_reworks":3,
                "repair_steps":["read","plan","check","build"]}}})
}

#[test]
fn a_manager_repairs_merged_work_round_after_round_without_a_person() {
    let merges = Arc::new(Delivery(AtomicUsize::new(0)));
    register_platform_extension(merges.clone()).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let judged = AtomicUsize::new(0);
    let kinds = Arc::new(std::sync::Mutex::new(BTreeSet::new()));
    let seen = kinds.clone();
    let script = Script::new(
        move |turn| {
            if let Some(content) = turn
                .replies
                .last()
                .and_then(|reply| reply.structured_content.as_ref())
                && content["next"]["operation"].is_string()
            {
                return call(&content["next"], json!({}));
            }
            let actions = offered(turn);
            if turn.replies.len() % 2 == 1 {
                return inspect(turn);
            }
            let entries = actions["available"].as_array().unwrap();
            for entry in entries {
                seen.lock()
                    .unwrap()
                    .insert(entry["kind"].as_str().unwrap_or_default().to_owned());
            }
            let Some(entry) = entries.first() else {
                return Move::End;
            };
            if entry["kind"] != "append_repair" {
                return call(entry, json!({"reason":"按清单处理"}));
            }
            let mut arguments = entry["arguments"].clone();
            arguments["changeset"]["reason"] = json!(GAP);
            let repair = &mut arguments["changeset"]["operations"][0];
            repair["assessment"] = json!(GAP);
            repair["acceptance_requirements"] = json!("空输入时输出表头");
            Move::Call(entry["operation"].as_str().unwrap().to_owned(), arguments)
        },
        move |_, task| {
            // 整体评审前两次都指出缺陷，第三次通过。
            let approve =
                !task.to_string().contains(JUDGE) || judged.fetch_add(1, Ordering::SeqCst) > 1;
            json!({"status":"completed","summary":"完成","outputs":{"result":{"approve":approve}}})
                .to_string()
        },
    );
    let (e, root, _) = managed_with(
        directory.path(),
        &script,
        crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),
        graph,
    );
    let steps = || runtime(&e, &root)["runtime"]["steps"].clone();
    let step = |key: &str| {
        steps()
            .as_array()
            .unwrap()
            .iter()
            .find(|step| step["step"] == key)
            .cloned()
            .unwrap_or_default()
    };
    let mut first = Value::Null;
    for _ in 0..400 {
        if first.is_null() && step("build")["status"] == "completed" {
            first = step("build");
        }
        if step("judge")["status"] == "completed" {
            break;
        }
        drive(&e, 1);
        e.drive_workflow_changes().unwrap();
    }
    let instance = records(&e, "workflow_instance")
        .into_iter()
        .find(|row| row.id == root)
        .unwrap();
    assert_eq!(instance.data["human_governance"], true);
    let calls = records(&e, "controller_tool_call")
        .iter()
        .map(|row| json!([row.data["method"], row.data["status"], row.data["error"]]))
        .collect::<Vec<_>>();
    let kinds = kinds.lock().unwrap().clone();
    assert_eq!(step("judge")["status"], "completed", "{kinds:?} {calls:?}");
    assert!(kinds.contains("append_repair"), "{kinds:?}");
    assert!(
        !kinds.contains("review_rework"),
        "已合入的工作不再给出必然被拒的返工：{kinds:?}"
    );
    assert_eq!(step("build")["id"], first["id"], "原交付和回执保留");
    assert_eq!(step("build")["round"], 1);
    for key in ["repair_1_build", "repair_2_build"] {
        assert_eq!(step(key)["status"], "completed", "{key} {calls:?}");
    }
    assert!(step("repair_3_build").is_null());
    assert_eq!(merges.0.load(Ordering::SeqCst), 3, "每轮只合入一次");
    let budget = records(&e, "workflow_rework_budget")
        .into_iter()
        .find(|row| row.data["policy"] == "delivery")
        .unwrap();
    assert_eq!(budget.data["used"], 2, "每轮修复计入同一返工额度");
    let plans = script
        .worked
        .lock()
        .unwrap()
        .iter()
        .map(Value::to_string)
        .filter(|task| task.contains("Plan the work.") && task.contains(GAP))
        .count();
    assert_eq!(plans, 2, "每轮规划都读到缺陷说明");
}
