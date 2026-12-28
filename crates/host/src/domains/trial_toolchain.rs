//! What a public-case verdict was reached with. An acceptance receipt is bound
//! to this identity: when it changes, the earlier verdict no longer applies and
//! the cases run again.
//!
//! It has two parts, and neither is the Host binary, so an unrelated redeploy
//! keeps every receipt:
//! - `rules_version`: the version of the case rules compiled into the Host, from
//!   `trial_rules.json`.
//! - `runner_sha256`: the content of the SDK's trial runner and material
//!   processing (`lib/materials`), the platform page and browser it drives, and
//!   the configured local OCR engines. A change there needs no manual step.
//!
//! Raising `rules_version`: a change to the sources listed in [`RULE_SOURCES`]
//! makes `the_rules_version_answers_for_the_rule_sources` fail until
//! `trial_rules.json` is updated. Raise `version` when a case or a contract could
//! now be judged differently; for a change that cannot do that, only refresh
//! `sources_sha256`. Raise it as well when the Host's own way of running a
//! service request changes what a public case would observe: the test cannot see
//! that. The package itself is not part of this identity; receipts bind its
//! content separately (`handoff/content.rs`).
use crate::material_processor::sdk_root;
use devdesk_domain::{MaterialRef, Result, configuration_hash, err};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path, sync::LazyLock};

static RULES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("trial_rules.json")).expect("trial_rules.json is valid")
});

fn storage(error: impl std::fmt::Display) -> devdesk_domain::Error {
    err("storage", error.to_string())
}

fn file_digest(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).map_err(storage)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer).map_err(storage)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn collect(dir: &Path, prefix: &str, files: &mut Vec<(String, String)>) -> Result<()> {
    for entry in fs::read_dir(dir).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| storage("SDK 文件名无效"))?;
        if name.starts_with('.') {
            continue;
        }
        let key = format!("{prefix}/{name}");
        let kind = entry.file_type().map_err(storage)?;
        if kind.is_dir() {
            if name != "__pycache__" {
                collect(&entry.path(), &key, files)?;
            }
        } else if kind.is_file() {
            files.push((
                key,
                MaterialRef::digest(&fs::read(entry.path()).map_err(storage)?),
            ));
        } else {
            return Err(storage("SDK 文件必须是普通文件"));
        }
    }
    Ok(())
}

fn runner_digest(sdk: &Path) -> Result<String> {
    let mut files = Vec::new();
    collect(&sdk.join("lib/materials"), "lib/materials", &mut files)?;
    for (name, value) in devdesk_adapters::local_ocr::trial_env() {
        files.push((
            format!("env/{name}"),
            MaterialRef::digest(value.as_encoded_bytes()),
        ));
    }
    if let Some(web) = std::env::var_os("DEVDESK_TRIAL_WEB_ROOT") {
        let web = Path::new(&web);
        let browser = std::env::var_os("DEVDESK_TRIAL_BROWSER_BIN")
            .ok_or_else(|| storage("工作台试装需要指定浏览器"))?;
        if !web.is_absolute() || !Path::new(&browser).is_absolute() {
            return Err(storage("工作台试装需要绝对路径"));
        }
        for key in [
            "src/kit/ServiceViews.tsx",
            "src/kit/ServiceWorkbench.tsx",
            "src/kit/ServiceRequests.tsx",
            "src/kit/use-service-requests.ts",
            "src/sdk/service-state.ts",
            "src/sdk/service-states.json",
            "src/kit/service-view-data.ts",
            "package.json",
            "package-lock.json",
        ] {
            files.push((format!("web/{key}"), file_digest(&web.join(key))?));
        }
        files.push(("web/browser".into(), file_digest(Path::new(&browser))?));
    }
    files.sort();
    Ok(configuration_hash(&files))
}

fn builder_digest(sdk: &Path) -> Result<String> {
    let mut files = vec![(
        "catalog.json".to_owned(),
        file_digest(&sdk.join("catalog.json"))?,
    )];
    for name in ["lib", "cli", "worker"] {
        collect(&sdk.join(name), name, &mut files)?;
    }
    let schemas = sdk
        .ancestors()
        .take(3)
        .map(|base| base.join("schemas"))
        .find(|p| p.is_dir())
        .ok_or_else(|| storage("SDK 缺少 schemas"))?;
    collect(&schemas, "schemas", &mut files)?;
    files.sort();
    Ok(configuration_hash(&files))
}

/// Only configuration from the trusted operator is forwarded, never package paths.
pub(in crate::domains) fn browser_env() -> impl Iterator<Item = (&'static str, std::ffi::OsString)>
{
    ["DEVDESK_TRIAL_WEB_ROOT", "DEVDESK_TRIAL_BROWSER_BIN"]
        .into_iter()
        .filter_map(|k| std::env::var_os(k).map(|v| (k, v)))
}

/// The identity of the trial runner and case rules in use right now.
pub(in crate::domains) fn current() -> Result<Value> {
    Ok(json!({
        "rules_version": RULES["version"],
        "runner_sha256": runner_digest(&sdk_root()?)?,
    }))
}

/// The SDK that builds and checks a package. A candidate report is made with it,
/// so a changed SDK builds and compares the candidate again; the public cases
/// run again only when the package content or [`current`] changed too.
pub(in crate::domains) fn builder() -> Result<String> {
    builder_digest(&sdk_root()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Rust sources that decide a verdict: whole files, or single functions
    /// of files that also hold unrelated code.
    const RULE_SOURCES: [(&str, &str, Option<&str>); 6] = [
        (
            "handoff/acceptance.rs",
            include_str!("handoff/acceptance.rs"),
            None,
        ),
        (
            "handoff/content.rs",
            include_str!("handoff/content.rs"),
            None,
        ),
        (
            "package_acceptance_cases.json",
            include_str!("package_acceptance_cases.json"),
            None,
        ),
        (
            "release/acceptance_criteria.rs",
            include_str!("release/acceptance_criteria.rs"),
            Some("fn operations_match("),
        ),
        (
            "release/acceptance_criteria.rs",
            include_str!("release/acceptance_criteria.rs"),
            Some("fn naming_mismatches("),
        ),
        (
            "release/acceptance_criteria.rs",
            include_str!("release/acceptance_criteria.rs"),
            Some("fn hints_match("),
        ),
    ];

    /// Comments, layout and tests do not decide a verdict.
    fn essence(source: &str, function: Option<&str>) -> String {
        let text = match function {
            Some(name) => {
                let start = source.find(name).expect(name);
                let end = source[start..].find("\n}\n").expect(name);
                &source[start..start + end]
            }
            None => source.split("#[cfg(test)]").next().unwrap(),
        };
        text.lines()
            .map(str::trim)
            .filter(|line| !line.starts_with("//"))
            .collect::<Vec<_>>()
            .concat()
            .split_whitespace()
            .collect()
    }

    #[test]
    fn the_rules_version_answers_for_the_rule_sources() {
        let sources: Vec<(String, String)> = RULE_SOURCES
            .iter()
            .map(|(file, text, function)| {
                (
                    format!("{file}#{}", function.unwrap_or_default()),
                    MaterialRef::digest(essence(text, *function).as_bytes()),
                )
            })
            .collect();
        let digest = configuration_hash(&sources);
        assert_eq!(
            RULES["sources_sha256"], digest,
            "决定公开用例结论的规则源码变了。请更新 crates/host/src/domains/trial_rules.json：\
             sources_sha256 写成 {digest}；同一候选可能得到不同结论时，还要升 version，\
             否则旧回执会继续有效"
        );
        let version: Vec<u32> = RULES["version"]
            .as_str()
            .unwrap()
            .split('.')
            .map(|part| part.parse().unwrap())
            .collect();
        assert_eq!(version.len(), 3);
    }

    #[test]
    fn comments_layout_and_tests_do_not_count_as_a_rule_change() {
        let rule = "fn a() {\n    let x = 1;\n}\n";
        let same = "// why\nfn a() { let x = 1;\n}\n#[cfg(test)]\nmod tests {}\n";
        assert_eq!(essence(rule, None), essence(same, None));
        assert_ne!(
            essence(rule, None),
            essence("fn a() { let x = 2; }\n", None)
        );
        assert_eq!(
            essence("fn b() {}\nfn a() {\nx\n}\n", Some("fn a(")),
            "fna(){x"
        );
    }

    #[test]
    fn the_identity_is_stable_and_does_not_name_the_host() {
        let first = current().unwrap();
        assert_eq!(current().unwrap(), first);
        let mut names: Vec<_> = first.as_object().unwrap().keys().collect();
        names.sort();
        assert_eq!(names, ["rules_version", "runner_sha256"]);
    }

    #[test]
    fn only_content_that_reaches_a_verdict_changes_the_runner_digest() {
        let tmp = tempfile::tempdir().unwrap();
        let sdk = tmp.path();
        for dir in ["lib/materials/__pycache__", "cli", "worker", "schemas"] {
            fs::create_dir_all(sdk.join(dir)).unwrap();
        }
        fs::write(sdk.join("lib/materials/service_trial.py"), b"a").unwrap();
        let before = runner_digest(sdk).unwrap();
        fs::write(sdk.join("catalog.json"), b"{}").unwrap();
        let builder = builder_digest(sdk).unwrap();
        for unrelated in [
            "package.json",
            "catalog.json",
            "cli/devdesk-domain.mjs",
            "lib/template.mjs",
            "worker/bootstrap.mjs",
            "schemas/rpc.schema.json",
            "lib/materials/.DS_Store",
            "lib/materials/__pycache__/service_trial.pyc",
        ] {
            fs::write(sdk.join(unrelated), b"changed").unwrap();
            assert_eq!(runner_digest(sdk).unwrap(), before, "{unrelated}");
        }
        assert_ne!(builder_digest(sdk).unwrap(), builder);
        fs::write(sdk.join("lib/materials/service_trial.py"), b"b").unwrap();
        let runner = runner_digest(sdk).unwrap();
        assert_ne!(runner, before);
        fs::write(sdk.join("lib/materials/office_documents.py"), b"new").unwrap();
        assert_ne!(runner_digest(sdk).unwrap(), runner);
    }
}
