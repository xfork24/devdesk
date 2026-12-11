//! Phase 5 acceptance tests:
//! 1. 20 concurrent Domain Protocol v3 packages activated & queried simultaneously
//! 2. Persistent `DomainWorkerPool` concurrent multiplexing across 20 domains (warm reuse + LRU eviction + zero cross-domain blocking during hot upgrade)
//! 3. Cross-runtime Ed25519 signature verification (Node.js `sdk/domain/lib/sign.mjs` -> Rust RFC 8032 verifier)
//! 4. Install-time permission review (`review_digest` TOCTOU guard, `require_trusted_signature`, single-byte tamper rejection)
#![cfg(feature = "test-fixtures")]

use devdesk_adapters::domain_packages::{
    DomainPackages,
    worker::{DomainWorkerPool, WorkerBackend, WorkerPoolConfig},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::Write,
    path::Path,
    process::Command,
    sync::{Arc, Barrier},
    time::{Duration, Instant},
};

fn sha256_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn build_minimal_v3_package(id: &str, version: &str, marker: &str) -> (Vec<u8>, Vec<u8>) {
    let handler_name = format!("{id}.ping");
    let worker_src = format!(
        "let seq = 0;\nexport const handlers = {{\n  \"{handler_name}\": (input) => ({{ domain: \"{id}\", version: \"{version}\", marker: \"{marker}\", seq: ++seq, echo: input }}),\n}};\n"
    );
    let worker_bytes = worker_src.into_bytes();
    let manifest = json!({
        "format": 2,
        "id": id,
        "version": version,
        "domain_protocol": 3,
        "requires": { "host": "0.6.0", "handlers": [], "extensions": [], "rpc": [] },
        "files": {
            "runtime/worker.mjs": sha256_hex(&worker_bytes),
        },
        "runtime": {
            "entry": "runtime/worker.mjs",
            "handlers": {
                handler_name: {
                    "input_schema": { "type": "object" },
                    "output_schema": { "type": "object" }
                }
            }
        }
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).unwrap();
    let mut entries = BTreeMap::new();
    entries.insert("manifest.json".to_owned(), manifest_bytes);
    entries.insert("runtime/worker.mjs".to_owned(), worker_bytes.clone());
    (write_zip(&entries), worker_bytes)
}

fn write_zip(entries: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in entries {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(body).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn twenty_concurrent_domains_persistent_pool_and_zero_disruption_hot_upgrade() {
    let temp = tempfile::tempdir().unwrap();
    let packages = Arc::new(DomainPackages::open(temp.path(), temp.path()).unwrap());
    let pool = Arc::new(DomainWorkerPool::new(WorkerPoolConfig {
        backend: WorkerBackend::LocalNode,
        max_total: 24, // Production capacity: keeps all 20 concurrent domains warm!
        max_per_package: 2,
        max_calls_per_worker: 200,
        idle_ttl: Duration::from_secs(60),
    }));

    let mut domains = Vec::new();
    for i in 1..=20usize {
        let id = format!("scale-domain-{i:02}");
        let (archive, worker_bytes) = build_minimal_v3_package(&id, "0.1.0", "v1");
        let (digest, epoch) = packages.activate_for_test(&archive).unwrap();
        domains.push((id, digest, epoch, worker_bytes));
    }

    let snapshot = packages.events_snapshot().unwrap();
    assert_eq!(
        snapshot["domains"].as_array().unwrap().len(),
        20,
        "all 20 domains must be simultaneously enabled"
    );

    // Run 20 concurrent threads (one per domain, 4 calls each = 80 worker calls) while
    // simultaneously hot-upgrading `scale-domain-01` from 0.1.0 -> 0.2.0!
    let barrier = Arc::new(Barrier::new(21));
    let started = Instant::now();
    let mut handles = Vec::new();
    for (id, digest, epoch, worker_bytes) in domains {
        let packages = packages.clone();
        let pool = pool.clone();
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            let handler = format!("{id}.ping");
            for round in 0..4usize {
                // Status lookup under per-domain read lock never blocks on other domains' upgrades.
                let status = packages.status_for(Some(&id)).unwrap();
                assert_eq!(status["active"]["id"], id);
                let result = pool
                    .invoke_for_test(
                        &id,
                        &digest,
                        &worker_bytes,
                        &handler,
                        json!({"round": round}),
                        Duration::from_secs(10),
                    )
                    .unwrap();
                assert_eq!(result["domain"], id);
                assert_eq!(result["echo"]["round"], round);
            }
            assert!(epoch >= 1);
        }));
    }

    // Thread 21: hot-upgrade scale-domain-01 to 0.2.0 while the 20 domains run!
    let up_packages = packages.clone();
    let up_barrier = barrier.clone();
    let upgrader = std::thread::spawn(move || {
        let (archive_v2, _) = build_minimal_v3_package("scale-domain-01", "0.2.0", "v2");
        up_barrier.wait();
        let (digest_v2, epoch_v2) = up_packages.activate_for_test(&archive_v2).unwrap();
        (digest_v2, epoch_v2)
    });

    for h in handles {
        h.join().unwrap();
    }
    let (digest_v2, epoch_v2) = upgrader.join().unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(20),
        "20 concurrent domains x 4 calls took too long: {elapsed:?}"
    );
    let stats = pool.stats();
    assert_eq!(stats["calls_served"], 80);
    assert!(
        stats["reuses"].as_u64().unwrap() >= 60,
        "persistent pool must reuse warm workers across 20 domains: {stats}"
    );
    assert!(
        stats["spawns"].as_u64().unwrap() <= 20,
        "at most 1 worker spawn per domain when 1 thread per domain: {stats}"
    );
    assert_eq!(stats["idle_workers"], 20);

    // Also verify bounded LRU eviction when pool cap < active domain count!
    let bounded_pool = DomainWorkerPool::new(WorkerPoolConfig {
        backend: WorkerBackend::LocalNode,
        max_total: 6,
        max_per_package: 1,
        max_calls_per_worker: 200,
        idle_ttl: Duration::from_secs(60),
    });
    for i in 1..=10usize {
        let id = format!("lru-domain-{i:02}");
        let (_, worker_bytes) = build_minimal_v3_package(&id, "0.1.0", "lru");
        bounded_pool
            .invoke_for_test(
                &id,
                &format!("dig-{i:02}"),
                &worker_bytes,
                &format!("{id}.ping"),
                json!({}),
                Duration::from_secs(5),
            )
            .unwrap();
    }
    let bounded_stats = bounded_pool.stats();
    assert_eq!(bounded_stats["idle_workers"], 6);
    assert!(bounded_stats["evictions"].as_u64().unwrap() >= 4);
    // Confirm scale-domain-01 upgraded cleanly while all other 19 domains remain enabled!
    let after = packages.events_snapshot().unwrap();
    let list = after["domains"].as_array().unwrap();
    assert_eq!(list.len(), 20);
    let d1 = list.iter().find(|d| d["id"] == "scale-domain-01").unwrap();
    assert_eq!(d1["version"], "0.2.0");
    assert_eq!(d1["digest"], digest_v2);
    assert_eq!(d1["epoch"], epoch_v2);
}

#[test]
fn node_sdk_ed25519_signature_verified_by_rust_host_with_permission_review_and_tamper_rejection() {
    let temp = tempfile::tempdir().unwrap();
    let packages = DomainPackages::open(temp.path(), temp.path()).unwrap();
    let (unsigned_archive, _) = build_minimal_v3_package("acme-signed", "1.0.0", "signed");
    let unsigned_zip = temp.path().join("acme-unsigned.zip");
    let signed_zip = temp.path().join("acme-signed.zip");
    let priv_pem = temp.path().join("acme.pem");
    let pub_file = temp.path().join("acme.pub");
    std::fs::write(&unsigned_zip, &unsigned_archive).unwrap();

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let cli = repo_root.join("sdk/domain/cli/devdesk-domain.mjs");

    // 1. Generate real Ed25519 keypair via SDK CLI.
    let keygen = Command::new("node")
        .arg(&cli)
        .args([
            "keygen",
            "--out-private",
            priv_pem.to_str().unwrap(),
            "--out-public",
            pub_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        keygen.status.success(),
        "keygen failed: {}",
        String::from_utf8_lossy(&keygen.stderr)
    );
    let pub_b64 = std::fs::read_to_string(&pub_file)
        .unwrap()
        .trim()
        .to_owned();

    // 2. Sign the ZIP using Node.js `node:crypto` Ed25519 via SDK CLI.
    let sign = Command::new("node")
        .arg(&cli)
        .args([
            "sign",
            unsigned_zip.to_str().unwrap(),
            "--key",
            priv_pem.to_str().unwrap(),
            "--key-id",
            "acme-release-k1",
            "--publisher",
            "Acme Logistics Corp",
            "--out",
            signed_zip.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        sign.status.success(),
        "sign failed: {}",
        String::from_utf8_lossy(&sign.stderr)
    );
    let signed_archive = std::fs::read(&signed_zip).unwrap();

    // 3. Unsigned archive rejected when trusted signature is required.
    let err_unsigned = packages
        .install_with_options(&unsigned_archive, None, true)
        .unwrap_err();
    assert_eq!(err_unsigned.code, "domain_signature_required");

    // 4. Signed archive before trusting key: cryptographically VALID ("self_signed"),
    //    but rejected when trusted signature is required!
    let pre_review = packages.review(&signed_archive).unwrap();
    assert_eq!(pre_review["signature"]["status"], "self_signed");
    assert!(
        pre_review["risk_flags"]
            .as_array()
            .unwrap()
            .contains(&json!("untrusted_signer"))
    );
    let err_untrusted = packages
        .install_with_options(&signed_archive, None, true)
        .unwrap_err();
    assert_eq!(err_untrusted.code, "domain_signature_untrusted");

    // 5. Register publisher public key in Host trust store -> review upgrades to "trusted"!
    packages
        .add_trusted_key("acme-release-k1", "Acme Logistics Corp", &pub_b64)
        .unwrap();
    let trusted_review = packages.review(&signed_archive).unwrap();
    assert_eq!(trusted_review["signature"]["status"], "trusted");
    assert_eq!(
        trusted_review["signature"]["publisher"],
        "Acme Logistics Corp"
    );
    assert_eq!(trusted_review["risk_flags"], json!([]));
    let review_digest = trusted_review["review_digest"].as_str().unwrap().to_owned();

    // 6. Mismatched review_digest is rejected (TOCTOU protection).
    let err_toctou = packages
        .install_with_options(&signed_archive, Some("0".repeat(64).as_str()), true)
        .unwrap_err();
    assert_eq!(err_toctou.code, "domain_review_mismatch");

    // 7. Matching review_digest + require_trusted_signature succeeds!
    let installed = packages
        .install_with_options(&signed_archive, Some(&review_digest), true)
        .unwrap();
    assert_eq!(installed["signature"]["status"], "trusted");
    assert_eq!(installed["review_digest"], review_digest);

    // 8. Tampering with 1 byte of runtime/worker.mjs inside the signed ZIP is unconditionally rejected!
    let mut zip_in = zip::ZipArchive::new(std::io::Cursor::new(&signed_archive)).unwrap();
    let mut tampered_entries = BTreeMap::new();
    for i in 0..zip_in.len() {
        let mut entry = zip_in.by_index(i).unwrap();
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut buf).unwrap();
        if entry.name().unwrap() == "runtime/worker.mjs" {
            buf.extend_from_slice(b"// tampered\n");
        }
        tampered_entries.insert(entry.name().unwrap().into_owned(), buf);
    }
    let tampered_zip = write_zip(&tampered_entries);
    let err_tampered = packages.review(&tampered_zip).unwrap_err();
    assert_eq!(err_tampered.code, "domain_signature_invalid");
    let err_tampered_install = packages.install(&tampered_zip).unwrap_err();
    assert_eq!(err_tampered_install.code, "domain_signature_invalid");

    // 9. A deployment may pin the signer for one domain while leaving community policy independent.
    let policy_path = temp.path().join("domain-release-trust.json");
    let set_policy = |keys: Value| {
        std::fs::write(
            &policy_path,
            json!({"domains":{"acme-signed":keys}}).to_string(),
        )
        .unwrap();
    };
    let original_key = json!({"key_id":"acme-release-k1","publisher":"Official Acme","public_key":pub_b64,"added_at":1});
    let next_zip = temp.path().join("next.zip");
    let next_key = temp.path().join("next.pub");
    let (next_version, _) = build_minimal_v3_package("acme-signed", "1.0.1", "rotated");
    std::fs::write(&next_zip, next_version).unwrap();
    let module = repo_root.join("sdk/domain/lib/sign.mjs");
    let rotate = Command::new("node").arg("--input-type=module").arg("-e").arg(r#"
        import fs from 'node:fs';
        import { pathToFileURL } from 'node:url';
        const [module, zip, pub] = process.argv.slice(1);
        const { createHash } = await import('node:crypto');
        const mod = pathToFileURL(module);
        const { generateKeyPair, signEntries } = await import(mod);
        const { zip: pack, unzip } = await import(new URL('zip.mjs', mod));
        const entries = unzip(fs.readFileSync(zip));
        const manifest = JSON.parse(entries['manifest.json']);
        manifest.ui = {
            contributions: 'ui/contributions.json',
            targets: [{renderer:'web.react', sdk:1, isolation:'inline',
                bindings:[{contribution:'acme-signed.home', entry:'ui/web/page.mjs', export:'Page', home:true}]}],
        };
        const web = {
            'ui/contributions.json': JSON.stringify([{id:'acme-signed.home', title:'Home', kind:'page',
                context:'project', query:'acme-signed.ping', fields:[]}]),
            'ui/web/page.mjs': 'export function Page() {}',
        };
        for (const [path, body] of Object.entries(web)) {
            entries[path] = Buffer.from(body);
            manifest.files[path] = createHash('sha256').update(body).digest('hex');
        }
        entries['manifest.json'] = Buffer.from(JSON.stringify(manifest));
        const key = generateKeyPair();
        fs.writeFileSync(pub, key.publicKeyBase64);
        fs.writeFileSync(zip, pack(signEntries(entries, { ...key, keyId: 'acme-release-k2', publisher: 'Acme' }).entries));
    "#).args([module, next_zip.clone(), next_key.clone()]).output().unwrap();
    assert!(
        rotate.status.success(),
        "{}",
        String::from_utf8_lossy(&rotate.stderr)
    );
    let rotated_archive = std::fs::read(next_zip).unwrap();
    let rotated_key = json!({"key_id":"acme-release-k2","publisher":"Official Acme","public_key":std::fs::read_to_string(next_key).unwrap(),"added_at":2});

    drop(packages);
    set_policy(json!([original_key]));
    let packages = DomainPackages::open(temp.path(), temp.path()).unwrap();
    assert_eq!(
        packages.install(&signed_archive).unwrap()["signature"]["publisher"],
        "Official Acme"
    );
    assert_eq!(
        packages.install(&rotated_archive).unwrap_err().code,
        "domain_signature_untrusted"
    );
    assert_eq!(
        packages.install(&unsigned_archive).unwrap_err().code,
        "domain_signature_required"
    );
    let (community, _) = build_minimal_v3_package("community-other", "1.0.0", "community");
    assert_eq!(
        packages.install(&community).unwrap()["signature"]["status"],
        "unsigned"
    );

    drop(packages);
    set_policy(json!([original_key, rotated_key]));
    let packages = DomainPackages::open(temp.path(), temp.path()).unwrap();
    assert!(packages.install(&signed_archive).is_ok());
    assert!(packages.install(&rotated_archive).is_ok());
    packages.activate_for_test(&rotated_archive).unwrap();
    assert_eq!(
        packages.status().unwrap()["targets"][0]["isolation"],
        "iframe"
    );
    packages.activate_for_test(&signed_archive).unwrap();
    assert_eq!(packages.status().unwrap()["active"]["version"], "1.0.0");

    drop(packages);
    set_policy(json!([rotated_key]));
    let packages = DomainPackages::open(temp.path(), temp.path()).unwrap();
    assert!(packages.status().unwrap()["active"].is_null());
    assert!(
        packages
            .installed()
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["digest"] == installed["digest"])
    );
    assert_eq!(
        packages.install(&signed_archive).unwrap_err().code,
        "domain_signature_untrusted"
    );
    assert_eq!(
        packages.install(&rotated_archive).unwrap()["signature"]["key_id"],
        "acme-release-k2"
    );
    assert_eq!(
        packages
            .activate(
                installed["digest"].as_str().unwrap(),
                packages.epoch().unwrap(),
                |_| Ok(()),
                |_| Ok(())
            )
            .unwrap_err()
            .code,
        "domain_signature_untrusted"
    );
}
