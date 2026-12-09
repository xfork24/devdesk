#[path = "../../scripts/rust/schema_validation.rs"]
mod schemas;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../kernel");
    let engineering_dir = root.join("engineering");
    println!("cargo:rerun-if-changed={}", engineering_dir.display());
    println!(
        "cargo:rerun-if-changed={}",
        root.join("../schemas").display()
    );

    let engineering = read_catalog(&engineering_dir);
    let mut code = String::from("pub const ENGINEERING_FILES: &[(&str, &str)] = &[\n");
    for (name, contents) in engineering {
        code.push_str(&format!("({name:?}, {contents:?}),\n"));
    }
    code.push_str("];\n");
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("engineering_files.rs"),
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
