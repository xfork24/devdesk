//! `--role migrate`: the offline command of the schema owner. It reads only `database` from the
//! private configuration, so it needs no token, package or bucket.
use super::*;
use devdesk_adapters::service_cluster;

/// `--application ROLE` (repeatable) names an account that gets the rights of the services;
/// `--status` only reports the version, `--check` compares the counters with the records.
pub(super) fn migrate(args: &[String]) -> Outcome<()> {
    let path = std::env::var("DEVDESK_CLUSTER_CONFIG").map_err(|_| "missing_config")?;
    let cfg = private_config(&path)?;
    if args.iter().any(|arg| arg == "--check") {
        let report = service_cluster::drift(text(&cfg, "database")?)?;
        println!("{report}");
        return checked(report["drift"] == json!([]), "counters_differ");
    }
    let applications: Vec<_> = args
        .windows(2)
        .filter(|pair| pair[0] == "--application")
        .map(|pair| pair[1].clone())
        .collect();
    let status = args.iter().any(|arg| arg == "--status");
    let report = service_cluster::migrate(text(&cfg, "database")?, &applications, status)?;
    println!("{report}");
    Ok(())
}
