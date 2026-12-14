//! Read an exact tree with bounded Git processes and publish only a verified workspace.
use super::*;
use std::{io::Write, time::Instant};

const MIB: u64 = 1024 * 1024;
const LIST_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ExportBudget {
    pub files: usize,
    pub file_bytes: u64,
    pub total_bytes: u64,
    pub timeout_ms: u64,
    pub reserve_bytes: u64,
}
impl Default for ExportBudget {
    fn default() -> Self {
        Self {
            files: 16384,
            file_bytes: 64 * MIB,
            total_bytes: 256 * MIB,
            timeout_ms: 180_000,
            reserve_bytes: 128 * MIB,
        }
    }
}
impl ExportBudget {
    fn check(
        &self,
        count: usize,
        largest: u64,
        total: u64,
        available: u64,
        estimate_ms: u64,
    ) -> Result<()> {
        let cap = Self::default();
        require(
            self.files <= cap.files
                && self.file_bytes <= cap.file_bytes
                && self.total_bytes <= cap.total_bytes
                && self.timeout_ms <= cap.timeout_ms
                && self.reserve_bytes >= cap.reserve_bytes,
            "导出策略不能放宽宿主限制",
        )?;
        let needed = self
            .reserve_bytes
            .saturating_add(total)
            .saturating_add(count as u64 * 4096);
        for (kind, actual, limit) in [
            ("文件数", count as u64, self.files as u64),
            ("单文件字节", largest, self.file_bytes),
            ("总字节", total, self.total_bytes),
            ("工作盘字节", needed, available),
            ("预计毫秒", estimate_ms, self.timeout_ms),
        ] {
            if actual > limit {
                return Err(err(
                    "export_budget_exceeded",
                    format!("代码导出{kind}超限，实际 {actual}，上限 {limit}"),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Entry {
    path: String,
    oid: String,
    executable: bool,
    bytes: u64,
}
pub(super) struct Plan {
    entries: Vec<Entry>,
    pub(super) report: ExportReport,
    deadline: Instant,
}
impl Plan {
    fn check_paths(&self, dir: &Path, partial: bool) -> Result<()> {
        let mut expected = BTreeSet::new();
        for entry in &self.entries {
            let file = dir.join(&entry.path);
            for path in file.ancestors().take_while(|p| *p != dir) {
                if !expected.insert(path.to_owned()) {
                    break;
                }
            }
        }
        let mut pending = vec![dir.to_owned()];
        while let Some(parent) = pending.pop() {
            self.remaining()?;
            for file in fs::read_dir(parent).map_err(storage)? {
                let file = file.map_err(storage)?;
                let kind = file.file_type().map_err(storage)?;
                require(
                    expected.remove(&file.path()) && (kind.is_file() || kind.is_dir()),
                    "导出发生路径或类型漂移",
                )?;
                if kind.is_dir() {
                    pending.push(file.path());
                }
            }
        }
        require(partial || expected.is_empty(), "导出存在缺失文件")
    }
    fn remaining(&self) -> Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| err("export_timeout", "代码导出超过冻结时间预算"))
    }
}

fn valid_path(name: &str) -> bool {
    !name.starts_with('/')
        && !name.contains(['\\', '\r', '\n', '\0'])
        && name.len() <= 4096
        && name.split('/').count() <= 128
        && name.split('/').all(|part| {
            !part.is_empty() && part != "." && part != ".." && !part.eq_ignore_ascii_case(".git")
        })
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(storage)?;
    let _ = path;
    Ok(())
}
fn persist(path: &Path, body: &[u8]) -> Result<()> {
    let parent = path.parent().expect("export metadata has parent");
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(storage)?;
    file.write_all(body)
        .and_then(|()| file.as_file().sync_all())
        .map_err(storage)?;
    file.persist_noclobber(path).map_err(storage)?;
    sync_directory(parent)
}
fn matches_file(path: &Path, expected: &[u8]) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(storage)?;
    require(
        meta.is_file()
            && meta.len() == expected.len() as u64
            && fs::read(path).map_err(storage)? == expected,
        format!("导出身份或清单不符，保留现场 {}", path.display()),
    )
}

impl CliGit {
    pub(super) fn export_plan(
        &self,
        repo: &Path,
        project: &str,
        revision: &str,
        scope: &[String],
        budget: ExportBudget,
    ) -> Result<Plan> {
        let started = Instant::now();
        budget.check(0, 0, 0, u64::MAX, 0)?;
        require(
            valid_oid(revision) && scope.len() <= 128 && scope.iter().all(|name| valid_path(name)),
            "代码对象或导出路径无效",
        )?;
        let deadline = started
            + Duration::from_millis(budget.timeout_ms.min(ExportBudget::default().timeout_ms));
        let commit = self.git_with_credential(
            repo,
            &[
                "--no-replace-objects",
                "rev-parse",
                "--verify",
                &format!("{revision}^{{commit}}"),
            ],
            None,
            deadline.saturating_duration_since(Instant::now()),
            None,
            Some(65),
        )?;
        require(
            commit.code == 0
                && !commit.truncated
                && commit.stdout.strip_suffix(b"\n") == Some(revision.as_bytes()),
            "导出必须指定确切完整的 Git 提交",
        )?;
        let listing = self.git_with_credential(
            repo,
            &[
                "--no-replace-objects",
                "ls-tree",
                "-rlz",
                "--full-tree",
                &format!("{revision}^{{commit}}"),
            ],
            None,
            deadline.saturating_duration_since(Instant::now()),
            None,
            Some(LIST_LIMIT),
        )?;
        require(
            listing.code == 0
                && !listing.truncated
                && (listing.stdout.is_empty() || listing.stdout.last() == Some(&0)),
            "冻结提交不存在或 Git 清单读取不完整",
        )?;
        let mut entries = Vec::new();
        let mut total = 0u64;
        let mut largest = 0;
        let mut found = vec![false; scope.len()];
        for raw in listing.stdout.split(|b| *b == 0).filter(|s| !s.is_empty()) {
            let (header, path) = std::str::from_utf8(raw)
                .map_err(storage)?
                .split_once('\t')
                .ok_or_else(|| err("blocked", "Git 树记录缺少路径"))?;
            require(valid_path(path), format!("不支持的 Git 路径 {path}"))?;
            let mut chosen = scope.is_empty();
            for (i, name) in scope.iter().enumerate() {
                if path == name
                    || path
                        .strip_prefix(name.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
                {
                    found[i] = true;
                    chosen = true;
                }
            }
            if !chosen {
                continue;
            }
            let fields = header.split_ascii_whitespace().collect::<Vec<_>>();
            if fields.len() != 4
                || !matches!(fields[0], "100644" | "100755")
                || fields[1] != "blob"
                || !valid_oid(fields[2])
            {
                return Err(err(
                    "export_unsupported_object",
                    format!("不支持 Git 特殊对象 {path} ({header})"),
                ));
            }
            let bytes = fields[3]
                .parse::<u64>()
                .map_err(|_| err("export_missing_blob", format!("Git 文件内容缺失 {path}")))?;
            if bytes > budget.file_bytes {
                return Err(err(
                    "export_budget_exceeded",
                    format!("{path} 单文件 {bytes} 字节超过上限 {}", budget.file_bytes),
                ));
            }
            total = total.saturating_add(bytes);
            largest = largest.max(bytes);
            entries.push(Entry {
                path: path.into(),
                oid: fields[2].into(),
                bytes,
                executable: fields[0] == "100755",
            });
            if entries.len() > budget.files || total > budget.total_bytes {
                budget.check(entries.len(), largest, total, u64::MAX, 0)?;
            }
        }
        if let Some(i) = found.iter().position(|ok| !ok) {
            return Err(err(
                "export_missing_path",
                format!("导出范围缺少 {}", scope[i]),
            ));
        }
        let available = fs2::available_space(repo).map_err(storage)?;
        // The full repository and the 4,380-file sample both took about
        // 5 ms per file including durable writes. Reserve an extra ms per file.
        let estimate_ms = 100 + 6 * entries.len() as u64 + total.div_ceil(16 * 1024);
        budget.check(entries.len(), largest, total, available, estimate_ms)?;
        let report = ExportReport {
            project_id: project.into(),
            revision: revision.into(),
            scope: scope.to_vec(),
            budget_digest: configuration_hash(&budget),
            manifest_digest: configuration_hash(&entries),
            files: entries.len(),
            total_bytes: total,
            largest_file_bytes: largest,
            available_bytes: available,
            estimated_ms: estimate_ms,
        };
        Ok(Plan {
            entries,
            report,
            deadline,
        })
    }

    pub fn preflight_export(
        &self,
        c: &RepositoryContext,
        revision: &str,
        scope: &[String],
        budget: ExportBudget,
    ) -> Result<ExportReport> {
        Ok(self
            .export_plan(&self.context(c)?, &c.project, revision, scope, budget)?
            .report)
    }

    // Keep only one bounded batch in memory. An individual large blob occupies its own batch.
    fn write_blobs(&self, repo: &Path, plan: &Plan, stage: &Path) -> Result<usize> {
        let mut remaining = &plan.entries[..];
        let mut batches = 0;
        while !remaining.is_empty() {
            let mut size = 0;
            let mut input = Vec::new();
            let mut n = 0;
            for entry in remaining.iter().take(512) {
                let boundary = entry.bytes as usize + entry.oid.len() + 32;
                if n > 0 && size + boundary > 4 * MIB as usize {
                    break;
                }
                size += boundary;
                input.extend_from_slice(entry.oid.as_bytes());
                input.push(b'\n');
                n += 1;
            }
            let result = self.git_with_credential(
                repo,
                &["--no-replace-objects", "cat-file", "--batch", "--buffer"],
                Some(input),
                plan.remaining()?,
                None,
                Some(size),
            )?;
            require(
                result.code == 0 && !result.truncated,
                "Git 批量导出失败，保留未发布现场",
            )?;
            batches += 1;
            let mut bytes = result.stdout.as_slice();
            for entry in &remaining[..n] {
                plan.remaining()?;
                let header = format!("{} blob {}\n", entry.oid, entry.bytes);
                bytes = bytes.strip_prefix(header.as_bytes()).ok_or_else(|| {
                    err(
                        "export_missing_blob",
                        format!("冻结对象或长度不符 {}", entry.path),
                    )
                })?;
                let length = entry.bytes as usize;
                require(bytes.get(length) == Some(&b'\n'), "Git 文件读取不完整")?;
                let path = stage.join(&entry.path);
                fs::create_dir_all(path.parent().unwrap()).map_err(storage)?;
                let mut options = OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(if entry.executable { 0o700 } else { 0o600 });
                }
                let mut file = options.open(&path).map_err(storage)?;
                file.write_all(&bytes[..length])
                    .and_then(|()| file.sync_data())
                    .map_err(storage)?;
                bytes = &bytes[length + 1..];
            }
            require(bytes.is_empty(), "Git 批次含有额外内容")?;
            remaining = &remaining[n..];
        }
        Ok(batches)
    }

    fn verify_export(&self, repo: &Path, plan: &Plan, dir: &Path) -> Result<()> {
        plan.check_paths(dir, false)?;
        let mut input = Vec::new();
        for entry in &plan.entries {
            let file = dir.join(&entry.path);
            let name = file
                .to_str()
                .filter(|s| !s.contains(['\r', '\n']))
                .ok_or_else(|| err("blocked", "导出目录必须为可核对路径"))?;
            input.extend_from_slice(name.as_bytes());
            input.push(b'\n');
        }
        for entry in &plan.entries {
            let meta = fs::symlink_metadata(dir.join(&entry.path)).map_err(storage)?;
            require(
                meta.is_file() && meta.len() == entry.bytes,
                format!("导出文件长度不符 {}", entry.path),
            )?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                require(meta.nlink() == 1, "导出文件存在不独立的硬链接")?;
                require(
                    (meta.permissions().mode() & 0o111 != 0) == entry.executable,
                    format!("导出执行位不符 {}", entry.path),
                )?;
            }
        }
        // Hash local bytes with Git's own SHA-1/SHA-256 implementation and no filters.
        // Never trust the on-disk manifest as proof of content.
        let result = self.git_with_credential(
            repo,
            &[
                "--no-replace-objects",
                "hash-object",
                "--no-filters",
                "--stdin-paths",
            ],
            Some(input),
            plan.remaining()?,
            None,
            Some(plan.entries.len() * 65),
        )?;
        let hashes = std::str::from_utf8(&result.stdout).map_err(storage)?;
        require(
            result.code == 0
                && !result.truncated
                && hashes
                    .lines()
                    .eq(plan.entries.iter().map(|entry| entry.oid.as_str())),
            "导出内容偏离冻结 Git 树",
        )?;
        plan.remaining()?;
        Ok(())
    }

    /// All test executions use the entire frozen tree. Only explicit restricted
    /// consumers may request a subset via export_scoped.
    pub fn export_revision(
        &self,
        c: &RepositoryContext,
        revision: &str,
        destination: &Path,
    ) -> Result<()> {
        self.export_scoped(c, revision, destination, &[], ExportBudget::default())
            .map(|_| ())
    }
    pub fn export_scoped(
        &self,
        c: &RepositoryContext,
        revision: &str,
        destination: &Path,
        scope: &[String],
        budget: ExportBudget,
    ) -> Result<Value> {
        self.context(c)?;
        self.export_project_tree(&c.project, revision, destination, scope, budget)
    }

    /// For post-delivery consumers with a verified project and immutable commit.
    /// The repository is resolved by the adapter, never supplied by the producer.
    pub fn export_project_tree(
        &self,
        project: &str,
        revision: &str,
        destination: &Path,
        scope: &[String],
        budget: ExportBudget,
    ) -> Result<Value> {
        let started = Instant::now();
        let repo = self.repository(project)?;
        let root = self.project(project)?.join("execution");
        let parent = destination
            .parent()
            .ok_or_else(|| err("blocked", "导出目录无父目录"))?;
        let name = destination
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or_else(|| err("blocked", "导出目标名称无效"))?;
        require(
            !name.starts_with("export-")
                && parent.starts_with(root)
                && fs::canonicalize(parent).map_err(storage)? == parent,
            "代码只能导出到所属项目的受控执行目录",
        )?;
        let _lease = GitLease::acquire(&parent.join("export-lock"), "原导出仍持有执行租约")?;
        let mut plan = self.export_plan(&repo, project, revision, scope, budget)?;
        plan.report.available_bytes = fs2::available_space(parent).map_err(storage)?;
        budget.check(
            plan.report.files,
            plan.report.largest_file_bytes,
            plan.report.total_bytes,
            plan.report.available_bytes,
            plan.report.estimated_ms,
        )?;
        let request = json!({
            "format":"revision-export/v1","project_id":project,"revision":revision,
            "destination":name,"scope":scope,"budget":budget,"budget_digest":plan.report.budget_digest,
            "manifest_digest":plan.report.manifest_digest
        });
        let identity = configuration_hash(&request);
        let request = serde_json::to_vec(&request).map_err(storage)?;
        let intent = parent.join("export-intent.json");
        let stage = parent.join("export-staging");
        let manifest = parent.join("export-manifest.json");
        let receipt = parent.join("export-receipt.json");
        for path in [&intent, &stage, &manifest, &receipt, destination] {
            reject_symlink(path)?;
        }
        if intent.exists() {
            matches_file(&intent, &request)?;
        } else {
            require(
                !destination.exists() && !stage.exists() && !manifest.exists() && !receipt.exists(),
                "未知导出现场需要核对",
            )?;
            persist(&intent, &request)?;
        }
        let entries = serde_json::to_vec(&plan.entries).map_err(storage)?;
        if manifest.exists() {
            matches_file(&manifest, &entries)?;
        }
        let reused = destination.is_dir();
        let batches = if reused {
            require(
                manifest.exists() && !stage.exists(),
                "已发布的导出缺少完整清单或含多份现场",
            )?;
            self.verify_export(&repo, &plan, destination)?;
            0
        } else {
            require(
                !receipt.exists() && !destination.exists(),
                "已发布代码缺失或目标不是目录",
            )?;
            if stage.exists() {
                require(stage.is_dir(), "临时导出不是目录")?;
                plan.check_paths(&stage, true)?;
                fs::remove_dir_all(&stage).map_err(storage)?;
            }
            fs::create_dir(&stage).map_err(storage)?;
            let batches = self.write_blobs(&repo, &plan, &stage)?;
            if !manifest.exists() {
                persist(&manifest, &entries)?;
            }
            self.verify_export(&repo, &plan, &stage)?;
            sync_directory(&stage)?;
            reject_symlink(destination)?;
            require(
                !destination.try_exists().map_err(storage)?,
                "发布目标已被其他写入者占用",
            )?;
            plan.remaining()?;
            fs::rename(&stage, destination).map_err(storage)?;
            sync_directory(parent)?;
            batches
        };
        let proof = serde_json::to_vec(&json!({
            "identity":identity,"manifest_digest":plan.report.manifest_digest,"status":"published",
            "files":plan.report.files,"verified_bytes":plan.report.total_bytes,
        }))
        .map_err(storage)?;
        if receipt.exists() {
            matches_file(&receipt, &proof)?;
        } else {
            persist(&receipt, &proof)?;
        }
        Ok(
            json!({"report":plan.report,"reused":reused,"git_processes":batches+3,
            "read_blob_bytes":if reused{0}else{plan.report.total_bytes},
            "written_bytes":if reused{0}else{plan.report.total_bytes},
            "verified_bytes":plan.report.total_bytes,"elapsed_ms":started.elapsed().as_millis()}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn d04_export_releases_lock_even_with_an_inherited_descriptor() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("export-lock");
        let acquire = || GitLease::acquire(&path, "busy");
        let lease = acquire().unwrap();
        let inherited = lease.0.try_clone().unwrap();
        assert!(matches!(acquire(), Err(e) if e.code == "resource_pending"));
        drop(lease);
        let next = acquire().unwrap();
        drop(inherited);
        assert!(matches!(acquire(), Err(e) if e.code == "resource_pending"));
        drop(next);
        assert!(acquire().is_ok());
    }

    #[test]
    fn d03_each_resource_limit_is_inclusive() {
        let budget = ExportBudget {
            files: 3,
            file_bytes: 9,
            total_bytes: 24,
            timeout_ms: 2000,
            ..Default::default()
        };
        for delta in [-1i64, 0, 1] {
            let accept = delta <= 0;
            let n = |base: i64| (base + delta) as u64;
            assert_eq!(
                budget.check(n(3) as usize, 9, 24, u64::MAX, 2000).is_ok(),
                accept
            );
            assert_eq!(budget.check(3, n(9), 24, u64::MAX, 2000).is_ok(), accept);
            assert_eq!(budget.check(3, 9, n(24), u64::MAX, 2000).is_ok(), accept);
            assert_eq!(budget.check(3, 9, 24, u64::MAX, n(2000)).is_ok(), accept);
            let required = budget.reserve_bytes + 24 + 3 * 4096;
            assert_eq!(
                budget.check(3, 9, 24, n(required as i64), 2000).is_ok(),
                delta >= 0
            );
        }
    }
}
