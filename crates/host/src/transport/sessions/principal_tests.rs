use super::*;
use crate::{App, Workspace, lifecycle};
use axum::{Extension, Json, extract::State};
use devdesk_core::id;
use std::sync::{Arc, atomic::AtomicBool};

fn write(path: &Path, policy: &Value) {
    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        fs::set_permissions(path.parent().unwrap(), fs::Permissions::from_mode(0o700)).unwrap();
        options.mode(0o600);
    }
    options
        .open(path)
        .unwrap()
        .write_all(policy.to_string().as_bytes())
        .unwrap();
}
fn sessions(path: &Path) -> Result<Sessions> {
    Sessions::new(
        4321,
        false,
        "admin".repeat(10),
        "owner".into(),
        "configured_token",
        None,
    )?
    .with_principals(Some(path.to_owned()))
}
fn login(sessions: &Sessions, key: &str) -> Lease {
    let peer = IpAddr::from([127, 0, 0, 1]);
    let cookie = sessions
        .exchange(key, peer, &HeaderMap::new())
        .ok()
        .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE, cookie);
    sessions.lease(&headers).unwrap()
}
fn subject(id: &str, key: &str, project: &str, role: &str) -> Value {
    json!({"subject_id":id,"key_sha256":digest(key.as_bytes()),
           "grant":{"project_id":project,"role":role,"version":1}})
}
#[test]
fn d13_invalid_duplicate_and_stale_policy_never_restores_a_lease() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("people.json");
    let key = random_key();
    let bob = subject("bob", &key, "one", "approver");
    for other in [
        subject("bob", &random_key(), "two", "operator"),
        subject("alice", &key, "one", "operator"),
        subject("actor", &"admin".repeat(10), "one", "operator"),
    ] {
        write(&path, &json!({"revision":1,"subjects":[bob,other]}));
        assert!(sessions(&path).is_err());
    }
    let first = json!({"revision":1,"subjects":[bob]});
    write(&path, &first);
    let store = sessions(&path).unwrap();
    let original = login(&store, &key);
    assert!(
        store
            .admit(
                &original,
                "workflow.decision.resolve",
                &json!({"project_id":"one"}),
                false
            )
            .is_ok()
    );
    write(&path, &json!({"revision":2,"subjects":[]}));
    assert!(
        store
            .admit(
                &original,
                "workflow.decision.resolve",
                &json!({"project_id":"one"}),
                false
            )
            .is_err()
    );
    assert!(!original.valid());
    drop(store);
    write(&path, &first);
    assert!(sessions(&path).is_err());
}

async fn call(app: &Arc<App>, lease: &Lease, method: &str, params: &Value) -> Value {
    let response=crate::rpc(State(app.clone()),Some(Extension(lease.clone())),HeaderMap::new(),
        Ok(Json(json!({"jsonrpc":"2.0","method":method,"id":1,"operator_confirmed":true,"params":params})))).await;
    let body = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&body).unwrap()
}

#[tokio::test]
async fn d13_session_to_sqlite_signature_revocation_and_redacted_audit() {
    personal_decision(false).await;
}

#[tokio::test]
async fn x06_x07_two_seats_one_proxy_revoke_and_exact_result() {
    personal_decision(true).await;
}

fn confirmation_run(w: &Workspace, tags: &[String]) -> (String, Value) {
    let draft=w.dispatch("workflow.create",json!({"command_id":id(),"payload":{"name":"Personal approvals","document":{"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[{"key":"confirm","name":"Confirm","stage":"work","executor":{"type":"control"},"confirmation":"human","tags":tags}]}}})).unwrap();
    let workflow=w.dispatch("workflow.publish",json!({"command_id":id(),"target":draft["id"],"expected_revision":draft["revision"],"payload":{}})).unwrap();
    let project = w
        .dispatch(
            "project.create",
            json!({"command_id":id(),"payload":{"title":"D13"}}),
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run=w.dispatch("workflow.start",json!({"project_id":project,"command_id":id(),"target":project,"expected_revision":1,"payload":{"orchestration":{"mode":"manual"},"workflow_ref":workflow["id"],"role_agent_bindings":{}}})).unwrap();
    (project, run)
}

#[test]
fn workflow_preview_aliases_bind_the_same_reviewer() {
    use crate::workspace::RequestOrigin;
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let (project, run) = confirmation_run(&w, &[]);
    let engine = w.project_engine(Some(&project)).unwrap();
    let snapshot = || {
        engine
            .store
            .snapshot()
            .unwrap()
            .configuration(run["id"].as_str().unwrap())
            .unwrap()
            .clone()
    };
    let row = snapshot();
    let instance = w
        .dispatch(
            "query.workflow_instance",
            json!({"project_id":project,"id":run["id"]}),
        )
        .unwrap();
    let mut step = instance["runtime"]["plan"]["document"]["steps"][0].clone();
    step["budget"]["timeout_seconds"] = json!(420);
    let changes = json!({"plan_revision_id":row.data["active_plan_revision_id"],
        "reason":"Adjust the pending confirmation timeout",
        "operations":[{"type":"upsert_step","step":step}]});
    let params = json!({"project_id":project,"id":run["id"],"changeset":changes});
    let principal = |name: &str| Principal {
        subject: name.into(),
        source: "configured_token",
        operator: true,
        grant: None,
        membership: None,
        reviewers: None,
        channel: None,
    };
    let alice = principal("alice");
    let bob = principal("bob");
    let preview = |method, user| {
        w.dispatch_http_rpc(method, params.clone(), RequestOrigin::Operator(user))
            .unwrap()
            .value["preview_hash"]
            .clone()
    };
    let hash = preview("query.workflow_change_preview", &alice);
    assert!(hash.is_string());
    assert_eq!(hash, preview("workflow.change.preview", &alice));
    assert_ne!(hash, preview("query.workflow_change_preview", &bob));
    let apply = |user| {
        w.dispatch_http_rpc("workflow.change.apply",
        json!({"project_id":project,"command_id":id(),"target":run["id"],"expected_revision":row.revision,
            "payload":{"changeset":changes,"preview_hash":hash}}),RequestOrigin::Operator(user))
    };
    let denied = apply(&bob)
        .err()
        .expect("another operator cannot reuse the preview");
    assert!(denied.message.contains("预演已过期"), "{denied:?}");
    assert_eq!(snapshot().revision, row.revision);
    apply(&alice).unwrap();
}

async fn personal_decision(multi: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let path = dir.path().join("people.json");
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let tags = if multi {
        vec![format!(
            "business-decision:{}",
            json!({"id":"confirm","decision_by":"project_operator","reviewers":["bob","charlie"],"minimum_approvals":2,"within_minutes":20,"escalation":"charlie"})
        )]
    } else {
        vec![]
    };
    let (project, run) = confirmation_run(&w, &tags);
    let engine = w.project_engine(Some(&project)).unwrap();
    let snapshot = || {
        engine
            .store
            .snapshot()
            .unwrap()
            .configuration(run["id"].as_str().unwrap())
            .unwrap()
            .clone()
    };
    let keys: [String; 4] = std::array::from_fn(|_| random_key());
    let alice = subject("alice", &keys[0], &project, "operator");
    let bob = subject("bob", &keys[1], &project, "approver");
    let audit = subject("audit", &keys[2], &project, "auditor");
    let service = subject("service", &keys[3], &project, "service");
    let foreign = subject("other-person", &random_key(), "other-project", "operator");
    write(
        &path,
        &json!({"revision":1,"subjects":[alice,bob,audit,service,foreign]}),
    );
    let app = Arc::new(App {
        lifecycle: lifecycle::Lifecycle::new(true),
        workspace: RwLock::new(Some(w)),
        sessions: sessions(&path).unwrap(),
        authority: "127.0.0.1:4321".into(),
        origin: "http://127.0.0.1:4321".into(),
        web_root: None,
        require_startup_credentials: false,
        domain_epoch: tokio::sync::watch::channel(0).0,
        event_admission: Default::default(),
        sandboxes: Default::default(),
        service_wake: Default::default(),
        stopping: AtomicBool::new(false),
        shutdown: tokio::sync::Notify::new(),
    });
    let failed = random_key();
    assert!(
        app.sessions
            .exchange(&failed, IpAddr::from([127, 0, 0, 1]), &HeaderMap::new())
            .is_err()
    );
    let owner = login(&app.sessions, &"admin".repeat(10));
    let [operator, approver, reader, delegated] = keys.each_ref().map(|k| login(&app.sessions, k));
    let row = snapshot();
    let dispatch = json!({"project_id":project,"command_id":id(),"target":run["id"],"expected_revision":row.revision,
        "payload":{"plan_revision_id":row.data["active_plan_revision_id"],"step":"confirm","execution_id":row.data["steps"][0]["id"]}});
    let dispatched = call(&app, &operator, "workflow.step.dispatch", &dispatch).await;
    assert!(dispatched["result"].is_object(), "{dispatched}");
    let row = snapshot();
    let step = &row.data["steps"][0];
    let request = json!({"project_id":project,"command_id":id(),"target":run["id"],"expected_revision":row.revision,
        "payload":{"plan_revision_id":row.data["active_plan_revision_id"],"operation":"workflow.step.confirm","reason":"Review exact result",
            "arguments":{"instance_id":run["id"],"plan_revision_id":row.data["active_plan_revision_id"],
            "execution_id":step["id"],"step":"confirm","input_digest":step["input_digest"],"outputs":step["outputs"]}}});
    let [second_key, proxy_key] = [random_key(), random_key()];
    let second = subject("charlie", &second_key, &project, "approver");
    let proxy = subject("dana", &proxy_key, &project, "approver");
    let deadline = now() + 600_000;
    let mut request = request;
    if multi {
        write(
            &path,
            &json!({"revision":2,"subjects":[alice,bob,audit,service,second,proxy]}),
        );
        request["payload"]["minimum_approvals"] = json!(2);
        request["payload"]["decision_deadline"] = json!(deadline);
        request["payload"]["escalation"] = json!("charlie");
        request["payload"]["reviewers"] = json!(["bob", "bob"]);
        assert!(
            call(&app, &operator, "workflow.decision.request", &request).await["error"].is_object()
        );
        request["command_id"] = json!(id());
        request["payload"]
            .as_object_mut()
            .unwrap()
            .remove("reviewers");
        request["payload"]
            .as_object_mut()
            .unwrap()
            .remove("minimum_approvals");
    }
    let pending = call(&app, &operator, "workflow.decision.request", &request).await;
    assert!(pending["result"]["id"].is_string(), "{pending}");
    let work = json!({"project_id":project,"view":"operations","root_instance_id":run["id"]});
    let read = "query.project_workflow_summary";
    let personal = call(&app, &approver, read, &work).await;
    let task = &personal["result"]["tasks"][0];
    assert_eq!(
        task["decisions"][0]["id"], pending["result"]["id"],
        "{personal}"
    );
    assert!(task.get("usage").is_none());
    assert!(
        call(&app, &reader, read, &work).await["result"]["tasks"][0]
            .get("usage")
            .is_some()
    );
    assert!(
        call(&app, &delegated, read, &work)
            .await
            .get("error")
            .is_some()
    );
    assert!(
        call(&app, &approver, read, &json!({"project_id":project}))
            .await
            .get("error")
            .is_some()
    );
    let sign = json!({"project_id":project,"command_id":id(),"target":pending["result"]["id"],"expected_revision":1,
        "payload":{"approved":true,"reason":"Accepted this revision"}});
    let method = "workflow.decision.resolve";
    let other_lease = login(&app.sessions, &keys[0]);
    for actor in [&owner, &operator, &other_lease, &reader, &delegated] {
        assert_eq!(
            call(&app, actor, method, &sign).await["error"]["data"]["code"],
            "permission_denied"
        );
    }
    assert!(
        app.sessions
            .admit(
                &owner,
                "orchestration.input",
                &json!({"payload":{"approval_context":[{"id":"decision"}]}}),
                false
            )
            .is_err()
    );
    let mut forged = sign.clone();
    forged["subject_id"] = json!("alice");
    assert_eq!(
        call(&app, &approver, method, &forged).await["error"]["data"]["code"],
        "permission_denied"
    );
    assert!(app.sessions.admit(&approver, method, &sign, true).is_err());
    assert!(
        app.sessions
            .admit(
                &reader,
                "query.workflow_instance",
                &json!({"project_id":"other"}),
                false
            )
            .is_err()
    );
    if multi {
        let second_login = login(&app.sessions, &second_key);
        let proxy_login = login(&app.sessions, &proxy_key);
        let submit = |revision: u64, payload: Value| {
            json!({"project_id":project,"target":pending["result"]["id"],
            "command_id":id(),"expected_revision":revision,"payload":payload})
        };
        let ballot = |revision| submit(revision, sign["payload"].clone());
        let transfer = |revision, to: &str| {
            submit(
                revision,
                json!({"delegate_to":to,"delegate_until":deadline,"reason":"Please cover"}),
            )
        };
        assert!(call(&app, &approver, method, &transfer(1, "charlie")).await["error"].is_object());
        let offered = call(&app, &approver, method, &transfer(1, "dana")).await;
        assert_eq!(offered["result"]["can_revoke"], true, "{offered}");
        let dashboard = call(&app, &proxy_login, read, &work).await;
        let item = &dashboard["result"]["tasks"][0]["decisions"][0];
        assert_eq!(item["delegated_by"], "bob", "{dashboard}");
        assert_eq!(item["can_delegate"], false);
        assert!(call(&app, &proxy_login, method, &transfer(2, "bob")).await["error"].is_object());
        let revoke = submit(2, json!({"revoke_delegation":true,"reason":"Back"}));
        assert_eq!(
            call(&app, &approver, method, &revoke).await["result"]["can_delegate"],
            true
        );
        assert!(call(&app, &proxy_login, method, &ballot(3)).await["error"].is_object());
        assert_eq!(
            call(&app, &approver, method, &transfer(3, "dana")).await["result"]["revision"],
            4
        );
        let first = ballot(4);
        let cast = call(&app, &proxy_login, method, &first).await;
        assert_eq!(cast["result"]["approvals"], 1, "{cast}");
        assert_eq!(cast["result"]["status"], "pending");
        assert_eq!(
            call(&app, &proxy_login, method, &first).await["result"],
            cast["result"]
        );
        assert!(call(&app, &proxy_login, method, &ballot(5)).await["error"].is_object());
        assert!(call(&app, &second_login, method, &ballot(4)).await["error"].is_object());
        // A withdrawn proxy's vote cannot survive a directory change.
        write(
            &path,
            &json!({"revision":3,"subjects":[alice,bob,audit,service,second]}),
        );
        let after = call(&app, &second_login, method, &ballot(5)).await;
        assert_eq!(after["result"]["approvals"], 1, "{after}");
        assert_eq!(after["result"]["status"], "pending");
        let final_vote = call(&app, &approver, method, &ballot(6)).await;
        assert_eq!(final_vote["result"]["status"], "approved", "{final_vote}");
        let reference = final_vote["result"]["decision_ref"].as_str().unwrap();
        let state = engine.store.snapshot().unwrap();
        let trace = &state.configuration(reference).unwrap().data;
        assert_eq!(trace["votes"][0]["operator"]["subject_id"], "dana");
        assert_eq!(trace["votes"][0]["holder"], "bob");
        assert_eq!(trace["votes"][0]["counted"], false);
        assert_eq!(trace["votes"][1]["counted"], true);
        assert_eq!(trace["transfer_history"].as_array().unwrap().len(), 3);
        return;
    }
    let signed = call(&app, &approver, method, &sign).await;
    assert!(signed["result"]["decision_ref"].is_string(), "{signed}");
    let reference = signed["result"]["decision_ref"].as_str().unwrap();
    let state = engine.store.snapshot().unwrap();
    assert_eq!(
        state.configuration(reference).unwrap().data["operator"]["subject_id"],
        "bob"
    );
    write(
        &path,
        &json!({"revision":2,"subjects":[alice,audit,service]}),
    );
    assert_eq!(
        call(&app, &approver, method, &sign).await["error"]["data"]["code"],
        "permission_denied"
    );
    assert!(!approver.valid());
    assert!(reader.valid());
    assert!(app.sessions.audit_page(&operator, 0).is_err());
    let journal = app.sessions.audit_page(&owner, 0).unwrap().to_string();
    assert!(journal.contains("invalid"));
    assert!(!journal.contains(&failed));
    for key in &keys {
        assert!(!journal.contains(key));
        assert!(!journal.contains(&digest(key.as_bytes())));
    }
    drop(app);
    let after = sessions(&path).unwrap();
    let audit = login(&after, &keys[2]);
    let page = after.audit_page(&audit, 0).unwrap();
    let records = page["items"].as_array().unwrap();
    assert!(records.iter().all(|r| r["grant"]["project_id"] == project));
    let policies: Vec<_> = records
        .iter()
        .filter(|r| r["action"] == "identity.policy")
        .collect();
    assert_eq!(policies.len(), 2);
    assert_eq!(policies[0]["grants"]["bob"]["role"], "approver");
    assert_eq!(policies[1]["previous_grants"], policies[0]["grants"]);
    assert!(policies[1]["grants"].get("bob").is_none());
    assert!(
        policies
            .iter()
            .all(|r| r.get("digest").is_none() && r.get("revision").is_none())
    );
    assert!(!page.to_string().contains("other-person"));
    assert!(!page.to_string().contains("other-project"));
    // Pagination rebuilds the prior local grants even when the first snapshot is skipped.
    let index = records.iter().position(|r| r == policies[1]).unwrap();
    assert_eq!(
        after.audit_page(&audit, index).unwrap()["items"][0],
        *policies[1]
    );
    for result in ["accepted", "permission_denied"] {
        assert!(records.iter().any(|r| r["action"] == method
            && r["subject_id"] == "bob"
            && r["result"] == result
            && r["command_hash"] == configuration_hash(&sign["command_id"])));
    }
}

#[test]
fn x01_assignment_terms_revocation_and_project_scope() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("people.json");
    let keys: [String; 3] = std::array::from_fn(|_| random_key());
    let mut primary = subject("avery", &keys[0], "one", "operator");
    primary["membership"] = json!({"id":"a","organization_id":"org","team_id":"team1","position_id":"lead",
        "source":"staff","starts_at":0,"expires_at":now()+100_000,"actions":["workflow.pause"]});
    let mut other = subject("avery", &keys[1], "two", "approver");
    other["membership"] = primary["membership"].clone();
    other["membership"]["id"] = json!("b");
    other["membership"]["actions"] = json!(["workflow.decision.resolve"]);
    let mut expired = subject("pat", &keys[2], "one", "operator");
    expired["membership"] = primary["membership"].clone();
    expired["membership"]["expires_at"] = json!(now());
    write(
        &path,
        &json!({"revision":1,"subjects":[primary,other,expired]}),
    );
    let store = sessions(&path).unwrap();
    let [a, b] = [login(&store, &keys[0]), login(&store, &keys[1])];
    assert!(
        store
            .exchange(&keys[2], IpAddr::from([127, 0, 0, 1]), &HeaderMap::new())
            .is_err()
    );
    assert_eq!(
        store.self_access(&a).unwrap()["actions"],
        json!(["workflow.pause"])
    );
    let one = json!({"project_id":"one"});
    assert!(store.admit(&a, "workflow.pause", &one, false).is_ok());
    assert!(store.admit(&a, "workflow.resume", &one, false).is_err());
    assert!(
        store
            .admit(&a, "workflow.pause", &json!({"project_id":"two"}), false)
            .is_err()
    );
    assert!(
        store
            .admit(&b, "workflow.decision.resolve", &one, false)
            .is_err()
    );
    primary["membership"]["team_id"] = json!("new_team");
    write(&path, &json!({"revision":2,"subjects":[primary,other]}));
    assert!(store.admit(&a, "workflow.pause", &one, false).is_err());
    primary["grant"]["version"] = json!(2);
    primary["membership"]["actions"] = json!([
        "conversation.send",
        "agent.channel.configure",
        "query.agent_messages"
    ]);
    write(&path, &json!({"revision":2,"subjects":[primary,other]}));
    assert!(store.admit(&a, "workflow.pause", &one, false).is_err());
    assert!(!a.valid());
    assert!(
        store
            .admit(
                &b,
                "workflow.decision.resolve",
                &json!({"project_id":"two"}),
                false
            )
            .is_ok()
    );
    let fresh = login(&store, &keys[0]);
    assert_eq!(
        store.self_access(&fresh).unwrap()["membership"]["team_id"],
        "new_team"
    );
    let sender = store.self_access(&fresh).unwrap();
    assert!(
        store
            .admit(&fresh, "conversation.send", &one, false)
            .is_ok()
    );
    assert!(store.check_peer_assignment(&sender).is_ok());
    write(&path, &json!({"revision":3,"subjects":[other]}));
    assert!(store.check_peer_assignment(&sender).is_err());
    assert!(store.self_access(&fresh).is_err());
    assert!(!fresh.valid());
    assert!(b.valid());
    let owner = login(&store, &"admin".repeat(10));
    let history = store.audit_page(&owner, 0).unwrap().to_string();
    assert!(history.contains("team1") && history.contains("new_team"));
    other["membership"]["actions"] = json!(["workflow.pause"]);
    write(&path, &json!({"revision":4,"subjects":[other]}));
    assert!(sessions(&path).is_err());
}

#[test]
fn release_executor_only_sees_its_project_release_work_and_cannot_approve() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("subjects.json");
    let key = random_key();
    write(
        &path,
        &json!({"revision":1,"subjects":[subject("publisher-worker",&key,"one","release_executor")]}),
    );
    let store = sessions(&path).unwrap();
    let lease = login(&store, &key);
    let self_access = store.self_access(&lease).unwrap();
    assert_eq!(self_access["operator"], false);
    let actions = self_access["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 2);
    assert!(
        actions.contains(&json!("query.workflow_improvement"))
            && actions.contains(&json!("workflow.improvement.release"))
    );
    let admitted = |method: &str, project: &str, view: &str| {
        store
            .admit(
                &lease,
                method,
                &json!({"project_id":project,"view":view}),
                false,
            )
            .is_ok()
    };
    for view in ["release_queue", "release_work"] {
        assert!(admitted("query.workflow_improvement", "one", view));
        assert!(!admitted("query.workflow_improvement", "two", view));
    }
    assert!(admitted("workflow.improvement.release", "one", ""));
    assert!(!admitted("query.workflow_improvement", "one", "policies"));
    assert!(!admitted("query.workflow_improvement", "one", ""));
    for method in [
        "workflow.improvement.decide",
        "workflow.improvement.configure",
        "workflow.improvement.rollback",
        "workflow.decision.resolve",
        "query.workflow_instance",
        "query.agent_messages",
    ] {
        assert!(!admitted(method, "one", "release_work"));
    }
    write(&path, &json!({"revision":2,"subjects":[]}));
    assert!(!admitted("workflow.improvement.release", "one", ""));
}
