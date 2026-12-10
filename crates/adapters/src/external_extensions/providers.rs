use super::*;
use devdesk_core::ports::FrozenResourceLease;
use devdesk_core::{CoreInputProvider, WorkspaceLeaseProvider};

pub(super) fn input_provider(
    extension: Arc<ExternalProcessExtension>,
    name: &str,
) -> Arc<dyn CoreInputProvider> {
    Arc::new(Input {
        name: name.to_owned(),
        extension,
    })
}

pub(super) fn workspace_provider(
    extension: Arc<ExternalProcessExtension>,
    reference: &str,
) -> Arc<dyn WorkspaceLeaseProvider> {
    Arc::new(Leases {
        reference: reference.to_owned(),
        extension,
    })
}

struct Input {
    name: String,
    extension: Arc<ExternalProcessExtension>,
}

impl CoreInputProvider for Input {
    fn validate_selection(&self, selection: &Value) -> Result<()> {
        self.extension.call(
            "extension.core_input.validate",
            json!({"name": self.name, "selection": selection}),
            CALL_TIMEOUT,
            None,
        )?;
        Ok(())
    }

    fn provide(&self, input: &Value, selection: Option<&Value>) -> Result<Value> {
        self.extension.call(
            "extension.core_input.provide",
            json!({"name": self.name, "input": input, "selection": selection}),
            CALL_TIMEOUT,
            None,
        )
    }
}

struct Leases {
    reference: String,
    extension: Arc<ExternalProcessExtension>,
}

fn verified_mount(base: &Path, response: &Value) -> Result<PathBuf> {
    let path = response["path"]
        .as_str()
        .ok_or_else(|| err("extension_failed", "工作区扩展没有返回挂载路径"))?;
    let base = base.canonicalize().map_err(storage)?;
    let path = base.join(path).canonicalize().map_err(storage)?;
    if !path.starts_with(base) || !path.is_dir() {
        return Err(err(
            "permission_denied",
            "工作区扩展返回的挂载路径不在已授权范围内",
        ));
    }
    Ok(path)
}

impl WorkspaceLeaseProvider for Leases {
    fn extension_id(&self) -> &str {
        &self.reference
    }

    fn mount_read_only(
        &self,
        root: &Path,
        lease: &FrozenResourceLease,
        payload: &Value,
        metadata_dir: &Path,
    ) -> Result<PathBuf> {
        let base = metadata_dir.canonicalize().map_err(storage)?;
        let bridge = self.extension.launch(Some(&base))?;
        let response = bridge.rpc(
            "extension.workspace.mount_read_only",
            json!({"root":root,"lease":lease,"payload":payload,"metadata_dir":base}),
            CALL_TIMEOUT,
            |_, _| Err(err("permission_denied", "工作区调用没有状态权限")),
        )?;
        verified_mount(metadata_dir, &response)
    }

    fn mount_writable(
        &self,
        root: &Path,
        lease: &FrozenResourceLease,
        payload: &Value,
    ) -> Result<PathBuf> {
        require(lease.exclusive_write, "工作区扩展需要独占写入租约")?;
        require(
            is_ext_ident(&lease.handle.project_id),
            "工作区租约的项目 ID 无效",
        )?;
        let root = root.canonicalize().map_err(storage)?;
        let mut base = root.clone();
        for component in [
            "external-workspaces",
            &self.extension.id,
            &lease.handle.project_id,
        ] {
            base.push(component);
            match fs::create_dir(&base) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(storage(error)),
            }
            reject_symlink(&base)?;
        }
        let base = base.canonicalize().map_err(storage)?;
        require(base.starts_with(&root), "工作区扩展的授权目录越界")?;
        let bridge = self.extension.launch(Some(&base))?;
        let response = bridge.rpc(
            "extension.workspace.mount_writable",
            json!({"root":base,"lease":lease,"payload":payload}),
            CALL_TIMEOUT,
            |_, _| Err(err("permission_denied", "工作区调用没有状态权限")),
        )?;
        verified_mount(&base, &response)
    }

    fn repair_relocated(
        &self,
        _host: &Path,
        old_root: &Path,
        new_root: &Path,
        payload: &Value,
    ) -> Result<()> {
        let Some(owned_slots) = payload["relocated"]
            .as_array()
            .filter(|slots| !slots.is_empty())
        else {
            return Ok(());
        };
        self.extension.call(
            "extension.workspace.repair_relocated",
            json!({"old_root":old_root,"new_root":new_root,"resources":owned_slots}),
            CALL_TIMEOUT,
            None,
        )?;
        Ok(())
    }
}
