//! What can be said about the database of a deployment file before anybody connects to it.
use super::{Outcome, Value, address::Address, durability::Guard};

/// Whether the address can be used, and whether data would leave this machine readable although
/// nobody said that it may.
pub fn exposed(database: &str) -> Outcome<bool> {
    Ok(Address::parse(database)?.exposed())
}
/// Whether the file with the authority of the server can be used.
pub fn authority(database: &str) -> Outcome<()> {
    Address::parse(database)?.tls().map(drop)
}
pub fn durable(durability: &Value) -> Outcome<()> {
    Guard::parse(durability).map(drop)
}
