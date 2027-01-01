//! Materializes worker workspace leases before constructing a container.
use super::*;

pub(super) fn prepare(
    root: &Path,
    request: &SessionStart,
    policy: ToolPolicy,
    writable_paths: &[String],
    metadata: &Path,
    private_work: PathBuf,
) -> Result<PathBuf> {
    let writer = policy != ToolPolicy::ReadOnly && request.configured_task.is_some();
    let Some(lease) = &request.workspace else {
        return Ok(private_work);
    };
    require(
        lease.operation_id == request.execution.operation_id
            && lease.session_id == request.session.id
            && request.session.project_id.as_deref() == Some(lease.handle.project_id.as_str())
            && lease.exclusive_write == writer,
        "工作区资源租约不属于此 worker 或超出权限范围",
    )?;
    match &lease.handle.source {
        FrozenResourceSource::Artifact { id } => {
            let artifact = lease
                .artifact
                .as_ref()
                .ok_or_else(|| err("storage", "封存资源缺少原记录"))?;
            require(
                artifact.id == *id
                    && artifact.sha256 == lease.handle.version
                    && writable_paths.is_empty()
                    && policy == ToolPolicy::ReadOnly,
                "封存资源租约的原版本或只读权限不符",
            )?;
            let files = FileArtifacts::new(PathBuf::from(&request.project_root));
            let body = files.read(artifact)?;
            write_private(&private_work.join("artifact"), &body)?;
            Ok(private_work)
        }
        FrozenResourceSource::ExtensionWorkspace {
            extension, payload, ..
        } => {
            let provider = devdesk_core::workspace_lease_provider(extension)?;
            if !writer {
                let parent = metadata.join(format!("view-{}", request.execution.operation_id));
                private_dir(&parent)?;
                provider.mount_read_only(root, lease, payload, &parent)
            } else {
                require(
                    request.configured_task.is_some(),
                    "工作区写入需要 Workflow 步骤的冻结任务与权限范围",
                )?;
                provider
                    .mount_writable(root, lease, payload)
                    .map_err(|error| {
                        if error.execution_failure.is_some() {
                            error
                        } else {
                            error.technical_not_applied()
                        }
                    })
            }
        }
    }
}

/// The history a writer compares its work with, where the workspace has one.
pub(super) fn history(
    root: &Path,
    request: &SessionStart,
    metadata: &Path,
) -> Result<Option<devdesk_core::WorkspaceHistory>> {
    let Some(lease) = request.workspace.as_ref().filter(|l| l.exclusive_write) else {
        return Ok(None);
    };
    let FrozenResourceSource::ExtensionWorkspace {
        extension, payload, ..
    } = &lease.handle.source
    else {
        return Ok(None);
    };
    // Removed with the other views of this operation.
    let parent = metadata.join(format!("view-{}", request.execution.operation_id));
    private_dir(&parent)?;
    devdesk_core::workspace_lease_provider(extension)?.workspace_history(root, payload, &parent)
}

/// Runtime configuration any Harness may ask to hide. The one list both the mountpoints and
/// the container mounts are checked against.
pub(crate) fn allowed_protected_paths() -> Vec<String> {
    devdesk_core::protected_workspace_paths(
        &[
            ".codex",
            ".agents",
            ".minimax",
            ".mcp.json",
            ".zcode",
            "zcode.json",
            ".claude",
        ],
        None,
    )
}

/// Only an already acquired workspace lease or worker-owned view may get mountpoints.
pub(super) fn materialize_protected(root: &Path, permissions: &ExecutionPermissions) -> Result<()> {
    let allowed = allowed_protected_paths();
    for leaf in &permissions.isolation.protected_metadata {
        require(allowed.contains(leaf), "受保护元数据路径不合法")?;
        let target = root.join(leaf);
        reject_symlink(&target)?;
        if !target.exists() && !matches!(leaf.as_str(), ".mcp.json" | "zcode.json") {
            fs::create_dir(&target).map_err(storage)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct WorkspaceProbe;

    impl devdesk_core::WorkspaceLeaseProvider for WorkspaceProbe {
        fn extension_id(&self) -> &'static str {
            "engineering.git/1"
        }

        fn mount_read_only(
            &self,
            _root: &Path,
            _lease: &ports::FrozenResourceLease,
            _payload: &Value,
            _metadata_dir: &Path,
        ) -> Result<PathBuf> {
            panic!("writer should mount the verified worktree")
        }

        fn mount_writable(
            &self,
            root: &Path,
            lease: &ports::FrozenResourceLease,
            payload: &Value,
        ) -> Result<PathBuf> {
            let revision = payload["revision"].as_str().unwrap_or_default();
            let owner = payload["context"]["source"]["owner"]
                .as_str()
                .unwrap_or_default();
            let project = payload["context"]["project"].as_str().unwrap_or_default();
            let worktree = payload["context"]["source"]["worktree"]
                .as_str()
                .unwrap_or_default();
            require(
                revision == lease.handle.version
                    && owner == lease.handle.owner_id
                    && project == lease.handle.project_id,
                "代码租约与原资源不符",
            )?;
            assert_eq!(Path::new(worktree), root.join("task"));
            assert_eq!(owner, "task");
            assert_eq!(revision, "a".repeat(40));
            Ok(PathBuf::from(worktree))
        }
    }

    #[test]
    fn chunked_workflow_input_mounts_the_authorized_task_worktree() {
        let root = tempfile::tempdir().unwrap();
        devdesk_core::register_workspace_lease_provider(Arc::new(WorkspaceProbe));
        let revision = "a".repeat(40);
        let task = json!({
            "renderer_version":"fixture","source":{"execution_id":"step"},
            "authorization":{"workspace_input":"workspace"},
            "inputs":{"workspace":{"complete":false,"total_bytes":44000,"source_output_id":"sealed-output"}}
        });
        let mut request: SessionStart = serde_json::from_value(json!({
            "session":{"id":"session","owner_id":"project","project_id":"project","agent":"agent",
                "harness":"fixture","sandbox":"fixture","origin":"external"},
            "agent":{"id":"agent","family":"agent","name":"Fixture","version":1,"body":""},
            "skills":[],"documents":[],
            "execution":{"id":"execution","kind":"harness","session_id":"session",
                "operation_id":"operation","image_digest":"fixture","status":"prepared","writer_revoked":false},
            "project_root":root.path(),
            "configured_task":{"renderer_version":"fixture","turn_id":"turn","agent_revision_id":"agent",
                "source":task["source"],"task":task,"rendered_input":task.to_string(),
                "digest":configuration_hash(&task)},
            "workspace":{"operation_id":"operation","session_id":"session","exclusive_write":true,
                "handle":{"project_id":"project","owner_id":"task","version":revision,
                    "source":{"kind":"extension_workspace","extension":"engineering.git/1","workspace_kind":"git_worktree","payload":{"revision":revision,"context":{
                        "project":"project","origin":"external",
                        "source":{"owner":"task","branch":"task","worktree":root.path().join("task")},
                        "target":{"owner":"project","branch":"main","worktree":root.path().join("main")},
                        "workspace":{"repository":"fixture/repo","path":root.path(),"mainline":"main"}
                    }}}}}
        })).unwrap();
        let mount = |r: &SessionStart| {
            prepare(
                root.path(),
                r,
                ToolPolicy::WorkspaceWrite,
                &[".".into()],
                root.path(),
                root.path().join("private"),
            )
        };
        assert_eq!(mount(&request).unwrap(), root.path().join("task"));
        let lease = request.workspace.as_mut().unwrap();
        lease.handle.project_id = "other-project".into();
        assert!(mount(&request).is_err());
        let lease = request.workspace.as_mut().unwrap();
        lease.handle.project_id = "project".into();
        lease.handle.version = "b".repeat(40);
        assert!(mount(&request).is_err());
    }

    #[test]
    fn artifact_workspace_requires_exact_read_only_lease_and_sealed_bytes() {
        let root = tempfile::tempdir().unwrap();
        let files = FileArtifacts::new(root.path().to_path_buf());
        let artifact = files
            .seal_scoped(
                &MaterialOwner::Project {
                    id: "project".into(),
                },
                "deliveries",
                "{\"text\":\"proof\"}",
            )
            .unwrap();
        let mut request: SessionStart = serde_json::from_value(json!({
            "session":{"id":"session","owner_id":"project","project_id":"project","agent":"agent",
                "harness":"fixture","sandbox":"fixture","origin":"external"},
            "agent":{"id":"agent","family":"agent","name":"Fixture","version":1,"body":""},
            "skills":[],"documents":[],
            "execution":{"id":"execution","kind":"harness","session_id":"session",
                "operation_id":"operation","image_digest":"fixture","status":"prepared","writer_revoked":false},
            "project_root":root.path(),
            "workspace":{"operation_id":"operation","session_id":"session","artifact":artifact,
                "handle":{"project_id":"project","owner_id":"document","version":artifact.sha256,
                    "source":{"kind":"artifact","id":artifact.id}}}
        })).unwrap();
        let work = root.path().join("work");
        private_dir(&work).unwrap();
        let mounted = prepare(
            root.path(),
            &request,
            ToolPolicy::ReadOnly,
            &[],
            root.path(),
            work.clone(),
        )
        .unwrap();
        assert_eq!(
            fs::read(mounted.join("artifact")).unwrap(),
            b"{\"text\":\"proof\"}"
        );
        assert!(
            prepare(
                root.path(),
                &request,
                ToolPolicy::WorkspaceWrite,
                &[],
                root.path(),
                work.clone()
            )
            .is_err()
        );

        request.execution.operation_id = "different".into();
        assert!(
            prepare(
                root.path(),
                &request,
                ToolPolicy::ReadOnly,
                &[],
                root.path(),
                work.clone()
            )
            .is_err()
        );
        request.execution.operation_id = "operation".into();
        fs::write(
            files.checked_path(&artifact.relative_path).unwrap(),
            b"tampered",
        )
        .unwrap();
        assert!(
            prepare(
                root.path(),
                &request,
                ToolPolicy::ReadOnly,
                &[],
                root.path(),
                work
            )
            .is_err()
        );
    }
}
