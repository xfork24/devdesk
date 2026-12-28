//! Calls from outside: how many there were, how long they took, and which ones were refused. A
//! refusal leaves who called, what for, and why. Whoever repeats a refused call only raises the
//! number in one row, so that nobody can fill the store with his mistakes.
use super::*;
use axum::http::HeaderMap;
use std::{
    collections::{BTreeSet, btree_map::Entry},
    sync::{MutexGuard, OnceLock},
    time::Instant,
};

/// One row counts what one caller does wrong in one way during this time.
const WINDOW_MS: u64 = 3_600_000;
/// Safeguards. What goes beyond them is counted without the name of the caller. A stranger can
/// invent as many tokens as he likes.
const STRANGERS: usize = 32;
const ROWS: usize = 1_000;
/// How soon a new row is written, and how often its number afterwards.
pub(super) const SOON: Duration = Duration::from_secs(5);
const LATER: Duration = Duration::from_secs(30);
/// How long refusals, and alerts that are over, are kept.
const KEPT_MS: u64 = 90 * 86_400_000;

/// What this process has not written yet.
#[derive(Default)]
pub(super) struct Book {
    window: u64,
    /// All rows of this window, and the callers in it whom nobody knows.
    known: BTreeSet<String>,
    strangers: BTreeSet<String>,
    open: BTreeMap<String, Value>,
    /// Whether one of the open rows was never written.
    fresh: bool,
    written: Option<Instant>,
    cleared: Option<Instant>,
}

/// Every name that can be called. Another one is a text from outside.
fn name(method: &str) -> &'static str {
    static NAMES: OnceLock<BTreeSet<&'static str>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let places = [
            "rpc",
            "release",
            "transaction",
            "transactions.schema",
            "upload.chunk",
            "file",
            "events",
            "feed",
        ];
        let methods = devdesk_core::rpc_contracts::cluster_methods();
        methods.iter().map(String::as_str).chain(places).collect()
    });
    names.get(method).copied().unwrap_or("unknown")
}

/// The code without what explains it.
fn reason(said: &str) -> &str {
    let (code, _) = journal::parts(said);
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    if !code.is_empty() && code.len() <= 64 && code.bytes().all(plain) {
        code
    } else {
        "other"
    }
}

/// Whether the caller was refused. Otherwise the platform could not answer now, and the same call
/// may succeed.
fn refused(code: &str) -> bool {
    kernel::failure::repeat(code).is_none()
        && !matches!(
            code,
            "request_failed"
                | "release_error"
                | "schema_error"
                | "service_unavailable"
                | "stopping"
        )
}

/// Carries out one call and keeps what became of it.
pub(super) fn call<T>(
    c: &Cluster,
    h: &HeaderMap,
    method: &str,
    request: Option<&str>,
    work: impl FnOnce() -> Outcome<T>,
) -> Outcome<T> {
    let _about = c.about(request);
    let (began, method) = (Instant::now(), name(method));
    let done = work();
    let outcome = match &done {
        Ok(_) => "ok",
        Err(said) if refused(reason(said)) => "refused",
        Err(_) => "unavailable",
    };
    let names = ("devdesk_calls_total", "devdesk_call_seconds");
    metrics::attempt(names, &[("method", method)], outcome, began);
    if let Err(said) = &done {
        let why = reason(said);
        metrics::add("devdesk_refused_calls_total", &[("reason", why)], 1.0);
        if outcome == "refused" {
            c.book()
                .note(&Who::of(c, h), method, why, admission::clock());
        }
    }
    done
}

/// Who calls, before anything of what is sent is read. Only a refusal is a call of its own here.
/// `place`: what is known by then about the purpose.
pub(super) fn known(c: &Cluster, h: &HeaderMap, place: &str, heavy: bool) -> Outcome<Value> {
    let found = api::bearer(h).and_then(|token| c.caller(token));
    let found = found.and_then(|actor| {
        if heavy {
            // Somebody who lost his rights sends nothing large either.
            c.viewed(&actor, |_| Ok(()))?;
        }
        Ok(actor)
    });
    found.or_else(|code| call(c, h, place, None, || Err(code)))
}

/// Who called: a principal, the digest of a token nobody knows, or nobody.
struct Who {
    actor: String,
    role: Value,
    stranger: bool,
}
impl Who {
    fn of(c: &Cluster, h: &HeaderMap) -> Self {
        let Ok(token) = api::bearer(h) else {
            return Self {
                actor: "nobody".into(),
                role: Value::Null,
                stranger: false,
            };
        };
        match c.credential(token) {
            Some(actor) => Self {
                actor: actor["principal"].as_str().unwrap_or_default().to_owned(),
                role: actor["role"].clone(),
                stranger: false,
            },
            None => Self {
                actor: format!("token:{}", kernel::policy::fingerprint(token)),
                role: Value::Null,
                stranger: true,
            },
        }
    }
}

impl Book {
    fn note(&mut self, who: &Who, method: &'static str, reason: &str, now: u64) {
        let window = now / WINDOW_MS;
        if window != self.window {
            // Rows that are still open belong to their own window and are written as they are.
            self.window = window;
            self.known = BTreeSet::new();
            self.strangers = BTreeSet::new();
        }
        let named = |actor: &str| hash(&("refused/v1", window, actor, &who.role, method, reason));
        let mut actor = who.actor.as_str();
        let mut key = named(actor);
        let crowd =
            who.stranger && !self.strangers.contains(actor) && self.strangers.len() >= STRANGERS;
        if crowd || !self.known.contains(&key) && self.known.len() >= ROWS {
            actor = "others";
            key = named(actor);
        } else if who.stranger {
            self.strangers.insert(actor.to_owned());
        }
        if self.known.insert(key.clone()) {
            self.fresh = true;
        }
        match self.open.entry(key) {
            Entry::Occupied(mut row) => {
                let row = row.get_mut();
                row["count"] = json!(row["count"].as_u64().unwrap_or(0) + 1);
                row["last_at"] = json!(now);
            }
            Entry::Vacant(place) => {
                place.insert(
                    json!({"at":now,"last_at":now,"kind":"refused","action":method,
                    "actor":actor,"role":who.role,"reason":reason,"count":1}),
                );
            }
        }
    }
    /// Whether something has to be written now.
    fn due(&self) -> bool {
        let waited = self.written.is_none_or(|at| at.elapsed() >= LATER);
        !self.open.is_empty() && (self.fresh || waited || lease::leaving())
    }
    fn give_back(&mut self, rows: BTreeMap<String, Value>) {
        for (key, row) in rows {
            match self.open.entry(key) {
                Entry::Vacant(place) => {
                    place.insert(row);
                }
                Entry::Occupied(mut later) => {
                    let later = later.get_mut();
                    let n = |row: &Value| row["count"].as_u64().unwrap_or(0);
                    later["count"] = json!(n(later) + n(&row));
                    later["at"] = row["at"].clone();
                }
            }
        }
    }
}

impl Cluster {
    fn book(&self) -> MutexGuard<'_, Book> {
        self.refusals.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Writes what was counted since the last time.
pub(super) fn write(c: &Cluster) -> Outcome<()> {
    let (rows, clear) = {
        let mut book = c.book();
        if !book.due() {
            return Ok(());
        }
        let hour = Duration::from_millis(WINDOW_MS);
        let clear = book.cleared.is_none_or(|at| at.elapsed() >= hour);
        book.fresh = false;
        book.written = Some(Instant::now());
        if clear {
            book.cleared = book.written;
        }
        (std::mem::take(&mut book.open), clear)
    };
    let done = c.db.shared(|t| {
        t.refused(&rows)?;
        if clear {
            t.forget_notes(t.now.saturating_sub(KEPT_MS))?;
        }
        Ok(())
    });
    if done.is_err() {
        // They may have been written although the answer was lost. Then they count twice, which
        // is better than not at all.
        c.book().give_back(rows);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(actor: &str, stranger: bool) -> Who {
        Who {
            actor: actor.into(),
            role: Value::Null,
            stranger,
        }
    }
    const GET: &str = "service.get";

    #[test]
    fn a_repeated_refusal_is_one_row_with_a_number() {
        let mut book = Book::default();
        for n in 0..1_000 {
            book.note(&who("clerk", false), GET, "denied", 1_000 + n);
        }
        book.note(&who("clerk", false), GET, "stale", 5_000);
        assert_eq!(book.open.len(), 2);
        let row = book.open.values().find(|row| row["reason"] == "denied");
        let row = row.unwrap();
        assert_eq!((&row["count"], &row["at"]), (&json!(1_000), &json!(1_000)));
        assert_eq!(
            (&row["last_at"], &row["actor"]),
            (&json!(1_999), &json!("clerk"))
        );
        // The next hour has rows of its own.
        book.note(&who("clerk", false), GET, "denied", WINDOW_MS);
        assert_eq!(book.open.len(), 3);
    }

    #[test]
    fn invented_tokens_share_a_row_once_there_are_many() {
        let mut book = Book::default();
        for n in 0..10_000 {
            book.note(&who(&format!("token:{n}"), true), GET, "denied", 1);
        }
        assert_eq!(book.open.len(), STRANGERS + 1);
        let others = book.open.values().find(|row| row["actor"] == "others");
        assert_eq!(others.unwrap()["count"], 10_000 - STRANGERS);
        // They do not cover up who is known.
        book.note(&who("clerk", false), GET, "denied", 2);
        assert!(book.open.values().any(|row| row["actor"] == "clerk"));
        for n in 0..5_000 {
            book.note(&who(&format!("clerk {n}"), false), GET, "denied", 3);
        }
        assert!(book.open.len() <= ROWS + 1);
    }

    #[test]
    fn what_could_not_be_written_is_added_to_what_came_later() {
        let mut book = Book::default();
        book.note(&who("clerk", false), GET, "denied", 1_000);
        let rows = std::mem::take(&mut book.open);
        book.note(&who("clerk", false), GET, "denied", 2_000);
        book.give_back(rows);
        let row = book.open.values().next().unwrap();
        let seen = (&row["count"], &row["at"], &row["last_at"]);
        assert_eq!(seen, (&json!(2), &json!(1_000), &json!(2_000)));
    }

    #[test]
    fn a_text_from_outside_becomes_neither_a_method_nor_a_reason() {
        assert_eq!(name("service.submit"), "service.submit");
        assert_eq!(name("service.policy.update"), "service.policy.update");
        assert_eq!(name("<script>"), "unknown");
        assert_eq!(
            reason("invalid_tool_parameters: 张三 不接受参数"),
            "invalid_tool_parameters"
        );
        assert_eq!(reason("Some text of a person"), "other");
        assert!(refused("denied") && refused("stale") && refused("invalid_page"));
        assert!(!refused("runtime_storage") && !refused("service_unavailable"));
    }
}
