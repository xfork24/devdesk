//! The table a review and a test design share: one row for every acceptance item, one cell for
//! every kind of input. The self-check and the submission refuse the same gaps.
//!
//! The material follows the eleventh review of a task that needed eleven: it gave every item a
//! verdict and named the two defects it had come across, without saying which kinds of input it
//! had tried on the others.
use super::*;

pub(super) const KINDS: [&str; 7] = [
    "normal",
    "missing",
    "wrong_type",
    "duplicate",
    "wrong_reference",
    "extra_field",
    "item_isolation",
];
const ITEMS: usize = 17;

/// The delivery types the shipped task workflow really binds.
struct Shipped {
    task: String,
    design: String,
    review: String,
}

fn shipped_task_workflow() -> Value {
    let (sources, defaults) = runtime::software_package_sources();
    let reference = defaults["task_workflow_ref"].as_str().unwrap();
    let source = sources.iter().find(|source| source.id == reference);
    source.unwrap().data.clone()
}

/// Steps may sit inside a phase, so the document is searched for the key.
fn find_step<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(fields)
            if fields.get("key") == Some(&json!(key)) && fields.contains_key("executor") =>
        {
            Some(value)
        }
        Value::Object(fields) => fields.values().find_map(|value| find_step(value, key)),
        Value::Array(items) => items.iter().find_map(|value| find_step(value, key)),
        _ => None,
    }
}

fn shipped_deliveries() -> Shipped {
    let workflow = shipped_task_workflow();
    let output = |step: &str| {
        let step = find_step(&workflow["steps"], step).unwrap();
        step["outputs"]["result"]["delivery_ref"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    Shipped {
        task: workflow["inputs"]["item"]["delivery_ref"]
            .as_str()
            .unwrap()
            .into(),
        design: output("tests"),
        review: output("review"),
    }
}

/// One step that receives `inputs` and delivers `delivery`.
struct Desk {
    _dir: tempfile::TempDir,
    engine: Engine,
    inputs: Vec<(&'static str, String, Value)>,
    delivery: String,
}

impl Desk {
    fn new(inputs: Vec<(&'static str, String, Value)>, delivery: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine(dir.path());
        runtime::install_software_domain(&engine);
        Self {
            _dir: dir,
            engine,
            inputs,
            delivery: delivery.into(),
        }
    }
    fn run(&self, role: &Value, agent: &Value, access: Value) -> Value {
        let ports: serde_json::Map<_, _> = self
            .inputs
            .iter()
            .map(|(name, delivery, _)| ((*name).to_owned(), json!({"delivery_ref":delivery})))
            .collect();
        let bound: serde_json::Map<_, _> = self
            .inputs
            .iter()
            .map(|(name, ..)| {
                (
                    (*name).to_owned(),
                    json!({"type":"source","source":{"step":"$input","port":name}}),
                )
            })
            .collect();
        let values: serde_json::Map<_, _> = self
            .inputs
            .iter()
            .map(|(name, _, value)| ((*name).to_owned(), value.clone()))
            .collect();
        let mut step = json!({"key":"report","name":"报告","stage":"work","inputs":bound,
            "executor":{"type":"agent","role_ref":role["id"]},"task_instructions":"提交本步骤的报告",
            "outputs":{"result":{"delivery_ref":self.delivery}}});
        if !access.is_null() {
            step["access"] = access;
        }
        let workflow = publish(
            &self.engine,
            json!({"schema_version":6,"inputs":ports,
            "stages":[{"key":"work","name":"评审"}],"steps":[step]}),
        );
        let project = command(
            &self.engine,
            "project.create",
            None,
            json!({"title":"核对表"}),
        )
        .unwrap();
        command(
            &self.engine,
            "workflow.start",
            project["id"].as_str(),
            json!({
            "workflow_ref":workflow["id"],"inputs":values,
            "role_agent_bindings":{role["id"].as_str().unwrap():agent["id"]}}),
        )
        .unwrap()
    }
    /// What the author reads when checking each draft before handing anything in.
    fn self_checks(&mut self, drafts: &[Value]) -> Vec<Value> {
        let call = |value: &Value| json!({"delivery_ref":self.delivery,"value":value});
        let harness = Arc::new(PlatformCallingAgent {
            call_tool: Some("devdesk_spec_lint".into()),
            call_arguments: Some(call(&drafts[0])),
            next_lint_calls: drafts[1..].iter().map(call).collect(),
            final_outputs: Some(json!({"result":drafts.last()})),
            ..Default::default()
        });
        self.engine.harness = harness.clone();
        let (role, agent) = research_agent_with_tools(
            &self.engine,
            &[DEFAULT_NATIVE_TOOL_ID, "builtin-tool-spec-lint:2"],
        );
        self.run(
            &role,
            &agent,
            json!({"tool_refs":["builtin-tool-spec-lint:2"]}),
        );
        drive_platform_fixture(&self.engine, 12 + 2 * drafts.len());
        let replies = harness.replies.lock().unwrap();
        assert_eq!(replies.len(), drafts.len());
        replies
            .iter()
            .map(|reply| {
                assert!(reply.success, "{:?}", reply.error);
                reply.structured_content.clone().unwrap()
            })
            .collect()
    }
    /// The step after an author handed `value` in without checking it first.
    fn submit(&mut self, value: &Value) -> Value {
        let harness = Arc::new(RecordingAgent::default());
        harness
            .responses
            .lock()
            .unwrap()
            .push(json!({"status":"completed","summary":"已完成","outputs":{"result":value}}));
        self.engine.harness = harness;
        let (role, agent) = research_agent(&self.engine);
        let run = self.run(&role, &agent, Value::Null);
        drive(&self.engine, 8);
        instance(&self.engine, &run["id"])["steps"][0].clone()
    }
}

fn items(count: usize) -> Vec<String> {
    (1..=count).map(|number| format!("AC-{number}")).collect()
}

pub(super) fn cells(kinds: &[&str], cell: impl Fn(&str) -> Value) -> Value {
    kinds
        .iter()
        .map(|kind| ((*kind).to_owned(), cell(kind)))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

fn task() -> Value {
    let acceptance: Vec<_> = items(ITEMS)
        .iter()
        .map(|id| json!({"id":id,"text":"本条的判据"}))
        .collect();
    json!({"id":"task","type_ref":"software-development.task:1","revision":1,"work_ref":{},
        "data":{"title":"任务","acceptance":acceptance}})
}

fn design(rows: &[String], kinds: &[&str]) -> Value {
    let coverage: Vec<_> = rows
        .iter()
        .map(|id| {
            json!({"id":id,"cells":cells(kinds, |kind| match kind {
                "normal" => json!({"cases":["accepts"]}),
                "missing" => json!({"cases":["refuses"]}),
                _ => json!({"cases":[],"note":"本条不接收这一类输入"}),
            })})
        })
        .collect();
    let case = |id: &str| json!({"id":id,"acceptance":["AC-1"],"expected":"behavior","files":["tests/a.test.mjs"]});
    json!({"scope":"本任务","cases":[case("accepts"),case("refuses")],"coverage":coverage,"interfaces":[],
        "recipe":{"runner":"node_test","files":["tests/a.test.mjs"],"timeout_seconds":30}})
}

/// The verdicts of the historical review. `table` adds the cells to the items it judged.
fn review(rows: &[String], table: Option<&[&str]>) -> Value {
    let criteria: Vec<_> = rows
        .iter()
        .map(|id| {
            let defect = match id.as_str() {
                "AC-10" => Some("wrong_type"),
                "AC-12" => Some("item_isolation"),
                _ => None,
            };
            let verdict = match id.as_str() {
                "AC-8" | "AC-14" | "AC-15" | "AC-16" | "AC-17" => "not_reviewed",
                _ if defect.is_some() => "failed",
                _ => "passed",
            };
            let mut row = json!({"id":id,"verdict":verdict,"evidence":"本条的依据"});
            if let (Some(kinds), true) = (table, verdict != "not_reviewed") {
                row["cells"] = cells(kinds, |kind| {
                    json!({
                "status":if defect == Some(kind) { "defect" } else { "checked" },
                "evidence":"代入的输入和得到的结果"})
                });
            }
            row
        })
        .collect();
    json!({"approve":false,"summary":"两处缺陷","tests_need_change":true,"criteria":criteria,
        "checks":[{"key":"check-content-and-interfaces","passed":false,"evidence":"两处缺陷"}]})
}

fn desk_of_reviewer() -> Desk {
    let shipped = shipped_deliveries();
    let inputs = vec![
        ("task", shipped.task, task()),
        ("test_design", shipped.design, design(&items(ITEMS), &KINDS)),
    ];
    Desk::new(inputs, &shipped.review)
}

#[test]
fn a_review_that_tried_only_some_kinds_of_input_is_sent_back_and_a_full_one_passes() {
    let all = items(ITEMS);
    let verdicts_only = review(&all, None);
    let some_kinds = review(&all, Some(&["normal", "wrong_type", "item_isolation"]));
    let some_items = review(&all[..ITEMS - 1], Some(&KINDS));
    let complete = review(&all, Some(&KINDS));
    let reports = desk_of_reviewer().self_checks(&[
        verdicts_only.clone(),
        some_kinds.clone(),
        some_items.clone(),
        complete.clone(),
    ]);
    let valid: Vec<_> = reports
        .iter()
        .map(|report| report["structure_valid"].clone())
        .collect();
    assert_eq!(valid, [false, false, false, true], "{reports:#?}");
    assert!(reports[0].to_string().contains("cells"), "{}", reports[0]);
    assert!(
        reports[1].to_string().contains("duplicate"),
        "{}",
        reports[1]
    );
    let missing = reports[2]["row_errors"].to_string();
    assert!(
        missing.contains("AC-17") && !missing.contains("AC-16"),
        "{missing}"
    );

    for (refused, gap) in [
        (verdicts_only, "cells"),
        (some_kinds, "duplicate"),
        (some_items, "AC-17"),
    ] {
        let step = desk_of_reviewer().submit(&refused);
        assert_eq!(step["status"], "failed", "{step}");
        let message = step["failure"]["message"].as_str().unwrap();
        assert!(message.contains(gap), "{message}");
        assert_eq!(step["outputs"], json!({}));
    }
    assert_eq!(desk_of_reviewer().submit(&complete)["status"], "completed");
}

#[test]
fn a_test_design_answers_for_the_same_table_as_the_review() {
    let all = items(ITEMS);
    let complete = design(&all, &KINDS);
    let mut unknown_case = complete.clone();
    unknown_case["coverage"][0]["cells"]["duplicate"] = json!({"cases":["never-written"]});
    let shipped = shipped_deliveries();
    let desk = || {
        Desk::new(
            vec![("task", shipped.task.clone(), task())],
            &shipped.design,
        )
    };
    let reports = desk().self_checks(&[
        design(&all, &KINDS[..3]),
        design(&all[1..], &KINDS),
        unknown_case.clone(),
        complete.clone(),
    ]);
    let valid: Vec<_> = reports
        .iter()
        .map(|report| report["structure_valid"].clone())
        .collect();
    assert_eq!(valid, [false, false, false, true], "{reports:#?}");
    assert!(
        reports[1]["row_errors"].to_string().contains("AC-1（"),
        "{}",
        reports[1]
    );
    assert!(
        reports[2]["row_errors"]
            .to_string()
            .contains("never-written"),
        "{}",
        reports[2]
    );
    let step = desk().submit(&unknown_case);
    assert_eq!(step["failure"]["code"], "output_invalid", "{step}");
    assert_eq!(desk().submit(&complete)["status"], "completed");
}

/// The reviewer can only be held to the task's items when the shipped workflow hands them over.
#[test]
fn the_shipped_task_workflow_gives_the_reviewer_the_task_and_the_test_design() {
    let workflow = shipped_task_workflow();
    let shipped = shipped_deliveries();
    let document: WorkflowDefinition = serde_json::from_value(workflow.clone()).unwrap();
    for (step, expected) in [
        ("tests", vec![&shipped.task]),
        ("review", vec![&shipped.task, &shipped.design]),
    ] {
        let inputs = find_step(&workflow["steps"], step).unwrap()["inputs"]
            .as_object()
            .unwrap();
        let received: Vec<String> = inputs
            .values()
            .filter(|input| {
                input["type"] == "source"
                    && input["source"]["pointer"].as_str().unwrap_or("").is_empty()
            })
            .filter_map(|input| {
                let port = input["source"]["port"].as_str()?;
                match input["source"]["step"].as_str()? {
                    "$input" => document
                        .inputs
                        .get(port)
                        .map(|port| port.delivery_ref.clone()),
                    step => find_step(&workflow["steps"], step)?["outputs"][port]["delivery_ref"]
                        .as_str()
                        .map(str::to_owned),
                }
            })
            .collect();
        for delivery in expected {
            assert!(
                received.contains(delivery),
                "{step} 没有收到 {delivery}：{received:?}"
            );
        }
    }
}

/// The newest revision of a packaged delivery type, without the specification it refers to.
/// `schema` stands in for its own where the test needs only a part of the content.
fn onboarding_delivery(engine: &Engine, name: &str, schema: Option<Value>) -> String {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins/domain-onboarding/catalog/delivery_type");
    let newest = std::fs::read_dir(directory)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            let file = path.file_name()?.to_str()?.to_owned();
            let revision: u64 = file
                .strip_prefix(name)?
                .strip_prefix("-v")?
                .strip_suffix(".json")?
                .parse()
                .ok()?;
            Some((revision, path))
        })
        .max()
        .unwrap()
        .1;
    let mut source: Value = serde_json::from_slice(&std::fs::read(newest).unwrap()).unwrap();
    source["spec_refs"] = json!(["fixture-spec:1"]);
    if let Some(schema) = schema {
        source["data"]["content_schema"] = schema;
    }
    let source: SourceDefinition = serde_json::from_value(source).unwrap();
    let record = source.into_record().unwrap();
    engine
        .store
        .seed_fixture_state(None, &mut |state| {
            state.governance.push(record.clone());
            Ok(Value::Null)
        })
        .unwrap();
    record.id
}

#[test]
fn a_domain_design_review_lists_every_item_of_the_outline() {
    let blueprint: Vec<_> = (1..=12)
        .map(|number| json!({"id":format!("B-{number}"),"title":"条目"}))
        .collect();
    let outline = json!({"blueprint":{"items":blueprint}});
    let findings = |count: usize| {
        let coverage: Vec<_> = (1..=count).map(|number| match number {
            12 => json!({"id":"B-12","not_applicable":"本条不处理输入"}),
            _ => json!({"id":format!("B-{number}"),"cells":cells(&KINDS, |_| json!({"status":"checked","evidence":"代入的输入和结果"}))}),
        }).collect();
        let topics = [
            "sources",
            "processing",
            "delivery",
            "exceptions",
            "engineering",
            "validation",
        ];
        let checks: Vec<_> = topics
            .iter()
            .map(|topic| json!({"topic":topic,"verdict":"passed","evidence":"依据"}))
            .collect();
        json!({"checks":checks,"counterexamples":["反例"],"missing":[],"coverage":coverage})
    };
    let mut desk = Desk::new(vec![], "");
    desk.delivery = onboarding_delivery(&desk.engine, "findings", None);
    let reference = onboarding_delivery(
        &desk.engine,
        "onboarding_outline",
        Some(json!({"type":"object"})),
    );
    desk.inputs = vec![("outline", reference, outline)];
    let reports = desk.self_checks(&[findings(11), findings(12)]);
    assert_eq!(reports[0]["structure_valid"], false, "{}", reports[0]);
    assert!(
        reports[0]["row_errors"].to_string().contains("B-12"),
        "{}",
        reports[0]
    );
    assert_eq!(reports[1]["structure_valid"], true, "{}", reports[1]);
}
