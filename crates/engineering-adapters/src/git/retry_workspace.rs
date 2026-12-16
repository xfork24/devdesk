//! Only registered, private execution slots can be rotated. Keep the old
//! worktree (including its index, ignored and untracked files) as an archive.
//! The workflow input continues to refer to the same immutable slot.
use super::*;

impl CliGit {
    pub(super) fn restore_private_worktree(
        &self,
        c: &RepositoryContext,
        revision: &str,
        execution: &str,
    ) -> Result<()> {
        checked_uuid(execution)?;
        let repo = self.context(c)?;
        let project = self.project(&c.project)?;
        let path = Path::new(&c.source.worktree);
        self.check_worktree_location(&project, path)?;
        let kind = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let branch = &c.source.branch;
        require(
            matches!(kind, "features" | "tasks")
                && path.file_name().and_then(|s| s.to_str()) == Some(&c.source.owner)
                && branch == &format!("devdesk/{kind}/{}", c.source.owner)
                && c.target.worktree != c.source.worktree
                && c.target.branch != *branch
                && valid_oid(revision)
                && self.oid(&repo, revision)? == revision,
            "仅可恢复归属明确的私有执行工作区",
        )?;
        let archives = project.join("execution/retry-archives");
        reject_symlink(&archives)?;
        fs::create_dir_all(&archives).map_err(storage)?;
        let _lease = GitLease::acquire(
            &archives.join(format!("{}.lock", c.source.owner)),
            "工作区正在恢复",
        )?;
        let saved = archives.join(execution);
        reject_symlink(&saved)?;
        let archive = saved.to_string_lossy();
        let backup = format!("devdesk/retry-archives/{execution}");
        let reference = format!("refs/heads/{branch}");
        if path.exists() {
            self.verify_worktree(&repo, path, branch)?;
            if self.validate_working_view(c, revision, false).is_ok() {
                return Ok(());
            }
            require(!saved.exists(), "重试启动后工作区再次发生变化")?;
        }
        // Prevent --force (needed for a missing registered directory) from
        // checking out a branch already in use at any other location.
        let list = self.output(&repo, &["worktree", "list", "--porcelain", "-z"])?;
        for entry in list.split("\0\0") {
            if entry
                .split('\0')
                .any(|v| v.strip_prefix("branch ") == Some(&reference))
            {
                let location = entry
                    .split('\0')
                    .next()
                    .and_then(|v| v.strip_prefix("worktree "));
                require(
                    location == Some(&c.source.worktree) || location == Some(&archive),
                    "原分支正在其他工作区使用",
                )?;
            }
        }
        self.operation(
            &c.project,
            execution,
            &json!({"kind":"retry_workspace","context":c,
            "revision":revision,"archive":archive}),
        )?;
        if path.exists() {
            self.output(
                &repo,
                &["worktree", "move", "--", &c.source.worktree, &archive],
            )?;
        }
        if saved.exists() {
            let name = self.output(&saved, &["symbolic-ref", "--quiet", "HEAD"])?;
            if name == reference {
                self.verify_worktree(&repo, &saved, branch)?;
                // Rename only the private branch in the archived worktree.
                // Its commit and pending files both remain reachable.
                self.output(&saved, &["branch", "-m", &backup])?;
            }
            self.verify_worktree(&repo, &saved, &backup)?;
        }
        if let Some(head) = self.existing_ref(&repo, &reference)? {
            require(head == revision, "原分支已有新提交，保留原分支")?;
        } else {
            self.output(
                &repo,
                &[
                    "update-ref",
                    &reference,
                    revision,
                    &"0".repeat(revision.len()),
                ],
            )?;
        }
        require(!path.exists(), "工作区路径已重新占用")?;
        self.output(
            &repo,
            &[
                "worktree",
                "add",
                "--force",
                "--",
                &c.source.worktree,
                branch,
            ],
        )?;
        self.validate_working_view(c, revision, false)
    }
}
