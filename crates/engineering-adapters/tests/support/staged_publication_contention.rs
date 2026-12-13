//! Resume a real staged engineering action; only the remote Git port is substituted.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockAt {
    BeforeStage,
    AfterWrite,
    UnknownWrite,
    Cancel,
}
struct Remote {
    writes: AtomicUsize,
    lookups: AtomicUsize,
    value: Mutex<Option<RepositoryReceipt>>,
    lose_ack: bool,
}
impl devdesk_engineering::ports::Git for Remote {
    fn candidate(&self, _: &RepositoryContext, _: &str, _: &str, _: &str) -> Result<String> {
        panic!("source recovery cannot create a new candidate")
    }
    fn advance(&self, _: &RepositoryContext, _: &str, _: &str, _: &str, _: &str) -> Result<String> {
        panic!("source recovery cannot advance a target")
    }
    fn repository_operation(&self, operation: &RepositoryOperation) -> Result<RepositoryReceipt> {
        let RepositoryAction::PublishRef {
            branch, revision, ..
        } = &operation.action
        else {
            panic!("only source publication is granted")
        };
        self.writes.fetch_add(1, Ordering::SeqCst);
        let result = RepositoryReceipt::PublishedRef {
            branch: branch.clone(),
            revision: revision.clone(),
        };
        if self.lose_ack {
            return Err(err(
                "needs_reconciliation",
                "original remote receipt is unavailable",
            )
            .technical_unknown());
        }
        *self.value.lock().unwrap() = Some(result.clone());
        Ok(result)
    }
    fn inspect_repository_operation(
        &self,
        _: &RepositoryOperation,
    ) -> Result<Option<RepositoryReceipt>> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        Ok(self.value.lock().unwrap().clone())
    }
}
struct BusyStage {
    inner: Arc<dyn ports::ProjectStore>,
    at: BlockAt,
    remaining: AtomicUsize,
}
delegate_aux_store_ports!(BusyStage);
impl ResourceCommitStore for BusyStage {
    fn root(&self) -> String {
        self.inner.root()
    }
    fn snapshot(&self) -> Result<ProjectState> {
        self.inner.snapshot()
    }
    fn namespace(&self) -> concurrency::StoreNamespace {
        self.inner.namespace()
    }
    fn replay_commit(
        &self,
        command: &str,
        fingerprint: &str,
    ) -> Result<Option<concurrency::CommitReceipt>> {
        self.inner.replay_commit(command, fingerprint)
    }
    fn observe_query(&self, stage: &'static str) -> Box<dyn ports::QueryObservation> {
        self.inner.observe_query(stage)
    }
    fn event_cursor(&self) -> Result<u64> {
        self.inner.event_cursor()
    }
    fn event_hints_after(
        &self,
        cursor: u64,
        limit: usize,
    ) -> Result<Vec<devdesk_core::read_models::TailEvent>> {
        self.inner.event_hints_after(cursor, limit)
    }
    fn events_after(&self, cursor: u64, limit: usize) -> Result<Vec<Event>> {
        self.inner.events_after(cursor, limit)
    }
    fn subscribe_changes(&self, listener: std::sync::Weak<dyn Fn() + Send + Sync>) {
        self.inner.subscribe_changes(listener)
    }
    fn project_id(&self) -> Option<String> {
        self.inner.project_id()
    }
    fn read_resources(
        &self,
        keys: &[concurrency::ResourceKey],
    ) -> Result<Vec<concurrency::ResourceSnapshot>> {
        if matches!(self.at, BlockAt::BeforeStage | BlockAt::Cancel)
            && keys.iter().any(|key| {
                key.kind == "governance" && key.id.starts_with("platform-publish-stage:")
            })
            && self
                .remaining
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
        {
            return Err(err(
                "storage_busy",
                "original publication stage metadata is contended",
            )
            .technical_not_applied());
        }
        self.inner.read_resources(keys)
    }
    fn submit_changes(
        &self,
        prepared: &concurrency::PreparedChangeSet,
    ) -> Result<concurrency::CommitOutcome> {
        if self.at == BlockAt::AfterWrite
            && prepared.changes.iter().any(|change| {
                change.value["type"] == "platform_effect_observation"
                    && change.value["definition_id"]
                        .as_str()
                        .is_some_and(|key| key.starts_with("platform-publish-stage:"))
            })
            && self
                .remaining
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
        {
            return Err(err(
                "storage_busy",
                "original source write returned before its observation could commit",
            )
            .technical_not_applied());
        }
        self.inner.submit_changes(prepared)
    }
}
#[test]
fn staged_publication_waits_for_original_metadata_without_spending_a_business_retry() {
    recover(BlockAt::BeforeStage);
}
#[test]
fn staged_publication_inspects_the_original_write_after_local_observation_contention() {
    recover(BlockAt::AfterWrite);
}
#[test]
fn staged_publication_never_resends_an_unknown_write() {
    recover(BlockAt::UnknownWrite);
}
#[test]
fn staged_publication_cancellation_during_local_contention_grants_no_remote_write() {
    recover(BlockAt::Cancel);
}

fn recover(at: BlockAt) {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let remote = Arc::new(Remote {
        writes: AtomicUsize::new(0),
        lookups: AtomicUsize::new(0),
        value: Mutex::new(None),
        lose_ack: at == BlockAt::UnknownWrite,
    });
    devdesk_engineering::set_engine_git(&mut e, remote.clone());
    let revision = "a".repeat(40);
    let template = publish(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Source"}],"steps":[{"key":"publish","name":"Publish frozen source","stage":"work","executor":{"type":"tool","tool_ref":"engineering-tool-source-publish:2","arguments":{"workspace":{"type":"constant","value":{"revision":revision}}}},"outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}}]}),
    );
    let project = command(
        &e,
        "project.create",
        None,
        json!({"title":"Staged source metadata contention"}),
    )
    .unwrap();
    let pid = project["id"].as_str().unwrap();
    let root = command(
        &e,
        "workflow.start",
        Some(pid),
        json!({"workflow_ref":template["id"],"role_agent_bindings":{}}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    control_fixture::evaluate(&e).unwrap();
    for row in e.pending_workflow_intents().unwrap() {
        assert_eq!(row.data["method"], "workflow.tool.execute");
        let c: Command = serde_json::from_value(row.data["command"].clone()).unwrap();
        let prepared = e.prepare_configured_platform(&c).unwrap().unwrap();
        let result = e.enqueue_prepared_platform_tool(&c, prepared.request(), &prepared);
        e.observe_workflow_intent(&row, &result).unwrap();
        result.unwrap();
    }
    let state = e.store.snapshot().unwrap();
    let original = state
        .governance
        .iter()
        .find(|row| row.r#type == "platform_call")
        .unwrap()
        .clone();
    let call_id = original.id.clone();
    let request: PlatformToolRequest =
        serde_json::from_value(original.data["request"].clone()).unwrap();
    let authority = serde_json::from_value(original.data["workflow_authority"].clone()).unwrap();
    let live = e.store.workflow_tool_facts(&authority, pid).unwrap();
    assert!(live.allowed);
    let basis = live
        .versions
        .into_iter()
        .filter(|version| version.resource != concurrency::ResourceKey::new("governance", &call_id))
        .collect::<Vec<_>>();
    let effect_id = format!("platform-effect:{call_id}");
    let context = RepositoryContext {
        project: pid.into(),
        workspace: Workspace {
            repository: "fixture/isolated".into(),
            path: "/fixture/repository".into(),
            mainline: "codex/agent-teams-acceptance-target".into(),
        },
        source: CodeLocation {
            owner: pid.into(),
            worktree: "/fixture/source".into(),
            branch: "codex/agent-teams-acceptance-source".into(),
        },
        target: CodeLocation {
            owner: pid.into(),
            worktree: "/fixture/target".into(),
            branch: "codex/agent-teams-acceptance-target".into(),
        },
        origin: Origin::External,
    };
    let mut effect = original.clone();
    effect.id = effect_id.clone();
    effect.definition_id = call_id.clone();
    effect.r#type = "platform_effect_intent".into();
    effect.revision = 1;
    effect.immutable = true;
    effect.refs.clear();
    effect.data = json!({"request_digest":configuration_hash(&request),"call_version":{"resource":{"kind":"governance","id":call_id},"revision":original.revision+1},
        "plan":{"action":{"EngineExtension":{"extension_id":"engineering.git/1","handler":"git.source.publish","read_only":false,"staged":true,"plan":{"Delivery":{"Source":{"context":context,"revision":revision,"operation":id()}}}}},"basis":basis,"changes":[],"head":null,"fence":null,"permit":null}});
    effect.content_hash = content_digest(&effect.refs, &effect.data);
    e.store
        .seed_fixture_state(None, &mut |state| {
            let call = state
                .governance
                .iter_mut()
                .find(|row| row.id == call_id)
                .unwrap();
            call.data["status"] = json!("running");
            call.data["effect_id"] = json!(effect_id);
            call.data["remote_effect"] = json!("unknown");
            call.revision += 1;
            call.content_hash = content_digest(&call.refs, &call.data);
            state.governance.push(effect.clone());
            Ok(Value::Null)
        })
        .unwrap();
    let storage = Arc::new(BusyStage {
        inner: e.store.clone(),
        at,
        remaining: AtomicUsize::new(11),
    });
    e.store = storage.clone();
    if at == BlockAt::Cancel {
        e.drive_platform_tools().unwrap();
        assert_eq!(remote.writes.load(Ordering::SeqCst), 0);
        command(
            &e,
            "workflow.cancel",
            Some(&root),
            json!({"reason":"Cancel before any source stage started"}),
        )
        .unwrap();
    }
    for _ in 0..32 {
        e.drive_platform_tools().unwrap();
    }
    let state = e.store.snapshot().unwrap();
    let call = state
        .governance
        .iter()
        .find(|row| row.id == call_id)
        .unwrap();
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|row| row.r#type == "platform_effect_intent" && row.definition_id == call_id)
            .count(),
        1
    );
    assert_eq!(call.data["effect_id"], effect_id);
    match at {
        BlockAt::Cancel => {
            assert_eq!(remote.writes.load(Ordering::SeqCst), 0);
            assert_ne!(call.data["status"], "succeeded");
        }
        BlockAt::UnknownWrite => {
            assert_eq!(remote.writes.load(Ordering::SeqCst), 1);
            assert_eq!(call.data["status"], "needs_reconciliation");
        }
        BlockAt::BeforeStage | BlockAt::AfterWrite => {
            assert_eq!(call.data["status"], "succeeded", "{:?}", call.data["error"]);
            assert_eq!(storage.remaining.load(Ordering::SeqCst), 0);
            assert_eq!(remote.writes.load(Ordering::SeqCst), 1);
            if at == BlockAt::AfterWrite {
                assert!(remote.lookups.load(Ordering::SeqCst) > 0);
            }
            let v = e.query("workflow.inspect", &json!({"id":root}), 4).unwrap();
            assert_eq!(v["steps"][0]["retry_count"], 0);
        }
    }
}
