#[path = "../../scripts/rust/catalog_build.rs"]
mod catalog_build;

fn main() {
    // The release keys that vouch for the extensions bundled with the Host are compiled in.
    println!("cargo:rerun-if-env-changed=DEVDESK_BUILTIN_EXTENSION_KEYS");
    catalog_build::embed("core", "TEMPLATE_FILES");
    catalog_build::embed("core-workspace", "CORE_WORKSPACE_FILES");
}
