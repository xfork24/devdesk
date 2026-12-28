//! What the operators see of the store: the refusals of the database in the log, and how often and
//! how long it is used.
use super::{Connections, Mode, Outcome, Store, TOO_NARROW, Tx, json, ledger::Selection};
use crate::telemetry::{
    journal::{self, Level::Warn},
    metrics,
};
use std::time::Instant;

pub(super) fn error(e: postgres::Error) -> String {
    if let Some(d) = e.as_db_error() {
        let state = d.code().code();
        journal::write(Warn, "database.error", json!({"sqlstate":state}));
        let class = state.get(..2).unwrap_or_default();
        metrics::add("devdesk_database_errors_total", &[("class", class)], 1.0);
    }
    match e.code().map(|c| c.code()) {
        Some("40001" | "40P01") => "transaction_rolled_back",
        // The value itself cannot be stored, for example a NUL character.
        Some(state) if state.starts_with("22") => "invalid_data",
        _ => "runtime_storage",
    }
    .into()
}

/// The outcome of a transaction as a label. What the action itself refuses is one of them.
fn outcome(refusal: Option<&String>) -> &str {
    const STORE: [&str; 5] = [
        "runtime_storage",
        "writer_unavailable",
        "transaction_rolled_back",
        "commit_unknown",
        "authority_closed",
    ];
    match refusal.map(String::as_str) {
        None => "ok",
        Some(TOO_NARROW) => "repeated",
        Some(code) if STORE.contains(&code) => code,
        Some(_) => "refused",
    }
}
impl Store {
    pub(super) fn transact<T>(
        &self,
        connections: &Connections,
        mode: Mode,
        named: Option<Selection>,
        action: impl FnOnce(&mut Tx<'_>) -> Outcome<T>,
    ) -> Outcome<T> {
        measured(mode, || {
            self.repeated(connections, mode, named, false, action)
        })
    }
}
pub(super) fn measured<T>(mode: Mode, perform: impl FnOnce() -> Outcome<T>) -> Outcome<T> {
    let since = Instant::now();
    let done = perform();
    let names = (
        "devdesk_database_transactions_total",
        "devdesk_database_transaction_seconds",
    );
    let ended = outcome(done.as_ref().err());
    metrics::attempt(names, &[("kind", mode.name())], ended, since);
    done
}
pub(super) fn object(put: bool, delete: bool, since: Instant, done: bool) {
    let kind = match (delete, put) {
        (true, _) => "delete",
        (_, true) => "write",
        _ => "read",
    };
    let names = ("devdesk_objects_total", "devdesk_object_seconds");
    let ended = if done { "ok" } else { "failed" };
    metrics::attempt(names, &[("operation", kind)], ended, since);
}
