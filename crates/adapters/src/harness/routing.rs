use super::*;

macro_rules! provider {
    ($name:ident,$kind:ident) => {
        pub struct $name {
            workers: Arc<RuntimeWorkers>,
        }
        impl $name {
            pub fn new(workers: Arc<RuntimeWorkers>) -> Self {
                Self { workers }
            }
            fn check(&self, s: &Session) -> Result<()> {
                require(
                    s.runtime_binding
                        .as_ref()
                        .is_some_and(|b| b.installation.key.provider == HarnessProvider::$kind),
                    "Harness 冻结绑定不匹配",
                )
            }
        }
        impl ports::Harness for $name {
            fn subscribe_wakeup(&self, listener: std::sync::Weak<dyn Fn() + Send + Sync>) {
                self.workers.wakeups.subscribe(listener);
            }
            fn identity(&self) -> String {
                concat!("devdesk_adapters::", stringify!($name), "/v1").into()
            }

            fn open_session(&self, r: &SessionStart) -> Result<SessionReceipt> {
                self.check(&r.session)?;
                self.workers.open(r)
            }
            fn begin_session(&self, r: &SessionStart) -> Result<Option<SessionReceipt>> {
                self.check(&r.session)?;
                self.workers.begin_start(r)
            }
            fn poll_session_start(
                &self,
                s: &Session,
                e: &RuntimeExecution,
            ) -> Result<Option<SessionReceipt>> {
                self.check(s)?;
                self.workers.poll_start(s, e)
            }
            fn dispatch_turn(&self, r: &TurnDispatch) -> Result<()> {
                self.check(&r.session)?;
                self.workers.with(&r.session, |w| w.dispatch(r))
            }
            fn poll_session(&self, s: &Session) -> Result<Vec<Obs>> {
                self.check(s)?;
                self.workers.with(s, |w| w.poll())
            }
            fn answer_tool_call(
                &self,
                s: &Session,
                request: &Value,
                receipt: &ToolReceipt,
            ) -> Result<()> {
                self.check(s)?;
                self.workers.with(s, |w| w.answer_tool(request, receipt))
            }
            fn answer_interaction(&self, s: &Session, i: &PendingInteraction) -> Result<()> {
                self.check(s)?;
                self.workers.with(s, |w| w.answer(i))
            }
            fn stop_session(&self, s: &Session, e: &RuntimeExecution) -> Result<WorkerStop> {
                self.check(s)?;
                self.workers.stop(s, e)
            }
            fn restore_prepared_worker_fence(&self, s: &Session, e: &RuntimeExecution) -> Result<()> {
                self.check(s)?;
                self.workers.restore_prepared_fence(s, e)
            }
            fn inspect_worker_stop(&self, s: &Session, e: &RuntimeExecution) -> Result<Option<WorkerStop>> {
                self.check(s)?;
                require(e.session_id == s.id, "只读核对改变了 worker 归属")?;
                let cell=self.workers.cell(&s.id)?;
                let mut slot=cell.lock().map_err(storage)?;
                let base = self.workers.location(s)?;
                require(uuid::Uuid::parse_str(&e.operation_id).is_ok(),"worker 操作身份无效")?;
                let fence=base.join("coordinator").join(format!("{}.stop-fence.json",e.operation_id));
                reject_symlink(&fence)?;
                let bytes=match fs::read(&fence){Ok(bytes)=>bytes,Err(error) if error.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(error)=>return Err(storage(error))};
                let fenced:Value=serde_json::from_slice(&bytes).map_err(storage)?;
                require(fenced==json!({"session_id":s.id,"operation_id":e.operation_id}),"原 worker 的物理撤销围栏不符")?;
                let sandbox = DockerSandbox::new(base.parent().unwrap().parent().unwrap())?;
                let container = sandbox.inspect(&e.operation_id)?;
                if let Some(container) = container {
                    if container.running { return Ok(None); }
                    require(e.container_id.as_ref().is_none_or(|id| id == &container.id), "停止核对的容器身份不符")?;
                }
                // The proof ends the worker as a stop of our own does, so the next turn can start.
                if slot.as_ref().is_some_and(|worker| worker.operation == e.operation_id) {
                    *slot = None;
                }
                self.workers.stopped_start(&s.id, &e.operation_id)?;
                Ok(Some(WorkerStop { operation_id:e.operation_id.clone(), writer_revoked:true,
                    mode:"read_only_owned_container_inspection".into(), requires_successor:true }))
            }
            fn session_log(&self, e: &RuntimeExecution) -> Result<Option<String>> {
                let cell = self.workers.cell(&e.session_id)?;
                let slot = cell.lock().map_err(storage)?;
                let log = if let Some(w) = slot.as_ref() {
                    w.log.clone()
                } else {
                    let s = SessionPath {
                        session: &e.session_id,
                    };
                    let Some(log) = s.log(&self.workers.root, &e.operation_id)? else {
                        // Preparation can fail before a protocol process exists.
                        // Preserve the missing journal instead of blocking stop proof.
                        return Ok(None);
                    };
                    log
                };
                match fs::read_to_string(log) {
                    Ok(text) => Ok(Some(text)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(storage(e)),
                }
            }
            fn cleanup_worker(&self, s: &Session, e: &RuntimeExecution) -> Result<()> {
                let base = self.workers.location(s)?;
                let cell = self.workers.cell(&s.id)?;
                let mut slot = cell.lock().map_err(storage)?;
                let sandbox = DockerSandbox::new(base.parent().unwrap().parent().unwrap())?;
                sandbox.remove(&e.operation_id)?;
                self.workers.release_start(&s.id, &e.operation_id)?;
                if slot.as_ref().is_some_and(|worker| worker.operation == e.operation_id) {
                    *slot = None;
                }
                if let Err(error) = self.workers.retire_cache(s, e, &base, slot.is_none()) {
                    eprintln!("DevDesk session cache cleanup: {}", error.message);
                }
                Ok(())
            }
            fn worker_cleanup_inspection(&self, _: &Session) -> Result<ports::WorkerCleanupInspection> {
                Ok(ports::WorkerCleanupInspection::Available)
            }
            fn inspect_worker_cleanup(&self,s:&Session,e:&RuntimeExecution)->Result<bool>{
                self.check(s)?;require(e.session_id==s.id,"只读清理核对跨原 worker")?;
                let base=self.workers.location(s)?;
                Ok(DockerSandbox::new(base.parent().unwrap().parent().unwrap())?.inspect(&e.operation_id)?.is_none())
            }
        }
    };
}
provider!(CodexHarness, Codex);
provider!(DshHarness, Dsh);
provider!(PiHarness, Pi);
provider!(OpencodeHarness, Opencode);
provider!(McodeHarness, Mcode);
provider!(ZcodeHarness, Zcode);
provider!(ClaudeCodeHarness, ClaudeCode);

/// Route native sessions using their frozen provider binding.
pub struct RoutingHarness {
    codex: CodexHarness,
    dsh: DshHarness,
    pi: PiHarness,
    opencode: OpencodeHarness,
    mcode: McodeHarness,
    zcode: ZcodeHarness,
    claude_code: ClaudeCodeHarness,
}
impl RoutingHarness {
    pub fn new(root: &Path) -> Result<Self> {
        let workers = RuntimeWorkers::new(root)?;
        Ok(Self {
            codex: CodexHarness::new(workers.clone()),
            dsh: DshHarness::new(workers.clone()),
            pi: PiHarness::new(workers.clone()),
            opencode: OpencodeHarness::new(workers.clone()),
            mcode: McodeHarness::new(workers.clone()),
            zcode: ZcodeHarness::new(workers.clone()),
            claude_code: ClaudeCodeHarness::new(workers),
        })
    }
    fn route(&self, s: &Session) -> Result<&dyn ports::Harness> {
        match s
            .runtime_binding
            .as_ref()
            .map(|b| b.installation.key.provider)
        {
            Some(HarnessProvider::Codex) => Ok(&self.codex),
            Some(HarnessProvider::Dsh) => Ok(&self.dsh),
            Some(HarnessProvider::Pi) => Ok(&self.pi),
            Some(HarnessProvider::Opencode) => Ok(&self.opencode),
            Some(HarnessProvider::Mcode) => Ok(&self.mcode),
            Some(HarnessProvider::Zcode) => Ok(&self.zcode),
            Some(HarnessProvider::ClaudeCode) => Ok(&self.claude_code),
            None => Err(err("blocked", "真实 Session 缺少冻结供应商")),
        }
    }
}
impl ports::Harness for RoutingHarness {
    fn subscribe_wakeup(&self, listener: std::sync::Weak<dyn Fn() + Send + Sync>) {
        self.codex.workers.wakeups.subscribe(listener);
    }
    fn identity(&self) -> String {
        "devdesk_adapters::RoutingHarness/v2".into()
    }

    fn open_session(&self, r: &SessionStart) -> Result<SessionReceipt> {
        self.route(&r.session)?.open_session(r)
    }
    fn begin_session(&self, r: &SessionStart) -> Result<Option<SessionReceipt>> {
        self.route(&r.session)?.begin_session(r)
    }
    fn poll_session_start(
        &self,
        s: &Session,
        e: &RuntimeExecution,
    ) -> Result<Option<SessionReceipt>> {
        self.route(s)?.poll_session_start(s, e)
    }
    fn dispatch_turn(&self, r: &TurnDispatch) -> Result<()> {
        self.route(&r.session)?.dispatch_turn(r)
    }
    fn poll_session(&self, s: &Session) -> Result<Vec<Obs>> {
        self.route(s)?.poll_session(s)
    }
    fn answer_tool_call(&self, s: &Session, request: &Value, receipt: &ToolReceipt) -> Result<()> {
        self.route(s)?.answer_tool_call(s, request, receipt)
    }
    fn answer_interaction(&self, s: &Session, i: &PendingInteraction) -> Result<()> {
        self.route(s)?.answer_interaction(s, i)
    }
    fn stop_session(&self, s: &Session, e: &RuntimeExecution) -> Result<WorkerStop> {
        self.route(s)?.stop_session(s, e)
    }
    fn restore_prepared_worker_fence(&self, s: &Session, e: &RuntimeExecution) -> Result<()> {
        self.route(s)?.restore_prepared_worker_fence(s, e)
    }
    fn inspect_worker_stop(&self, s: &Session, e: &RuntimeExecution) -> Result<Option<WorkerStop>> {
        self.route(s)?.inspect_worker_stop(s, e)
    }
    fn session_log(&self, e: &RuntimeExecution) -> Result<Option<String>> {
        self.codex.session_log(e)
    }
    fn command_observation(
        &self,
        project: &str,
        session: &str,
        key: &str,
    ) -> Result<Option<Value>> {
        self.codex
            .workers
            .command_observation(project, session, key)
    }
    fn cleanup_worker(&self, s: &Session, e: &RuntimeExecution) -> Result<()> {
        self.route(s)?.cleanup_worker(s, e)
    }
    fn worker_cleanup_inspection(&self, s: &Session) -> Result<ports::WorkerCleanupInspection> {
        self.route(s)?.worker_cleanup_inspection(s)
    }
    fn inspect_worker_cleanup(&self, s: &Session, e: &RuntimeExecution) -> Result<bool> {
        self.route(s)?.inspect_worker_cleanup(s, e)
    }
}

/// Facts about the actual compiled wire adapters; configuration cannot add implementations.
pub fn driver_capability_registry()
-> std::collections::BTreeMap<String, devdesk_core::DriverCapabilities> {
    HARNESS_PROVIDERS
        .iter()
        .map(|provider| {
            let mut features: std::collections::BTreeSet<String> =
                ["structured-output", "tool-calling", "cancel", "poll"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
            features.extend(
                ["dynamic-tools", "external-tools", "platform-tools"]
                    .into_iter()
                    .map(str::to_owned),
            );
            if provider.traits().orchestration {
                features.insert("orchestration".into());
            }
            (
                provider.as_str().into(),
                devdesk_core::DriverCapabilities {
                    implementation_id: managed_adapter_identity(*provider),
                    features,
                },
            )
        })
        .collect()
}
