//! Whether this Runtime can run handlers. A node that cannot claims nothing, leaves the ready set
//! of its releases, tells the deployment why, and returns by itself once a worker starts again.
use super::*;
use devdesk_adapters::domain_packages::worker::check_node;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Instant,
};

const REPORT_MS: u64 = 15_000;
/// A node that has not reported for this long is gone, not broken.
const SILENT_MS: u64 = 3 * REPORT_MS;
const FORGOTTEN_MS: u64 = 600_000;

/// Null while the node works.
static FAULT: Mutex<Value> = Mutex::new(Value::Null);
/// A handler could not be reached. The next claim waits for a check.
static SUSPECT: AtomicBool = AtomicBool::new(false);

fn fault() -> Value {
    FAULT.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

pub(super) fn suspect(error: &devdesk_domain::Error) {
    if matches!(
        error.code.as_str(),
        "docker_daemon_unavailable" | "domain_worker_unavailable" | "domain_worker_failed"
    ) {
        SUSPECT.store(true, Ordering::Release);
    }
}

/// WebAssembly handlers run inside this process and need no container.
pub(super) fn usable(c: &Cluster) -> bool {
    fault().is_null() || !c.contained()
}

/// Returns whether the node changed between working and broken.
fn check(start: bool) -> bool {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|p| p.into_inner());
    SUSPECT.store(false, Ordering::Release);
    let before = fault();
    // One slow answer of a busy daemon is no fault.
    let found = check_node(start || !before.is_null())
        .or_else(|_| check_node(true))
        .err();
    let after = found.map_or(Value::Null, |error| {
        let since = before["since"].as_u64().unwrap_or_else(admission::clock);
        json!({"code":error.code,"message":error.message,"since":since})
    });
    let changed = before.is_null() != after.is_null();
    if changed {
        eprintln!("node check: {after}");
    }
    *FAULT.lock().unwrap_or_else(|p| p.into_inner()) = after;
    changed
}

/// Called before a claim: a step that just failed may have shown a fault of the node.
pub(super) fn recheck() {
    if SUSPECT.load(Ordering::Acquire) {
        check(true);
    }
}

fn report(c: &Cluster, leaving: bool) -> Outcome<()> {
    c.db.shared(|t| {
        let now = t.now;
        let mut nodes = t.get("meta", "nodes")?;
        let rows = match nodes.as_object_mut() {
            Some(rows) => rows,
            None => {
                nodes = json!({});
                nodes.as_object_mut().ok_or("invalid_health")?
            }
        };
        rows.retain(|_, n| n["at"].as_u64().is_some_and(|at| at + FORGOTTEN_MS > now));
        if leaving {
            rows.remove(&c.node);
        } else {
            let fault = if c.contained() { fault() } else { Value::Null };
            rows.insert(c.node.clone(), json!({"at":now,"fault":fault}));
        }
        t.put("meta", "nodes", &nodes, None)
    })
}

/// The first check ends before the first claim. The thread then keeps watching.
pub(super) fn watch(all: &[Arc<Cluster>]) {
    if all.iter().any(|c| c.contained()) {
        check(true);
    }
    let all = all.to_vec();
    thread::spawn(move || {
        let (mut checked, mut told) = (Instant::now(), None::<Instant>);
        while !lease::leaving() {
            let broken = !fault().is_null();
            let pause = Duration::from_secs(if broken { 3 } else { 10 });
            let mut changed = told.is_none();
            if checked.elapsed() >= pause && all.iter().any(|c| c.contained()) {
                changed |= check(false);
                checked = Instant::now();
            }
            if changed || told.is_some_and(|at| at.elapsed() >= Duration::from_millis(REPORT_MS)) {
                for c in &all {
                    if let Err(code) = report(c, false) {
                        eprintln!("node report: {code}");
                    }
                }
                told = Some(Instant::now());
            }
            thread::sleep(Duration::from_millis(500));
        }
    });
}

pub(super) fn left(c: &Cluster) {
    if let Err(code) = report(c, true) {
        eprintln!("node report: {code}");
    }
}

/// The runtimes of this deployment and the alerts they cause.
pub(super) fn health(t: &mut Tx) -> Outcome<(Value, Vec<&'static str>)> {
    let nodes = t.get("meta", "nodes")?;
    let mut rows = vec![];
    for (name, node) in nodes.as_object().into_iter().flatten() {
        let silent = node["at"].as_u64().is_none_or(|at| at + SILENT_MS <= t.now);
        if silent {
            continue;
        }
        let fault = &node["fault"];
        rows.push(
            json!({"node":name,"at":node["at"],"usable":fault.is_null(),"code":fault["code"],
            "message":fault["message"],"since":fault["since"]}),
        );
    }
    let broken = rows.iter().filter(|row| row["usable"] == false).count();
    let mut alerts = vec![];
    if broken > 0 {
        alerts.push("node_unusable");
        if broken == rows.len() {
            alerts.push("no_usable_node");
        }
    }
    Ok((json!(rows), alerts))
}
