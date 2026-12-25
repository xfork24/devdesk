//! Finite resource reads and atomic optimistic commits over existing fact tables.
use crate::{connection_pool::ConnectionPool, *};
use devdesk_core::concurrency::*;
use rusqlite::{OptionalExtension, TransactionBehavior};
use std::time::{Duration, Instant};
mod schema;
use schema::*;
mod read_value;
use read_value::*;
mod read_revision;
use read_revision::*;
mod read;
pub(crate) use read::{read, read_on, replay, replay_on, sqlite_error};
mod write;
use write::*;
pub(crate) use write::{encode_column, verify_read_set};
mod commit;
pub(crate) use commit::commit;
#[cfg(test)]
mod delegation_reads;
pub(crate) mod owners;
