//! A scripted run of the question and answer rounds of a delegation, through the real
//! RPC entry, the real ledger and a real project store. No agent or model takes part: the
//! recipient's question is what its waiting step would have raised, and the answer is the
//! requester's command. What this holds fixed is the contract between those two sides.
use super::*;
use crate::workspace::RequestOrigin;

const ID: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";

fn workspace() -> (tempfile::TempDir, Arc<Workspace>) {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    (root, w)
}

fn project(w: &Workspace, title: &str) -> String {
    w.dispatch(
        "project.create",
        json!({"project_id":null,"command_id":devdesk_core::id(),"target":null,"payload":{"title":title}}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn running_ticket(project: &str) -> Value {
    json!({"id":ID,"source":project,"root":"root","status":"running","source_basis":null,
        "service_origin":null,"request":{"destination":"d","entry":"e","request_key":"k","revision":1},
        "deadline":now() + 86_400_000,"events":[{"status":"running","at":0}]})
}

fn question(reason: &str) -> Value {
    let mut question =
        json!({"id":"b".repeat(64),"instance":"i","revision":1,"text":reason,"turn_id":"t"});
    for (name, value) in structured_question(reason).unwrap() {
        question[name] = value;
    }
    question
}

fn answer(project: &str, command: &str, revision: u64, extra: Value) -> Value {
    let mut params = json!({"project_id":project,"command_id":command,"expected_revision":revision,
        "delegation_id":ID,"question_id":"b".repeat(64),"input":"采用方案甲"});
    for (name, value) in extra.as_object().unwrap() {
        params[name] = value.clone();
    }
    params
}

fn ask(engine: &Engine, project: &str, reason: &str) -> ExtensionRecord {
    let row = engine
        .store
        .extension_state_put(
            ledger::NAMESPACE,
            &format!("out:{ID}"),
            Some(0),
            &running_ticket(project),
        )
        .unwrap();
    // The state the source's driver writes when it observes the waiting step.
    ledger::update(
        engine,
        &row,
        "waiting_input",
        json!({"question":question(reason)}),
    )
    .unwrap()
}

const CHOICE: &str = r#"@question{"question":"模型里的“有效期”应按签发日还是生效日计算？","kind":"choose_option","options":[{"id":"issued","label":"签发日"},{"id":"effective","label":"生效日"}],"refs":[{"type":"clause","id":"c-7"}],"model_revision":"3"}"#;

#[test]
fn a_structured_question_is_answered_with_a_choice_and_the_thread_keeps_both() {
    let (_root, w) = workspace();
    let source = project(&w, "source");
    let engine = w.project_engine(Some(&source)).unwrap();
    let waiting = ask(&engine, &source, CHOICE);

    // The question reached the ticket as the recipient raised it, and is the open one.
    let thread = &waiting.value["thread"];
    assert_eq!(thread["rounds"], 1);
    assert_eq!(thread["open_question_seq"], 1);
    assert_eq!(thread["messages"][0]["kind"], "choose_option");
    assert_eq!(
        thread["messages"][0]["body"]["options"][1]["id"],
        "effective"
    );
    assert_eq!(thread["messages"][0]["body"]["refs"][0]["id"], "c-7");
    assert_eq!(thread["messages"][0]["body"]["model_revision"], "3");

    // An answer outside the offered options, and a choice question without a choice, both fail
    // and leave the ticket exactly as it was.
    for bad in [json!({"choice":"expiry"}), json!({})] {
        let refused = dispatch(
            &w,
            "workflow.delegation.answer",
            &answer(&source, "bad", waiting.revision, bad),
            RequestOrigin::Fixture,
        );
        assert!(refused.is_err());
    }
    assert_eq!(
        ledger::item(&engine, &format!("out:{ID}"))
            .unwrap()
            .revision,
        waiting.revision
    );

    let params = answer(
        &source,
        "answer-1",
        waiting.revision,
        json!({"choice":"effective","refs":[{"type":"clause","id":"c-7"}]}),
    );
    let pending = dispatch(
        &w,
        "workflow.delegation.answer",
        &params,
        RequestOrigin::Fixture,
    )
    .unwrap();
    assert_eq!(pending["value"]["status"], "answer_pending");
    assert_eq!(pending["value"]["answer"]["choice"], "effective");

    let messages = pending["value"]["thread"]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1]["from"], "source");
    assert_eq!(messages[1]["reply_to"], 1);
    assert_eq!(messages[1]["body"]["choice"], "effective");

    // The same command again is the same receipt, and adds nothing to the thread.
    let again = dispatch(
        &w,
        "workflow.delegation.answer",
        &params,
        RequestOrigin::Fixture,
    )
    .unwrap();
    assert_eq!(again["revision"], pending["revision"]);
    assert_eq!(
        again["value"]["thread"]["messages"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // What the step finally receives names the choice, in the option's own words.
    let delivered =
        answer_text(&pending["value"]["question"], &pending["value"]["answer"]).unwrap();
    assert!(delivered.starts_with("所选项：effective（生效日）"));
    assert!(delivered.ends_with("采用方案甲"));
}

#[test]
fn the_receiving_project_reads_an_answer_in_its_own_ticket() {
    let (_root, w) = workspace();
    let (source, receiver) = (project(&w, "source"), project(&w, "receiver"));
    let engine = w.project_engine(Some(&source)).unwrap();
    let target = w.project_engine(Some(&receiver)).unwrap();
    target
        .store
        .extension_state_put(
            ledger::NAMESPACE,
            &format!("in:{ID}"),
            Some(0),
            &running_ticket(&source),
        )
        .unwrap();
    let waiting = ask(&engine, &source, CHOICE);
    let params = answer(
        &source,
        "answer-1",
        waiting.revision,
        json!({"choice":"effective"}),
    );
    dispatch(
        &w,
        "workflow.delegation.answer",
        &params,
        RequestOrigin::Fixture,
    )
    .unwrap();
    let sent = ledger::item(&engine, &format!("out:{ID}")).unwrap();
    hand_over_thread(&target, &sent).unwrap();
    let received = ledger::item(&target, &format!("in:{ID}")).unwrap();
    let addenda = crate::domains::release::addenda::current(&received.value);
    assert_eq!(addenda.len(), 1);
    assert_eq!(addenda[0]["answer"], "生效日：采用方案甲");
    assert_eq!(received.value["status"], "running");
    assert!(
        received.value["thread"]["messages"][1]
            .get("materials")
            .is_none()
    );
    // Delivery is retried until it is confirmed.
    hand_over_thread(&target, &sent).unwrap();
    let again = ledger::item(&target, &format!("in:{ID}")).unwrap();
    assert_eq!(again.revision, received.revision);
}

#[test]
fn a_plain_question_still_takes_a_plain_answer() {
    let (_root, w) = workspace();
    let source = project(&w, "source");
    let engine = w.project_engine(Some(&source)).unwrap();
    let row = engine
        .store
        .extension_state_put(
            ledger::NAMESPACE,
            &format!("out:{ID}"),
            Some(0),
            &running_ticket(&source),
        )
        .unwrap();
    let plain =
        json!({"id":"b".repeat(64),"instance":"i","revision":1,"text":"请补充日期","turn_id":"t"});
    let waiting =
        ledger::update(&engine, &row, "waiting_input", json!({"question":plain})).unwrap();
    assert_eq!(
        waiting.value["thread"]["messages"][0]["kind"],
        "clarify_fact"
    );
    assert_eq!(
        waiting.value["thread"]["messages"][0]["body"]["text"],
        "请补充日期"
    );

    let done = dispatch(
        &w,
        "workflow.delegation.answer",
        &answer(&source, "plain-1", waiting.revision, json!({})),
        RequestOrigin::Fixture,
    )
    .unwrap();
    assert_eq!(done["value"]["status"], "answer_pending");
    assert!(done["value"]["answer"]["choice"].is_null());
    // A choice offered where there was nothing to choose from is refused.
    let refused = dispatch(
        &w,
        "workflow.delegation.answer",
        &answer(
            &source,
            "plain-2",
            done["revision"].as_u64().unwrap(),
            json!({"choice":"x"}),
        ),
        RequestOrigin::Fixture,
    );
    assert!(refused.is_err());
}

#[test]
fn an_answer_to_a_question_never_carries_a_holdout_value() {
    let scene = crate::domains::release::scene::open();
    let source = scene.h.instance.project_id.clone();
    let signed = json!({"contract":{},"verification":{"cases":[
        {"kind":"positive","input":{"n":1},"expected":{"count":3}},
        {"kind":"holdout","input":{"n":2},"expected":{"count":17,"code":"B-2002"}}]}});
    let output = json!({"execution_id":"e","value":signed});
    scene.record("h1-output", "workflow_output", "e", &output);
    let mut ticket = running_ticket(&source);
    ticket["request"]["entry"] = json!("sdk.domain-package.v2");
    ticket["source_basis"] = json!({"confirmation_id":"H1","output_id":"h1-output"});
    let row = scene
        .engine
        .store
        .extension_state_put(ledger::NAMESPACE, &format!("out:{ID}"), Some(0), &ticket)
        .unwrap();
    let asked = json!({"question":{"id":"b".repeat(64),"instance":"i","revision":1,
        "text":"怎样计数？","turn_id":"t"}});
    let waiting = ledger::update(&scene.engine, &row, "waiting_input", asked).unwrap();
    let reply = |command: &str, input: &str| {
        let extra = json!({"input":input,"intent":"supplement"});
        dispatch(
            &scene.w,
            "workflow.delegation.answer",
            &answer(&source, command, waiting.revision, extra),
            RequestOrigin::Fixture,
        )
    };
    for leaked in ["第二份样本 count 应为 17", "应得到 B-2002"] {
        let error = reply("leak", leaked).unwrap_err();
        assert!(error.message.contains("留验"), "{}", error.message);
        assert!(!error.message.contains("17") && !error.message.contains("B-2002"));
        let by_service = service_answer(
            &scene.w,
            &scene.engine,
            "root",
            ID,
            &"b".repeat(64),
            "manager",
            &json!({"input":leaked}),
        );
        assert!(by_service.unwrap_err().message.contains("留验"));
    }
    // Refused before it was stored; a rule in words, or a public value, passes.
    let now = ledger::item(&scene.engine, &format!("out:{ID}")).unwrap();
    assert_eq!(now.revision, waiting.revision);
    let done = reply("rule", "合计行不计数，例如公开用例 count 为 3").unwrap();
    assert_eq!(done["value"]["status"], "answer_pending");
}
