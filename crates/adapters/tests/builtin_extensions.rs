//! Extensions that ship with the Host are enabled at start by the release key compiled into it,
//! without an operator's review, and an operator can still switch one off.
#![cfg(feature = "test-fixtures")]

use devdesk_adapters::{
    domain_packages::{DomainPackages, signature::TrustedKey},
    external_extensions::{
        EXTERNAL_EXTENSION_SIGNING_DOMAIN, canonical_extension_digest, shutdown_external_extensions,
    },
};
use devdesk_core::extension_for_handler;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command, sync::Mutex};

/// The extension registry is process-wide.
static REGISTRY: Mutex<()> = Mutex::new(());

const SOURCE: &str = r#"#!NODE
import readline from "node:readline";
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
rl.on("line", (line) => {
  if (!line.trim()) return;
  const { id, method } = JSON.parse(line);
  if (method === "extension.describe") {
    send({ id, result: { id: "acme.shipped", version: VERSION, handlers: ["acme.shipped.hello"], rpc_methods: [] } });
  } else {
    send({ id, error: { code: -32601, message: "unknown", data: { code: "method_not_found" } } });
  }
});
"#;

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A bundle signed with a fresh key, and that key as a trust anchor.
fn bundle(dir: &Path) -> TrustedKey {
    bundle_version(dir, 1, &[])
}

fn bundle_version(dir: &Path, version: u32, satisfies: &[u32]) -> TrustedKey {
    fs::create_dir_all(dir.join("bin")).unwrap();
    let node = Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .unwrap();
    let node = String::from_utf8(node.stdout).unwrap().trim().to_owned();
    let source = SOURCE
        .replacen("#!NODE", &format!("#!{node}"), 1)
        .replace("VERSION", &version.to_string());
    let exec = dir.join("bin/main.mjs");
    fs::write(&exec, &source).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exec, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut manifest = json!({
        "format": 1, "id": "acme.shipped", "version": version, "privileged": false,
        "executable": "bin/main.mjs", "executable_sha256": sha256(source.as_bytes()),
        "sandbox_profile": "unsandboxed", "handlers": [{"name": "acme.shipped.hello"}]
    });
    if !satisfies.is_empty() {
        manifest["satisfies"] = json!(satisfies);
    }
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).unwrap();
    fs::write(dir.join("extension.json"), &manifest_bytes).unwrap();
    let digest = canonical_extension_digest(&manifest_bytes, &sha256(source.as_bytes()));
    let script = format!(
        r#"const c=require("node:crypto");const {{publicKey,privateKey}}=c.generateKeyPairSync("ed25519");
const spki=publicKey.export({{type:"spki",format:"der"}});
const msg=Buffer.concat([Buffer.from({domain:?},"utf8"),Buffer.from({digest:?},"utf8")]);
process.stdout.write(JSON.stringify({{public_key:spki.subarray(spki.length-32).toString("base64"),signature:c.sign(null,msg,privateKey).toString("base64")}}));"#,
        domain = String::from_utf8(EXTERNAL_EXTENSION_SIGNING_DOMAIN.to_vec()).unwrap(),
    );
    let signed = Command::new("node").arg("-e").arg(script).output().unwrap();
    assert!(signed.status.success());
    let signed: Value = serde_json::from_slice(&signed.stdout).unwrap();
    fs::write(
        dir.join("extension.sig.json"),
        json!({"algorithm":"ed25519","key_id":"release","publisher":"DevDesk",
            "public_key":signed["public_key"],"payload_digest":digest,
            "signature":signed["signature"]})
        .to_string(),
    )
    .unwrap();
    TrustedKey {
        key_id: "release".into(),
        publisher: "DevDesk".into(),
        public_key: signed["public_key"].as_str().unwrap().to_owned(),
        added_at: 0,
    }
}

fn status(packages: &DomainPackages) -> (String, Option<String>) {
    let list = packages.external_extensions().unwrap();
    let entry = list["extensions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["builtin"] == true)
        .expect("a bundled extension is listed")
        .clone();
    (
        entry["status"].as_str().unwrap().to_owned(),
        entry["degraded_reason"].as_str().map(str::to_owned),
    )
}

fn open(root: &Path, bundled: &Path, keys: &[TrustedKey]) -> DomainPackages {
    fs::create_dir_all(root).unwrap();
    DomainPackages::open_with_bundled(root, root, Some((bundled, keys))).unwrap()
}

#[test]
fn a_bundle_signed_by_the_compiled_in_key_is_enabled_at_start_without_review() {
    let _serial = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let shipped = temp.path().join("extensions");
    let key = bundle(&shipped.join("shipped"));
    let packages = open(
        &temp.path().join("data"),
        &shipped,
        std::slice::from_ref(&key),
    );
    assert!(extension_for_handler("acme.shipped.hello").is_some());
    assert_eq!(status(&packages), ("active".into(), None));
    shutdown_external_extensions();
}

#[test]
fn a_bundle_the_key_does_not_vouch_for_is_skipped_and_the_host_still_starts() {
    let _serial = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let shipped = temp.path().join("extensions");
    let _signer = bundle(&shipped.join("shipped"));
    let other = bundle(&temp.path().join("elsewhere"));

    // Another key: the signature is not trusted.
    let packages = open(
        &temp.path().join("data"),
        &shipped,
        std::slice::from_ref(&other),
    );
    assert!(extension_for_handler("acme.shipped.hello").is_none());
    assert_eq!(status(&packages).0, "degraded");
    drop(packages);

    // No key at all, as in a build that compiled none in.
    let packages = open(&temp.path().join("data2"), &shipped, &[]);
    assert!(extension_for_handler("acme.shipped.hello").is_none());
    assert_eq!(status(&packages).0, "degraded");
    drop(packages);

    // A changed executable is never run.
    let key = bundle(&temp.path().join("tampered/shipped"));
    fs::write(
        temp.path().join("tampered/shipped/bin/main.mjs"),
        "#!/bin/sh\nexit 0\n",
    )
    .unwrap();
    let packages = open(
        &temp.path().join("data3"),
        &temp.path().join("tampered"),
        std::slice::from_ref(&key),
    );
    assert!(extension_for_handler("acme.shipped.hello").is_none());
    assert_eq!(status(&packages).0, "degraded");
    shutdown_external_extensions();
}

#[test]
fn an_operator_can_switch_a_bundled_extension_off_and_the_choice_survives_a_restart() {
    let _serial = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let shipped = temp.path().join("extensions");
    let key = bundle(&shipped.join("shipped"));
    let data = temp.path().join("data");
    let packages = open(&data, &shipped, std::slice::from_ref(&key));
    assert!(extension_for_handler("acme.shipped.hello").is_some());

    let off = packages.disable_external_extension("acme.shipped").unwrap();
    assert_eq!(off["unregistered"], true);
    assert!(extension_for_handler("acme.shipped.hello").is_none());
    drop(packages);

    let packages = open(&data, &shipped, std::slice::from_ref(&key));
    assert!(extension_for_handler("acme.shipped.hello").is_none());
    assert_eq!(status(&packages).0, "disabled");

    // Registering it by hand is the way back on.
    packages
        .add_trusted_key("release", "DevDesk", &key.public_key)
        .unwrap();
    let review = devdesk_adapters::external_extensions::review_external_extension(
        &shipped.join("shipped"),
        &packages.trusted_keys().unwrap(),
    )
    .unwrap();
    packages
        .enable_external_extension(
            &shipped.join("shipped"),
            review["review_digest"].as_str().unwrap(),
            true,
            false,
        )
        .unwrap();
    assert!(extension_for_handler("acme.shipped.hello").is_some());
    shutdown_external_extensions();
}

#[test]
fn an_extension_the_operator_registered_wins_over_the_bundled_one() {
    let _serial = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let shipped = temp.path().join("extensions");
    let key = bundle(&shipped.join("shipped"));
    let data = temp.path().join("data");
    // Start without bundled extensions, as an older Host did, and register by hand.
    fs::create_dir_all(&data).unwrap();
    let packages = DomainPackages::open_with_bundled(&data, &data, None).unwrap();
    packages
        .add_trusted_key("release", "DevDesk", &key.public_key)
        .unwrap();
    let review = devdesk_adapters::external_extensions::review_external_extension(
        &shipped.join("shipped"),
        &packages.trusted_keys().unwrap(),
    )
    .unwrap();
    packages
        .enable_external_extension(
            &shipped.join("shipped"),
            review["review_digest"].as_str().unwrap(),
            true,
            false,
        )
        .unwrap();
    drop(packages);
    shutdown_external_extensions();

    let packages = open(&data, &shipped, std::slice::from_ref(&key));
    assert!(extension_for_handler("acme.shipped.hello").is_some());
    assert_eq!(
        status(&packages),
        ("operator".into(), Some("operator_registered".into()))
    );
    shutdown_external_extensions();
}

#[test]
fn an_upgraded_extension_answers_for_the_version_it_replaces() {
    let _serial = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let shipped = temp.path().join("extensions");
    let key = bundle_version(&shipped.join("shipped"), 2, &[1]);
    let _packages = open(
        &temp.path().join("data"),
        &shipped,
        std::slice::from_ref(&key),
    );
    // A package written against version 1 and one written against version 2 both resolve.
    for requirement in ["acme.shipped/1", "acme.shipped/2"] {
        let group = devdesk_core::extensions::extension_group(requirement)
            .unwrap_or_else(|| panic!("{requirement} resolves"));
        assert_eq!(group.reference(), "acme.shipped/2");
    }
    assert!(devdesk_core::extensions::extension_group("acme.shipped/3").is_none());
    let capabilities = devdesk_core::domain_protocol::Capabilities::current();
    let requires = |reference: &str| devdesk_core::domain_protocol::Requires {
        extensions: vec![reference.into()],
        ..Default::default()
    };
    capabilities.negotiate(&requires("acme.shipped/1")).unwrap();
    assert!(capabilities.negotiate(&requires("acme.shipped/3")).is_err());
    shutdown_external_extensions();
}

#[test]
fn a_manifest_may_only_claim_lower_distinct_versions() {
    let _serial = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    for (version, satisfies) in [
        (2, vec![2]),
        (2, vec![3]),
        (1, vec![1]),
        (3, vec![1, 1]),
        (2, vec![0]),
    ] {
        let dir = temp.path().join(format!("bad-{version}-{satisfies:?}"));
        let key = bundle_version(&dir, version, &satisfies);
        let error = devdesk_adapters::external_extensions::register_external_extension(
            &dir,
            std::slice::from_ref(&key),
            None,
            true,
        )
        .unwrap_err();
        assert!(
            error.message.contains("兼容版本"),
            "{version} {satisfies:?}: {}",
            error.message
        );
    }
    shutdown_external_extensions();
}
