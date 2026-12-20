use super::*;

fn question() -> Value {
    json!({"id":"q","kind":"choose_option","options":[{"id":"a","label":"甲"},{"id":"b","label":"乙"}]})
}

fn fields(reason: &str) -> Option<Value> {
    structured_question(reason).map(|fields| {
        Value::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    })
}

#[test]
fn a_structured_question_carries_kind_options_and_references() {
    let q = fields(
        r#"@question{"question":"用哪个？","kind":"choose_option","options":[{"id":"a","label":"甲"}],"refs":[{"type":"clause","id":"c1"}],"model_revision":"r3"}"#,
    )
    .unwrap();
    assert_eq!(q["prompt"], "用哪个？");
    assert_eq!(q["kind"], "choose_option");
    assert_eq!(q["options"][0]["id"], "a");
    assert_eq!(q["refs"][0]["type"], "clause");
    assert_eq!(q["model_revision"], "r3");
}

#[test]
fn plain_and_malformed_questions_stay_plain() {
    for reason in [
        "请补充日期",
        r#"@question {"question":"只有问题"}"#,
        r#"@question{"question":"x","kind":"unknown"}"#,
        r#"@question{"question":"x","extra":1}"#,
        r#"@question{"question":"x","kind":"choose_option"}"#,
        r#"@question{"question":"x","options":[{"id":"a","label":"A"},{"id":"a","label":"B"}]}"#,
        r#"@question{"question":"x","refs":[{"type":"nope","id":"c"}]}"#,
        "@question{not json",
    ] {
        assert!(structured_question(reason).is_none(), "{reason}");
    }
}

#[test]
fn the_number_of_options_is_not_capped() {
    let many = (0..9)
        .map(|n| format!(r#"{{"id":"o{n}","label":"l"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    assert!(
        structured_question(&format!(
            r#"@question{{"question":"x","options":[{many}]}}"#
        ))
        .is_some()
    );
}

#[test]
fn an_answer_chooses_among_the_offered_options_only() {
    let q = question();
    assert_eq!(
        answer_structure(&json!({"choice":"a"}), &q).unwrap().0,
        Some("a".to_owned())
    );
    assert!(answer_structure(&json!({"choice":"z"}), &q).is_err());
    assert!(
        answer_structure(&json!({}), &q).is_err(),
        "a choice question needs a choice"
    );
    let plain = json!({"id":"q"});
    assert!(answer_structure(&json!({"choice":"a"}), &plain).is_err());
    assert_eq!(
        answer_structure(&json!({}), &plain).unwrap(),
        (None, vec![])
    );
}

#[test]
fn references_are_typed_and_not_capped() {
    let q = json!({"id":"q"});
    let refs = answer_structure(&json!({"refs":[{"type":"material","id":"m"}]}), &q)
        .unwrap()
        .1;
    assert_eq!(refs, vec![json!({"type":"material","id":"m"})]);
    assert!(answer_structure(&json!({"refs":[{"type":"bad","id":"m"}]}), &q).is_err());
    let many: Vec<Value> = (0..17)
        .map(|n| json!({"type":"clause","id":format!("c{n}")}))
        .collect();
    assert_eq!(
        answer_structure(&json!({"refs":many}), &q).unwrap().1.len(),
        17
    );
}

#[test]
fn the_chosen_option_leads_the_text_the_step_receives() {
    let q = question();
    let text = answer_text(&q, &json!({"input":"理由","choice":"b"})).unwrap();
    assert!(text.starts_with("所选项：b（乙）"));
    assert!(text.ends_with("理由"));
    assert_eq!(
        answer_text(&q, &json!({"input":"只有文字"})).unwrap(),
        "只有文字"
    );
}
