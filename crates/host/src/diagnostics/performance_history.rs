//! Explicit, typed history for opt-in performance fixtures. No external effects
//! or model completions are fabricated: discussion Turns were cancelled before
//! dispatch, and their messages are labelled fixture inputs.
use devdesk_core::{Engine, id};
use devdesk_domain::*;
use serde_json::{Value, json};

pub(super) fn seed(engine: &Engine, project: &str, scale: usize) {
    assert!([1, 10].contains(&scale));
    let discussion = project == GLOBAL_DISCUSSION_NAMESPACE;
    let (session_id, _) = crate::test_runtime::queue_conversation(engine, project);
    if !discussion {
        let existing = engine
            .store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .filter(|r| r.r#type == "domain_entity")
            .count();
        for n in existing..(100 * scale) {
            let entity_id = id();
            engine
                .write_domain_entity(
                    "fixture",
                    &Default::default(),
                    &devdesk_core::Command {
                        command_id: id(),
                        target: Some(entity_id),
                        expected_revision: Some(0),
                        payload: json!({
                            "type_ref": "software-development.feature:1",
                            "data": {"title": format!("History fixture {n}")},
                            "relations": {},
                        }),
                    },
                    &devdesk_core::InvocationContext::human(Some(project.into())),
                )
                .unwrap();
        }
    }
    engine
        .store
        .seed_fixture_state(None, &mut |s| {
            let mut session = s
                .sessions
                .iter()
                .find(|r| r.id == session_id)
                .unwrap()
                .clone();
            for turn in s.turns.iter_mut().filter(|t| t.session_id == session_id) {
                turn.status = TurnStatus::Cancelled;
                turn.cancel_requested = true;
                turn.finished = Some(1);
            }
            for original in s.sessions.iter_mut().filter(|r| r.id == session_id) {
                original.lifecycle = Some(SessionLifecycle::Closed);
            }
            session.lifecycle = Some(SessionLifecycle::Closed);
            for n in 0..100 * scale {
                let mut session = session.clone();
                session.id = id();
                for turn_index in 0..20 {
                    let turn_id = id();
                    let input = format!(
                        "Cancelled performance fixture input {n}/{turn_index}; no model dispatched"
                    );
                    s.turns.push(ConversationTurn {
                        id: turn_id.clone(),
                        project_id: project.into(),
                        session_id: session.id.clone(),
                        client_message_id: id(),
                        input_digest: configuration_hash(&input),
                        input,
                        input_snapshot: None,
                        code_view: None,
                        source_revision: None,
                        status: TurnStatus::Cancelled,
                        external_message: None,
                        external_turn: None,
                        consumed: false,
                        cancel_requested: true,
                        started: None,
                        finished: Some(1),
                        revision: 1,
                    });
                    for sequence in 0..5 {
                        s.conversation_events.push(ConversationEvent {
                            id: id(),
                            session_id: session.id.clone(),
                            turn_id: turn_id.clone(),
                            sequence: turn_index * 5 + sequence + 1,
                            deduplication_key: id(),
                            kind: ConversationEventKind::User,
                            content: format!(
                                "Explicit cancelled fixture history {n}/{turn_index}/{sequence}"
                            ),
                            artifact_id: None,
                            time: 1,
                            mode: MessageMode::Full,
                            provider_item: None,
                        });
                    }
                }
                s.sessions.push(session);
            }
            Ok(Value::Null)
        })
        .unwrap();
    let state = engine.store.snapshot().unwrap();
    let entities = state
        .governance
        .iter()
        .filter(|r| r.r#type == "domain_entity")
        .count();
    assert!(discussion || entities >= 100 * scale);
    assert!(state.turns.len() >= 2_000 * scale);
    assert_eq!(state.conversation_events.len(), 10_000 * scale);
    let sessions = state
        .sessions
        .iter()
        .map(|s| s.id.as_str())
        .collect::<std::collections::HashSet<_>>();
    assert!(
        state
            .turns
            .iter()
            .all(|t| sessions.contains(t.session_id.as_str()))
    );
    eprintln!(
        "PERFORMANCE_HISTORY={}",
        json!({"project":project,"entities":entities,"turns":state.turns.len(),"conversation_events":state.conversation_events.len(),"scale":scale,"discussion_kind":"cancelled_before_dispatch"})
    );
}
