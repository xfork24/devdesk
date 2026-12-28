//! The log of a production process. One event is one line on standard error: JSON for a machine, or
//! words for a person at a terminal. The names of events and fields are stable. A line never holds
//! what a request, a file or a model says, and no credential.
use super::metrics;
use serde_json::{Map, Value, json};
use std::{
    cell::RefCell,
    io::{IsTerminal, Write},
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

/// `json` or `text`. Without it a terminal gets text and everything else JSON.
const FORMAT: &str = "DEVDESK_LOG_FORMAT";
/// A message explains. It is no place for a whole answer of another system.
const LONGEST: usize = 1000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Something happened as intended.
    Info,
    /// Something failed and is tried again, or somebody should look at it.
    Warn,
    /// Work ended because of it.
    Error,
}
impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

/// The role and the node of this process.
static PLACE: OnceLock<(String, String)> = OnceLock::new();
/// Names the process in every line from now on. The first call counts.
pub fn begin(role: &str, node: &str) {
    let _ = PLACE.set((role.to_owned(), node.to_owned()));
}

#[derive(Default, Clone)]
struct About {
    service: Option<String>,
    node: Option<String>,
    request: Option<String>,
}
thread_local! {
    static ABOUT: RefCell<About> = RefCell::default();
}
/// Until this is dropped, every line of the thread names the service and the request, whoever
/// writes it.
pub struct Subject(About);
impl Drop for Subject {
    fn drop(&mut self) {
        ABOUT.with(|about| std::mem::swap(&mut *about.borrow_mut(), &mut self.0));
    }
}
pub fn about(service: &str, request: Option<&str>) -> Subject {
    working(service, None, request)
}
/// The same for a process that has a name of its own in the store of the service.
pub fn working(service: &str, node: Option<&str>, request: Option<&str>) -> Subject {
    let owned = |text: &str| text.to_owned();
    let before = ABOUT.with(|about| about.borrow().clone());
    let now = About {
        service: Some(owned(service)),
        node: node.map(owned),
        request: request.map(owned),
    };
    ABOUT.with(|about| *about.borrow_mut() = now);
    Subject(before)
}

/// `code: explanation`, or a code followed by its details, as a name and what explains it.
pub fn parts(said: &str) -> (&str, Option<&str>) {
    let end = said.find([' ', ':']).unwrap_or(said.len());
    let (code, rest) = said.split_at(end);
    let rest = rest.trim_start_matches([':', ' ']);
    (code, (!rest.is_empty()).then_some(rest))
}

/// An event with the reason `said`, which has the form of `parts`.
pub fn failed(level: Level, event: &'static str, said: &str, mut fields: Value) {
    let (code, message) = parts(said);
    fields["code"] = json!(code);
    if let Some(message) = message {
        fields["message"] = json!(message);
    }
    write(level, event, fields);
}

pub fn write(level: Level, event: &'static str, fields: Value) {
    metrics::add("devdesk_log_lines_total", &[("level", level.name())], 1.0);
    let row = row(level, event, fields);
    let mut line = if plain() {
        in_words(&row)
    } else {
        Value::Object(row).to_string()
    };
    line.push('\n');
    // One write, so that lines of several threads do not mix. Nobody can be told that it failed.
    let _ = std::io::stderr().lock().write_all(line.as_bytes());
}

fn plain() -> bool {
    static PLAIN: OnceLock<bool> = OnceLock::new();
    *PLAIN.get_or_init(|| match std::env::var(FORMAT).as_deref() {
        Ok("text") => true,
        Ok("json") => false,
        _ => std::io::stderr().is_terminal(),
    })
}

fn row(level: Level, event: &str, fields: Value) -> Map<String, Value> {
    let mut row = Map::new();
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.unwrap_or_default().as_millis() as i64;
    let time = chrono::DateTime::from_timestamp_millis(now)
        .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    row.insert("time".into(), json!(time));
    row.insert("level".into(), json!(level.name()));
    row.insert("event".into(), json!(event));
    if let Some((role, node)) = PLACE.get() {
        row.insert("role".into(), json!(role));
        row.insert("node".into(), json!(node));
    }
    let about = ABOUT.with(|about| about.borrow().clone());
    for (name, value) in [
        ("service", about.service),
        ("node", about.node),
        ("request_id", about.request),
    ] {
        if let Some(value) = value {
            row.insert(name.into(), json!(value));
        }
    }
    for (name, value) in fields.as_object().into_iter().flatten() {
        match value {
            Value::Null => (),
            Value::String(text) => {
                row.insert(name.clone(), json!(clean(text)));
            }
            other => {
                row.insert(name.clone(), other.clone());
            }
        }
    }
    row
}

/// One line, of a limited length, and without what stands between `://` and `@` in an address.
fn clean(text: &str) -> String {
    let mut kept = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        kept.push_str(before);
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '"' | '\'' | '?'))
            .unwrap_or(after.len());
        rest = match after[..end].rfind('@') {
            Some(at) => {
                kept.push_str("***");
                &after[at..]
            }
            None => after,
        };
    }
    kept.push_str(rest);
    let shown = |c: char| if c.is_control() { ' ' } else { c };
    let mut line: String = kept.chars().map(shown).take(LONGEST).collect();
    if kept.chars().nth(LONGEST).is_some() {
        line.pop();
        line.push('…');
    }
    line
}

/// `08:41:02.120 warn  archive.failed code=object_unavailable request_id=…`
fn in_words(row: &Map<String, Value>) -> String {
    let word = |name: &str| row.get(name).and_then(Value::as_str).unwrap_or_default();
    let time = word("time").get(11..23).unwrap_or_default();
    let mut line = format!("{time} {:<5} {}", word("level"), word("event"));
    for (name, value) in row {
        if ["time", "level", "event", "role", "node"].contains(&name.as_str()) {
            continue;
        }
        let shown = match value {
            Value::String(text) if !text.contains([' ', '=', '"']) => text.clone(),
            other => other.to_string(),
        };
        line.push_str(&format!(" {name}={shown}"));
    }
    line
}

/// A panic is an event like others. What it says may quote a value, so only a text that is part of
/// the program is repeated.
pub fn catch_panics() {
    std::panic::set_hook(Box::new(|panic| {
        let place = panic
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()));
        let said = panic.payload().downcast_ref::<&'static str>();
        let thread = std::thread::current().name().map(str::to_owned);
        write(
            Level::Error,
            "process.panicked",
            json!({"code":"panicked","message":said,"place":place,"thread":thread}),
        );
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_names_the_service_and_the_request_whoever_writes_it() {
        let named = |row: &Map<String, Value>| {
            let part = |name: &str| row.get(name).cloned().unwrap_or_default();
            (part("service"), part("request_id"))
        };
        let write = || row(Level::Warn, "job.failed", json!({"code":"x","job":null}));
        assert_eq!(named(&write()), (Value::Null, Value::Null));
        let service = about("t/p/s", None);
        {
            let _request = working("t/p/s", Some("runtime-1"), Some("R"));
            assert_eq!(named(&write()), (json!("t/p/s"), json!("R")));
            assert_eq!(write()["node"], "runtime-1");
            let _other = about("t/p/z", None);
            assert_eq!(named(&write()), (json!("t/p/z"), Value::Null));
        }
        assert_eq!(named(&write()), (json!("t/p/s"), Value::Null));
        drop(service);
        assert_eq!(named(&write()), (Value::Null, Value::Null));
        let row = write();
        assert_eq!(
            (&row["level"], &row["event"]),
            (&json!("warn"), &json!("job.failed"))
        );
        assert!(!row.contains_key("job"));
        let time = row["time"].as_str().unwrap();
        assert!(time.ends_with('Z') && time.len() == 24, "{time}");
    }

    #[test]
    fn a_line_stays_one_line_and_repeats_no_credential_of_an_address() {
        assert_eq!(
            clean("bind postgresql://app:pa%20ss@db.example:5432/x failed\nagain"),
            "bind postgresql://***@db.example:5432/x failed again"
        );
        assert_eq!(clean("https://a.example/x@y"), "https://a.example/x@y");
        assert_eq!(clean(&"é".repeat(5000)).chars().count(), LONGEST);
    }

    #[test]
    fn a_reason_is_a_code_and_what_explains_it() {
        for (said, code, message) in [
            ("stale", "stale", None),
            (
                "bind_failed 10.0.0.5:80: in use",
                "bind_failed",
                Some("10.0.0.5:80: in use"),
            ),
            ("invalid_config: field x", "invalid_config", Some("field x")),
        ] {
            assert_eq!(parts(said), (code, message));
        }
        let shown = in_words(&row(
            Level::Error,
            "archive.failed",
            json!({"code":"object_io","count":2,"message":"not there"}),
        ));
        assert!(shown.contains(" error archive.failed "), "{shown}");
        assert!(
            shown.contains(" code=object_io") && shown.contains(" count=2"),
            "{shown}"
        );
        assert!(shown.contains(" message=\"not there\""), "{shown}");
    }
}
