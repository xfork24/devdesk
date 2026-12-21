#[path = "schema_validation.rs"]
mod schemas;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub fn embed(directory: &str, constant: &str) {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../kernel");
    let catalog = root.join(directory);
    println!("cargo:rerun-if-changed={}", catalog.display());
    println!(
        "cargo:rerun-if-changed={}",
        root.join("../schemas").display()
    );

    let mut code = format!("pub const {constant}: &[(&str, &str)] = &[\n");
    for (name, contents) in read_catalog(&catalog) {
        code.push_str(&format!("({name:?}, {contents:?}),\n"));
    }
    code.push_str("];\n");
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap())
            .join(format!("{}.rs", constant.to_ascii_lowercase())),
        code,
    )
    .unwrap();
}

fn read_catalog(root: &Path) -> std::collections::BTreeMap<String, String> {
    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap();
    let manifest_text = read("manifest.json");
    let manifest: serde_json::Value = serde_json::from_str(&manifest_text).unwrap();
    schemas::SCHEMAS.assert_valid("template-manifest.schema.json", &manifest);
    let mut files = std::collections::BTreeMap::from([("manifest.json".into(), manifest_text)]);
    for key in ["usage_index", "defaults"] {
        let path = manifest[key].as_str().unwrap();
        files.insert(path.to_owned(), read(path));
    }
    for (kind, paths) in manifest["types"].as_object().unwrap() {
        for path in paths.as_array().unwrap() {
            let path = path.as_str().unwrap();
            let contents = read(path);
            let source: serde_json::Value = serde_json::from_str(&contents).unwrap();
            schemas::SCHEMAS.assert_valid("source-definition.schema.json", &source);
            assert_eq!(source["type"], kind.as_str(), "source type mismatch");
            if kind == "tool" {
                // A tool's definition (handler, categories, semantics, schemas) is checked
                // against the published contract before it is compiled into the Host.
                schemas::SCHEMAS.assert_valid("tool.schema.json", &source["data"]);
            }
            files.insert(path.to_owned(), contents);
            for (field, value) in source["data"].as_object().unwrap() {
                if field.ends_with("_file") {
                    let body = Path::new(path)
                        .parent()
                        .unwrap()
                        .join(value.as_str().unwrap());
                    let body = body.to_str().unwrap();
                    files.insert(body.to_owned(), read(body));
                }
            }
        }
    }
    files
}
