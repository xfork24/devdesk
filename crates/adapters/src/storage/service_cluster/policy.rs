//! The rules of a scope that change while it runs. Every transaction learns their revision with the
//! gate and reads them only if this process does not know that revision yet, so a change counts for
//! whoever begins after it, in every process, and costs the others nothing.
use super::{Arc, Link, Mode, Outcome, Store, TOO_NARROW, Tx, Value, error};
use postgres::{Client, NoTls};
use serde_json::json;

/// Revision 0 has no rules: no Control has taken over the scope yet.
#[derive(Debug, Default)]
pub struct InForce {
    pub revision: i64,
    pub rules: Value,
}

impl Store {
    /// The latest rules a transaction of this process has seen.
    pub fn policy(&self) -> Arc<InForce> {
        self.policy
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
    pub(super) fn rules(&self, db: &mut Link<'_>, revision: i64) -> Outcome<Arc<InForce>> {
        let known = self.policy();
        if known.revision == revision {
            return Ok(known);
        }
        let found = db
            .query_opt(
                "SELECT policy FROM runtime_policy WHERE scope=$1 AND revision=$2",
                &[&self.scope, &revision],
            )
            .map_err(error)?;
        let rules = found.ok_or("corrupt_layout")?.get(0);
        let read = Arc::new(InForce { revision, rules });
        let mut newest = self.policy.write().unwrap_or_else(|p| p.into_inner());
        // A slow reader may come back with a revision that is over already.
        if newest.revision < revision {
            *newest = read.clone();
        }
        Ok(read)
    }
}

impl Tx<'_> {
    /// Puts new rules in force, for a transaction that has the scope alone. `change` says who, why
    /// and what. `false`: another revision than the one this transaction began with is in force.
    pub fn set_policy(&mut self, rules: &Value, change: &Value) -> Outcome<bool> {
        if self.mode != Mode::Alone {
            return Err(TOO_NARROW.into());
        }
        let done: bool = self
            .db
            .query_one(
                "SELECT runtime_set_policy($1,$2,$3,$4)",
                &[&self.scope, &self.policy.revision, &rules, &change],
            )
            .map_err(error)?
            .get(0);
        if done {
            self.policy = Arc::new(InForce {
                revision: self.policy.revision + 1,
                rules: rules.clone(),
            });
            // Whoever lost a right stops reading events, and every process compares itself again.
            self.tell("event");
            self.tell("policy");
        }
        Ok(done)
    }
    /// The fields whose value was in force at no time.
    pub fn never_in_force(&mut self, fields: &Value) -> Outcome<Vec<String>> {
        self.db
            .query_one(
                "SELECT runtime_never_in_force($1,$2)",
                &[&self.scope, &fields],
            )
            .map_err(error)
            .map(|row| row.get(0))
    }
    /// The changes before this revision, the latest first.
    pub fn policy_changes(&mut self, before: i64, limit: i64) -> Outcome<Vec<Value>> {
        Ok(self
            .db
            .query(
                "SELECT change||jsonb_build_object('revision',revision,'at',at) FROM runtime_policy
                 WHERE scope=$1 AND revision<$2 ORDER BY revision DESC LIMIT $3",
                &[&self.scope, &before, &limit],
            )
            .map_err(error)?
            .iter()
            .map(|row| row.get(0))
            .collect())
    }
    /// The limits this scope declares for a group from now on. Others in the group keep theirs, and
    /// each scope applies its own to what the whole group uses. Empty: the scope left the group.
    pub fn quota_change(&mut self, key: &str, limits: &Value) -> Outcome<()> {
        self.follow(80, key);
        self.db
            .query_one(
                "SELECT pg_advisory_xact_lock(hashtextextended($1,1752))",
                &[&key],
            )
            .map_err(error)?;
        self.put("quota_membership", key, limits, None)
    }
    /// Whether another scope declares other limits for one of the groups.
    pub fn quota_differs(&mut self, keys: &[String]) -> Outcome<bool> {
        self.db
            .query_one(
                "SELECT EXISTS(SELECT 1 FROM runtime_record mine JOIN runtime_record other USING(key)
                 WHERE mine.scope=$1 AND mine.kind='quota_membership' AND mine.key=ANY($2)
                 AND other.kind='quota_membership' AND other.body<>'{}' AND other.body<>mine.body)",
                &[&self.scope, &keys],
            )
            .map_err(error)
            .map(|row| row.get(0))
    }
    /// The records of one kind with these keys, in one question.
    pub fn several(&mut self, kind: &str, keys: &[&str]) -> Outcome<Value> {
        self.db
            .query_one(
                "SELECT coalesce(jsonb_object_agg(key,body),'{}') FROM runtime_record
                 WHERE scope=$1 AND kind=$2 AND key=ANY($3)",
                &[&self.scope, &kind, &keys],
            )
            .map_err(error)
            .map(|row| row.get(0))
    }
}

/// The database role behind this connection, if it owns the tables. Only the owner may take over
/// values from a file without a second administrator.
pub fn schema_owner(database: &str) -> Outcome<Value> {
    let mut db = Client::connect(database, NoTls).map_err(error)?;
    super::versions::check(&mut db)?;
    super::versions::owner(&mut db)?;
    db.query_one("SELECT current_user::text", &[])
        .map_err(error)
        .map(|row| json!(row.get::<_, String>(0)))
}
