use super::*;
use crate::workspace::RequestOrigin;
use devdesk_core::{InvocationContext, id};
use devdesk_domain::{
    HarnessDefinition, RuntimeArtifact, RuntimeKey, RuntimeRegistration, permission_selection,
};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

const PACKAGE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/domain-packages/software-development-current.zip"
);
const DOMAIN: &str = "software-development";

struct Bench {
    rehearsal: bool,
    docker: Cell<bool>,
    sdk: Cell<bool>,
    browser: Cell<bool>,
    signing: Cell<bool>,
    absent: RefCell<BTreeSet<String>>,
    extension: RefCell<Value>,
    calls: Cell<usize>,
}
impl Default for Bench {
    fn default() -> Self {
        Self {
            rehearsal: true,
            docker: Cell::new(true),
            sdk: Cell::new(true),
            browser: Cell::new(true),
            signing: Cell::new(true),
            absent: RefCell::default(),
            extension: RefCell::new(json!({"items":[],"images":[]})),
            calls: Cell::new(0),
        }
    }
}
fn answer(ok: bool, reason: &str) -> std::result::Result<String, String> {
    ok.then(|| "ready".into()).ok_or_else(|| reason.into())
}
impl Machine for Bench {
    fn approval_rehearsal(&self) -> bool {
        self.rehearsal
    }

    fn docker(&self) -> std::result::Result<String, String> {
        self.calls.set(self.calls.get() + 1);
        answer(self.docker.get(), "无法连接")
    }
    fn image(&self, reference: &str) -> bool {
        assert!(self.docker.get(), "an unreachable Docker is asked once");
        assert_ne!(
            reference,
            devdesk_adapters::domain_packages::worker::IMAGE,
            "a classic image store knows a registry digest only by its repository"
        );
        !self.absent.borrow().contains(reference)
    }
    fn sdk(&self) -> std::result::Result<String, String> {
        answer(self.sdk.get(), "缺少 catalog.json")
    }
    fn signing_key(&self, _: &Workspace) -> std::result::Result<String, String> {
        answer(self.signing.get(), "没有设置签名私钥")
    }
    fn browser(&self) -> std::result::Result<String, String> {
        answer(self.browser.get(), "没有配置浏览器")
    }
    fn extension(&self, _: &Workspace, _: &str, params: Value) -> Result<Value> {
        assert!(params["extensions"].is_array());
        Ok(self.extension.borrow().clone())
    }
}

type Files = BTreeMap<String, Vec<u8>>;

fn unpack(package: &[u8]) -> Files {
    let mut archive = zip::ZipArchive::new(Cursor::new(package)).unwrap();
    let mut files = Files::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        if !file.is_dir() {
            let mut body = Vec::new();
            file.read_to_end(&mut body).unwrap();
            files.insert(file.name().unwrap().into_owned(), body);
        }
    }
    files
}

fn read(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap()
}

fn source(files: &Files, folder: &str, reference: &str) -> Value {
    let folder = format!("configurations/{folder}/");
    files
        .iter()
        .filter(|(name, _)| name.starts_with(&folder))
        .map(|(_, body)| read(body))
        .find(|row| {
            let identity = row["identity"].as_str().unwrap_or_default();
            format!("{identity}:{}", row["revision"]) == reference
        })
        .unwrap_or_else(|| panic!("the package ships no {reference}"))
}

/// Add a distinct earlier revision without colliding with retained release history.
fn with_earlier(
    package: &[u8],
    folder: &str,
    reference: &str,
    change: impl Fn(&mut Value),
) -> (Vec<u8>, String) {
    let mut files = unpack(package);
    let mut earlier = source(&files, folder, reference);
    let prefix = format!("configurations/{folder}/");
    let used = files
        .iter()
        .filter(|(name, _)| name.starts_with(&prefix))
        .map(|(_, body)| read(body))
        .filter(|row| row["identity"] == earlier["identity"])
        .filter_map(|row| row["revision"].as_u64())
        .collect::<std::collections::BTreeSet<_>>();
    let revision = (1..earlier["revision"].as_u64().unwrap())
        .rev()
        .find(|candidate| !used.contains(candidate))
        .expect("the fixture needs an unused earlier revision");
    earlier["revision"] = json!(revision);
    change(&mut earlier);
    let older = format!("{}:{revision}", earlier["identity"].as_str().unwrap());
    // The catalog lists its files, and an entity type binds the workflows it starts.
    let mut catalog = read(&files["configurations/manifest.json"]);
    catalog["types"][earlier["type"].as_str().unwrap()]
        .as_array_mut()
        .unwrap()
        .push(json!(format!("{folder}/earlier.json")));
    let mut manifest = read(&files["manifest.json"]);
    let types = manifest["entity_types"].as_str().unwrap().to_owned();
    let mut entities = read(&files[&types]);
    for entity in entities.as_object_mut().unwrap().values_mut() {
        if let Some(binding) = entity["workflows"].get(reference).cloned() {
            entity["workflows"][&older] = binding;
        }
    }
    for (name, body) in [
        (types, entities),
        ("configurations/manifest.json".into(), catalog),
        (format!("configurations/{folder}/earlier.json"), earlier),
    ] {
        let body = serde_json::to_vec(&body).unwrap();
        manifest["files"][&name] = json!(devdesk_domain::MaterialRef::digest(&body));
        files.insert(name, body);
    }
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec(&manifest).unwrap(),
    );
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in files {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&body).unwrap();
    }
    (writer.finish().unwrap().into_inner(), older)
}

struct Site {
    _root: tempfile::TempDir,
    workspace: Arc<Workspace>,
    project: String,
    service: Value,
}

impl Site {
    fn open() -> Self {
        Self::with(PACKAGE)
    }
    fn with(package: &[u8]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let packages = workspace.domain_packages().unwrap();
        let (digest, _) = packages.activate_for_test(package).unwrap();
        let project = workspace
            .create_project(
                RequestOrigin::Fixture,
                Command {
                    command_id: id(),
                    target: None,
                    expected_revision: None,
                    payload: json!({"title":"示例项目"}),
                },
                |project| packages.bind_project(project, &digest),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let service = json!({"id":"demo.intake","version":1,"operations":{"check":{
            "kind":"command","effect":"status","target":RPC,"fixed":{
                "delegation_entry":"sdk.domain-package.v2",
                "page_evidence":{"pointer":"/frontend","values":["workbench"],"when":"需求确认时"},
                "baseline":["/target/baseline_ref"],
                "later":[{"id":"sealed.sample","title":"独立样本","detail":"由需求决定","when":"需求签署前"}]}}}});
        Self {
            _root: root,
            workspace,
            project,
            service,
        }
    }
    fn request<'a>(&'a self, id: &'a str, command: &'a str, input: &'a Value) -> Request<'a> {
        Request {
            project: &self.project,
            id,
            command,
            service: &self.service,
            input,
            files: Vec::new(),
        }
    }
    /// Registers an installation for every Harness the project's Agents use.
    fn prepare_images(&self) -> Vec<String> {
        let engine = self.workspace.project_engine(Some(&self.project)).unwrap();
        let state = engine.store.configuration_snapshot().unwrap().state.clone();
        let sandbox = state
            .configuration(&permission_selection(&state).unwrap().sandbox_ref)
            .unwrap();
        let mut images = Vec::new();
        for harness in state.governance.iter().filter(|r| r.r#type == "harness") {
            let Ok(recipe) = devdesk_adapters::compose_execution_recipe(harness, sandbox) else {
                continue;
            };
            let definition: HarnessDefinition = harness.decode().unwrap();
            let image = format!("sha256:{}", recipe.recipe_digest());
            let registration = RuntimeRegistration {
                key: RuntimeKey {
                    provider: recipe.provider,
                    version: definition.runtime_version.clone(),
                    os: "linux".into(),
                    arch: "aarch64".into(),
                },
                artifact: RuntimeArtifact::DockerImage {
                    image_id: image.clone(),
                },
                source: "fixture".into(),
                license: "test".into(),
            };
            let digest = recipe.recipe_digest();
            let command = Command {
                command_id: id(),
                target: Some(devdesk_core::runtime_registry::installation_id(
                    &registration.key,
                    Some(&digest),
                )),
                expected_revision: Some(0),
                payload: json!(registration),
            };
            devdesk_core::runtime_registry::register_verified(
                self.workspace.global.as_ref(),
                &command,
                registration,
                Some(digest),
                &InvocationContext::human(None),
            )
            .unwrap();
            images.push(image);
        }
        images
    }
    fn valid(&self, receipt: &Value) {
        let schema: Value = serde_json::from_str(include_str!(
            "../../../../../schemas/preflight-receipt.schema.json"
        ))
        .unwrap();
        DomainPackages::validate_service(&schema, receipt)
            .unwrap_or_else(|e| panic!("{}: {receipt}", e.message));
        let always = ["passed", "message", "items"];
        assert_eq!(
            crate::services::misfits("business", "status domain.preflight", receipt, &always),
            Vec::<String>::new()
        );
    }
}

fn status<'a>(receipt: &'a Value, id: &str) -> Vec<&'a str> {
    receipt["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["id"] == id)
        .map(|item| item["status"].as_str().unwrap())
        .collect()
}

#[test]
fn silent_approval_is_a_preflight_gap_outside_rehearsal() {
    let site = Site::open();
    site.prepare_images();
    let bench = Bench {
        rehearsal: false,
        ..Bench::default()
    };
    for mode in ["interactive", "silent"] {
        let input = json!({"approval_mode":mode});
        let receipt = run(&site.workspace, &bench, &site.request(mode, mode, &input)).unwrap();
        site.valid(&receipt);
        if mode == "silent" {
            assert_eq!(receipt["passed"], false);
            assert_eq!(status(&receipt, "approval.mode"), ["missing"]);
        } else {
            assert_eq!(receipt["passed"], true, "{}", receipt["message"]);
            assert!(status(&receipt, "approval.mode").is_empty());
        }
    }
}

#[test]
fn a_complete_request_passes_and_names_what_is_only_known_later() {
    let site = Site::open();
    let images = site.prepare_images();
    assert!(!images.is_empty());
    let bench = Bench::default();
    let input = json!({"frontend":"workbench"});
    let request = site.request("r1", "c1", &input);
    let receipt = run(&site.workspace, &bench, &request).unwrap();
    site.valid(&receipt);
    assert_eq!(receipt["passed"], true, "{}", receipt["message"]);
    assert_eq!(receipt["message"], "");
    for id in [
        "docker",
        "images",
        "agents",
        "sdk",
        "signing.key",
        "browser",
    ] {
        assert_eq!(status(&receipt, id), ["passed"], "{id}");
    }
    assert_eq!(status(&receipt, "packages"), ["not_applicable"]);
    // Without an attachment nobody can know yet whether an example is needed.
    assert_eq!(status(&receipt, "materials"), ["deferred"]);
    assert_eq!(status(&receipt, "sealed.sample"), ["deferred"]);
    admit(&site.workspace, &bench, &request).unwrap();

    // The receipt is kept with the request, and the same command does not check again.
    let engine = site.workspace.project_engine(Some(&site.project)).unwrap();
    assert_eq!(stored(&engine, "r1").unwrap(), receipt);
    assert_eq!(stored(&engine, "other").unwrap(), Value::Null);
    assert_eq!(run(&site.workspace, &bench, &request).unwrap(), receipt);
    assert_eq!(bench.calls.get(), 1);
    let changed = json!({"frontend":"headless"});
    assert!(run(&site.workspace, &bench, &site.request("r1", "c1", &changed)).is_err());
    let again = run(&site.workspace, &bench, &site.request("r1", "c2", &changed)).unwrap();
    assert_eq!(status(&again, "browser"), ["not_applicable"]);
}

#[test]
fn every_gap_is_named_in_one_message_with_what_to_do() {
    let site = Site::open();
    let bench = Bench::default();
    bench.docker.set(false);
    bench.sdk.set(false);
    bench.signing.set(false);
    bench.browser.set(false);
    *bench.extension.borrow_mut() = json!({"items":[
        {"id":"host.identity","title":"代码托管身份","status":"missing","detail":"令牌无效","fix":"更新令牌"}]});
    let input = json!({"frontend":"workbench","target":{"baseline_ref":"f".repeat(64)}});
    let mut request = site.request("r1", "c1", &input);
    request.files = vec![
        json!({"project_id":site.project,"material_id":id(),"name":"样例.csv",
        "sha256":"a".repeat(64),"revision":1,"size":3,"media_type":"text/csv","purpose":"input"}),
    ];
    let receipt = run(&site.workspace, &bench, &request).unwrap();
    site.valid(&receipt);
    assert_eq!(receipt["passed"], false);
    let gaps: Vec<&Value> = receipt["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["status"] == "missing")
        .collect();
    let named: BTreeSet<&str> = gaps.iter().map(|g| g["id"].as_str().unwrap()).collect();
    assert_eq!(
        named,
        BTreeSet::from([
            "materials",
            "package.baseline",
            "docker",
            "host.identity",
            "images",
            "sdk",
            "browser"
        ])
    );
    // A person can still configure the signature before the release; nobody would in a
    // silent request.
    assert_eq!(status(&receipt, "signing.key"), ["deferred"]);
    let silent = json!({"frontend":"workbench","approval_mode":"silent"});
    let unattended = run(&site.workspace, &bench, &site.request("r2", "c3", &silent)).unwrap();
    assert_eq!(status(&unattended, "signing.key"), ["missing"]);
    let message = receipt["message"].as_str().unwrap();
    for gap in &gaps {
        assert!(message.contains(gap["detail"].as_str().unwrap()), "{gap}");
        assert!(message.contains(gap["fix"].as_str().unwrap()), "{gap}");
    }
    assert!(message.contains("样例.csv"));
    // Images cannot be judged without Docker: that is one gap, not one per image.
    assert!(status(&receipt, "images").contains(&"unchecked"));

    let refused = admit(&site.workspace, &bench, &request).unwrap_err();
    assert_eq!(refused.code, "domain_service_rejected");
    assert_eq!(refused.message, message);
}

#[test]
fn a_removed_image_is_named_before_any_work_starts() {
    let site = Site::open();
    site.prepare_images();
    let bench = Bench::default();
    let tests = format!("sha256:{}", "7".repeat(64));
    *bench.extension.borrow_mut() = json!({"items":[],"images":[tests]});
    bench.absent.borrow_mut().insert(tests.clone());
    let input = json!({"frontend":"headless"});
    let receipt = run(&site.workspace, &bench, &site.request("r1", "c1", &input)).unwrap();
    assert_eq!(status(&receipt, "images"), ["missing"]);
    let message = receipt["message"].as_str().unwrap();
    assert!(
        message.contains(&tests) && message.contains("示例项目"),
        "{message}"
    );
}

#[test]
fn a_project_bound_to_an_agent_without_the_required_skills_is_a_gap() {
    let shipped = unpack(PACKAGE);
    let defaults = read(&shipped["configurations/defaults.json"])["role_agent_bindings"].clone();
    let (role, agent) = defaults
        .as_object()
        .unwrap()
        .iter()
        .find(|(role, _)| role.contains("role-developer"))
        .unwrap();
    let agent = agent.as_str().unwrap();
    let combination = source(&shipped, "agents", agent)["capability_ref"].clone();
    // Saving the project checks what the workflow steps name; only the pre-flight knows
    // that a developer also needs the skill for domain packages.
    let (package, bare) = with_earlier(
        PACKAGE,
        "capabilities",
        combination.as_str().unwrap(),
        |row| {
            let skills = row["skills"].as_array_mut().unwrap();
            let before = skills.len();
            skills.retain(|s| {
                !s.as_str()
                    .unwrap()
                    .contains(".skill-domain-package-authoring:")
            });
            assert_eq!(skills.len() + 1, before);
        },
    );
    let (package, older) = with_earlier(&package, "agents", agent, |row| {
        row["capability_ref"] = json!(bare);
    });
    let site = Site::with(&package);
    site.prepare_images();
    let packages = site.workspace.domain_packages().unwrap();
    let epoch = packages.epoch().unwrap();
    let sources = packages.domain_sources_at(Some(DOMAIN), epoch).unwrap();
    let engine = site.workspace.project_engine(Some(&site.project)).unwrap();
    engine.adopt_domain_sources(&sources).unwrap();
    let revision = engine.store.project_metadata().unwrap().revision;
    let mut bindings = defaults.clone();
    bindings[role] = json!(older);
    let mut payload = packages.defaults_at(Some(DOMAIN), epoch).unwrap().unwrap();
    payload["role_agent_bindings"] = bindings;
    site.workspace
        .dispatch_http_rpc(
            "project.configuration.update",
            json!({"project_id":site.project,"domain_epoch":epoch,"target":site.project,
                "command_id":id(),"expected_revision":revision,"payload":payload}),
            RequestOrigin::Fixture,
        )
        .unwrap();
    let input = json!({"frontend":"headless"});
    let receipt = run(
        &site.workspace,
        &Bench::default(),
        &site.request("r1", "c1", &input),
    )
    .unwrap();
    assert_eq!(status(&receipt, "agents"), ["missing"]);
    assert!(receipt["message"].as_str().unwrap().contains(&older));
}

#[test]
fn an_older_enabled_package_is_a_gap_and_a_start_cannot_skip_the_check() {
    let site = Site::open();
    site.prepare_images();
    let supplied = tempfile::tempdir().unwrap();
    std::fs::write(
        supplied.path().join("next.zip"),
        multi_domain_tests::test_archive(DOMAIN, "99.0.0", None),
    )
    .unwrap();
    let packages = site.workspace.domain_packages().unwrap();
    packages.supply_builtin(supplied.path()).unwrap();
    let input = json!({"frontend":"headless"});
    let request = site.request("r1", "c1", &input);
    let bench = Bench::default();
    let refused = admit(&site.workspace, &bench, &request).unwrap_err();
    assert!(refused.message.contains("99.0.0"), "{}", refused.message);
    let engine = site.workspace.project_engine(Some(&site.project)).unwrap();
    assert_eq!(stored(&engine, "r1").unwrap()["passed"], false);

    // A service that declares no pre-flight starts as before.
    let plain = json!({"id":"demo.plain","version":1,"operations":{}});
    let mut request = site.request("r2", "c2", &input);
    request.service = &plain;
    admit(&site.workspace, &bench, &request).unwrap();
    assert_eq!(stored(&engine, "r2").unwrap(), Value::Null);
}

/// The person who authorizes the delegation grants these bindings in the same step, so
/// they stop only a request that nobody will attend.
#[test]
fn bindings_a_person_grants_later_stop_only_a_silent_request() {
    let mut site = Site::open();
    site.prepare_images();
    let calls = "software-development.intake";
    site.service["id"] = json!(calls);
    let bench = Bench::default();
    let check = |input: &Value, id: &str| {
        let receipt = run(&site.workspace, &bench, &site.request(id, id, input)).unwrap();
        site.valid(&receipt);
        let found = receipt["items"].as_array().unwrap().iter();
        let item = found
            .filter(|item| item["id"] == "service.bindings")
            .find(|item| item["detail"].as_str().unwrap().contains("没有授权"))
            .unwrap()
            .clone();
        (receipt["passed"].clone(), item)
    };
    let (passed, attended) = check(&json!({}), "attended");
    assert_eq!(attended["status"], "deferred", "{attended}");
    assert!(attended["when"].as_str().unwrap().contains("研发授权"));
    assert!(attended["when"].as_str().unwrap().contains("提交前"));
    assert_eq!(passed, true);
    let (passed, silent) = check(&json!({"approval_mode":"silent"}), "silent");
    assert_eq!(silent["status"], "missing", "{silent}");
    assert_eq!(passed, false);
    // Both name what to authorize, so that one page can do it at any time.
    for item in [&attended, &silent] {
        let action = &item["action"];
        assert_eq!(action["kind"], "service.bind", "{item}");
        assert_eq!(action["service"], calls);
        let needed = action["bindings"].as_array().unwrap();
        assert!(!needed.is_empty());
        assert!(needed.iter().all(|b| b["status"] == "missing"
            && b["target_service"].is_string()
            && b["target_version"] == 1
            && b["expected_binding_id"].is_null()));
    }
}

impl Site {
    fn another_project(&self, title: &str) -> String {
        let packages = self.workspace.domain_packages().unwrap();
        let (digest, _, _) = packages.service_catalog(&self.project).unwrap();
        let command = Command {
            command_id: id(),
            target: None,
            expected_revision: None,
            payload: json!({"title":title}),
        };
        let made = self
            .workspace
            .create_project(RequestOrigin::Fixture, command, |project| {
                packages.bind_project(project, &digest)
            })
            .unwrap();
        made["id"].as_str().unwrap().to_owned()
    }
    fn entry(&self, bench: &Bench, id: &str, mode: &str) -> (Value, Value) {
        let input = json!({"approval_mode":mode});
        let receipt = run(&self.workspace, bench, &self.request(id, id, &input)).unwrap();
        self.valid(&receipt);
        let items = receipt["items"].as_array().unwrap();
        let entry = items.iter().find(|i| i["id"] == "delegate.entry").unwrap();
        (entry.clone(), receipt)
    }
    /// Does what the item asks for, as the operator at the workbench.
    fn publish(&self, action: &Value, target: &str) {
        let projects = action["projects"].as_array().unwrap();
        let target = projects.iter().find(|p| p["id"] == target).unwrap();
        let mut sources = target["entry_existing_sources"].clone();
        sources
            .as_array_mut()
            .unwrap()
            .push(action["source_project_id"].clone());
        let engine = self
            .workspace
            .project_engine(target["id"].as_str())
            .unwrap();
        devdesk_core::workflow_delegation::publish(
            &engine,
            serde_json::from_value(json!({"name":action["entry"],
                "type_ref":target["entry_type_ref"],"workflow_ref":target["entry_workflow_ref"],
                "sources":sources,"automatic":true,"origin_field":"origin",
                "result_ports":["result"],"trust":"internal"}))
            .unwrap(),
            target["entry_expected_revision"].as_u64().unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn a_silent_request_without_a_published_entry_is_refused_before_it_starts() {
    let site = Site::open();
    site.prepare_images();
    let developer = site.another_project("研发一组");
    let bench = Bench::default();
    let (entry, receipt) = site.entry(&bench, "first", "silent");
    assert_eq!(entry["status"], "missing", "{entry}");
    assert_eq!(receipt["passed"], false);
    assert!(receipt["message"].as_str().unwrap().contains("研发一组"));
    let action = &entry["action"];
    assert_eq!(action["kind"], "workflow.delegation.publish");
    assert_eq!(action["entry"], "sdk.domain-package.v2");
    assert_eq!(action["source_project_id"], site.project.as_str());
    assert_eq!(action["target_project_id"], developer.as_str());
    let input = json!({"approval_mode":"silent"});
    let request = site.request("first", "first", &input);
    let refused = admit(&site.workspace, &bench, &request).unwrap_err();
    assert_eq!(refused.code, "domain_service_rejected");

    // An entry that serves another project does not count.
    let other = site.another_project("别的来源");
    let mut elsewhere = action.clone();
    elsewhere["source_project_id"] = json!(other);
    site.publish(&elsewhere, &developer);
    let (entry, _) = site.entry(&bench, "second", "silent");
    assert_eq!(entry["status"], "missing", "{entry}");
    // Two projects could do the work now, so the submitter has to choose one.
    assert_eq!(entry["action"]["target_project_id"], Value::Null);

    site.publish(&entry["action"], &developer);
    let engine = site.workspace.project_engine(Some(&developer)).unwrap();
    let saved =
        devdesk_core::workflow_delegation::item(&engine, "entry:sdk.domain-package.v2").unwrap();
    assert_eq!(saved.value["sources"], json!([other, site.project]));
}

#[test]
fn an_interactive_request_defers_the_same_entry() {
    let site = Site::open();
    site.prepare_images();
    let developer = site.another_project("研发一组");
    let bench = Bench::default();
    let (entry, receipt) = site.entry(&bench, "first", "interactive");
    assert_eq!(entry["status"], "deferred", "{entry}");
    assert_eq!(entry["action"]["target_project_id"], developer.as_str());
    assert_eq!(receipt["passed"], true, "{}", receipt["message"]);

    site.publish(&entry["action"], &developer);
    for mode in ["interactive", "silent"] {
        let (entry, receipt) = site.entry(&bench, mode, mode);
        assert_eq!(entry["status"], "passed", "{entry}");
        assert_eq!(receipt["passed"], true, "{}", receipt["message"]);
    }
}

/// The start of the delegated work compares the two; a mismatch used to stop it there.
#[test]
fn an_entry_of_another_workflow_than_the_project_starts_is_a_gap() {
    let defaults = read(&unpack(PACKAGE)["configurations/defaults.json"]);
    let shipped = defaults["workflow_ref"].as_str().unwrap();
    let (package, older) = with_earlier(PACKAGE, "workflows", shipped, |_| ());
    let site = Site::with(&package);
    site.prepare_images();
    let developer = site.another_project("研发一组");
    let bench = Bench::default();
    let (entry, _) = site.entry(&bench, "first", "silent");
    let mut action = entry["action"].clone();
    let project = action["projects"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|project| project["id"] == developer.as_str())
        .unwrap();
    let selected = project["entry_workflow_ref"].as_str().unwrap().to_owned();
    assert_eq!(selected, shipped);
    let packages = site.workspace.domain_packages().unwrap();
    let kind = project["entry_type_ref"].as_str().unwrap();
    let binding = packages.workflow_binding(&developer, kind, &older).unwrap();
    assert!(binding.is_some(), "the package binds {older}");
    project["entry_workflow_ref"] = json!(older);
    site.publish(&action, &developer);

    let (entry, receipt) = site.entry(&bench, "second", "silent");
    assert_eq!(entry["status"], "missing", "{entry}");
    assert_eq!(receipt["passed"], false);
    let detail = entry["detail"].as_str().unwrap();
    assert!(
        detail.contains(&older) && detail.contains(&selected),
        "{detail}"
    );
    // The same authorization settles it: the entry is published with the project's choice.
    site.publish(&entry["action"], &developer);
    let (entry, receipt) = site.entry(&bench, "third", "silent");
    assert_eq!(entry["status"], "passed", "{entry}");
    assert_eq!(receipt["passed"], true, "{}", receipt["message"]);
}
