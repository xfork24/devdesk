//! Coordinator-only Git operations. Candidate and advance identities survive lost DB receipts.
use super::*;
use crate::process::{Output, capture_command};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    process::Command,
    time::Duration,
};
mod delivery_projection;
mod diff;
mod export;
pub use export::ExportBudget;
mod retry_workspace;
mod test_configuration;
mod workspace_continuation;

/// For Git work that touches every file of a repository, on a busy machine.
const CHECKOUT_TIME: Duration = Duration::from_secs(180);

struct GitLease(File);

impl Drop for GitLease {
    fn drop(&mut self) {
        // A concurrent fork can retain the open file description until exec.
        // Closing our descriptor alone would extend the lease into the next call.
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

impl GitLease {
    fn acquire(path: &Path, pending: &str) -> Result<Self> {
        reject_symlink(path)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(storage)?;
        fs2::FileExt::try_lock_exclusive(&file).map_err(|error| {
            if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() {
                err("resource_pending", pending)
            } else {
                storage(error)
            }
        })?;
        Ok(Self(file))
    }
}

pub(crate) fn matches_owned_git_journal(kind: &str, body: &Value, owners: &BTreeSet<&str>) -> bool {
    if !matches!(
        kind,
        "checkpoint"
            | "snapshot"
            | "publish_ref"
            | "delivery_projection"
            | "delivery_sync"
            | "worktree"
            | "repository_receipt"
    ) {
        return false;
    }
    [
        "/spec/owner",
        "/action/owner",
        "/receipt/worktree/owner",
        "/context/source/owner",
        "/context/target/owner",
        "/action/context/source/owner",
        "/action/context/target/owner",
    ]
    .into_iter()
    .filter_map(|path| body.pointer(path).and_then(Value::as_str))
    .any(|owner| owners.contains(owner))
}

fn owned_git_journal(entry: &fs::DirEntry, kind: &str, owners: &BTreeSet<&str>) -> Result<bool> {
    if !entry.file_type().map_err(storage)?.is_file() {
        return Ok(false);
    }
    let Ok(body): std::result::Result<Value, _> =
        serde_json::from_slice(&fs::read(entry.path()).map_err(storage)?)
    else {
        return Ok(false);
    };
    Ok(matches_owned_git_journal(kind, &body, owners))
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct RepositoryFacts {
    pub path: String,
    pub repository: String,
    pub mainline: String,
    pub head: String,
    pub object_format: String,
    pub export: ExportReport,
}
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct WorktreeReceipt {
    pub project: Id,
    pub owner: Id,
    pub branch: String,
    pub path: String,
    pub base: String,
    pub operation: Id,
}
pub struct CliGit {
    root: PathBuf,
    github: crate::github::GitHubPullRequests,
}

#[derive(Debug, PartialEq, Eq)]
enum SourceRefState {
    Published,
    AtExpectedStart,
    Unexpected,
}

fn source_ref_state(
    observed: Option<&str>,
    expected: Option<&str>,
    desired: &str,
) -> SourceRefState {
    if observed == Some(desired) {
        SourceRefState::Published
    } else if observed == expected {
        SourceRefState::AtExpectedStart
    } else {
        SourceRefState::Unexpected
    }
}

#[cfg(test)]
#[test]
fn rebase_republication_keeps_the_original_lease_after_a_lost_receipt() {
    use SourceRefState::*;

    assert_eq!(
        source_ref_state(Some("old"), Some("old"), "rebased"),
        AtExpectedStart
    );
    assert_eq!(
        source_ref_state(Some("rebased"), Some("old"), "rebased"),
        Published
    );
    assert_eq!(
        source_ref_state(Some("racing"), Some("old"), "rebased"),
        Unexpected
    );
    assert_eq!(source_ref_state(None, Some("old"), "rebased"), Unexpected);
    assert_eq!(source_ref_state(None, None, "first"), AtExpectedStart);
}

/// The repository folder a caller names. A path inside the repository is a common mix-up,
/// so the refusal says what belongs here and what came instead.
fn repository_folder(input: &Value) -> Result<PathBuf> {
    let path = input["path"]
        .as_str()
        .filter(|path| !path.is_empty() && path.len() <= 4096)
        .ok_or_else(|| err("invalid_params", "请提供本地仓库路径"))?;
    if !Path::new(path).is_absolute() {
        return Err(err(
            "invalid_params",
            format!("path 要写仓库目录的绝对路径，不是仓库内的文件；收到 {path}"),
        ));
    }
    fs::canonicalize(path).map_err(|_| err("not_found", format!("本地仓库路径不可读：{path}")))
}

#[test]
fn a_file_inside_the_repository_is_not_taken_for_the_repository() {
    let selection = GitSnapshotSelection {
        files: vec![],
        searches: BTreeMap::new(),
    };
    let input = json!({"path":"tests/d3/boundary.test.mjs","revision":"0".repeat(40)});
    let refused = local_git_snapshot(&input, &selection).err().unwrap();
    assert_eq!(refused.code, "invalid_params");
    assert!(refused.message.contains("仓库目录的绝对路径"));
    assert!(refused.message.contains("tests/d3/boundary.test.mjs"));
}

/// Read-only local Git with fixed commands. The caller supplies an explicit
/// location and the package receives only the resulting facts.
pub fn local_git(input: &Value, diff: bool) -> Result<Value> {
    let folder = repository_folder(input)?;
    let revision = |key: &str| {
        input[key]
            .as_str()
            .filter(|s| {
                *s == "HEAD"
                    || (matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
            })
            .ok_or_else(|| err("invalid_params", "修订必须为 HEAD 或完整 OID"))
    };
    let head = inspect_local_git(&folder, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    if diff {
        let from = revision("from")?;
        let to = revision("to")?;
        let diff = inspect_local_git(
            &folder,
            &["diff", "--no-ext-diff", "--no-textconv", from, to, "--"],
        )?;
        Ok(json!({"head":head.trim(),"diff":diff}))
    } else {
        Ok(json!({"head":head.trim()}))
    }
}

fn inspect_local_git(path: &Path, args: &[&str]) -> Result<String> {
    let result = read_local_git(path, args)?;
    if result.code != 0 {
        let stderr = String::from_utf8_lossy(&result.stderr);
        let detail = stderr
            .lines()
            .map(str::trim)
            .find(|s| !s.is_empty())
            .map(|s| s.chars().take(200).collect::<String>());
        return Err(err(
            "git_read_failed",
            match detail {
                Some(d) => format!("Git 无法读取指定仓库或修订（{d}）"),
                None => "Git 无法读取指定仓库或修订".into(),
            },
        ));
    }
    String::from_utf8(result.stdout).map_err(|_| err("git_read_failed", "Git 内容不是 UTF-8"))
}

fn read_local_git(path: &Path, args: &[&str]) -> Result<Output> {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--no-pager",
            "--no-replace-objects",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-C",
        ])
        .arg(path)
        .args(args);
    let result = crate::process::capture_command_split(command, Duration::from_secs(10), None)?;
    Ok(result)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GitSnapshotSelection {
    pub files: Vec<String>,
    #[serde(default)]
    pub searches: BTreeMap<String, GitSnapshotSearch>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GitSnapshotSearch {
    pub glob: String,
    pub needles: Vec<String>,
}

impl GitSnapshotSelection {
    pub fn validate(&self) -> Result<()> {
        require(
            self.files.len() <= 16
                && self.files.iter().all(|path| test_relative_path(path))
                && self.searches.len() <= 8
                && self.searches.values().all(|search| {
                    !search.glob.starts_with(['-', ':'])
                        && !search.glob.is_empty()
                        && search.glob.len() <= 128
                        && !search.glob.contains('\0')
                        && (1..=8).contains(&search.needles.len())
                        && search.needles.iter().all(|needle| {
                            !needle.is_empty() && needle.len() <= 128 && !needle.contains('\0')
                        })
                }),
            "Git 文件和搜索合同超出边界",
        )
    }
}

#[derive(Serialize)]
pub(crate) struct GitTrackedSnapshot {
    pub revision: String,
    pub paths: BTreeSet<String>,
    pub files: BTreeMap<String, String>,
    pub matches: BTreeMap<String, bool>,
}

pub(crate) fn local_git_snapshot(
    input: &Value,
    selection: &GitSnapshotSelection,
) -> Result<GitTrackedSnapshot> {
    let path = repository_folder(input)?;
    let revision = input["revision"]
        .as_str()
        .filter(|revision| valid_oid(revision))
        .ok_or_else(|| err("invalid_params", "Git 快照需要完整提交 OID"))?;
    tracked_snapshot(&path, revision, selection)
}

fn tracked_snapshot(
    path: &Path,
    revision: &str,
    selection: &GitSnapshotSelection,
) -> Result<GitTrackedSnapshot> {
    selection.validate()?;
    require(valid_oid(revision), "Git 快照需要完整提交 OID")?;
    let commit = format!("{revision}^{{commit}}");
    require(
        inspect_local_git(path, &["rev-parse", "--verify", &commit])?.trim() == revision,
        "Git 快照需要原始提交身份",
    )?;
    let tree = inspect_local_git(path, &["ls-tree", "-r", "-z", "--full-tree", revision])?;
    let entries = tree
        .split('\0')
        .filter_map(|entry| {
            let (metadata, file) = entry.split_once('\t')?;
            let mut fields = metadata.split_whitespace();
            let mode = fields.next()?;
            let kind = fields.next()?;
            let oid = fields.next()?;
            (matches!(mode, "100644" | "100755") && kind == "blob" && test_relative_path(file))
                .then_some((file, oid))
        })
        .collect::<BTreeMap<_, _>>();
    let mut snapshot = GitTrackedSnapshot {
        revision: revision.into(),
        paths: entries.keys().map(|path| (*path).to_owned()).collect(),
        files: BTreeMap::new(),
        matches: BTreeMap::new(),
    };
    for file in &selection.files {
        let Some(oid) = entries.get(file.as_str()) else {
            continue;
        };
        snapshot.files.insert(
            file.clone(),
            inspect_local_git(path, &["cat-file", "blob", oid])?,
        );
    }
    for (name, search) in &selection.searches {
        let mut args = vec!["grep", "-q", "-F", "--no-textconv"];
        for needle in &search.needles {
            args.extend(["-e", needle]);
        }
        args.extend([revision, "--", &search.glob]);
        let output = read_local_git(path, &args)?;
        require(matches!(output.code, 0 | 1), "无法搜索 Git 跟踪内容")?;
        snapshot.matches.insert(name.clone(), output.code == 0);
    }
    Ok(snapshot)
}

/// Refused before anything was written: the seal was asked for an older source.
fn checkpoint_source_moved(expected: &str, head: &str) -> Error {
    err(
        "checkpoint_source_moved",
        format!(
            "封存没有执行，也没有写入：要求封存的是 {}，工作区已推进到 {}。对同一版本重试不会成功，需由产出代码的步骤重做，其后的步骤会重新读取工作区",
            &expected[..expected.len().min(12)],
            &head[..head.len().min(12)],
        ),
    )
    .technical_not_applied()
}
fn valid_oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid_repository(name: &str) -> bool {
    let mut parts = name.split('/');
    matches!((parts.next(),parts.next(),parts.next()),(Some(a),Some(b),None) if [a,b].iter().all(|s|!s.is_empty()&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.".contains(&b))))
}
fn checked_uuid(value: &str) -> Result<()> {
    require(
        uuid::Uuid::parse_str(value).is_ok(),
        "Git 资源标识必须是 UUID",
    )
}
fn mainline_operation_id(operation: uuid::Uuid) -> uuid::Uuid {
    uuid::Uuid::from_u128(operation.as_u128() ^ 0x6d61696e6c696e650000000000000000)
}

fn missing_branch(repository: &str, branch: &str) -> Error {
    err(
        "git_command_failed",
        format!("仓库 {repository} 没有分支 {branch}，请核对分支名，或在 GitHub 上建好后重试"),
    )
}

impl CliGit {
    pub fn new(root: &Path) -> Result<Self> {
        Ok(Self {
            root: fs::canonicalize(root).map_err(storage)?,
            github: crate::github::GitHubPullRequests::new(root)?,
        })
    }
    pub fn purge_local_work(&self, project: &str, plan: &Value) -> Result<()> {
        let project_root = self.project(project)?;
        let path = project_root.join("repository");
        reject_symlink(&path)?;
        if !path.is_dir() {
            return Ok(());
        }
        let repo = self.repository(project)?;
        let listed = self.output(&repo, &["worktree", "list", "--porcelain"])?;
        let mut references = std::collections::BTreeSet::new();
        let owners = ["owners", "workflows"]
            .into_iter()
            .flat_map(|key| {
                plan[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
            })
            .collect::<std::collections::BTreeSet<_>>();
        for owner in &owners {
            checked_uuid(owner)?;
            for kind in ["features", "tasks", "candidates"] {
                let parent = project_root.join("execution/worktrees").join(kind);
                for component in [
                    project_root.join("execution"),
                    project_root.join("execution/worktrees"),
                    parent.clone(),
                ] {
                    reject_symlink(&component)?;
                }
                let tree = parent.join(owner);
                reject_symlink(&tree)?;
                let tree = tree
                    .to_str()
                    .ok_or_else(|| err("storage", "工作副本路径无效"))?;
                references.insert(format!("refs/heads/devdesk/{kind}/{owner}"));
                references.insert(format!("refs/remotes/origin/devdesk/{kind}/{owner}"));
                if let Some(entry) = listed.split("\n\n").find(|record| {
                    record
                        .lines()
                        .next()
                        .and_then(|line| line.strip_prefix("worktree "))
                        == Some(tree)
                }) {
                    if let Some(branch) = entry
                        .lines()
                        .find_map(|line| line.strip_prefix("branch refs/heads/"))
                        && DeliveryBranch::parse(branch)
                            .is_some_and(|b| b.namespace.is_some() && b.owner == *owner)
                    {
                        references.insert(format!("refs/heads/{branch}"));
                        references.insert(format!("refs/remotes/origin/{branch}"));
                    }
                    self.output(&repo, &["worktree", "remove", "--force", "--", tree])?;
                } else {
                    require(
                        !Path::new(tree).exists(),
                        "未登记的本地工作副本需先核对归属",
                    )?;
                }
            }
        }
        let keep = self.output(&repo, &["worktree", "list", "--porcelain"])?;
        for branch in keep.lines().filter_map(|line| line.strip_prefix("branch ")) {
            references.remove(branch);
        }
        let mut operations = plan["operations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|id| uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == *id))
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>();
        let execution = project_root.join("execution");
        let journal = execution.join("git-operations");
        reject_symlink(&execution)?;
        reject_symlink(&journal)?;
        let mut journals = Vec::new();
        if journal.is_dir() {
            for entry in fs::read_dir(journal).map_err(storage)? {
                let entry = entry.map_err(storage)?;
                let name = entry.file_name();
                let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
                    continue;
                };
                let Some((kind, suffix)) = stem.split_at_checked(stem.len().saturating_sub(37))
                else {
                    continue;
                };
                let Some(id) = suffix
                    .strip_prefix('-')
                    .filter(|id| checked_uuid(id).is_ok())
                else {
                    continue;
                };
                if !operations.contains(id) && !owned_git_journal(&entry, kind, &owners)? {
                    continue;
                }
                operations.insert(id.to_owned());
                journals.push(entry.path());
            }
        }
        for operation in &operations {
            for kind in [
                "snapshots",
                "candidates",
                "delivery-projections",
                "advances",
            ] {
                references.insert(format!("refs/devdesk/{kind}/{operation}"));
            }
        }
        let input: String = references
            .into_iter()
            .map(|reference| format!("delete {reference}\n"))
            .collect();
        let result = self.git(&repo, &["update-ref", "--stdin"], Some(input.into_bytes()))?;
        require(result.code == 0, "本地工作分支清理失败")?;
        for path in journals {
            reject_symlink(&path)?;
            fs::remove_file(path).map_err(storage)?;
        }
        Ok(())
    }
    pub(crate) fn repair_relocated_worktrees(
        &self,
        old: &Path,
        new: &Path,
        repository: &str,
        worktrees: &[RepositoryWorktree],
    ) -> Result<()> {
        let repo = new.join("repository");
        reject_symlink(&repo)?;
        require(
            self.output(&repo, &["rev-parse", "--is-bare-repository"])? == "true"
                && self
                    .output(&repo, &["remote", "get-url", "origin"])?
                    .eq_ignore_ascii_case(&format!("https://github.com/{repository}.git")),
            "待接回项目的裸仓库或 GitHub 来源不符",
        )?;
        let admin = repo.join("worktrees");
        reject_symlink(&admin)?;
        if admin.is_dir() {
            for entry in fs::read_dir(&admin).map_err(storage)? {
                let entry = entry.map_err(storage)?;
                let kind = entry.file_type().map_err(storage)?;
                if entry.file_name() == ".DS_Store" && kind.is_file() {
                    continue;
                }
                require(kind.is_dir(), "Git 工作树登记无效")?;
                let gitdir = entry.path().join("gitdir");
                reject_symlink(&gitdir)?;
                require(gitdir.is_file(), "Git 工作树指针无效")?;
                let raw = fs::read_to_string(&gitdir).map_err(storage)?;
                let path = Path::new(raw.trim());
                require(
                    [old, new].iter().any(|root| {
                        path.strip_prefix(root.join("execution/worktrees"))
                            .is_ok_and(|tail| {
                                tail.components()
                                    .all(|part| matches!(part, std::path::Component::Normal(_)))
                            })
                    }),
                    "Git 工作树登记越过项目目录",
                )?;
                if path.try_exists().map_err(storage)? {
                    require(
                        path.starts_with(new) && path.canonicalize().map_err(storage)? == path,
                        "Git 工作树指针仍指向目标项目之外的文件",
                    )?;
                }
                reject_symlink(&entry.path().join("commondir"))?;
            }
        }
        let old_admin = old.join("repository/worktrees");
        let mut present = Vec::new();
        for tree in worktrees {
            let path = Path::new(&tree.path);
            reject_symlink(path)?;
            if !path.try_exists().map_err(storage)? {
                continue;
            }
            require(
                path.is_dir() && path.canonicalize().map_err(storage)? == path,
                "工作树目录无效",
            )?;
            let gitfile = path.join(".git");
            reject_symlink(&gitfile)?;
            require(gitfile.is_file(), "工作树缺少 Git 指针")?;
            let contents = fs::read_to_string(gitfile).map_err(storage)?;
            let linked = contents
                .trim()
                .strip_prefix("gitdir: ")
                .map(Path::new)
                .and_then(|path| {
                    path.strip_prefix(&old_admin)
                        .or_else(|_| path.strip_prefix(&admin))
                        .ok()
                })
                .ok_or_else(|| err("incompatible_dataset", "工作树未登记到原仓库或目标仓库"))?;
            require(
                linked.components().count() == 1
                    && matches!(
                        linked.components().next(),
                        Some(std::path::Component::Normal(_))
                    )
                    && admin.join(linked).is_dir(),
                "Git 工作树登记缺失",
            )?;
            present.push(tree);
        }
        for trees in present.chunks(32) {
            let mut args = vec!["worktree", "repair", "--"];
            args.extend(trees.iter().map(|tree| tree.path.as_str()));
            self.output(&repo, &args)?;
            for tree in trees {
                self.verify_worktree(&repo, Path::new(&tree.path), &tree.branch)?;
            }
        }
        Ok(())
    }
    fn project(&self, project: &str) -> Result<PathBuf> {
        SqliteStore::project_path(&self.root, project)
    }
    fn repository(&self, project: &str) -> Result<PathBuf> {
        Self::repository_in(&self.project(project)?)
    }
    fn repository_in(project_root: &Path) -> Result<PathBuf> {
        let path = project_root.join("repository");
        reject_symlink(&path)?;
        let canonical = fs::canonicalize(&path).map_err(storage)?;
        require(canonical == path, "仓库路径重定向")?;
        Ok(path)
    }
    fn git(&self, path: &Path, args: &[&str], input: Option<Vec<u8>>) -> Result<Output> {
        self.git_with_timeout(path, args, input, Duration::from_secs(30))
    }
    fn git_with_timeout(
        &self,
        path: &Path,
        args: &[&str],
        input: Option<Vec<u8>>,
        timeout: Duration,
    ) -> Result<Output> {
        self.git_with_credential(path, args, input, timeout, None)
    }

    fn git_with_credential(
        &self,
        path: &Path,
        args: &[&str],
        input: Option<Vec<u8>>,
        timeout: Duration,
        fixed: Option<(Option<&str>, &str)>,
    ) -> Result<Output> {
        let mut command = Command::new("git");
        let use_github_auth = if let Some((token, source)) = fixed {
            self.github
                .bind_checked_git_auth(&mut command, token, source)?;
            true
        } else if matches!(
            args.first(),
            Some(&("clone" | "fetch" | "ls-remote" | "push"))
        ) {
            self.github
                .apply_git_auth(&mut command)
                .map_err(|mut error| {
                    error.message = format!("git {} 启动前失败。{}", args[0], error.message);
                    error.with_context("git.credential_preflight", json!({"subcommand":args[0]}))
                })?
        } else {
            false
        };
        // Do not inherit user-configured hooks, filters, aliases, fsmonitor, shell transports, or ambient Git routing.
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        command
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0");
        command.args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgSign=false",
            // GitHub smart HTTP transfers can stall on HTTP/2 in some host networks.
            "-c",
            "http.version=HTTP/1.1",
            "-c",
            "user.name=DevDesk",
            "-c",
            "user.email=devdesk@localhost",
            "-c",
            "protocol.file.allow=never",
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "credential.helper=",
        ]);
        if use_github_auth {
            command.args([
                "-c",
                "credential.https://github.com.helper=!gh auth git-credential",
            ]);
        }
        command.arg("-C").arg(path).args(args);
        capture_command(command, timeout, input).map_err(|mut error| {
            error.message = format!(
                "Git {}：{}",
                args.first().copied().unwrap_or("操作"),
                error.message
            );
            error
        })
    }
    fn output(&self, path: &Path, args: &[&str]) -> Result<String> {
        self.output_with_timeout(path, args, Duration::from_secs(30))
    }
    fn output_with_timeout(&self, path: &Path, args: &[&str], timeout: Duration) -> Result<String> {
        let result = self.git_with_timeout(path, args, None, timeout)?;
        if result.code != 0 {
            return Err(err(
                "git_command_failed",
                format!(
                    "Git {} 失败（退出码 {}）；原资源已保留供核对",
                    args.first().copied().unwrap_or("操作"),
                    result.code
                ),
            ));
        }
        String::from_utf8(result.stdout)
            .map(|s| s.trim_end().into())
            .map_err(storage)
    }
    fn oid(&self, path: &Path, reference: &str) -> Result<String> {
        let rev = self.output(
            path,
            &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
        )?;
        require(valid_oid(&rev), "Git 提交身份无效")?;
        Ok(rev)
    }
    fn existing_ref(&self, path: &Path, reference: &str) -> Result<Option<String>> {
        let result = self.git(path, &["show-ref", "--verify", "--quiet", reference], None)?;
        if result.code == 1 {
            return Ok(None);
        }
        require(result.code == 0, "Git ref 核对失败")?;
        let value = self.oid(path, reference)?;
        Ok(Some(value))
    }
    fn operation(&self, project: &str, operation: &str, request: &Value) -> Result<PathBuf> {
        checked_uuid(operation)?;
        let path = self.project(project)?.join("execution/git-operations");
        fs::create_dir_all(&path).map_err(storage)?;
        reject_symlink(&path)?;
        let kind = request["kind"]
            .as_str()
            .ok_or_else(|| err("blocked", "Git 操作缺少用途"))?;
        require(
            !kind.is_empty()
                && kind.len() < 40
                && kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
            "Git 操作用途无效",
        )?;
        let data = serde_json::to_vec(request).map_err(storage)?;
        let path = path.join(format!("{kind}-{operation}.json"));
        reject_symlink(&path)?;
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                use std::io::Write;
                file.write_all(&data).map_err(storage)?;
                file.sync_all().map_err(storage)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                require(
                    fs::read(&path).map_err(storage)? == data,
                    "Git 操作 ID 被不同请求复用",
                )?;
            }
            Err(e) => return Err(storage(e)),
        }
        Ok(path)
    }
    pub fn clone_repository(
        &self,
        project: &str,
        repository: &str,
        mainline: &str,
        operation: &str,
    ) -> Result<RepositoryFacts> {
        require(
            valid_repository(repository),
            "仓库必须是明确的 GitHub owner/repo",
        )?;
        let parent = self.project(project)?;
        require(parent.is_dir(), "Project 数据目录不存在")?;
        self.output(&parent, &["check-ref-format", "--branch", mainline])?;
        let marker = self.operation(
            project,
            operation,
            &json!({"kind":"clone","repository":repository,"mainline":mainline}),
        )?;
        let path = parent.join("repository");
        reject_symlink(&path)?;
        if !path.try_exists().map_err(storage)? {
            let stopped = marker.with_file_name(format!("clone_stopped-{operation}.json"));
            reject_symlink(&stopped)?;
            match fs::remove_file(&stopped) {
                Ok(()) => (),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(error) => return Err(storage(error)),
            }
            let url = format!("https://github.com/{repository}.git");
            let result = self
                .git_with_timeout(
                    &parent,
                    &[
                        "clone",
                        "--bare",
                        "--no-recurse-submodules",
                        "--",
                        &url,
                        "repository",
                    ],
                    None,
                    CHECKOUT_TIME,
                )
                .and_then(|result| {
                    if result.code == 0 {
                        Ok(())
                    } else {
                        Err(err(
                            "git_clone_failed",
                            format!(
                                "Git clone 失败（退出码 {}），请检查 GitHub 连接后核对原操作",
                                result.code
                            ),
                        ))
                    }
                });
            if let Err(error) = result {
                if !path.try_exists().map_err(storage)? {
                    // The bounded adapter has reaped the Git process group.
                    self.operation(project, operation, &json!({"kind":"clone_stopped","repository":repository,"mainline":mainline}))?;
                    return Err(error.technical_not_applied());
                }
                return Err(error);
            }
        } else {
            // A killed clone can leave a valid bare repository with no requested branch.
            // Resume into the same owned repository after checking identity; never delete it.
            let path = self.repository(project)?;
            require(
                self.output(&path, &["rev-parse", "--is-bare-repository"])? == "true",
                "仓库接入只接受所属 bare 仓库",
            )?;
            require(
                self.output(&path, &["remote", "get-url", "origin"])?
                    == format!("https://github.com/{repository}.git"),
                "仓库 origin 与冻结 GitHub 身份不符",
            )?;
            let reference = format!("refs/heads/{mainline}");
            let existing = self.git(
                &path,
                &["show-ref", "--verify", "--quiet", &reference],
                None,
            )?;
            if existing.code == 1 {
                let refspec = format!("{reference}:{reference}");
                let fetched = self.git_with_timeout(
                    &path,
                    &[
                        "fetch",
                        "--no-tags",
                        "--no-recurse-submodules",
                        "origin",
                        &refspec,
                    ],
                    None,
                    CHECKOUT_TIME,
                )?;
                if String::from_utf8_lossy(&fetched.stderr).contains("couldn't find remote ref") {
                    return Err(missing_branch(repository, mainline));
                }
                require(
                    fetched.code == 0,
                    "未完成的仓库下载暂无法续传，请检查 GitHub 登录和网络后核对重试",
                )?;
            } else {
                require(existing.code == 0, "仓库分支状态无法核对，保留原目录")?;
            }
            if self
                .git(&path, &["rev-parse", "--verify", "HEAD"], None)?
                .code
                != 0
            {
                self.output(&path, &["symbolic-ref", "HEAD", &reference])?;
            }
        }
        self.inspect_unlocked(project, repository, mainline)
    }
    fn inspect_unlocked(
        &self,
        project: &str,
        repository: &str,
        mainline: &str,
    ) -> Result<RepositoryFacts> {
        let path = self.repository(project)?;
        let remote = self.output(&path, &["remote", "get-url", "origin"])?;
        require(
            remote == format!("https://github.com/{repository}.git"),
            "仓库 origin 与冻结 GitHub 身份不符",
        )?;
        let head = self
            .existing_ref(&path, &format!("refs/heads/{mainline}"))?
            .ok_or_else(|| missing_branch(repository, mainline))?;
        require(
            self.git(
                &path,
                &["cat-file", "-e", &format!("{head}:.gitmodules")],
                None,
            )?
            .code
                != 0,
            "首版不支持子模块项目",
        )?;
        let export = self
            .export_plan(&path, project, &head, &[], ExportBudget::default())?
            .report;
        Ok(RepositoryFacts {
            export,
            path: path.to_string_lossy().into(),
            repository: repository.into(),
            mainline: mainline.into(),
            head,
            object_format: self.output(&path, &["rev-parse", "--show-object-format"])?,
        })
    }
    pub fn inspect(
        &self,
        project: &str,
        repository: &str,
        mainline: &str,
    ) -> Result<RepositoryFacts> {
        self.inspect_unlocked(project, repository, mainline)
    }
    pub fn prepare_worktree(
        &self,
        project: &str,
        owner: &str,
        kind: &str,
        base: &str,
        operation: &str,
    ) -> Result<WorktreeReceipt> {
        self.prepare_named_worktree(
            project,
            owner,
            kind,
            base,
            &format!("devdesk/{kind}/{owner}"),
            operation,
        )
    }
    pub fn prepare_mainline(
        &self,
        project: &str,
        branch: &str,
        base: &str,
        operation: &str,
    ) -> Result<WorktreeReceipt> {
        self.prepare_named_worktree(project, project, "mainlines", base, branch, operation)
    }
    fn prepare_named_worktree(
        &self,
        project: &str,
        owner: &str,
        kind: &str,
        base: &str,
        branch: &str,
        operation: &str,
    ) -> Result<WorktreeReceipt> {
        checked_uuid(owner)?;
        require(
            ["features", "tasks", "candidates", "mainlines"].contains(&kind),
            "未知 worktree 归属",
        )?;
        require(valid_oid(base), "worktree 基线必须是固定 commit")?;
        let repo = self.repository(project)?;
        require(self.oid(&repo, base)? == base, "基线对象无效")?;
        require(
            !branch.starts_with('-')
                && self.output(&repo, &["check-ref-format", "--branch", branch])? == branch,
            "工作副本分支无效",
        )?;
        let branch = branch.to_string();
        let parent = self
            .project(project)?
            .join("execution/worktrees")
            .join(kind);
        fs::create_dir_all(&parent).map_err(storage)?;
        reject_symlink(&parent)?;
        let path = parent.join(owner);
        reject_symlink(&path)?;
        let receipt = WorktreeReceipt {
            project: project.into(),
            owner: owner.into(),
            branch: branch.clone(),
            path: path.to_string_lossy().into(),
            base: base.into(),
            operation: operation.into(),
        };
        self.operation(
            project,
            operation,
            &json!({"kind":"worktree","spec":receipt}),
        )?;
        self.discard_half_made_worktree(&repo, &path)?;
        if !path.exists() {
            let refname = format!("refs/heads/{branch}");
            match self.existing_ref(&repo, &refname)? {
                Some(head) => require(head == base, "已有分支与新建基线不符")?,
                None => {
                    self.output(
                        &repo,
                        &["update-ref", &refname, base, &"0".repeat(base.len())],
                    )?;
                }
            }
            self.output_with_timeout(
                &repo,
                &[
                    "worktree",
                    "add",
                    "--",
                    receipt.path.as_str(),
                    branch.as_str(),
                ],
                CHECKOUT_TIME,
            )?;
        }
        self.verify_worktree(&repo, &path, &branch)?;
        Ok(receipt)
    }
    /// Git locks a working copy while it makes it and writes its index last. With the lock and
    /// no index its creation was cut off: nobody has worked there, and it is made anew.
    fn half_made_worktree(path: &Path) -> Result<bool> {
        let link = path.join(".git");
        reject_symlink(&link)?;
        if !link.is_file() {
            return Ok(false);
        }
        let text = fs::read_to_string(&link).map_err(storage)?;
        Ok(text
            .strip_prefix("gitdir:")
            .map(|state| Path::new(state.trim()))
            .is_some_and(|state| state.join("locked").is_file() && !state.join("index").exists()))
    }
    fn discard_half_made_worktree(&self, repo: &Path, path: &Path) -> Result<()> {
        if Self::half_made_worktree(path)? {
            self.output_with_timeout(
                repo,
                &[
                    "worktree",
                    "remove",
                    "--force",
                    "--force",
                    "--",
                    &path.to_string_lossy(),
                ],
                CHECKOUT_TIME,
            )?;
        }
        Ok(())
    }
    fn verify_worktree(&self, repo: &Path, worktree: &Path, branch: &str) -> Result<()> {
        if !worktree.exists() {
            self.restore_archived_worktree(repo, worktree, branch)?;
        }
        let canonical = fs::canonicalize(worktree).map_err(storage)?;
        require(
            repo.parent()
                .is_some_and(|project| canonical.starts_with(project))
                && canonical == worktree,
            "worktree 路径无效",
        )?;
        require(
            self.output(worktree, &["symbolic-ref", "--quiet", "HEAD"])?
                == format!("refs/heads/{branch}"),
            "worktree 分支归属不符",
        )?;
        let common = self.output(
            worktree,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let common_dir = fs::canonicalize(common).map_err(storage)?;
        require(
            common_dir
                == fs::canonicalize(self.output(
                    repo,
                    &["rev-parse", "--path-format=absolute", "--git-common-dir"],
                )?)
                .map_err(storage)?,
            "worktree 指向其他仓库",
        )?;
        Self::ensure_os_metadata_excluded(&common_dir);
        Ok(())
    }
    fn restore_archived_worktree(&self, repo: &Path, worktree: &Path, branch: &str) -> Result<()> {
        let project = repo
            .parent()
            .ok_or_else(|| err("storage", "项目仓库没有根目录"))?;
        self.check_worktree_location(project, worktree)?;
        let db = rusqlite::Connection::open_with_flags(
            project.join("project.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(storage)?;
        let registered = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM extension_resources WHERE extension_id=?3 AND resource_type=?4
                 AND unique_key=?1 AND json_extract(data,'$.branch')=?2)
               AND EXISTS(SELECT 1 FROM sqlite_schema WHERE name='feature_archives')",
                rusqlite::params![worktree.to_string_lossy(), branch, devdesk_engineering::STORAGE_EXTENSION, devdesk_engineering::WORKSPACE_RESOURCE],
                |r| r.get(0),
            )
            .map_err(storage)?;
        require(registered, "缺失的工作树没有归档后的项目登记")?;
        let revision = self.oid(repo, &format!("refs/heads/{branch}"))?;
        require(valid_oid(&revision), "归档工作树分支缺少精确提交")?;
        let parent = worktree
            .parent()
            .ok_or_else(|| err("storage", "工作树缺少父目录"))?;
        fs::create_dir_all(parent).map_err(storage)?;
        let add = self.output_with_timeout(
            repo,
            &["worktree", "add", "--", &worktree.to_string_lossy(), branch],
            CHECKOUT_TIME,
        );
        if !worktree.is_dir() {
            add?;
        }
        Ok(())
    }

    fn check_worktree_location(&self, project: &Path, worktree: &Path) -> Result<()> {
        let base = project.join("execution/worktrees");
        let relative = worktree.strip_prefix(&base).map_err(storage)?;
        let mut parts = relative.components();
        let kind = parts.next().and_then(|p| match p {
            std::path::Component::Normal(p) => p.to_str(),
            _ => None,
        });
        let owner = parts.next().and_then(|p| match p {
            std::path::Component::Normal(p) => p.to_str(),
            _ => None,
        });
        require(
            kind.is_some_and(|kind| {
                ["features", "tasks", "candidates", "mainlines"].contains(&kind)
            }) && owner.is_some()
                && parts.next().is_none(),
            "归档工作树路径越界",
        )?;
        checked_uuid(owner.unwrap_or_default())?;
        for path in [
            project.join("execution"),
            base,
            worktree.parent().unwrap().to_owned(),
            worktree.to_owned(),
        ] {
            reject_symlink(&path)?;
        }
        Ok(())
    }

    pub fn retire_archived_worktrees(&self, project_id: &str) -> Result<usize> {
        self.retire_worktrees(&self.project(project_id)?, false)
    }

    pub fn retire_feature_worktrees(&self, project_id: &str) -> Result<usize> {
        self.retire_feature_worktrees_in(&self.project(project_id)?)
    }

    pub(crate) fn retire_feature_worktrees_in(&self, project_root: &Path) -> Result<usize> {
        self.retire_worktrees(project_root, true)
    }

    fn retire_worktrees(&self, project: &Path, only_archived: bool) -> Result<usize> {
        reject_symlink(project)?;
        for name in [
            "project.sqlite3",
            "project.sqlite3-wal",
            "project.sqlite3-shm",
        ] {
            reject_symlink(&project.join(name))?;
        }
        let mut db = rusqlite::Connection::open_with_flags(
            project.join("project.sqlite3"),
            if only_archived {
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            } else {
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            },
        )
        .map_err(storage)?;
        if only_archived
            && !db
                .prepare("SELECT 1 FROM sqlite_schema WHERE name='feature_cuts'")
                .map_err(storage)?
                .exists([])
                .map_err(storage)?
        {
            return Ok(0);
        }
        // A mainline checkout is shared by the project. Protect the idle check
        // and local removal from a new durable repository or execution intent.
        db.busy_timeout(Duration::ZERO).map_err(storage)?;
        let behavior = if only_archived {
            rusqlite::TransactionBehavior::Immediate
        } else {
            rusqlite::TransactionBehavior::Deferred
        };
        let tx = match db.transaction_with_behavior(behavior) {
            Ok(tx) => tx,
            Err(rusqlite::Error::SqliteFailure(error, _))
                if only_archived
                    && matches!(
                        error.code,
                        rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                    ) =>
            {
                return Ok(0);
            }
            Err(error) => return Err(storage(error)),
        };
        // Do not start Git's non-atomic directory removal while the host still
        // has protected session mounts or other pending archive cleanup. Keep
        // this check in the same transaction as the workspace selection.
        if only_archived
            && tx.prepare("SELECT 1 FROM sqlite_schema WHERE type='table' AND name='feature_archive_cleanup'")
                .map_err(storage)?.exists([]).map_err(storage)?
            && tx.prepare("SELECT 1 FROM feature_archive_cleanup JOIN feature_cuts USING(feature_id) LIMIT 1")
                .map_err(storage)?.exists([]).map_err(storage)?
        {
            return Ok(0);
        }
        let idle = only_archived && devdesk_adapters::project_storage_idle(&tx)?;
        let extension = devdesk_engineering::STORAGE_EXTENSION;
        let resource = devdesk_engineering::WORKSPACE_RESOURCE;
        let (sql, args): (&str, &[&dyn rusqlite::ToSql]) = if only_archived {
            (
            "SELECT w.unique_key,json_extract(w.data,'$.branch') FROM extension_resources w
             WHERE w.extension_id=?2 AND w.resource_type=?3 AND ((w.slot_kind='mainline' AND w.owner_id=w.project_id AND ?1
                       AND EXISTS(SELECT 1 FROM feature_cuts))
                 OR EXISTS(SELECT 1 FROM feature_pack_members m JOIN feature_cuts c USING(feature_id)
                      WHERE m.kind='owner' AND m.identity=w.owner_id))
               AND NOT EXISTS(SELECT 1 FROM governance_records g WHERE g.type='workflow_instance'
                AND json_extract(g.data,'$.owner_id')=w.owner_id
                AND json_extract(g.data,'$.status') NOT IN ('completed','failed','cancelled'))
               AND NOT EXISTS(SELECT 1 FROM extension_operations o WHERE o.id=w.operation_id AND o.extension_id=w.extension_id
                  AND o.project_id=w.project_id AND (o.blocking OR o.review_required))
             ORDER BY w.unique_key", &[&idle,&extension,&resource])
        } else {
            (
                "SELECT unique_key,json_extract(data,'$.branch') FROM extension_resources WHERE extension_id=?1 AND resource_type=?2 ORDER BY unique_key",
                &[&extension, &resource],
            )
        };
        let rows = {
            let mut query = tx.prepare(sql).map_err(storage)?;
            query
                .query_map(args, |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?
        };
        let mut retiring = Vec::new();
        let repo = Self::repository_in(project)?;
        for (path, branch) in rows {
            let path = PathBuf::from(path);
            self.check_worktree_location(project, &path)?;
            if !path.is_dir() {
                continue;
            }
            self.verify_worktree(&repo, &path, &branch)?;
            let clean = self
                .output(&path, &["status", "--porcelain", "--untracked-files=all"])?
                .is_empty();
            let recoverable = self.existing_ref(&repo, &format!("refs/heads/{branch}"))?
                == Some(self.oid(&path, "HEAD")?);
            if only_archived && (!clean || !recoverable) {
                continue;
            }
            require(clean, "工作树有未保存的改动")?;
            require(recoverable, "工作树没有可恢复的本地分支")?;
            retiring.push(path);
        }
        for path in &retiring {
            self.output(
                &repo,
                &["worktree", "remove", "--", &path.to_string_lossy()],
            )?;
        }
        tx.commit().map_err(storage)?;
        let root = project.join("execution/worktrees");
        reject_symlink(&project.join("execution"))?;
        reject_symlink(&root)?;
        for dir in ["features", "tasks", "candidates", "mainlines"]
            .map(|kind| root.join(kind))
            .into_iter()
            .chain([root, project.join("execution")])
        {
            reject_symlink(&dir)?;
            let finder = dir.join(".DS_Store");
            if finder.is_file() && !finder.is_symlink() {
                let _ = fs::remove_file(finder);
            }
            let _ = fs::remove_dir(dir);
        }
        Ok(retiring.len())
    }

    fn ensure_os_metadata_excluded(common_dir: &Path) {
        let info = common_dir.join("info");
        if fs::create_dir_all(&info).is_err() {
            return;
        }
        let exclude = info.join("exclude");
        let existing = fs::read_to_string(&exclude).unwrap_or_default();
        let mut additions = String::new();
        for pattern in [".DS_Store", "._*"] {
            if !existing.lines().any(|line| line.trim() == pattern) {
                additions.push_str(pattern);
                additions.push('\n');
            }
        }
        if !additions.is_empty() {
            let mut next = existing;
            if !next.is_empty() && !next.ends_with('\n') {
                next.push('\n');
            }
            next.push_str(&additions);
            let _ = fs::write(&exclude, next);
        }
    }
    fn context(&self, c: &RepositoryContext) -> Result<PathBuf> {
        require(
            c.origin == Origin::External,
            "CliGit 拒绝模拟 RepositoryContext",
        )?;
        let path = self.repository(&c.project)?;
        require(
            c.workspace.path == path.to_string_lossy(),
            "冻结仓库路径不符",
        )?;
        Ok(path)
    }
    pub fn snapshot_worktree(
        &self,
        c: &RepositoryContext,
        expected: &str,
        operation: &str,
    ) -> Result<String> {
        self.snapshot_worktree_scoped(c, expected, operation, &[".".into()], &[])
    }
    pub fn snapshot_worktree_scoped(
        &self,
        c: &RepositoryContext,
        expected: &str,
        operation: &str,
        allowed_paths: &[String],
        protected_paths: &[String],
    ) -> Result<String> {
        self.seal_worktree(c, expected, operation, allowed_paths, protected_paths, None)
    }
    fn seal_worktree(
        &self,
        c: &RepositoryContext,
        expected: &str,
        operation: &str,
        allowed_paths: &[String],
        protected_paths: &[String],
        resolution: Option<&DeliveryConflictResolution>,
    ) -> Result<String> {
        let repo = self.context(c)?;
        let path = PathBuf::from(&c.source.worktree);
        self.verify_worktree(&repo, &path, &c.source.branch)?;
        require(valid_oid(expected), "必须冻结预期源版本")?;
        let reference = format!("refs/devdesk/snapshots/{operation}");
        self.ensure_runtime_excludes(&repo)?;
        let mut intent = json!({"kind":"snapshot","context":c,"expected":expected,"allowed_paths":allowed_paths,"protected_paths":protected_paths});
        if let Some(resolution) = resolution {
            intent["conflict_resolution"] = json!(resolution);
        }
        self.operation(&c.project, operation, &intent)?;
        if let Some(commit) = self.existing_ref(&repo, &reference)? {
            return Ok(commit);
        }
        require(self.oid(&path, "HEAD")? == expected, "源分支已改变")?;
        // Stage only changed members of the frozen selection, including new
        // files and deletions. Keep pre-staged paths subject to the checks below.
        require(!allowed_paths.is_empty(), "提交范围不能为空")?;
        let mut args = vec![
            "--literal-pathspecs",
            "ls-files",
            "--modified",
            "--deleted",
            "--others",
            "--exclude-standard",
            "--deduplicate",
            "-z",
            "--",
        ];
        args.extend(allowed_paths.iter().map(String::as_str));
        let files = self.git(&path, &args, None)?;
        require(files.code == 0, "无法读取提交候选清单")?;
        if !files.stdout.is_empty() {
            let add = self.git(
                &path,
                &[
                    "--literal-pathspecs",
                    "add",
                    "--all",
                    "--pathspec-from-file=-",
                    "--pathspec-file-nul",
                ],
                Some(files.stdout),
            )?;
            require(add.code == 0, "无法暂存选定的变更")?;
        }
        let changed = self.git(
            &path,
            &[
                "diff-index",
                "--cached",
                "--name-only",
                "-z",
                expected,
                "--",
            ],
            None,
        )?;
        require(changed.code == 0, "修改文件清单不可核对")?;
        for name in changed.stdout.split(|b| *b == 0).filter(|v| !v.is_empty()) {
            let name = std::str::from_utf8(name).map_err(storage)?;
            require(
                !protected_paths
                    .iter()
                    .any(|p| name == p || name.starts_with(&format!("{p}/"))),
                "实现改动了冻结测试，需由测试角色另建修订和 Red 基线",
            )?;
            require(
                allowed_paths
                    .iter()
                    .any(|p| p == "." || name == p || name.starts_with(&format!("{p}/"))),
                "变更超出冻结写范围，保留现场供核对",
            )?;
        }
        let staged = self.output(&path, &["write-tree"])?;
        let tree = if let Some(resolution) = resolution {
            require(
                c.source.owner != c.target.owner
                    && DeliveryBranch::is(&c.source.branch, WorkspaceSlotKind::Child)
                    && DeliveryBranch::is(&c.target.branch, WorkspaceSlotKind::Primary)
                    && resolution.source_revision == expected
                    && resolution.paths.iter().all(|name| {
                        allowed_paths
                            .iter()
                            .any(|p| p == "." || name == p || name.starts_with(&format!("{p}/")))
                            && !protected_paths
                                .iter()
                                .any(|p| name == p || name.starts_with(&format!("{p}/")))
                    }),
                "冲突封存超出冻结返工范围",
            )?;
            self.resolved_checkpoint_tree(&repo, &staged, resolution)?
        } else {
            staged.clone()
        };
        let message = format!("DevDesk task snapshot {operation}");
        let first_parent = resolution
            .filter(|r| r.rebase)
            .map_or(expected, |r| r.target_revision.as_str());
        let mut args = vec!["commit-tree", tree.as_str(), "-p", first_parent];
        if let Some(resolution) = resolution.filter(|r| !r.rebase) {
            args.extend(["-p", resolution.target_revision.as_str()]);
        }
        args.extend(["-m", message.as_str()]);
        let commit = self.output(&repo, &args)?;
        require(valid_oid(&commit), "代码快照提交无效")?;
        if tree != staged {
            // The index still contains the reviewed Agent repair. Carry across
            // the target-only changes without overwriting unstaged content.
            self.output(&path, &["read-tree", "-m", "-u", &staged, &tree])?;
        }
        let transaction = format!(
            "start\nupdate refs/heads/{} {commit} {expected}\ncreate {reference} {commit}\nprepare\ncommit\n",
            c.source.branch
        );
        let out = self.git(
            &repo,
            &["update-ref", "--stdin"],
            Some(transaction.into_bytes()),
        )?;
        require(out.code == 0, "源分支推进未知，需核对快照 ref")?;
        Ok(commit)
    }
    pub fn commit_parents(&self, c: &RepositoryContext, revision: &str) -> Result<Vec<String>> {
        let repo = self.context(c)?;
        require(valid_oid(revision), "提交父节点查询必须使用固定对象")?;
        let output = self.output(&repo, &["rev-list", "--parents", "-n", "1", revision, "--"])?;
        let mut objects = output.split_whitespace();
        require(objects.next() == Some(revision), "Git 提交父节点回执不匹配")?;
        let parents = objects.map(str::to_owned).collect::<Vec<_>>();
        require(
            parents.iter().all(|oid| valid_oid(oid)),
            "Git 父节点对象无效",
        )?;
        Ok(parents)
    }
    pub(crate) fn prepare_rebase_bundle(
        &self,
        context: &RepositoryContext,
        input: &DeliveryRebaseInput,
        destination: &Path,
    ) -> Result<()> {
        let repo = self.context(context)?;
        require(
            self.merge_base(context, &input.source_revision, &input.target_revision)?
                == input.common_ancestor,
            "隔离 rebase 的共同祖先与冻结记录不符",
        )?;
        let parent = destination
            .parent()
            .ok_or_else(|| err("invalid_path", "rebase 材料目录缺失"))?;
        reject_symlink(destination)?;
        let temp = tempfile::tempdir_in(parent).map_err(storage)?;
        self.output(temp.path(), &["init", "--bare"])?;
        let source = format!("{}:refs/heads/source", input.source_revision);
        let target = format!("{}:refs/heads/target", input.target_revision);
        let path = repo
            .to_str()
            .ok_or_else(|| err("invalid_path", "仓库路径无法用于隔离读取"))?;
        self.output(
            temp.path(),
            &[
                "-c",
                "protocol.file.allow=always",
                "fetch",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                path,
                &source,
                &target,
            ],
        )?;
        self.output(
            temp.path(),
            &[
                "bundle",
                "create",
                "frozen.bundle",
                "refs/heads/source",
                "refs/heads/target",
            ],
        )?;
        let bundle = temp.path().join("frozen.bundle");
        fs::rename(bundle, destination).map_err(storage)?;
        Ok(())
    }
    /// A repository of its own holding only the commits from the baseline of a task to
    /// `revision`, without the remotes, configuration and hooks of the managed one.
    pub(crate) fn export_history(
        &self,
        context: &RepositoryContext,
        revision: &str,
        destination: &Path,
    ) -> Result<()> {
        let repo = self.context(context)?;
        let target = self.oid(&repo, &format!("refs/heads/{}", context.target.branch))?;
        let baseline = self.merge_base(context, revision, &target)?;
        let range = format!("{baseline}..{revision}");
        let own: u32 = self
            .output(&repo, &["rev-list", "--count", &range])?
            .parse()
            .map_err(storage)?;
        reject_symlink(destination)?;
        if destination.try_exists().map_err(storage)? {
            fs::remove_dir_all(destination).map_err(storage)?;
        }
        fs::create_dir_all(destination).map_err(storage)?;
        self.output(destination, &["init", "--bare", "--template="])?;
        // A depth applies only to a URL. Git reads a plain local path as a whole.
        let source = format!("file://{}", repo.display());
        let depth = format!("--depth={}", own + 1);
        let head = format!("{revision}:refs/heads/workspace");
        let first = format!("{baseline}:refs/heads/baseline");
        self.output_with_timeout(
            destination,
            &[
                "-c",
                "protocol.file.allow=always",
                "fetch",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                &depth,
                &source,
                &head,
                &first,
            ],
            Duration::from_secs(120),
        )?;
        self.output(
            destination,
            &["symbolic-ref", "HEAD", "refs/heads/workspace"],
        )?;
        self.output(destination, &["read-tree", "HEAD"])?;
        self.output(destination, &["config", "core.bare", "false"])?;
        Ok(())
    }
    pub fn validate_view(&self, c: &RepositoryContext, revision: &str) -> Result<()> {
        self.validate_working_view(c, revision, true)
    }
    fn validate_working_view(
        &self,
        c: &RepositoryContext,
        revision: &str,
        continuation: bool,
    ) -> Result<()> {
        let repo = self.context(c)?;
        let path = Path::new(&c.source.worktree);
        self.verify_worktree(&repo, path, &c.source.branch)?;
        let recovery = |message| {
            let mut error = err("workspace_recovery_required", message);
            error.execution_failure = Some(ExecutionFailureDisposition {
                kind: ExecutionFailureKind::Business,
                effect: ExecutionFailureEffect::NotApplied,
            });
            error
        };
        if self.oid(path, "HEAD")? != revision {
            return Err(recovery(
                "执行 worktree 偏离冻结版本，需保留现场并核对代码来源后再派发",
            ));
        }
        if !self
            .output(path, &["status", "--porcelain", "--untracked-files=normal"])?
            .is_empty()
        {
            if continuation {
                match self.native_workspace_continuation(c, revision) {
                    Ok(true) => return Ok(()),
                    Ok(false) => {}
                    Err(error) => {
                        return Err(recovery("未封存现场与原执行检查点无法核对，保留现场")
                            .with_context("workspace continuation", json!({"cause":error})));
                    }
                }
            }
            return Err(recovery(
                "执行 worktree 存在未封存修改，需保留现场并核对来源、封存或恢复后再派发",
            ));
        }
        Ok(())
    }
    fn target_clean(&self, c: &RepositoryContext, expected: &str) -> Result<()> {
        let repo = self.context(c)?;
        let path = PathBuf::from(&c.target.worktree);
        self.verify_worktree(&repo, &path, &c.target.branch)?;
        require(
            self.output(
                &path,
                &["status", "--porcelain", "--untracked-files=normal"],
            )?
            .is_empty(),
            "目标 worktree 存在未提交修改，不能推进",
        )?;
        require(self.oid(&path, "HEAD")? == expected, "目标已变化")
    }
    fn sync_target(&self, c: &RepositoryContext, expected: &str, candidate: &str) -> Result<()> {
        let repo = self.context(c)?;
        let path = PathBuf::from(&c.target.worktree);
        self.verify_worktree(&repo, &path, &c.target.branch)?;
        require(
            self.oid(&path, "HEAD")? == candidate,
            "目标在 CAS 后被其他写者推进，保留核对状态",
        )?;
        require(
            self.worktree_matches_index(&path)?,
            "目标文件存在未暂存修改，不能同步",
        )?;
        let index = self.output(&path, &["write-tree"])?;
        let old_tree = self.output(&repo, &["rev-parse", &format!("{expected}^{{tree}}")])?;
        let new_tree = self.output(&repo, &["rev-parse", &format!("{candidate}^{{tree}}")])?;
        require(
            index == old_tree || index == new_tree,
            "目标 index 非冻结基线或候选，需人工核对",
        )?;
        if index != new_tree {
            self.output(&path, &["read-tree", "-u", "-m", expected, candidate])?;
        }
        require(
            self.output(
                &path,
                &["status", "--porcelain", "--untracked-files=normal"],
            )?
            .is_empty(),
            "目标 worktree 尚未同步至候选",
        )
    }
    fn worktree_matches_index(&self, path: &Path) -> Result<bool> {
        // Stale stat data alone can make diff-files reject an unchanged worktree.
        Ok(self
            .git(
                path,
                &["diff", "--no-ext-diff", "--no-textconv", "--quiet", "--"],
                None,
            )?
            .code
            == 0)
    }
    fn remote_head_with_timeout(
        &self,
        repo: &Path,
        branch: &str,
        timeout: Duration,
    ) -> Result<Option<String>> {
        let reference = format!("refs/heads/{branch}");
        self.output(repo, &["check-ref-format", &reference])?;
        let output = self.output_with_timeout(
            repo,
            &["ls-remote", "--heads", "origin", &reference],
            timeout,
        )?;
        if output.is_empty() {
            return Ok(None);
        }
        let mut lines = output.lines();
        let line = lines.next().unwrap();
        require(lines.next().is_none(), "远端 ref 不唯一")?;
        let (oid, name) = line
            .split_once('\t')
            .ok_or_else(|| err("adapter_contract", "远端 ref 结构错误"))?;
        require(valid_oid(oid) && name == reference, "远端 ref 身份不符")?;
        Ok(Some(oid.into()))
    }
    /// Read-only: the remote head of `branch` and how `revision` relates to it. A head the
    /// local copy has not fetched is reported as `unknown_head` instead of being fetched here.
    pub fn published_head_contains(
        &self,
        project: &str,
        branch: &str,
        revision: &str,
    ) -> Result<(String, &'static str)> {
        let repo = self.repository(project)?;
        let head = self
            .remote_head_with_timeout(&repo, branch, Duration::from_secs(15))?
            .ok_or_else(|| err("blocked", format!("远端没有分支 {branch}")))?;
        if head == revision {
            return Ok((head, "identical"));
        }
        let known = self.git(
            &repo,
            &["cat-file", "-e", &format!("{head}^{{commit}}")],
            None,
        )?;
        if known.code != 0 {
            return Ok((head, "unknown_head"));
        }
        let ancestor = self.git(
            &repo,
            &["merge-base", "--is-ancestor", revision, &head],
            None,
        )?;
        require(
            matches!(ancestor.code, 0 | 1),
            "无法核对提交与远端主干头的祖先关系",
        )?;
        Ok((
            head,
            if ancestor.code == 0 {
                "ancestor"
            } else {
                "diverged"
            },
        ))
    }
    fn remote_head(
        &self,
        repo: &Path,
        context: &RepositoryContext,
        branch: &str,
    ) -> Result<Option<String>> {
        let timeout = Duration::from_secs(8);
        match self.remote_head_with_timeout(repo, branch, timeout) {
            Err(error)
                if matches!(
                    error.code.as_str(),
                    "needs_reconciliation" | "git_command_failed"
                ) =>
            {
                let origin = self.output(repo, &["remote", "get-url", "origin"])?;
                require(
                    origin == format!("https://github.com/{}.git", context.workspace.repository),
                    "仓库 origin 与冻结 GitHub 身份不符",
                )?;
                self.github
                    .exact_branch_head(&context.workspace.repository, branch)
                    .map_err(|mut fallback| {
                        fallback.message = format!(
                            "读取分支 {branch} 时 Git 和 GitHub API 均未取得回执。{}。{}",
                            error.message, fallback.message
                        );
                        fallback
                    })
            }
            result => result,
        }
    }
    fn publish_ref(
        &self,
        c: &RepositoryContext,
        branch: &str,
        revision: &str,
        expected: Option<&str>,
        operation: &str,
        stage: PublishStage,
    ) -> Result<RepositoryReceipt> {
        let repo = self.context(c)?;
        require(
            valid_oid(revision) && expected.is_none_or(valid_oid),
            "远端操作缺少固定 SHA",
        )?;
        let source = DeliveryBranch::parse(&c.source.branch);
        let candidate = DeliveryBranch::parse(branch).is_some_and(|b| {
            b.kind == WorkspaceSlotKind::Candidate
                && b.namespace == source.and_then(|s| s.namespace)
        });
        if let Some(source) = source
            && let Some(name) = source.namespace
        {
            require(
                name == c.workspace.mainline
                    && source.owner == c.source.owner
                    && source.permits(&c.target.branch)
                    && (c.target.owner == c.project
                        || DeliveryBranch::parse(&c.target.branch)
                            .is_some_and(|b| b.owner == c.target.owner)),
                "发布必须限制在原项目命名空间及冻结的上级工作",
            )?;
        }
        require(
            branch == c.target.branch
                || candidate
                || (stage == PublishStage::Source
                    && branch == c.source.branch
                    && c.source.owner != c.project),
            "发布分支不属于冻结上下文",
        )?;
        if candidate && stage != PublishStage::DeliveryProjection {
            let actual = self.remote_head(&repo, c, branch)?;
            if actual.as_deref() == Some(revision) {
                return Ok(RepositoryReceipt::PublishedRef {
                    revision: revision.into(),
                    branch: branch.into(),
                });
            }
            return Err(err(
                "legacy_candidate_publication",
                "不再创建或更新远端 candidates 分支；请以原开发分支重新发布 PR",
            )
            .technical_not_applied()
            .with_context(
                "retired remote candidate ref",
                json!({"branch":branch,"requested":revision,"actual":actual}),
            ));
        }
        if stage == PublishStage::DeliveryProjection {
            require(
                c.target.owner == c.project
                    && c.target.branch == c.workspace.mainline
                    && DeliveryBranch::is(&c.source.branch, WorkspaceSlotKind::Primary)
                    && candidate,
                "只有 Feature 正式交付可发布专用 candidates 分支",
            )?;
        }
        self.inspect_unlocked(&c.project, &c.workspace.repository, &c.workspace.mainline)?;
        if matches!(
            stage,
            PublishStage::Source
                | PublishStage::DeliveryBase
                | PublishStage::DeliveryCandidate
                | PublishStage::DeliveryProjection
        ) {
            require(
                match stage {
                    PublishStage::Source => branch == c.source.branch && branch != c.target.branch,
                    PublishStage::DeliveryBase => {
                        branch == c.target.branch && c.target.owner != c.project
                    }
                    PublishStage::DeliveryCandidate => candidate,
                    PublishStage::DeliveryProjection => c.target.owner == c.project && candidate,
                    _ => false,
                },
                "精简发布不能直接写入正式目标",
            )?;
        } else {
            let policy = self
                .github
                .diagnose(&c.workspace.repository, &c.target.branch)?;
            require(policy.compatible, "GitHub 规则不兼容，禁止推送")?;
        }
        self.operation(&c.project,operation,&json!({"kind":"publish_ref","context":c,"branch":branch,"revision":revision,"expected":expected,"stage":stage}))?;
        // Only the standalone source publication can conclude that the entire
        // operation performed no remote write when credential setup fails here.
        let before_source_push = |error: Error| {
            if stage == PublishStage::Source
                && error
                    .context
                    .iter()
                    .any(|context| context.operation == "git.credential_preflight")
            {
                error.technical_not_applied()
            } else {
                error
            }
        };
        let actual = if stage == PublishStage::Source {
            self.remote_head(&repo, c, branch)
                .map_err(|error| error.technical_not_applied())?
        } else {
            self.remote_head(&repo, c, branch)?
        };
        if actual.as_deref() != Some(revision) {
            if stage == PublishStage::Source && expected.is_none() {
                if let Some(actual) = &actual {
                    self.output(&repo, &["fetch", "--no-tags", "origin", actual])
                        .map_err(before_source_push)?;
                    require(
                        self.git(
                            &repo,
                            &["merge-base", "--is-ancestor", actual, revision],
                            None,
                        )?
                        .code
                            == 0,
                        "开发分支存在未知后继，禁止覆盖",
                    )?;
                }
                let refspec = format!("{revision}:refs/heads/{branch}");
                let pushed = self
                    .output(&repo, &["push", "--porcelain", "origin", &refspec])
                    .map_err(before_source_push);
                let observed = self.remote_head(&repo, c, branch);
                if !matches!(&observed, Ok(Some(actual)) if actual == revision) {
                    pushed?;
                    return Err(observed
                        .err()
                        .unwrap_or_else(|| err("needs_reconciliation", "源分支推送回执未确认")));
                }
                return Ok(RepositoryReceipt::PublishedRef {
                    revision: revision.into(),
                    branch: branch.into(),
                });
            }
            // A retry after a failure that happened between pushing the candidate branch and
            // opening the pull request meets its own earlier projection on the remote. The
            // branch name is stable for the delivery, so adopt that exact observed head as the
            // lease: same parent as the frozen projection and a DevDesk delivery commit. Any
            // other remote change is still refused.
            let adopted = match (stage, expected, actual.as_deref()) {
                (PublishStage::DeliveryProjection, None, Some(actual)) => {
                    self.output(&repo, &["fetch", "--no-tags", "origin", actual])?;
                    let parents = |commit: &str| -> Result<Option<String>> {
                        Ok(self
                            .output(&repo, &["rev-list", "--parents", "-n", "1", commit])?
                            .split_once(' ')
                            .map(|(_, parents)| parents.to_owned()))
                    };
                    let subject = self.output(&repo, &["log", "-1", "--format=%s", actual])?;
                    (subject.starts_with("DevDesk code delivery")
                        && parents(actual)? == parents(revision)?)
                    .then(|| actual.to_owned())
                }
                _ => None,
            };
            let expected = adopted.as_deref().or(expected);
            require(
                actual.as_deref() == expected,
                "远端目标已变化，精确 lease 拒绝覆盖",
            )?;
            if stage == PublishStage::RemoteAdvance {
                require(
                    expected.is_some()
                        && self.output(&repo, &["rev-list", "--parents", "-n", "1", revision])?
                            == format!("{revision} {}", expected.unwrap()),
                    "远端接纳只能新增冻结的单父候选",
                )?;
            }
            let reference = format!("refs/heads/{branch}");
            let lease = format!("--force-with-lease={reference}:{}", expected.unwrap_or(""));
            let refspec = format!("{revision}:{reference}");
            let publication = if stage == PublishStage::RemoteAdvance {
                Some(
                    self.github
                        .authorize_legacy_advance(&c.workspace.repository, branch)?,
                )
            } else {
                None
            };
            let pushed = self.git_with_credential(
                &repo,
                &["push", "--porcelain", &lease, "origin", &refspec],
                None,
                Duration::from_secs(30),
                publication
                    .as_ref()
                    .map(|(token, source)| (token.as_deref(), *source)),
            );
            // Re-read even when the subprocess lost/failed its acknowledgement.
            let observed = self.remote_head(&repo, c, branch);
            if !matches!(&observed, Ok(Some(actual)) if actual == revision) {
                let output = pushed?;
                let observed = observed?;
                let reason = if output.code == 0 {
                    "远端写入回执未确认"
                } else {
                    "精确 lease 推送未成功，需核对远端目标"
                };
                return Err(err("blocked", reason).with_context(
                    "git.push_exact_lease",
                    json!({"branch":branch,"revision":revision,"expected":expected,"observed":observed,"exit_code":output.code}),
                ));
            }
        }
        Ok(RepositoryReceipt::PublishedRef {
            revision: revision.into(),
            branch: branch.into(),
        })
    }
    fn refresh_mainline(
        &self,
        c: &RepositoryContext,
        expected: &str,
        revision: &str,
        operation: &str,
    ) -> Result<RepositoryReceipt> {
        let repo = self.context(c)?;
        require(
            valid_oid(expected)
                && valid_oid(revision)
                && c.target.owner == c.project
                && c.target.branch == c.workspace.mainline,
            "主干同步定位或 SHA 不符",
        )?;
        self.inspect_unlocked(&c.project, &c.workspace.repository, &c.workspace.mainline)?;
        let path = PathBuf::from(&c.target.worktree);
        require(
            path == self
                .project(&c.project)?
                .join("execution/worktrees/mainlines")
                .join(&c.project),
            "主干同步 worktree 越界",
        )?;
        self.verify_worktree(&repo, &path, &c.target.branch)?;
        require(
            self.output(&path, &["status", "--porcelain"])?.is_empty(),
            "主干工作区存在未提交修改",
        )?;
        self.operation(
            &c.project,
            operation,
            &json!({"kind":"refresh_mainline","context":c,"expected":expected,"revision":revision}),
        )?;
        let head = self.oid(&path, "HEAD")?;
        require(head == expected || head == revision, "主干在同步前已变化")?;
        if head != revision {
            require(
                self.remote_head(&repo, c, &c.target.branch)?.as_deref() == Some(revision),
                "远端主干已再次变化，请重新观察后同步",
            )?;
            self.output(&repo, &["fetch", "--no-tags", "origin", revision])?;
            require(
                self.oid(&repo, "FETCH_HEAD")? == revision,
                "抓取回执与冻结 SHA 不符",
            )?;
            self.output(&path, &["merge", "--ff-only", revision])?;
        }
        require(
            self.oid(&path, "HEAD")? == revision
                && self.output(&path, &["status", "--porcelain"])?.is_empty(),
            "主干快进回执未确认",
        )?;
        Ok(RepositoryReceipt::MainlineRefreshed {
            previous: expected.into(),
            revision: revision.into(),
        })
    }
    fn candidate_unlocked(
        &self,
        c: &RepositoryContext,
        source: &str,
        target: &str,
        operation: &str,
    ) -> Result<String> {
        let repo = self.context(c)?;
        require(
            valid_oid(source) && valid_oid(target),
            "候选必须使用固定源与目标对象",
        )?;
        self.operation(
            &c.project,
            operation,
            &json!({"kind":"candidate","context":c,"source":source,"target":target}),
        )?;
        let reference = format!("refs/devdesk/candidates/{operation}");
        if let Some(commit) = self.existing_ref(&repo, &reference)? {
            require(
                self.output(&repo, &["rev-list", "--parents", "-n", "1", &commit])?
                    == format!("{commit} {target}"),
                "候选父提交身份不符",
            )?;
            return Ok(commit);
        }
        let merge = self.git(&repo, &["merge-tree", "--write-tree", target, source], None)?;
        require(
            merge.code == 0,
            "候选重放存在冲突；保留源分支，需新建修复执行",
        )?;
        let tree = String::from_utf8(merge.stdout)
            .map_err(storage)?
            .lines()
            .next()
            .unwrap_or("")
            .to_owned();
        require(valid_oid(&tree), "候选 tree 无效")?;
        let commit = self.output(
            &repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                target,
                "-m",
                &format!("DevDesk candidate {operation}\n\nSource: {source}\nTarget: {target}"),
            ],
        )?;
        require(valid_oid(&commit), "候选 commit 无效")?;
        self.output(
            &repo,
            &["update-ref", &reference, &commit, &"0".repeat(commit.len())],
        )?;
        Ok(commit)
    }
}
impl CliGit {
    fn checkpoint_js_uses_modules(&self, repo: &Path, revision: &str, file: &str) -> Result<bool> {
        // Resolve Node's package scope from the frozen revision. An unsealed
        // manifest in the worktree must not change the fixture's module format.
        for directory in Path::new(file)
            .parent()
            .into_iter()
            .flat_map(Path::ancestors)
        {
            let manifest = directory.join("package.json");
            let selection = format!(":(literal){}", manifest.display());
            let listing = self.output(
                repo,
                &["ls-tree", "-z", "--full-tree", revision, "--", &selection],
            )?;
            if listing.is_empty() {
                continue;
            }
            let (entry, _) = listing
                .split_once('\t')
                .ok_or_else(|| err("storage", "Node 包描述文件的 Git 记录无效"))?;
            let oid = entry
                .strip_prefix("100644 blob ")
                .or_else(|| entry.strip_prefix("100755 blob "))
                .ok_or_else(|| {
                    err(
                        "blocked",
                        format!("{} 不是冻结的普通文件", manifest.display()),
                    )
                })?;
            let body = self.output(repo, &["cat-file", "blob", oid])?;
            let package: Value = serde_json::from_str(body.trim_start_matches('\u{feff}'))
                .map_err(|error| {
                    err(
                        "invalid_node_package",
                        format!("{}: {error}", manifest.display()),
                    )
                })?;
            return Ok(package["type"] == "module");
        }
        Ok(false)
    }

    fn perform_repository_operation(&self, op: &RepositoryOperation) -> Result<RepositoryReceipt> {
        let make = |r: WorktreeReceipt, kind: WorkspaceSlotKind| RepositoryWorktree {
            id: r.owner.clone(),
            project_id: op.project_id.clone(),
            owner_id: r.owner,
            kind,
            branch: r.branch,
            path: r.path,
            base: r.base,
            operation_id: op.id.clone(),
        };
        match &op.action {
            RepositoryAction::ProjectDelivery {
                context,
                projection,
            } => self
                .project_delivery(context, projection, &op.id)
                .map(|revision| RepositoryReceipt::Candidate { revision }),
            RepositoryAction::Checkpoint {
                context,
                expected,
                allowed_paths,
                protected_paths,
                interfaces,
                conflict_resolution,
            } => {
                let repo = self.context(context)?;
                let path = PathBuf::from(&context.source.worktree);
                self.verify_worktree(&repo, &path, &context.source.branch)?;
                self.operation(
                    &context.project,
                    &op.id,
                    &json!({"kind":"checkpoint","action":op.action}),
                )?;
                if let Some(revision) =
                    self.existing_ref(&repo, &format!("refs/devdesk/snapshots/{}", op.id))?
                {
                    return Ok(RepositoryReceipt::Snapshot { revision });
                }
                let head = self.oid(&path, "HEAD")?;
                if head != *expected {
                    return Err(checkpoint_source_moved(expected, &head));
                }
                let mut missing = Vec::new();
                for interface in interfaces {
                    interface.validate()?;
                    require(
                        allowed_paths.iter().any(|p| {
                            p == "."
                                || &interface.path == p
                                || interface.path.starts_with(&format!("{p}/"))
                        }) && !protected_paths.iter().any(|p| {
                            &interface.path == p || interface.path.starts_with(&format!("{p}/"))
                        }),
                        "接口基线超出授权范围",
                    )?;
                    let file = path.join(&interface.path);
                    reject_symlink(&file)?;
                    if !file.exists() {
                        let js_is_module = interface.path.ends_with(".js")
                            && self.checkpoint_js_uses_modules(&repo, expected, &interface.path)?;
                        missing.push((file, interface.source(js_is_module)?));
                    }
                }
                for (file, content) in missing {
                    let parent = file.parent().unwrap();
                    reject_symlink(parent)?;
                    fs::create_dir_all(parent).map_err(storage)?;
                    require(
                        parent.canonicalize().map_err(storage)?.starts_with(&path),
                        "接口路径越界",
                    )?;
                    use std::io::Write;
                    let mut file = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&file)
                        .map_err(storage)?;
                    file.write_all(content.as_bytes()).map_err(storage)?;
                    file.sync_all().map_err(storage)?;
                }
                if conflict_resolution.is_none()
                    && self
                        .output(
                            &path,
                            &["status", "--porcelain", "--untracked-files=normal"],
                        )?
                        .is_empty()
                {
                    self.output(
                        &repo,
                        &[
                            "update-ref",
                            &format!("refs/devdesk/snapshots/{}", op.id),
                            expected,
                            &"0".repeat(expected.len()),
                        ],
                    )?;
                    Ok(RepositoryReceipt::Snapshot {
                        revision: expected.clone(),
                    })
                } else {
                    self.seal_worktree(
                        context,
                        expected,
                        &op.id,
                        allowed_paths,
                        protected_paths,
                        conflict_resolution.as_ref(),
                    )
                    .map(|revision| RepositoryReceipt::Snapshot { revision })
                }
            }
            RepositoryAction::RefreshMainline {
                context,
                expected,
                revision,
            } => self.refresh_mainline(context, expected, revision, &op.id),
            RepositoryAction::Candidate {
                context,
                source,
                target,
                ..
            } => Ok(RepositoryReceipt::Candidate {
                revision: self.candidate(context, source, target, &op.id)?,
            }),
            RepositoryAction::PublishRef {
                context,
                branch,
                revision,
                expected,
                stage,
                ..
            } => self.publish_ref(
                context,
                branch,
                revision,
                expected.as_deref(),
                &op.id,
                *stage,
            ),
            RepositoryAction::PublishChange { .. } => {
                Err(err("unsupported", "PR API 属于独立 PullRequests 端口"))
            }
            RepositoryAction::Snapshot {
                run,
                context,
                expected,
                allowed_paths,
                protected_paths,
            } => {
                require(
                    run == &op.id && context.project == op.project_id,
                    "Git 封存操作归属不符",
                )?;
                Ok(RepositoryReceipt::Snapshot {
                    revision: self.snapshot_worktree_scoped(
                        context,
                        expected,
                        &op.id,
                        allowed_paths,
                        protected_paths,
                    )?,
                })
            }
            RepositoryAction::Connect {
                repository,
                mainline,
                ..
            } => {
                let policy = self.github.diagnose_connection(repository, mainline)?;
                require(
                    policy.compatible,
                    format!(
                        "GitHub 仓库暂不可接入：{}",
                        policy.blocked_reasons.join("；")
                    ),
                )?;
                let facts = self.clone_repository(&op.project_id, repository, mainline, &op.id)?;
                let phase = mainline_operation_id(uuid::Uuid::parse_str(&op.id).map_err(storage)?)
                    .to_string();
                let work = self.prepare_mainline(&op.project_id, mainline, &facts.head, &phase)?;
                Ok(RepositoryReceipt::Connected {
                    export: facts.export,
                    policy,
                    workspace: Workspace {
                        repository: facts.repository,
                        path: facts.path,
                        mainline: facts.mainline,
                    },
                    head: facts.head,
                    worktree: make(work, WorkspaceSlotKind::Mainline),
                })
            }
            RepositoryAction::CreateWorktree {
                owner,
                worktree_kind,
                base,
                branch,
            } => {
                let kind = match worktree_kind {
                    WorkspaceSlotKind::Primary => "features",
                    WorkspaceSlotKind::Child => "tasks",
                    WorkspaceSlotKind::Candidate => "candidates",
                    WorkspaceSlotKind::Mainline => {
                        return Err(err("blocked", "Mainline 必须在仓库登记时创建"));
                    }
                };
                let work = if let Some(branch) = branch {
                    self.prepare_named_worktree(&op.project_id, owner, kind, base, branch, &op.id)?
                } else {
                    self.prepare_worktree(&op.project_id, owner, kind, base, &op.id)?
                };
                Ok(RepositoryReceipt::WorkspaceSlot {
                    worktree: make(work, *worktree_kind),
                })
            }
        }
    }
    fn inspect_original_repository_operation(
        &self,
        op: &RepositoryOperation,
    ) -> Result<Option<RepositoryReceipt>> {
        checked_uuid(&op.id)?;
        let report = self
            .project(&op.project_id)?
            .join("execution/git-operations")
            .join(format!("repository_receipt-{}.json", op.id));
        reject_symlink(&report)?;
        let saved = if report.is_file() {
            let raw: Value =
                serde_json::from_slice(&fs::read(&report).map_err(storage)?).map_err(storage)?;
            require(
                raw["kind"] == "repository_receipt" && raw["action"] == json!(op.action),
                "原仓库物理回执改变了请求",
            )?;
            Some(
                serde_json::from_value::<RepositoryReceipt>(raw["receipt"].clone())
                    .map_err(storage)?,
            )
        } else {
            None
        };
        match &op.action {
            RepositoryAction::ProjectDelivery {
                context,
                projection,
            } => {
                let repo = self.context(context)?;
                let marker = self
                    .project(&op.project_id)?
                    .join("execution/git-operations")
                    .join(format!("delivery_projection-{}.json", op.id));
                reject_symlink(&marker)?;
                if !marker.is_file() {
                    return Ok(None);
                }
                let raw: Value =
                    serde_json::from_slice(&fs::read(marker).map_err(storage)?).map_err(storage)?;
                require(
                    raw == json!({"kind":"delivery_projection","context":context,"projection":projection}),
                    "原交付投影请求已变化",
                )?;
                let Some(revision) = self.existing_ref(
                    &repo,
                    &format!("refs/devdesk/delivery-projections/{}", op.id),
                )?
                else {
                    return Ok(None);
                };
                require(
                    self.commit_parents(context, &revision)?
                        == vec![projection.target_revision.clone()],
                    "交付投影父提交不符",
                )?;
                return Ok(Some(RepositoryReceipt::Candidate { revision }));
            }
            RepositoryAction::Checkpoint {
                context,
                expected,
                allowed_paths,
                protected_paths,
                interfaces,
                conflict_resolution,
            } => {
                let repo = self.context(context)?;
                if let Some(revision) =
                    self.existing_ref(&repo, &format!("refs/devdesk/snapshots/{}", op.id))?
                {
                    if let Some(resolution) = conflict_resolution {
                        let parents = if resolution.rebase {
                            vec![resolution.target_revision.clone()]
                        } else {
                            vec![expected.clone(), resolution.target_revision.clone()]
                        };
                        require(
                            self.commit_parents(context, &revision)? == parents,
                            "原冲突封存的源与目标版本不符",
                        )?;
                    }
                    self.validate_working_view(context, &revision, false)?;
                    return Ok(Some(RepositoryReceipt::Snapshot { revision }));
                }
                // A seal writes its ref and the branch in one transaction. Without the ref it
                // did not happen, and on a branch that moved on it no longer can.
                if saved.is_none() && conflict_resolution.is_none() && interfaces.is_empty() {
                    let path = Path::new(&context.source.worktree);
                    self.verify_worktree(&repo, path, &context.source.branch)?;
                    let head = self.oid(path, "HEAD")?;
                    if head != *expected {
                        return Err(checkpoint_source_moved(expected, &head));
                    }
                }
                if saved.is_some()
                    || conflict_resolution.is_some()
                    || !interfaces.is_empty()
                    || protected_paths.is_empty()
                {
                    return Ok(None);
                }
                require(op.project_id == context.project, "原封存核对项目不一致")?;
                let journal = self
                    .project(&op.project_id)?
                    .join("execution/git-operations");
                let checkpoint = journal.join(format!("checkpoint-{}.json", op.id));
                let snapshot = journal.join(format!("snapshot-{}.json", op.id));
                reject_symlink(&checkpoint)?;
                reject_symlink(&snapshot)?;
                if !checkpoint.is_file() || !snapshot.is_file() {
                    return Ok(None);
                }
                let checkpoint: Value =
                    serde_json::from_slice(&fs::read(checkpoint).map_err(storage)?)
                        .map_err(storage)?;
                let snapshot: Value = serde_json::from_slice(&fs::read(snapshot).map_err(storage)?)
                    .map_err(storage)?;
                require(
                    checkpoint == json!({"kind":"checkpoint","action":op.action})
                        && snapshot
                            == json!({"kind":"snapshot","context":context,"expected":expected,"allowed_paths":allowed_paths,"protected_paths":protected_paths}),
                    "原封存记录与核对请求不一致",
                )?;
                let path = Path::new(&context.source.worktree);
                self.verify_worktree(&repo, path, &context.source.branch)?;
                if self.oid(path, "HEAD")? == *expected
                    && self
                        .output(path, &["status", "--porcelain", "--untracked-files=normal"])?
                        .is_empty()
                {
                    return Err(err(
                        "checkpoint_not_applied",
                        "原封存没有回执或快照引用，工作区已恢复到原封存前的干净版本",
                    )
                    .technical_not_applied());
                }
                return Ok(None);
            }
            RepositoryAction::Connect {
                repository,
                mainline,
                ..
            } => {
                let Some(receipt @ RepositoryReceipt::Connected { .. }) = saved else {
                    return Ok(None);
                };
                let RepositoryReceipt::Connected {
                    export,
                    workspace,
                    head,
                    worktree,
                    policy,
                } = &receipt
                else {
                    unreachable!()
                };
                require(
                    export.matches_tree(&op.project_id, head)
                        && workspace.repository == *repository
                        && workspace.mainline == *mainline
                        && policy.compatible
                        && policy.head.as_ref() == Some(head)
                        && worktree.base == *head
                        && worktree.operation_id == op.id,
                    "原接入物理回执归属不符",
                )?;
                let repo = self.repository(&op.project_id)?;
                require(
                    workspace.path == repo.to_string_lossy(),
                    "原接入仓库路径不符",
                )?;
                let path = PathBuf::from(&worktree.path);
                if !path.is_dir() {
                    return Ok(None);
                }
                self.verify_worktree(&repo, &path, &worktree.branch)?;
                if self.oid(&path, "HEAD")? != *head
                    || !self
                        .output(
                            &path,
                            &["status", "--porcelain", "--untracked-files=normal"],
                        )?
                        .is_empty()
                {
                    return Ok(None);
                }
                return Ok(Some(receipt));
            }
            RepositoryAction::CreateWorktree {
                owner,
                worktree_kind,
                base,
                branch,
            } => {
                let kind = match worktree_kind {
                    WorkspaceSlotKind::Primary => "features",
                    WorkspaceSlotKind::Child => "tasks",
                    WorkspaceSlotKind::Candidate => "candidates",
                    WorkspaceSlotKind::Mainline => {
                        return Err(err("invalid_params", "Mainline 只由接入创建"));
                    }
                };
                let branch = branch
                    .clone()
                    .unwrap_or_else(|| format!("devdesk/{kind}/{owner}"));
                let path = self
                    .project(&op.project_id)?
                    .join("execution/worktrees")
                    .join(kind)
                    .join(owner);
                reject_symlink(&path)?;
                let request = WorktreeReceipt {
                    project: op.project_id.clone(),
                    owner: owner.clone(),
                    branch: branch.clone(),
                    path: path.to_string_lossy().into(),
                    base: base.clone(),
                    operation: op.id.clone(),
                };
                let marker = self
                    .project(&op.project_id)?
                    .join("execution/git-operations")
                    .join(format!("worktree-{}.json", op.id));
                reject_symlink(&marker)?;
                if !marker.is_file() || !path.is_dir() {
                    return Ok(None);
                }
                let raw: Value =
                    serde_json::from_slice(&fs::read(marker).map_err(storage)?).map_err(storage)?;
                require(
                    raw == json!({"kind":"worktree","spec":request}),
                    "原工作副本请求身份不符",
                )?;
                let repo = self.repository(&op.project_id)?;
                if Self::half_made_worktree(&path)? {
                    self.prepare_named_worktree(
                        &op.project_id,
                        owner,
                        kind,
                        base,
                        &branch,
                        &op.id,
                    )?;
                }
                self.verify_worktree(&repo, &path, &branch)?;
                if self.oid(&path, "HEAD")? != *base
                    || !self
                        .output(
                            &path,
                            &["status", "--porcelain", "--untracked-files=normal"],
                        )?
                        .is_empty()
                {
                    return Ok(None);
                }
                return Ok(Some(RepositoryReceipt::WorkspaceSlot {
                    worktree: RepositoryWorktree {
                        id: owner.clone(),
                        project_id: op.project_id.clone(),
                        owner_id: owner.clone(),
                        kind: *worktree_kind,
                        branch,
                        path: request.path,
                        base: base.clone(),
                        operation_id: op.id.clone(),
                    },
                }));
            }
            RepositoryAction::RefreshMainline {
                context,
                expected,
                revision,
            } => {
                let marker = self
                    .project(&op.project_id)?
                    .join("execution/git-operations")
                    .join(format!("refresh_mainline-{}.json", op.id));
                reject_symlink(&marker)?;
                if !marker.is_file() {
                    return Ok(None);
                }
                let raw: Value =
                    serde_json::from_slice(&fs::read(marker).map_err(storage)?).map_err(storage)?;
                require(
                    raw == json!({"kind":"refresh_mainline","context":context,"expected":expected,"revision":revision}),
                    "原主干刷新请求身份不符",
                )?;
                let repo = self.context(context)?;
                let path = PathBuf::from(&context.target.worktree);
                self.verify_worktree(&repo, &path, &context.target.branch)?;
                if self.oid(&path, "HEAD")? != *revision
                    || !self
                        .output(
                            &path,
                            &["status", "--porcelain", "--untracked-files=normal"],
                        )?
                        .is_empty()
                {
                    return Ok(None);
                }
                return Ok(Some(RepositoryReceipt::MainlineRefreshed {
                    previous: expected.clone(),
                    revision: revision.clone(),
                }));
            }
            _ => {}
        }
        let (context, kind, spec, reference) = match &op.action {
            RepositoryAction::Snapshot {
                run,
                context,
                expected,
                allowed_paths,
                protected_paths,
            } => {
                require(
                    run == &op.id && op.project_id == context.project,
                    "快照核对身份不符",
                )?;
                (
                    context,
                    "snapshot",
                    json!({"kind":"snapshot","context":context,"expected":expected,"allowed_paths":allowed_paths,"protected_paths":protected_paths}),
                    Some(format!("refs/devdesk/snapshots/{}", op.id)),
                )
            }
            RepositoryAction::Candidate {
                context,
                source,
                target,
                ..
            } => (
                context,
                "candidate",
                json!({"kind":"candidate","context":context,"source":source,"target":target}),
                Some(format!("refs/devdesk/candidates/{}", op.id)),
            ),
            RepositoryAction::PublishRef {
                context,
                branch,
                revision,
                expected,
                stage,
                ..
            } => (
                context,
                "publish_ref",
                json!({"kind":"publish_ref","context":context,"branch":branch,"revision":revision,"expected":expected,"stage":stage}),
                None,
            ),
            _ => return Err(err("unsupported", "此仓库操作尚无只读物理证明")),
        };
        let repo = self.context(context)?;
        let path = self
            .project(&op.project_id)?
            .join("execution/git-operations")
            .join(format!("{kind}-{}.json", op.id));
        reject_symlink(&path)?;
        if !path.is_file() {
            return Ok(None);
        }
        let original: Value =
            serde_json::from_slice(&fs::read(path).map_err(storage)?).map_err(storage)?;
        require(original == spec, "仓库核对改变了原始物理请求")?;
        match &op.action {
            RepositoryAction::Snapshot { .. } => {
                let Some(revision) = self.existing_ref(&repo, reference.as_deref().unwrap())?
                else {
                    return Ok(None);
                };
                let source = PathBuf::from(&context.source.worktree);
                self.verify_worktree(&repo, &source, &context.source.branch)?;
                if self.oid(&source, "HEAD")? != revision
                    || !self
                        .output(
                            &source,
                            &["status", "--porcelain", "--untracked-files=normal"],
                        )?
                        .is_empty()
                {
                    return Ok(None);
                }
                Ok(Some(RepositoryReceipt::Snapshot { revision }))
            }
            RepositoryAction::Candidate { target, .. } => {
                let Some(revision) = self.existing_ref(&repo, reference.as_deref().unwrap())?
                else {
                    return Ok(None);
                };
                require(
                    self.output(&repo, &["rev-list", "--parents", "-n", "1", &revision])?
                        == format!("{revision} {target}"),
                    "候选核对父提交不符",
                )?;
                Ok(Some(RepositoryReceipt::Candidate { revision }))
            }
            RepositoryAction::PublishRef {
                branch, revision, ..
            } => {
                let current = self.remote_head(&repo, context, branch)?;
                Ok(
                    (current.as_ref() == Some(revision)).then(|| RepositoryReceipt::PublishedRef {
                        revision: revision.clone(),
                        branch: branch.clone(),
                    }),
                )
            }
            _ => unreachable!(),
        }
    }
}
impl ports::Git for CliGit {
    fn discover_project_tests(
        &self,
        project: &str,
        mainline: &str,
    ) -> Result<VerificationDiscovery> {
        self.discover_tests(project, mainline)
    }
    fn registered_revision(
        &self,
        project: &str,
        mainline: &str,
    ) -> Result<Option<(String, String)>> {
        Ok(CliGit::registered_revision(self, project, mainline)?
            .map(|(repository, revision)| (repository.to_string_lossy().into_owned(), revision)))
    }
    fn observe_delivery_target(&self, c: &RepositoryContext) -> Result<Option<String>> {
        self.remote_head(&self.context(c)?, c, &c.target.branch)
    }
    fn delivery_sync_ready(
        &self,
        c: &RepositoryContext,
        expected: &str,
        revision: &str,
    ) -> Result<bool> {
        let repo = self.context(c)?;
        let path = PathBuf::from(&c.target.worktree);
        self.verify_worktree(&repo, &path, &c.target.branch)?;
        let actual = self.oid(&path, "HEAD")?;
        require(
            actual == expected || actual == revision,
            "本地目标存在未知后继，保留现场",
        )?;
        if self
            .output(
                &path,
                &["status", "--porcelain", "--untracked-files=normal"],
            )?
            .is_empty()
        {
            return Ok(true);
        }
        if actual == expected {
            return Ok(false);
        }
        if !self.worktree_matches_index(&path)?
            || !self
                .output(&path, &["ls-files", "--others", "--exclude-standard"])?
                .is_empty()
        {
            return Ok(false);
        }
        let index = self.output(&path, &["write-tree"])?;
        Ok(index
            == self.output(
                &repo,
                &["rev-parse", "--verify", &format!("{expected}^{{tree}}")],
            )?
            || index
                == self.output(
                    &repo,
                    &["rev-parse", "--verify", &format!("{revision}^{{tree}}")],
                )?)
    }
    fn fetch_delivery_commit(&self, c: &RepositoryContext, revision: &str) -> Result<()> {
        require(valid_oid(revision), "PR 候选必须为固定 SHA")?;
        let repo = self.context(c)?;
        let reference = format!("refs/devdesk/pr-candidates/{revision}");
        if let Some(saved) = self.existing_ref(&repo, &reference)? {
            return require(saved == revision, "本地 PR 候选引用不符");
        }
        self.output(&repo, &["fetch", "--no-tags", "origin", revision])?;
        require(
            self.oid(&repo, "FETCH_HEAD")? == revision,
            "PR 候选读取版本不符",
        )?;
        self.output(
            &repo,
            &[
                "update-ref",
                &reference,
                revision,
                &"0".repeat(revision.len()),
            ],
        )?;
        Ok(())
    }
    fn is_ancestor(&self, context: &RepositoryContext, base: &str, head: &str) -> Result<bool> {
        require(valid_oid(base) && valid_oid(head), "祖先查询需要确切 SHA")?;
        let result = self.git(
            &self.context(context)?,
            &["merge-base", "--is-ancestor", base, head],
            None,
        )?;
        require(matches!(result.code, 0 | 1), "无法核对冻结提交的祖先关系")?;
        Ok(result.code == 0)
    }
    fn merge_base(
        &self,
        context: &RepositoryContext,
        source: &str,
        target: &str,
    ) -> Result<String> {
        require(
            valid_oid(source) && valid_oid(target),
            "共同祖先查询需要确切 SHA",
        )?;
        let result = self.output(
            &self.context(context)?,
            &["merge-base", "--all", source, target],
        )?;
        require(valid_oid(&result), "没有唯一可核验的共同祖先")?;
        Ok(result)
    }
    fn release_trial(
        &self,
        c: &RepositoryContext,
        revision: &str,
        id: &str,
        fresh: bool,
    ) -> Result<()> {
        checked_uuid(id)?;
        let repo = self.context(c)?;
        let project = self.project(&c.project)?;
        let dir = project.join("execution/worktrees/candidates").join(id);
        self.check_worktree_location(&project, &dir)?;
        let branch = format!("devdesk-trials/{id}");
        let reference = format!("refs/heads/{branch}");
        let original = project
            .join("execution/git-operations")
            .join(format!("repository_receipt-{id}.json"));
        reject_symlink(&original)?;
        let raw: Value =
            serde_json::from_slice(&fs::read(&original).map_err(storage)?).map_err(storage)?;
        let receipt = &raw["receipt"]["worktree"];
        require(
            valid_oid(revision)
                && c.source.branch == branch
                && Path::new(&c.source.worktree) == dir
                && raw["kind"] == "repository_receipt"
                && raw["receipt"]["kind"] == "workspace_slot"
                && receipt["project_id"] == c.project
                && receipt["operation_id"] == id
                && receipt["owner_id"] == id
                && receipt["kind"] == "candidate"
                && receipt["branch"] == branch
                && receipt["path"] == c.source.worktree
                && json!(self.commit_parents(c, revision)?) == json!([receipt["base"]])
                && !self
                    .output(
                        &repo,
                        &[
                            "for-each-ref",
                            "--format=%(refname)",
                            "--points-at",
                            revision,
                            "refs/devdesk/snapshots/",
                        ],
                    )?
                    .is_empty(),
            "回收需要确切的试验副本与封存提交",
        )?;
        if fresh {
            self.verify_worktree(&repo, &dir, &branch)?;
            require(
                self.oid(&dir, "HEAD")? == revision
                    && self
                        .output(
                            &dir,
                            &[
                                "status",
                                "--porcelain",
                                "--untracked-files=all",
                                "--ignored",
                            ],
                        )?
                        .is_empty(),
                "试验副本已变化，保留现场供核对",
            )?;
            self.output(&repo, &["worktree", "remove", "--", &c.source.worktree])?;
            self.output(&repo, &["update-ref", "-d", &reference, revision])?;
        }
        require(
            !dir.exists() && self.existing_ref(&repo, &reference)?.is_none(),
            "原试验副本删除未获确认，不重新执行",
        )
    }
    fn verify_test_checkpoint(
        &self,
        context: &RepositoryContext,
        base: &str,
        revision: &str,
        files: &[String],
    ) -> Result<()> {
        let owner = &context.source.owner;
        let prefix = format!("tests/.devdesk/{owner}/");
        let delta = self.raw_files(&self.context(context)?, base, revision)?;
        require(
            uuid::Uuid::parse_str(owner).is_ok()
                && self.commit_parents(context, revision)? == [base]
                && files
                    .iter()
                    .all(|f| test_relative_path(f) && f.starts_with(&prefix))
                && !delta.is_empty()
                && delta.iter().all(|(path, metadata, _)| {
                    let mut parts = metadata.split_whitespace();
                    files.contains(path)
                        && matches!(parts.nth(1), Some("100644" | "100755"))
                        && matches!(parts.last(), Some("A" | "M"))
                }),
            "岗位对照只允许在同一直接基线上新增或修改本任务配方声明的独立测试文件",
        )
    }
    fn has_path(&self, context: &RepositoryContext, revision: &str, path: &str) -> Result<bool> {
        require(
            valid_oid(revision) && test_relative_path(path),
            "路径查询需要确切 SHA 和仓库内相对路径",
        )?;
        let repo = self.context(context)?;
        let literal = format!(":(literal){path}");
        self.output(&repo, &["ls-tree", "--full-tree", revision, "--", &literal])
            .map(|found| !found.is_empty())
    }
    fn preserved_changes(
        &self,
        context: &RepositoryContext,
        base: &str,
        revision: &str,
        candidate: &str,
        projection: &DeliveryProjection,
    ) -> Result<Option<PreservedChanges>> {
        self.preserved_change_set(context, base, revision, candidate, projection)
    }
    fn fetch_delivery_target(&self, c: &RepositoryContext, expected: &str) -> Result<()> {
        let repo = self.context(c)?;
        if self.remote_head(&repo, c, &c.target.branch)?.as_deref() != Some(expected) {
            return Err(
                err("stale_target", "远端目标已变化，必须重新构造并验证候选")
                    .technical_not_applied(),
            );
        }
        self.output(&repo, &["fetch", "--no-tags", "origin", expected])?;
        require(
            self.oid(&repo, "FETCH_HEAD")? == expected,
            "交付目标抓取不符",
        )
    }
    fn check_delivery_conflict(
        &self,
        c: &RepositoryContext,
        source: &str,
        target: &str,
    ) -> Result<()> {
        let repo = self.context(c)?;
        // The first Task may target a Feature branch that has yet to be published.
        // A different existing remote tip, however, invalidates the frozen candidate.
        if let Some(actual) = self.remote_head(&repo, c, &c.target.branch)?
            && actual != target
        {
            return Err(err("stale_target", "PR 目标已变化，需重新生成并测试候选")
                .technical_not_applied()
                .with_context(
                    "delivery_target",
                    json!({"expected":target,"actual":actual}),
                ));
        }
        self.delivery_merge_tree(&repo, source, source, target)
            .map(|_| ())
    }
    fn commit_tree(&self, c: &RepositoryContext, revision: &str) -> Result<String> {
        let repo = self.context(c)?;
        require(valid_oid(revision), "tree 查询需要确切 SHA")?;
        self.output(
            &repo,
            &["rev-parse", "--verify", &format!("{revision}^{{tree}}")],
        )
    }
    fn sync_delivery(
        &self,
        c: &RepositoryContext,
        expected: &str,
        revision: &str,
        operation: &str,
        inspect_only: bool,
    ) -> Result<Option<Value>> {
        let repo = self.context(c)?;
        require(
            valid_oid(expected) && valid_oid(revision),
            "同步需要确切 SHA",
        )?;
        checked_uuid(operation)?;
        let path = PathBuf::from(&c.target.worktree);
        self.verify_worktree(&repo, &path, &c.target.branch)?;
        let spec =
            json!({"kind":"delivery_sync","context":c,"expected":expected,"revision":revision});
        if inspect_only {
            let marker = self
                .project(&c.project)?
                .join("execution/git-operations")
                .join(format!("delivery_sync-{operation}.json"));
            reject_symlink(&marker)?;
            if !marker.is_file() {
                return Ok(None);
            }
            let previous: Value =
                serde_json::from_slice(&fs::read(marker).map_err(storage)?).map_err(storage)?;
            require(previous == spec, "同步核对改变了原意图")?;
            return if self.oid(&path, "HEAD")? == revision
                && self
                    .output(
                        &path,
                        &["status", "--porcelain", "--untracked-files=normal"],
                    )?
                    .is_empty()
            {
                Ok(Some(
                    json!({"revision":revision,"previous":expected,"synchronized":true,"operation_id":operation}),
                ))
            } else if self.oid(&path, "HEAD")? == revision {
                Ok(Some(
                    json!({"revision":revision,"previous":expected,"synchronized":false,"checkout_required":true,"operation_id":operation}),
                ))
            } else {
                Ok(None)
            };
        }
        self.operation(&c.project, operation, &spec)?;
        let actual = self.oid(&path, "HEAD")?;
        if actual != revision {
            self.target_clean(c, expected)?;
            self.output(&repo, &["fetch", "--no-tags", "origin", revision])?;
            require(
                self.git(
                    &repo,
                    &["merge-base", "--is-ancestor", expected, revision],
                    None,
                )?
                .code
                    == 0,
                "远端结果不是本地目标的后继",
            )?;
            self.output(
                &repo,
                &[
                    "update-ref",
                    &format!("refs/heads/{}", c.target.branch),
                    revision,
                    expected,
                ],
            )?;
        }
        self.sync_target(c, expected, revision)?;
        Ok(Some(
            json!({"revision":revision,"previous":expected,"synchronized":true,"operation_id":operation}),
        ))
    }
    fn identity(&self) -> String {
        "devdesk_adapters::CliGit/v2-resource-grants".into()
    }
    fn repository_operation(&self, op: &RepositoryOperation) -> Result<RepositoryReceipt> {
        let result = self.perform_repository_operation(op)?;
        self.operation(
            &op.project_id,
            &op.id,
            &json!({"kind":"repository_receipt","action":op.action,"receipt":result}),
        )?;
        Ok(result)
    }
    fn inspect_repository_operation(
        &self,
        op: &RepositoryOperation,
    ) -> Result<Option<RepositoryReceipt>> {
        self.inspect_original_repository_operation(op)
    }
    fn recover_source_publication(
        &self,
        op: &RepositoryOperation,
        allow_write: bool,
    ) -> Result<RepositoryReceipt> {
        let RepositoryAction::PublishRef {
            context,
            branch,
            revision,
            expected,
            stage: PublishStage::Source,
            ..
        } = &op.action
        else {
            return Err(err("unsupported", "补发仅适用于开发分支源发布"));
        };
        require(
            op.project_id == context.project
                && context.source.owner != context.project
                && branch == &context.source.branch
                && branch != &context.target.branch
                && branch != &context.workspace.mainline
                && DeliveryBranch::parse(branch).is_some_and(|b| {
                    b.kind != WorkspaceSlotKind::Candidate
                        && b.owner == context.source.owner
                        && b.namespace
                            .is_none_or(|name| name == context.workspace.mainline)
                        && b.permits(&context.target.branch)
                })
                && valid_oid(revision)
                && expected.as_deref().is_none_or(valid_oid)
                && (expected.is_none()
                    || (DeliveryBranch::is(branch, WorkspaceSlotKind::Child)
                        && context.target.owner != context.project)),
            "补发分支或提交与冻结的开发工作区不符",
        )?;
        let repo = self.context(context)?;
        self.inspect_unlocked(
            &context.project,
            &context.workspace.repository,
            &context.workspace.mainline,
        )?;
        let receipt = RepositoryReceipt::PublishedRef {
            revision: revision.clone(),
            branch: branch.clone(),
        };
        let conflict = |actual: Option<&str>| {
            let actual = actual.unwrap_or("不存在");
            err(
                "source_publication_conflict",
                format!("远端开发分支 {branch} 现为 {actual}，与原发布的精确起点不符"),
            )
        };
        let observed = self.remote_head(&repo, context, branch)?;
        match source_ref_state(observed.as_deref(), expected.as_deref(), revision) {
            SourceRefState::Published => return Ok(receipt),
            SourceRefState::Unexpected => return Err(conflict(observed.as_deref())),
            SourceRefState::AtExpectedStart if !allow_write => {
                return Err(err(
                    "needs_reconciliation",
                    format!(
                        "远端尚未观察到 {branch} 的原提交；本次返工的写入授权已使用，请重新核对"
                    ),
                ));
            }
            SourceRefState::AtExpectedStart => {}
        }
        let reference = format!("refs/heads/{branch}");
        require(
            self.oid(&repo, &reference)? == *revision,
            "本地开发分支已偏离原先验证的提交",
        )?;
        self.operation(
            &op.project_id,
            &op.id,
            &json!({
                "kind":"publish_ref","context":context,"branch":branch,"revision":revision,
                "expected":expected,"stage":PublishStage::Source
            }),
        )?;
        let lease = format!(
            "--force-with-lease={reference}:{}",
            expected.as_deref().unwrap_or("")
        );
        let refspec = format!("{revision}:{reference}");
        let result = self.output(&repo, &["push", "--porcelain", &lease, "origin", &refspec]);
        let observed = match self.remote_head(&repo, context, branch) {
            Ok(observed) => observed,
            Err(error) => {
                result?;
                return Err(error);
            }
        };
        match source_ref_state(observed.as_deref(), expected.as_deref(), revision) {
            SourceRefState::Published => Ok(receipt),
            SourceRefState::Unexpected => Err(conflict(observed.as_deref())),
            SourceRefState::AtExpectedStart => {
                result?;
                Err(err(
                    "needs_reconciliation",
                    format!("尚未确认远端开发分支 {branch} 指向 {revision}，请核对执行结果"),
                ))
            }
        }
    }
    fn resume_connection(
        &self,
        op: &RepositoryOperation,
        original_failure: &Error,
    ) -> Result<Option<RepositoryReceipt>> {
        let RepositoryAction::Connect {
            repository,
            mainline: branch,
            ..
        } = &op.action
        else {
            return Ok(None);
        };
        let operation = uuid::Uuid::parse_str(&op.id).map_err(storage)?;
        let mainline = mainline_operation_id(operation);
        let project = self.project(&op.project_id)?;
        let operations = project.join("execution/git-operations");
        fs::create_dir_all(&operations).map_err(storage)?;
        reject_symlink(&operations)?;
        let lock_path = operations.join(format!("resume-connect-{}.lock", op.id));
        let _lease = GitLease::acquire(&lock_path, "仓库接入正在核对")?;
        if let Some(receipt) = self.inspect_original_repository_operation(op)? {
            return Ok(Some(receipt));
        }
        // The repository is ours but has no such branch, so nothing was built on it: the remote had
        // none, or the clone was cut off. The operator asks again, so ask the remote again; the
        // fetch checks whose repository this is and keeps what is already there.
        let clone = project.join("repository");
        reject_symlink(&clone)?;
        let without_branch = clone.try_exists().map_err(storage)?
            && self
                .existing_ref(&clone, &format!("refs/heads/{branch}"))?
                .is_none();
        // A registered local target is only recoverable through its receipt.
        for path in [
            operations.join(format!("worktree-{mainline}.json")),
            operations.join(format!("repository_receipt-{}.json", op.id)),
            project
                .join("execution/worktrees/mainlines")
                .join(&op.project_id),
        ] {
            reject_symlink(&path)?;
            if path.try_exists().map_err(storage)? {
                return Ok(None);
            }
        }
        if without_branch {
            return self.repository_operation(op).map(Some);
        }
        if clone.try_exists().map_err(storage)? {
            return Ok(None);
        }
        let clone = operations.join(format!("clone-{}.json", op.id));
        reject_symlink(&clone)?;
        if clone.try_exists().map_err(storage)? {
            self.operation(
                &op.project_id,
                &op.id,
                &json!({"kind":"clone","repository":repository,"mainline":branch}),
            )?;
            let stopped = operations.join(format!("clone_stopped-{}.json", op.id));
            let retry = operations.join(format!("clone_retry-{}.json", op.id));
            reject_symlink(&stopped)?;
            reject_symlink(&retry)?;
            if stopped.try_exists().map_err(storage)? {
                self.operation(
                    &op.project_id,
                    &op.id,
                    &json!({"kind":"clone_stopped","repository":repository,"mainline":branch}),
                )?;
            } else if original_failure.code != "blocked"
                || original_failure.message != "仓库 clone 结果需核对，不能更换身份重试"
                || retry.try_exists().map_err(storage)?
            {
                return Ok(None);
            }
            // Older hosts used the original nonzero exit diagnostic as their
            // only proof. Consume it once before any new attempt.
            self.operation(
                &op.project_id,
                &op.id,
                &json!({"kind":"clone_retry","repository":repository,"mainline":branch}),
            )?;
        }
        self.repository_operation(op).map(Some)
    }
    fn inspect_advance(
        &self,
        c: &RepositoryContext,
        operation: &str,
    ) -> Result<AdvanceObservation> {
        checked_uuid(operation)?;
        let repo = self.context(c)?;
        let path = self
            .project(&c.project)?
            .join("execution/git-operations")
            .join(format!("advance-{operation}.json"));
        reject_symlink(&path)?;
        if !path.is_file() {
            return Ok(AdvanceObservation::Unknown);
        }
        let original: Value =
            serde_json::from_slice(&fs::read(path).map_err(storage)?).map_err(storage)?;
        require(
            original["kind"] == "advance" && original["context"] == json!(c),
            "推进核对改变了原始请求",
        )?;
        let Some(revision) =
            self.existing_ref(&repo, &format!("refs/devdesk/advances/{operation}"))?
        else {
            return Ok(AdvanceObservation::NotApplied {
                actual_target: self.oid(&repo, &format!("refs/heads/{}", c.target.branch))?,
            });
        };
        require(original["candidate"] == revision, "推进核对 marker 不符")?;
        let target = PathBuf::from(&c.target.worktree);
        self.verify_worktree(&repo, &target, &c.target.branch)?;
        if self.oid(&target, "HEAD")? != revision
            || !self
                .output(
                    &target,
                    &["status", "--porcelain", "--untracked-files=normal"],
                )?
                .is_empty()
        {
            return Ok(AdvanceObservation::Unknown);
        }
        Ok(AdvanceObservation::Applied { revision })
    }
    fn workspace_revision(&self, c: &RepositoryContext) -> Result<String> {
        let repo = self.context(c)?;
        self.oid(&repo, &format!("refs/heads/{}", c.source.branch))
    }
    fn validate_workspace(&self, c: &RepositoryContext, revision: &str) -> Result<()> {
        self.validate_working_view(c, revision, false)
    }
    fn restore_retry_workspace(
        &self,
        c: &RepositoryContext,
        revision: &str,
        execution: &str,
    ) -> Result<()> {
        self.restore_private_worktree(c, revision, execution)
    }
    fn working_state(&self, c: &RepositoryContext, revision: &str) -> Result<Option<Value>> {
        self.pending_work_state(c, revision).map(Some)
    }
    fn candidate(
        &self,
        c: &RepositoryContext,
        source: &str,
        target: &str,
        operation: &str,
    ) -> Result<String> {
        self.candidate_unlocked(c, source, target, operation)
    }
    fn commit_parents(&self, c: &RepositoryContext, revision: &str) -> Result<Vec<String>> {
        CliGit::commit_parents(self, c, revision)
    }
    fn diff(&self, c: &RepositoryContext, base: &str, head: &str) -> Result<String> {
        CliGit::diff(self, c, base, head)
    }
    fn changed_files(&self, c: &RepositoryContext, base: &str, head: &str) -> Result<Vec<Value>> {
        let repo = self.context(c)?;
        let mut files = vec![];
        for (path, _, [old, new]) in self.raw_files(&repo, base, head)? {
            let removed = new.bytes().all(|b| b == b'0');
            let (revision, object) = if removed { (base, old) } else { (head, new) };
            files.push(Self::source_file(c, revision, &path, &object, removed)?);
        }
        Ok(files)
    }
    fn preflight_advance(&self, c: &RepositoryContext, expected: &str) -> Result<()> {
        self.context(c)?;
        if c.target.branch != c.workspace.mainline {
            self.target_clean(c, expected)?;
            return Ok(());
        }
        self.inspect_unlocked(&c.project, &c.workspace.repository, &c.workspace.mainline)?;
        self.github
            .authorize_legacy_advance(&c.workspace.repository, &c.target.branch)?;
        let policy = self
            .github
            .diagnose(&c.workspace.repository, &c.target.branch)?;
        require(policy.compatible, "GitHub 规则不兼容，禁止本地 CAS")?;
        require(
            policy.head.as_deref() == Some(expected),
            "远端目标已变化，禁止先行本地 CAS",
        )
    }
    fn advance(
        &self,
        c: &RepositoryContext,
        actual: &str,
        expected: &str,
        candidate: &str,
        operation: &str,
    ) -> Result<String> {
        let repo = self.context(c)?;
        require(
            actual == expected && valid_oid(expected) && valid_oid(candidate),
            "CAS 预期目标不符",
        )?;
        let request =
            json!({"kind":"advance","context":c,"expected":expected,"candidate":candidate});
        self.operation(&c.project, operation, &request)?;
        let marker = format!("refs/devdesk/advances/{operation}");
        if let Some(receipt) = self.existing_ref(&repo, &marker)? {
            require(receipt == candidate, "推进回执与候选不符")?;
            self.sync_target(c, expected, candidate)?;
            return Ok(receipt);
        }
        self.target_clean(c, expected)?;
        require(
            self.output(&repo, &["rev-list", "--parents", "-n", "1", candidate])?
                == format!("{candidate} {expected}"),
            "只能接纳目标恰好增加一个提交的同一候选",
        )?;
        let target = format!("refs/heads/{}", c.target.branch);
        self.output(&repo, &["check-ref-format", &target])?;
        let input = format!(
            "start\nupdate {target} {candidate} {expected}\ncreate {marker} {candidate}\nprepare\ncommit\n"
        );
        let result = self.git(&repo, &["update-ref", "--stdin"], Some(input.into_bytes()))?;
        if self.existing_ref(&repo, &marker)?.as_deref() == Some(candidate) {
            self.sync_target(c, expected, candidate)?;
            return Ok(candidate.into());
        }
        require(
            result.code == 0,
            "目标已变化或 CAS 未成功；不能覆盖并发写者",
        )?;
        Err(err("needs_reconciliation", "CAS 回执未知"))
    }
    fn reconcile_advance(
        &self,
        c: &RepositoryContext,
        operation: &str,
    ) -> Result<AdvanceObservation> {
        checked_uuid(operation)?;
        let repo = self.context(c)?;
        let path = self
            .project(&c.project)?
            .join("execution/git-operations")
            .join(format!("advance-{operation}.json"));
        reject_symlink(&path)?;
        let path = if path.is_file() {
            path
        } else {
            // The marker and target update are one ref transaction, always after this intent file.
            require(
                self.existing_ref(&repo, &format!("refs/devdesk/advances/{operation}"))?
                    .is_none(),
                "推进 marker 缺少原意图，需要核对",
            )?;
            return Ok(AdvanceObservation::NotApplied {
                actual_target: self.oid(&repo, &format!("refs/heads/{}", c.target.branch))?,
            });
        };
        let request: Value =
            serde_json::from_slice(&fs::read(path).map_err(storage)?).map_err(storage)?;
        require(
            request["kind"] == "advance" && request["context"] == json!(c),
            "推进核对请求身份不符",
        )?;
        if let Some(revision) =
            self.existing_ref(&repo, &format!("refs/devdesk/advances/{operation}"))?
        {
            require(request["candidate"] == revision, "推进 marker 身份不符")?;
            self.sync_target(
                c,
                request["expected"]
                    .as_str()
                    .ok_or_else(|| err("blocked", "推进缺少冻结基线"))?,
                &revision,
            )?;
            return Ok(AdvanceObservation::Applied { revision });
        }
        Ok(AdvanceObservation::NotApplied {
            actual_target: self.oid(&repo, &format!("refs/heads/{}", c.target.branch))?,
        })
    }
}
