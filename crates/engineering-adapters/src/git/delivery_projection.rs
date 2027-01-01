//! Construct a code-only commit without checking out, editing, or advancing the
//! source Feature, its Tasks, or main. No remote effect happens here.
mod package_source;
use super::*;
use std::collections::{BTreeMap, BTreeSet};

type TreeEntries = BTreeMap<String, (String, String, String)>;
impl CliGit {
    pub(super) fn resolved_checkpoint_tree(
        &self,
        repo: &Path,
        staged_tree: &str,
        resolution: &DeliveryConflictResolution,
    ) -> Result<String> {
        let source = &resolution.source_revision;
        let target = &resolution.target_revision;
        require(
            valid_oid(source)
                && valid_oid(target)
                && source != target
                && !resolution.paths.is_empty()
                && resolution.paths.len() <= 32
                && resolution
                    .paths
                    .iter()
                    .all(|path| devdesk_engineering::test_relative_path(path)),
            "冲突封存需要确切的源、目标及冲突路径",
        )?;
        let staged = self.output(
            repo,
            &[
                "commit-tree",
                staged_tree,
                "-p",
                source,
                "-m",
                "DevDesk staged conflict repair",
            ],
        )?;
        let merge = self.git(
            repo,
            &[
                "merge-tree",
                "--write-tree",
                "--name-only",
                "-z",
                target,
                &staged,
            ],
            None,
        )?;
        require(matches!(merge.code, 0 | 1), "无法在冻结目标上封存冲突返工")?;
        let mut entries = merge.stdout.split(|byte| *byte == 0);
        let mut tree = entries
            .next()
            .and_then(|entry| std::str::from_utf8(entry).ok())
            .filter(|oid| valid_oid(oid))
            .ok_or_else(|| err("adapter_contract", "冲突封存缺少合并 tree"))?
            .to_owned();
        if merge.code == 1 {
            let mut found = false;
            for entry in entries.take_while(|entry| !entry.is_empty()) {
                found = true;
                let path = std::str::from_utf8(entry).map_err(storage)?;
                require(
                    resolution.paths.iter().any(|frozen| frozen == path),
                    "候选有未评估的冲突路径",
                )?;
                // Only overlay the Agent's resolution of an assessed path.
                // Git's merge tree carries the unaffected changes from both sides.
                tree = self.restore_validation_path(
                    repo,
                    &tree,
                    Some(staged_tree),
                    &path.split('/').collect::<Vec<_>>(),
                )?;
            }
            require(found, "冲突封存缺少可核对的冲突路径")?;
        }
        Ok(tree)
    }

    pub(super) fn delivery_merge_tree(
        &self,
        repo: &Path,
        merge_source: &str,
        original_source: &str,
        target: &str,
    ) -> Result<String> {
        require(
            valid_oid(merge_source) && valid_oid(target),
            "试合并需要固定的源和目标 SHA",
        )?;
        let result = self.git(
            repo,
            &[
                "merge-tree",
                "--write-tree",
                "--name-only",
                "-z",
                target,
                merge_source,
            ],
            None,
        )?;
        let mut records = result.stdout.split(|b| *b == 0);
        let tree = records
            .next()
            .and_then(|raw| std::str::from_utf8(raw).ok())
            .filter(|tree| valid_oid(tree));
        if result.code == 1 && tree.is_some() {
            let paths = records
                .take_while(|raw| !raw.is_empty())
                .collect::<Vec<_>>();
            let files = paths
                .iter()
                .map(|raw| {
                    let Some(path) = std::str::from_utf8(raw)
                        .ok()
                        .filter(|path| devdesk_engineering::test_relative_path(path))
                    else {
                        return json!({"unreadable_path":true});
                    };
                    let difference = self
                        .git(
                            repo,
                            &[
                                "diff",
                                "--no-ext-diff",
                                "--no-textconv",
                                "--no-renames",
                                target,
                                merge_source,
                                "--",
                                &format!(":(literal){path}"),
                            ],
                            None,
                        )
                        .ok()
                        .and_then(|diff| {
                            (diff.code == 0)
                                .then(|| String::from_utf8(diff.stdout).ok())
                                .flatten()
                        });
                    json!({"path":path,"target_to_source_diff":difference})
                })
                .collect::<Vec<_>>();
            return Err(err(
                "delivery_conflict",
                "源和目标存在 Git 冲突，需由 Software Architect 判断返工范围",
            )
            .technical_not_applied()
            .with_context(
                "delivery_conflict",
                json!({
                    "source_revision":original_source,"target_revision":target,
                    "files":files,
                }),
            ));
        }
        require(result.code == 0, "Git 未能完成试合并")?;
        tree.map(str::to_owned)
            .ok_or_else(|| err("adapter_contract", "试合并缺少 tree"))
    }
    fn delivery_tree_entries(&self, repo: &Path, tree: Option<&str>) -> Result<TreeEntries> {
        let Some(tree) = tree else {
            return Ok(BTreeMap::new());
        };
        let output = self.git(repo, &["ls-tree", "-z", tree], None)?;
        require(output.code == 0, "交付 tree 读取未完成")?;
        let mut entries = BTreeMap::new();
        for raw in output.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let text = std::str::from_utf8(raw).map_err(storage)?;
            let (metadata, name) = text
                .split_once('\t')
                .ok_or_else(|| err("adapter_contract", "tree 条目缺少名称"))?;
            let fields: Vec<_> = metadata.split_whitespace().collect();
            require(
                fields.len() == 3 && valid_oid(fields[2]) && !name.contains('/'),
                "tree 条目无效",
            )?;
            entries.insert(
                name.into(),
                (fields[0].into(), fields[1].into(), fields[2].into()),
            );
        }
        Ok(entries)
    }
    fn delivery_write_tree(&self, repo: &Path, entries: &TreeEntries) -> Result<String> {
        let mut input = vec![];
        for (name, (mode, kind, sha)) in entries {
            input.extend_from_slice(format!("{mode} {kind} {sha}\t{name}\0").as_bytes());
        }
        let out = self.git(repo, &["mktree", "-z"], Some(input))?;
        require(out.code == 0, "交付 tree 构建未确认")?;
        let sha = String::from_utf8(out.stdout)
            .map_err(storage)?
            .trim()
            .to_owned();
        require(valid_oid(&sha), "交付 tree 身份无效")?;
        Ok(sha)
    }
    fn restore_validation_path(
        &self,
        repo: &Path,
        tree: &str,
        baseline: Option<&str>,
        parts: &[&str],
    ) -> Result<String> {
        let mut entries = self.delivery_tree_entries(repo, Some(tree))?;
        let original = self.delivery_tree_entries(repo, baseline)?;
        let key = parts[0];
        if parts.len() == 1 {
            entries.remove(key);
            if let Some(value) = original.get(key) {
                entries.insert(key.into(), value.clone());
            }
        } else {
            for rows in [&entries, &original] {
                require(
                    rows.get(key).is_none_or(|row| row.1 == "tree"),
                    "验证材料父路径与正式文件冲突",
                )?;
            }
            let empty = self.delivery_write_tree(repo, &BTreeMap::new())?;
            let child = entries
                .get(key)
                .map_or(empty.as_str(), |row| row.2.as_str());
            let base_child = original.get(key).map(|row| row.2.as_str());
            let next = self.restore_validation_path(repo, child, base_child, &parts[1..])?;
            if next == empty {
                entries.remove(key);
            } else {
                entries.insert(key.into(), ("040000".into(), "tree".into(), next));
            }
        }
        self.delivery_write_tree(repo, &entries)
    }
    fn add_file(
        &self,
        repo: &Path,
        tree: Option<&str>,
        blob: &str,
        parts: &[&str],
    ) -> Result<String> {
        let mut entries = self.delivery_tree_entries(repo, tree)?;
        let row = if let [_] = parts {
            ("100644".into(), "blob".into(), blob.to_owned())
        } else {
            let child = entries.get(parts[0]);
            require(
                child.is_none_or(|row| row.1 == "tree"),
                "接口占位的父路径不是目录",
            )?;
            let child = child.map(|row| row.2.as_str());
            let next = self.add_file(repo, child, blob, &parts[1..])?;
            ("040000".into(), "tree".into(), next)
        };
        entries.insert(parts[0].into(), row);
        self.delivery_write_tree(repo, &entries)
    }
    /// The exact tree a test request runs on: the candidate itself, or the
    /// requested baseline carrying the candidate's sealed independent tests.
    /// The commit has no reference and always gets the same identity.
    pub(crate) fn tested_revision(&self, request: &TestRequest) -> Result<String> {
        let Some(baseline) = request.baseline.as_ref().filter(|b| !b.sealed) else {
            return Ok(request.candidate.clone());
        };
        let context = request
            .code
            .as_ref()
            .ok_or_else(|| err("blocked", "基线测试缺少代码来源"))?;
        let owner = &context.source.owner;
        let prefix = format!("tests/.devdesk/{owner}/");
        require(
            valid_oid(&baseline.revision)
                && valid_oid(&request.candidate)
                && uuid::Uuid::parse_str(owner).is_ok()
                && request
                    .recipe
                    .as_ref()
                    .is_some_and(|recipe| recipe.files.iter().all(|f| f.starts_with(&prefix))),
            "基线测试只能运行本任务封存的独立测试",
        )?;
        let repo = self.context(context)?;
        let revision = &baseline.revision;
        let mut source = self.output(
            &repo,
            &["rev-parse", "--verify", &format!("{revision}^{{tree}}")],
        )?;
        for interface in &baseline.interfaces {
            interface.validate()?;
            let present = self.output(
                &repo,
                &[
                    "ls-tree",
                    "--full-tree",
                    revision,
                    "--",
                    &format!(":(literal){}", interface.path),
                ],
            )?;
            if present.is_empty() {
                let js_is_module = interface.path.ends_with(".js")
                    && self.checkpoint_js_uses_modules(&repo, revision, &interface.path)?;
                let blob = self.helper_blob(&repo, interface.source(js_is_module)?.as_bytes())?;
                let parts: Vec<_> = interface.path.split('/').collect();
                source = self.add_file(&repo, Some(&source), &blob, &parts)?;
            }
        }
        let tree = self.restore_validation_path(
            &repo,
            &source,
            Some(&format!("{}^{{tree}}", request.candidate)),
            &["tests", ".devdesk", owner],
        )?;
        let identity = "DevDesk <devdesk@localhost> 0 +0000";
        let commit = format!(
            "tree {tree}\nparent {revision}\nauthor {identity}\ncommitter {identity}\n\nDevDesk baseline test\n"
        );
        let written = self.git(
            &repo,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            Some(commit.into_bytes()),
        )?;
        let revision = String::from_utf8(written.stdout)
            .map_err(storage)?
            .trim()
            .to_owned();
        require(
            written.code == 0 && valid_oid(&revision),
            "基线测试提交未写入",
        )?;
        Ok(revision)
    }
    /// Whether a candidate still has what one merged child changed.
    ///
    /// The target and later children may have changed the same files, so a file that differs from
    /// the child's version is judged by a three-way merge: bringing the child's change to the
    /// candidate once more must change nothing.
    pub(super) fn preserved_change_set(
        &self,
        context: &RepositoryContext,
        base: &str,
        revision: &str,
        candidate: &str,
        projection: &DeliveryProjection,
    ) -> Result<Option<PreservedChanges>> {
        let source = &projection.source_revision;
        require(
            [base, revision, candidate, source]
                .into_iter()
                .all(valid_oid),
            "候选文件核对需要确切 SHA",
        )?;
        let repo = self.context(context)?;
        let excluded = |path: &String| {
            projection.validation_paths.iter().any(|excluded| {
                path.strip_prefix(excluded)
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
            })
        };
        let changed: Vec<_> = self
            .differing_paths(&repo, base, revision)?
            .into_iter()
            .filter(|path| !excluded(path))
            .collect();
        if changed.is_empty() {
            return Ok(None);
        }
        let in_candidate = self.differing_paths(&repo, revision, candidate)?;
        let (moved, identical): (Vec<_>, Vec<_>) = changed
            .into_iter()
            .partition(|path| in_candidate.contains(path));
        let mut result = PreservedChanges {
            identical: identical.len(),
            ..Default::default()
        };
        if moved.is_empty() {
            return Ok(Some(result));
        }
        let (again, conflicts) = self.change_again(&repo, base, revision, candidate)?;
        let missing = self.differing_paths(&repo, candidate, &again)?;
        let later = self.differing_paths(&repo, revision, source)?;
        for path in moved {
            let kind = if conflicts.contains(&path) {
                &mut result.rewritten
            } else if missing.contains(&path) {
                &mut result.differing
            } else if later.contains(&path) {
                &mut result.changed_later
            } else {
                &mut result.merged_with_target
            };
            kind.push(path);
        }
        Ok(Some(result))
    }

    /// The candidate after the change `base..revision` is merged into it once more, and the files
    /// where something else was written at the same place.
    fn change_again(
        &self,
        repo: &Path,
        base: &str,
        revision: &str,
        candidate: &str,
    ) -> Result<(String, BTreeSet<String>)> {
        let from = format!("--merge-base={base}");
        let arguments = [
            "-c",
            "merge.renames=false",
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
            &from,
            candidate,
            revision,
        ];
        let merged = self.git(repo, &arguments, None)?;
        require(matches!(merged.code, 0 | 1), "子流程改动无法与候选核对")?;
        let output = String::from_utf8(merged.stdout).map_err(storage)?;
        let mut records = output.split('\0').filter(|record| !record.is_empty());
        let tree = records
            .next()
            .filter(|tree| valid_oid(tree))
            .ok_or_else(|| err("adapter_contract", "Git 没有返回合并结果"))?;
        Ok((tree.to_owned(), records.map(str::to_owned).collect()))
    }

    fn differing_paths(&self, repo: &Path, from: &str, to: &str) -> Result<BTreeSet<String>> {
        let arguments = ["diff", "--name-only", "--no-renames", "-z", from, to, "--"];
        let found = self.git(repo, &arguments, None)?;
        require(found.code == 0, "变更路径无法完整读取")?;
        let paths = String::from_utf8(found.stdout).map_err(storage)?;
        let paths = paths.split('\0').filter(|path| !path.is_empty());
        Ok(paths.map(str::to_owned).collect())
    }

    pub(super) fn project_delivery(
        &self,
        context: &RepositoryContext,
        projection: &DeliveryProjection,
        operation: &str,
    ) -> Result<String> {
        projection.validate()?;
        require(
            context.target.owner == context.project
                && context.target.branch == context.workspace.mainline
                && DeliveryBranch::is(&context.source.branch, WorkspaceSlotKind::Primary),
            "仅 Feature 到项目主干可生成交付投影",
        )?;
        let repo = self.context(context)?;
        self.operation(
            &context.project,
            operation,
            &json!({"kind":"delivery_projection","context":context,"projection":projection}),
        )?;
        let reference = format!("refs/devdesk/delivery-projections/{operation}");
        if let Some(revision) = self.existing_ref(&repo, &reference)? {
            require(
                self.commit_parents(context, &revision)?
                    == vec![projection.target_revision.clone()],
                "原交付投影父提交不符",
            )?;
            return Ok(revision);
        }
        let mut tree = self.commit_tree(context, &projection.source_revision)?;
        for path in &projection.validation_paths {
            tree = self.restore_validation_path(
                &repo,
                &tree,
                None,
                &path.split('/').collect::<Vec<_>>(),
            )?;
        }
        // Strip workflow files before merging, so parallel validation outputs
        // cannot cause irrelevant merge conflicts. Real code conflicts remain.
        let source = self.output(
            &repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                &projection.source_revision,
                "-m",
                "DevDesk filtered delivery source",
            ],
        )?;
        let mut merged_tree = self.delivery_merge_tree(
            &repo,
            &source,
            &projection.source_revision,
            &projection.target_revision,
        )?;
        for path in &projection.validation_paths {
            merged_tree = self.restore_validation_path(
                &repo,
                &merged_tree,
                None,
                &path.split('/').collect::<Vec<_>>(),
            )?;
        }
        if let Some(path) = &projection.domain_package_path {
            merged_tree = self.package_source_tree(&repo, &merged_tree, path)?;
        }
        let message = format!(
            "DevDesk code delivery {operation}\n\nSource: {}\nTarget: {}\nValidation paths: {}",
            projection.source_revision,
            projection.target_revision,
            serde_json::to_string(&projection.validation_paths).map_err(storage)?
        );
        let revision = self.output(
            &repo,
            &[
                "commit-tree",
                &merged_tree,
                "-p",
                &projection.target_revision,
                "-m",
                &message,
            ],
        )?;
        self.output(
            &repo,
            &[
                "update-ref",
                &reference,
                &revision,
                &"0".repeat(revision.len()),
            ],
        )?;
        Ok(revision)
    }
}
