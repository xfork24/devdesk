//! Persistent read-only, network-isolated domain worker pool.
//!
//! Each pooled worker runs the kernel's `domain-worker.mjs --serve` inside a bounded Docker
//! container (`--network=none --read-only --cap-drop=ALL --security-opt=no-new-privileges` with
//! strict memory/CPU/PID limits) and serves newline-delimited JSON-RPC requests over stdin/stdout.
//! Workers are keyed by package digest and entry path, recycled after a call ceiling or idle TTL,
//! evicted LRU when the pool reaches its retention threshold, and removed on timeout or
//! protocol/worker failure so a tainted container is never reused.
use super::{sandbox, shared_files::SharedFile, *};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// The image every handler runs in, pinned by digest.
pub const IMAGE: &str = "sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f";
/// The same image as Docker is asked for it. The classic image store resolves a
/// registry digest only through its repository name, never by the bare digest.
pub const IMAGE_REFERENCE: &str =
    "node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f";
/// The Node major of that image.
pub const RUNTIME: &str = "node-24";
/// The Host-side bound of one invocation after the worker is ready.
pub const TIMEOUT: Duration = Duration::from_secs(15);
/// Activation and cold workers load the module and check its handlers first.
const DESCRIBE_TIMEOUT: Duration = Duration::from_secs(45);
/// A call cut off at its time limit. The worker has no network, so nothing happened outside.
const TIMED_OUT: &str = "domain_worker_timeout";
/// A call its caller gave up, because it may no longer use the answer.
const STOPPED: &str = "domain_worker_stopped";
/// How soon a waiting call notices that it was given up.
const STOP_POLL: Duration = Duration::from_millis(50);
/// How long a worker may take to leave after its input ended. Then it is removed by force.
const LEAVING: Duration = Duration::from_secs(1);
/// The protocol the bootstrap speaks; a handshake names it.
pub const API: u64 = 2;
const MEMORY_MB: u64 = 128;
const CPUS: u64 = 1;
const PIDS: u64 = 48;
const MAX_STDERR_BYTES: usize = 16 * 1024;

thread_local! {
    static STOP: std::cell::RefCell<Option<Arc<AtomicBool>>> = const { std::cell::RefCell::new(None) };
}

/// Runs `work` on this thread so that raising `stop` ends the handler call it is waiting for.
pub fn stoppable<T>(stop: Arc<AtomicBool>, work: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            STOP.replace(None);
        }
    }
    let _reset = Reset;
    STOP.replace(Some(stop));
    work()
}

fn stopped() -> bool {
    STOP.with_borrow(|stop| stop.as_ref().is_some_and(|s| s.load(Ordering::Acquire)))
}

const BOOTSTRAP: &str = include_str!("../../runtime/domain-worker.mjs");

/// Admission is independent of how many idle Docker workers we retain.
pub fn service_concurrency() -> usize {
    crate::host_tuning::active().service_slots
}

/// What a handler can rely on when it runs. The capability catalog publishes it.
pub fn limits() -> Value {
    let config = WorkerPoolConfig::default();
    json!({
        "api": API,
        "image": IMAGE,
        "runtime": RUNTIME,
        "timeout_seconds": TIMEOUT.as_secs(),
        "memory_mb": MEMORY_MB,
        "cpus": CPUS,
        "pids": PIDS,
        "network": "none",
        "filesystem": "read-only",
        "pool": {
            "mode": "persistent",
            "max_total": config.max_total,
            "max_per_package": config.max_per_package,
            "max_calls_per_worker": config.max_calls_per_worker,
            "idle_seconds": config.idle_ttl.as_secs(),
        },
        "wasm": super::wasm_worker::limits(),
    })
}

/// Transport backend for pooled domain workers. Production always uses `Docker`;
/// `LocalNode` lets deterministic tests exercise pooling, LRU eviction, concurrency,
/// and timeout kill-and-replace against the exact same `domain-worker.mjs --serve` bootstrap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerBackend {
    Docker,
    LocalNode,
    Wasm,
}

#[derive(Debug, Clone, Copy)]
pub struct WorkerPoolConfig {
    pub backend: WorkerBackend,
    pub max_total: usize,
    pub max_per_package: usize,
    pub max_calls_per_worker: u64,
    pub idle_ttl: Duration,
}

impl Default for WorkerPoolConfig {
    fn default() -> Self {
        Self {
            backend: WorkerBackend::Docker,
            max_total: crate::host_tuning::active().worker_total,
            max_per_package: crate::host_tuning::active().worker_per_entry,
            max_calls_per_worker: crate::host_tuning::active().worker_calls as u64,
            idle_ttl: Duration::from_secs(crate::host_tuning::active().worker_idle_seconds as u64),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct WorkerKey {
    domain: String,
    digest: String,
    entry: String,
}

struct PooledWorker {
    lease: Option<crate::docker_lease::Lease>,
    child: Child,
    stdin: Option<ChildStdin>,
    responses: mpsc::Receiver<std::io::Result<String>>,
    stderr_buf: Arc<Mutex<Vec<u8>>>,
    _bootstrap: SharedFile,
    _entry: SharedFile,
    calls_served: u64,
    last_used: Instant,
}

impl Drop for PooledWorker {
    fn drop(&mut self) {
        // Closing stdin asks `domain-worker.mjs --serve` to exit cleanly on EOF.
        let _ = self.stdin.take();
        let patience = Instant::now() + LEAVING;
        while Instant::now() < patience {
            match self.child.try_wait() {
                // Killed by somebody else, the client did not see its container go.
                Ok(Some(status)) if status.code().is_some() => {
                    if let Some(lease) = &mut self.lease {
                        lease.ended();
                    }
                    return;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                _ => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl PooledWorker {
    fn spawn(backend: WorkerBackend, domain: &str, entry_bytes: &[u8]) -> Result<Self> {
        let bootstrap = sandbox::file(BOOTSTRAP.as_bytes())?;
        let entry = sandbox::file(entry_bytes)?;
        let (mut command, lease) = match backend {
            WorkerBackend::Docker => {
                let container =
                    crate::docker::container_name(domain, "shared", "worker", Uuid::new_v4());
                let args = [
                    "--rm".to_owned(),
                    "-i".into(),
                    "--pull=never".into(),
                    "--network=none".into(),
                    "--read-only".into(),
                    "--cap-drop=ALL".into(),
                    "--security-opt=no-new-privileges".into(),
                    format!("--memory={MEMORY_MB}m"),
                    format!("--cpus={CPUS}"),
                    format!("--pids-limit={PIDS}"),
                    "--name".into(),
                    container,
                    "--mount".into(),
                    format!(
                        "type=bind,source={},target=/bootstrap.mjs,readonly",
                        bootstrap.path().display()
                    ),
                    "--mount".into(),
                    format!(
                        "type=bind,source={},target=/entry.mjs,readonly",
                        entry.path().display()
                    ),
                    "--entrypoint".into(),
                    "node".into(),
                    IMAGE_REFERENCE.into(),
                    "/bootstrap.mjs".into(),
                    "/entry.mjs".into(),
                    "--serve".into(),
                ];
                let mut cmd = sandbox::engine();
                cmd.arg("run");
                let lease = crate::docker_lease::Lease::attach(&mut cmd, "worker")?;
                cmd.args(sandbox::options()).args(args);
                (cmd, Some(lease))
            }
            WorkerBackend::LocalNode => {
                let mut cmd = Command::new("node");
                cmd.arg(bootstrap.path()).arg(entry.path()).arg("--serve");
                (cmd, None)
            }
            WorkerBackend::Wasm => {
                return Err(err(
                    "unsupported",
                    "WASM 后端通过进程内 WasmWorkerPool 直接执行，不启动子进程",
                ));
            }
        };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            err(
                "domain_worker_unavailable",
                format!("无法启动领域 worker 进程：{error}"),
            )
            .technical_not_applied()
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| err("domain_worker_failed", "领域 worker 缺少标准输入通道"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| err("domain_worker_failed", "领域 worker 缺少标准输出通道"))?;
        let stderr = child.stderr.take();
        let stderr_buf = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut err_pipe) = stderr {
            let sink = stderr_buf.clone();
            std::thread::spawn(move || {
                let mut chunk = [0u8; 2048];
                while let Ok(n) = err_pipe.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    let mut guard = sink.lock().unwrap_or_else(|e| e.into_inner());
                    let remain = MAX_STDERR_BYTES.saturating_sub(guard.len());
                    if remain > 0 {
                        guard.extend_from_slice(&chunk[..n.min(remain)]);
                    }
                }
            });
        }
        let (tx, rx) = mpsc::sync_channel::<std::io::Result<String>>(1);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut buf = Vec::new();
                match read_response_line(&mut reader, &mut buf) {
                    Ok(0) => break,
                    Ok(_) => {
                        let line = String::from_utf8(buf).map_err(|_| {
                            std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "worker stdout is not utf-8",
                            )
                        });
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = tx.send(Err(error));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            lease,
            child,
            stdin: Some(stdin),
            responses: rx,
            stderr_buf,
            _bootstrap: bootstrap,
            _entry: entry,
            calls_served: 0,
            last_used: Instant::now(),
        })
    }

    fn call(&mut self, payload: &[u8], timeout: Duration, backend: WorkerBackend) -> Result<Value> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(err("domain_worker_failed", "领域 worker 输入通道已关闭"));
        };
        if let Err(error) = stdin
            .write_all(payload)
            .and_then(|_| stdin.write_all(b"\n"))
            .and_then(|_| stdin.flush())
        {
            return Err(self.transport_error(backend, format!("写入领域 worker 失败：{error}")));
        }
        match self.reply(timeout)? {
            Ok(Ok(line)) => {
                self.last_used = Instant::now();
                serde_json::from_str(&line)
                    .map_err(|_| err("domain_worker_failed", "领域 worker 响应不是 JSON-RPC"))
            }
            Ok(Err(error)) => {
                Err(self.transport_error(backend, format!("读取领域 worker 响应失败：{error}")))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(err(
                TIMED_OUT,
                format!(
                    "领域 worker 调用超时（>{}s），已终止并回收实例",
                    timeout.as_secs()
                ),
            )
            .technical_not_applied()),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(self.transport_error(backend, "领域 worker 意外退出".into()))
            }
        }
    }

    fn reply(
        &self,
        timeout: Duration,
    ) -> Result<std::result::Result<std::io::Result<String>, mpsc::RecvTimeoutError>> {
        let until = Instant::now() + timeout;
        loop {
            if stopped() {
                return Err(
                    err(STOPPED, "执行权已收回，领域 worker 调用已终止").technical_not_applied()
                );
            }
            let left = until.saturating_duration_since(Instant::now());
            match self.responses.recv_timeout(left.min(STOP_POLL)) {
                Err(mpsc::RecvTimeoutError::Timeout) if left > STOP_POLL => {}
                answer => return Ok(answer),
            }
        }
    }

    fn transport_error(&self, backend: WorkerBackend, fallback: String) -> Error {
        if backend == WorkerBackend::Docker
            && let Err(error) = sandbox::answering()
            && error.code == crate::docker::DAEMON_UNAVAILABLE
        {
            // The domain container has no network or writable project mount. No
            // validated reply reached the kernel, so this call has no applied effect.
            return error.technical_not_applied();
        }
        let stderr = self
            .stderr_buf
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let detail = crate::docker::safe_docker_stderr(&stderr);
        let message = match detail {
            Some(detail) => format!("领域 worker 执行失败: {detail}"),
            None => fallback,
        };
        err("domain_worker_failed", message)
    }
}

/// Reads one line without its newline. A worker's response has no size limit.
fn read_response_line<R: BufRead>(reader: &mut R, out: &mut Vec<u8>) -> std::io::Result<usize> {
    let read = reader.read_until(b'\n', out)?;
    if out.last() == Some(&b'\n') {
        out.pop();
    }
    Ok(read)
}

#[derive(Default)]
struct PoolState {
    idle: BTreeMap<WorkerKey, VecDeque<PooledWorker>>,
    in_flight: BTreeMap<WorkerKey, usize>,
}

impl PoolState {
    fn total_workers(&self) -> usize {
        let idle: usize = self.idle.values().map(VecDeque::len).sum();
        let active: usize = self.in_flight.values().sum();
        idle + active
    }

    fn reap_expired(&mut self, ttl: Duration) -> Vec<PooledWorker> {
        let now = Instant::now();
        let mut evicted = Vec::new();
        // Check-in timestamps follow queue order. No allocation or movement of
        // healthy containers on a warm checkout.
        for queue in self.idle.values_mut() {
            while queue
                .front()
                .is_some_and(|worker| now.saturating_duration_since(worker.last_used) >= ttl)
            {
                evicted.push(queue.pop_front().expect("expired front"));
            }
        }
        self.idle.retain(|_, q| !q.is_empty());
        evicted
    }

    fn evict_lru_idle(&mut self) -> Option<PooledWorker> {
        let oldest_key = self
            .idle
            .iter()
            .filter_map(|(k, q)| q.front().map(|w| (k.clone(), w.last_used)))
            .min_by_key(|(_, ts)| *ts)
            .map(|(k, _)| k)?;
        let queue = self.idle.get_mut(&oldest_key)?;
        let worker = queue.pop_front();
        if queue.is_empty() {
            self.idle.remove(&oldest_key);
        }
        worker
    }
}

/// Thread-safe persistent worker pool shared across all enabled domains.
pub struct DomainWorkerPool {
    config: Option<WorkerPoolConfig>,
    state: Mutex<PoolState>,
    calls_served: AtomicU64,
    spawns: AtomicU64,
    reuses: AtomicU64,
    evictions: AtomicU64,
}

impl DomainWorkerPool {
    fn config(&self) -> WorkerPoolConfig {
        self.config.unwrap_or_default()
    }

    pub fn new(config: WorkerPoolConfig) -> Self {
        Self {
            config: Some(config),
            state: Mutex::new(PoolState::default()),
            calls_served: AtomicU64::new(0),
            spawns: AtomicU64::new(0),
            reuses: AtomicU64::new(0),
            evictions: AtomicU64::new(0),
        }
    }

    #[cfg(feature = "test-fixtures")]
    pub fn invoke_for_test(
        &self,
        domain: &str,
        digest: &str,
        entry_bytes: &[u8],
        handler: &str,
        input: Value,
        timeout: Duration,
    ) -> Result<Value> {
        self.request_raw(
            &WorkerKey {
                domain: domain.into(),
                digest: digest.into(),
                entry: "runtime/worker.mjs".into(),
            },
            entry_bytes,
            "invoke",
            json!({"handler":handler,"input":input}),
            timeout,
        )
    }

    pub fn stats(&self) -> Value {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let idle_workers: usize = state.idle.values().map(VecDeque::len).sum();
        let active_workers: usize = state.in_flight.values().sum();
        json!({
            "active_workers": active_workers,
            "idle_workers": idle_workers,
            "max_total": self.config().max_total,
            "max_per_package": self.config().max_per_package,
            "calls_served": self.calls_served.load(Ordering::Relaxed),
            "spawns": self.spawns.load(Ordering::Relaxed),
            "reuses": self.reuses.load(Ordering::Relaxed),
            "evictions": self.evictions.load(Ordering::Relaxed),
        })
    }

    /// Evicts all idle workers for a package digest (called on deactivate, upgrade, or uninstall).
    pub fn evict_package(&self, digest: &str) {
        let removed: Vec<PooledWorker> = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<_> = state
                .idle
                .keys()
                .filter(|k| k.digest == digest)
                .cloned()
                .collect();
            let mut out = Vec::new();
            for key in keys {
                if let Some(q) = state.idle.remove(&key) {
                    out.extend(q);
                }
            }
            out
        };
        if !removed.is_empty() {
            self.evictions
                .fetch_add(removed.len() as u64, Ordering::Relaxed);
        }
        drop(removed);
    }

    fn has_expired_idle_workers(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .idle
            .values()
            .filter_map(VecDeque::front)
            .any(|worker| worker.last_used.elapsed() >= self.config().idle_ttl)
    }

    fn reap_idle_workers(&self) {
        let expired = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reap_expired(self.config().idle_ttl);
        self.evictions
            .fetch_add(expired.len() as u64, Ordering::Relaxed);
        // Container cleanup can block. Keep transport destruction outside the pool lock.
        drop(expired);
    }

    /// Stops and removes every idle worker in the pool (called on Host shutdown).
    pub fn shutdown(&self) {
        let removed: Vec<PooledWorker> = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut state.idle)
                .into_values()
                .flatten()
                .collect()
        };
        if !removed.is_empty() {
            self.evictions
                .fetch_add(removed.len() as u64, Ordering::Relaxed);
        }
        drop(removed);
    }

    fn checkout(&self, key: &WorkerKey, entry_bytes: &[u8]) -> Result<(PooledWorker, bool)> {
        let (reused, to_drop) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut to_drop = state.reap_expired(self.config().idle_ttl);
            let existing = state.idle.get_mut(key).and_then(|q| q.pop_back());
            if state.idle.get(key).is_some_and(VecDeque::is_empty) {
                state.idle.remove(key);
            }
            if existing.is_none()
                && state.total_workers() >= self.config().max_total
                && let Some(evicted) = state.evict_lru_idle()
            {
                to_drop.push(evicted);
            }
            *state.in_flight.entry(key.clone()).or_insert(0) += 1;
            (existing, to_drop)
        };
        if !to_drop.is_empty() {
            self.evictions
                .fetch_add(to_drop.len() as u64, Ordering::Relaxed);
            drop(to_drop);
        }
        if let Some(worker) = reused {
            self.reuses.fetch_add(1, Ordering::Relaxed);
            return Ok((worker, true));
        }
        match PooledWorker::spawn(self.config().backend, &key.domain, entry_bytes) {
            Ok(worker) => {
                self.spawns.fetch_add(1, Ordering::Relaxed);
                Ok((worker, false))
            }
            Err(error) => {
                self.release_in_flight(key);
                Err(error)
            }
        }
    }

    fn release_in_flight(&self, key: &WorkerKey) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = state.in_flight.get_mut(key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                state.in_flight.remove(key);
            }
        }
    }

    fn checkin(&self, key: &WorkerKey, mut worker: PooledWorker, reusable: bool) {
        let mut to_drop = Vec::new();
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(count) = state.in_flight.get_mut(key) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    state.in_flight.remove(key);
                }
            }
            if !reusable || worker.calls_served >= self.config().max_calls_per_worker {
                to_drop.push(worker);
            } else {
                let per_pkg_idle = state.idle.get(key).map_or(0, VecDeque::len);
                if per_pkg_idle >= self.config().max_per_package {
                    to_drop.push(worker);
                } else {
                    while state.total_workers() >= self.config().max_total {
                        if let Some(evicted) = state.evict_lru_idle() {
                            to_drop.push(evicted);
                        } else {
                            break;
                        }
                    }
                    if state.total_workers() < self.config().max_total {
                        worker.last_used = Instant::now();
                        state.idle.entry(key.clone()).or_default().push_back(worker);
                    } else {
                        to_drop.push(worker);
                    }
                }
            }
        }
        if !to_drop.is_empty() {
            self.evictions
                .fetch_add(to_drop.len() as u64, Ordering::Relaxed);
            drop(to_drop);
        }
    }

    fn request_raw(
        &self,
        key: &WorkerKey,
        entry_bytes: &[u8],
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let id = Uuid::new_v4().to_string();
        let payload =
            serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
                .map_err(storage)?;

        // If a warm pooled worker died while idle (e.g., Docker daemon restart), retry once on a fresh worker.
        let retry = |reused: bool, attempt, error: &Error| {
            reused
                && attempt == 0
                && error.code != TIMED_OUT
                && error.code != STOPPED
                && error.code != crate::docker::DAEMON_UNAVAILABLE
        };
        for attempt in 0..2 {
            let (mut worker, was_reused) = self.checkout(key, entry_bytes)?;
            if method == "invoke" {
                // Every invocation gets a fresh JS module graph. Reserve
                // the same cold-start budget as activation without sending any
                // handler input until the isolated worker actually responds.
                let hello = Uuid::new_v4().to_string();
                let probe = json!({"jsonrpc":"2.0","id":hello,"method":"describe","params":{}});
                let ready = worker
                    .call(
                        probe.to_string().as_bytes(),
                        DESCRIBE_TIMEOUT,
                        self.config().backend,
                    )
                    .and_then(|response| answer(response, &hello, None))
                    .and_then(|reply| {
                        require(
                            reply["api"] == API
                                && reply["handlers"]
                                    .as_array()
                                    .is_some_and(|names| names.contains(&params["handler"])),
                            "领域 worker 握手缺少请求处理器",
                        )
                    });
                if let Err(error) = ready {
                    self.checkin(key, worker, false);
                    if retry(was_reused, attempt, &error) {
                        continue;
                    }
                    return Err(handshake_error(error).technical_not_applied());
                }
            }
            let call_result = worker.call(&payload, timeout, self.config().backend);
            match call_result {
                Ok(response) => {
                    worker.calls_served += 1;
                    self.calls_served.fetch_add(1, Ordering::Relaxed);
                    let decoded = answer(response, &id, params["handler"].as_str());
                    // The transport can be reused after a business refusal.
                    let healthy = match &decoded {
                        Ok(_) => true,
                        Err(e) => e.code == "domain_handler_rejected",
                    };
                    self.checkin(key, worker, healthy);
                    return decoded;
                }
                Err(error) => {
                    // Always discard a worker that failed transport or timed out.
                    self.checkin(key, worker, false);
                    if retry(was_reused, attempt, &error) {
                        continue;
                    }
                    return Err(error);
                }
            }
        }
        unreachable!("loop returns on attempt 1")
    }
}

impl Drop for DomainWorkerPool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

static GLOBAL_POOL: LazyLock<DomainWorkerPool> = LazyLock::new(|| {
    // The setup page and package recovery can touch this pool before the dataset
    // is published. Resolve the process policy at use, never on first access.
    let mut pool = DomainWorkerPool::new(WorkerPoolConfig::default());
    pool.config = None;
    pool
});

/// Evicts idle pooled containers and cached WASM modules for `digest`.
pub fn evict_package(digest: &str) {
    GLOBAL_POOL.evict_package(digest);
    super::wasm_worker::evict_package(digest);
}

/// Lets the Host schedule cleanup without depending on another domain request.
pub fn has_expired_idle_workers() -> bool {
    GLOBAL_POOL.has_expired_idle_workers()
}

pub fn reap_idle_workers() {
    GLOBAL_POOL.reap_idle_workers();
}

/// Stops all idle pooled containers and clears cached WASM modules (e.g. on Host graceful shutdown).
pub fn shutdown_pool() {
    GLOBAL_POOL.shutdown();
    super::wasm_worker::shutdown_pool();
    sandbox::leave();
}

/// Snapshot of global worker pool counters for diagnostics and observability.
pub fn pool_stats() -> Value {
    GLOBAL_POOL.stats()
}

/// Whether this node can run a handler now. Without `start` only the engine and the pinned image
/// are asked for; with it a worker really starts and reports the limits that hold inside it.
pub fn check_node(start: bool) -> Result<()> {
    sandbox::answering()?;
    sandbox::image(IMAGE_REFERENCE)?;
    if !start {
        return Ok(());
    }
    sandbox::sweep();
    let mut worker = PooledWorker::spawn(WorkerBackend::Docker, "node-check", sandbox::CHECK)?;
    let mut ask = |method: &str, params: Value| {
        let id = Uuid::new_v4().to_string();
        let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        worker
            .call(
                request.to_string().as_bytes(),
                DESCRIBE_TIMEOUT,
                WorkerBackend::Docker,
            )
            .and_then(|reply| answer(reply, &id, None))
            .map_err(handshake_error)
    };
    let hello = ask("describe", json!({}))?;
    require(hello["api"] == API, "领域 worker 握手版本不符")?;
    let found = ask("invoke", json!({"handler":sandbox::CHECK_HANDLER}))?;
    sandbox::confined(&found, MEMORY_MB << 20, CPUS, PIDS)
}

/// Ask the worker of one module. Each module (the runtime entry, or a service's
/// own `services/<service>/handler.mjs`) has workers of its own: a fault or a
/// slow call in one service never reaches another service's worker.
fn request(
    package: &Package,
    runtime: &Runtime,
    entry: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    if runtime.entry.ends_with(".wasm") {
        return super::wasm_worker::request(package, runtime, method, params);
    }
    let timeout = if method == "describe" {
        DESCRIBE_TIMEOUT
    } else {
        TIMEOUT
    };
    let entry_bytes = package.files.get(entry).ok_or_else(|| {
        err(
            "domain_worker_failed",
            format!("领域运行入口 {entry} 不在包内"),
        )
    })?;
    GLOBAL_POOL.request_raw(
        &WorkerKey {
            domain: package.manifest.id.clone(),
            digest: package.digest.clone(),
            entry: entry.to_owned(),
        },
        entry_bytes,
        method,
        params,
        timeout,
    )
}

/// The result the worker reported, or its error. A handler that refused or failed is the
/// caller's answer with the handler's own code and message; the rest are worker failures.
pub(super) fn answer(response: Value, id: &str, handler: Option<&str>) -> Result<Value> {
    if response["id"] != id || response["jsonrpc"] != "2.0" {
        return Err(err(
            "domain_worker_failed",
            "领域 worker 返回了不匹配的请求身份",
        ));
    }
    let Some(error) = response.get("error") else {
        return response
            .get("result")
            .cloned()
            .ok_or_else(|| err("domain_worker_failed", "领域 worker 缺少结果"));
    };
    let message = error["message"].as_str().unwrap_or("领域 worker 拒绝操作");
    if error["data"]["refused"] == true {
        let code = error["data"]["code"]
            .as_str()
            .filter(|code| is_handler_code(code))
            .unwrap_or("handler_failed");
        return Err(err("domain_handler_rejected", message).with_context(
            "domain handler",
            json!({"handler":handler,"handler_code":code}),
        ));
    }
    Err(err(
        "domain_worker_failed",
        format!("领域 worker 执行失败：{message}"),
    ))
}

fn is_handler_code(code: &str) -> bool {
    let mut bytes = code.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && code.len() <= 64
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn handshake_error(error: Error) -> Error {
    if error.code == TIMED_OUT {
        err(
            "domain_worker_unavailable",
            "领域 worker 启动握手超时，请检查 Docker 或本节点的容器运行时是否就绪",
        )
        .technical_not_applied()
    } else {
        error
    }
}

/// Every module exports exactly the handlers the manifest runs from it.
pub(super) fn describe(package: &Package, runtime: &Runtime) -> Result<()> {
    for (entry, expected) in runtime.entries() {
        let response =
            request(package, runtime, entry, "describe", json!({})).map_err(handshake_error)?;
        require(
            response["api"] == API && response["handlers"] == json!(expected),
            format!("领域 worker 握手与清单不符：{entry} 应导出 {expected:?}"),
        )?;
    }
    Ok(())
}

pub(super) fn invoke(
    package: &Package,
    runtime: &Runtime,
    name: &str,
    input: Value,
    core: Value,
) -> Result<Value> {
    let entry = runtime
        .handlers
        .get(name)
        .map_or(runtime.entry.as_str(), |handler| runtime.entry_of(handler));
    request(
        package,
        runtime,
        entry,
        "invoke",
        json!({"handler":name,"input":input,"core":core}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_is_asked_for_the_pinned_image_by_its_repository() {
        assert_eq!(IMAGE_REFERENCE, format!("node@{IMAGE}"));
        let deployed = include_str!("../../../../scripts/domain/deploy/worker-image");
        assert_eq!(
            deployed.trim(),
            format!("docker.io/library/{IMAGE_REFERENCE}")
        );
    }

    #[test]
    fn the_pool_publishes_its_retention_limit() {
        assert_eq!(
            limits()["pool"]["max_per_package"],
            WorkerPoolConfig::default().max_per_package
        );
    }

    #[test]
    #[ignore = "requires the real Docker daemon and the pinned domain worker image"]
    fn docker_pool_reaps_an_expired_worker_without_another_request() {
        let pool = DomainWorkerPool::new(WorkerPoolConfig::default());
        let key = WorkerKey {
            domain: "fixture-inventory".into(),
            digest: "fixture-digest".into(),
            entry: "worker.mjs".into(),
        };
        let response = pool
            .request_raw(
                &key,
                b"export const handlers = { 'sample.ping': () => ({ ok: true }) };",
                "describe",
                json!({}),
                TIMEOUT,
            )
            .unwrap();
        assert_eq!(response["handlers"], json!(["sample.ping"]));
        assert!(!pool.has_expired_idle_workers());
        let id = {
            let mut state = pool.state.lock().unwrap();
            let worker = state.idle.get_mut(&key).unwrap().front_mut().unwrap();
            worker.last_used -= pool.config().idle_ttl;
            worker.lease.as_ref().unwrap().container_id().unwrap()
        };
        let inspected = crate::process::capture(
            "docker",
            &[
                "container".into(),
                "inspect".into(),
                "--format={{.Name}}".into(),
                id.clone(),
            ],
            TIMEOUT,
        )
        .unwrap();
        assert_eq!(inspected.code, 0);
        let name = std::str::from_utf8(&inspected.stdout).unwrap().trim();
        let suffix = name.strip_prefix("/devdesk-fi-shared-worker-").unwrap();
        assert_eq!(suffix.len(), 8);
        assert!(suffix.bytes().all(|b| b.is_ascii_hexdigit()));
        let list = || {
            crate::process::capture(
                "docker",
                &[
                    "ps".into(),
                    "--all".into(),
                    format!("--filter=id={id}"),
                    "--quiet".into(),
                ],
                TIMEOUT,
            )
            .unwrap()
        };
        let running = list();
        assert_eq!(running.code, 0);
        assert!(!running.stdout.trim_ascii().is_empty());
        assert!(pool.has_expired_idle_workers());
        pool.reap_idle_workers();
        assert_eq!(pool.stats()["idle_workers"], 0);
        assert_eq!(pool.stats()["evictions"], 1);
        let removed = list();
        assert_eq!(removed.code, 0);
        assert!(removed.stdout.trim_ascii().is_empty());
    }

    /// One package, one module per service: each module has workers of its own,
    /// so a module that cannot even load fails only its own service, and module
    /// state is never shared between services of the same package.
    #[test]
    fn each_service_module_of_one_package_runs_in_its_own_worker() {
        let pool = DomainWorkerPool::new(WorkerPoolConfig {
            backend: WorkerBackend::LocalNode,
            max_total: 4,
            max_per_package: 1,
            max_calls_per_worker: 50,
            idle_ttl: Duration::from_secs(60),
        });
        let report = br#"
let calls = 0;
export const handlers = { "pkg.report.process": () => ({ calls: ++calls }) };
"#;
        let broken = br#"throw new Error("broken module"); export const handlers = {};"#;
        let key = |entry: &str| WorkerKey {
            domain: "pkg".into(),
            digest: "same-package".into(),
            entry: entry.into(),
        };
        let call = |entry: &str, bytes: &[u8], handler: &str| {
            pool.request_raw(
                &key(entry),
                bytes,
                "invoke",
                json!({"handler":handler,"input":{}}),
                Duration::from_secs(5),
            )
        };
        let first = call("services/report/handler.mjs", report, "pkg.report.process").unwrap();
        assert!(call("services/query/handler.mjs", broken, "pkg.query.process").is_err());
        let second = call("services/report/handler.mjs", report, "pkg.report.process").unwrap();
        assert_eq!(
            (first["calls"].clone(), second["calls"].clone()),
            (json!(1), json!(1))
        );
        let runtime = Runtime {
            entry: "runtime/worker.mjs".into(),
            handlers: [
                ("pkg.legacy".to_owned(), None),
                (
                    "pkg.query.process".to_owned(),
                    Some("services/query/handler.mjs"),
                ),
                (
                    "pkg.report.process".to_owned(),
                    Some("services/report/handler.mjs"),
                ),
            ]
            .into_iter()
            .map(|(name, entry)| {
                let handler: Handler = serde_json::from_value(json!({"entry": entry})).unwrap();
                (name, handler)
            })
            .collect(),
            project_connection: None,
        };
        assert_eq!(
            runtime.entries().into_iter().collect::<Vec<_>>(),
            vec![
                ("runtime/worker.mjs", vec!["pkg.legacy"]),
                ("services/query/handler.mjs", vec!["pkg.query.process"]),
                ("services/report/handler.mjs", vec!["pkg.report.process"]),
            ]
        );
    }

    #[test]
    fn persistent_pool_reuses_workers_evicts_lru_and_recovers_from_timeout() {
        let pool = DomainWorkerPool::new(WorkerPoolConfig {
            backend: WorkerBackend::LocalNode,
            max_total: 2,
            max_per_package: 1,
            max_calls_per_worker: 50,
            idle_ttl: Duration::from_secs(60),
        });
        let entry_a = br#"
let calls = 0;
export const handlers = {
  "a.echo": (input) => ({ calls: ++calls, echo: input }),
  "a.refuse": () => { throw Object.assign(new Error("nope"), { code: "bad_input" }); },
  "a.hang": () => new Promise(() => {}),
};
"#;
        let entry_b = br#"export const handlers = { "b.ping": () => ({ ok: "b" }) };"#;
        let entry_c = br#"export const handlers = { "c.ping": () => ({ ok: "c" }) };"#;
        let [key_a, key_b, key_c] = ["a", "b", "c"].map(|domain| WorkerKey {
            domain: domain.into(),
            digest: format!("dig-{domain}"),
            entry: "w.mjs".into(),
        });

        // Same container, fresh JS state for every invocation.
        let r1 = pool
            .request_raw(
                &key_a,
                entry_a,
                "invoke",
                json!({"handler":"a.echo","input":1}),
                Duration::from_secs(5),
            )
            .unwrap();
        let r2 = pool
            .request_raw(
                &key_a,
                entry_a,
                "invoke",
                json!({"handler":"a.echo","input":2}),
                Duration::from_secs(5),
            )
            .unwrap();
        assert_eq!(r1["calls"], 1);
        assert_eq!(r2["calls"], 1);
        assert_eq!(pool.stats()["spawns"], 1);
        assert_eq!(pool.stats()["reuses"], 1);
        // Workers of one module mount the same files, however many there are.
        let [one, two] =
            [(); 2].map(|()| PooledWorker::spawn(WorkerBackend::LocalNode, "a", entry_a).unwrap());
        assert_eq!(one._entry.path(), two._entry.path());
        assert_eq!(one._bootstrap.path(), two._bootstrap.path());
        drop((one, two));

        // Business refusal keeps the worker warm & reusable!
        let refused = pool
            .request_raw(
                &key_a,
                entry_a,
                "invoke",
                json!({"handler":"a.refuse","input":{}}),
                Duration::from_secs(5),
            )
            .unwrap_err();
        assert_eq!(refused.code, "domain_handler_rejected");
        let r3 = pool
            .request_raw(
                &key_a,
                entry_a,
                "invoke",
                json!({"handler":"a.echo","input":3}),
                Duration::from_secs(5),
            )
            .unwrap();
        assert_eq!(r3["calls"], 1);
        assert_eq!(pool.stats()["spawns"], 1);

        // Timeout kills and discards the hung worker; next call spawns a fresh clean worker (calls resets to 1).
        let timed_out = pool
            .request_raw(
                &key_a,
                entry_a,
                "invoke",
                json!({"handler":"a.hang","input":{}}),
                Duration::from_millis(150),
            )
            .unwrap_err();
        assert_eq!(timed_out.code, TIMED_OUT);
        let r4 = pool
            .request_raw(
                &key_a,
                entry_a,
                "invoke",
                json!({"handler":"a.echo","input":4}),
                Duration::from_secs(5),
            )
            .unwrap();
        assert_eq!(r4["calls"], 1);
        assert_eq!(pool.stats()["spawns"], 2);

        // A caller that gives up does not wait for the time limit, and nobody reuses the worker.
        let stop = Arc::new(AtomicBool::new(false));
        let raise = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            raise.store(true, Ordering::Release);
        });
        let began = Instant::now();
        let given_up = stoppable(stop, || {
            pool.request_raw(
                &key_a,
                entry_a,
                "invoke",
                json!({"handler":"a.hang","input":{}}),
                Duration::from_secs(60),
            )
        })
        .unwrap_err();
        assert_eq!(given_up.code, STOPPED);
        assert!(began.elapsed() < Duration::from_secs(20));
        assert!(!stopped());
        assert_eq!(pool.stats()["idle_workers"], 0);

        // Global max_total = 2 evicts LRU idle worker when a 3rd domain arrives.
        pool.request_raw(
            &key_b,
            entry_b,
            "invoke",
            json!({"handler":"b.ping","input":{}}),
            Duration::from_secs(5),
        )
        .unwrap();
        pool.request_raw(
            &key_c,
            entry_c,
            "invoke",
            json!({"handler":"c.ping","input":{}}),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(pool.stats()["idle_workers"], 2);
        assert!(pool.stats()["evictions"].as_u64().unwrap() >= 2);
    }

    #[test]
    fn cold_load_and_handler_have_independent_deadlines() {
        let pool = DomainWorkerPool::new(WorkerPoolConfig {
            backend: WorkerBackend::LocalNode,
            max_calls_per_worker: 2,
            ..WorkerPoolConfig::default()
        });
        let key = WorkerKey {
            domain: "trial".into(),
            digest: "cold".into(),
            entry: "worker.mjs".into(),
        };
        let module = br#"
await new Promise(resolve => setTimeout(resolve, 700));
let n = 0;
export const handlers = {
  "trial.next": () => ++n,
  "trial.slow": () => new Promise(resolve => setTimeout(resolve, 600))
};
"#;
        let invoke = |name: &str| {
            pool.request_raw(
                &key,
                module,
                "invoke",
                json!({"handler":name,"input":{}}),
                Duration::from_millis(350),
            )
        };
        assert_eq!(invoke("trial.next").unwrap(), 1);
        assert_eq!(invoke("trial.next").unwrap(), 1);
        assert_eq!(pool.stats()["spawns"], 1);
        assert_eq!(pool.stats()["calls_served"], 2);
        assert_eq!(pool.stats()["idle_workers"], 0);
        assert_eq!(invoke("trial.slow").unwrap_err().code, TIMED_OUT);
        assert_eq!(pool.stats()["active_workers"], 0);
        assert_eq!(pool.stats()["idle_workers"], 0);
    }
}
