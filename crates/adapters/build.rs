#[path = "../../scripts/rust/catalog_build.rs"]
mod catalog_build;

fn main() {
    catalog_build::embed("core", "TEMPLATE_FILES");
}
