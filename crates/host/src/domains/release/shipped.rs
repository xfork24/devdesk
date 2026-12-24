//! The configuration this checkout ships, for tests: a revision bump must not
//! need an edit here, so nothing names a revision.
use serde_json::Value;
use std::path::{Path, PathBuf};

fn read(file: &Path) -> Value {
    let text = std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    serde_json::from_str(&text).unwrap()
}

fn catalog(package: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins")
        .join(package)
        .join("catalog")
}

/// The source `reference` (`identity:revision`) names in one folder of the package's catalog.
pub(in crate::domains) fn source(package: &str, folder: &str, reference: &str) -> Value {
    std::fs::read_dir(catalog(package).join(folder))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .map(|path| read(&path))
        .find(|source| {
            source["identity"]
                .as_str()
                .is_some_and(|identity| format!("{identity}:{}", source["revision"]) == reference)
        })
        .unwrap_or_else(|| panic!("{package} ships no {reference}"))
}

fn default_workflow(package: &str, folder: &str) -> Value {
    let defaults = read(&catalog(package).join("defaults.json"));
    source(package, folder, defaults["workflow_ref"].as_str().unwrap())
}

/// The onboarding workflow a new project uses.
pub(in crate::domains) fn onboarding() -> Value {
    default_workflow("domain-onboarding", "workflow")
}

/// The software development workflow a new project uses.
pub(in crate::domains) fn software() -> Value {
    default_workflow("software-development", "workflows")
}
