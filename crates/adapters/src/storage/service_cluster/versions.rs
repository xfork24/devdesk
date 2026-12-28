//! The versions of the runtime schema. `migrate` is the only code that changes it: it runs as the
//! schema owner, one transaction per version, so an interrupted run goes on where it stopped.
//! Every other process only checks that it knows the version it finds.
use super::{Outcome, Value, Warn, address::Address, error, journal, json, line};
use journal::Level::{Error, Info};
use postgres::Client;

/// One migration at a time. Hosts from before the version table take the same lock at bootstrap.
const LOCK: i64 = 46475228;

/// Versions 1 and 2 also take in a database that was made before versions were recorded.
const VERSIONS: &[(i32, &str, &str)] = &[
    (
        1,
        "writer, records and events",
        include_str!("../../../../../sql/runtime/001.sql"),
    ),
    (
        2,
        "split ledger and change log",
        include_str!("../../../../../sql/runtime/002.sql"),
    ),
    (
        3,
        "generation handover",
        include_str!("../../../../../sql/runtime/003.sql"),
    ),
    (
        4,
        "locks per request",
        include_str!("../../../../../sql/runtime/004.sql"),
    ),
    (
        5,
        "counters and indexes",
        include_str!("../../../../../sql/runtime/005.sql"),
    ),
    (
        6,
        "release registry in rows",
        include_str!("../../../../../sql/runtime/006.sql"),
    ),
    (
        7,
        "bounded history",
        include_str!("../../../../../sql/runtime/007.sql"),
    ),
    (
        8,
        "rules that change",
        include_str!("../../../../../sql/runtime/008.sql"),
    ),
    (
        9,
        "what operators see",
        include_str!("../../../../../sql/runtime/009.sql"),
    ),
    (
        10,
        "terms of the writer",
        include_str!("../../../../../sql/runtime/010.sql"),
    ),
];
const CURRENT: i32 = VERSIONS[VERSIONS.len() - 1].0;
const GRANTS: &str = include_str!("../../../../../sql/runtime/application.sql");

fn exists(db: &mut Client, table: &str) -> Outcome<bool> {
    db.query_one("SELECT to_regclass($1) IS NOT NULL", &[&table])
        .map_err(error)
        .map(|row| row.get(0))
}

/// `None`: there are no tables. 0: they are older than the version table.
pub(super) fn found(db: &mut Client) -> Outcome<Option<i32>> {
    if !exists(db, "runtime_schema")? {
        return Ok(exists(db, "runtime_authority")?.then_some(0));
    }
    db.query_one("SELECT coalesce(max(version),0) FROM runtime_schema", &[])
        .map_err(error)
        .map(|row| Some(row.get(0)))
}

/// Refuses a schema this program was not written for, and says what to do about it.
pub(super) fn check(db: &mut Client) -> Outcome<()> {
    let (code, advice) = match found(db)? {
        Some(CURRENT) => return Ok(()),
        Some(newer) if newer > CURRENT => (
            "schema_newer",
            format!("version {newer}. Start the program of that release, or a later one"),
        ),
        Some(older) => (
            "schema_outdated",
            format!(
                "version {older}. Stop its processes, then run `devdesk-host --role migrate` \
                 with the connection of the schema owner"
            ),
        ),
        None => (
            "schema_missing",
            "no runtime tables. Start the first Control with `bootstrap: true` and the \
             connection of the schema owner"
                .into(),
        ),
    };
    let said = format!(
        "this program works with version {CURRENT} of the runtime schema. The database has {advice}"
    );
    journal::write(Warn, "schema.refused", json!({"code":code,"message":said}));
    Err(code.into())
}

/// The accounts that already write here keep working after every upgrade.
fn accounts(db: &mut Client) -> Outcome<Vec<String>> {
    Ok(db
        .query(
            "SELECT DISTINCT r.rolname::text FROM pg_class c CROSS JOIN LATERAL aclexplode(c.relacl) a
             JOIN pg_roles r ON r.oid=a.grantee
             WHERE c.oid=to_regclass('runtime_record') AND a.privilege_type='INSERT'
             AND a.grantee<>c.relowner ORDER BY 1",
            &[],
        )
        .map_err(error)?
        .iter()
        .map(|row| row.get(0))
        .collect())
}

fn grant(db: &mut Client, wanted: &[String]) -> Outcome<Vec<String>> {
    let mut all = accounts(db)?;
    all.extend(wanted.iter().cloned());
    all.sort();
    all.dedup();
    for role in &all {
        let name = format!("\"{}\"", role.replace('"', "\"\""));
        db.batch_execute(&GRANTS.replace(":\"application\"", &name))
            .map_err(|e| {
                let why = json!({"account":role,"message":e.to_string()});
                journal::write(Error, "schema.rights_failed", why);
                match e.code().map(|c| c.code()) {
                    Some("42704") => "unknown_application".into(),
                    _ => error(e),
                }
            })?;
    }
    Ok(all)
}

pub(super) fn owner(db: &mut Client) -> Outcome<()> {
    let may: bool = db
        .query_one(
            "SELECT coalesce(has_schema_privilege(current_schema(),'CREATE'),false) AND NOT EXISTS (
             SELECT 1 FROM pg_class WHERE relnamespace=current_schema()::regnamespace
             AND relname IN ('runtime_authority','runtime_schema','runtime_record','runtime_events')
             AND NOT pg_has_role(relowner,'USAGE'))",
            &[],
        )
        .map_err(error)?
        .get(0);
    if may {
        Ok(())
    } else {
        Err("schema_owner_required".into())
    }
}

/// A statement that waits for a running transaction would stop every new one behind it.
fn step(db: &mut Client, version: i32, name: &str, script: &str) -> Outcome<()> {
    let mut t = db.transaction().map_err(error)?;
    t.batch_execute("SET LOCAL lock_timeout='10s'")
        .and_then(|()| t.batch_execute(script))
        .map_err(|e| {
            let Some(cause) = e.as_db_error() else {
                return error(e);
            };
            let why = json!({"version":version,"message":cause.to_string()});
            journal::write(Error, "schema.step_failed", why);
            if cause.code().code() == "55P03" {
                "schema_in_use".into()
            } else {
                "schema_step_failed".into()
            }
        })?;
    t.execute(
        "INSERT INTO runtime_schema(version,name) VALUES($1,$2)",
        &[&version, &name],
    )
    .map_err(error)?;
    t.commit().map_err(error)
}

/// Upgrades version by version under the migration lock and renews the rights of the application
/// accounts. `only_empty`: a Control that bootstraps creates tables, but never upgrades them.
pub(super) fn upgrade(
    db: &mut Client,
    applications: &[String],
    only_empty: bool,
) -> Outcome<Value> {
    owner(db)?;
    db.query_one("SELECT pg_advisory_lock($1)", &[&LOCK])
        .map_err(error)?;
    let done = locked(db, applications, only_empty);
    db.query_one("SELECT pg_advisory_unlock($1)", &[&LOCK])
        .map_err(error)?;
    done
}

fn locked(db: &mut Client, applications: &[String], only_empty: bool) -> Outcome<Value> {
    let from = found(db)?;
    if from.is_some_and(|version| only_empty || version > CURRENT) {
        check(db)?;
        return Ok(Value::Null);
    }
    db.batch_execute(
        "CREATE TABLE IF NOT EXISTS runtime_schema (version int PRIMARY KEY, name text NOT NULL,
         applied_at timestamptz NOT NULL DEFAULT clock_timestamp())",
    )
    .map_err(error)?;
    let mut steps = vec![];
    for (version, name, script) in VERSIONS {
        if from.is_some_and(|from| *version <= from) {
            continue;
        }
        step(db, *version, name, script)?;
        let what = json!({"version":version,"name":name});
        journal::write(Info, "schema.upgraded", what);
        steps.push(*version);
    }
    let applications = grant(db, applications)?;
    Ok(json!({"from":from,"to":CURRENT,"steps":steps,"applications":applications}))
}

/// The offline command. `only_status` changes nothing.
pub fn migrate(database: &str, applications: &[String], only_status: bool) -> Outcome<Value> {
    let address = Address::parse(database)?;
    let mut db = line::patient(&address)?;
    if only_status {
        let from = found(&mut db)?;
        return Ok(json!({"version":from,"supported":CURRENT}));
    }
    if address.exposed() && found(&mut db)?.is_none() {
        return Err("plain_database".into());
    }
    upgrade(&mut db, applications, false)
}

/// The counters that differ from what the records say. Empty in every committed state.
pub fn drift(database: &str) -> Outcome<Value> {
    let mut db = line::patient(&Address::parse(database)?)?;
    check(&mut db)?;
    db.query_one(
        "SELECT jsonb_build_object('drift',coalesce(jsonb_agg(d),'[]')) FROM runtime_drift d",
        &[],
    )
    .map_err(error)
    .map(|row| row.get(0))
}
