//! What only the release registry and the nodes ask of the store.
use super::{Mode, Outcome, TOO_NARROW, Tx, Value, error};

impl Tx<'_> {
    /// Every record of a kind that a scope has few of, by its key.
    pub fn all(&mut self, kind: &str) -> Outcome<Vec<(String, Value)>> {
        Ok(self
            .db
            .query(
                "SELECT key,body FROM runtime_record WHERE scope=$1 AND kind=$2 ORDER BY key",
                &[&self.scope, &kind],
            )
            .map_err(error)?
            .iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect())
    }
    /// The releases that open requests are bound to.
    pub fn bound_releases(&mut self) -> Outcome<Vec<String>> {
        Ok(self
            .db
            .query(
                "SELECT DISTINCT body->>'release_id' FROM runtime_record WHERE scope=$1
                 AND kind='request' AND body->>'status' NOT IN ('cancelled','completed','failed')
                 AND body->>'release_id' IS NOT NULL",
                &[&self.scope],
            )
            .map_err(error)?
            .iter()
            .map(|row| row.get(0))
            .collect())
    }
    /// The entries of a feed from `first` on, in their order. `None`: the feed of all positions.
    pub fn evidence(&mut self, position: Option<&str>, first: i64) -> Outcome<Vec<Value>> {
        let rows = match position {
            None => self.db.query(
                "SELECT body FROM runtime_record WHERE scope=$1 AND kind='release_evidence'
                 AND (body->>'pos')::bigint BETWEEN $2 AND $2::bigint+64
                 ORDER BY (body->>'pos')::bigint",
                &[&self.scope, &first],
            ),
            Some(position) => self.db.query(
                "SELECT body FROM runtime_record WHERE scope=$1 AND kind='release_evidence'
                 AND body->>'position'=$3 AND (body->>'position_pos')::bigint BETWEEN $2 AND $2::bigint+64
                 ORDER BY (body->>'position_pos')::bigint",
                &[&self.scope, &first, &position],
            ),
        };
        let rows = rows.map_err(error)?;
        Ok(rows.iter().map(|row| row.get(0)).collect())
    }
    /// The oldest records of a kind that are due, with their keys.
    pub fn pending(&mut self, kind: &str) -> Outcome<Vec<(String, Value)>> {
        Ok(self
            .db
            .query(
                "SELECT key,body FROM runtime_record WHERE scope=$1 AND kind=$2 AND due IS NOT NULL
                 ORDER BY due,key LIMIT 256",
                &[&self.scope, &kind],
            )
            .map_err(error)?
            .iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect())
    }
    /// Writes the records of `pending` back. They are done.
    pub fn settle(&mut self, kind: &str, rows: &[(String, Value)]) -> Outcome<()> {
        if self.mode == Mode::Look {
            return Err(TOO_NARROW.into());
        }
        let keys: Vec<_> = rows.iter().map(|(key, _)| key).collect();
        let bodies: Vec<_> = rows.iter().map(|(_, body)| body).collect();
        self.db
            .execute(
                "UPDATE runtime_record r SET body=v.body,due=NULL
                 FROM unnest($3::text[],$4::jsonb[]) v(key,body)
                 WHERE r.scope=$1 AND r.kind=$2 AND r.key=v.key",
                &[&self.scope, &kind, &keys, &bodies],
            )
            .map_err(error)
            .map(drop)
    }
    /// Takes a node off the list. Only somebody who has the scope alone does this.
    pub fn remove_node(&mut self, node: &str) -> Outcome<bool> {
        self.db
            .query_one("SELECT runtime_remove_node($1,$2)", &[&self.scope, &node])
            .map_err(error)
            .map(|row| row.get(0))
    }
    /// Takes nodes off the list that left, or that nobody has to wait for, before that time.
    pub fn forget_nodes(&mut self, before: u64) -> Outcome<()> {
        self.db
            .query_one(
                "SELECT runtime_forget_nodes($1,$2)",
                &[&self.scope, &(before as i64)],
            )
            .map_err(error)
            .map(drop)
    }
}
