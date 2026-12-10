//! In-process WebAssembly (`wasmi`) domain worker backend.
//!
//! Designed for high-density single-host deployments (100+ concurrent domain packages)
//! where per-package Docker container memory overhead becomes a bottleneck.
//!
//! ## Security & Isolation Guarantees
//! - **Zero imports (no WASI, no filesystem, no network, no clock)**: modules requesting
//!   any host import are rejected at instantiation time.
//! - **Hard linear memory cap**: 128 MiB per invocation via `StoreLimits`.
//! - **Deterministic CPU/infinite-loop bound**: `Config::consume_fuel(true)` with a fixed
//!   fuel ceiling (`WASM_MAX_FUEL`); infinite loops trap cleanly without hanging any thread.
//! - **Fresh store per call**: compiled `wasmi::Module` is cached per `(digest, entry)` with
//!   bounded LRU eviction, while each invocation instantiates a fresh `Store` in < 1 ms so
//!   no mutable guest state leaks across calls.
//!
//! ## Guest ABI v1
//! Guest modules export:
//! - `memory`: linear memory
//! - `devdesk_alloc(len: i32) -> i32`: allocates `len` bytes for the host to write UTF-8 JSON-RPC
//! - `devdesk_handle(ptr: i32, len: i32) -> i64`: handles JSON-RPC request and returns packed
//!   `((out_ptr as u64) << 32) | (out_len as u64)` pointing to UTF-8 JSON-RPC response bytes.
use super::*;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};
use wasmi::{Config, Engine as WasmEngine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder};

pub const WASM_ABI_VERSION: u64 = 1;
pub const WASM_MEMORY_MB: usize = 128;
pub const WASM_MAX_FUEL: u64 = 50_000_000;
pub const WASM_MAX_CACHED_MODULES: usize = 128;
const WASM_MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const WASM_MAX_REQUEST_BYTES: usize = 2 * 1024 * 1024;

pub fn limits() -> Value {
    json!({
        "abi": WASM_ABI_VERSION,
        "memory_mb": WASM_MEMORY_MB,
        "fuel_limit": WASM_MAX_FUEL,
        "max_cached_modules": WASM_MAX_CACHED_MODULES,
        "network": "none",
        "filesystem": "none",
    })
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ModuleKey {
    digest: String,
    entry: String,
}

struct CachedModule {
    module: Arc<Module>,
    last_used: Instant,
}

#[derive(Debug, Clone, Copy)]
pub struct WasmPoolConfig {
    pub max_cached_modules: usize,
    pub max_memory_bytes: usize,
    pub max_fuel: u64,
}

impl Default for WasmPoolConfig {
    fn default() -> Self {
        Self {
            max_cached_modules: WASM_MAX_CACHED_MODULES,
            max_memory_bytes: WASM_MEMORY_MB * 1024 * 1024,
            max_fuel: WASM_MAX_FUEL,
        }
    }
}

/// Thread-safe compiled-module cache and isolated per-call WASM executor.
pub struct WasmWorkerPool {
    config: WasmPoolConfig,
    engine: WasmEngine,
    cache: Mutex<BTreeMap<ModuleKey, CachedModule>>,
    calls_served: AtomicU64,
    compilations: AtomicU64,
    cache_hits: AtomicU64,
    evictions: AtomicU64,
    fuel_traps: AtomicU64,
    memory_traps: AtomicU64,
}

impl WasmWorkerPool {
    pub fn new(config: WasmPoolConfig) -> Self {
        let mut engine_cfg = Config::default();
        engine_cfg.consume_fuel(true);
        let engine = WasmEngine::new(&engine_cfg);
        Self {
            config,
            engine,
            cache: Mutex::new(BTreeMap::new()),
            calls_served: AtomicU64::new(0),
            compilations: AtomicU64::new(0),
            cache_hits: AtomicU64::new(0),
            evictions: AtomicU64::new(0),
            fuel_traps: AtomicU64::new(0),
            memory_traps: AtomicU64::new(0),
        }
    }

    pub fn stats(&self) -> Value {
        let cached = self.cache.lock().unwrap_or_else(|e| e.into_inner()).len();
        json!({
            "compiled_modules": cached,
            "max_cached_modules": self.config.max_cached_modules,
            "calls_served": self.calls_served.load(Ordering::Relaxed),
            "compilations": self.compilations.load(Ordering::Relaxed),
            "cache_hits": self.cache_hits.load(Ordering::Relaxed),
            "evictions": self.evictions.load(Ordering::Relaxed),
            "fuel_traps": self.fuel_traps.load(Ordering::Relaxed),
            "memory_traps": self.memory_traps.load(Ordering::Relaxed),
        })
    }

    pub fn evict_package(&self, digest: &str) {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let before = cache.len();
        cache.retain(|k, _| k.digest != digest);
        let removed = before.saturating_sub(cache.len());
        if removed > 0 {
            self.evictions.fetch_add(removed as u64, Ordering::Relaxed);
        }
    }

    pub fn clear(&self) {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let removed = cache.len();
        cache.clear();
        if removed > 0 {
            self.evictions.fetch_add(removed as u64, Ordering::Relaxed);
        }
    }

    fn compiled_module(
        &self,
        digest: &str,
        entry_path: &str,
        wasm_bytes: &[u8],
    ) -> Result<Arc<Module>> {
        let key = ModuleKey {
            digest: digest.to_owned(),
            entry: entry_path.to_owned(),
        };
        {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = cache.get_mut(&key) {
                entry.last_used = Instant::now();
                self.cache_hits.fetch_add(1, Ordering::Relaxed);
                return Ok(entry.module.clone());
            }
        }
        let module = Module::new(&self.engine, wasm_bytes).map_err(|e| {
            err(
                "domain_worker_failed",
                format!("WASM 领域模块校验或编译失败：{e}"),
            )
        })?;
        // Strict hermetic sandbox: reject any module declaring external host/WASI imports.
        if module.imports().next().is_some() {
            return Err(err(
                "domain_worker_failed",
                "WASM 领域模块禁止声明外部宿主或 WASI 导入（必须保持纯计算与无网无文件隔离）",
            ));
        }
        let module = Arc::new(module);
        self.compilations.fetch_add(1, Ordering::Relaxed);
        {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.len() >= self.config.max_cached_modules
                && !cache.contains_key(&key)
                && let Some(oldest) = cache
                    .iter()
                    .min_by_key(|(_, v)| v.last_used)
                    .map(|(k, _)| k.clone())
            {
                cache.remove(&oldest);
                self.evictions.fetch_add(1, Ordering::Relaxed);
            }
            cache.insert(
                key,
                CachedModule {
                    module: module.clone(),
                    last_used: Instant::now(),
                },
            );
        }
        Ok(module)
    }

    pub fn request_raw(
        &self,
        digest: &str,
        entry_path: &str,
        wasm_bytes: &[u8],
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let module = self.compiled_module(digest, entry_path, wasm_bytes)?;
        let id = Uuid::new_v4().to_string();
        let req_bytes =
            serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
                .map_err(storage)?;
        if req_bytes.len() > WASM_MAX_REQUEST_BYTES {
            return Err(err("invalid_params", "WASM 领域请求超过 2 MiB 上限"));
        }

        let limits = StoreLimitsBuilder::new()
            .memory_size(self.config.max_memory_bytes)
            .instances(1)
            .memories(1)
            .tables(1)
            .build();
        let mut store = Store::new(&self.engine, limits);
        store.limiter(|lim: &mut StoreLimits| lim);
        store.set_fuel(self.config.max_fuel).map_err(|e| {
            err(
                "domain_worker_failed",
                format!("设置 WASM 燃料上限失败：{e}"),
            )
        })?;

        let linker = Linker::<StoreLimits>::new(&self.engine);
        let instance = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(|e| self.classify_trap("WASM 模块实例化失败", e))?;

        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| err("domain_worker_failed", "WASM 领域模块缺少导出的 memory"))?;
        let alloc = instance
            .get_typed_func::<i32, i32>(&store, "devdesk_alloc")
            .map_err(|_| {
                err(
                    "domain_worker_failed",
                    "WASM 领域模块缺少 devdesk_alloc(i32) -> i32 导出",
                )
            })?;
        let handle = instance
            .get_typed_func::<(i32, i32), i64>(&store, "devdesk_handle")
            .map_err(|_| {
                err(
                    "domain_worker_failed",
                    "WASM 领域模块缺少 devdesk_handle(i32, i32) -> i64 导出",
                )
            })?;

        let req_len = i32::try_from(req_bytes.len())
            .map_err(|_| err("invalid_params", "WASM 请求长度越界"))?;
        let req_ptr = alloc
            .call(&mut store, req_len)
            .map_err(|e| self.classify_trap("WASM devdesk_alloc 失败", e))?;
        let req_offset = usize::try_from(req_ptr)
            .map_err(|_| err("domain_worker_failed", "WASM devdesk_alloc 返回负指针"))?;
        memory
            .write(&mut store, req_offset, &req_bytes)
            .map_err(|e| {
                err(
                    "domain_worker_failed",
                    format!("写入 WASM 线性内存失败：{e}"),
                )
            })?;

        let packed = handle
            .call(&mut store, (req_ptr, req_len))
            .map_err(|e| self.classify_trap("WASM devdesk_handle 执行失败", e))?
            as u64;
        let out_ptr = (packed >> 32) as usize;
        let out_len = (packed & 0xffff_ffff) as usize;
        if out_len == 0 || out_len > WASM_MAX_RESPONSE_BYTES {
            return Err(err(
                "domain_worker_failed",
                format!("WASM 响应长度非法：{out_len} 字节"),
            ));
        }
        let mut out_buf = vec![0u8; out_len];
        memory.read(&store, out_ptr, &mut out_buf).map_err(|e| {
            err(
                "domain_worker_failed",
                format!("读取 WASM 响应内存失败：{e}"),
            )
        })?;
        let response: Value = serde_json::from_slice(&out_buf)
            .map_err(|_| err("domain_worker_failed", "WASM 领域 worker 响应不是 JSON-RPC"))?;
        self.calls_served.fetch_add(1, Ordering::Relaxed);
        worker::answer(response, &id, params["handler"].as_str())
    }

    fn classify_trap(&self, context: &str, error: wasmi::Error) -> Error {
        let msg = error.to_string();
        let lower = msg.to_lowercase();
        if lower.contains("fuel") {
            self.fuel_traps.fetch_add(1, Ordering::Relaxed);
            return err(
                "domain_worker_failed",
                format!("{context}：超出燃料指令上限（已强制中止）"),
            );
        }
        if lower.contains("memory") || lower.contains("grow") || lower.contains("limit") {
            self.memory_traps.fetch_add(1, Ordering::Relaxed);
            return err(
                "domain_worker_failed",
                format!("{context}：超出 128 MiB 线性内存上限（已强制中止）"),
            );
        }
        err("domain_worker_failed", format!("{context}：{msg}"))
    }
}

static GLOBAL_WASM_POOL: LazyLock<WasmWorkerPool> =
    LazyLock::new(|| WasmWorkerPool::new(WasmPoolConfig::default()));

pub fn evict_package(digest: &str) {
    GLOBAL_WASM_POOL.evict_package(digest);
}

pub fn shutdown_pool() {
    GLOBAL_WASM_POOL.clear();
}

pub fn pool_stats() -> Value {
    GLOBAL_WASM_POOL.stats()
}

pub(super) fn request(
    package: &Package,
    runtime: &Runtime,
    method: &str,
    params: Value,
) -> Result<Value> {
    let wasm_bytes = &package.files[&runtime.entry];
    GLOBAL_WASM_POOL.request_raw(&package.digest, &runtime.entry, wasm_bytes, method, params)
}
