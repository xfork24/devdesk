//! Feature projection views are disabled because feature packs are not archived
//! offline; all tables remain directly queryable in the primary database.
use super::*;

pub(super) const LAYOUT: &str = "single-host-resource-v2-feature-projection";

pub(super) const TABLES: &[(&str, &[&str])] = &[
    ("artifacts", &["id"]),
    ("snapshots", &["id"]),
    ("sessions", &["id"]),
    ("turns", &["id"]),
    ("executions", &["id"]),
    ("conversation_events", &["id"]),
    ("interactions", &["id"]),
    ("proposals", &["id"]),
];

pub(super) fn initialize(_conn: &Connection) -> Result<()> {
    Ok(())
}

pub(super) fn mount(_conn: &Connection) -> Result<()> {
    Ok(())
}
