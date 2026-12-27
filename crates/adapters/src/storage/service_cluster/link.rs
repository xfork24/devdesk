//! One connection with the statements it has prepared, so that a query costs one round trip.
use postgres::{Client, Error, Row, Statement, Transaction, types::ToSql};
use std::collections::HashMap;

type Params<'p> = &'p [&'p (dyn ToSql + Sync)];
type Prepared = HashMap<String, Statement>;

pub(super) struct Session {
    client: Client,
    prepared: Prepared,
}
impl Session {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            prepared: Prepared::new(),
        }
    }
    pub fn is_closed(&self) -> bool {
        self.client.is_closed()
    }
    /// For statements that run once.
    pub fn client(&mut self) -> &mut Client {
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
        let mut open = self.client.build_transaction();
        if look {
            // Not read-only: that is how the durability check tells a server that takes no writes.
            open = open.isolation_level(postgres::IsolationLevel::RepeatableRead);
        }
        Ok(Link {
            db: open.start()?,
            prepared: &mut self.prepared,
        })
    }
}

/// An open transaction, or a savepoint inside one.
pub(super) struct Link<'a> {
    pub db: Transaction<'a>,
    prepared: &'a mut Prepared,
}
impl Link<'_> {
    pub fn nested(&mut self) -> Result<Link<'_>, Error> {
        Ok(Link {
            db: self.db.transaction()?,
            prepared: self.prepared,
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
