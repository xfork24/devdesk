//! Export current factory recipes for native acceptance without duplicating the compiler.
//! `NAME=FILE` adds the recipe of a sandbox source that an extension ships.
use devdesk_domain::{HARNESS_PROVIDERS, HarnessProvider};
use serde_json::json;
use std::collections::BTreeMap;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut recipes = BTreeMap::new();
    for provider in HARNESS_PROVIDERS {
        let recipe = devdesk_adapters::packaged_runtime(*provider)?;
        recipes.insert(provider.as_str().to_owned(), json!(recipe));
    }
    for argument in std::env::args().skip(1) {
        let (name, file) = argument.split_once('=').ok_or("expected NAME=FILE")?;
        let sandbox = serde_json::from_str(&std::fs::read_to_string(file)?)?;
        let recipe = devdesk_adapters::packaged_runtime_in(HarnessProvider::Codex, sandbox)?;
        recipes.insert(name.to_owned(), json!(recipe));
    }
    println!("{}", serde_json::to_string(&recipes)?);
    Ok(())
}
