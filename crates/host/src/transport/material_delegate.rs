//! Document operations may be served by an extension instead of the managed SDK.
//!
//! The Host still decides everything that is policy: who may ask, which pinned materials, the
//! replay and receipt, and the bounds on what comes back. An extension that registers the handler
//! `material.document.<operation>` is handed the pinned references (not their bytes) and reads
//! the files it needs through `host.material.read`, which is limited to the references named in
//! the call. Without such an extension the SDK runs as before. A failing extension is an error,
//! never a silent fallback to the SDK, so one command cannot yield results from two engines.
//! A producing operation has the extension write its file with `host.material.put`; the Host
//! then reads it back and applies the checks it applies to the SDK's bytes.
use super::Operation;
use devdesk_core::{
    Engine, ExtensionToolResult, PlatformExtension, PlatformToolRequest, extension_for_handler,
};
use devdesk_domain::{Result, err};
use serde_json::{Value, json};
use std::sync::Arc;

/// Operations that read materials and return a JSON result.
const READERS: &[&str] = &[
    "inspect",
    "image_info",
    "pdf_read",
    "word_read",
    "sheet_read",
    "workbook_read",
    "document_capabilities",
    "layout",
    "extract",
];

/// Operations that produce one file. The extension writes it with `host.material.put` and
/// must declare `writes_materials`; the Host reads it back and checks it before it is a result.
const PRODUCERS: &[&str] = &[
    "workbook",
    "pdf_merge",
    "pdf_render",
    "image_transform",
    "word_write",
    "sheet_write",
];

pub(super) type Delegate = Arc<dyn PlatformExtension>;

pub(super) fn handler(operation: &str) -> String {
    format!("material.document.{operation}")
}

/// The extension serving `operation`, if one is registered.
pub(super) fn delegate_for(operation: &str) -> Option<Delegate> {
    if !READERS.contains(&operation) && !PRODUCERS.contains(&operation) {
        return None;
    }
    #[cfg(test)]
    if let Some(found) = TEST_RESOLVER.with_borrow(Clone::clone) {
        return found(&handler(operation));
    }
    extension_for_handler(&handler(operation))
}

/// Calls the extension. `key` identifies the command, so a repeated call is the same call.
pub(super) fn run(
    engine: &Engine,
    project: &str,
    key: &str,
    delegate: &Delegate,
    operation: &Operation<'_>,
) -> Result<Value> {
    let request: PlatformToolRequest = serde_json::from_value(json!({
        "execution_id": key, "instance_id": key, "owner_id": "host:material.process",
        "project_id": project,
        "definition": {
            "qualified_name": handler(operation.name), "implementation": "platform",
            "input_schema": {}, "output_schema": {}, "capabilities": []
        },
        "arguments": operation.input,
    }))
    .map_err(|_| err("internal", "材料扩展调用无法构造"))?;
    let context = engine.extension_context(Some(project));
    match delegate.execute_tool(&context, &request, &operation.input)? {
        ExtensionToolResult::Completed(value) => Ok(value),
        ExtensionToolResult::Pending => Err(err(
            "unsupported",
            format!(
                "材料扩展对 {} 返回了未完成状态，只读操作必须同步完成",
                operation.name
            ),
        )),
    }
}

#[cfg(test)]
pub(super) type Resolver = Arc<dyn Fn(&str) -> Option<Delegate> + Send + Sync>;

#[cfg(test)]
thread_local! {
    static TEST_RESOLVER: std::cell::RefCell<Option<Resolver>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `body` with `resolver` in place of the global extension registry on this thread.
#[cfg(test)]
pub(super) fn with_resolver<R>(resolver: Resolver, body: impl FnOnce() -> R) -> R {
    struct Restore(Option<Resolver>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_RESOLVER.replace(self.0.take());
        }
    }
    let _restore = Restore(TEST_RESOLVER.replace(Some(resolver)));
    body()
}

/// The extension registry is process-wide. A test that registers a real extension takes the
/// write side; every test that substitutes the SDK takes the read side, so it never meets an
/// extension that a concurrent test has registered.
#[cfg(test)]
pub(super) static REGISTRY: std::sync::RwLock<()> = std::sync::RwLock::new(());
