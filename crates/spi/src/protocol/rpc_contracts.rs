//! Explicit ingress inventory shared by admission and regression checks.
//!
//! Kernel RPC contracts live in `crates/spi/src/rpc_contracts.json`.
//! Optional L1 extensions register their own contracts via `register_extension_contracts`.
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{OnceLock, RwLock},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Mutation,
    PlatformRead,
    PlatformMutation,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MethodContract {
    pub method: String,
    pub access: Access,
    pub scope: String,
    pub precondition: String,
    pub sites: Vec<String>,
}

#[derive(Deserialize)]
struct Inventory {
    entries: Vec<MethodContract>,
}

pub fn kernel_inventory() -> &'static BTreeMap<String, MethodContract> {
    static INVENTORY: OnceLock<BTreeMap<String, MethodContract>> = OnceLock::new();
    INVENTORY.get_or_init(|| {
        let inventory: Inventory = serde_json::from_str(include_str!("../rpc_contracts.json"))
            .expect("validated kernel RPC contract inventory");
        inventory
            .entries
            .into_iter()
            .map(|contract| (contract.method.clone(), contract))
            .collect()
    })
}

/// The methods a production Control answers: its own, and those it shares with the development Host.
pub fn cluster_methods() -> &'static [String] {
    #[derive(Deserialize)]
    struct Methods {
        cluster_entries: Vec<MethodContract>,
    }
    static METHODS: OnceLock<Vec<String>> = OnceLock::new();
    METHODS.get_or_init(|| {
        let own: Methods = serde_json::from_str(include_str!("../rpc_contracts.json"))
            .expect("validated cluster RPC contract inventory");
        let shared = kernel_inventory()
            .keys()
            .filter(|m| m.starts_with("service."));
        let own = own.cluster_entries.into_iter().map(|entry| entry.method);
        own.chain(shared.cloned()).collect()
    })
}

fn extension_inventory() -> &'static RwLock<BTreeMap<String, MethodContract>> {
    static EXTENSIONS: OnceLock<RwLock<BTreeMap<String, MethodContract>>> = OnceLock::new();
    EXTENSIONS.get_or_init(|| RwLock::new(BTreeMap::new()))
}

/// Registers L1 extension-owned RPC contracts (idempotent per method name).
pub fn register_extension_contracts(json_str: &str) {
    let inventory: Inventory =
        serde_json::from_str(json_str).expect("validated extension RPC contract inventory");
    let mut map = extension_inventory()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for contract in inventory.entries {
        map.insert(contract.method.clone(), contract);
    }
}

pub fn inventory() -> BTreeMap<String, MethodContract> {
    let mut merged = kernel_inventory().clone();
    let extensions = extension_inventory()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for (method, contract) in extensions.iter() {
        merged.insert(method.clone(), contract.clone());
    }
    merged
}

pub fn contract(method: &str) -> Option<MethodContract> {
    if let Some(found) = kernel_inventory().get(method) {
        return Some(found.clone());
    }
    extension_inventory()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(method)
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_mutating_ingresses_declare_a_version_strategy() {
        let source: Inventory =
            serde_json::from_str(include_str!("../rpc_contracts.json")).unwrap();
        assert_eq!(source.entries.len(), kernel_inventory().len());
        for contract in kernel_inventory().values() {
            assert!(!contract.scope.is_empty());
            assert!(!contract.sites.is_empty());
            if matches!(contract.access, Access::Mutation | Access::PlatformMutation) {
                assert!(!contract.precondition.is_empty());
                assert_ne!(contract.precondition, "none", "{}", contract.method);
            }
            assert!(
                !contract.method.starts_with("git.")
                    && !contract.method.starts_with("github.")
                    && !contract.method.starts_with("repository.")
                    && !contract.method.starts_with("tests.")
                    && !contract.method.starts_with("workspace.")
                    && !contract.method.starts_with("query.core.git."),
                "kernel rpc_contracts.json must not contain engineering contract {}",
                contract.method
            );
        }
        assert_eq!(
            contract("settings.update").unwrap().access,
            Access::Mutation
        );
        assert_eq!(
            contract("codex.auth.models").unwrap().access,
            Access::Mutation
        );
        assert_eq!(contract("query.workspace").unwrap().access, Access::Read);
        assert!(contract("unregistered.new_method").is_none());
    }
}
