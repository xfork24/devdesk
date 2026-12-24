//! The REST binding, bearer error codes and business-wide grants. The end-to-end cases serve
//! the real router on a loopback port and speak raw HTTP/1.1 to it.
use super::*;
use crate::{HeaderMap, domains::multi_domain_tests::test_archive, workspace::RequestOrigin};
use devdesk_core::Command;
use std::time::Duration;
use std::{collections::BTreeMap, net::SocketAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn ledger() -> (tempfile::TempDir, Arc<Workspace>) {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
    (dir, w)
}
fn spec(service: &str) -> Value {
    json!({"project_id":"p","service":service,"version":1})
}
fn put_grant(db: &mut Ledger, key: &str, grant: &Value) {
    db.write(|tx| tx.put("grant", key, grant)).unwrap();
}
fn live(scope: &str) -> Value {
    json!({"scope":scope,"subject":"site-user","source":"web","role":"requester",
        "expires_at":now()+60_000,"organization":null})
}
fn code(db: &Ledger, token: &str, spec: &Value) -> String {
    Access::authorize(&db.read(), &Credential::Bearer(token.into()), spec)
        .err()
        .map(|e| e.code)
        .unwrap_or_else(|| "ok".into())
}

#[test]
fn bearer_failures_name_what_is_wrong_with_the_token() -> Result<()> {
    let (_dir, w) = ledger();
    let mut db = Ledger::open(&w)?;
    let key = scope(&spec("svc"))?;
    let tag = uid();
    let token = |name: &str| format!("{name}-{tag}");
    put_grant(&mut db, &token("live"), &live(&key));
    put_grant(&mut db, &token("revoked"), &Value::Null);
    let mut expired = live(&key);
    expired["expires_at"] = json!(now() - 1);
    put_grant(&mut db, &token("expired"), &expired);
    put_grant(&mut db, &token("other"), &live(&scope(&spec("elsewhere"))?));
    // A rotated token whose overlap has ended is just an expired grant.
    let out = db.write(|tx| credentials::rotate(tx, &key, &json!({"grant_id":token("live")})))?;
    let mut old = db.read().get("grant", &token("live"))?.unwrap();
    old["expires_at"] = json!(now() - 1);
    put_grant(&mut db, &token("live"), &old);

    assert_eq!(
        code(&db, &token("unknown"), &spec("svc")),
        "unauthenticated"
    );
    assert_eq!(code(&db, &token("revoked"), &spec("svc")), "grant_expired");
    assert_eq!(code(&db, &token("expired"), &spec("svc")), "grant_expired");
    assert_eq!(code(&db, &token("live"), &spec("svc")), "grant_expired");
    assert_eq!(
        code(&db, &token("other"), &spec("svc")),
        "permission_denied"
    );
    let fresh = out["grant_id"].as_str().unwrap();
    assert_eq!(code(&db, fresh, &spec("svc")), "ok");
    for c in ["unauthenticated", "grant_expired"] {
        assert_eq!(http::error_status(c), crate::StatusCode::UNAUTHORIZED);
    }
    Ok(())
}

#[test]
fn every_bearer_failure_kind_still_counts_toward_the_throttle() -> Result<()> {
    let (_dir, w) = ledger();
    let mut db = Ledger::open(&w)?;
    let key = scope(&spec("svc"))?;
    let tag = uid();
    let mut expired = live(&key);
    expired["expires_at"] = json!(1);
    let cases = [
        (format!("unknown-{tag}"), None),
        (format!("revoked-{tag}"), Some(Value::Null)),
        (format!("expired-{tag}"), Some(expired)),
        (format!("scope-{tag}"), Some(live("another-scope"))),
    ];
    for (token, grant) in &cases {
        if let Some(grant) = grant {
            put_grant(&mut db, token, grant);
        }
        for _ in 0..throttle::PER_TOKEN {
            assert_ne!(code(&db, token, &spec("svc")), "rate_limited");
        }
        assert_eq!(code(&db, token, &spec("svc")), "rate_limited", "{token}");
    }
    Ok(())
}

#[test]
fn a_business_grant_admits_its_listed_scopes_and_nothing_else() -> Result<()> {
    let (_dir, w) = ledger();
    let mut db = Ledger::open(&w)?;
    let (one, two, three) = (
        scope(&spec("one"))?,
        scope(&spec("two"))?,
        scope(&spec("three"))?,
    );
    let token = format!("business-{}", uid());
    let mut grant = live(&one);
    grant["scopes"] = json!([two]);
    put_grant(&mut db, &token, &grant);
    let auth = Credential::Bearer(token.clone());
    let a1 = Access::authorize(&db.read(), &auth, &spec("one"))?;
    let a2 = Access::authorize(&db.read(), &auth, &spec("two"))?;
    assert_eq!(
        (a1.scope.as_str(), a2.scope.as_str()),
        (one.as_str(), two.as_str())
    );
    assert_ne!(a1.owner, a2.owner, "each service keeps its own owner");
    assert_eq!(code(&db, &token, &spec("three")), "permission_denied");
    let listed = |s: &str| -> Result<Vec<String>> {
        Ok(db
            .read()
            .live_grants(s)?
            .iter()
            .map(|g| g["grant_id"].as_str().unwrap().to_owned())
            .collect())
    };
    assert_eq!(listed(&one)?, vec![token.clone()]);
    assert_eq!(
        listed(&two)?,
        vec![token.clone()],
        "listed where it is usable"
    );
    assert!(listed(&three)?.is_empty());
    let out = db.write(|tx| credentials::rotate(tx, &two, &json!({"grant_id":token})))?;
    let fresh = db
        .read()
        .get("grant", out["grant_id"].as_str().unwrap())?
        .unwrap();
    assert_eq!(fresh["scopes"], json!([two]), "rotation keeps the coverage");
    Ok(())
}

#[test]
fn rest_parameters_map_the_idempotency_key_and_refuse_path_and_host_keys() -> Result<()> {
    let mut h = HeaderMap::new();
    h.insert("idempotency-key", "k-1".parse().unwrap());
    let body = rest::body(br#"{"input":{"a":1}}"#)?;
    let p = rest::params(body, &h, Some("request_key"))?;
    assert_eq!(p, json!({"input":{"a":1},"request_key":"k-1"}));
    let p = rest::params(rest::body(b"")?, &h, Some("command_id"))?;
    assert_eq!(p, json!({"command_id":"k-1"}));
    assert_eq!(rest::params(rest::body(b" ")?, &h, None)?, json!({}));
    let same = rest::params(
        rest::body(br#"{"command_id":"k-1"}"#)?,
        &h,
        Some("command_id"),
    )?;
    assert_eq!(same["command_id"], "k-1");
    let clash = rest::params(
        rest::body(br#"{"command_id":"k-2"}"#)?,
        &h,
        Some("command_id"),
    );
    assert_eq!(clash.unwrap_err().code, "invalid_params");
    for key in rest::PATH_KEYS {
        let body = rest::body(format!(r#"{{"{key}":"x"}}"#).as_bytes())?;
        assert_eq!(
            rest::params(body, &h, None).unwrap_err().code,
            "invalid_params"
        );
    }
    assert!(rest::body(b"[1]").is_err() && rest::body(b"nope").is_err());
    // The adapter adds only the idempotency key; nothing the Host owns.
    let built = rest::params(rest::body(br#"{"input":{}}"#)?, &h, Some("request_key"))?;
    for k in BEARER_FORBIDDEN {
        assert!(built.get(*k).is_none(), "{k}");
    }
    let q = HashMap::from([("limit".to_owned(), "5".to_owned())]);
    assert_eq!(rest::numbers(&q, &["limit", "cursor"])?, json!({"limit":5}));
    let bad = HashMap::from([("cursor".to_owned(), "-1".to_owned())]);
    assert!(rest::numbers(&bad, &["cursor"]).is_err());
    h.insert("last-event-id", "7".parse().unwrap());
    let q = HashMap::from([("cursor".to_owned(), "3".to_owned())]);
    assert_eq!(rest::resume(&h, &q)?, 7);
    assert_eq!(rest::resume(&HeaderMap::new(), &q)?, 3);
    assert_eq!(rest::resume(&HeaderMap::new(), &HashMap::new())?, 0);
    Ok(())
}
use std::collections::HashMap;

fn contract() -> Value {
    json!({"id":"demo.record","version":2,"title":"记录","modes":["none","interactive"],
        "input_schema":{"type":"object","required":["name"],"properties":{"name":{"$ref":"#/$defs/name"}},
            "$defs":{"name":{"type":"string"}}},
        "output_schema":{"type":"object","properties":{"detail":{"type":"string"}}},
        "interactions":[{"role":"reviewer","actions":["approve","return"],"answer_schema":{"type":"object"}}],
        "resources":{"draft":{"type":"object"}},"max_files":2})
}

#[test]
fn openapi_describes_every_route_with_the_service_schemas() -> Result<()> {
    let doc = openapi::document(&contract(), "proj")?;
    assert_eq!(doc["openapi"], "3.1.0");
    assert_eq!(doc["info"]["version"], "2");
    let prefix = "/v1/projects/proj/services/demo.record/versions/2";
    let paths = doc["paths"].as_object().unwrap();
    for suffix in [
        "",
        "/openapi",
        "/requests",
        "/events",
        "/queries/draft",
        "/commands/draft",
        "/uploads",
        "/uploads/{upload}/chunks",
        "/uploads/{upload}/commit",
        "/uploads/{upload}/cancel",
    ] {
        assert!(paths.contains_key(&format!("{prefix}{suffix}")), "{suffix}");
    }
    for path in [
        "/v1/requests/{request}",
        "/v1/requests/{request}/files",
        "/v1/requests/{request}/files/{file}",
        "/v1/requests/{request}/events",
        "/v1/requests/{request}/interaction-link",
        "/v1/requests/{request}/cancel",
        "/v1/requests/{request}/acknowledge",
        "/v1/requests/{request}/interactions/{interaction}/respond",
    ] {
        assert!(paths.contains_key(path), "{path}");
    }
    let schemas = &doc["components"]["schemas"];
    assert_eq!(schemas["Input"]["required"], json!(["name"]));
    assert!(
        schemas["Input"]["$id"]
            .as_str()
            .unwrap()
            .starts_with("urn:devdesk:service:demo.record:2"),
        "internal $refs stay resolvable inside the embedded schema"
    );
    assert_eq!(schemas["Output"]["properties"]["detail"]["type"], "string");
    assert!(schemas["Output"].get("$id").is_none());
    assert_eq!(
        schemas["SubmitBody"]["properties"]["interaction_mode"]["enum"],
        json!(["none", "interactive"])
    );
    assert_eq!(
        schemas["RespondBody"]["properties"]["action"]["enum"],
        json!(["approve", "return"])
    );
    assert!(
        schemas["ServiceProblem"].is_object(),
        "the problem shape comes from service-api"
    );
    let text = doc.to_string();
    assert!(
        !text.contains("#/$defs/Identifier"),
        "shared refs point at components"
    );
    // Every component reference resolves.
    for found in text.split("\"#/components/schemas/").skip(1) {
        let name = found.split('"').next().unwrap();
        assert!(schemas.get(name).is_some(), "{name}");
    }
    let submit = &doc["paths"][format!("{prefix}/requests")]["post"];
    assert!(submit["responses"]["201"].is_object());
    assert_eq!(
        submit["responses"]["default"]["$ref"],
        "#/components/responses/Problem"
    );
    assert_eq!(submit["parameters"][0]["name"], "Idempotency-Key");
    assert_eq!(
        doc["components"]["securitySchemes"]["bearer"]["scheme"],
        "bearer"
    );
    let mut plain = contract();
    plain.as_object_mut().unwrap().remove("resources");
    plain["max_files"] = json!(0);
    let doc = openapi::document(&plain, "proj")?;
    assert!(doc["paths"].get(format!("{prefix}/uploads")).is_none());
    assert!(
        doc["paths"]
            .get(format!("{prefix}/queries/draft"))
            .is_none()
    );
    Ok(())
}

// ---- end to end through the router -------------------------------------------------------

fn external(id: &str, handler: &str) -> Value {
    json!({"id":id,"version":1,"title":id,"handler":handler,
        "input_schema":{"type":"object","required":["name"],"properties":{"name":{"type":"string"}}},
        "output_schema":{"type":"object"},"modes":["none"]})
}

/// `test_archive` with three external services, two of them in one business.
fn business_archive(name: &str) -> Vec<u8> {
    use std::io::{Read, Write};
    let handler = format!("{name}.report");
    let base = test_archive(name, "1.0.0", Some(external(&handler, &handler)));
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(base)).unwrap();
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for n in 0..zip.len() {
        let mut entry = zip.by_index(n).unwrap();
        let mut bytes = vec![];
        entry.read_to_end(&mut bytes).unwrap();
        let name = entry.name().unwrap().to_string();
        files.insert(name, bytes);
    }
    let mut manifest: Value = serde_json::from_slice(&files["manifest.json"]).unwrap();
    let ids = ["report", "review", "audit"].map(|s| format!("{name}.{s}"));
    manifest["services"] = json!(
        ids.iter()
            .map(|id| external(id, &handler))
            .collect::<Vec<_>>()
    );
    manifest["businesses"] = json!([
        {"id":"daily","title":"日报","services":[{"id":ids[0],"version":1},{"id":ids[1],"version":1}]},
        {"id":"audit","title":"审计","services":[{"id":ids[2],"version":1}]}
    ]);
    manifest["entity_types"] = json!("configurations/entity-types/note.json");
    manifest["requires"]["rpc"] = json!(["domain.entity.put"]);
    let note = json!({"name":"记录","schema":{"type":"object"},"relations":{},"workflows":{}});
    files.insert(
        "configurations/entity-types/note.json".into(),
        serde_json::to_vec(&json!({format!("{name}.note:1"):note})).unwrap(),
    );
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec(&manifest).unwrap(),
    );
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in files {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&body).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

pub(super) fn install(w: &Workspace, name: &str) -> Result<String> {
    let packages = w.domain_packages()?;
    let installed = packages.install(&business_archive(name))?;
    let epoch = packages.activate(
        text(&installed, "digest")?,
        packages.epoch()?,
        |_| Ok(()),
        |_| Ok(()),
    )?;
    packages.with_workflow(
        Some(name),
        epoch,
        (&format!("{name}.flow:1"), Some("rust"), None),
        |pkg| {
            let row = w.create_project(
                RequestOrigin::Fixture,
                Command {
                    command_id: uid(),
                    target: None,
                    expected_revision: None,
                    payload: json!({"title":name}),
                },
                |id| packages.bind_project(id, pkg.digest),
            )?;
            let id = text(&row, "id")?.to_owned();
            w.project_engine(Some(&id))?
                .adopt_domain_sources(pkg.sources)?;
            Ok(id)
        },
    )
}

pub(super) fn app(w: Arc<Workspace>, address: SocketAddr) -> Arc<App> {
    Arc::new(App {
        lifecycle: crate::lifecycle::Lifecycle::new(true),
        workspace: std::sync::RwLock::new(Some(w)),
        sessions: sessions::Sessions::new(
            address.port(),
            false,
            "fixture-token".repeat(3),
            "fixture".into(),
            "test",
            None,
        )
        .unwrap(),
        authority: address.to_string(),
        origin: format!("http://{address}"),
        web_root: None,
        require_startup_credentials: false,
        domain_epoch: tokio::sync::watch::channel(0).0,
        event_admission: Default::default(),
        sandboxes: Default::default(),
        service_wake: Default::default(),
        stopping: std::sync::atomic::AtomicBool::new(false),
        shutdown: tokio::sync::Notify::new(),
    })
}

struct Reply {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Value,
}

async fn send(
    address: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Reply {
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        request.push_str(&format!("{k}: {v}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = vec![];
    stream.read_to_end(&mut raw).await.unwrap();
    let raw = String::from_utf8(raw).unwrap();
    let (head, rest) = raw.split_once("\r\n\r\n").unwrap();
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers: BTreeMap<_, _> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let text = if headers
        .get("transfer-encoding")
        .is_some_and(|v| v == "chunked")
    {
        let mut out = String::new();
        let mut rest = rest;
        while let Some((size, tail)) = rest.split_once("\r\n") {
            let size = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
            if size == 0 {
                break;
            }
            out.push_str(&tail[..size]);
            rest = &tail[size + 2..];
        }
        out
    } else {
        rest.to_owned()
    };
    Reply {
        status,
        headers,
        body: serde_json::from_str(&text).unwrap_or(Value::Null),
    }
}

fn operator(app: &App, method: &str, p: Value) -> Result<Value> {
    dispatch(
        app,
        &Credential::Local("operator".into(), true),
        method,
        &p,
        None,
    )
}

#[tokio::test]
async fn submitting_wakes_the_scheduler_and_reading_does_not() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let project = install(&w, "gamma")?;
    let app = app(w, "127.0.0.1:4321".parse().unwrap());
    let spec = json!({"project_id":project,"service":"gamma.report","version":1});
    let with = |extra: Value| {
        let mut params = spec.clone();
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        params
    };
    let woken = || tokio::time::timeout(Duration::from_millis(1), app.service_wake.notified());
    operator(&app, "service.publish", with(json!({"enabled":true})))?;
    operator(&app, "service.describe", spec.clone())?;
    assert!(woken().await.is_err(), "a read leaves the scheduler asleep");
    operator(
        &app,
        "service.submit",
        with(json!({"request_key":"order-1","input":{"name":"x"}})),
    )?;
    assert!(woken().await.is_ok(), "new work does not wait for the tick");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_submit_get_and_problems_share_the_rpc_dispatcher() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let project = install(&w, "gamma")?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = app(w, address);
    let scope = |service: &str| json!({"project_id":project,"service":format!("gamma.{service}"),"version":1});
    let with = |mut v: Value, extra: Value| {
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    for service in ["report", "review", "audit"] {
        operator(
            &app,
            "service.publish",
            with(scope(service), json!({"enabled":true})),
        )?;
    }
    let who = json!({"source":"site","subject":"alice","role":"requester"});
    let token = operator(
        &app,
        "service.grant",
        with(
            scope("report"),
            with(
                who.clone(),
                json!({"services":[{"service":"gamma.review","version":1}]}),
            ),
        ),
    )?["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let refused = operator(
        &app,
        "service.grant",
        with(
            scope("report"),
            with(
                who.clone(),
                json!({"services":[{"service":"gamma.audit","version":1}]}),
            ),
        ),
    );
    assert!(refused.is_err(), "another business is not covered");
    let router = crate::router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let bearer = format!("Bearer {token}");
    let auth = [("Authorization", bearer.as_str())];
    let base = format!("/v1/projects/{project}/services/gamma.report/versions/1");
    let described = send(address, "GET", &base, &auth, "").await;
    assert_eq!(described.status, 200, "{:?}", described.body);
    assert_eq!(described.body["id"], "gamma.report");
    assert!(
        described.body.get("handler").is_none(),
        "public contract only"
    );
    assert_eq!(described.headers["cache-control"], "no-store");

    let openapi = send(address, "GET", &format!("{base}/openapi"), &auth, "").await;
    assert_eq!(openapi.status, 200);
    assert!(openapi.body["paths"][format!("{base}/requests")]["post"].is_object());

    let submit = [
        ("Authorization", bearer.as_str()),
        ("Idempotency-Key", "order-1"),
        ("Content-Type", "application/json"),
    ];
    let created = send(
        address,
        "POST",
        &format!("{base}/requests"),
        &submit,
        r#"{"input":{"name":"x"}}"#,
    )
    .await;
    assert_eq!(created.status, 201, "{:?}", created.body);
    let id = created.body["request_id"].as_str().unwrap().to_owned();
    assert_eq!(created.headers["location"], format!("/v1/requests/{id}"));
    let again = send(
        address,
        "POST",
        &format!("{base}/requests"),
        &submit,
        r#"{"input":{"name":"x"}}"#,
    )
    .await;
    assert_eq!(
        again.body["request_id"],
        id.as_str(),
        "the key is the RPC request_key"
    );
    let rpc = dispatch(
        &app,
        &Credential::Bearer(hash(&token)),
        "service.submit",
        &with(
            scope("report"),
            json!({"request_key":"order-1","input":{"name":"x"}}),
        ),
        None,
    )?;
    assert_eq!(
        rpc["request_id"],
        id.as_str(),
        "both bindings land on one ledger entry"
    );
    let conflict = send(
        address,
        "POST",
        &format!("{base}/requests"),
        &submit,
        r#"{"input":{"name":"y"}}"#,
    )
    .await;
    assert_eq!(
        (conflict.status, conflict.body["code"].as_str()),
        (409, Some("idempotency_conflict"))
    );
    assert_eq!(conflict.headers["content-type"], problem::MEDIA_TYPE);

    let got = send(address, "GET", &format!("/v1/requests/{id}"), &auth, "").await;
    assert_eq!(got.status, 200);
    assert_eq!(
        (got.body["request_id"].as_str(), got.body["status"].as_str()),
        (Some(id.as_str()), Some("queued"))
    );
    let listed = send(
        address,
        "GET",
        &format!("{base}/requests?limit=5"),
        &auth,
        "",
    )
    .await;
    assert_eq!(listed.body["items"][0]["request_id"], id.as_str());

    // The same token covers the other service of the business, and only that one.
    let review = format!("/v1/projects/{project}/services/gamma.review/versions/1");
    assert_eq!(send(address, "GET", &review, &auth, "").await.status, 200);
    let audit = format!("/v1/projects/{project}/services/gamma.audit/versions/1");
    let denied = send(address, "GET", &audit, &auth, "").await;
    assert_eq!(
        (denied.status, denied.body["code"].as_str()),
        (403, Some("permission_denied"))
    );

    let anonymous = send(address, "GET", &format!("/v1/requests/{id}"), &[], "").await;
    assert_eq!(
        (anonymous.status, anonymous.body["code"].as_str()),
        (401, Some("unauthenticated"))
    );
    assert!(anonymous.headers.contains_key("www-authenticate"));
    let unknown = send(address, "GET", "/v1/requests/no-such-request", &auth, "").await;
    assert_eq!(
        (unknown.status, unknown.body["code"].as_str()),
        (403, Some("permission_denied"))
    );
    let forged = [("Authorization", "Bearer ds_forged")];
    let probe = send(address, "GET", &format!("/v1/requests/{id}"), &forged, "").await;
    assert_eq!(
        probe.body["code"], "unauthenticated",
        "no existence probe without a live token"
    );
    let path_key = send(
        address,
        "POST",
        &format!("/v1/requests/{id}/cancel"),
        &submit,
        r#"{"request_id":"other"}"#,
    )
    .await;
    assert_eq!(
        (path_key.status, path_key.body["code"].as_str()),
        (400, Some("invalid_params"))
    );
    let host_key = send(
        address,
        "POST",
        &format!("{base}/requests"),
        &submit,
        r#"{"input":{"name":"x"},"subject":"mallory"}"#,
    )
    .await;
    assert_eq!(
        host_key.body["code"], "permission_denied",
        "refused exactly as on /rpc"
    );

    let cancelled = send(
        address,
        "POST",
        &format!("/v1/requests/{id}/cancel"),
        &submit,
        r#"{"reason":"test"}"#,
    )
    .await;
    assert_eq!(cancelled.status, 200, "{:?}", cancelled.body);
    assert_eq!(cancelled.body["status"], "cancelling");
    let grant_id = hash(&token);
    operator(
        &app,
        "service.revoke",
        with(scope("review"), json!({"grant_id":grant_id})),
    )?;
    let revoked = send(address, "GET", &format!("/v1/requests/{id}"), &auth, "").await;
    assert_eq!(
        (revoked.status, revoked.body["code"].as_str()),
        (401, Some("grant_expired"))
    );
    Ok(())
}

#[test]
fn rest_acknowledgement_takes_a_file_from_the_body_but_never_the_request() -> Result<()> {
    let mut h = HeaderMap::new();
    h.insert("idempotency-key", "receipt-1".parse().unwrap());
    let body = rest::body(br#"{"file_id":"output","revision":1,"sha256":"digest"}"#)?;
    let p = rest::request_params("service.acknowledge", body.clone(), &h)?;
    assert_eq!(
        p,
        json!({"file_id":"output","revision":1,"sha256":"digest","command_id":"receipt-1"})
    );
    assert!(rest::request_params("service.cancel", body.clone(), &h).is_err());
    for k in ["project_id", "request_id", "service", "version"] {
        let mut other = body.clone();
        other.insert(k.into(), json!("other"));
        assert!(rest::request_params("service.acknowledge", other, &h).is_err());
    }
    Ok(())
}
