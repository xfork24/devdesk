//! `--role migrate`: the offline command of the schema owner. It reads only `database` from the
//! private configuration, so it needs no token, package or bucket.
use super::*;
use devdesk_adapters::service_cluster::{self, Account, Accounts};

/// `--application ROLE` (repeatable) names an account that gets the rights of the services;
/// `--accounts FILE` declares accounts for one role and named tenants, `--withdraw ROLE`
/// (repeatable) takes every right from an account;
/// `--status` only reports the version, `--check` compares the counters with the records.
/// `--adopt-policy --reason TEXT` takes over what the whole configuration of a Control says where
/// it contradicts the rules in force.
pub(super) fn migrate(args: &[String]) -> Outcome<()> {
    let path = std::env::var("DEVDESK_CLUSTER_CONFIG").map_err(|_| "missing_config")?;
    let cfg = private_config(&path)?;
    if args.iter().any(|arg| arg == "--check") {
        let report = service_cluster::drift(text(&cfg, "database")?)?;
        println!("{report}");
        return checked(report["drift"] == json!([]), "counters_differ");
    }
    if args.iter().any(|arg| arg == "--adopt-policy") {
        let reason = named(args, "--reason").next().map(|reason| reason.trim());
        let reason = reason.filter(|r| !r.is_empty()).ok_or("missing_reason")?;
        println!("{}", policy::adopt(&cfg, reason)?);
        return Ok(());
    }
    let owned = |option| named(args, option).map(str::to_owned).collect();
    let mut separate = vec![];
    for path in named(args, "--accounts") {
        let file = std::fs::read(path).map_err(|_| "config_io")?;
        separate.extend(declared(&file)?);
    }
    let wanted = Accounts {
        whole: owned("--application"),
        separate,
        withdrawn: owned("--withdraw"),
    };
    let status = args.iter().any(|arg| arg == "--status");
    let report = service_cluster::migrate(text(&cfg, "database")?, &wanted, status)?;
    println!("{report}");
    Ok(())
}

/// The values of an option that may be repeated.
fn named<'a>(args: &'a [String], option: &'a str) -> impl Iterator<Item = &'a str> {
    args.windows(2)
        .filter(move |pair| pair[0] == option)
        .map(|pair| pair[1].as_str())
}

/// The scope of a deployment, by the names its configuration uses.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    namespace: String,
    tenant: String,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Declared {
    role: String,
    scopes: Vec<Scope>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    accounts: BTreeMap<String, Declared>,
}

/// `{"accounts":{"NAME":{"role":"runtime","scopes":[{"namespace":"…","tenant":"…"}]}}}`. A
/// deployment that delegates to another one in the same database names both scopes.
fn declared(file: &[u8]) -> Outcome<Vec<Account>> {
    let read: Declaration =
        serde_json::from_slice(file).map_err(|error| format!("invalid_accounts: {error}"))?;
    let mut accounts = vec![];
    for (name, said) in read.accounts {
        let wrong = |why: &str| Err(format!("invalid_accounts: {name}: {why}"));
        if !matches!(said.role.as_str(), "control" | "runtime" | "adapter") {
            return wrong("role is control, runtime or adapter");
        }
        let blank = |text: &str| text.trim().is_empty();
        if blank(&name) || said.scopes.is_empty() {
            return wrong("an account has a name and at least one scope");
        }
        let mut scopes = BTreeMap::new();
        for one in said.scopes {
            if blank(&one.namespace) || blank(&one.tenant) {
                return wrong("a scope has a namespace and a tenant");
            }
            scopes.insert(hash(&(&one.namespace, &one.tenant)), one.tenant);
        }
        accounts.push(Account {
            name,
            role: said.role,
            scopes: scopes.into_iter().collect(),
        });
    }
    Ok(accounts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declaration_names_the_same_scope_as_the_deployment() {
        let file = json!({"accounts":{"a_run":{"role":"runtime","scopes":[
            {"namespace":"prod","tenant":"a"},{"namespace":"child","tenant":"a"},
            {"namespace":"prod","tenant":"a"}]}}});
        let read = declared(file.to_string().as_bytes()).unwrap();
        let own = hash(&(
            text(&json!({"n":"prod"}), "n").unwrap(),
            text(&json!({"t":"a"}), "t").unwrap(),
        ));
        assert_eq!((read.len(), read[0].scopes.len()), (1, 2));
        assert!(read[0].scopes.contains(&(own, "a".into())));
    }

    #[test]
    fn a_declaration_that_says_too_little_or_too_much_is_refused() {
        let scopes = json!([{"namespace":"n","tenant":"t"}]);
        for wrong in [
            json!({}),
            json!({"accounts":{"a":{"role":"service","scopes":scopes}}}),
            json!({"accounts":{"a":{"role":"control","scopes":[]}}}),
            json!({"accounts":{"a":{"role":"control","scopes":[{"namespace":"n"}]}}}),
            json!({"accounts":{"a":{"role":"control","scopes":[{"namespace":"n","tenant":" "}]}}}),
            json!({"accounts":{" ":{"role":"control","scopes":scopes}}}),
            json!({"accounts":{"a":{"role":"control","scopes":scopes,"password":"x"}}}),
        ] {
            let refusal = declared(wrong.to_string().as_bytes()).err().unwrap();
            assert!(refusal.starts_with("invalid_accounts: "), "{refusal}");
        }
    }
}
