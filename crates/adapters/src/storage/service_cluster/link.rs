//! One connection with the statements it has prepared, so that a query costs one round trip.
use super::line::Patience;
use postgres::{Client, Error, Row, Statement, Transaction, types::ToSql};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

type Params<'p> = &'p [&'p (dyn ToSql + Sync)];
type Prepared = HashMap<String, Statement>;

pub(super) struct Session {
    client: Client,
    prepared: Prepared,
    patience: Patience,
    silent: Duration,
    /// When it was opened or last given back.
    pub used: Instant,
    pub backend: i32,
    /// The timeline of the server when the connection was opened.
    pub timeline: u32,
    /// The server is not the one to talk to any more.
    pub unfit: bool,
}
impl Session {
    /// `silent`: how long to wait without hearing anything, see `line.rs`.
    pub fn new(
        client: Client,
        patience: Patience,
        silent: Duration,
        backend: i32,
        timeline: u32,
    ) -> Self {
        patience.set(Some(silent));
        Self {
            client,
            prepared: Prepared::new(),
            patience,
            silent,
            used: Instant::now(),
            backend,
            timeline,
            unfit: false,
        }
    }
    /// It was given up although nobody said that it is closed.
    pub fn silent(&self) -> bool {
        self.patience.ended()
    }
    pub fn is_closed(&self) -> bool {
        self.unfit || self.client.is_closed()
    }
    /// For statements that run once.
    pub fn client(&mut self) -> &mut Client {
        self.patience.set(Some(self.silent));
        &mut self.client
    }
    /// One query without a transaction around it.
    pub fn look(&mut self, sql: &str, params: Params) -> Result<Row, Error> {
        let statement = match self.prepared.get(sql) {
            Some(known) => known.clone(),
            None => {
                let new = self.client.prepare(sql)?;
                self.prepared.insert(sql.to_owned(), new.clone());
                new
            }
        };
        self.client.query_one(&statement, params)
    }
    pub fn begin(&mut self, look: bool) -> Result<Link<'_>, Error> {
        self.patience.set(Some(self.silent));
        let mut open = self.client.build_transaction();
        if look {
            // Not read-only: that is how the durability check tells a server that takes no writes.
            open = open.isolation_level(postgres::IsolationLevel::RepeatableRead);
        }
        Ok(Link {
            db: open.start()?,
            prepared: &mut self.prepared,
            patience: &self.patience,
        })
    }
}

/// An open transaction, or a savepoint inside one.
pub(super) struct Link<'a> {
    pub db: Transaction<'a>,
    prepared: &'a mut Prepared,
    patience: &'a Patience,
}
impl Link<'_> {
    /// The statements of this transaction may take this long. This side waits twice as long.
    pub fn allow(&mut self, limit: Duration) -> Result<(), Error> {
        self.patience.set(Some(limit * 2));
        let limit = limit.as_millis();
        self.db
            .batch_execute(&format!("SET LOCAL statement_timeout={limit}"))
    }
    pub fn nested(&mut self) -> Result<Link<'_>, Error> {
        Ok(Link {
            db: self.db.transaction()?,
            prepared: self.prepared,
            patience: self.patience,
        })
    }
    fn statement(&mut self, sql: &str) -> Result<Statement, Error> {
        if let Some(known) = self.prepared.get(sql) {
            return Ok(known.clone());
        }
        let new = self.db.prepare(sql)?;
        self.prepared.insert(sql.to_owned(), new.clone());
        Ok(new)
    }
    pub fn query(&mut self, sql: &str, params: Params) -> Result<Vec<Row>, Error> {
        let statement = self.statement(sql)?;
        self.db.query(&statement, params)
    }
    pub fn query_one(&mut self, sql: &str, params: Params) -> Result<Row, Error> {
        let statement = self.statement(sql)?;
        self.db.query_one(&statement, params)
    }
    pub fn query_opt(&mut self, sql: &str, params: Params) -> Result<Option<Row>, Error> {
        let statement = self.statement(sql)?;
        self.db.query_opt(&statement, params)
    }
    pub fn execute(&mut self, sql: &str, params: Params) -> Result<u64, Error> {
        let statement = self.statement(sql)?;
        self.db.execute(&statement, params)
    }
    pub fn batch_execute(&mut self, sql: &str) -> Result<(), Error> {
        self.db.batch_execute(sql)
    }
}
