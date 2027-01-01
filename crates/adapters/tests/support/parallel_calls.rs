use super::*;
use devdesk_core::concurrency::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Another call of the same batch moves the controller between the read and the commit that
/// admits this one, as often as `moves` says.
struct MovedController {
    inner: Arc<dyn ProjectStore>,
    moves: AtomicUsize,
}
delegate_aux_store_ports!(MovedController);
impl ResourceCommitStore for MovedController {
    fn root(&self) -> String {
        self.inner.root()
    }
    fn snapshot(&self) -> Result<ProjectState> {
        self.inner.snapshot()
    }
    delegated_resource_commit_store!();
    fn submit_changes(&self, prepared: &PreparedChangeSet) -> Result<CommitOutcome> {
        let admitted = prepared
            .changes
            .iter()
            .find(|change| {
                change.value["type"] == "controller_tool_call"
                    && change.value["data"]["status"] == "prepared"
            })
            .map(|change| change.value["definition_id"].as_str().unwrap().to_owned());
        if let Some(controller) = admitted
            && self
                .moves
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
        {
            self.move_on(&controller)?;
        }
        self.inner.submit_changes(prepared)
    }
}
impl MovedController {
    fn move_on(&self, controller: &str) -> Result<()> {
        let key = ResourceKey::new("governance", controller);
        let row = self
            .inner
            .read_resources(std::slice::from_ref(&key))?
            .remove(0);
        let mut value = row.value.unwrap();
        value["revision"] = json!(row.revision + 1);
        self.inner.commit_changes(&PreparedChangeSet {
            command_id: id(),
            fingerprint: id(),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: key.clone(),
                revision: row.revision,
            }])?,
            changes: vec![ResourceChange {
                resource: key,
                value,
            }],
            result: Value::Null,
            time: 1,
        })?;
        Ok(())
    }
}

#[test]
fn a_call_is_admitted_after_another_call_of_its_batch_moved_the_controller() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(NativeManager::default());
    let root = start(&e, document());
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    let store = Arc::new(MovedController {
        inner: e.store.clone(),
        moves: AtomicUsize::new(3),
    });
    e.store = store.clone();
    let rows = |kind: &str| {
        e.store
            .snapshot()
            .unwrap()
            .governance
            .into_iter()
            .filter(|row| row.r#type == kind)
            .collect::<Vec<_>>()
    };
    for _ in 0..20 {
        drive_manager_cycle(&e, true, false);
        if !rows("controller_tool_call").is_empty() {
            break;
        }
    }
    let calls = rows("controller_tool_call");
    assert_eq!(
        calls.len(),
        1,
        "{:?}",
        rows("provider_poll_pending")
            .iter()
            .map(|row| &row.data)
            .collect::<Vec<_>>()
    );
    assert_eq!(store.moves.load(Ordering::SeqCst), 0);
    e.tick_conversations(1).unwrap();
    assert!(
        rows("provider_poll_pending")
            .iter()
            .all(|row| row.data["status"] == "completed")
    );
    e.drive_controllers().unwrap();
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "awaiting_acceptance"
    );
}
