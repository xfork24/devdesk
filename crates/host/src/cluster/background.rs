//! Loops that wait for due records. While nothing is due they sleep and write nothing.
use super::*;
use devdesk_adapters::service_cluster::{Rest, Watch, stir};
use std::{sync::Mutex, thread};

/// Runs `work` whenever a record of one of the kinds is due. It says whether it moved something.
/// After a turn that did not, the loop waits at least `pause`, unless somebody rings.
pub(super) fn serve(
    c: &Cluster,
    name: &str,
    kinds: &'static [&'static str],
    pause: Duration,
    mut work: impl FnMut() -> Outcome<bool>,
) {
    let (mut watch, mut rest) = (c.db.watch(kinds), Rest::default());
    while !lease::leaving() {
        let moved = match c.db.stirs(&mut watch) {
            Ok(true) => work(),
            Ok(false) => {
                rest.until(watch.again());
                continue;
            }
            Err(code) => Err(code),
        };
        match moved {
            Ok(true) => continue,
            Ok(false) => {}
            Err(code) => eprintln!("{name}: {code}"),
        }
        watch.pause(pause);
        rest.until(watch.again());
    }
}

/// The work that every Control shares with the others.
pub(super) fn start(c: Arc<Cluster>) -> Outcome<()> {
    if c.cfg["recovery_only"] == true {
        return Ok(());
    }
    webhook::start(c.clone())?;
    delegation::start(c.clone());
    let gc = c.clone();
    thread::spawn(move || {
        serve(
            &gc,
            "object gc",
            &["object", "object.gc"],
            Duration::from_secs(5),
            || gc.collect().map(|()| false),
        );
    });
    let a = c.clone();
    thread::spawn(move || {
        serve(
            &a,
            "archive",
            &["archive"],
            Duration::from_millis(300),
            || archive::poll(&a),
        );
    });
    if c.cfg["managed_release"] == true {
        let evidence = c.clone();
        thread::spawn(move || {
            serve(
                &evidence,
                "evidence",
                &["release_evidence", "release_use"],
                Duration::from_millis(300),
                || release::settle(&evidence),
            );
        });
        thread::spawn(move || {
            loop {
                if let Err(e) = c.warm() {
                    eprintln!("refresh: {e}")
                }
                thread::sleep(Duration::from_secs(3));
            }
        });
    }
    Ok(())
}

/// The events one subscriber has not read yet. It reads when somebody rings.
pub(super) struct Reader(Mutex<Watch>);
impl Reader {
    pub fn new(c: &Cluster) -> Self {
        Self(Mutex::new(c.db.watch(&["event"])))
    }
    fn watch(&self) -> std::sync::MutexGuard<'_, Watch> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub fn rang(&self) -> bool {
        self.watch().rang()
    }
    /// The last page was not the last one.
    pub fn more(&self) {
        self.watch().more();
    }
}

/// Ends every sleep, because something outside of the store changed.
pub(super) fn wake() {
    stir();
}
