//! What the check says about samples: nothing about a file that works, and everything about one
//! with several mistakes, without repeating a secret.
use super::*;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const SEED: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

fn common() -> Value {
    json!({"namespace":"prod","tenant":"acme","project_id":"shop","service":"orders.place",
        "version":1,"generation":"g1","database":"postgresql://app:word@127.0.0.1:5432/devdesk",
        "bucket":"https://store.example/runtime","access":"id","secret":"key",
        "digest":"a".repeat(64),"packages":{"a".repeat(64):"/opt/orders.zip"},
        "durability":{"system_id":"7","timeline":"00000001","standby":"b"}})
}
fn with(mut cfg: Value, more: Value) -> Value {
    for (key, value) in more.as_object().unwrap() {
        cfg[key] = value.clone();
    }
    cfg
}
fn without(mut cfg: Value, fields: &[&str]) -> Value {
    for field in fields {
        cfg.as_object_mut().unwrap().remove(*field);
    }
    cfg
}
fn control() -> Value {
    with(
        common(),
        json!({"tokens":{TOKEN:{"principal":"ops","role":"admin"}}}),
    )
}
fn executor() -> Value {
    json!({"controls":["https://control.example"],"token":TOKEN,"project_id":"shop",
        "service":"orders.place","version":1,"image":format!("sha256:{}", "a".repeat(64)),
        "models":{"m":{"endpoint":"https://api.example/v4","protocol":"openai-completions",
            "name":"m-1","credential":"key","context_window":1000,"max_output_tokens":100}}})
}
fn found(who: Who, cfg: &Value) -> Vec<(String, &'static str)> {
    let found = content(who, false, cfg);
    let wrong = found.iter().filter(|finding| !finding.works);
    wrong.map(|f| (path(&f.at), f.kind.name())).collect()
}
fn hints(who: Who, cfg: &Value) -> Vec<String> {
    let found = content(who, false, cfg);
    found
        .iter()
        .filter(|f| f.works)
        .map(|f| path(&f.at))
        .collect()
}

#[test]
fn a_file_that_works_has_no_findings() {
    let identity = json!({"adapter_identity":{"principal":"sender","role":"adapter"},
        "adapter_keys":{}});
    let full = with(
        control(),
        json!({"bootstrap":true,"listen":"0.0.0.0","queue_limit":10,"stall_ms":1000,
            "subscriptions":500,"control_policy":{"version":1},"lease_ms":3000,
            "metrics":{"port":9100},"webhook":{"url":"https://hooks.example/x","secret":TOKEN},
            "alerts":{},"retention":{"revision":1,"finished_ms":1,"repeat_ms":1,
            "signing_key":SEED},"limits":{"tenant":{"running":1}},"release_approvers":{}}),
    );
    for (who, cfg) in [
        (Who::Control, control()),
        (Who::Control, full),
        (
            Who::Runtime,
            with(common(), json!({"bootstrap":false,"parallel_requests":2})),
        ),
        (Who::Adapter, with(common(), identity)),
        (Who::Agent, executor()),
        (
            Who::Migrate,
            json!({"database":"postgresql://owner:word@127.0.0.1/devdesk"}),
        ),
        (
            Who::Control,
            with(
                without(control(), &["digest", "packages"]),
                json!({"transaction_only":true}),
            ),
        ),
        (
            Who::Runtime,
            with(
                without(common(), &["access", "secret"]),
                json!({"object_store":{"credentials_command":["/bin/token"]},"mirror":{
                    "bucket":"https://other.example/b","access":"a","secret":"b"}}),
            ),
        ),
    ] {
        assert_eq!(found(who, &cfg), [], "{who:?}");
        assert!(hints(who, &cfg).is_empty(), "{who:?}");
    }
}

/// The acceptance sample: a wrong type, a misspelled field, a wrong range, values that are wrong
/// only together and a field of another role, all in one file.
#[test]
fn every_mistake_of_a_file_is_listed_in_one_run() {
    let cfg = with(
        without(common(), &["generation"]),
        json!({"version":"1","lease_ms":200,"leese_ms":3000,"parallel_requests":0,
            "tokens":{TOKEN:{"principal":"ops","role":"admin"}},
            "durability":{"system_id":"7","timeline":"00000001",
                "manager":{"kind":"patroni","cluster":"c","members":["db1:8008"]}},
            "object_store":{"part_bytes":100,"credentials_file":"/etc/devdesk/keys.json"},
            "digest":"b".repeat(64),"metrics":{"port":9100,"listen":"10.0.0.5"},
            "limits":{"tenant":{"runing":1}},"strict_trust":true}),
    );
    let expected = [
        ("access", "conflict"),
        ("digest", "conflict"),
        ("durability.manager.members[0]", "invalid_value"),
        ("durability.timeline", "conflict"),
        ("generation", "missing_field"),
        ("lease_ms", "invalid_value"),
        ("leese_ms", "unknown_field"),
        ("limits.tenant.runing", "unknown_field"),
        ("metrics.token", "missing_field"),
        ("object_store.part_bytes", "invalid_value"),
        (
            "packages.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "conflict",
        ),
        ("parallel_requests", "invalid_value"),
        ("secret", "conflict"),
        ("tokens", "field_of_another_role"),
        ("version", "invalid_value"),
    ];
    let expected = expected.map(|(place, kind)| (place.to_owned(), kind));
    assert_eq!(found(Who::Runtime, &cfg), expected);

    let all = [Checked {
        file: "/etc/devdesk/runtime.json".into(),
        who: Who::Runtime,
        found: content(Who::Runtime, false, &cfg),
    }];
    let (ok, whole) = report(&all);
    assert!(!ok && whole["errors"] == expected.len());
    let row = |place: &str| {
        let rows = whole["findings"].as_array().unwrap();
        rows.iter()
            .find(|row| row["path"] == place)
            .unwrap()
            .clone()
    };
    assert_eq!(row("lease_ms")["expected"], "整数，1000 到 120000");
    assert_eq!(row("lease_ms")["found"], "200");
    assert_eq!(row("leese_ms")["expected"], "可能是 lease_ms");
    assert_eq!(row("limits.tenant.runing")["expected"], "可能是 running");
    assert_eq!(row("version")["found"], "1 个字符的文本");
    assert_eq!(row("tokens")["role"], "runtime");
    let text = text(&all);
    assert!(
        expected.iter().all(|(place, _)| text.contains(place)),
        "{text}"
    );
}

#[test]
fn no_value_of_a_secret_is_repeated() {
    let secret = "s3cr3t-but-too-short";
    let odd = "Zm9vYmFyLXRoaXMtaXMtYS10b2tlbi1pbi10aGUtd3JvbmctcGxhY2U=";
    let cfg = with(
        control(),
        json!({"tokens":{secret:{"principal":"ops","role":"root"},TOKEN:{"principal":1}},
            "secret":{"value":secret},"database":format!("postgresql://a:{secret}@/x y"),
            "webhook":{"url":secret,"secret":secret},"alerts":{"secret":secret},
            "metrics":{"port":1,"token":secret},"region":secret,odd:secret,
            "retention":{"revision":1,"finished_ms":1,"repeat_ms":1,"signing_key":secret},
            "object_store":{"session_token":1234567890,"region":"a b s3cr3t"},
            "durability":{"system_id":"7","manager":{"kind":secret,"cluster":secret,
                "members":[secret],"authority":secret}}}),
    );
    let mut executor = executor();
    executor["token"] = json!(secret);
    executor["controls"] = json!([secret]);
    executor["models"]["m"]["credential"] = json!("two words s3cr3t");
    executor["models"]["m"]["endpoint"] = json!(format!("http://u:{secret}@x/"));
    for (who, cfg) in [(Who::Control, cfg), (Who::Agent, executor)] {
        let found = content(who, false, &cfg);
        assert!(found.len() > 3);
        let all = [Checked {
            file: "f".into(),
            who,
            found,
        }];
        let shown = format!("{}{}", report(&all).1, text(&all));
        for hidden in ["s3cr3t", TOKEN, "Zm9v", "1234567890"] {
            assert!(!shown.contains(hidden), "{hidden} in {shown}");
        }
        assert!(
            who != Who::Control || shown.contains("tokens[sha256:"),
            "{shown}"
        );
    }
}

/// Whatever ends a start without a connection is an error of the check as well.
#[test]
fn whatever_the_start_refuses_the_check_names() {
    let base = || {
        with(
            without(control(), &["digest", "packages"]),
            json!({"recovery_only":true}),
        )
    };
    deployment::Plan::new(Role::Control, &base(), 1)
        .ok()
        .unwrap();
    assert_eq!(found(Who::Control, &base()), []);
    let wrong = [
        json!({"listen":"control.example"}),
        json!({"namespace":" "}),
        json!({"bootstrap":true}),
        json!({"catalog":{}}),
        json!({"version":null}),
        json!({"transaction_only":true,"managed_release":true}),
        json!({"managed_release":true}),
        json!({"tokens":{}}),
        json!({"tokens":{"short":{"principal":"a","role":"admin"}}}),
        json!({"generation":""}),
        json!({"agents":{"r":{"principal":"p","model":"m","tools":{"t":{"kind":"atomic"}}}}}),
        json!({"retention":{"revision":0}}),
        json!({"subscriptions":0}),
        json!({"parallel_children":-1}),
        json!({"bucket":"http://store.example/b"}),
        json!({"mirror":{"bucket":"https://store.example/runtime/","access":"a","secret":"b"}}),
        json!({"mirror":null}),
        json!({"object_store":{"stall_ms":10}}),
        json!({"object_store":{"credentials_file":"/nowhere"}}),
        json!({"access":"a:b"}),
        json!({"connections":0}),
    ];
    for more in wrong {
        let cfg = with(base(), more.clone());
        let refused = deployment::Plan::new(Role::Control, &cfg, 1).err();
        assert!(refused.is_some(), "{more} starts");
        assert_ne!(
            found(Who::Control, &cfg),
            [],
            "{more} is refused with {refused:?}"
        );
    }
    // The role itself refuses some fields.
    let runtime = with(
        common(),
        json!({"recovery_only":true,"transaction_only":true}),
    );
    assert!(deployment::Plan::new(Role::Runtime, &runtime, 1).is_err());
    assert_eq!(
        found(Who::Runtime, &runtime),
        [
            ("recovery_only".to_owned(), "field_of_another_role"),
            ("transaction_only".to_owned(), "field_of_another_role"),
        ]
    );
}

/// `sslmode` and `sslrootcert` are a part of the address.
#[test]
fn the_address_of_the_database_is_understood() {
    let at = |address: &str| with(control(), json!({"database":address}));
    let database = vec![("database".to_owned(), "invalid_value")];
    for wrong in [
        "postgresql://a:b@db/x?sslmode=verify-ful",
        "postgresql://a:b@db/x?sslmode=disable&sslrootcert=/ca.pem",
        "mysql://db/x",
    ] {
        assert_eq!(found(Who::Control, &at(wrong)), database, "{wrong}");
    }
    let plain = at("postgresql://a:b@db.example/x");
    assert_eq!(found(Who::Control, &plain), []);
    assert_eq!(hints(Who::Control, &plain), ["database"]);
    // The first Control refuses it.
    let first = with(plain, json!({"bootstrap":true}));
    assert_eq!(
        found(Who::Control, &first),
        [("database".to_owned(), "conflict")]
    );
    let encrypted = at("postgresql://a:b@db.example/x?sslmode=verify-full&sslrootcert=/ca.pem");
    assert!(hints(Who::Control, &encrypted).is_empty());
}

#[test]
fn an_executor_is_checked_with_its_own_fields() {
    let mut cfg = with(
        executor(),
        json!({"database":"x","parallel_turns":0,"image":"latest"}),
    );
    cfg["controls"] = json!(["https://a.example", "http://b.example"]);
    cfg["models"]["m"]["max_output_tokens"] = json!(2000);
    cfg["models"]["m"]["call_ms"] = json!(130_000);
    let expected = [
        ("controls[1]", "invalid_value"),
        ("database", "unknown_field"),
        ("image", "invalid_value"),
        ("models.m.max_output_tokens", "conflict"),
        ("parallel_turns", "invalid_value"),
    ];
    assert_eq!(
        found(Who::Agent, &cfg),
        expected.map(|(place, kind)| (place.to_owned(), kind))
    );
    assert_eq!(hints(Who::Agent, &cfg), ["models.m.call_ms"]);
}

#[test]
fn files_and_members_are_checked_with_the_file_that_names_them() {
    let place = tempfile::tempdir().unwrap();
    let write = |name: &str, cfg: &str| {
        use std::os::unix::fs::PermissionsExt;
        let file = place.path().join(name);
        std::fs::write(&file, cfg).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        file.to_str().unwrap().to_owned()
    };
    let broken = write("broken.json", "{\"tenant\":\n\"acme\",}");
    let same = write(
        "same.json",
        &with(control(), json!({"metrics":{"port":1}})).to_string(),
    );
    let main = with(
        control(),
        json!({"catalog":{"a":broken,"b":same,"c":"/nowhere"}}),
    );
    let main = write("main.json", &main.to_string());
    let all = everything(Who::Control, &main);
    let said = |at: usize| -> Vec<_> {
        let found = all[at].found.iter();
        found.map(|f| (path(&f.at), f.kind.name())).collect()
    };
    let package = format!("packages.{}", "a".repeat(64));
    let expected = [
        ("catalog".to_owned(), "conflict"),
        (package.clone(), "file"),
    ];
    let mut first = said(0);
    first.sort();
    assert_eq!((all.len(), first), (4, expected.to_vec()));
    assert_eq!(said(1), [(String::new(), "file")]);
    assert!(
        all[1].found[0].found.contains("第 2 行"),
        "{}",
        all[1].found[0].found
    );
    let expected = [
        ("metrics".to_owned(), "field_of_another_role"),
        (package, "file"),
    ];
    assert_eq!(said(2), expected);
    assert_eq!(said(3), [(String::new(), "file")]);
}

/// The numbers of the schema are those of the code, never a second set.
#[test]
fn ranges_and_names_are_those_of_the_code() {
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    let field = |at: &str| schema.pointer(&format!("/$defs/{at}")).unwrap().clone();
    let top = |name: &str| field(&format!("Deployment/properties/{name}"));
    let same = |field: &Value, (first, low, high): (u64, u64, u64)| {
        let written = [&field["default"], &field["minimum"], &field["maximum"]];
        assert_eq!(
            written.map(Value::as_u64),
            [first, low, high].map(Some),
            "{field}"
        );
    };
    for name in kernel::policy::NUMBERS
        .iter()
        .filter(|name| **name != "limits")
    {
        same(&top(name), kernel::policy::range(name).unwrap());
    }
    same(&top("lease_ms"), deployment::LEASE_MS);
    same(&top("locality_ms"), (0, 0, coordination::LOCALITY_MS));
    same(&field("AgentBinding/properties/grant_ms"), agent::GRANT_MS);
    same(
        &field("AgentBinding/properties/max_turns"),
        kernel::turn::TURNS,
    );
    assert_eq!(top("node_expiry_ms")["minimum"], release::SILENT_MS);
    assert_eq!(
        top("connections")["default"],
        devdesk_adapters::service_cluster::CONNECTIONS
    );
    assert_eq!(
        field("Token/properties/role")["enum"],
        json!(kernel::policy::ROLES)
    );
    let meters = field("Meters")["properties"].as_object().unwrap().clone();
    let mut known = kernel::policy::METERS.to_vec();
    known.sort_unstable();
    let mut meters: Vec<_> = meters.keys().map(String::as_str).collect();
    meters.sort_unstable();
    assert_eq!(meters, known);

    let most = top("subscriptions")["maximum"].as_u64().unwrap();
    assert_eq!(
        top("subscriptions")["default"],
        places::most(&json!({})).unwrap()
    );
    assert!(places::most(&json!({"subscriptions":most})).is_ok());
    assert!(places::most(&json!({"subscriptions":most + 1})).is_err());
    let children = |most: u64| worker::children::most(&json!({"parallel_children":most})).is_ok();
    let most = top("parallel_children")["maximum"].as_u64().unwrap();
    assert!(children(0) && children(most) && !children(most + 1));
    for name in ["stall_ms", "part_bytes"] {
        let least = field(&format!("ObjectStore/properties/{name}"))["minimum"].as_u64();
        let least = least.unwrap();
        let open = |value: u64| {
            Objects::open(&with(common(), json!({"object_store":{name:value}})), "s").is_ok()
        };
        assert!(open(least) && !open(least - 1), "{name}");
    }
}
