//! The database accounts of the services: whose scopes each of them reaches, and as what. Only the
//! owner of the schema declares them. The policies of `sql/runtime/011.sql` apply what is said here.
use super::{Outcome, Store, Tx, Value, Warn, address::Address, error, journal, json, line};
use journal::Level::Error;
use postgres::{Client, GenericClient, Transaction};
use std::{collections::BTreeSet, sync::Mutex};

/// The rights in three parts: of every account, of Control, and the mark of an account that has
/// every scope.
const GRANTS: &str = include_str!("../../../../../sql/runtime/application.sql");

/// An account for one role and the scopes it was declared for.
pub struct Account {
    pub name: String,
    /// `control`, `runtime` or `adapter`.
    pub role: String,
    /// Each with the tenant it belongs to.
    pub scopes: Vec<(String, String)>,
}

/// What the operator says about the accounts.
#[derive(Default)]
pub struct Accounts {
    /// Accounts with every scope and the rights of every role.
    pub whole: Vec<String>,
    pub separate: Vec<Account>,
    /// Accounts that lose every right.
    pub withdrawn: Vec<String>,
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// Everybody who may write, each with his role: none yet if he had his rights before version 11.
fn known(db: &mut Transaction) -> Outcome<Vec<(String, Option<String>)>> {
    let rows = db
        .query(
            "SELECT r.rolname::text,(SELECT min(role) FROM runtime_account WHERE account=r.rolname)
             FROM pg_roles r WHERE r.rolname IN (SELECT account FROM runtime_account)
              OR r.oid IN (SELECT a.grantee FROM pg_class c CROSS JOIN LATERAL aclexplode(c.relacl) a
               WHERE c.oid='runtime_record'::regclass AND a.privilege_type='INSERT' AND a.grantee<>c.relowner)
             ORDER BY 1",
            &[],
        )
        .map_err(error)?;
    Ok(rows.iter().map(|row| (row.get(0), row.get(1))).collect())
}

fn say(role: &str, message: String) {
    let why = json!({"account":role,"message":message});
    journal::write(Error, "schema.rights_failed", why);
}

/// Applies the parts of the file that belong to the role. Afterwards the account has these rights
/// and no others.
fn grant(db: &mut Transaction, account: &str, role: &str) -> Outcome<()> {
    let (every, rest) = GRANTS.split_once("-- Part 2:").ok_or("corrupt_layout")?;
    let (control, single) = rest.split_once("-- Part 3:").ok_or("corrupt_layout")?;
    let parts = match role {
        "service" => vec![every, control, single],
        "control" => vec![every, control],
        _ => vec![every],
    };
    // The first line of the later parts is the rest of a comment.
    let script: String = parts.iter().map(|part| format!("--{part}\n")).collect();
    let script = script
        .replace(":\"application\"", &quoted(account))
        .replace(":'application'", &literal(account));
    db.batch_execute(&script).map_err(|e| {
        say(account, e.to_string());
        match e.code().map(|c| c.code()) {
            Some("42704") => "unknown_application".into(),
            _ => error(e),
        }
    })
}

/// Takes back everything the account may do with the tables and functions of the runtime.
fn strip(db: &mut Transaction, account: &str) -> Outcome<()> {
    let known: bool = db
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM pg_roles WHERE rolname=$1)",
            &[&account],
        )
        .map_err(error)?
        .get(0);
    if !known {
        say(account, "there is no such account".into());
        return Err("unknown_application".into());
    }
    let rows = db
        .query(
            "SELECT format('REVOKE ALL ON %s %s FROM %I',v.what,v.name,$1::text) FROM (
              SELECT 'TABLE' what,c.oid::regclass::text name FROM pg_class c
               WHERE c.relnamespace=current_schema()::regnamespace AND c.relname LIKE 'runtime\\_%'
               AND c.relkind IN ('r','p','v')
              UNION ALL SELECT 'SEQUENCE',c.oid::regclass::text FROM pg_class c
               WHERE c.relnamespace=current_schema()::regnamespace AND c.relname LIKE 'runtime\\_%'
               AND c.relkind='S'
              UNION ALL SELECT 'FUNCTION',p.oid::regprocedure::text FROM pg_proc p
               WHERE p.pronamespace=current_schema()::regnamespace AND p.proname LIKE 'runtime\\_%') v",
            &[&account],
        )
        .map_err(error)?;
    let script: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
    db.batch_execute(&script.join(";")).map_err(error)?;
    db.execute("DELETE FROM runtime_account WHERE account=$1", &[&account])
        .map_err(error)
        .map(drop)
}

/// An account that may act for the owner, for another account or past the policies would not be
/// separated from anybody.
fn bounded(db: &mut Transaction, account: &str) -> Outcome<()> {
    let free: bool = db
        .query_one(
            "SELECT r.rolcreaterole OR r.rolreplication OR has_schema_privilege(r.oid,current_schema(),'CREATE')
              OR EXISTS(SELECT 1 FROM pg_roles x WHERE pg_has_role(r.oid,x.oid,'MEMBER') AND (x.rolsuper
               OR x.rolbypassrls OR x.oid=(SELECT relowner FROM pg_class WHERE oid='runtime_account'::regclass)
               OR x.rolname IN ('pg_read_server_files','pg_write_server_files','pg_execute_server_program')
               OR x.oid<>r.oid AND x.rolname IN (SELECT account FROM runtime_account)))
             FROM pg_roles r WHERE r.rolname=$1",
            &[&account],
        )
        .map_err(error)?
        .get(0);
    if free {
        say(
            account,
            "it may create roles or objects of the schema, replicate, read files of the server or \
             pass over policies, or it acts for the owner or for another account"
                .into(),
        );
        return Err("account_unbounded".into());
    }
    Ok(())
}

fn declare(db: &mut Transaction, account: &Account) -> Outcome<()> {
    strip(db, &account.name)?;
    grant(db, &account.name, &account.role)?;
    for (scope, tenant) in &account.scopes {
        db.execute(
            "INSERT INTO runtime_account(account,scope,role,tenant) VALUES($1,$2,$3,$4)",
            &[&account.name, scope, &account.role, tenant],
        )
        .map_err(error)?;
    }
    Ok(())
}

/// Renews the rights of everybody who has some, because an upgrade may have brought new tables,
/// and applies what the operator says. All of it counts at once, so a running service notices
/// nothing.
pub(super) fn settle(db: &mut Client, wanted: &Accounts) -> Outcome<Value> {
    let mut t = db.transaction().map_err(error)?;
    for account in &wanted.withdrawn {
        strip(&mut t, account)?;
    }
    for account in &wanted.separate {
        declare(&mut t, account)?;
    }
    let named: BTreeSet<_> = wanted.separate.iter().map(|a| a.name.as_str()).collect();
    for (account, role) in known(&mut t)? {
        if !named.contains(account.as_str()) {
            grant(&mut t, &account, role.as_deref().unwrap_or("service"))?;
        }
    }
    for account in &wanted.whole {
        strip(&mut t, account)?;
        grant(&mut t, account, "service")?;
    }
    for account in &wanted.separate {
        // After all of them are known, so that none is a member of another.
        bounded(&mut t, &account.name)?;
    }
    let report = t
        .query_one(
            "SELECT jsonb_build_object('applications',coalesce((SELECT jsonb_agg(account ORDER BY account)
               FROM runtime_account WHERE role='service'),'[]'),
              'accounts',coalesce((SELECT jsonb_object_agg(account,said) FROM (SELECT account,
               jsonb_build_object('role',min(role),'tenants',jsonb_agg(DISTINCT tenant),'scopes',count(*),
                'started',count(*) FILTER (WHERE scope IN (SELECT scope FROM runtime_authority))) said
               FROM runtime_account WHERE role<>'service' GROUP BY account) separate),'{}'))",
            &[],
        )
        .map_err(error)?
        .get(0);
    t.commit().map_err(error)?;
    Ok(report)
}

/// What the database says about the account of this connection: `account` is its role, `reason` why
/// the tenants are not separated from each other. Without a reason they are.
fn standing(db: &mut impl GenericClient) -> Outcome<Value> {
    let said: Value = db
        .query_one("SELECT runtime_standing()", &[])
        .map_err(error)?
        .get(0);
    let separated = said["reason"].is_null();
    Ok(json!({"account":said["account"],"separated":separated,"reason":said["reason"]}))
}

/// The same for somebody who only wants to look.
pub fn separation(database: &str) -> Outcome<Value> {
    let mut db = line::patient(&Address::parse(database)?)?;
    super::versions::check(&mut db)?;
    standing(&mut db)
}

impl Store {
    /// Refuses an account that was not declared for this scope, and says once for each account if
    /// the tenants are not separated.
    pub(super) fn declared(&self, db: &mut Client) -> Outcome<()> {
        static SAID: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
        let standing = standing(db)?;
        let whole = matches!(standing["account"].as_str(), Some("owner" | "service"));
        let mine: bool = db
            .query_one("SELECT $1=ANY(runtime_mine('work'))", &[&self.scope])
            .map_err(error)?
            .get(0);
        if !whole && !mine {
            return Err("account_not_declared".into());
        }
        let mut said = SAID.lock().unwrap_or_else(|p| p.into_inner());
        if standing["separated"] != true && said.insert(self.pool.place.address.clone()) {
            let what = json!({"code":standing["reason"],"message":"an account reaches the data of \
                every tenant in this database. Declare one for each role and tenant with \
                `devdesk-host --role migrate --accounts FILE`"});
            journal::write(Warn, "tenants.not_separated", what);
        }
        Ok(())
    }
}
impl Tx<'_> {
    pub fn separation(&mut self) -> Outcome<Value> {
        standing(&mut self.db.db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_of_the_rights_has_its_three_parts() {
        let (every, rest) = GRANTS.split_once("-- Part 2:").unwrap();
        let (control, single) = rest.split_once("-- Part 3:").unwrap();
        for private in [
            "runtime_policy",
            "runtime_set_policy",
            "runtime_retention",
            "runtime_audits",
        ] {
            assert!(!every.contains(private), "{private}");
            assert!(control.contains(private), "{private}");
        }
        assert!(single.contains("INSERT INTO runtime_account"));
        assert_eq!(GRANTS.matches("INSERT INTO runtime_account").count(), 1);
    }

    #[test]
    fn a_name_cannot_leave_its_quotes() {
        assert_eq!(quoted("a\"; DROP"), "\"a\"\"; DROP\"");
        assert_eq!(literal("o'neil"), "'o''neil'");
    }
}
