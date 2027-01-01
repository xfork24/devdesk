use super::super::evidence::{Assessment, Gap};
use super::*;

fn valid(opinion: &Value) {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../../../schemas/acceptance-opinion.schema.json"
    ))
    .unwrap();
    DomainPackages::validate_service(&schema, opinion)
        .unwrap_or_else(|e| panic!("{}: {opinion}", e.message));
}

fn concluded(found: Findings, point: &str) -> Value {
    let subject =
        json!({"root_instance_id":"r","execution_id":"waiting","output_id":"o","revision":1});
    let opinion = found.conclude(point, subject);
    valid(&opinion);
    opinion
}

/// The steps of a shipped plan, with the operations of each phase in place of
/// the phase as a run expands them.
fn plan(mut workflow: Value) -> Vec<StepDefinition> {
    let mut steps = Vec::new();
    for step in workflow["data"]["steps"].as_array_mut().unwrap() {
        match step["executor"]["operations"].take() {
            Value::Array(inner) => steps.extend(inner),
            _ => {
                step["executor"]
                    .as_object_mut()
                    .unwrap()
                    .remove("operations");
                steps.push(step.take());
            }
        }
    }
    for step in &mut steps {
        let step = step.as_object_mut().unwrap();
        // The catalog's note for readers is not part of a frozen step.
        step.remove("description");
        step.entry("stage").or_insert_with(|| json!("s"));
    }
    serde_json::from_value(json!(steps)).unwrap()
}

fn onboarding() -> Vec<StepDefinition> {
    plan(crate::domains::release::shipped::onboarding())
}

fn h1(issues: &[&str], review: Value, value: Value) -> Value {
    let mut found = Findings::default();
    let issues: Vec<String> = issues.iter().map(|s| (*s).to_owned()).collect();
    definition::rules(&mut found, &onboarding(), "definition", &issues);
    definition::topics(&mut found, &review, &value, "review");
    definition::questions(&mut found, &value, "definition");
    concluded(found, "definition")
}

fn review() -> Value {
    let checks: Vec<Value> = [
        "sources",
        "processing",
        "delivery",
        "exceptions",
        "engineering",
        "validation",
    ]
    .iter()
    .map(|t| json!({"topic":t,"verdict":"passed","evidence":format!("核对 {t}")}))
    .collect();
    json!({"checks":checks,"missing":[],"counterexamples":["空表"]})
}

#[test]
fn a_complete_definition_is_offered_with_every_rule_and_topic_answered() {
    let mut stated = review();
    stated["missing"] =
        json!([{"id":"M1","topic":"exceptions","issue":"缺空表处理","impact":"误报"}]);
    let value = json!({"complete":true,"open":[],
        "resolutions":[{"id":"M1","topic":"exceptions","resolution":"空表拒绝","evidence":"答复"}]});
    let opinion = h1(&[], stated, value);
    assert_eq!(opinion["conclusion"], "accept");
    let rows = opinion["criteria"].as_array().unwrap();
    assert!(rows.iter().any(|r| r["id"] == "S18"));
    let exceptions = rows
        .iter()
        .find(|r| r["id"] == "review.exceptions")
        .unwrap();
    assert!(
        exceptions["evidence"][1]
            .as_str()
            .unwrap()
            .contains("空表拒绝")
    );
    assert!(rows.iter().all(|r| r["verdict"] == "passed"));
}

#[test]
fn a_broken_rule_names_the_step_that_owns_the_field() {
    let done = json!({"complete":true,"open":[],"resolutions":[]});
    let opinion = h1(&["[S4] 服务标识没有以领域标识开头"], review(), done.clone());
    assert_eq!(opinion["conclusion"], "reject");
    assert_eq!(opinion["blocking"][0]["responsible_step"], "outline");
    let told = rework(&opinion);
    assert!(
        told.contains("[S4]") && told.contains("责任步骤 outline"),
        "{told}"
    );
    // A topic nobody reviewed is missing evidence, not a passed one.
    let mut short = review();
    short["checks"].as_array_mut().unwrap().pop();
    let opinion = h1(&[], short, done);
    assert_eq!(opinion["conclusion"], "reject");
    assert_eq!(opinion["blocking"][0]["id"], "review.validation");
    assert_eq!(opinion["blocking"][0]["responsible_step"], "review");
}

#[test]
fn an_open_business_question_needs_a_decision_and_carries_the_question() {
    let opinion = h1(
        &[],
        review(),
        json!({"complete":false,"open":["金额按含税还是不含税"],"resolutions":[]}),
    );
    assert_eq!(opinion["conclusion"], "needs_decision");
    assert_eq!(opinion["reasons"], json!(["金额按含税还是不含税"]));
    let silent = h1(&[], review(), json!({"open":[],"resolutions":[]}));
    assert_eq!(
        silent["conclusion"], "reject",
        "incomplete without a question"
    );
}

fn receipts(gaps: &[&str]) -> Assessment {
    Assessment {
        receipts: vec![
            json!({"id":"acceptance.build","rule":"E2","title":"构建与签署绑定","reference":{"build_id":"b"}}),
        ],
        gaps: gaps
            .iter()
            .filter_map(|id| Gap::stated("acceptance", id, "准确率不足".into()))
            .collect(),
    }
}

#[test]
fn missing_evidence_goes_to_whoever_can_supply_it() {
    let judged = |gaps: &[&str]| {
        let mut found = Findings::default();
        acceptance::receipts(&mut found, &receipts(gaps), "build", "implement");
        concluded(found, "acceptance")
    };
    assert_eq!(judged(&[])["conclusion"], "accept");
    let missed = judged(&["acceptance.holdout"]);
    assert_eq!(missed["conclusion"], "reject");
    assert_eq!(missed["blocking"][0]["responsible_step"], "implement");
    let page = judged(&["acceptance.page"]);
    assert_eq!(page["blocking"][0]["responsible_step"], "build");
}

#[test]
fn the_examiner_answers_every_open_item_including_what_the_product_role_left() {
    let open = json!([{"id":"B1","text":"两份材料合并为一张表"},{"id":"D1","text":"研发产品意见待关注：长名称换行"}]);
    let judged = |opinions: Value| {
        let mut found = Findings::default();
        let report = json!({"passed":true,"opinions":opinions});
        acceptance::opinions(&mut found, &open, &report, "acceptance", Some("handover"));
        concluded(found, "acceptance")
    };
    let first = json!({"id":"B1","verdict":"passed","evidence":"用例 2"});
    let missing = judged(json!([first]));
    assert_eq!(missing["conclusion"], "reject");
    assert_eq!(missing["blocking"][0]["id"], "D1");
    assert_eq!(missing["criteria"][1]["verdict"], "not_reviewed");
    let failed = judged(json!([first, {"id":"D1","verdict":"failed","evidence":"换行错位"}]));
    assert!(failed["reasons"][0].as_str().unwrap().contains("换行错位"));
    let passed = judged(json!([first, {"id":"D1","verdict":"passed","evidence":"已查"}]));
    assert_eq!(passed["conclusion"], "accept");
    // Nothing recorded shows it yet: the one who signs reads it, and the
    // hand-over still looks at it.
    let later = judged(
        json!([first, {"id":"D1","verdict":"not_reviewed","evidence":"没有首单",
        "defer":{"reason":"只在正式取件时出现","first_order_check":"核对正式文件的换行"}}]),
    );
    assert_eq!(later["conclusion"], "accept");
    assert_eq!(later["criteria"][1]["verdict"], "not_reviewed");
    assert_eq!(
        later["deferred"][0],
        json!({"item":"D1：没有首单。首单核对：核对正式文件的换行","owner_step":"handover"})
    );
    let unseen = |id: &str| json!({"id":id,"verdict":"not_reviewed","evidence":"没有记录"});
    assert_eq!(
        judged(json!([unseen("B1"), unseen("D1")]))["conclusion"],
        "reject"
    );
}

#[test]
fn a_reviewer_may_leave_only_delivery_rules_to_the_platform_receipt() {
    let rows = json!([{"id":"R1","verdict":"passed","evidence":"一致"},
        {"id":"R9","verdict":"not_reviewed","evidence":"由平台核对"},
        {"id":"A1","verdict":"passed","evidence":"已复现"}]);
    let judged = |rows: &Value, covered: bool| {
        let mut found = Findings::default();
        acceptance::verdicts(&mut found, rows, covered, &Default::default(), "implement");
        concluded(found, "acceptance")
    };
    assert_eq!(judged(&rows, true)["conclusion"], "accept");
    assert_eq!(judged(&rows, false)["conclusion"], "reject");
    let mut counter = rows.clone();
    counter[2] = json!({"id":"A1","verdict":"failed","evidence":"反例仍复现"});
    let refused = judged(&counter, true);
    assert_eq!(refused["blocking"][0]["id"], "A1");
    assert_eq!(refused["blocking"][0]["responsible_step"], "implement");
}

/// A repair is tested again by the build, after the delivery review. Sending the accepted
/// delivery back because that review could not see the result repeats the whole chain.
#[test]
fn a_repaired_scenario_is_settled_by_the_hold_out_run_of_this_candidate() {
    let rows = json!([{"id":"R1","verdict":"passed","evidence":"一致"},
        {"id":"A1","verdict":"passed","evidence":"澄清已落实"},
        {"id":"A2","verdict":"not_reviewed","evidence":"由构建重新试装核验"}]);
    let judged = |rows: &Value, addenda: &[Value]| {
        let mut found = Findings::default();
        let retested = acceptance::holdout_scenarios(addenda);
        acceptance::verdicts(&mut found, rows, true, &retested, "implement");
        concluded(found, "acceptance")
    };
    let all = [
        json!({"version":1,"kind":"clarification"}),
        json!({"version":2,"kind":"holdout_scenario"}),
    ];
    assert_eq!(judged(&rows, &all)["conclusion"], "accept");
    // Without such a run nothing shows that the scenario is mended.
    assert_eq!(judged(&rows, &[])["blocking"][0]["id"], "A2");
    // A clarification is the reviewer's to answer, and a counterexample stands.
    let mut open = rows.clone();
    open[1]["verdict"] = json!("not_reviewed");
    assert_eq!(judged(&open, &all)["blocking"][0]["id"], "A1");
    let mut failed = rows;
    failed[2]["verdict"] = json!("failed");
    assert_eq!(judged(&failed, &all)["blocking"][0]["id"], "A2");
}

#[test]
fn an_unmet_rollout_condition_blocks_h3() {
    let judged = |plan: Value| {
        let mut found = Findings::default();
        rollout::conditions(&mut found, &plan, "release");
        found.reasons.push("基线未变".into());
        concluded(found, "release")
    };
    assert_eq!(judged(json!({"open":[]}))["conclusion"], "accept");
    let open = judged(json!({"open":["等待业务方确认切换时间"]}));
    assert_eq!(open["conclusion"], "reject");
    assert_eq!(open["blocking"][0]["responsible_step"], "release");
}

fn packet(recommendation: &str, issues: Value) -> Value {
    let receipt = |sha: &str, id: &str| {
        json!({"status":"succeeded","candidate":sha,"operation_id":id,"exit_code":0,
            "assertion_failed":false,"waived":false})
    };
    json!({"publication":{"revision":"merged","source_revision":"source"},
        "review":{"approve":true,"summary":"代码评审通过"},
        "source_regression":receipt("source","1"),"merge_regression":receipt("merged","2"),
        "product_acceptance":{"recommendation":recommendation,"summary":"可用","evidence":[],"open_issues":issues}})
}

fn merged(inputs: &Value, delegated: bool) -> Value {
    let mut found = Findings::default();
    delivery::merge(
        &mut found,
        inputs,
        &|port| format!("step-{port}"),
        delegated,
    );
    concluded(found, "approval")
}

#[test]
fn what_the_product_role_left_open_becomes_a_condition_of_h2() {
    let ready = merged(&packet("ready", json!([])), true);
    assert_eq!(ready["conclusion"], "accept");
    assert_eq!(ready["deferred"], json!([]));
    let noted = packet("needs_attention", json!(["长名称换行"]));
    let deferred = merged(&noted, true);
    assert_eq!(deferred["conclusion"], "accept");
    assert_eq!(
        deferred["deferred"],
        json!([{"item":"长名称换行","owner_step":"acceptance"}])
    );
    // Nobody accepts this delivery later, so a person decides now.
    let alone = merged(&noted, false);
    assert_eq!(alone["conclusion"], "needs_decision");
    assert!(alone["reasons"][0].as_str().unwrap().contains("长名称换行"));
}

#[test]
fn a_merge_is_never_offered_on_a_hold_a_failed_review_or_another_commits_receipt() {
    for (pointer, value, step) in [
        (
            "/product_acceptance/recommendation",
            json!("hold"),
            "step-product_acceptance",
        ),
        (
            "/product_acceptance/recommendation",
            json!("needs_attention"),
            "step-product_acceptance",
        ),
        ("/review/approve", json!(false), "step-review"),
        (
            "/merge_regression/candidate",
            json!("older"),
            "step-merge_regression",
        ),
        (
            "/source_regression/waived",
            json!(true),
            "step-source_regression",
        ),
        ("/merge_regression", Value::Null, "step-merge_regression"),
    ] {
        let mut inputs = packet("ready", json!([]));
        *inputs.pointer_mut(pointer).unwrap() = value.clone();
        let opinion = merged(&inputs, true);
        assert_eq!(opinion["conclusion"], "reject", "{pointer} {value}");
        assert_eq!(opinion["blocking"][0]["responsible_step"], step);
    }
}

#[test]
fn a_review_is_judged_by_its_own_verdicts() {
    let judged = |value: Value| {
        let mut found = Findings::default();
        delivery::reviewed(&mut found, &value, "design");
        concluded(found, "design_review")
    };
    let good = json!({"approve":true,"summary":"可行",
        "checks":[{"key":"scope","passed":true,"evidence":"逐条对照"}],
        "criteria":[{"id":"R1","verdict":"not_reviewed","evidence":"由试装核对"}]});
    let accepted = judged(good.clone());
    assert_eq!(accepted["conclusion"], "accept");
    assert_eq!(accepted["deferred"].as_array().unwrap().len(), 1);
    let mut counter = good.clone();
    counter["criteria"][0]["verdict"] = json!("failed");
    assert_eq!(judged(counter)["blocking"][0]["responsible_step"], "design");
    let mut refused = good;
    refused["approve"] = json!(false);
    assert_eq!(judged(refused)["conclusion"], "reject");
    assert_eq!(
        judged(json!({"approve":true,"summary":"看过","checks":[],"criteria":[]}))["conclusion"],
        "reject",
        "an approval without evidence is missing evidence"
    );
}

#[test]
fn the_gate_adds_what_no_criterion_said_and_never_hides_an_unreadable_store() {
    let mut found = Findings::default();
    found.pass("a", "", "ok");
    assert!(gate(&mut found, Err(err("storage_busy", "忙")), "own").is_err());
    gate(
        &mut found,
        Err(err("invalid_params", "[E5] 待签内容与候选不符")),
        "own",
    )
    .unwrap();
    assert_eq!(found.blocking[0]["id"], "E5");
    // Already explained: no second item for the same refusal.
    gate(&mut found, Err(err("blocked", "其他说法")), "own").unwrap();
    assert_eq!(found.blocking.len(), 1);
    assert_eq!(cited("[S4] 文本"), Some("S4"));
    assert_eq!(cited("没有编号"), None);
}

#[test]
fn a_public_opinion_keeps_the_verdicts_and_drops_what_reviewers_quote() {
    let mut found = Findings::default();
    found.pass(
        "acceptance.build",
        "构建",
        "平台回执 {\"build_id\":\"private\"}",
    );
    found.pass("B1", "业务要求", "private narrative");
    found
        .reviewers
        .push(json!({"role":"r","agent_revision_id":"private","execution_id":"e"}));
    let opinion = concluded(found, "acceptance");
    let shown = public(&opinion);
    assert!(!shown.to_string().contains("private"), "{shown}");
    assert_eq!(shown["criteria"][1]["verdict"], "passed");
    assert!(
        shown.get("computed_at").is_none(),
        "time alone changes nothing"
    );
}

mod on_a_real_plan {
    //! The shipped software plan on a real store: a waiting merge approval.
    use super::*;
    use crate::domains::release::dispatch::scene;

    fn waiting(value: &Value) -> scene::Scene {
        let mut scene = scene::open();
        scene.plan(plan(crate::domains::release::shipped::software()));
        let data = json!({"execution_id":"run-approval","value":value});
        scene.record("packet", "workflow_output", "run-approval", &data);
        scene.edit(|instance| {
            for step in &mut instance.steps {
                if step.step == "approval" {
                    step.status = StepExecutionStatus::WaitingConfirmation;
                    step.outputs.insert("result".into(), "packet".into());
                } else {
                    step.status = StepExecutionStatus::Completed;
                }
            }
        });
        scene
    }

    #[test]
    fn a_hold_reaches_the_manager_with_the_step_to_send_back_and_no_person() {
        let scene = waiting(&json!({"inputs":packet("hold", json!([]))}));
        let resources = scene.resources("approval");
        let opinion = of(&scene.w, &scene.engine, &resources).unwrap().unwrap();
        valid(&opinion);
        assert_eq!(opinion["conclusion"], "reject");
        assert_eq!(opinion["decision_point"], "approval");
        assert_eq!(opinion["subject"]["output_id"], "packet");
        let told = confirmation_block_reason(&scene.w, &scene.engine, &resources).unwrap();
        assert!(told.contains("产品意见要求暂停"), "{told}");
        let producer = failed_trial_producer(&scene.w, &scene.engine, &resources).unwrap();
        assert_ne!(producer, "run-approval");
        assert!(producer.starts_with("run-"), "{producer}");
    }

    #[test]
    fn a_ready_candidate_is_offered_and_names_its_reviewers() {
        let scene = waiting(&json!({"inputs":packet("ready", json!([]))}));
        let resources = scene.resources("approval");
        let opinion = of(&scene.w, &scene.engine, &resources).unwrap().unwrap();
        assert_eq!(opinion["conclusion"], "accept");
        assert!(confirmation_block_reason(&scene.w, &scene.engine, &resources).is_none());
        // Nothing is decided at a finished step.
        assert!(
            of(&scene.w, &scene.engine, &scene.resources("review"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_repair_shows_the_receipts_that_settle_its_defect() {
        let receipt = json!({"operation_id":"op-1","status":"succeeded","candidate":"c0ffee",
            "recipe":{"files":["tests/boundary.test.mjs"]},"counts":{"passed":10,"failed":0,"tests":10}});
        let opinion = json!({"recommendation":"ready","summary":"五份回执齐全"});
        let text = delivery::repaired(
            "D3：缺少独立测试回执",
            &opinion,
            &[("boundary".into(), receipt)],
        );
        for part in [
            "D3：缺少独立测试回执",
            "boundary（succeeded，通过 10 项，失败 0 项",
            "tests/boundary.test.mjs",
            "提交 c0ffee",
            "执行 op-1",
            "ready：五份回执齐全",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        // Nothing that ran is said as plainly, so the examiner does not have to guess.
        let none = delivery::repaired("D3", &Value::Null, &[]);
        assert!(none.contains("没有在受托流程中执行过独立测试"), "{none}");
        assert!(none.contains("没有研发产品验收意见"));
    }

    /// Tests that ran on the implementing side are cited, not asked for again.
    #[test]
    fn the_verdict_on_each_kind_of_test_and_its_regressions_travel_with_the_candidate() {
        let criteria = json!({"required_cases":[{"id":"T1","kind":"boundary"},{"id":"T2","kind":"empty_result"}]});
        let review = |approve: bool, second: &str| {
            json!({"approve":approve,"criteria":[
                {"id":"T1","verdict":"passed","evidence":"tests/limits.test.mjs：1 张与 200 张"},
                {"id":"T2","verdict":second,"evidence":"tests/empty.test.mjs"},
                {"id":"AC-1","verdict":"passed","evidence":"tests/alarm.test.mjs:75 恰好等于阈值"},
                {"id":"AC-2","verdict":"not_reviewed","evidence":"留给试装"}]})
        };
        let receipt = json!({"operation_id":"op-1","candidate":"c0ffee","status":"succeeded",
            "counts":{"passed":36,"failed":0}});
        let sent = json!({"inputs":packet("ready", json!([]))});
        let first = delivery::cited(&criteria, &[("r1".into(), review(false, "failed"))]);
        assert_eq!(first["wanted"], json!(["T1", "T2"]));
        assert_eq!(
            first["cases"],
            json!([]),
            "a refused version proves nothing"
        );
        let mut sent = sent;
        sent["inputs"]["source_regression"] = receipt.clone();
        sent["inputs"]["merge_regression"] = receipt;
        let cited = delivery::cited(
            &criteria,
            &[
                ("r1".into(), review(false, "failed")),
                ("r2".into(), review(true, "passed")),
                ("p".into(), sent),
            ],
        );
        assert_eq!(cited["cases"][1]["review"], "r2");
        assert_eq!(cited["cases"][1]["evidence"], "tests/empty.test.mjs");
        // Only what the approving review found passed, and the kinds are not said twice.
        assert_eq!(
            cited["criteria"],
            json!([{"id":"AC-1","review":"r2","evidence":"tests/alarm.test.mjs:75 恰好等于阈值"}])
        );
        assert_eq!(first["criteria"], json!([]));
        assert_eq!(cited["regressions"][1]["operation_id"], "op-1");
        assert_eq!(cited["regressions"][0]["counts"]["passed"], 36);
    }

    #[test]
    fn work_the_product_role_left_open_is_read_for_the_accepting_side() {
        let nothing = json!({"route":"direct","delegation_id":""});
        let scene = waiting(&json!({"inputs":packet("ready", json!([]))}));
        assert!(
            delivery::deferred(&scene.w, &scene.engine, &nothing)
                .unwrap()
                .is_empty()
        );
        let items = delivery::items(&json!(["一", " ", "二"]));
        assert_eq!(items.len(), 2);
        assert_eq!(items[1]["id"], "D2");
        assert!(items[1]["text"].as_str().unwrap().contains("二"));
    }
}
