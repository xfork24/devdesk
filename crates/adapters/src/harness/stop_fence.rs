//! Durable ordering between cold provider startup and a stop already authorized
//! by the kernel. A fence forbids another open. It is never a stop receipt.
use super::*;
use std::sync::{MutexGuard, TryLockError};

fn path(base: &Path, operation: &str) -> Result<PathBuf> {
    require(
        uuid::Uuid::parse_str(operation).is_ok(),
        "worker 操作身份无效",
    )?;
    let parent = base.join("coordinator");
    reject_symlink(&parent)?;
    let path = parent.join(format!("{operation}.stop-fence.json"));
    reject_symlink(&path)?;
    Ok(path)
}

pub(super) fn allow_open(base: &Path, operation: &str) -> Result<()> {
    if path(base, operation)?.try_exists().map_err(storage)? {
        return Err(
            err("worker_revoked", "原 worker 操作已永久撤销，不能再次打开").technical_not_applied(),
        );
    }
    Ok(())
}

fn persist(base: &Path, session: &str, operation: &str) -> Result<()> {
    let fence = path(base, operation)?;
    let dir = base.join("coordinator");
    private_dir(&dir)?;
    let payload = serde_json::to_vec(&json!({"session_id":session,"operation_id":operation}))
        .map_err(storage)?;
    // Publish a complete file without clobbering a prior or concurrent fence.
    let staged = dir.join(format!(".{}.stop-fence.tmp", uuid::Uuid::new_v4()));
    write_private(&staged, &payload)?;
    let published = fs::hard_link(&staged, &fence);
    fs::remove_file(&staged).map_err(storage)?;
    if let Err(error) = published {
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(storage(error));
        }
        reject_symlink(&fence)?;
        require(
            fs::read(&fence).map_err(storage)? == payload,
            "停止围栏身份不符",
        )?;
    }
    fs::File::open(&dir)
        .and_then(|f| f.sync_all())
        .map_err(storage)
}

impl RuntimeWorkers {
    pub(super) fn fence_and_lock<'a>(
        &self,
        s: &Session,
        e: &RuntimeExecution,
        cell: &'a Cell,
    ) -> Result<(PathBuf, MutexGuard<'a, Option<Worker>>)> {
        require(
            e.session_id == s.id && uuid::Uuid::parse_str(&e.operation_id).is_ok(),
            "停止操作身份不符",
        )?;
        self.cancel_start(&s.id, &e.operation_id)?;
        let base = self.location(s)?;
        // Never wait behind slow startup before recording revocation. The cell
        // is still required before stopping or examining the actual writer.
        persist(&base, &s.id, &e.operation_id)?;
        Ok((base, cell.lock().map_err(storage)?))
    }

    pub(super) fn restore_prepared_fence(&self, s: &Session, e: &RuntimeExecution) -> Result<()> {
        self.restore_if_absent(s, e, |base| {
            let sandbox = DockerSandbox::new(base.parent().unwrap().parent().unwrap())?;
            Ok(sandbox.inspect(&e.operation_id)?.is_none())
        })
    }

    fn restore_if_absent(
        &self,
        s: &Session,
        e: &RuntimeExecution,
        no_container: impl FnOnce(&Path) -> Result<bool>,
    ) -> Result<()> {
        require(
            s.id == e.session_id
                && e.kind == RuntimeExecutionKind::Harness
                && e.status == Status::Prepared
                && !e.writer_revoked
                && e.container_id.is_none()
                && e.finished.is_none()
                && e.protocol_artifact.is_none()
                && s.runtime_binding.as_ref().is_some_and(|b| {
                    matches!(&b.installation.artifact, RuntimeArtifact::DockerImage { image_id }
                        if !image_id.is_empty() && image_id == &e.image_digest)
                }),
            "只能核对同一镜像、同一会话尚未完成启动的原 worker",
        )?;
        let cell = self.cell(&s.id)?;
        let slot = match cell.try_lock() {
            Ok(slot) => slot,
            Err(TryLockError::WouldBlock) => return Ok(()),
            Err(error) => return Err(storage(error)),
        };
        let starting = (self.starts.lock().map_err(storage)?)
            .get(&s.id)
            .is_some_and(|start| start.covers(&e.operation_id));
        if slot.is_some() || starting {
            return Ok(());
        }
        let base = self.location(s)?;
        let fence = path(&base, &e.operation_id)?;
        if fence.try_exists().map_err(storage)? {
            return Ok(());
        }
        // Only an interrupted preparation in a previous, now detached Host.
        // A live local start is excluded by the slot and reservation, including
        // late opens which must acquire this same slot and recheck the fence.
        let dir = base.join("coordinator");
        for suffix in ["receipt.json", "jsonl"] {
            let artifact = dir.join(format!("{}.{suffix}", e.operation_id));
            reject_symlink(&artifact)?;
            if artifact.try_exists().map_err(storage)? {
                return Ok(());
            }
        }
        if no_container(&base)? {
            persist(&base, &s.id, &e.operation_id)?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn setup() -> (
        tempfile::TempDir,
        Arc<RuntimeWorkers>,
        Session,
        RuntimeExecution,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let workers = RuntimeWorkers::new(dir.path()).unwrap();
        let image = format!("sha256:{}", "a".repeat(64));
        let s: Session = serde_json::from_value(json!({
            "id": uuid::Uuid::new_v4().to_string(), "project_id": uuid::Uuid::new_v4().to_string(),
            "origin":"external", "owner_id":"owner", "agent":"editor", "harness":"codex",
            "sandbox":"sandbox", "runtime_binding":{
                "installation":{"id":"fixture","key":{"provider":"codex","version":"fixture","os":"linux","arch":"aarch64"},
                "artifact":{"kind":"docker_image","image_id":image},"source":"fixture","license":"test"},
                "adapter_version":"codex-app-server/v1","model":"fixture",
                "tool_policy":"read_only","work_type":"discussion","configuration_digest":"fixture"
            }
        })).unwrap();
        let e = serde_json::from_value(json!({
            "id":uuid::Uuid::new_v4().to_string(), "operation_id":uuid::Uuid::new_v4().to_string(),
            "image_digest":image, "session_id":s.id, "status":"prepared", "writer_revoked":false,
        }))
        .unwrap();
        (dir, workers, s, e)
    }

    #[test]
    fn startup_holding_the_cell_sees_revocation_before_container_creation() {
        let (_dir, workers, s, e) = setup();
        let base = workers.location(&s).unwrap();
        let op = e.operation_id.clone();
        let cell = workers.cell(&s.id).unwrap();
        let startup = cell.lock().unwrap();
        allow_open(&base, &op).unwrap();
        let stop = std::thread::spawn(move || {
            let cell = workers.cell(&s.id).unwrap();
            let _locked = workers.fence_and_lock(&s, &e, &cell).unwrap();
        });
        let until = Instant::now() + Duration::from_secs(5);
        while !path(&base, &op).unwrap().exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(allow_open(&base, &op).unwrap_err().code, "worker_revoked");
        assert!(!stop.is_finished(), "a fence is not a release proof");
        drop(startup);
        stop.join().unwrap();
    }

    #[test]
    fn delayed_open_waits_for_stop_and_cannot_reopen_the_same_operation() {
        let (_dir, workers, s, e) = setup();
        let cell = workers.cell(&s.id).unwrap();
        let (base, locked) = workers.fence_and_lock(&s, &e, &cell).unwrap();
        let peer = cell.clone();
        let start = std::thread::spawn(move || {
            let _startup = peer.lock().unwrap();
            assert_eq!(
                allow_open(&base, &e.operation_id).unwrap_err().code,
                "worker_revoked"
            );
            allow_open(&base, &uuid::Uuid::new_v4().to_string()).unwrap();
        });
        drop(locked);
        start.join().unwrap();
    }

    #[test]
    fn interrupted_grant_can_restore_only_a_proven_absent_prepared_worker() {
        let (_dir, workers, s, e) = setup();
        let base = workers.location(&s).unwrap();
        let cell = workers.cell(&s.id).unwrap();
        let active = cell.lock().unwrap();
        workers
            .restore_if_absent(&s, &e, |_| panic!("startup in progress"))
            .unwrap();
        drop(active);
        workers.restore_if_absent(&s, &e, |_| Ok(false)).unwrap();
        assert!(
            workers
                .restore_if_absent(&s, &e, |_| Err(err("unavailable", "docker")))
                .is_err()
        );
        let mut wrong = e.clone();
        wrong.image_digest = "wrong".into();
        assert!(workers.restore_if_absent(&s, &wrong, |_| panic!()).is_err());
        wrong = e.clone();
        wrong.container_id = Some("existing".into());
        assert!(workers.restore_if_absent(&s, &wrong, |_| panic!()).is_err());
        allow_open(&base, &e.operation_id).unwrap();
        workers.restore_if_absent(&s, &e, |_| Ok(true)).unwrap();
        assert_eq!(
            allow_open(&base, &e.operation_id).unwrap_err().code,
            "worker_revoked"
        );
    }

    #[test]
    fn existing_provider_evidence_is_never_replaced_by_recovery() {
        for suffix in ["jsonl", "receipt.json"] {
            let (_dir, workers, s, e) = setup();
            let base = workers.location(&s).unwrap();
            let dir = base.join("coordinator");
            private_dir(&dir).unwrap();
            let file = dir.join(format!("{}.{suffix}", e.operation_id));
            write_private(&file, b"already observed").unwrap();
            workers.restore_if_absent(&s, &e, |_| panic!()).unwrap();
            allow_open(&base, &e.operation_id).unwrap();
            assert_eq!(fs::read(file).unwrap(), b"already observed");
        }
    }
}
