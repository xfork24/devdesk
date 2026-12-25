//! Read-only discovery. The material RPC is a shared kernel transport for SDK
//! services. It does not impose a requires.extensions group on existing packages.
use super::*;
use devdesk_core::domain_protocol::Capabilities;

pub(crate) fn catalog(include_runtime: bool) -> Value {
    let (host, discovery) = Capabilities::current_with_discovery();
    let mut discovery = json!(discovery);
    let mut rpc = discovery["rpc"].take();
    if let Some(methods) = rpc.as_object_mut() {
        methods.retain(|_, info| info["layer"] == "L1");
    }
    let materials = host
        .platform_handlers
        .iter()
        .any(|id| id == "material.process");
    let mut groups = vec![];
    for group in host.extensions {
        let mut row = json!(group);
        row["reference"] = json!(group.reference());
        let mut operations = serde_json::Map::new();
        for handler in &group.handlers {
            operations.insert(
                handler.to_string(),
                discovery["handlers"][handler.as_ref()].take(),
            );
        }
        row["operations"] = Value::Object(operations);
        groups.push(row);
    }
    json!({
        "extensions":groups, "rpc":rpc,
        "materials":materials.then(|| crate::material_processor::catalog(include_runtime))
    })
}
