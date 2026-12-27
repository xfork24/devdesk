//! Whether this Runtime can run handlers, and the row in which it says so. A node that cannot claims
//! nothing, leaves the ready set of its releases, tells the deployment why, and returns by itself
//! once a worker starts again.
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

/// How soon a change of the releases or of the node itself is told.
const LOOK: Duration = Duration::from_secs(3);
/// The row of a node that left, or that no release waits for, is dropped after this time.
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

/// What this process last said about itself.
#[derive(Default)]
pub(super) struct Word {
    /// The registration under which the row of this node was written. An administrator may have
    /// removed the row, and with it every right the node had.
    registration: Option<String>,
    said: Value,
    at: Option<Instant>,
}

/// Everything about this node but the time. A change of it is worth a write.
fn describe(c: &Cluster, t: &mut Tx) -> Outcome<Value> {
    let fault = if c.contained() { fault() } else { Value::Null };
    if c.cfg["managed_release"] != true {
        return Ok(json!({"fault":fault}));
    }
    let build = release::distribution::build()?;
    let mut row = release::inventory(t, &c.cfg["protocol"], |m| {
        usable(c) && c.matches_manifest(m) && release::improvement::supported(&c.cfg, m, build)
    })?;
    row["build_digest"] = json!(build);
    row["fault"] = fault;
    Ok(row)
}

impl Cluster {
    fn word(&self) -> std::sync::MutexGuard<'_, Word> {
        self.word.lock().unwrap_or_else(|p| p.into_inner())
    }
    /// Whether the row was written by this process since it last registered.
    pub(super) fn registered(&self, row: &Value) -> bool {
        self.word()
            .registration
            .as_deref()
            .is_some_and(|mine| row["registration"] == mine)
    }
}

/// Writes the row of this node if it says something new, or if it is time to show that the node is
/// alive. A node that finds its row gone has no standing left and registers like a new one.
fn report(c: &Cluster) -> Outcome<()> {
    let now = c.db.read(|t| describe(c, t))?;
    let known = {
        let word = c.word();
        let recent = |at: Instant| at.elapsed() < Duration::from_millis(release::REPORT_MS);
        if word.said == now && word.at.is_some_and(recent) {
            return Ok(());
        }
        word.registration.clone()
    };
    let asked = Instant::now();
    let written = c.db.shared(|t| {
        let old = t.get("node", &c.node)?;
        if known.is_some() && old["registration"] != json!(known) {
            return Ok(None);
        }
        let said = describe(c, t)?;
        if !old["left"].is_null() {
            return Ok(known.clone().map(|mine| (mine, said)));
        }
        let mut row = said.clone();
        let registration = known.clone().unwrap_or_else(id);
        row["registration"] = json!(registration);
        row["at_ms"] = json!(t.now);
        // Only an administrator takes this mark away.
        if old["draining"] == true {
            row["draining"] = json!(true);
        }
        t.put("node", &c.node, &row, None)?;
        if known.is_none() {
            t.forget_nodes(t.now.saturating_sub(FORGOTTEN_MS))?;
        }
        Ok(Some((registration, said)))
    })?;
    let mut word = c.word();
    match written {
        Some((registration, said)) => {
            *word = Word {
                registration: Some(registration),
                said,
                at: Some(asked),
            }
        }
        None => {
            eprintln!("node {} was removed and registers again", c.node);
            *word = Word::default();
        }
    }
    Ok(())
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
            if changed || told.is_some_and(|at| at.elapsed() >= LOOK) {
                for c in &all {
                    if let Err(code) = report(c) {
                        eprintln!("node report: {code}");
                    }
                }
                told = Some(Instant::now());
            }
            thread::sleep(Duration::from_millis(500));
        }
    });
}

/// The process ends in order. Nobody has to wait for this node any more.
pub(super) fn left(c: &Cluster) {
    let done = c.db.shared(|t| {
        let mut row = t.get("node", &c.node)?;
        if !c.registered(&row) {
            return Ok(());
        }
        row["left"] = json!(t.now);
        t.put("node", &c.node, &row, None)
    });
    if let Err(code) = done {
        eprintln!("node report: {code}");
    }
}

/// The nodes of managed releases, the runtimes of this deployment that report, and the alerts they
/// cause.
pub(super) fn health(t: &mut Tx) -> Outcome<(Value, Value, Vec<&'static str>)> {
    let mut managed = json!({});
    let mut rows = vec![];
    for (name, node) in t.all("node")? {
        // One that has not reported for this long is gone, not broken.
        let silent = node["at_ms"]
            .as_u64()
            .is_none_or(|at| at + release::SILENT_MS <= t.now);
        if !silent && node["left"].is_null() {
            let fault = &node["fault"];
            rows.push(
                json!({"node":name,"at":node["at_ms"],"usable":fault.is_null(),"code":fault["code"],
                "message":fault["message"],"since":fault["since"]}),
            );
        }
        if !node["protocol"].is_null() {
            managed[name] = node;
        }
    }
    let broken = rows.iter().filter(|row| row["usable"] == false).count();
    let mut alerts = vec![];
    if broken > 0 {
        alerts.push("node_unusable");
        if broken == rows.len() {
            alerts.push("no_usable_node");
        }
    }
    Ok((managed, json!(rows), alerts))
}
