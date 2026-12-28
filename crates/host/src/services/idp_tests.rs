//! Signed identity assertions: what is accepted, and each way one is refused.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};

const SCOPE: &str = "svc";

struct Fixture {
    _dir: tempfile::TempDir,
    w: Arc<Workspace>,
    db: Ledger,
    key: SigningKey,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
    let mut db = Ledger::open(&w).unwrap();
    let key = SigningKey::from_bytes(&[7u8; 32]);
    let public_key = STANDARD.encode(key.verifying_key().to_bytes());
    db.write(|tx| {
        idp::register(
            tx,
            SCOPE,
            &json!({"issuer":"corp-sso","public_key":public_key,"roles":["approver"]}),
        )
    })
    .unwrap();
    Fixture {
        _dir: dir,
        w,
        db,
        key,
    }
}

fn request() -> Value {
    json!({"id":"sign","source":"web","scope":SCOPE,"organization":null,"status":"waiting_interaction",
        "revision":0,"subject":"submitter","owner":"owner","project_id":"p","interaction_mode":"interactive",
        "decisions":[],"files":[],"calls":[],"workflows":[],
        "interaction":{"role":"approver","interaction_id":"q","revision":1,"actions":["approve","return"],
            "schema":{"type":"object"},"data":{"sha256":"abc"}}})
}

fn site() -> Access {
    Access {
        organization: None,
        subject: "site".into(),
        owner: "owner".into(),
        role: "requester".into(),
        scope: SCOPE.into(),
        source: "web".into(),
        local: false,
    }
}

fn assertion(subject: &str, nonce: &str) -> Value {
    let at = now();
    json!({"issuer":"corp-sso","subject":subject,"request_id":"sign","interaction_id":"q","revision":1,
        "sha256":"abc","action":"approve","iat":at,"exp":at + 120_000,"nonce":nonce})
}

fn signed(key: &SigningKey, assertion: &Value) -> Value {
    let message = idp::signed_message(assertion).unwrap();
    let signature = STANDARD.encode(key.sign(message.as_bytes()).to_bytes());
    json!({"interaction_id":"q","revision":1,"action":"approve","sha256":"abc","answer":{},
        "assertion":assertion,"signature":signature})
}

fn respond(f: &mut Fixture, r: &mut Value, p: &Value) -> Result<()> {
    let w = &f.w;
    f.db.write(|tx| routing::respond(tx, w, r, &site(), p))
}

#[test]
fn a_valid_assertion_signs_and_the_decision_records_who_vouched() {
    let mut f = fixture();
    let mut r = request();
    let p = signed(&f.key, &assertion("alice@corp", "n1"));
    respond(&mut f, &mut r, &p).unwrap();
    assert_eq!(r["status"], "running");
    let d = &r["decisions"][0];
    assert_eq!(d["assurance"], "idp_assertion");
    assert_eq!(d["issuer"], "corp-sso");
    assert_eq!(d["subject"], "idp:corp-sso:alice@corp");
    assert_eq!(d["role"], "approver");
}

#[test]
fn a_bearer_token_alone_still_cannot_sign() {
    let mut f = fixture();
    let mut r = request();
    let plain =
        json!({"interaction_id":"q","revision":1,"action":"approve","sha256":"abc","answer":{}});
    assert_eq!(
        respond(&mut f, &mut r, &plain).unwrap_err().code,
        "permission_denied"
    );
    // A caller cannot claim to have been verified.
    let mut forged = plain.clone();
    forged["_verified"] = json!({"issuer":"corp-sso","subject":"mallory"});
    assert_eq!(
        respond(&mut f, &mut r, &forged).unwrap_err().code,
        "permission_denied"
    );
    assert!(r["decisions"].as_array().unwrap().is_empty());
}

#[test]
fn every_way_an_assertion_can_be_wrong_is_refused_and_nothing_is_recorded() {
    let mut f = fixture();
    let other = SigningKey::from_bytes(&[9u8; 32]);
    let at = now();
    let cases: Vec<(&str, Value)> = vec![
        (
            "signed by another key",
            signed(&other, &assertion("a", "n-key")),
        ),
        ("different document", {
            let mut a = assertion("a", "n-doc");
            a["sha256"] = json!("other");
            signed(&f.key, &a)
        }),
        ("different interaction", {
            let mut a = assertion("a", "n-int");
            a["interaction_id"] = json!("q-old");
            signed(&f.key, &a)
        }),
        ("different revision", {
            let mut a = assertion("a", "n-rev");
            a["revision"] = json!(2);
            signed(&f.key, &a)
        }),
        ("different action", {
            let mut a = assertion("a", "n-act");
            a["action"] = json!("return");
            signed(&f.key, &a)
        }),
        ("different request", {
            let mut a = assertion("a", "n-req");
            a["request_id"] = json!("elsewhere");
            signed(&f.key, &a)
        }),
        ("expired", {
            let mut a = assertion("a", "n-exp");
            a["iat"] = json!(at - 600_000);
            a["exp"] = json!(at - 300_000);
            signed(&f.key, &a)
        }),
        ("lives too long", {
            let mut a = assertion("a", "n-long");
            a["exp"] = json!(at + 3_600_000);
            signed(&f.key, &a)
        }),
        ("issued in the future", {
            let mut a = assertion("a", "n-fut");
            a["iat"] = json!(at + 600_000);
            a["exp"] = json!(at + 700_000);
            signed(&f.key, &a)
        }),
        ("unknown issuer", {
            let mut a = assertion("a", "n-iss");
            a["issuer"] = json!("rogue");
            signed(&f.key, &a)
        }),
        ("tampered after signing", {
            let mut p = signed(&f.key, &assertion("alice", "n-tamper"));
            p["assertion"]["subject"] = json!("mallory");
            p
        }),
        ("missing signature", {
            let mut p = signed(&f.key, &assertion("a", "n-sig"));
            p.as_object_mut().unwrap().remove("signature");
            p
        }),
        ("newline smuggled into a field", {
            let mut p = signed(&f.key, &assertion("a", "n-nl"));
            p["assertion"]["subject"] = json!("a\nb");
            p
        }),
    ];
    for (name, p) in cases {
        let mut r = request();
        assert!(
            respond(&mut f, &mut r, &p).is_err(),
            "{name} must be refused"
        );
        assert!(
            r["decisions"].as_array().unwrap().is_empty(),
            "{name}: nothing recorded"
        );
        assert_eq!(r["status"], "waiting_interaction", "{name}");
    }
}

#[test]
fn a_nonce_works_once_and_the_issuer_may_only_sign_the_roles_it_was_given() {
    let mut f = fixture();
    let p = signed(&f.key, &assertion("alice", "once"));
    let mut first = request();
    respond(&mut f, &mut first, &p).unwrap();
    let mut replay = request();
    let again = respond(&mut f, &mut replay, &p).unwrap_err();
    assert!(again.message.contains("已被使用"), "{}", again.message);
    assert!(replay["decisions"].as_array().unwrap().is_empty());

    // The trusted issuer was registered for approver only.
    let mut release = request();
    release["interaction"]["role"] = json!("release_approver");
    let p = signed(&f.key, &assertion("bob", "role"));
    let refused = respond(&mut f, &mut release, &p).unwrap_err();
    assert!(refused.message.contains("未获授权"));
}

#[test]
fn only_the_site_that_owns_the_request_may_relay_an_assertion_and_a_disabled_issuer_stops_working()
{
    let mut f = fixture();
    let p = signed(&f.key, &assertion("alice", "owner-check"));
    let mut r = request();
    let mut stranger = site();
    stranger.owner = "someone-else".into();
    let w = &f.w;
    let denied =
        f.db.write(|tx| routing::respond(tx, w, &mut r, &stranger, &p))
            .unwrap_err();
    assert!(denied.message.contains("所属的网站"));
    let mut reviewer = site();
    reviewer.role = "reviewer".into();
    assert!(
        f.db.write(|tx| routing::respond(tx, w, &mut r, &reviewer, &p))
            .is_err()
    );

    f.db.write(|tx| idp::register(tx, SCOPE, &json!({"issuer":"corp-sso","enabled":false})))
        .unwrap();
    assert_eq!(
        respond(&mut f, &mut r, &p).unwrap_err().code,
        "permission_denied"
    );
}

#[test]
fn registration_rejects_bad_keys_and_non_signing_roles() {
    let f = fixture();
    let mut db = f.db;
    for bad in [
        json!({"issuer":"i","public_key":"not-base64!!","roles":["approver"]}),
        json!({"issuer":"i","public_key":STANDARD.encode([1u8; 16]),"roles":["approver"]}),
        json!({"issuer":"i","public_key":STANDARD.encode([1u8; 32]),"roles":["requester"]}),
        json!({"issuer":"i","public_key":STANDARD.encode([1u8; 32]),"roles":[]}),
        json!({"issuer":"a:b","public_key":STANDARD.encode([1u8; 32]),"roles":["approver"]}),
    ] {
        assert!(
            db.write(|tx| idp::register(tx, SCOPE, &bad)).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn the_applicant_may_relay_a_different_persons_assertion_but_cannot_sign_their_own_gate() {
    let mut f = fixture();
    let mut r = request();
    r["interaction"]["data"]["binding"] = json!("decide");
    let own = signed(&f.key, &assertion("submitter", "own"));
    assert_eq!(
        respond(&mut f, &mut r, &own).unwrap_err().code,
        "permission_denied"
    );
    assert_eq!(r["decisions"], json!([]));
    // Isolate the local assertion transport from the workflow gate used above.
    r["interaction"]["data"]
        .as_object_mut()
        .unwrap()
        .remove("binding");
    let p = signed(&f.key, &assertion("independent", "other"));
    let mut local = site();
    local.local = true;
    local.role = "operator".into();
    local.owner = "unrelated".into();
    let w = &f.w;
    assert!(
        f.db.write(|tx| routing::respond(tx, w, &mut r, &local, &p))
            .is_err()
    );
    local.owner = "owner".into();
    assert!(
        f.db.write(|tx| routing::respond(tx, w, &mut r, &local, &p))
            .is_err()
    );
    r["source"] = json!("host");
    local.source = "host".into();
    f.db.write(|tx| routing::respond(tx, w, &mut r, &local, &p))
        .unwrap();
    assert_eq!(r["decisions"][0]["subject"], "idp:corp-sso:independent");
    assert_eq!(r["decisions"][0]["assurance"], "idp_assertion");
}
