//! Host-credential repository creation with durable intent and replay receipts.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::io::Write;

pub(crate) trait RepositoryApi {
    fn call(&self, method: &str, endpoint: &str, body: Option<Value>) -> Result<Option<Value>>;
}
impl RepositoryApi for GitHubPullRequests {
    fn call(&self, method: &str, endpoint: &str, body: Option<Value>) -> Result<Option<Value>> {
        let mut command = self.api_command()?;
        command.args(["--method", method, endpoint]);
        if body.is_some() {
            command.args(["--input", "-"]);
        }
        let output = capture_command_split(
            command,
            Duration::from_secs(25),
            body.map(|body| serde_json::to_vec(&body))
                .transpose()
                .map_err(storage)?,
        )?;
        let value = serde_json::from_slice::<Value>(&output.stdout).ok();
        if output.code == 0 {
            return value.map(Some).ok_or_else(|| {
                err(
                    "github_response",
                    "GitHub 返回的数据不完整，请由主管重试查询",
                )
            });
        }
        if method == "GET"
            && value
                .as_ref()
                .is_some_and(|v| v["status"] == "404" || v["status"] == 404)
        {
            return Ok(None);
        }
        if method == "POST"
            && value.as_ref().is_some_and(|v| {
                matches!(
                    v["status"]
                        .as_u64()
                        .or_else(|| v["status"].as_str()?.parse().ok()),
                    Some(401 | 403 | 404 | 409 | 422)
                )
            })
        {
            return Err(err("repository_creation_rejected", "GitHub 拒绝创建仓库，尚未创建任何仓库。请检查仓库名称，以及平台已连接账号是否有创建权限").technical_not_applied());
        }
        Err(auth::api_error(
            &output,
            "无法访问 GitHub。请在平台的 GitHub 连接设置中检查账号权限，勿在对话里发送 Token",
        ))
    }
}

/// The DevDesk domain-package template (`sdk/domain/templates/package-v3`, what
/// `devdesk-domain init` writes): repository path, Git file mode and bytes.
/// Only `domain.json` depends on the package id; the managed files and their
/// hashes in `.devdesk/template.json` do not, so they are written as they are.
macro_rules! template_file {
    ($path:literal, $source:literal, $mode:literal) => {
        (
            $path,
            $mode,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../sdk/domain/templates/package-v3/",
                $source
            ))
            .as_slice(),
        )
    };
}
const BUILD_SDK: &str = ".devdesk/ci/sdk.tar.gz";
const PACKAGE_TEMPLATE: [(&str, &str, &[u8]); 13] = [
    template_file!(".devdesk/ci/sdk.tar.gz", ".devdesk/ci/sdk.tar.gz", "100644"),
    template_file!(
        ".devdesk/ci/sdk.tar.gz.sha256",
        ".devdesk/ci/sdk.tar.gz.sha256",
        "100644"
    ),
    template_file!(".devdesk/template.json", ".devdesk/template.json", "100644"),
    template_file!(
        ".github/workflows/devdesk.yml",
        ".github/workflows/devdesk.yml",
        "100644"
    ),
    template_file!(".gitignore", "_gitignore", "100644"),
    template_file!("AGENTS.md", "AGENTS.md", "100644"),
    template_file!("BUILD.md", "BUILD.md", "100644"),
    template_file!("build.sh", "build.sh", "100755"),
    template_file!("domain.json", "domain.json", "100644"),
    template_file!("package.json", "package.json", "100644"),
    template_file!("services/.gitkeep", "services/.gitkeep", "100644"),
    template_file!("shared/.gitkeep", "shared/.gitkeep", "100644"),
    template_file!("tests/package.test.mjs", "tests/package.test.mjs", "100644"),
];

/// The digest of the build SDK a new repository starts with, checked against the
/// checksum file that ships beside it.
pub(super) fn template_revision() -> Result<String> {
    let file = |name: &str| {
        PACKAGE_TEMPLATE
            .iter()
            .find(|(path, ..)| *path == name)
            .map(|(_, _, bytes)| *bytes)
            .unwrap_or_default()
    };
    let digest = format!("{:x}", Sha256::digest(file(BUILD_SDK)));
    let declared = String::from_utf8_lossy(file(".devdesk/ci/sdk.tar.gz.sha256")).into_owned();
    require(
        declared.split_whitespace().next() == Some(digest.as_str()),
        "内置的领域包模板与其校验和不一致",
    )?;
    Ok(digest)
}

/// A provisional package id from the repository name; the developer sets the
/// signed id later, `domain.json` is not a managed file.
fn package_id(repository: &str) -> String {
    let name = repository.rsplit('/').next().unwrap_or_default();
    let valid = name.len() <= 140
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if valid {
        name.to_owned()
    } else {
        "domain-package".to_owned()
    }
}

/// The first commit of a new repository is the package template, not GitHub's
/// README. GitHub's Git data API needs a non-empty repository, so the repository
/// is created with `auto_init` and the template commit, which has no parent,
/// replaces that README commit on the default branch. Author, committer and
/// dates are fixed, so a retry recreates the same commit and the same update.
fn seed_template(
    api: &impl RepositoryApi,
    endpoint: &str,
    branch: &str,
    repository: &str,
) -> Result<String> {
    let failed = |error: devdesk_domain::Error| {
        err(
            "repository_seed_failed",
            format!(
                "仓库已创建，但写入模板首个提交失败：{}。可重试当前步骤，不会重复建仓",
                error.message
            ),
        )
    };
    let id = package_id(repository);
    let sha = |value: Option<Value>| {
        value
            .and_then(|value| value["sha"].as_str().map(str::to_owned))
            .ok_or_else(|| {
                err(
                    "repository_seed_failed",
                    "GitHub 没有返回模板提交的对象编号",
                )
            })
    };
    // Git tree inline content is UTF-8. Upload the SDK as a binary blob and
    // reference its object id. A retry with the same bytes yields the same id.
    let mut tree = Vec::with_capacity(PACKAGE_TEMPLATE.len());
    for (path, mode, bytes) in PACKAGE_TEMPLATE {
        let mut item = json!({"path":path, "mode":mode, "type":"blob"});
        if path == BUILD_SDK {
            let blob = api
                .call(
                    "POST",
                    &format!("{endpoint}/git/blobs"),
                    Some(json!({"encoding":"base64", "content":STANDARD.encode(bytes)})),
                )
                .map_err(failed)?;
            item["sha"] = json!(sha(blob)?);
        } else {
            let text = std::str::from_utf8(bytes).map_err(storage)?;
            item["content"] = if path == "domain.json" {
                json!(text.replace("{{id}}", &id))
            } else {
                json!(text)
            };
        }
        tree.push(item);
    }
    let tree = sha(api
        .call(
            "POST",
            &format!("{endpoint}/git/trees"),
            Some(json!({"tree": tree})),
        )
        .map_err(failed)?)?;
    let signature = json!({"name": "DevDesk", "email": "devdesk@users.noreply.github.com",
        "date": "2026-01-01T00:00:00Z"});
    let commit = sha(api
        .call(
            "POST",
            &format!("{endpoint}/git/commits"),
            Some(
                json!({"message": "chore: 从 DevDesk 领域包模板初始化", "tree": tree,
                "parents": [], "author": signature, "committer": signature}),
            ),
        )
        .map_err(failed)?)?;
    api.call(
        "PATCH",
        &format!(
            "{endpoint}/git/refs/heads/{}",
            crate::github_delivery::segment(branch)
        ),
        Some(json!({"sha": commit, "force": true})),
    )
    .map_err(failed)?
    .ok_or_else(|| {
        err(
            "repository_seed_failed",
            "GitHub 没有确认默认分支已指向模板提交",
        )
    })?;
    Ok(commit)
}

fn persist(path: &Path, value: &Value) -> Result<()> {
    reject_symlink(path)?;
    let temporary = path.with_extension("tmp");
    reject_symlink(&temporary)?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(storage)?;
    file.write_all(&serde_json::to_vec(value).map_err(storage)?)
        .map_err(storage)?;
    file.sync_all().map_err(storage)?;
    fs::rename(&temporary, path).map_err(storage)?;
    File::open(path.parent().unwrap())
        .and_then(|directory| directory.sync_all())
        .map_err(storage)
}

pub(super) fn prepare(
    api: &impl RepositoryApi,
    root: &Path,
    request: &RepositoryRequest,
    operation: &str,
    fresh: bool,
) -> Result<Value> {
    request.validate()?;
    require(
        !operation.is_empty() && operation.len() <= 200,
        "仓库操作编号无效",
    )?;
    reject_symlink(root)?;
    fs::create_dir_all(root).map_err(storage)?;
    let path = root.join(format!("{:x}.json", Sha256::digest(operation.as_bytes())));
    reject_symlink(&path)?;
    let mut journal = if path.exists() {
        let saved: Value =
            serde_json::from_slice(&fs::read(&path).map_err(storage)?).map_err(storage)?;
        require(
            saved["request"] == serde_json::to_value(request).map_err(storage)?
                && saved["operation_id"] == operation,
            "仓库操作已绑定另一份需求，不能更改原请求",
        )?;
        if !saved["receipt"].is_null() {
            request.validate_receipt(operation, &saved["receipt"])?;
            return Ok(saved["receipt"].clone());
        }
        saved
    } else {
        if !fresh && request.mode == RepositoryMode::Create {
            return Err(err(
                "needs_reconciliation",
                "没有找到原建仓回执，主管需要先核对操作记录，不能再次创建",
            ));
        }
        let initial = json!({"operation_id": operation, "request": request, "dispatched": false});
        persist(&path, &initial)?;
        initial
    };
    if !fresh && journal["dispatched"] != true && journal["created_repository"].is_null() {
        let rejected = journal["rejected"] == true;
        return Err(err(
            if rejected {
                "repository_creation_rejected"
            } else {
                "repository_prepare_not_applied"
            },
            if rejected {
                "GitHub 已明确拒绝原建仓请求，没有创建仓库"
            } else {
                "原操作尚未执行任何仓库写入，可修复连接或配置后重试当前步骤"
            },
        )
        .technical_not_applied());
    }
    let result: Result<Value> = (|| {
        let endpoint = format!("repos/{}", request.repository);
        let repository = if !journal["created_repository"].is_null() {
            journal["created_repository"].clone()
        } else if request.mode == RepositoryMode::Reuse {
            api.call("GET", &endpoint, None)?.ok_or_else(|| {
                err(
                    "repository_not_found",
                    "找不到所选仓库，请检查名称及平台 GitHub 账号的访问权限",
                )
            })?
        } else {
            if !fresh && journal["rejected"] == true {
                return Err(err(
                    "repository_creation_rejected",
                    "GitHub 已明确拒绝原建仓请求，没有创建仓库",
                )
                .technical_not_applied());
            }
            if !fresh || journal["dispatched"] == true {
                return Err(err(
                    "needs_reconciliation",
                    "建仓请求已发出，但没有收到确认。主管需要核对 GitHub 中的仓库和操作记录；在核对前不会重复建仓",
                ));
            }
            // GitHub follows renamed repositories. A redirect to a different
            // full_name does not reserve the old name. Only create by owner/name.
            if api.call("GET", &endpoint, None)?.is_some_and(|repo| {
                repo["full_name"].as_str().is_none_or(|name| {
                    name.is_empty() || name.eq_ignore_ascii_case(&request.repository)
                })
            }) {
                return Err(err(
                    "repository_exists",
                    "这个仓库已经存在，本次没有创建。请在新的接入申请中选择“复用已有仓库”，或填写其他仓库名称",
                ));
            }
            let account = api.call("GET", "user", None)?.ok_or_else(|| {
                err(
                    "github_auth_invalid",
                    "平台 GitHub 账号未登录，请检查连接设置",
                )
            })?;
            let (owner, name) = request.repository.split_once('/').unwrap();
            let create_endpoint = if account["login"]
                .as_str()
                .is_some_and(|login| login.eq_ignore_ascii_case(owner))
            {
                "user/repos".to_owned()
            } else {
                format!("orgs/{owner}/repos")
            };
            // Persist before the only external write. An unknown outcome is never resent.
            journal["dispatched"] = json!(true);
            journal["rejected"] = json!(false);
            persist(&path, &journal)?;
            let creation = api.call(
                "POST",
                &create_endpoint,
                Some(json!({"name": name, "private": request.private, "auto_init": true})),
            );
            if creation
                .as_ref()
                .is_err_and(|error| error.code == "repository_creation_rejected")
            {
                journal["dispatched"] = json!(false);
                journal["rejected"] = json!(true);
                persist(&path, &journal)?;
            }
            let created = creation?.ok_or_else(|| {
                err(
                    "needs_reconciliation",
                    "GitHub 未返回建仓确认，请由主管核对操作记录",
                )
            })?;
            require(
                created["full_name"]
                    .as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(&request.repository))
                    && created["id"].as_u64().is_some_and(|id| id > 0)
                    && created["private"] == request.private,
                "GitHub 建仓返回的仓库与申请不一致，请由主管核对，不能继续发布",
            )?;
            journal["created_repository"] = created.clone();
            persist(&path, &journal)?;
            created
        };
        let branch = repository["default_branch"]
            .as_str()
            .filter(|branch| !branch.is_empty())
            .ok_or_else(|| {
                err(
                    "repository_empty",
                    "所选仓库还没有默认分支。请由工程岗位完成仓库初始化后重试查询",
                )
            })?;
        // A repository this operation created starts from the package template.
        if request.mode == RepositoryMode::Create && journal["seed_commit"].is_null() {
            // On retries the old name may redirect again. Never force-update
            // a different repository, even if the requested path still resolves.
            let live = api.call("GET", &endpoint, None)?.unwrap_or_default();
            require(
                live["id"] == repository["id"]
                    && live["full_name"]
                        .as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case(&request.repository))
                    && live["private"] == request.private,
                "仓库路径尚未指向本次创建的仓库，请核对仓库编号后重试模板写入",
            )?;
            let commit = seed_template(api, &endpoint, branch, &request.repository)?;
            journal["seed_commit"] = json!(commit);
            persist(&path, &journal)?;
        }
        let commit = api
            .call(
                "GET",
                &format!(
                    "{endpoint}/commits/{}",
                    crate::github_delivery::segment(branch)
                ),
                None,
            )?
            .ok_or_else(|| {
                err(
                    "repository_empty",
                    "仓库初始提交暂不可读，请由主管稍后重试查询",
                )
            })?;
        let receipt = json!({"operation_id":operation, "mode":request.mode,
        "repository":repository["full_name"], "repository_id":repository["id"],
        "url":repository["html_url"], "private":repository["private"],
        "default_branch":branch, "revision":commit["sha"]});
        request.validate_receipt(operation, &receipt)?;
        journal["receipt"] = receipt.clone();
        persist(&path, &journal)?;
        Ok(receipt)
    })();
    if let Err(error) = &result
        && journal["dispatched"] != true
        && journal["created_repository"].is_null()
        && error.code != "repository_creation_rejected"
    {
        // Read/preflight failure: persist proof that the external write was never dispatched.
        journal["preflight_failed"] = json!(true);
        persist(&path, &journal)?;
        return Err(err(
            "repository_prepare_not_applied",
            format!(
                "仓库准备尚未执行写入：{}。修复后可重试当前步骤",
                error.message
            ),
        )
        .technical_not_applied());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    struct Fake {
        calls: RefCell<Vec<String>>,
        exists: bool,
        unknown: bool,
        rejected: bool,
    }
    fn row() -> Value {
        json!({"id": 42, "full_name":"owner/new", "html_url":"https://github.com/owner/new", "private":true, "default_branch":"trunk"})
    }
    impl RepositoryApi for Fake {
        fn call(&self, method: &str, endpoint: &str, body: Option<Value>) -> Result<Option<Value>> {
            self.calls.borrow_mut().push(format!("{method} {endpoint}"));
            match (method, endpoint) {
                ("POST", "user/repos") if self.rejected => {
                    Err(err("repository_creation_rejected", "forbidden").technical_not_applied())
                }
                ("GET", "user") => Ok(Some(json!({"login":"owner"}))),
                ("GET", "repos/owner/new") => Ok((self.exists
                    || self.calls.borrow().iter().any(|c| c == "POST user/repos"))
                .then(row)),
                ("POST", "user/repos") if self.unknown => {
                    Err(err("needs_reconciliation", "timeout"))
                }
                ("POST", "user/repos") => Ok(Some(row())),
                ("GET", "repos/owner/new/commits/trunk") => Ok(Some(json!({"sha":"a".repeat(40)}))),
                ("POST", "repos/owner/new/git/blobs") => {
                    let blob = body.unwrap();
                    assert_eq!(blob["encoding"], "base64");
                    let bytes = STANDARD.decode(blob["content"].as_str().unwrap()).unwrap();
                    let sdk = PACKAGE_TEMPLATE
                        .iter()
                        .find(|(path, ..)| *path == BUILD_SDK)
                        .unwrap();
                    assert_eq!(bytes, sdk.2);
                    Ok(Some(json!({"sha":"b".repeat(40)})))
                }
                ("POST", "repos/owner/new/git/trees") => {
                    let tree = body.unwrap();
                    let entries = tree["tree"].as_array().unwrap();
                    let entry =
                        |name: &str| entries.iter().find(|entry| entry["path"] == name).unwrap();
                    assert_eq!(entry(BUILD_SDK)["sha"], "b".repeat(40));
                    assert!(entry(BUILD_SDK).get("content").is_none());
                    assert_eq!(entry("build.sh")["mode"], "100755");
                    assert!(entry(".devdesk/ci/sdk.tar.gz.sha256")["content"].is_string());
                    Ok(Some(json!({"sha":"t".repeat(40)})))
                }
                ("POST", "repos/owner/new/git/commits") => Ok(Some(json!({"sha":"a".repeat(40)}))),
                ("PATCH", "repos/owner/new/git/refs/heads/trunk") => Ok(Some(json!({"object":{}}))),
                _ => panic!("unexpected request: {method} {endpoint}"),
            }
        }
    }
    fn temp() -> PathBuf {
        std::env::temp_dir().join(format!("devdesk-repository-test-{}", uuid::Uuid::new_v4()))
    }
    fn request(mode: RepositoryMode) -> RepositoryRequest {
        RepositoryRequest {
            mode,
            repository: "owner/new".into(),
            private: true,
        }
    }
    #[test]
    fn create_and_replay_use_one_write_and_actual_default_branch() {
        let root = temp();
        let api = Fake {
            calls: RefCell::default(),
            exists: false,
            unknown: false,
            rejected: false,
        };
        let receipt = prepare(
            &api,
            &root,
            &request(RepositoryMode::Create),
            "operation",
            true,
        )
        .unwrap();
        assert_eq!(receipt["default_branch"], "trunk");
        assert_eq!(
            prepare(
                &api,
                &root,
                &request(RepositoryMode::Create),
                "operation",
                false
            )
            .unwrap(),
            receipt
        );
        assert_eq!(
            api.calls
                .borrow()
                .iter()
                .filter(|call| *call == "POST user/repos")
                .count(),
            1
        );
        // Create, then the template commit replaces GitHub's README commit once.
        assert_eq!(
            api.calls
                .borrow()
                .iter()
                .filter(|call| call.contains("/git/"))
                .count(),
            4
        );
        assert_eq!(api.calls.borrow().len(), 9);
        assert!(
            prepare(
                &api,
                &root,
                &request(RepositoryMode::Reuse),
                "operation",
                true
            )
            .is_err()
        );
        fs::remove_dir_all(root).unwrap();
    }
    /// The embedded template is the SDK's template directory, file for file.
    #[test]
    fn the_seeded_template_is_the_sdk_template() {
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/domain/templates/package-v3");
        let mut on_disk = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let relative = path
                        .strip_prefix(&root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    on_disk.push(if relative == "_gitignore" {
                        ".gitignore".to_owned()
                    } else {
                        relative
                    });
                }
            }
        }
        on_disk.sort();
        let embedded: Vec<String> = PACKAGE_TEMPLATE
            .iter()
            .map(|(path, ..)| (*path).to_owned())
            .collect();
        assert_eq!(embedded, on_disk);
        assert_eq!(package_id("owner/acme.report"), "acme.report");
        assert_eq!(package_id("owner/-x"), "domain-package");
    }
    #[test]
    fn reuse_never_creates_and_existing_name_is_not_adopted() {
        let root = temp();
        let api = Fake {
            calls: RefCell::default(),
            exists: true,
            unknown: false,
            rejected: false,
        };
        assert!(
            prepare(
                &api,
                &root,
                &request(RepositoryMode::Create),
                "create",
                true
            )
            .is_err()
        );
        assert!(prepare(&api, &root, &request(RepositoryMode::Reuse), "reuse", true).is_ok());
        assert!(
            api.calls
                .borrow()
                .iter()
                .all(|call| call.starts_with("GET"))
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn renamed_repository_never_receives_template_writes() {
        struct Redirect(Fake, bool);
        impl RepositoryApi for Redirect {
            fn call(
                &self,
                method: &str,
                endpoint: &str,
                body: Option<Value>,
            ) -> Result<Option<Value>> {
                if endpoint == "repos/owner/new" && (self.1 || self.0.calls.borrow().is_empty()) {
                    return Ok(Some(
                        json!({"id": 9, "full_name":"owner/backup", "private":true}),
                    ));
                }
                self.0.call(method, endpoint, body)
            }
        }
        let root = temp();
        let mut api = Redirect(
            Fake {
                calls: RefCell::default(),
                exists: false,
                unknown: false,
                rejected: false,
            },
            true,
        );
        let req = request(RepositoryMode::Create);
        assert!(prepare(&api, &root, &req, "redirect", true).is_err());
        assert!(!api.0.calls.borrow().iter().any(|c| c.contains("/git/")));
        api.1 = false;
        let receipt = prepare(&api, &root, &req, "redirect", false).unwrap();
        assert_eq!(receipt["repository_id"], 42);
        assert_eq!(
            api.0
                .calls
                .borrow()
                .iter()
                .filter(|c| *c == "POST user/repos")
                .count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn preflight_failure_can_retry_without_reconciliation_writes() {
        struct Disconnected;
        impl RepositoryApi for Disconnected {
            fn call(&self, method: &str, _: &str, _: Option<Value>) -> Result<Option<Value>> {
                assert_eq!(method, "GET");
                Err(err("github_unavailable", "连接暂时不可用"))
            }
        }
        struct InspectOnly;
        impl RepositoryApi for InspectOnly {
            fn call(&self, _: &str, _: &str, _: Option<Value>) -> Result<Option<Value>> {
                panic!("reconciliation must use the durable no-write proof");
            }
        }
        let root = temp();
        let selected = request(RepositoryMode::Create);
        let failed = prepare(&Disconnected, &root, &selected, "operation", true).unwrap_err();
        assert_eq!(failed.code, "repository_prepare_not_applied");
        assert!(failed.execution_failure.is_some());
        assert_eq!(
            prepare(&InspectOnly, &root, &selected, "operation", false)
                .unwrap_err()
                .code,
            "repository_prepare_not_applied"
        );
        let api = Fake {
            calls: RefCell::default(),
            exists: false,
            unknown: false,
            rejected: false,
        };
        prepare(&api, &root, &selected, "operation", true).unwrap();
        assert_eq!(
            api.calls
                .borrow()
                .iter()
                .filter(|call| *call == "POST user/repos")
                .count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn unknown_create_is_not_retried() {
        let root = temp();
        let api = Fake {
            calls: RefCell::default(),
            exists: false,
            unknown: true,
            rejected: false,
        };
        assert!(
            prepare(
                &api,
                &root,
                &request(RepositoryMode::Create),
                "operation",
                true
            )
            .is_err()
        );
        assert!(
            prepare(
                &api,
                &root,
                &request(RepositoryMode::Create),
                "operation",
                false
            )
            .is_err()
        );
        assert!(
            prepare(
                &api,
                &root,
                &request(RepositoryMode::Create),
                "operation",
                true
            )
            .is_err()
        );
        assert_eq!(
            api.calls
                .borrow()
                .iter()
                .filter(|call| call.starts_with("POST"))
                .count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod rejection_tests {
    use super::*;
    struct Rejected;
    impl RepositoryApi for Rejected {
        fn call(&self, method: &str, endpoint: &str, _: Option<Value>) -> Result<Option<Value>> {
            match (method, endpoint) {
                ("GET", "repos/owner/new") => Ok(None),
                ("GET", "user") => Ok(Some(json!({"login":"owner"}))),
                ("POST", "user/repos") => {
                    Err(err("repository_creation_rejected", "forbidden").technical_not_applied())
                }
                _ => panic!("unexpected call"),
            }
        }
    }
    struct NoWrites;
    impl RepositoryApi for NoWrites {
        fn call(&self, _: &str, _: &str, _: Option<Value>) -> Result<Option<Value>> {
            panic!("reconciliation must use the rejection receipt, never resend")
        }
    }
    #[test]
    fn confirmed_rejection_is_provably_unapplied_during_reconciliation() {
        let root = std::env::temp_dir().join(format!(
            "devdesk-rejected-repository-{}",
            uuid::Uuid::new_v4()
        ));
        let request = RepositoryRequest {
            mode: RepositoryMode::Create,
            repository: "owner/new".into(),
            private: true,
        };
        assert_eq!(
            prepare(&Rejected, &root, &request, "operation", true)
                .unwrap_err()
                .code,
            "repository_creation_rejected"
        );
        let error = prepare(&NoWrites, &root, &request, "operation", false).unwrap_err();
        assert_eq!(error.code, "repository_creation_rejected");
        assert!(error.execution_failure.is_some());
        fs::remove_dir_all(root).unwrap();
    }
}
