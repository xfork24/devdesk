//! Counters of this process, in the text format of Prometheus. Every family is listed here with what
//! it means. A label only has values that the program or the deployment names: never a request, a
//! person, a digest or a text from outside.
use std::{
    collections::BTreeMap,
    fmt::Write,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Counter,
    Gauge,
    /// How long something takes, in seconds.
    Time,
}
use Kind::{Counter, Gauge, Time};

const FAMILIES: &[(&str, Kind, &str)] = &[
    (
        "devdesk_agent_turns_running",
        Gauge,
        "Turns of agents this process carries out now",
    ),
    (
        "devdesk_agent_turns_total",
        Counter,
        "Turns of agents by how they ended",
    ),
    (
        "devdesk_agents",
        Gauge,
        "Rounds of agents by what they wait for",
    ),
    (
        "devdesk_alert_active",
        Gauge,
        "1 for every alert the service has now",
    ),
    (
        "devdesk_alert_notices",
        Gauge,
        "Messages about alerts that are not delivered yet, by state",
    ),
    (
        "devdesk_archive_oldest_seconds",
        Gauge,
        "How long the oldest finished request has waited for its archive",
    ),
    (
        "devdesk_archive_pending",
        Gauge,
        "Finished requests without an archive",
    ),
    (
        "devdesk_build_info",
        Gauge,
        "The version and the role of this process",
    ),
    ("devdesk_call_seconds", Time, "Time to answer a call"),
    (
        "devdesk_calls_total",
        Counter,
        "Calls by method and outcome",
    ),
    (
        "devdesk_claims_total",
        Counter,
        "Attempts to take a request by outcome",
    ),
    (
        "devdesk_condition",
        Gauge,
        "Requests and jobs in a condition that service.health counts",
    ),
    (
        "devdesk_database_connections",
        Gauge,
        "Connections of this process by purpose and state",
    ),
    (
        "devdesk_database_errors_total",
        Counter,
        "Refusals of the database by the class of their SQLSTATE",
    ),
    (
        "devdesk_database_transaction_seconds",
        Time,
        "Time of a transaction with the wait for a connection",
    ),
    (
        "devdesk_database_transactions_total",
        Counter,
        "Transactions by kind and outcome",
    ),
    (
        "devdesk_job_failures_total",
        Counter,
        "Failed turns of background jobs",
    ),
    (
        "devdesk_leases_expired",
        Gauge,
        "Running requests whose lease is over",
    ),
    (
        "devdesk_leases_lost_total",
        Counter,
        "Requests this process lost while it executed them",
    ),
    (
        "devdesk_ledger_exclusive_seconds",
        Time,
        "Time in exclusive ledger operations including admission",
    ),
    (
        "devdesk_ledger_exclusive_total",
        Counter,
        "Exclusive ledger operations by reason and outcome",
    ),
    (
        "devdesk_log_lines_total",
        Counter,
        "Lines of the log by level",
    ),
    (
        "devdesk_metrics_dropped_total",
        Counter,
        "Values that were given up because there are too many series",
    ),
    ("devdesk_model_call_seconds", Time, "Time of a model call"),
    (
        "devdesk_model_calls_total",
        Counter,
        "Model calls by outcome",
    ),
    (
        "devdesk_model_tokens_total",
        Counter,
        "Tokens of answered model calls",
    ),
    (
        "devdesk_node_usable",
        Gauge,
        "1 while this node can run handlers",
    ),
    (
        "devdesk_nodes",
        Gauge,
        "Runtime nodes that report, by state",
    ),
    (
        "devdesk_object_seconds",
        Time,
        "Time of an access to the object store",
    ),
    (
        "devdesk_objects_total",
        Counter,
        "Accesses to the object store by operation and outcome",
    ),
    (
        "devdesk_places",
        Gauge,
        "How many requests, or turns of agents, this process may carry out at once",
    ),
    (
        "devdesk_refused_calls_total",
        Counter,
        "Refused calls by reason",
    ),
    (
        "devdesk_request_limit",
        Gauge,
        "Limits of the service in force",
    ),
    (
        "devdesk_requests",
        Gauge,
        "Requests that have not ended, by state",
    ),
    (
        "devdesk_requests_running",
        Gauge,
        "Requests this process executes now",
    ),
    (
        "devdesk_retention_held",
        Gauge,
        "Archived requests that could not be reduced yet",
    ),
    (
        "devdesk_retention_requests",
        Gauge,
        "Requests that were reduced to their archive so far",
    ),
    ("devdesk_step_seconds", Time, "Time of a step of a request"),
    (
        "devdesk_steps_total",
        Counter,
        "Steps of requests by outcome",
    ),
    (
        "devdesk_store_up",
        Gauge,
        "1 if the store of the service answered this question",
    ),
    (
        "devdesk_target_call_seconds",
        Time,
        "Time of a call to a business target",
    ),
    (
        "devdesk_target_calls_total",
        Counter,
        "Calls to business targets by outcome",
    ),
    (
        "devdesk_webhooks",
        Gauge,
        "Events that a webhook has not taken yet, by state",
    ),
    (
        "process_resident_memory_bytes",
        Gauge,
        "Resident memory of this process",
    ),
    (
        "process_start_time_seconds",
        Gauge,
        "When this process started",
    ),
];
/// Upper ends of the classes of a duration.
const SECONDS: [f64; 12] = [
    0.005, 0.02, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 15.0, 60.0, 300.0,
];
/// A safeguard. All families together have a few hundred.
const SERIES: usize = 10_000;

type Labels = Vec<(&'static str, String)>;
#[derive(Clone, Default)]
struct Series {
    /// The counter, the value, or the sum of the seconds.
    value: f64,
    /// Of a duration: how many there were, and how many in each class.
    times: Option<(u64, [u64; SECONDS.len()])>,
}
type Registry = BTreeMap<(&'static str, Labels), Series>;
static KNOWN: Mutex<Registry> = Mutex::new(BTreeMap::new());

fn known() -> MutexGuard<'static, Registry> {
    KNOWN.lock().unwrap_or_else(|p| p.into_inner())
}
fn kind(name: &str) -> Option<Kind> {
    let found = FAMILIES.iter().find(|(known, ..)| *known == name);
    found.map(|(_, kind, _)| *kind)
}
fn labels(given: &[(&'static str, &str)]) -> Labels {
    let mut all: Labels = given.iter().map(|(k, v)| (*k, (*v).to_owned())).collect();
    all.sort();
    all
}
fn change(name: &'static str, given: &[(&'static str, &str)], by: impl FnOnce(&mut Series)) {
    let key = (name, labels(given));
    let mut known = known();
    if known.len() >= SERIES && !known.contains_key(&key) {
        let dropped = ("devdesk_metrics_dropped_total", vec![]);
        known.entry(dropped).or_default().value += 1.0;
        return;
    }
    by(known.entry(key).or_default());
}

/// Counts something.
pub fn add(name: &'static str, given: &[(&'static str, &str)], by: f64) {
    debug_assert!(kind(name) == Some(Counter), "{name} is not listed");
    change(name, given, |series| series.value += by);
}
/// Changes how many there are of something in this process now.
pub fn level(name: &'static str, given: &[(&'static str, &str)], by: f64) {
    debug_assert!(kind(name) == Some(Gauge), "{name} is not listed");
    change(name, given, |series| series.value += by);
}
/// Notes how long something took.
pub fn took(name: &'static str, given: &[(&'static str, &str)], time: Duration) {
    debug_assert!(kind(name) == Some(Time), "{name} is not listed");
    let seconds = time.as_secs_f64();
    change(name, given, |series| {
        series.value += seconds;
        let (count, classes) = series.times.get_or_insert_default();
        *count += 1;
        for (class, end) in classes.iter_mut().zip(SECONDS) {
            *class += u64::from(seconds <= end);
        }
    });
}

/// Values that are looked up at the moment somebody asks.
#[derive(Default)]
pub struct Sample(Registry);
impl Sample {
    pub fn set(&mut self, name: &'static str, given: &[(&'static str, &str)], value: f64) {
        debug_assert!(kind(name) == Some(Gauge), "{name} is not listed");
        let series = Series { value, times: None };
        self.0.insert((name, labels(given)), series);
    }
    /// Adds to a value of this sample, for what several parts of the process share.
    pub fn sum(&mut self, name: &'static str, given: &[(&'static str, &str)], value: f64) {
        debug_assert!(kind(name) == Some(Gauge), "{name} is not listed");
        self.0.entry((name, labels(given))).or_default().value += value;
    }
    /// What every process has.
    pub fn process(role: &str) -> Self {
        let mut new = Self::default();
        let version = env!("CARGO_PKG_VERSION");
        new.set(
            "devdesk_build_info",
            &[("role", role), ("version", version)],
            1.0,
        );
        new.set("process_start_time_seconds", &[], started());
        if let Some(bytes) = resident() {
            new.set("process_resident_memory_bytes", &[], bytes as f64);
        }
        new
    }
    /// Everything there is to tell.
    pub fn render(mut self) -> String {
        self.0
            .extend(known().iter().map(|(k, v)| (k.clone(), v.clone())));
        let mut text = String::new();
        let mut last = "";
        for ((name, labels), series) in &self.0 {
            if *name != last {
                last = name;
                head(&mut text, name);
            }
            line(&mut text, name, labels, series);
        }
        text
    }
}

fn head(text: &mut String, name: &str) {
    let Some((_, kind, help)) = FAMILIES.iter().find(|(known, ..)| *known == name) else {
        return;
    };
    let kind = match kind {
        Counter => "counter",
        Gauge => "gauge",
        Time => "histogram",
    };
    let _ = writeln!(text, "# HELP {name} {help}\n# TYPE {name} {kind}");
}

fn line(text: &mut String, name: &str, labels: &Labels, series: &Series) {
    let row = |suffix: &str, more: Option<&str>, value: f64| {
        let escaped = |v: &str| {
            v.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
        };
        let known = labels
            .iter()
            .map(|(k, v)| format!("{k}=\"{}\"", escaped(v)));
        let more = more.map(|end| format!("le=\"{end}\""));
        let all: Vec<_> = known.chain(more).collect();
        let shown = if all.is_empty() {
            String::new()
        } else {
            format!("{{{}}}", all.join(","))
        };
        format!("{name}{suffix}{shown} {value}\n")
    };
    let Some((count, classes)) = &series.times else {
        text.push_str(&row("", None, series.value));
        return;
    };
    for (class, end) in classes.iter().zip(SECONDS) {
        text.push_str(&row("_bucket", Some(&end.to_string()), *class as f64));
    }
    text.push_str(&row("_bucket", Some("+Inf"), *count as f64));
    text.push_str(&row("_sum", None, series.value));
    text.push_str(&row("_count", None, *count as f64));
}

/// The first call decides, so a process makes it when it starts.
pub fn started() -> f64 {
    static START: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *START.get_or_init(|| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        now.unwrap_or_default().as_secs_f64()
    })
}

#[cfg(target_os = "linux")]
fn resident() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = text.lines().find(|line| line.starts_with("VmRSS:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}
#[cfg(target_os = "macos")]
fn resident() -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::zeroed();
    let size = size_of::<libc::proc_taskinfo>() as i32;
    // SAFETY: the kernel writes at most `size` bytes into the structure made for this question.
    let written = unsafe {
        let own = libc::getpid();
        libc::proc_pidinfo(
            own,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    // SAFETY: all of it is written, and every pattern of bits is a value of its numbers.
    (written == size).then(|| unsafe { info.assume_init() }.pti_resident_size)
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn resident() -> Option<u64> {
    None
}

/// Counts an attempt and how long it took, under one set of labels and its outcome.
pub fn attempt(
    names: (&'static str, &'static str),
    given: &[(&'static str, &str)],
    outcome: &str,
    since: Instant,
) {
    let mut all = given.to_vec();
    all.push(("outcome", outcome));
    add(names.0, &all, 1.0);
    took(names.1, given, since.elapsed());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_family_is_listed_once_and_in_order() {
        assert!(FAMILIES.windows(2).all(|pair| pair[0].0 < pair[1].0));
        for (name, kind, help) in FAMILIES {
            assert!(!help.is_empty() && !help.contains('\n'), "{name}");
            assert_eq!(name.ends_with("_total"), *kind == Counter, "{name}");
        }
    }

    #[test]
    fn a_scrape_is_the_text_that_prometheus_reads() {
        let mut sample = Sample::process("control");
        sample.set(
            "devdesk_requests",
            &[("state", "queued"), ("service", "a\"b")],
            3.0,
        );
        sample.sum("devdesk_database_connections", &[("state", "lent")], 1.0);
        sample.sum("devdesk_database_connections", &[("state", "lent")], 2.0);
        for time in [3, 700] {
            took(
                "devdesk_call_seconds",
                &[("method", "test")],
                Duration::from_millis(time),
            );
        }
        let text = sample.render();
        for line in [
            "# TYPE devdesk_requests gauge",
            "devdesk_requests{service=\"a\\\"b\",state=\"queued\"} 3",
            "devdesk_database_connections{state=\"lent\"} 3",
            "# TYPE devdesk_call_seconds histogram",
            "devdesk_call_seconds_bucket{method=\"test\",le=\"0.005\"} 1",
            "devdesk_call_seconds_bucket{method=\"test\",le=\"1\"} 2",
            "devdesk_call_seconds_bucket{method=\"test\",le=\"+Inf\"} 2",
            "devdesk_call_seconds_sum{method=\"test\"} 0.703",
            "devdesk_call_seconds_count{method=\"test\"} 2",
        ] {
            assert!(text.lines().any(|l| l == line), "{line} is not in\n{text}");
        }
        assert!(resident().is_none_or(|bytes| bytes > 1 << 20));
        assert!(
            text.lines()
                .all(|l| l.starts_with('#') || l.split(' ').count() == 2)
        );
    }
}
