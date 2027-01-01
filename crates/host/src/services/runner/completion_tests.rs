//! 写入与办结同时生效或同时不生效：取消、冲突、中断和重放逐一核对项目库与请求账本。
use super::*;

const SERVICE: &str = "alpha.report";

struct Scene {
    _dir: tempfile::TempDir,
    w: Arc<Workspace>,
    app: Arc<App>,
    project: String,
}

fn scene() -> Result<Scene> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let project = crate::services::rest_tests::install(&w, "alpha")?;
    let app = crate::services::rest_tests::app(w.clone(), "127.0.0.1:4321".parse().unwrap());
    Ok(Scene {
        _dir: dir,
        w,
        app,
        project,
    })
}

fn write(key: &str, n: u64, expected: u64) -> Value {
    json!({"operation":"save","key":key,"data":{"n":n},"expected_revision":expected})
}

/// 交付第 `n` 号：文件、结果和写入一起提交。
fn numbered(n: u64, state: Value) -> Value {
    json!({"kind":"complete","files":["f1"],"result":{"number":n},"state":state,
        "on_conflict":"receipt"})
}

impl Scene {
    fn ledger(&self) -> Ledger {
        Ledger::open(&self.w).unwrap()
    }
    fn load(&self, id: &str) -> Value {
        self.ledger().read().load(id).unwrap()
    }
    /// 一个正在执行的请求，已经生成一份文件，处理器刚返回 `effect`。
    fn request(&self, id: &str, effect: &Value) -> Result<Value> {
        let fixed = json!({"type_ref":"alpha.note:1"});
        let mut r = json!({"id":id,"root_request_id":id,"source":"web","organization":null,
            "service":SERVICE,"version":1,"status":"running","revision":0,"step":0,"subject":"user",
            "owner":"o","project_id":self.project,"decisions":[],"calls":[],"workflows":[],
            "jobs":[],"effects":[],"state":{},"receipt":null,"progress":null,"pending":null,
            "interaction_mode":"none","input":{},
            "files":[{"file_id":"f1","kind":"intermediate","reference":{"name":"r.xlsx"}}],
            "contract":{"id":SERVICE,"version":1,"operations":{
                "save":{"target":"domain.entity.put","kind":"command","effect":"state_put","fixed":fixed},
                "load":{"target":"query.domain.entity","kind":"query","effect":"state_get","fixed":fixed}}}});
        r["scope"] = json!(scope(&r)?);
        self.answer(r, effect)
    }
    /// 处理器对当前步骤的答复。
    fn answer(&self, mut r: Value, effect: &Value) -> Result<Value> {
        let step = json!({"effect":effect,"state":{"asked":true}});
        // 普通步骤只有受托请求才在意图里保存完整的答复。
        r["ticket"] = if effect["state"].is_array() {
            Value::Null
        } else {
            json!({})
        };
        r["intent"] = json!({"command_id":command(&r, text(effect, "kind")?)?,
            "digest":hash(effect),"kind":effect["kind"],"step_result":step});
        self.ledger()
            .write(|tx| tx.save(&mut r, "request.started", json!({})))?;
        Ok(r)
    }
    fn port(&self, r: &Value) -> Local<'_> {
        Local::bind(&self.app, &self.w, r, Arc::default()).unwrap()
    }
    fn advance(&self, r: &Value) -> Result<Value> {
        advance(&self.port(r), &mut self.ledger(), r)?;
        Ok(self.load(text(r, "id")?))
    }
    /// Host 重新启动后，调度器再次取到这个请求。
    fn resume(&self, id: &str) -> Value {
        run(&self.app, id, Arc::default()).unwrap();
        self.load(id)
    }
    fn cancel(&self, id: &str) -> Value {
        let p = json!({"project_id":self.project,"service":SERVICE,"version":1,"request_id":id,
            "command_id":uid(),"reason":"撤回"});
        let who = Credential::Local("user".into(), true);
        dispatch(&self.app, &who, "service.cancel", &p, None).unwrap()
    }
    fn state(&self, key: &str) -> (Value, Value) {
        let r = json!({"id":"reader","project_id":self.project,"service":SERVICE,"version":1,
            "contract":self.contract()});
        let effect = json!({"kind":"business","operation":"load","key":key});
        let found = workbench::execute(&self.app, &self.project, &r, &effect).unwrap();
        (found["revision"].clone(), found["data"].clone())
    }
    fn contract(&self) -> Value {
        json!({"id":SERVICE,"version":1,"operations":{"load":{"target":"query.domain.entity",
            "effect":"state_get","fixed":{"type_ref":"alpha.note:1"}}}})
    }
    fn events(&self, id: &str, kind: &str) -> usize {
        let events = self.ledger().read().events(id, 0).unwrap();
        events.iter().filter(|e| e["type"] == kind).count()
    }
}

/// 分步执行，在步骤之间插入取消或中断。
fn staged(r: &Value, next: &Value, act: impl FnOnce(&Completion<'_>) -> Result<()>) -> Result<()> {
    let command = text(&r["intent"], "command_id")?;
    act(&Completion {
        next,
        step: r["step"].as_u64().unwrap(),
        command,
    })
}

fn untouched() -> (Value, Value) {
    (json!(0), Value::Null)
}

#[test]
fn the_number_and_the_delivery_take_effect_together() -> Result<()> {
    let scene = scene()?;
    let effect = numbered(1, json!([write("daily", 1, 0), write("order-1", 1, 0)]));
    let r = scene.request("r", &effect)?;
    let done = scene.advance(&r)?;
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["result"]["number"], 1);
    assert_eq!(done["files"][0]["kind"], "final");
    assert_eq!(
        done["receipt"],
        json!({"state":[{"operation":"save","key":"daily","revision":1},
            {"operation":"save","key":"order-1","revision":1}]})
    );
    assert_eq!(done["state_writes"]["save"], json!({"daily":1,"order-1":1}));
    assert!(done["completing"].is_null() && done["intent"].is_null());
    for key in ["daily", "order-1"] {
        assert_eq!(scene.state(key), (json!(1), json!({"n":1})));
    }
    assert_eq!(scene.cancel("r")["status"], "completed", "取消已经来不及");
    Ok(())
}

/// 分两步写入的旧写法仍然可用，写号后取消仍会留下空号。
#[test]
fn a_write_in_a_step_of_its_own_still_works_and_survives_a_cancel() -> Result<()> {
    let scene = scene()?;
    let mut put = write("daily", 1, 0);
    put["kind"] = json!("business");
    let plain = json!({"kind":"complete","files":["f1"],"result":{"number":1}});
    let wrote = scene.advance(&scene.request("r", &put)?)?;
    assert_eq!(wrote["receipt"], json!({"key":"daily","revision":1}));
    let done = scene.advance(&scene.answer(wrote, &plain)?)?;
    assert_eq!(done["status"], "completed");

    put["expected_revision"] = json!(1);
    put["data"] = json!({"n":2});
    let wrote = scene.advance(&scene.request("s", &put)?)?;
    let next = scene.answer(wrote, &plain)?;
    scene.cancel("s");
    assert_eq!(scene.advance(&next)?["status"], "cancelling");
    assert_eq!(scene.state("daily"), (json!(2), json!({"n":2})));
    Ok(())
}

#[test]
fn a_cancel_before_the_commit_point_leaves_nothing() -> Result<()> {
    let scene = scene()?;
    let r = scene.request("r", &numbered(1, json!([write("daily", 1, 0)])))?;
    assert_eq!(scene.cancel("r")["status"], "cancelling");
    assert_eq!(scene.advance(&r)?["status"], "cancelling");
    assert_eq!(scene.resume("r")["status"], "cancelled");
    assert_eq!(scene.state("daily"), untouched());
    Ok(())
}

#[test]
fn a_cancel_at_the_commit_point_waits_for_the_outcome_of_the_writes() -> Result<()> {
    let scene = scene()?;
    // 写入已经生效：取消来不及。
    let effect = numbered(1, json!([write("daily", 1, 0)]));
    let r = scene.request("late", &effect)?;
    staged(&r, &r["intent"]["step_result"], |step| {
        let (port, mut db) = (scene.port(&r), scene.ledger());
        let started = step.open(&port, &mut db)?.unwrap();
        let wrote = step.commit(&port, &started)?;
        let seen = scene.cancel("late");
        assert_eq!(
            (&seen["status"], &seen["pending"]),
            (&json!("running"), &json!("completing"))
        );
        step.close(&port, &mut db, &wrote)
    })?;
    let done = scene.load("late");
    assert_eq!(
        (&done["status"], &done["pending"]),
        (&json!("completed"), &Value::Null)
    );
    assert_eq!(scene.state("daily"), (json!(1), json!({"n":1})));

    // 写入因冲突没有生效：登记的取消随即执行，不再通知处理器。
    let effect = numbered(1, json!([write("daily", 1, 0)]));
    let r = scene.request("conflict", &effect)?;
    staged(&r, &r["intent"]["step_result"], |step| {
        let (port, mut db) = (scene.port(&r), scene.ledger());
        let started = step.open(&port, &mut db)?.unwrap();
        let missed = step.commit(&port, &started)?;
        assert!(matches!(missed, Outcome::Conflict(_)));
        scene.cancel("conflict");
        step.close(&port, &mut db, &missed)
    })?;
    let stopped = scene.load("conflict");
    assert_eq!(
        (&stopped["status"], &stopped["cancelled_by"]),
        (&json!("cancelling"), &json!("user"))
    );
    assert_eq!(scene.resume("conflict")["status"], "cancelled");

    // 中断在写入之前，重启时已有取消：不再写入。
    let r = scene.request("before", &numbered(2, json!([write("daily", 2, 1)])))?;
    staged(&r, &r["intent"]["step_result"], |step| {
        step.open(&scene.port(&r), &mut scene.ledger())?;
        scene.cancel("before");
        Ok(())
    })?;
    assert_eq!(scene.resume("before")["status"], "cancelled");
    assert_eq!(scene.state("daily"), (json!(1), json!({"n":1})));
    Ok(())
}

/// 取消与办结真正并发时只有两种结局。
#[test]
fn a_racing_cancel_ends_in_one_of_two_ways() -> Result<()> {
    let scene = scene()?;
    let mut ends = std::collections::BTreeMap::<bool, u32>::new();
    for round in 0..24u64 {
        let (id, key) = (format!("r{round}"), format!("k{round}"));
        let r = scene.request(&id, &numbered(round, json!([write(&key, round, 0)])))?;
        let after = std::thread::scope(|scope| {
            let cancelling = scope.spawn(|| {
                std::thread::sleep(Duration::from_micros(round * 400));
                scene.cancel(&id);
            });
            let after = scene.advance(&r);
            cancelling.join().unwrap();
            after
        });
        after?;
        let end = scene.resume(&id);
        let written = scene.state(&key) != untouched();
        let completed = end["status"] == "completed";
        assert!(completed || end["status"] == "cancelled", "{end}");
        assert_eq!(written, completed, "{end}");
        *ends.entry(completed).or_default() += 1;
    }
    eprintln!("completed/cancelled: {ends:?}");
    Ok(())
}

#[test]
fn a_conflict_writes_nothing_and_the_handler_takes_the_next_number() -> Result<()> {
    let scene = scene()?;
    let first = numbered(1, json!([write("daily", 1, 0)]));
    scene.advance(&scene.request("first", &first)?)?;
    let stale = numbered(1, json!([write("order-2", 1, 0), write("daily", 1, 0)]));
    let told = scene.advance(&scene.request("second", &stale)?)?;
    assert_eq!(
        (&told["status"], &told["step"]),
        (&json!("running"), &json!(1))
    );
    assert_eq!(
        told["receipt"],
        json!({"conflict":true,"conflicts":[{"operation":"save","key":"daily"}]})
    );
    // 本地测试按同一份格式表核对夹具里的回执。
    let fields = ["conflict", "conflicts"];
    let differs = crate::services::misfits("effects", "complete", &told["receipt"], &fields);
    assert!(differs.is_empty(), "{differs:?}");
    assert_eq!(told["state"], json!({"asked":true}));
    assert!(told["result"].is_null() && told["completing"].is_null());
    assert_eq!(told["files"][0]["kind"], "intermediate");
    assert_eq!(scene.state("order-2"), untouched(), "没有冲突的一项也不写");
    let next = numbered(2, json!([write("order-2", 2, 0), write("daily", 2, 1)]));
    let done = scene.advance(&scene.answer(told, &next)?)?;
    assert_eq!(
        (&done["status"], &done["result"]["number"]),
        (&json!("completed"), &json!(2))
    );
    assert_eq!(scene.state("daily"), (json!(2), json!({"n":2})));

    // 没有要求回执时，与单独的 state_put 一样结束。
    let mut plain = numbered(2, json!([write("order-3", 2, 0), write("daily", 2, 1)]));
    plain.as_object_mut().unwrap().remove("on_conflict");
    scene.request("third", &plain)?;
    let failed = scene.resume("third");
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["error"]["code"], "revision_conflict");
    assert!(failed["completing"].is_null());
    assert_eq!(scene.state("order-3"), untouched());
    Ok(())
}

#[test]
fn an_interrupted_completion_goes_on_to_one_write_and_one_delivery() -> Result<()> {
    let scene = scene()?;
    for (at, key) in ["opened", "committed"].into_iter().enumerate() {
        let mut r = scene.request(key, &numbered(7, json!([write(key, 7, 0)])))?;
        // 提交点之后，期限不再影响结果。
        r["deadline"] = json!(now() - 1);
        scene.ledger().write(|tx| tx.replace(&r))?;
        let port = scene.port(&r);
        staged(&r, &r["intent"]["step_result"], |step| {
            let started = step.open(&port, &mut scene.ledger())?.unwrap();
            assert!(kernel::completion::committing(&scene.load(key)));
            if at == 1 {
                assert!(matches!(step.commit(&port, &started)?, Outcome::Written(_)));
                // 别的请求接着写了同一个 key，也不影响查到原来的回执。
                let after = numbered(8, json!([write(key, 8, 1)]));
                scene.advance(&scene.request("other", &after)?)?;
            }
            Ok(())
        })?;
        let done = scene.resume(key);
        assert_eq!(done["status"], "completed", "{done}");
        assert_eq!(done["receipt"]["state"][0]["revision"], 1);
        assert_eq!(scene.state(key).0, json!(1 + at));
        assert_eq!(scene.events(key, "request.completed"), 1);
        // 迟到的重放不再改变任何一边。
        let again = scene.resume(key);
        assert_eq!(again["revision"], done["revision"]);
        staged(&r, &r["intent"]["step_result"], |step| {
            step.run(&port, &mut scene.ledger())
        })?;
        assert_eq!(scene.load(key)["revision"], done["revision"]);
        assert_eq!(scene.state(key).0, json!(1 + at));
    }
    Ok(())
}

/// 已经写入的办结不再依赖当前启用的包：查回执即可。
#[test]
fn a_written_completion_finishes_although_its_package_is_gone() -> Result<()> {
    let scene = scene()?;
    let r = scene.request("r", &numbered(1, json!([write("daily", 1, 0)])))?;
    let port = scene.port(&r);
    staged(&r, &r["intent"]["step_result"], |step| {
        let started = step.open(&port, &mut scene.ledger())?.unwrap();
        step.commit(&port, &started).map(|_| ())
    })?;
    let packages = scene.w.domain_packages()?;
    let (digest, ..) = packages.service_catalog(&scene.project)?;
    packages.deactivate(&digest, packages.epoch()?, true, |_| Ok(()))?;
    assert!(packages.service_catalog(&scene.project).is_err());
    assert_eq!(scene.resume("r")["status"], "completed");
    Ok(())
}

#[test]
fn a_completion_that_is_refused_writes_nothing() -> Result<()> {
    let scene = scene()?;
    let with = |change: &dyn Fn(&mut Value)| {
        let mut effect = numbered(1, json!([write("daily", 1, 0)]));
        change(&mut effect);
        effect
    };
    for (at, (effect, code)) in [
        (
            with(&|e| e["state"][0]["operation"] = json!("other")),
            "undeclared_operation",
        ),
        (
            with(&|e| e["state"][0]["operation"] = json!("load")),
            "domain_service_protocol",
        ),
        (
            with(&|e| e["files"] = json!(["foreign"])),
            "domain_service_protocol",
        ),
        (
            with(&|e| e["state"][0]["data"] = json!("text")),
            "domain_service_protocol",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("r{at}");
        scene.request(&id, &effect)?;
        let end = scene.resume(&id);
        assert_eq!(
            (&end["status"], &end["error"]["code"]),
            (&json!("failed"), &json!(code))
        );
        assert!(end["completing"].is_null());
        assert_eq!(scene.state("daily"), untouched());
    }
    // 契约里的类型不属于项目当前的包：与单独写入一样被拒。
    let mut r = scene.request("foreign", &numbered(1, json!([write("daily", 1, 0)])))?;
    r["contract"]["operations"]["save"]["fixed"]["type_ref"] = json!("beta.note:1");
    scene.ledger().write(|tx| tx.replace(&r))?;
    let refused = scene.advance(&r).unwrap_err();
    assert_eq!(refused.code, "not_found");
    assert!(scene.load("foreign")["completing"].is_null());
    assert_eq!(scene.state("daily"), untouched());
    Ok(())
}
