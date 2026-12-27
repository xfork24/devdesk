//! `schemas/target-protocol.schema.json` is what others build targets from. These tests fail
//! when the Adapter sends, accepts or refuses something else than the schema says.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use devdesk_adapters::domain_packages::DomainPackages;
use ed25519_dalek::{Signer, SigningKey};

const SCHEMA: &str = include_str!("../../../../../schemas/target-protocol.schema.json");
const CASES: &str = include_str!("../../../../../tests/fixtures/target-protocol/cases.json");
const NOW: u64 = 1_800_000_000_000;

/// Whether `value` is a `$defs/<name>` of the published schema.
fn described(name: &str, value: &Value) -> bool {
    let mut schema: Value = serde_json::from_str(SCHEMA).unwrap();
    schema["$ref"] = json!(format!("#/$defs/{name}"));
    DomainPackages::validate_service(&schema, value).is_ok()
}

struct Case {
    definition: String,
    title: String,
    value: Value,
    valid: bool,
    host: bool,
}

impl Case {
    /// What the schema and, where it is asked, the Host say about it against the file.
    fn differs<T: std::fmt::Debug>(&self, answer: Option<Outcome<T>>) -> Vec<String> {
        let mut found = vec![];
        if described(&self.definition, &self.value) != self.valid {
            found.push(format!("{}: the schema decides otherwise", self.title));
        }
        if let Some(answer) = answer.filter(|answer| answer.is_ok() != self.host) {
            found.push(format!("{}: the Host answers {answer:?}", self.title));
        }
        found
    }
}

fn set(value: &mut Value, pointer: &str, wanted: &Value) {
    let (parent, name) = pointer.rsplit_once('/').unwrap();
    let parent = value.pointer_mut(parent).unwrap().as_object_mut().unwrap();
    match wanted.as_str() {
        Some("__absent__") => parent.remove(name),
        _ => parent.insert(name.into(), wanted.clone()),
    };
}

fn cases(name: &str, base: Option<Value>) -> Vec<Case> {
    let all: Value = serde_json::from_str(CASES).unwrap();
    let base = base.unwrap_or_else(|| all[name]["base"].clone());
    let read = |case: &Value| {
        let mut value = base.clone();
        for (pointer, wanted) in case["change"].as_object().unwrap() {
            set(&mut value, pointer, wanted);
        }
        let valid = case["valid"].as_bool().unwrap();
        Case {
            definition: name.into(),
            title: format!("{name}: {}", case["name"]),
            host: case["host"].as_bool().unwrap_or(valid),
            valid,
            value,
        }
    };
    all[name]["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(read)
        .collect()
}

fn signed(statement: &Value) -> Value {
    let bytes = statement.to_string();
    let signature = SigningKey::from_bytes(&[7; 32]).sign(bytes.as_bytes());
    json!({"proof":STANDARD.encode(&bytes),"signature":STANDARD.encode(signature.to_bytes())})
}

/// The route a target publishes with `certificate`.
fn route(certificate: &Value) -> Value {
    let key = SigningKey::from_bytes(&[7; 32]).verifying_key();
    let mut route = signed(certificate);
    for name in [
        "target",
        "scope",
        "merchant",
        "account",
        "recipient",
        "binding",
        "generation",
        "url",
    ] {
        route[name] = certificate[name].clone();
    }
    route["public_key"] = json!(STANDARD.encode(key.to_bytes()));
    route
}

/// A charge that asks for everything a certificate can promise about one.
fn charge() -> binding::TransactionDeclaration {
    let contract = json!({"transactions":{"pay":{
        "target":"bank","key_namespace":"bank.v1","currency":"CNY","mode":"compensatable",
        "batch":"single","payload_schema":{},"max_attempts":2,"result_required":true,
        "business_key":{"input_pointer":"/order","payload_pointer":"/order"},
        "compensation":{"copy_fields":["order"],"payload_schema":{},"units_field":"amount"},
        "saga":{"version":2,"owner":"treasury","depends_on":[],"action":"charge","undo":"refund",
            "failure":"reverse","undo_parts":[4,6]}}}});
    binding::declaration(&contract, "pay").unwrap()
}

#[test]
fn a_certificate_is_accepted_exactly_when_the_schema_describes_it() {
    let accepted = |route: &Value| -> Outcome<Value> {
        // The two halves of `policy`.
        wire::identity(route)?;
        let config = json!({"saga_targets":{"bank":route}});
        wire::validate(&config, &charge(), NOW)
    };
    let mut differs = vec![];
    for case in cases("Certificate", None) {
        differs.extend(case.differs(Some(accepted(&route(&case.value)))));
    }
    let certificate = cases("Certificate", None).remove(0).value;
    for case in cases("Route", Some(route(&certificate))) {
        differs.extend(case.differs(Some(accepted(&case.value))));
    }
    assert!(differs.is_empty(), "{differs:#?}");
}

/// The ledger of one request with a charge that is sent, and what the target was sent for it.
fn sent() -> (Value, Value) {
    let mut ledger = Value::Null;
    let spec = json!({"key":"order-1","payload":{"order":"A1","amount":10},"currency":"CNY",
        "units":10,"target":"bank","expires_at":NOW + 90_000,"result_required":true});
    let mut run = |permission, command: Value| {
        // Whoever approves is somebody else.
        let principal = format!("{permission:?}");
        let auth = tx::Authority {
            request_id: "request-1",
            now_ms: NOW,
            permission,
            principal: &principal,
            lease: "lease",
        };
        tx::apply(&mut ledger, &auth, &hash(&command), &command).unwrap()
    };
    use tx::Permission::{Approver, Worker};
    let digest = run(Worker, json!({"kind":"plan","spec":spec}))["digest"].clone();
    let approval = json!({"kind":"approve","key":"order-1","digest":digest,"until":NOW + 80_000});
    run(Approver, approval);
    run(Worker, json!({"kind":"permit","key":"order-1"}));
    let dispatch = json!({"kind":"dispatch","key":"order-1","attempt":1});
    let sent = run(Worker, dispatch)["dispatch"].clone();
    (ledger, sent)
}

#[test]
fn the_schema_describes_every_call() {
    for case in cases("Call", None) {
        assert_eq!(case.differs::<()>(None), Vec::<String>::new());
    }
    let (ledger, args) = sent();
    let row = tx::planned(&ledger, "request-1", "order-1").unwrap();
    // As `bind` and `inverse` note them, and as `settle_hold` leaves a hold that was renewed.
    let hold = json!({"key":"order-0","revision":1,"until":NOW + 9_000,"state":"held"});
    let mut renewed = hold.clone();
    renewed["units"] = json!(1);
    for (action, original, resource) in [
        ("charge", Value::Null, Value::Null),
        ("reserve", Value::Null, hold),
        ("confirm", Value::Null, renewed),
        ("refund", json!("entry-1"), Value::Null),
    ] {
        let mut meta = json!({"target":"bank","action":action,"subject":"A1","resource":resource});
        if !original.is_null() {
            meta["original"] = original;
        }
        let r = json!({"id":"request-1","saga_ops":{"order-1":meta}});
        for args in [args.clone(), Value::Null] {
            let call = driver::request(&r, "order-1", &row, args);
            assert!(described("Call", &call), "{call}");
        }
    }
}

#[test]
fn a_receipt_is_accepted_exactly_when_the_schema_describes_it() {
    let (ledger, args) = sent();
    let certificate = cases("Certificate", None).remove(0).value;
    let route = route(&certificate);
    let accepted = |statement: &Value| -> Outcome<()> {
        let proof = wire::receipt(&route, &signed(statement))?;
        let command = inbox::received("bank", "order-1", &proof)?;
        let observer = authority("request-1", NOW, tx::Permission::Observer, "");
        tx::apply_late(&mut ledger.clone(), &observer, "receipt", &command)
            .map(drop)
            .map_err(|e| e.code)
    };
    let mut differs = vec![];
    for case in cases("Receipt", None) {
        let mut statement = case.value.clone();
        // The digest of the operation instead of the one in the file.
        if statement["evidence"]["digest"].is_string() {
            statement["evidence"]["digest"] = args["digest"].clone();
        }
        differs.extend(case.differs(Some(accepted(&statement))));
    }
    assert!(differs.is_empty(), "{differs:#?}");
}
