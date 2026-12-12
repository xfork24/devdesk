//! Exercise the production network adapter with short-lived local certificates.
use base64::{Engine, engine::general_purpose::STANDARD};
use devdesk_adapters::peer_link::Endpoint;
use devdesk_core::peer_transport::{Acknowledgement as Ack, Exchange, Packet, PeerTransport};
use ed25519_dalek::SigningKey;
use serde_json::json;
use std::{
    fs,
    net::TcpListener,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

#[test]
fn mutual_tls_routes_only_authenticated_peer_packets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let cert = |args: &str| {
        let run = Command::new("openssl")
            .current_dir(path)
            .args(args.split_whitespace())
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
    };
    fs::write(path.join("ext"),"basicConstraints=CA:FALSE\nsubjectAltName=DNS:site.test\nextendedKeyUsage=serverAuth,clientAuth\n").unwrap();
    cert("req -x509 -nodes -newkey rsa:2048 -days 1 -keyout ca.key -out ca.crt -subj /CN=TestCA");
    let slots = [0, 1].map(|_| TcpListener::bind("127.0.0.1:0").unwrap());
    let ports = slots.each_ref().map(|s| s.local_addr().unwrap().port());
    drop(slots);
    let seeds = [[14; 32], [21; 32]];
    for i in 0..2 {
        cert(&format!(
            "req -nodes -newkey rsa:2048 -keyout {i}.key -out req -subj /CN=site.test"
        ));
        cert(&format!(
            "x509 -req -in req -CA ca.crt -CAkey ca.key -set_serial {} -extfile ext -days 1 -out {i}.crt",
            i + 1
        ));
    }
    let open = |i: usize, name: &str| {
        let file = path.join(format!("{i}.json"));
        fs::write(&file,json!({"listen_port":ports[i],"peer_port":ports[1-i],
            "signing_seed":STANDARD.encode(seeds[i]),
            "peer_public_key":STANDARD.encode(SigningKey::from_bytes(&seeds[1-i]).verifying_key().to_bytes()),
            "network":{"listen_address":"127.0.0.1","peer_address":"127.0.0.1","peer_name":name,
              "ca":"ca.crt","certificate":format!("{i}.crt"),"key":format!("{i}.key")}
        }).to_string()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for f in [file.clone(), path.join(format!("{i}.key"))] {
                fs::set_permissions(f, fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        Endpoint::open(&file).unwrap()
    };
    let sites = [0, 1].map(|i| open(i, "site.test"));
    let received = Arc::new(AtomicUsize::new(0));
    for site in &sites {
        let peer = site.hosts()[1].clone();
        let counter = received.clone();
        site.listen(move |source, p| {
            assert_eq!(source, peer);
            assert_eq!(p.id, "query");
            counter.fetch_add(1, Ordering::Relaxed);
            Ok(Ack::Missing)
        })
        .unwrap();
    }
    let mut packet = Packet {
        project_id: "local".into(),
        session_id: "s".into(),
        binding: "b".into(),
        id: "query".into(),
        digest: "d".into(),
        operation: Exchange::Lookup,
    };
    for site in &sites {
        assert_eq!(site.exchange(&packet).unwrap(), Ack::Missing);
    }
    assert!(open(0, "other.test").exchange(&packet).is_err());
    packet.digest = "x".repeat(65536);
    assert!(sites[1].exchange(&packet).is_err());
    assert_eq!(received.load(Ordering::Relaxed), 2);
}
