//! View a disposable, credential-free copy of a stopped trial with the real
//! HTTP routes and Web client. Never start either background scheduler.
use super::*;

async fn queries_only(request: Request, next: Next) -> Response {
    let denied = || (StatusCode::FORBIDDEN, "验收快照仅供查看，已暂停调度").into_response();
    let path = request.uri().path();
    if path == "/rpc" {
        let (parts, body) = request.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, 4 * 1024 * 1024).await else {
            return denied();
        };
        let Ok(raw) = serde_json::from_slice::<Value>(&bytes) else {
            return denied();
        };
        if !raw["method"].as_str().is_some_and(|m| {
            m.starts_with("query.")
                || matches!(
                    m,
                    "service.query"
                        | "service.list_requests"
                        | "service.get"
                        | "service.trace"
                        | "service.describe"
                        | "service.files"
                )
        }) {
            return Json(json!({"jsonrpc":"2.0","id":raw["id"],"error":{
                "code":"read_only","message":"验收快照仅供查看，已暂停调度"
            }}))
            .into_response();
        }
        return next
            .run(Request::from_parts(parts, axum::body::Body::from(bytes)))
            .await;
    }
    if path == "/oauth/integrations/callback"
        || (path != "/session" && !matches!(request.method().as_str(), "GET" | "HEAD"))
    {
        return denied();
    }
    next.run(request).await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "local inspection of a disposable snapshot only, no agents or services"]
async fn serve_workflow_snapshot() {
    let root = PathBuf::from(std::env::var_os("DEVDESK_VIEW_COPY").expect("snapshot copy"))
        .canonicalize()
        .unwrap();
    let web = PathBuf::from(std::env::var_os("DEVDESK_VIEW_WEB").expect("Web bundle"))
        .canonicalize()
        .unwrap();
    assert!(root.join(".workflow-snapshot-copy").is_file());
    assert!(root.join("data/core/domain-services.sqlite3").is_file());
    assert!(!root.join("data/core/credentials").exists());
    assert!(web.join("index.html").is_file());
    let port: u16 = std::env::var("DEVDESK_VIEW_PORT").unwrap().parse().unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .unwrap();
    let address = listener.local_addr().unwrap();
    devdesk_engineering_adapters::register();
    let workspace = Workspace::open(&root.join("data")).unwrap();
    let key = sessions::local_key(&sessions::bootstrap_path(address.port()).unwrap()).unwrap();
    let app = Arc::new(App {
        lifecycle: lifecycle::Lifecycle::new(true),
        workspace: RwLock::new(Some(workspace)),
        sessions: sessions::Sessions::new(
            address.port(),
            false,
            key,
            "local-owner".into(),
            "local_bootstrap",
            None,
        )
        .unwrap(),
        authority: address.to_string(),
        origin: format!("http://{address}"),
        require_startup_credentials: false,
        web_root: Some(web),
        domain_epoch: tokio::sync::watch::channel(0).0,
        event_admission: Default::default(),
        sandboxes: Default::default(),
        service_wake: Default::default(),
        stopping: AtomicBool::new(false),
        shutdown: tokio::sync::Notify::new(),
    });
    let routes = router(app.clone()).layer(middleware::from_fn(queries_only));
    println!("Workflow snapshot http://{address}/");
    axum::serve(
        listener,
        routes.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        while !root.join("stop").is_file() {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        app.stopping.store(true, Ordering::Relaxed);
        app.shutdown.notify_waiters();
    })
    .await
    .unwrap();
    devdesk_adapters::domain_packages::worker::shutdown_pool();
}
