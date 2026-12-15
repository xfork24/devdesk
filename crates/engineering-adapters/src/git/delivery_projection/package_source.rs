//! Attach the SDK's source helpers to the candidate before its regression and
//! review. Operate on Git objects only. Never run code from the repository.
use super::*;

const SCRIPT: &[u8] = include_bytes!("../../../../../sdk/domain/lib/project/build.sh");
const GUIDE: &[u8] = include_bytes!("../../../../../sdk/domain/lib/project/BUILD.md");

impl CliGit {
    fn helper_blob(&self, repo: &Path, bytes: &[u8]) -> Result<String> {
        let result = self.git(
            repo,
            &["hash-object", "-w", "--stdin"],
            Some(bytes.to_vec()),
        )?;
        let oid = std::str::from_utf8(&result.stdout).map_err(storage)?.trim();
        require(
            result.code == 0 && !result.truncated && valid_oid(oid),
            "领域构建文件写入失败",
        )?;
        Ok(oid.into())
    }

    fn ignore_package_output(&self, repo: &Path, root: &mut TreeEntries) -> Result<()> {
        let mut content = Vec::new();
        let mut mode = "100644".to_owned();
        if let Some((existing, _, oid)) = root.get(".gitignore") {
            require(
                matches!(existing.as_str(), "100644" | "100755"),
                ".gitignore 必须是普通文件",
            )?;
            mode.clone_from(existing);
            let result = self.git(repo, &["cat-file", "blob", oid], None)?;
            require(
                result.code == 0 && !result.truncated,
                "无法读取完整的 .gitignore",
            )?;
            content = result.stdout;
            if content.split(|&b| b == b'\n').any(|line| {
                matches!(
                    line.strip_suffix(b"\r").unwrap_or(line),
                    b"dist" | b"/dist" | b"dist/" | b"/dist/"
                )
            }) {
                return Ok(());
            }
            if !content.is_empty() && !content.ends_with(b"\n") {
                content.push(b'\n');
            }
        }
        content.extend_from_slice(b"/dist/\n");
        root.insert(
            ".gitignore".into(),
            (mode, "blob".into(), self.helper_blob(repo, &content)?),
        );
        Ok(())
    }

    pub(super) fn package_source_tree(
        &self,
        repo: &Path,
        tree: &str,
        package: &str,
    ) -> Result<String> {
        let mut entries = self.delivery_tree_entries(repo, Some(tree))?;
        let mut parents = Vec::new();
        if package != "." {
            for part in package.split('/') {
                let child = entries
                    .get(part)
                    .filter(|row| row.1 == "tree")
                    .ok_or_else(|| err("invalid_params", "委托的领域包源码目录缺失"))?;
                let next = self.delivery_tree_entries(repo, Some(&child.2))?;
                parents.push((entries, part));
                entries = next;
            }
        }
        require(
            entries
                .get("domain.json")
                .is_some_and(|row| matches!(row.0.as_str(), "100644" | "100755")),
            "委托源码目录需要 domain.json 普通文件",
        )?;
        for (name, mode, bytes) in [
            ("build.sh", "100755", SCRIPT),
            ("BUILD.md", "100644", GUIDE),
        ] {
            if !entries.contains_key(name) {
                entries.insert(
                    name.into(),
                    (mode.into(), "blob".into(), self.helper_blob(repo, bytes)?),
                );
            }
        }
        while let Some((mut parent, part)) = parents.pop() {
            parent.insert(
                part.into(),
                (
                    "040000".into(),
                    "tree".into(),
                    self.delivery_write_tree(repo, &entries)?,
                ),
            );
            entries = parent;
        }
        self.ignore_package_output(repo, &mut entries)?;
        self.delivery_write_tree(repo, &entries)
    }
}
