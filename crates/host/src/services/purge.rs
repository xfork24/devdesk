//! Delete a workbench request under the operator's project lease. A failed
//! admission may have a service receipt and files but no matter or workflow.
use super::*;
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeSet;
use store::{db_error, decode};

fn request(tx: &Tx<'_>, id: &str) -> Result<Option<Value>> {
    tx.0.query_row("SELECT body FROM requests WHERE id=?", [id], |row| {
        row.get(0)
    })
    .optional()
    .map_err(db_error)?
    .map(decode)
    .transpose()
}

fn validate(r: &Value, p: &Value, history: bool) -> Result<()> {
    if !p["type_ref"].is_null()
        || r["project_id"] != p["project_id"]
        || r["service"] != p["request_service"]
        || r["version"] != p["request_version"]
        || r["parent_request_id"].is_string()
        || r["controller_ticket"].is_string()
        || r["root_request_id"] != r["id"]
        || !history
            && !r["contract"]["operations"].as_object().is_some_and(|ops| {
                ops.values()
                    .any(|op| op["effect"] == "intake" && op["target"] == "domain.entity.put")
            })
    {
        return Err(denied());
    }
    Ok(())
}

pub(crate) fn purge(w: &Workspace, p: &Value, operator: &str) -> Result<Value> {
    purge_inner(w, p, operator, None)
}

pub(super) fn service_history(w: &Workspace, p: &Value, access: &Access) -> Result<Value> {
    if !access.local {
        return Err(denied());
    }
    // The client never supplies entity IDs, file IDs, paths or ownership proofs.
    let params = json!({"project_id":p["project_id"],"request_id":p["request_id"],
        "request_service":p["service"],"request_version":p["version"],
        "domain_id":p["domain_id"],"domain_epoch":p["domain_epoch"],
        "expected_revision":p["expected_revision"]});
    purge_inner(w, &params, &access.subject, Some(access))?;
    Ok(json!({"request_id":p["request_id"],"deleted":true}))
}

// A key is only a lookup hint. The project store verifies the material
// binding and every successful compare-and-set against its own receipts.
fn state_candidates(domain: &str, r: &Value) -> Value {
    let mut candidates = Vec::new();
    let Some(ops) = r["contract"]["operations"].as_object() else {
        return json!([]);
    };
    for (name, op) in ops {
        if op["effect"] != "state_put" || op["target"] != "domain.entity.put" {
            continue;
        }
        let mut keys = BTreeSet::new();
        if let Some(writes) = r["state_writes"][name].as_object() {
            keys.extend(writes.keys().map(String::as_str));
        }
        // Existing submissions predate the write index.
        for obj in [&r["state"], &r["result"], &r["receipt"]]
            .into_iter()
            .filter_map(Value::as_object)
        {
            keys.extend(obj.values().filter_map(Value::as_str));
        }
        keys.extend(r["id"].as_str());
        for key in keys {
            if let Ok((_, entity)) = workbench::state_entity(domain, r, &json!({"key":key})) {
                candidates.push(json!({"key":key,"entity":entity,"operation":name,
                    "type_ref":op["fixed"]["type_ref"],"digest":r["digest"]}));
            }
        }
    }
    json!(candidates)
}

fn processor_keys(project: &str, id: &str, step: u64) -> Result<Value> {
    let mut keys = Vec::new();
    for n in 0..=step.min(20_000) {
        let cmd = runner::command(&json!({"id":id,"step":n}), "material")?;
        keys.push(Value::String(crate::material_processor::receipt_key(
            project, &cmd,
        )));
    }
    Ok(Value::Array(keys))
}

fn purge_inner(
    w: &Workspace,
    p: &Value,
    operator: &str,
    history: Option<&Access>,
) -> Result<Value> {
    let project = text(p, "project_id")?;
    let id = text(p, "request_id")?;
    let epoch = p
        .get("domain_epoch")
        .or_else(|| p.get("epoch"))
        .and_then(Value::as_u64)
        .ok_or_else(invalid)?;
    let revision = p["expected_revision"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or_else(invalid)?;
    if !Uuid::parse_str(id).is_ok_and(|v| v.to_string() == id)
        || [
            "entity_id",
            "expected_event_cursor",
            "root_instance_id",
            "child_relation",
            "child_type_ref",
        ]
        .iter()
        .any(|key| p.get(key).is_some())
    {
        return Err(invalid());
    }
    let packages = w.domain_packages()?;
    let (domain, current) = packages.project_binding(project)?.ok_or_else(denied)?;
    if p["domain_id"] != domain || current != epoch {
        return Err(err("revision_conflict", "领域或项目已变化，请刷新列表"));
    }
    let engine = w.project_engine(Some(project))?;
    let mut db = Ledger::open(w)?;
    let receipt = hash(&(
        project,
        id,
        revision,
        &p["request_service"],
        &p["request_version"],
        &p["type_ref"],
    ));
    let receipt = if history.is_some() {
        hash(&("service.history.purge", receipt))
    } else {
        receipt
    };
    // This pure expansion can involve 20,001 hashes. Do it outside the
    // dataset-wide writer. A history deletion never advances a running
    // request; recheck scope, revision and step under the writer below.
    let mut prepared = None;
    if let Some(access) = history
        && db.read().get("request_purge", &receipt)?.is_none()
        && let Some(r) = request(&db.read(), id)?
    {
        validate(&r, p, true)?;
        access.check(&r)?;
        if terminal(&r) && r["revision"] == revision {
            let step = r["step"].as_u64().unwrap_or(0);
            prepared = Some((step, processor_keys(project, id, step)?));
        }
    }
    let mut stopping = false;
    let start = std::time::Instant::now();
    loop {
        let result = packages.with_work_purge(project, epoch, None, |optional| {
            db.write(|tx| {
                let _span = devdesk_adapters::performance::Span::new("service.purge_locked");
                tx.0.execute_batch("PRAGMA secure_delete=ON")
                    .map_err(db_error)?;
                if tx.get("request_purge", &receipt)?.is_some() {
                    return Ok(Some(json!({"id": id, "deleted": true})));
                }
                let mut plan = json!({
                    "id": id, "revision": revision, "by_request": true,
                    "optional_relations": optional
                });
                if let Some(mut r) = request(tx, id)? {
                    validate(&r, p, history.is_some())?;
                    if let Some(access) = history {
                        access.check(&r)?;
                        if !terminal(&r) {
                            return Err(err(
                                "domain_entity_busy",
                                "请求仍在办理，请先完成或取消请求",
                            ));
                        }
                        if let Some(release) = r["pilot_release"].as_str()
                            && tx.get("pilot_first", release)?.is_none()
                            && tx
                                .get("pilot", &access.scope)?
                                .is_some_and(|channel| channel["release"] == release)
                        {
                            return Err(err(
                                "domain_entity_busy",
                                "首单尚未完成核验，请先交接或回滚",
                            ));
                        }
                        // A shared input can identify two different business
                        // records. Bind the record before subtracting shared files.
                        plan["bound_files"] = json!(
                            r["files"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter(|f| f["reference"]["project_id"] == project)
                                .filter_map(|f| f["file_id"].as_str())
                                .collect::<Vec<_>>()
                        );
                        // Processing can finish before the ledger links its output.
                        // Include the last intent and operations without file outputs.
                        plan["processor_keys"] = prepared
                            .take()
                            .filter(|(step, _)| {
                                *step == r["step"].as_u64().unwrap_or(0)
                                    && r["revision"] == revision
                            })
                            .map(|(_, keys)| keys)
                            .ok_or_else(|| {
                                err("revision_conflict", "请求状态已变化，请刷新列表后重试")
                            })?;
                        plan["state_candidates"] = state_candidates(&domain, &r);
                        // 随办结一起写入的状态共用一份回执。
                        plan["state_commit"] = r["state_commit"].clone();
                    }
                    if !stopping && r["revision"] != revision {
                        return Err(err("revision_conflict", "请求状态已变化，请刷新列表后重试"));
                    }
                    if !terminal(&r) {
                        if !stopping {
                            calls::cancel(tx, &mut r, operator, &json!("操作员删除接入请求"))?;
                        }
                        return Ok(None);
                    }
                    plan["service_request"] = json!(true);
                    let (files, shared) = delete_tree(tx, project, id)?;
                    plan["materials"] = files;
                    plan["shared"] = shared;
                } else {
                    // Older workbench items were created directly as entities.
                    if history.is_some()
                        || !p["request_service"].is_null()
                        || !p["request_version"].is_null()
                        || stopping
                    {
                        return Err(denied());
                    }
                    plan["type_ref"] = json!(text(p, "type_ref")?);
                }
                // The ledger commits only after the replayable project purge.
                let cleanup = |plan: &Value| w.purge_local_work(project, plan);
                let deleted = engine.store.purge_domain_work(&plan, &cleanup)?;
                tx.put("request_purge", &receipt, &Value::Bool(true))?;
                Ok(Some(deleted))
            })
        })?;
        if let Some(done) = result {
            return Ok(done);
        }
        stopping = true;
        if start.elapsed().as_secs() >= 20 {
            return Err(err(
                "domain_entity_busy",
                "请求仍在停止，已保留数据。停止后请重新删除。",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

fn delete_tree(tx: &Tx<'_>, project: &str, id: &str) -> Result<(Value, Value)> {
    // Only the ledger's own root links establish ancestry. The receiving
    // project's independent workflow, published service and orders survive.
    let mut stmt =
        tx.0.prepare("SELECT body FROM requests WHERE id=?1 OR body->>'$.root_request_id'=?1")
            .map_err(db_error)?;
    let mut ids = BTreeSet::new();
    let mut files = BTreeSet::new();
    let mut answers = BTreeSet::new();
    for body in stmt.query_map([id], |r| r.get(0)).map_err(db_error)? {
        let r = decode(body.map_err(db_error)?)?;
        if !terminal(&r) {
            return Err(err("domain_entity_busy", "还有未停止的子请求，请稍后重试"));
        }
        operations::check_terminal(tx, &r)?;
        ids.insert(text(&r, "id")?.to_string());
        for decision in r["decisions"].as_array().into_iter().flatten() {
            answers.insert(hash(&(&decision["interaction_id"], &decision["subject"])));
        }
        for f in r["files"].as_array().into_iter().flatten() {
            if f["reference"]["project_id"] == project {
                files.insert(text(f, "file_id")?.to_string());
            }
        }
    }
    let tree = json!(ids).to_string();
    let head = tx.feed_head()?;
    tx.put("cursor", "events", &json!(head))?;
    for sql in [
        "DELETE FROM outbox WHERE body->>'$.request_id' IN (SELECT value FROM json_each(?1))",
        "DELETE FROM events WHERE request IN (SELECT value FROM json_each(?1))",
        // An old business request key cannot become a fresh order just
        // because the operator removed its visible history.
        "INSERT OR IGNORE INTO entries(kind,k,v) SELECT 'retired_submission',k,'true' FROM entries WHERE kind='submission' AND v->>'$.receipt.request_id' IN (
           SELECT value FROM json_each(?1))",
        "DELETE FROM entries WHERE kind IN ('command','submission') AND v->>'$.receipt.request_id' IN (SELECT value FROM json_each(?1))",
        "DELETE FROM entries WHERE kind IN ('feedback','pilot_received') AND v->>'$.request_id' IN (SELECT value FROM json_each(?1))",
        "DELETE FROM entries WHERE kind='ticket' AND v->>'$.child' IN (SELECT value FROM json_each(?1))",
        "DELETE FROM entries WHERE kind IN ('workflow_owner','pilot_request') AND json_extract(v,'$') IN (SELECT value FROM json_each(?1))",
        "UPDATE entries SET v=json_object('revision',v->>'$.revision') WHERE kind='latest' AND v->>'$.request_id' IN (SELECT value FROM json_each(?1))",
        "DELETE FROM entries WHERE kind='history_deleted' AND k IN (SELECT value FROM json_each(?1))",
        "DELETE FROM requests WHERE id IN (SELECT value FROM json_each(?1))",
    ] {
        tx.0.execute(sql, [&tree]).map_err(db_error)?;
    }
    tx.0.execute(
        "DELETE FROM entries WHERE kind='response' AND k IN (SELECT value FROM json_each(?))",
        [json!(answers).to_string()],
    )
    .map_err(db_error)?;
    let mut retained = BTreeSet::new();
    let mut shared =
        tx.0.prepare(
            "SELECT DISTINCT f.value->>'$.file_id' FROM requests r,json_each(r.body,'$.files') f
        WHERE f.value->>'$.reference.project_id'=?1 AND f.value->>'$.file_id' IS NOT NULL",
        )
        .map_err(db_error)?;
    for row in shared
        .query_map([project], |r| r.get::<_, String>(0))
        .map_err(db_error)?
    {
        let file = row.map_err(db_error)?;
        files.remove(&file);
        retained.insert(file);
    }
    tx.0.execute(
        "DELETE FROM entries WHERE kind='upload' AND v->>'$.reference.project_id'=?1
        AND v->>'$.file_id' IN (SELECT value FROM json_each(?2))",
        params![project, json!(files).to_string()],
    )
    .map_err(db_error)?;
    Ok((json!(files), json!(retained)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intake_must_be_a_root_in_the_confirmed_scope() {
        let mut row = json!({
            "id":"request","root_request_id":"request","project_id":"p",
            "service":"sample.entry","version":1,
            "contract":{"operations":{"register":{"effect":"intake","target":"domain.entity.put"}}}
        });
        let confirmed =
            json!({"project_id":"p","request_service":"sample.entry","request_version":1});
        assert!(validate(&row, &confirmed, false).is_ok());
        let mut regular = row.clone();
        regular["contract"] = json!({});
        assert!(validate(&regular, &confirmed, true).is_ok());
        regular["parent_request_id"] = json!("parent");
        assert!(validate(&regular, &confirmed, true).is_err());
        for (field, wrong) in [
            ("project_id", json!("q")),
            ("service", json!("different")),
            ("version", json!(2)),
            ("root_request_id", json!("other")),
            ("parent_request_id", json!("parent")),
            ("contract", json!({})),
        ] {
            let original = row[field].take();
            row[field] = wrong;
            assert!(validate(&row, &confirmed, false).is_err());
            row[field] = original;
        }
    }

    #[test]
    fn state_hints_use_service_keys_not_client_supplied_ids() {
        let r = json!({"id":"submitted","service":"sample.entry","digest":"d",
            "contract":{"operations":{"save":{"effect":"state_put","target":"domain.entity.put","fixed":{"type_ref":"sample.item:1"}},
                                      "read":{"effect":"state_get","target":"domain.entity.get"}}},
            "state_writes":{"save":{"prior":1}},"result":{"code":"legacy"},
            "input":{"entity_id":"foreign"}});
        let hints = state_candidates("sample", &r);
        let keys = hints
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["key"].as_str().unwrap())
            .collect::<BTreeSet<_>>();
        assert_eq!(keys, BTreeSet::from(["prior", "legacy", "submitted"]));
        for c in hints.as_array().unwrap() {
            assert_eq!(c["operation"], "save");
            assert_eq!(
                c["entity"],
                workbench::state_entity("sample", &r, c).unwrap().1
            );
        }
    }

    #[test]
    fn bearer_cannot_delete_even_a_request_it_owns() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let p = json!({"project_id":"p","service":"test.read","version":1});
        let mut ledger = Ledger::open(&w)?;
        let access=ledger.write(|tx|{
            tx.put("grant","token",&json!({"scope":scope(&p)?,"subject":"user","source":"demo","role":"requester","organization":"one","expires_at":now()+60_000}))?;
            Access::authorize(tx,&Credential::Bearer("token".into()),&p)
        })?;
        assert_eq!(
            service_history(&w, &p, &access).unwrap_err().code,
            "permission_denied"
        );
        Ok(())
    }

    #[test]
    #[ignore = "measures real SQLite ledger contention"]
    fn compare_purge_writer() -> Result<()> {
        use std::time::Instant;
        for round in 0..4 {
            for outside in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
                let mut a = Ledger::open(&w)?;
                let mut b = Ledger::open(&w)?;
                let (send, recv) = std::sync::mpsc::channel();
                a.write(|tx|{
                    for n in 0..=256 {
                        let mut r=json!({"id":n.to_string(),"root_request_id":"0","scope":"a","owner":"alice","status":"completed"});
                        tx.save(&mut r,"request.completed",json!({}))?;
                    }
                    Ok(())
                })?;
                let other = std::thread::spawn(move || -> Result<_> {
                    recv.recv().unwrap();
                    let start = Instant::now();
                    assert!(request(&b.read(), "0")?.is_some());
                    let read = start.elapsed();
                    let mut r = json!({"id":"other","root_request_id":"other","scope":"b","owner":"bob","status":"queued"});
                    b.write(|tx| tx.save(&mut r, "request.accepted", json!({})))?;
                    let accepted = start.elapsed();
                    r["status"] = json!("cancelled");
                    b.write(|tx| tx.save(&mut r, "request.cancelled", json!({})))?;
                    Ok((read, accepted, start.elapsed()))
                });
                let keys = outside
                    .then(|| processor_keys("p", "0", 20_000))
                    .transpose()?;
                let start = Instant::now();
                a.write(|tx| {
                    send.send(()).unwrap();
                    let keys = match keys {
                        Some(v) => v,
                        None => processor_keys("p", "0", 20_000)?,
                    };
                    assert_eq!(keys.as_array().unwrap().len(), 20001);
                    delete_tree(tx, "a", "0")?;
                    Ok(())
                })?;
                let held = start.elapsed();
                let timing = other.join().unwrap()?;
                eprintln!(
                    "round={round} outside={outside} held={held:?} read/submit/cancel={timing:?}"
                );
                assert!(request(&a.read(), "0")?.is_none());
                assert_eq!(request(&a.read(), "other")?.unwrap()["status"], "cancelled");
            }
        }
        Ok(())
    }

    #[test]
    fn project_commit_before_service_rollback_reopens_without_duplicate_cleanup() -> Result<()> {
        use std::cell::Cell;
        let dir = tempfile::tempdir().unwrap();
        let open = || Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters());
        let id = devdesk_core::id();
        let project;
        let plan = json!({"id":id,"by_request":true,"service_request":true,"revision":1,
            "materials":[],"shared":[],"processor_keys":[],"optional_relations":{}});
        let calls = Cell::new(0);
        let cleanup = |_: &Value| {
            calls.set(calls.get() + 1);
            Ok(())
        };
        {
            let w = open()?;
            project = w.dispatch(
                "project.create",
                json!({"command_id":devdesk_core::id(),"payload":{"title":"recover"}}),
            )?["id"]
                .as_str()
                .unwrap()
                .to_owned();
            let engine = w.project_engine(Some(&project))?;
            let mut ledger = Ledger::open(&w)?;
            ledger.write(|tx| {
                let mut r=json!({"id":id,"scope":"a","owner":"alice","root_request_id":id,"status":"completed"});
                tx.save(&mut r,"request.completed",json!({}))?;
                tx.put("submission","submitted",&json!({"receipt":{"request_id":id}}))
            })?;
            let interrupted: Result<()> = ledger.write(|tx| {
                delete_tree(tx, &project, &id)?;
                engine.store.purge_domain_work(&plan, &cleanup)?;
                Err(err("storage", "interrupted before service commit"))
            });
            assert_eq!(
                interrupted.unwrap_err().message,
                "interrupted before service commit"
            );
            assert_eq!(calls.get(), 1);
        }
        let w = open()?;
        let engine = w.project_engine(Some(&project))?;
        let mut ledger = Ledger::open(&w)?;
        ledger.write(|tx| {
            assert!(request(tx, &id)?.is_some());
            delete_tree(tx, &project, &id)?;
            let receipt = engine.store.purge_domain_work(&plan, &cleanup)?;
            assert_eq!(receipt["deleted"], true);
            tx.put("request_purge", "done", &json!(true))
        })?;
        assert!(request(&ledger.read(), &id)?.is_none());
        assert_eq!(
            ledger.read().get("retired_submission", "submitted")?,
            Some(json!(true))
        );
        assert_eq!(calls.get(), 1);
        Ok(())
    }

    #[test]
    fn purges_only_stopped_tree_and_preserves_feed_cursor() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut ledger = Ledger::open(&w)?;
        let file = |id: &str| json!({"file_id":id,"reference":{"project_id":"p"}});
        let mut sibling = json!({"id":"other","scope":"scope","owner":"me","root_request_id":"other",
            "status":"completed","files":[file("shared")]});
        let mut parent = sibling.clone();
        parent["id"] = json!("this");
        parent["root_request_id"] = json!("this");
        parent["files"] = json!([file("shared"), file("exclusive")]);
        let mut child = parent.clone();
        child["id"] = json!("child");
        child["status"] = json!("running");
        ledger.write(|tx| {
            tx.save(&mut sibling, "request.completed", json!({}))?;
            tx.save(&mut parent, "request.completed", json!({}))?;
            tx.save(&mut child, "request.started", json!({}))?;
            tx.put(
                "latest",
                "daily",
                &json!({"request_id":"this","revision":7,"files":["exclusive"]}),
            )?;
            tx.put("pilot_received", "receipt", &json!({"request_id":"this"}))?;
            tx.put("upload", "one", &file("exclusive"))?;
            tx.put("upload", "two", &file("shared"))?;
            tx.put(
                "submission",
                "key",
                &json!({"receipt":{"request_id":"child"}}),
            )
        })?;
        assert!(ledger.write(|tx| delete_tree(tx, "p", "this")).is_err());
        ledger.write(|tx| {
            child["status"] = json!("cancelled");
            tx.save(&mut child, "request.cancelled", json!({}))
        })?;
        let before = ledger.read().feed_head()?;
        let rollback: Result<()> = ledger.write(|tx| {
            delete_tree(tx, "p", "this")?;
            Err(err("storage", "project deletion failed"))
        });
        assert!(rollback.is_err());
        drop(ledger);
        let mut ledger = Ledger::open(&w)?;
        ledger.write(|tx| {
            assert!(request(tx, "this")?.is_some());
            assert!(tx.get("retired_submission", "key")?.is_none());
            assert!(tx.get("upload", "one")?.is_some());
            let (files, retained) = delete_tree(tx, "p", "this")?;
            assert_eq!(files, json!(["exclusive"]));
            assert_eq!(retained, json!(["shared"]));
            assert!(request(tx, "other")?.is_some());
            assert!(request(tx, "child")?.is_none());
            assert!(request(tx, "this")?.is_none());
            assert!(tx.get("upload", "one")?.is_none());
            assert!(tx.get("upload", "two")?.is_some());
            assert!(tx.get("submission", "key")?.is_none());
            assert_eq!(tx.get("retired_submission", "key")?, Some(json!(true)));
            assert!(tx.get("pilot_received", "receipt")?.is_none());
            assert_eq!(tx.get("latest", "daily")?, Some(json!({"revision":7})));
            assert_eq!(tx.feed_head()?, before);
            tx.save(&mut sibling, "request.feedback", json!({}))?;
            assert_eq!(tx.feed_head()?, before + 1);
            Ok(())
        })
    }
}
