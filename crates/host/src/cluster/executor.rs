//! The role `agent`: takes the waiting turns of one agent principal and carries them out. It has no
//! database and no object store, only the public interface of Control and a token of its own. The
//! model of a turn runs in a container without network and is reached through the gateway here.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Condvar, Mutex},
    time::Instant,
};
mod answer;
mod brief;
pub(super) mod config;
mod control;
mod gateway;
mod turn;
use config::{Config, Model, Protocol};
use control::{Control, Refusal};

/// Counts what has happened in the service, as far as this process has heard of it.
#[derive(Default)]
struct Bell {
    count: Mutex<u64>,
    changed: Condvar,
}
impl Bell {
    fn count(&self) -> u64 {
        *self.count.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn ring(&self) {
        *self.count.lock().unwrap_or_else(|p| p.into_inner()) += 1;
        self.changed.notify_all();
    }
    /// Until it rings after `seen`, or for the given time.
    fn wait(&self, seen: u64, limit: Duration) {
        let count = self.count.lock().unwrap_or_else(|p| p.into_inner());
        let _ = self
            .changed
            .wait_timeout_while(count, limit, |count| *count == seen);
    }
}

/// What all turns of this process share.
struct Desk {
    cfg: Arc<Config>,
    control: Control,
    bell: Bell,
    /// Requests whose claim was refused, and when to try again.
    refused: Mutex<BTreeMap<String, (u32, Instant)>>,
}
impl Desk {
    /// Somebody else was faster, or the deployment does not allow the turn at the moment.
    fn not_now(&self, request: &str, refusal: &Refusal) {
        let mut rows = self.refused.lock().unwrap_or_else(|p| p.into_inner());
        let times = rows.get(request).map_or(0, |(times, _)| *times).min(6);
        let pause = Duration::from_secs(1 << times);
        rows.insert(request.to_owned(), (times + 1, Instant::now() + pause));
        metrics::add("devdesk_claims_total", &[("outcome", "refused")], 1.0);
        journal::write(Info, "agent.not_claimed", json!({"code":refusal.code}));
    }

    /// Which of the listed rounds may be tried now, and when to look again for the others.
    fn ready(&self, items: &[Value], partial: bool) -> (Vec<Value>, Option<Duration>) {
        let now = Instant::now();
        let mut rows = self.refused.lock().unwrap_or_else(|p| p.into_inner());
        let listed: BTreeSet<_> = items
            .iter()
            .filter_map(|item| item["request_id"].as_str())
            .collect();
        // A missing request may be on another page. Keep its backoff
        // through one more maximum retry interval, even on a busy queue.
        rows.retain(|request, (_, at)| {
            listed.contains(request.as_str())
                || (partial && now.saturating_duration_since(*at) < Duration::from_secs(64))
        });
        let held = |item: &&Value| {
            let row = item["request_id"].as_str().and_then(|id| rows.get(id));
            row.is_some_and(|(_, at)| *at > now)
        };
        let soonest = rows
            .values()
            .map(|(_, at)| at.saturating_duration_since(now));
        (
            items.iter().filter(|item| !held(item)).cloned().collect(),
            soonest.filter(|wait| !wait.is_zero()).min(),
        )
    }
}

/// Rings whenever something changes in the service. A connection that is waiting costs nobody
/// anything, so there is no need to ask again and again.
fn listen(desk: &Desk, mut cursor: i64) {
    while !lease::leaving() {
        match desk.control.ring(cursor, 25) {
            Ok(next) if next != cursor => {
                cursor = next;
                desk.bell.ring();
            }
            Ok(_) => (),
            Err(refusal) => {
                unheard(&refusal);
                // What happened meanwhile is unknown.
                desk.bell.ring();
                // The position is from before a new generation, or its events are archived.
                if refusal.code == "resync_required"
                    && let Ok((_, _, now)) = Scan::default().look(desk)
                {
                    cursor = now;
                    continue;
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    }
}

fn unheard(refusal: &Refusal) {
    let why = json!({"code":refusal.code});
    journal::write(Warn, "control.refused", why);
}

/// The next page is examined as soon as a slot is available. In
/// particular a full first page of local refusals cannot hide later work.
/// The earliest timer across all pages only matters at the end of a pass.
#[derive(Default)]
struct Scan {
    after: Value,
    wake: Option<Instant>,
}

impl Scan {
    fn accept(&mut self, desk: &Desk, answer: Value) -> (Vec<Value>, Option<Duration>, i64) {
        let now = Instant::now();
        let partial = !self.after.is_null() || !answer["after"].is_null();
        self.after = answer["after"].clone();
        let (items, again) = desk.ready(
            answer["items"].as_array().map_or(&[], Vec::as_slice),
            partial,
        );
        let next = answer["next_at"]
            .as_u64()
            .zip(answer["at"].as_u64())
            .and_then(|(next, at)| {
                now.checked_add(Duration::from_millis(
                    next.saturating_sub(at).saturating_add(50),
                ))
            });
        self.wake = [self.wake, next, again.map(|d| now + d)]
            .into_iter()
            .flatten()
            .min();
        let wait = if self.after.is_null() {
            self.wake.take().map(|at| at.saturating_duration_since(now))
        } else {
            Some(Duration::ZERO)
        };
        (items, wait, answer["feed_cursor"].as_i64().unwrap_or(0))
    }

    fn look(&mut self, desk: &Desk) -> Result<(Vec<Value>, Option<Duration>, i64), Refusal> {
        let until = Instant::now() + Duration::from_secs(10);
        let query = json!({"limit":200,"paged":true,"after":self.after});
        let answer = desk.control.call("waiting", &query, until)?;
        Ok(self.accept(desk, answer))
    }
}

/// Takes turns until the process is asked to stop, and then waits for those that are under way.
fn work(desk: Arc<Desk>) -> Outcome<()> {
    let busy: Arc<Mutex<BTreeSet<String>>> = Default::default();
    let mut listening = false;
    let mut scan = Scan::default();
    while !lease::leaving() {
        let seen = desk.bell.count();
        let mut pause = Duration::from_secs(60);
        let taken = busy.lock().unwrap_or_else(|p| p.into_inner()).len();
        // Without room there is nothing to look for. The end of a turn rings.
        let found = (taken < desk.cfg.parallel_turns).then(|| scan.look(&desk));
        match found {
            None => (),
            Some(Err(refusal)) => {
                unheard(&refusal);
                pause = Duration::from_secs(5);
            }
            Some(Ok((items, next, cursor))) => {
                if !listening {
                    listening = true;
                    let desk = desk.clone();
                    std::thread::spawn(move || listen(&desk, cursor));
                }
                pause = pause.min(next.unwrap_or(pause));
                for item in items {
                    begin(&desk, &busy, item);
                }
            }
        }
        // The end of the process does not ring.
        let until = Instant::now() + pause;
        while !lease::leaving() && desk.bell.count() == seen && Instant::now() < until {
            desk.bell.wait(seen, Duration::from_millis(500));
        }
    }
    while !busy.lock().unwrap_or_else(|p| p.into_inner()).is_empty() {
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

fn begin(desk: &Arc<Desk>, busy: &Arc<Mutex<BTreeSet<String>>>, item: Value) {
    let Some(request) = item["request_id"].as_str().map(str::to_owned) else {
        return;
    };
    let mut rows = busy.lock().unwrap_or_else(|p| p.into_inner());
    if rows.len() >= desk.cfg.parallel_turns || !rows.insert(request.clone()) {
        return;
    }
    let (desk, busy) = (desk.clone(), busy.clone());
    metrics::level("devdesk_agent_turns_running", &[], 1.0);
    std::thread::spawn(move || {
        let _about = desk.cfg.about(&request);
        let end =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| turn::run(&desk, &item)));
        if end.is_err() {
            turn::ended("panicked");
            journal::failed(Error, "agent.turn_failed", "panicked", json!({}));
        }
        metrics::level("devdesk_agent_turns_running", &[], -1.0);
        busy.lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&request);
        // There is room for the next one.
        desk.bell.ring();
    });
}

/// What is missing before this node can take a turn. Asks no model, and changes nothing.
fn check(desk: &Desk) -> Outcome<()> {
    config::machine(&desk.cfg)?;
    println!("container: ok");
    let (items, ..) = Scan::default()
        .look(desk)
        .map_err(|refusal| format!("control: {refusal}"))?;
    println!("control: ok, {} waiting", items.len());
    for (name, model) in &desk.cfg.models {
        model
            .reachable()
            .map_err(|error| format!("model {name}: {error}"))?;
        println!("model {name}: reachable, nothing was sent");
    }
    Ok(())
}

pub(super) fn metrics() -> Outcome<Option<scrape::Place>> {
    let path = std::env::var("DEVDESK_CLUSTER_CONFIG").map_err(|_| "missing_config")?;
    Ok(config::read(&path)?.metrics)
}
pub(super) fn run(args: &[String]) -> Outcome<()> {
    let path = std::env::var("DEVDESK_CLUSTER_CONFIG").map_err(|_| "missing_config")?;
    let cfg = Arc::new(config::read(&path)?);
    journal::begin("agent", &cfg.node.clone().unwrap_or_else(machine));
    metrics::level("devdesk_places", &[], cfg.parallel_turns as f64);
    let desk = Arc::new(Desk {
        control: Control::new(cfg.clone())?,
        cfg,
        bell: Bell::default(),
        refused: Default::default(),
    });
    if args.iter().any(|arg| arg == "--check") {
        return check(&desk);
    }
    config::machine(&desk.cfg)?;
    // Containers of a process that was killed end by themselves, but not at once.
    devdesk_adapters::harness::turn::sweep();
    startup::tell("READY=1");
    let _about = journal::about(&desk.cfg.title(), None);
    journal::write(Info, "agent.ready", json!({}));
    work(desk)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desk() -> Desk {
        let cfg: Config = serde_json::from_value(json!({"controls":["http://127.0.0.1:1"],
            "token":"t","project_id":"p","service":"s","version":1,"image":"i","models":{}}))
        .unwrap();
        let cfg = Arc::new(cfg);
        Desk {
            control: Control::new(cfg.clone()).unwrap(),
            cfg,
            bell: Bell::default(),
            refused: Default::default(),
        }
    }

    #[test]
    fn a_refused_claim_waits_longer_each_time_and_is_forgotten_with_its_round() {
        let desk = desk();
        let items = [json!({"request_id":"one"}), json!({"request_id":"two"})];
        let refusal = Refusal {
            code: "budget_exceeded".into(),
            message: String::new(),
        };
        desk.not_now("one", &refusal);
        let (open, first) = desk.ready(&items, false);
        assert_eq!(open, [items[1].clone()]);
        desk.not_now("one", &refusal);
        assert!(desk.ready(&items, false).1 > first);
        assert!(desk.ready(&items[1..], false).1.is_none());
        assert_eq!(desk.ready(&items, false).0.len(), 2);
    }

    #[test]
    fn local_backoff_on_a_full_page_does_not_hide_the_next_round() {
        let desk = desk();
        let mut scan = Scan::default();
        let first = (0..200)
            .map(|i| json!({"request_id":i.to_string()}))
            .collect::<Vec<_>>();
        let mut refused = desk.refused.lock().unwrap();
        for i in 0..200 {
            refused.insert(i.to_string(), (1, Instant::now() + Duration::from_secs(10)));
        }
        drop(refused);
        let (items, wait, _) = scan.accept(
            &desk,
            json!({"items":first,"after":{"at":1,"id":"199"},"at":1,"next_at":5000}),
        );
        assert!(items.is_empty());
        assert_eq!(wait, Some(Duration::ZERO));
        let (items, wait, _) = scan.accept(
            &desk,
            json!({"items":[{"request_id":"tail"}],"at":2,"next_at":9000}),
        );
        assert_eq!(items, [json!({"request_id":"tail"})]);
        assert!(wait.unwrap() < Duration::from_secs(6));
        assert!(scan.after.is_null());
        assert!(desk.ready(&first, true).0.is_empty());
    }

    #[test]
    fn a_bell_that_has_rung_is_not_waited_for() {
        let bell = Bell::default();
        let seen = bell.count();
        bell.ring();
        let began = Instant::now();
        bell.wait(seen, Duration::from_secs(20));
        assert!(began.elapsed() < Duration::from_secs(5));
    }
}
