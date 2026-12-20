//! Compare committed Git objects.
use super::*;

type RawFile = (String, String, [String; 2]);

impl CliGit {
    pub(super) fn ensure_runtime_excludes(&self, repo: &Path) -> Result<()> {
        // Lower priority than the repository's .gitignore. Already tracked
        // files are never discarded; new source and validation evidence stay
        // eligible for staging while conventional runtime caches do not.
        const RULES: &str = "\n# DevDesk runtime dependencies (not project artifacts)\n**/node_modules\n**/__pycache__/\n**/.venv\n**/.pytest_cache/\n**/.npm/\n**/.cache/\nevidence/.devdesk/*/browsers/\nevidence/.devdesk/*/npm-cache/\nevidence/.devdesk/*/apt/\nevidence/.devdesk/*/deps/\nevidence/.devdesk/*/sysroot/\nevidence/.devdesk/*/cache/\nevidence/.devdesk/*/config/\nevidence/.devdesk/*/font-cache/\nevidence/.devdesk/*/tmp/\n";
        let common = PathBuf::from(self.output(
            repo,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?);
        require(
            fs::canonicalize(&common)
                .map_err(storage)?
                .starts_with(repo),
            "Git 忽略规则路径不属于当前仓库",
        )?;
        let info = common.join("info");
        reject_symlink(&info)?;
        fs::create_dir_all(&info).map_err(storage)?;
        let path = info.join("exclude");
        reject_symlink(&path)?;
        let previous = match fs::read_to_string(&path) {
            Ok(value) => value,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(storage(error)),
        };
        if !previous.contains(RULES) {
            use std::io::Write;
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(storage)?
                .write_all(RULES.as_bytes())
                .map_err(storage)?;
        }
        Ok(())
    }

    pub(super) fn raw_files(&self, repo: &Path, base: &str, head: &str) -> Result<Vec<RawFile>> {
        require(valid_oid(base) && valid_oid(head), "diff 必须使用固定对象")?;
        // Raw records contain only modes, object IDs, status and paths. They
        // never inflate binary patches or invoke a worktree's filters.
        let raw = self.git(
            repo,
            &[
                "--no-replace-objects",
                "diff",
                "--raw",
                "--no-abbrev",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "-z",
                base,
                head,
                "--",
            ],
            None,
        )?;
        require(raw.code == 0, "Git 差异文件清单超过读取预算")?;
        let mut parts = raw.stdout.split(|b| *b == 0).filter(|v| !v.is_empty());
        let mut files = Vec::new();
        while let Some(metadata) = parts.next() {
            let metadata = std::str::from_utf8(metadata).map_err(storage)?;
            let path = std::str::from_utf8(
                parts
                    .next()
                    .ok_or_else(|| err("adapter_contract", "Git 差异缺少文件名"))?,
            )
            .map_err(storage)?;
            let fields = metadata.split_whitespace().collect::<Vec<_>>();
            require(fields.len() == 5, "Git 差异对象清单无效")?;
            let ids = [fields[2].to_owned(), fields[3].to_owned()];
            for id in &ids {
                if id.bytes().any(|b| b != b'0') {
                    require(valid_oid(id), "Git 差异对象身份无效")?;
                }
            }
            files.push((path.to_owned(), metadata.to_owned(), ids));
        }
        Ok(files)
    }

    pub(super) fn source_file(
        context: &RepositoryContext,
        revision: &str,
        path: &str,
        object: &str,
        removed: bool,
    ) -> Result<Value> {
        require(
            valid_oid(revision) && valid_oid(object) && object.bytes().any(|b| b != b'0'),
            "Git 文件缺少固定版本或内容对象",
        )?;
        Ok(
            json!({"kind":"git","project_id":context.project,"role":"repository","revision":revision,
            "path":path,"object":object,"removed":removed}),
        )
    }

    /// Never certify a stale, modified or filtered export as a frozen test source.
    pub(crate) fn tested_source(
        &self,
        context: &RepositoryContext,
        revision: &str,
        path: &str,
        bytes: Vec<u8>,
    ) -> Result<Value> {
        let repo = self.context(context)?;
        require(valid_oid(revision), "测试源码缺少固定提交")?;
        let listing = self.output(
            &repo,
            &[
                "--no-replace-objects",
                "ls-tree",
                "-z",
                "--full-tree",
                revision,
                "--",
                &format!(":(literal){path}"),
            ],
        )?;
        let (entry, name) = listing
            .split_once('\t')
            .ok_or_else(|| err("blocked", "固定提交中缺少测试文件"))?;
        let object = entry
            .strip_prefix("100644 blob ")
            .or_else(|| entry.strip_prefix("100755 blob "))
            .ok_or_else(|| err("blocked", "测试源码不是普通 Git 文件"))?;
        let measured = self.git(
            &repo,
            &["hash-object", "--no-filters", "--stdin"],
            Some(bytes),
        )?;
        require(
            name.strip_suffix('\0') == Some(path)
                && measured.code == 0
                && measured.stdout.strip_suffix(b"\n") == Some(object.as_bytes()),
            "测试源码与固定 Git 对象不同",
        )?;
        Self::source_file(context, revision, path, object, false)
    }

    pub fn diff(&self, context: &RepositoryContext, base: &str, head: &str) -> Result<String> {
        let repo = self.context(context)?;
        require(valid_oid(base) && valid_oid(head), "diff 必须使用固定对象")?;
        let output = self.git(
            &repo,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--binary",
                "--full-index",
                "--find-renames",
                base,
                head,
                "--",
            ],
            None,
        )?;
        require(output.code == 0, "Git 固定版本差异读取失败")?;
        String::from_utf8(output.stdout)
            .map(|text| text.trim_end().to_owned())
            .map_err(storage)
    }
}
