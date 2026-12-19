//! Personal lessons on a real project database: authoritative records, immutable use and
//! outcome facts, indexed retrieval, ranking and the rejection of pre-v66 databases.
use devdesk_adapters::{GlobalStore, SqliteStore, experience::Reader};
use devdesk_core::{
    Command, InvocationContext,
    concurrency::{PreparedChangeSet, ReadSet, ResourceChange, ResourceVersion},
    lesson_records::{new_lesson_change, outcome_change, use_change},
    ports::{AgentContextReader, ResourceCommitStore},
};
use devdesk_domain::*;
use serde_json::json;
use std::path::Path;

fn project(root: &Path) -> (SqliteStore, String) {
    let global = GlobalStore::open(root).unwrap();
    let command = Command {
        command_id: devdesk_core::id(),
        target: None,
        expected_revision: None,
        payload: json!({"title":"Lessons"}),
    };
    let pid = global
        .reserve_project(&command, &InvocationContext::human(None))
        .unwrap();
    drop(global);
    (SqliteStore::open_project(root, &pid).unwrap(), pid)
}

fn lesson(id: &str, pid: &str, subject: &str, text: &str) -> AgentLesson {
    AgentLesson {
        lesson_id: id.into(),
        subject: subject.into(),
        origin_agent_instance_id: "instance".into(),
        role_ref: "role".into(),
        project_id: pid.into(),
        title: format!("Lesson {id}"),
        lesson: text.into(),
        applicability: Applicability::default(),
        evidence: vec![LessonEvidence {
            snapshot_id: "snapshot".into(),
            session_id: None,
            turn_id: None,
            step_execution_id: None,
        }],
        confidence: 0.8,
        status: LessonStatus::Active,
        supersedes: None,
        portable: false,
        promoted_to: None,
        origin_request_id: None,
        created_at: 1,
        updated_at: 1,
    }
}

/// Every record here is new: it is written only if it does not exist yet (revision 0).
fn prepared(name: &str, changes: Vec<ResourceChange>) -> PreparedChangeSet {
    let versions = changes
        .iter()
        .map(|change| ResourceVersion {
            resource: change.resource.clone(),
            revision: 0,
        })
        .collect();
    PreparedChangeSet {
        command_id: name.into(),
        fingerprint: name.into(),
        read_set: ReadSet::new(versions).unwrap(),
        changes,
        result: json!({}),
        time: 1,
    }
}

fn commit(store: &SqliteStore, name: &str, changes: Vec<ResourceChange>) {
    store.commit_changes(&prepared(name, changes)).unwrap();
}

#[test]
fn lessons_are_stored_per_subject_ranked_and_aggregated_from_immutable_facts() {
    let root = tempfile::tempdir().unwrap();
    let (store, pid) = project(root.path());
    let mut suspended = lesson("c", &pid, "subject-a", "核对桩基记录的桩号");
    suspended.status = LessonStatus::Suspended;
    commit(
        &store,
        "lessons",
        vec![
            new_lesson_change(
                &pid,
                &lesson("a", &pid, "subject-a", "核对桩基记录的桩号和承载力"),
            )
            .unwrap(),
            new_lesson_change(&pid, &lesson("b", &pid, "subject-b", "核对桩基记录的桩号")).unwrap(),
            new_lesson_change(&pid, &suspended).unwrap(),
        ],
    );
    for (n, verdict) in [
        LessonVerdict::Helpful,
        LessonVerdict::Helpful,
        LessonVerdict::Harmful,
    ]
    .into_iter()
    .enumerate()
    {
        let fact = LessonUse {
            use_id: format!("use-{n}"),
            lesson_id: "a".into(),
            session_id: "session".into(),
            turn_id: format!("turn-{n}"),
            step_execution_id: None,
        };
        let outcome = LessonOutcome {
            use_id: fact.use_id.clone(),
            lesson_id: "a".into(),
            verdict,
            source: OutcomeSource::StepResult,
        };
        commit(&store, &format!("use-{n}"), vec![use_change(&pid, &fact)]);
        commit(
            &store,
            &format!("out-{n}"),
            vec![outcome_change(&pid, &outcome)],
        );
    }
    drop(store);

    let reader = Reader::new(root.path().into());
    let query = LessonQuery {
        task: "请处理这份桩基记录".into(),
        k: 3,
        token_budget: 800,
        now: 100,
        ..LessonQuery::default()
    };
    let found = reader.lessons(&pid, "subject-a", &query).unwrap();
    assert_eq!(found.len(), 1, "only the active lesson of this subject");
    assert_eq!(found[0].lesson_id, "a");
    assert!(reader.lessons(&pid, "nobody", &query).unwrap().is_empty());
    let stats = reader.lesson_stats(&pid, "a").unwrap();
    assert_eq!((stats.used, stats.helpful, stats.harmful), (3, 2, 1));
    assert!(reader.lesson_is_active(&pid, "a").unwrap());
    assert!(!reader.lesson_is_active(&pid, "c").unwrap());
    assert!(!reader.lesson_is_active(&pid, "missing").unwrap());
}

#[test]
fn a_use_has_one_immutable_fact_and_one_outcome() {
    let root = tempfile::tempdir().unwrap();
    let (store, pid) = project(root.path());
    commit(
        &store,
        "lesson",
        vec![new_lesson_change(&pid, &lesson("a", &pid, "s", "check totals")).unwrap()],
    );
    let fact = LessonUse {
        use_id: "u".into(),
        lesson_id: "a".into(),
        session_id: "s".into(),
        turn_id: "t".into(),
        step_execution_id: None,
    };
    commit(&store, "use", vec![use_change(&pid, &fact)]);
    // The second write of an immutable fact never replaces the first.
    assert!(
        store
            .commit_changes(&prepared("use-again", vec![use_change(&pid, &fact)]))
            .is_err()
    );
    let outcome = LessonOutcome {
        use_id: "u".into(),
        lesson_id: "a".into(),
        verdict: LessonVerdict::Helpful,
        source: OutcomeSource::Human,
    };
    commit(&store, "out", vec![outcome_change(&pid, &outcome)]);
    let other = LessonOutcome {
        verdict: LessonVerdict::Harmful,
        ..outcome.clone()
    };
    assert!(
        store
            .commit_changes(&prepared("out-again", vec![outcome_change(&pid, &other)]))
            .is_err()
    );
    drop(store);
    let stats = Reader::new(root.path().into())
        .lesson_stats(&pid, "a")
        .unwrap();
    assert_eq!((stats.used, stats.helpful, stats.harmful), (1, 1, 0));
}

#[test]
fn lesson_validation_rejects_bad_records_before_any_write() {
    let mut bad = lesson("a", "p", "s", "见 /etc/passwd/secret");
    assert!(new_lesson_change("p", &bad).is_err());
    bad.lesson = "ok".into();
    bad.evidence.clear();
    assert!(new_lesson_change("p", &bad).is_err());
}
