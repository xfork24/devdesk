//! Personal lessons on a real project database: authoritative records, immutable use and
//! outcome facts, indexed retrieval, ranking and the rejection of pre-v66 databases.
use devdesk_adapters::{GlobalStore, SqliteStore, experience::Reader};
use devdesk_core::{
    Command, InvocationContext,
    concurrency::{PreparedChangeSet, ReadSet, ResourceChange, ResourceKey, ResourceVersion},
    lesson_records::{new_lesson_change, outcome_change, use_change},
    ports::{AgentContextReader, ResourceCommitStore},
};
use devdesk_domain::*;
use serde_json::json;
use std::path::Path;

#[path = "../../../tests/support/runtime.rs"]
mod runtime;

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

mod engine_flow {
    use super::runtime;
    use super::*;
    use devdesk_adapters::FileArtifacts;
    use devdesk_core::{Engine, lesson_records::LessonContext};
    use std::sync::Arc;

    fn engine(root: &Path) -> (Engine, String) {
        let (store, pid) = project(root);
        let engine = Engine::new(
            Arc::new(store),
            Arc::new(FileArtifacts::new(
                SqliteStore::project_path(root, &pid).unwrap(),
            )),
            runtime::adapters(),
        )
        .with_context_reader(Arc::new(Reader::new(root.into())));
        engine.bootstrap().unwrap();
        (engine, pid)
    }

    fn context(pid: &str, request: &str) -> LessonContext {
        LessonContext {
            project: pid.into(),
            subject: "subject".into(),
            origin_agent_instance_id: "instance".into(),
            role_ref: "role".into(),
            request_id: request.into(),
            known_snapshots: ["snapshot".to_owned()].into(),
            human_approved: false,
        }
    }

    fn proposed(text: &str, confidence: f64, evidence: usize) -> ProposedLesson {
        ProposedLesson {
            title: "T".into(),
            lesson: text.into(),
            applicability: Applicability::default(),
            evidence: (0..evidence)
                .map(|_| LessonEvidence {
                    snapshot_id: "snapshot".into(),
                    session_id: None,
                    turn_id: None,
                    step_execution_id: None,
                })
                .collect(),
            confidence,
            portable: false,
        }
    }

    fn ids(summary: &serde_json::Value, key: &str) -> Vec<String> {
        summary[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn extraction_adds_updates_merges_and_retires_under_the_host_gate() {
        let root = tempfile::tempdir().unwrap();
        let (engine, pid) = engine(root.path());
        // Whatever confidence a lesson claims, it starts as a candidate until a person approves.
        let first = engine
            .apply_lesson_proposal(
                &context(&pid, "r1"),
                &LessonProposal {
                    operations: vec![
                        LessonOperation::Add {
                            lesson: proposed("weak lesson text", 0.2, 1),
                        },
                        LessonOperation::Add {
                            lesson: proposed("strong lesson text", 0.9, 1),
                        },
                    ],
                },
            )
            .unwrap();
        let added = ids(&first, "added");
        assert_eq!(added.len(), 2);
        let status = |id: &str| engine.read_lesson(&pid, id).unwrap().unwrap().0.status;
        assert_eq!(status(&added[0]), LessonStatus::Candidate);
        assert_eq!(status(&added[1]), LessonStatus::Candidate);
        // Replaying the same run is idempotent.
        let again = engine
            .apply_lesson_proposal(
                &context(&pid, "r1"),
                &LessonProposal {
                    operations: vec![
                        LessonOperation::Add {
                            lesson: proposed("weak lesson text", 0.2, 1),
                        },
                        LessonOperation::Add {
                            lesson: proposed("strong lesson text", 0.9, 1),
                        },
                    ],
                },
            )
            .unwrap();
        assert_eq!(again, first);
        // Update supersedes; merge folds two into one; retire ends one.
        let second = engine
            .apply_lesson_proposal(
                &context(&pid, "r2"),
                &LessonProposal {
                    operations: vec![LessonOperation::Update {
                        lesson_id: added[1].clone(),
                        lesson: proposed("better strong lesson", 0.9, 2),
                    }],
                },
            )
            .unwrap();
        assert_eq!(status(&added[1]), LessonStatus::Superseded);
        let replacement = ids(&second, "added").remove(0);
        let replacement_lesson = engine.read_lesson(&pid, &replacement).unwrap().unwrap().0;
        assert_eq!(
            replacement_lesson.supersedes.as_deref(),
            Some(added[1].as_str())
        );
        assert_eq!(replacement_lesson.status, LessonStatus::Candidate);
        let third = engine
            .apply_lesson_proposal(
                &context(&pid, "r3"),
                &LessonProposal {
                    operations: vec![LessonOperation::Merge {
                        lesson_ids: vec![added[0].clone(), replacement.clone()],
                        lesson: proposed("merged lesson text", 0.9, 1),
                    }],
                },
            )
            .unwrap();
        assert_eq!(status(&added[0]), LessonStatus::Superseded);
        assert_eq!(status(&replacement), LessonStatus::Superseded);
        let merged = ids(&third, "added").remove(0);
        engine
            .apply_lesson_proposal(
                &context(&pid, "r4"),
                &LessonProposal {
                    operations: vec![LessonOperation::Retire {
                        lesson_id: merged.clone(),
                        reason: "no longer applies".into(),
                    }],
                },
            )
            .unwrap();
        assert_eq!(status(&merged), LessonStatus::Retired);
        // A retired lesson cannot be operated on again.
        assert!(
            engine
                .apply_lesson_proposal(
                    &context(&pid, "r5"),
                    &LessonProposal {
                        operations: vec![LessonOperation::Retire {
                            lesson_id: merged,
                            reason: "again".into(),
                        }],
                    },
                )
                .is_err()
        );
    }

    #[test]
    fn the_host_rejects_foreign_evidence_other_subjects_and_unknown_targets() {
        let root = tempfile::tempdir().unwrap();
        let (engine, pid) = engine(root.path());
        let mut foreign = context(&pid, "r1");
        foreign.known_snapshots = ["another".to_owned()].into();
        let add = LessonProposal {
            operations: vec![LessonOperation::Add {
                lesson: proposed("some lesson", 0.9, 1),
            }],
        };
        assert!(engine.apply_lesson_proposal(&foreign, &add).is_err());
        let created = engine
            .apply_lesson_proposal(&context(&pid, "r2"), &add)
            .unwrap();
        let id = ids(&created, "added").remove(0);
        let mut other = context(&pid, "r3");
        other.subject = "someone-else".into();
        let retire = LessonProposal {
            operations: vec![LessonOperation::Retire {
                lesson_id: id,
                reason: "x".into(),
            }],
        };
        assert!(engine.apply_lesson_proposal(&other, &retire).is_err());
        let missing = LessonProposal {
            operations: vec![LessonOperation::Retire {
                lesson_id: "nope".into(),
                reason: "x".into(),
            }],
        };
        assert!(
            engine
                .apply_lesson_proposal(&context(&pid, "r4"), &missing)
                .is_err()
        );
    }

    #[test]
    fn repeated_harmful_outcomes_suspend_a_lesson_and_stop_it_being_offered() {
        let root = tempfile::tempdir().unwrap();
        let (engine, pid) = engine(root.path());
        let created = engine
            .apply_lesson_proposal(
                &LessonContext {
                    human_approved: true,
                    ..context(&pid, "r1")
                },
                &LessonProposal {
                    operations: vec![LessonOperation::Add {
                        lesson: proposed("check totals before sending", 0.9, 1),
                    }],
                },
            )
            .unwrap();
        let id = ids(&created, "added").remove(0);
        let mut suspended = false;
        for n in 0..6 {
            let fact = LessonUse {
                use_id: format!("u{n}"),
                lesson_id: id.clone(),
                session_id: "s".into(),
                turn_id: format!("t{n}"),
                step_execution_id: None,
            };
            // The use fact commits with the dispatch; here we write it directly.
            let (revision, changes) = (0, vec![use_change(&pid, &fact)]);
            let versions = changes
                .iter()
                .map(|c| ResourceVersion {
                    resource: c.resource.clone(),
                    revision,
                })
                .collect();
            engine
                .store
                .commit_changes(&PreparedChangeSet {
                    command_id: format!("use-{n}"),
                    fingerprint: format!("use-{n}"),
                    read_set: ReadSet::new(versions).unwrap(),
                    changes,
                    result: json!({}),
                    time: 1,
                })
                .unwrap();
            suspended = engine
                .judge_lesson_outcome(
                    &pid,
                    &LessonOutcome {
                        use_id: fact.use_id,
                        lesson_id: id.clone(),
                        verdict: LessonVerdict::Harmful,
                        source: OutcomeSource::Review,
                    },
                )
                .unwrap();
            if suspended {
                assert!(n >= 4, "needs enough uses before judging");
                break;
            }
        }
        assert!(suspended);
        assert_eq!(
            engine.read_lesson(&pid, &id).unwrap().unwrap().0.status,
            LessonStatus::Suspended
        );
        let query = LessonQuery {
            task: "check totals before sending".into(),
            k: 3,
            token_budget: 800,
            now: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
            ..LessonQuery::default()
        };
        assert!(
            Reader::new(root.path().into())
                .lessons(&pid, "subject", &query)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn the_reader_finds_whose_work_it_was_and_which_uses_are_still_open() {
        let root = tempfile::tempdir().unwrap();
        let (engine, pid) = engine(root.path());
        let reader = Reader::new(root.path().into());
        let created = engine
            .apply_lesson_proposal(
                &context(&pid, "r1"),
                &LessonProposal {
                    operations: vec![LessonOperation::Add {
                        lesson: proposed("check totals", 0.9, 1),
                    }],
                },
            )
            .unwrap();
        let id = ids(&created, "added").remove(0);
        let write = |changes: Vec<ResourceChange>| {
            let name = changes[0].resource.id.clone();
            let versions = changes
                .iter()
                .map(|change| ResourceVersion {
                    resource: change.resource.clone(),
                    revision: 0,
                })
                .collect();
            engine
                .store
                .commit_changes(&PreparedChangeSet {
                    command_id: name.clone(),
                    fingerprint: name,
                    read_set: ReadSet::new(versions).unwrap(),
                    changes,
                    result: json!({}),
                    time: 1,
                })
                .unwrap();
        };
        let used = |name: &str, step: Option<&str>| LessonUse {
            use_id: name.into(),
            lesson_id: id.clone(),
            session_id: "s".into(),
            turn_id: "t".into(),
            step_execution_id: step.map(str::to_owned),
        };
        for fact in [used("a", Some("x")), used("b", Some("y")), used("c", None)] {
            write(vec![use_change(&pid, &fact)]);
        }
        let open = || -> Vec<_> {
            let rows = reader.open_lesson_uses(&pid).unwrap();
            rows.into_iter().map(|used| used.use_id).collect()
        };
        assert_eq!(open(), ["a", "b"]);
        engine
            .judge_lesson_outcome(
                &pid,
                &LessonOutcome {
                    use_id: "a".into(),
                    lesson_id: id.clone(),
                    verdict: LessonVerdict::Helpful,
                    source: OutcomeSource::StepResult,
                },
            )
            .unwrap();
        assert_eq!(open(), ["b"]);
        let listed = reader.lesson_list(&pid).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].1.used, listed[0].1.helpful), (3, 1));

        let mut row = devdesk_core::extension_runtime::record(
            "experience",
            "e1".into(),
            devdesk_domain::Scope::project(&pid),
            "experience".into(),
            1,
            None,
            json!({"agent_revision_id":"agent:1","agent_instance_id":"i","snapshot_id":"snap",
                "session_id":"s","step_execution_id":"x"}),
            false,
        );
        row.id = "e1".into();
        write(vec![ResourceChange {
            resource: ResourceKey::new("governance", "e1"),
            value: row.to_storage(),
        }]);
        for work in ["x", "s"] {
            let found = reader.experience_sources(&pid, work).unwrap();
            assert_eq!(found[0].agent_revision_id, "agent:1");
            assert_eq!(found[0].evidence.snapshot_id, "snap");
        }
        assert!(reader.experience_sources(&pid, "other").unwrap().is_empty());
    }
}
