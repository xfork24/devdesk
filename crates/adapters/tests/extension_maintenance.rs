//! Separate integration binary: the registry is process scoped.
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
use devdesk_adapters::{FileArtifacts, SqliteStore};
use devdesk_core::{Engine, EngineExtension, extension_spi::*, ports::DomainReader};
use devdesk_domain::{Result, err};
use serde_json::Value;
use std::sync::{Arc, Mutex};

struct Binding(Vec<&'static str>);
impl DomainReader for Binding {
    fn read(&self, _: &str, _: &str, _: Value) -> Result<Value> {
        unreachable!()
    }
    fn extension_enabled(&self, _: &str, name: &str) -> Result<bool> {
        Ok(self.0.contains(&name))
    }
}
struct Owner(&'static str, Arc<Mutex<Vec<String>>>);
impl Owner {
    fn record(&self, event: &str) -> Result<()> {
        self.1.lock().unwrap().push(format!("{}:{event}", self.0));
        if self.0 == "first/1" {
            Err(err("busy", "owner unavailable"))
        } else {
            Ok(())
        }
    }
}
impl EngineExtension for Owner {
    fn id(&self) -> &str {
        self.0
    }
    fn prepare_resources(&self, _: &Engine) -> Result<()> {
        self.record("prepare")
    }
    fn tick_resources(&self, _: &Engine) -> Result<()> {
        self.record("tick")
    }
    fn stop_owned_resources(&self, _: &Engine) -> Result<()> {
        self.record("stop")
    }
    fn drive_platform_cleanup(&self, _: &Engine) -> Result<()> {
        self.record("cleanup")
    }
}

#[test]
fn eligibility_filters_new_work_and_never_strands_teardown() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::new(
        Arc::new(
            SqliteStore::open_project(dir.path(), "550e8400-e29b-41d4-a716-446655440000").unwrap(),
        ),
        Arc::new(FileArtifacts::new(dir.path().to_owned())),
        runtime::adapters(),
    );
    let trace = Arc::new(Mutex::new(Vec::new()));
    for name in ["second/1", "first/1"] {
        register_engine_extension(Arc::new(Owner(name, trace.clone())));
    }
    engine.domain_reader = Some(Arc::new(Binding(vec![])));
    prepare_engine_extensions(&engine).unwrap();
    tick_engine_extensions(&engine).unwrap();
    assert!(trace.lock().unwrap().is_empty());
    engine.domain_reader = Some(Arc::new(Binding(vec!["second/1"])));
    prepare_engine_extensions(&engine).unwrap();
    tick_engine_extensions(&engine).unwrap();
    engine.domain_reader = Some(Arc::new(Binding(vec!["first/1", "second/1"])));
    assert_eq!(tick_engine_extensions(&engine).unwrap_err().code, "busy");
    engine.domain_reader = Some(Arc::new(Binding(vec![])));
    assert_eq!(
        drive_engine_platform_cleanup(&engine).unwrap_err().code,
        "busy"
    );
    assert_eq!(stop_engine_extensions(&engine).unwrap_err().code, "busy");
    assert_eq!(
        *trace.lock().unwrap(),
        [
            "second/1:prepare",
            "second/1:tick",
            "first/1:tick",
            "second/1:tick",
            "first/1:cleanup",
            "second/1:cleanup",
            "first/1:stop",
            "second/1:stop"
        ]
    );
}
