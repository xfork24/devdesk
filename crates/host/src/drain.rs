//! The operator's drain: `POST /drain`, or SIGUSR1 to the Host process. The Host stops by
//! itself once no turn runs. There is no deadline, because a turn may wait for a person;
//! `/shutdown` and Ctrl+C still stop at once.
use crate::{App, lifecycle_error};
use axum::{
    Json,
    extract::State,
    response::{IntoResponse, Response},
};
use devdesk_domain::{Result, err};
use serde_json::{Value, json};
use std::{sync::Arc, sync::atomic::Ordering, time::Duration};

const CHECK: Duration = Duration::from_millis(500);

fn log(event: &str, detail: &Value) {
    let pid = std::process::id();
    let line = json!({"type":"host_lifecycle","event":event,"pid":pid,"detail":detail});
    eprintln!("{line}");
}

/// Asks the Host to stop after its running turns.
pub(crate) fn request(app: &Arc<App>) -> Result<Value> {
    let workspace = app.workspace()?;
    if workspace.set_draining(true) {
        log("drain_started", &workspace.drain_status()?);
        tokio::spawn(finish(app.clone()));
    }
    workspace.drain_status()
}

async fn finish(app: Arc<App>) {
    let mut reported = Value::Null;
    loop {
        tokio::time::sleep(CHECK).await;
        let Ok(workspace) = app.workspace() else {
            return;
        };
        if app.stopping.load(Ordering::Relaxed) || !workspace.draining() {
            return;
        }
        let status = tokio::task::spawn_blocking(move || workspace.drain_status()).await;
        let status = match status {
            Ok(Ok(status)) => status,
            // The next check reads again; the drain never stops on a guess.
            Ok(Err(error)) => json!({"idle":false,"error":error}),
            Err(error) => json!({"idle":false,"error":error.to_string()}),
        };
        if status["idle"] == true {
            log("drain_finished", &Value::Null);
            app.stopping.store(true, Ordering::Relaxed);
            app.shutdown.notify_waiters();
            return;
        }
        if status != reported {
            log("drain_waiting", &status);
            reported = status;
        }
    }
}

fn reply(app: &App, result: Result<Value>) -> Response {
    match result {
        Ok(status) => Json(status).into_response(),
        Err(error) => lifecycle_error(app, error),
    }
}

/// The request names the Host instance it means, so that a page of the previous process
/// cannot drain its successor. `{"cancel":true}` lets new work start again.
pub(crate) async fn start(State(app): State<Arc<App>>, Json(body): Json<Value>) -> Response {
    if body["instance_id"] != app.lifecycle.snapshot()["instance_id"] {
        return reply(
            &app,
            Err(err("revision_conflict", "Host 已重新启动，请刷新后再操作")),
        );
    }
    if body["cancel"] != true {
        return reply(&app, request(&app));
    }
    reply(
        &app,
        app.workspace().and_then(|workspace| {
            if workspace.set_draining(false) {
                log("drain_cancelled", &Value::Null);
            }
            workspace.drain_status()
        }),
    )
}

pub(crate) async fn status(State(app): State<Arc<App>>) -> Response {
    let status = app
        .workspace()
        .and_then(|workspace| workspace.drain_status());
    reply(&app, status)
}

/// Lets a launcher drain the Host without an operator session.
#[cfg(unix)]
pub(crate) fn watch_signal(app: Arc<App>) -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut requested = signal(SignalKind::user_defined1())?;
    tokio::spawn(async move {
        while requested.recv().await.is_some() {
            if let Err(error) = request(&app) {
                log("drain_refused", &json!(error));
            }
        }
    });
    Ok(())
}
#[cfg(not(unix))]
pub(crate) fn watch_signal(_: Arc<App>) -> std::io::Result<()> {
    Ok(())
}
