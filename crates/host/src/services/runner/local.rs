//! Local adapters. Only this layer knows the project registry, credentials,
//! material paths, session bridge and queue. Never pass those to a handler.
use super::*;
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

static DRIVING: LazyLock<Mutex<HashSet<(String, String)>>> = LazyLock::new(Default::default);

/// Workspace already holds the dataset process lock. Prevent two scheduler
/// entrances in the same process from concurrently executing one request.
pub(super) struct Claim((String, String));
impl Claim {
    pub fn acquire(w: &Workspace, id: &str) -> Option<Self> {
        let key = (w.global.root().to_string(), id.to_owned());
        // Construct a guard only after acquiring ownership and releasing the
        // mutex. A rejected claim must neither run Drop nor remove its owner.
        let owned = DRIVING
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key.clone());
        owned.then(|| Self(key))
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        DRIVING
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.0);
    }
}

pub(super) struct Local<'a> {
    pub scope: kernel::ExecutionScope,
    app: &'a App,
    w: &'a Workspace,
    stop: Arc<AtomicBool>,
}

impl<'a> Local<'a> {
    pub fn bind(app: &'a App, w: &'a Workspace, r: &Value, stop: Arc<AtomicBool>) -> Result<Self> {
        Ok(Self {
            scope: kernel::ExecutionScope::bind(r)?,
            app,
            w,
            stop,
        })
    }
    pub fn active(&self, tx: &Tx<'_>, r: &Value) -> Result<()> {
        self.scope.check(r)?;
        operations::recheck(self.w, r)?;
        calls::active(tx, self.w, r)
    }
    pub fn ticket(&self, r: &Value) -> Result<Option<Value>> {
        self.scope.check(r)?;
        calls::ticket(self.w, r)
    }
    pub fn handler(&self, r: &Value, input: Value) -> Result<Value> {
        self.scope.check(r)?;
        self.w.domain_packages()?.service_step(
            &self.scope.project_id,
            text(r, "digest")?,
            text(&r["contract"], "handler")?,
            input,
        )
    }
    pub fn material(&self, args: &Value) -> Result<Option<Value>> {
        let project = &self.scope.project_id;
        let engine = self.w.project_engine(Some(project))?;
        if self.stop.load(Ordering::Acquire) {
            return Ok(None);
        }
        trial::outage(args)?;
        material_processor::interruptible(
            &engine,
            project,
            args,
            &self.scope.request_id,
            self.stop.clone(),
        )
        .map(Some)
    }
    pub fn seal(&self, effect: &Value) -> Result<Value> {
        let project = &self.scope.project_id;
        let bytes = file_bytes(effect)?;
        trial::outage(effect)?;
        let reference = self.w.project_engine(Some(project))?.seal_scoped_material(
            project,
            text(effect, "name")?,
            "result",
            &self.scope.request_id,
            &bytes,
        )?;
        requests::file(json!(reference), "intermediate")
    }
    pub fn business(&self, r: &Value, effect: &Value) -> Result<Value> {
        self.scope.check(r)?;
        workbench::execute(self.app, &self.scope.project_id, r, effect)
    }
    /// 随办结提交的写入是否已经生效，给出当时的修订。
    pub fn state_written(&self, command: &str, effect: &Value) -> Result<Option<Vec<u64>>> {
        workbench::state::written(self.app, &self.scope.project_id, command, effect)
    }
    pub fn commit_state(
        &self,
        r: &Value,
        commit: (&str, &Value),
        writes: &[kernel::completion::Write<'_>],
    ) -> Result<devdesk_core::EntityBatch> {
        self.scope.check(r)?;
        workbench::state::commit(self.app, &self.scope.project_id, r, commit, writes)
    }
    pub fn workflow(&self, r: &mut Value, effect: &Value) -> Result<Value> {
        self.scope.check(r)?;
        if !kernel::capability::declaration(&r["contract"]).is_null() {
            return operations::frozen_delivery(r, effect);
        }
        workflow::execute(self.app, r, effect)
    }
    pub fn watch(&self, r: &Value) -> Result<String> {
        self.scope.check(r)?;
        watching::state(self.w, r)
    }
    pub fn call(&self, tx: &Tx<'_>, r: &mut Value, effect: &Value) -> Result<Value> {
        self.scope.check(r)?;
        calls::execute(tx, self.w, r, effect)
    }
    pub fn joined(&self, tx: &Tx<'_>, r: &mut Value) -> Result<Option<Value>> {
        self.scope.check(r)?;
        calls::joined(tx, self.w, r)
    }
    pub fn validate_response(&self, r: &Value, asked: &Value) -> Result<()> {
        self.scope.check(r)?;
        workflow::validate_response(self.w, r, asked)
    }
    pub fn uncertain(&self, r: &Value) -> Result<bool> {
        self.scope.check(r)?;
        uncertain(self.w, r)
    }
    pub fn reconcile(&self, cmd: &str) -> Result<Option<Value>> {
        let project = &self.scope.project_id;
        let engine = self.w.project_engine(Some(project))?;
        material_processor::ocr_policy::reconcile(&engine, project, cmd)
    }
    pub fn cleanup(&self, tx: &Tx<'_>, r: &Value) -> Result<bool> {
        self.scope.check(r)?;
        require(r["status"] == "cancelling", "仅取消中的调用可清理")?;
        Ok(operations::atomic::cancellable(self.w, r)?
            && calls::settled(tx, r, false)?
            && calls::stop(self.w, r)?
            && workflow::stop(self.app, r)?)
    }
    pub fn changed(&self, r: &Value) -> Result<bool> {
        self.scope.check(r)?;
        watching::changed(self.w, r)
    }
    pub fn report_handover(&self, r: &Value, e: &Error) -> Result<()> {
        self.scope.check(r)?;
        calls::report_handover(self.w, r, e);
        Ok(())
    }
    /// Whether this request is being cancelled, or the Host is going down.
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire) || self.stopping()
    }
    pub fn stopping(&self) -> bool {
        self.app.stopping.load(Ordering::Relaxed)
    }
}
