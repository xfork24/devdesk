# 平台安全加固、存储彻底泛化与生态工程化统一执行计划（P0 + P1）

- **Phase 1 至 Phase 6 的主要实现已落地。** Phase 5 的防御性复验结果已记录，原定四项浏览器复现暂缓，仍待验收。详见[执行记录](EXECUTION.md#原定浏览器安全验收暂缓)。
- **背景**：在完成领域无关平台改造（Phase 0–5）与残留清零/超大规模基建（Wave 1 R1–R5 + Wave 2 E1–E3）后，深度源码审计定位出 6 项高/中优先级演进工作。本计划按**零返工、最小 diff 冲突**的依赖顺序编排为 **Phase 1 → Phase 6**，每完成一个 Phase 即全量验收并独立 commit。
- **工程原则**：
  - 坚持**零历史数据兼容直切**（`PROJECT_SCHEMA_VERSION = 64 → 65` 不保留旧表双轨与历史库迁移分支）。
  - 对已发布领域包协议（`format: 2` / `domain_protocol: 3`）保持 100% 向后兼容。
  - 每个 Phase 交付均需保证 `check-architecture.sh`（0 files / 0 hits）、双模式 `clippy -D warnings`、`check-docs.py` 及对应 Rust / Node / Python / Web 契约测试全绿。

---

## 执行路线图与依赖排序

| 顺序 | 阶段 | 原优先级 | 核心交付 | 排序依据 |
|---|---|---|---|---|
| **Phase 1** | 物理 SQLite 与调度层彻底移除工程专属表（`schema v65`） | P0-1 | 移除 `repository_operations` / `repository_worktrees` / `heads` 3 表 + 8 索引 + 30 触发器，收口为通用 `extension_operations` / `extension_resources` / `extension_state` 与 `SchedulingStage::Extensions` | 先落地底层存储与调度逻辑变更，避免后续文件拆解重复改动 |
| **Phase 2** | 外部 L1 扩展生产化 | P0-3 | `domain-packages.sqlite3` 重启持久化、去 `Box::leak` 支持热升级/卸载、Seatbelt/`bwrap` OS 沙箱、全双工双向回调 | 同步收口 `devdesk-spi`（`Cow<'static, str>`）与 `domain_packages.rs` 变更 |
| **Phase 3** | `@devdesk/domain-sdk` 原生 WASM ABI v1 工具链 | P1-1 | `lib/wasm.mjs` + `worker/wasm-runner.mjs`、`init --runtime wasm`、`check`/`test` 原生 WASM 校验与跨运行时验收 | 衔接 Wave 2 WASM 后端，独立闭环第三方 WASM 开发体验 |
| **Phase 4** | Web Kit 工程残留清零与 20+ 领域工作台拆解升级 | P1-3 | 清除 `linkGithubRevisions` 与 `query.core.git.*` 并加锁门禁；拆分 `DomainWorkbench.tsx` 为 `DomainSwitcher` / `DomainManagementPage` / `DomainPageHost` 并接入 `domain.review`/`domain.trust.*` UI | 先拆净 1,593 行的 `DomainWorkbench.tsx` 并修好 FOUC 与错误边界，为 Phase 5 沙箱提供干净挂载缝 |
| **Phase 5** | Web 第三方领域 UI 沙箱化（`iframe` + Capability Bridge） | P0-2 | `/domain-sandbox/...`（`connect-src 'none'` + `sandbox="allow-scripts allow-forms allow-modals"`）+ 只读 `asset_token` + `MessageChannel` 能力桥接 + Host 侧 `/rpc` 白名单与项目归属鉴权 | 直接基于 Phase 4 拆出的 `DomainPageHost` 落地，零前端返工 |
| **Phase 6** | 6 大巨型单体 Rust 文件拆解与 `crates/adapters` 目录模块化 | P1-2 | 拆解 `domain_packages.rs`、`workspace.rs`、`harness.rs`、`resource_commits.rs`、`workflow_reconciliation.rs`、`adapters/src/lib.rs`；整理 `crates/adapters/src/` 84 文件为 13 子目录 | 置于最后作为纯结构整理，避免与 Phase 1/2/5 业务逻辑改造产生合并冲突 |

---

## Phase 1（P0-1）：物理 SQLite 与调度层彻底移除工程专属表（`schema v64 → v65`）

### 1. 现状审计（已定位的精确耦合点）
尽管 `devdesk-domain`、`devdesk-spi`、`devdesk-core` 与 `devdesk-host` 的 Rust 逻辑已实现 0 工程词汇，但底层 SQLite Schema 与 L0 适配器层仍直接硬编码 3 张工程专属表：
- **SQLite Schema（[sql/project/schema.sql](../../../sql/project/schema.sql)）**：
  - 3 张工程表：`heads`（L99）、`repository_operations`（L137）、`repository_worktrees`（L139）及 `projects.workspace_definition`（L124）。
  - 8 个专属索引：`idx_heads_project_id`、`idx_repository_pending_project`、`idx_repository_connect_project`、`idx_repository_git_calls`、`idx_workflow_snapshot_checkpoint`（硬编码 `workspace.snapshot`）、`idx_repository_one_worktree_request`、`idx_repository_one_connect`、`idx_repository_work_seek`。
  - 30 个专属触发器：`collection_repository_*` / `collection_heads_*` / `collection_git_call_*`（12 个）、`catalog_repository_worktrees_*`（3 个）、`head_resource_*` / `repository_worktree_resource_*`（6 个）、`summary_{heads,repository_operations,repository_worktrees}_*`（9 个）。
  - 现有 `extension_state` 未写入基线 `schema.sql`（由 [extension_state.rs](../../../crates/adapters/src/extensions/extension_state.rs) 懒建表），不参与 `ResourceCommitStore` OCC 事务与 `resource_versions` 触发器。
- **L0 适配器与内核耦合面（16 个文件）**：
  - 调度与活跃度：[scheduling_read.rs](../../../crates/adapters/src/workflow/scheduling_read.rs)（L5-26, L100-114）、[crates/core/src/lib.rs](../../../crates/core/src/lib.rs)（`SchedulingStage::Repositories`）。
  - OCC 资源提交：[resource_commits/mod.rs](../../../crates/adapters/src/storage/resource_commits/mod.rs)（L18-24, L70-101, L502-531, L1187 等 13 处）。
  - 冷归档、清理与迁移：[feature_pack/mod.rs](../../../crates/adapters/src/lifecycle/feature_pack/mod.rs)（6 处）、[domain_work_purge.rs](../../../crates/adapters/src/lifecycle/domain_work_purge.rs)（5 处）、[project_migration.rs](../../../crates/adapters/src/lifecycle/project_migration.rs)（2 处）、[crates/adapters/src/lib.rs](../../../crates/adapters/src/lib.rs)（24 处）。
  - 读模型与命令校验：[execution_read.rs](../../../crates/adapters/src/workflow/execution_read.rs)、[configuration_cache.rs](../../../crates/adapters/src/configuration/configuration_cache.rs)、[operational_reads.rs](../../../crates/adapters/src/workflow/operational_reads.rs)（`query.repository`）、[project_records.rs](../../../crates/adapters/src/configuration/project_records.rs)、[workspace_commands.rs](../../../crates/core/src/entity/workspace_commands.rs)、[manager_workspace.rs](../../../crates/core/src/workflow/manager_workspace.rs)、[ports.rs](../../../crates/core/src/ports.rs)、[configuration_catalog.rs](../../../crates/core/src/configuration/configuration_catalog.rs)。

### 2. 改造方案
1. **升级 `PROJECT_SCHEMA_VERSION = 65`，以 3 张通用扩展表替代 3 张工程专属表**：
   - `extension_operations`：`id`、`extension_id`、`project_id`、`owner_id`、`kind`、`dedup_key`、`action`、`status`、`runnable`（0/1，由写入方维护，消灭 SQL 硬编码工程状态谓词）、`blocking`（0/1，决定非终态是否阻塞换包/清理/空闲）、`receipt`、`reason`、`revision`；配 4 个通用索引（`dedup_key` 唯一索引、`runnable = 1` 调度寻址索引、`blocking = 1` 活跃检测索引、`owner_id` 索引）。
   - `extension_resources`：`id`、`extension_id`、`project_id`、`resource_type`、`owner_id`、`slot_kind`、`unique_key`、`operation_id`、`affects_catalog`（0/1）、`immutable_delete`（0/1）、`data`、`revision`，`UNIQUE(extension_id, project_id, resource_type, owner_id)`；配 3 个通用索引（`unique_key` 唯一约束、`owner_id` 索引、`affects_catalog = 1` 索引）。
   - `extension_state`：正式提升进入 `sql/project/schema.sql`，移除运行时懒建表。
   - **触发器精简（30 → 12 个通用触发器）**：统一按 `extension_id` + `project_id` 维护 `resource_versions`、`catalog_clock`（`WHEN affects_catalog = 1`）、不可变删除守卫（`WHEN immutable_delete = 1`）与 `record-summary`；`collection_git_call_*` 泛化为按 `platform_call` 处理器命名空间前缀触发。
2. **调度器与读模型泛化**：
   - `SchedulingStage::Repositories` → `SchedulingStage::Extensions`。
   - [scheduling_read.rs](../../../crates/adapters/src/workflow/scheduling_read.rs)：`S::Extensions` 仅查 `extension_operations WHERE runnable = 1` 与扩展注册待办检测；`domain_project_activity` / `project_storage_idle` 仅查 `extension_operations WHERE blocking = 1`。
   - [resource_commits/mod.rs](../../../crates/adapters/src/storage/resource_commits/mod.rs)：将工程专属虚拟读类型替换为参数化通用资源键：`extension_operation`、`extension_resource`、`extension_ops_runnable_page`、`extension_op_by_dedup`、`extension_project_summary`、`extension_resource_by_owner`。
   - [feature_pack/mod.rs](../../../crates/adapters/src/lifecycle/feature_pack/mod.rs) 与 [domain_work_purge.rs](../../../crates/adapters/src/lifecycle/domain_work_purge.rs)：按 `owner_id` / `operation_id` 通用归档与清理 `extension_resources` / `extension_operations` / `extension_state`。
   - 将 `query.repository` 从 [operational_reads.rs](../../../crates/adapters/src/workflow/operational_reads.rs) 迁回 `crates/engineering`；[workspace_commands.rs](../../../crates/core/src/entity/workspace_commands.rs) 改为调用 `EngineExtension::validate_project_update`。
   - `crates/engineering` 与 `crates/engineering-adapters/src/git.rs` 全面切换至 `extension_id = "engineering.git"` 的通用表读写。

### 3. 验收门禁
- `rg -n "repository_operations|repository_worktrees|CREATE TABLE heads|SchedulingStage::Repositories" sql/ crates/domain/src crates/spi/src crates/core/src crates/adapters/src crates/host/src`（非测试代码）为 **0 hits**，且写入 `scripts/check/check-architecture.py` 硬失败门禁（含 `sql/project/schema.sql` 扫描）。
- 在 `extension_spi.rs` 新增双扩展并发验收测试：同时运行 `engineering.git` 与自定义 mock L1 扩展，验证二者的 `extension_operations` / `extension_resources` 各自独立触发调度、OCC、`feature_pack` 归档与 `domain_work_purge` 清理且零互扰。
- `devdesk-engineering-adapters`（含 `git_resources`）、`devdesk-host --no-default-features`、全量 Rust/Python 实机契约测试全绿后提交。

---

## Phase 2（P0-3）：外部 L1 扩展生产化（持久化、无泄漏热升级/卸载、OS 沙箱与双向回调）

### 1. 现状审计
当前 [external_extensions/mod.rs](../../../crates/adapters/src/extensions/external_extensions/mod.rs) 与 [handler_registry.rs](../../../crates/spi/src/handler_registry.rs) 存在 4 处生产缺口：
1. `EXTERNAL_REGISTRY` 纯内存驻留，Host 重启后丢失。
2. `ExtensionDescriptor` / `RegisteredHandler` / `PlatformExtension::id` 强制 `&'static str`，导致 `external_extensions.rs` 使用 `Box::leak`，且 `PlatformRegistry` / `ExtensionRuntimeRegistry` 只增不删、不支持卸载与热升级。
3. `ProcessBridge::spawn` 直接 `Command::new(exec_path)`，未清空环境变量、未建进程组（`process_group(0)`）、无 OS 沙箱且丢弃 `stderr`。
4. 仅支持 Host → Ext 单向串行调用，缺少 Ext → Host 反向回调（`ExtensionStateStore`）与 `WorkspaceLeaseProvider` / `CoreInputProvider` / `tick_stage` / `on_entity_purge` 桥接。

### 2. 改造方案
1. **持久化与重启自动复验恢复（`domain-packages.sqlite3`）**：
   - 在与 `domain_trusted_keys` 同库的 `domain-packages.sqlite3` 新增 `external_extensions` 表（`id`、`version`、`dir_path`、`executable_rel`、`executable_sha256`、`manifest_json`、`signature_status`、`review_digest`、`review_json`、`require_trusted`、`sandbox_profile`、`enabled`、`registered_at`、`updated_at`）。
   - Host 启动加载 `Workspace` 时自动扫描 `enabled = 1` 记录并复验签名 + SHA-256；通过则自动注册入 `PlatformRegistry`，篡改或撤销公钥时降级标记 `degraded`（不阻塞 Host 启动）。
2. **消除 `Box::leak` 并支持安全卸载与热升级**：
   - 在 `crates/spi`（[extensions.rs](../../../crates/spi/src/extensions.rs)、[handler_registry.rs](../../../crates/spi/src/handler_registry.rs)、[domain_protocol.rs](../../../crates/spi/src/domain_protocol.rs)）将 `&'static str` 描述符字段统一改为 `Cow<'static, str>`（静态内置常量保持零拷贝 `Cow::Borrowed`），新增 `PlatformRegistry.generation: u64` 与 `unregister_extension(&mut self, reference: &str)`。
   - 在 [extension_spi.rs](../../../crates/core/src/extension_spi/extension_spi.rs) 将 `PlatformExtension::id(&self) -> &str`、`WorkspaceLeaseProvider::extension_id(&self) -> &str`、`EngineExtension::id(&self) -> &str` 去 `'static`，将 `ExtensionRuntimeRegistry` 底层 `Vec` + 索引重构为 `BTreeMap<String, RegisteredExtensionEntry>`，新增 `unregister_platform_extension` / `unregister_workspace_lease_provider` / `unregister_core_input_provider`。
   - 彻底删除 `intern_static` 与所有 `Box::leak`；热升级先对新版本验签 + 握手再原子切换注册表，旧 `Arc<ExternalProcessExtension>` 待在途调用结束后自然 `Drop` 并 `kill_group` 回收进程。
   - 新增 Host RPC：`extension.external.unregister`、`extension.external.upgrade`（同步更新 `crates/spi/src/rpc_contracts.json` 与 `sdk/domain/catalog.json`）。
3. **OS 级进程沙箱封装**：
   - **通用基线**：`cmd.env_clear()` + 最小环境变量白名单（绝不泄露宿主凭据与 `scrubbed_env_vars`）、Unix `process_group(0)` + `process::kill_group` 彻底回收子进程树、16 KiB 有界 `stderr` 环形缓冲、`setrlimit`（`RLIMIT_NOFILE` / `RLIMIT_CORE=0`）。
   - **macOS Seatbelt（`sandbox-exec -p`）**：动态生成 `(version 1) (deny default)` 策略，仅放行扩展目录只读、独立 scratch 目录读写与系统动态库；仅在清单声明 `requires_network: true` 时放行网络，明确拒绝访问 `~/.ssh`、`~/.aws`、`global.sqlite3`、`domain-packages.sqlite3` 与项目库。
   - **Linux Bubblewrap（`bwrap`）**：复刻 `permissions/backends/dsh/bwrap-runner.sh` 隔离参数（`--die-with-parent --unshare-pid --unshare-ipc --unshare-uts`，无网络声明时加 `--unshare-net`）。
   - **Fail-Closed**：默认 `sandbox_profile = "restricted"`；声明 `"unsandboxed"` 时强制计入 `review_digest` 与高危 `risk_flags`。
4. **全双工 NDJSON 双向回调**：
   - 升级 `ProcessBridge` 为全双工帧循环：调用线程持有 `&ExtensionContext<'_>` 等待最终响应期间同步服务反向回调（单次调用总超时与最多 64 次回调上限，零 `unsafe`）。
   - **Ext → Host**：`host.state.{get,put,delete,list}`（宿主强制注入 `extension_id = self.id`，单值上限 256 KiB，OCC 版本校验）。
   - **Host → Ext**：`extension.core_input.{validate,provide}`、`extension.workspace.{mount_read_only,mount_writable,repair_relocated}`（宿主强制 canonicalize 路径校验，拒绝符号链接逃逸）、`extension.tick_stage` 与 `extension.on_entity_purge`。

### 3. 验收门禁
- `crates/adapters/src/external_extensions.rs` 中 `Box::leak` 为 **0 处**。
- 在 `wave2_wasm_and_external_l1.rs` 扩展验收测试并全绿：(1) 重启自动恢复与篡改/撤钥降级；(2) `register (v1) → upgrade (v2) → unregister → register` 零泄漏零僵尸进程；(3) 沙箱越权拦截（环境变量/宿主 SQLite/未声明网络/路径穿越）；(4) `host.state.*` 双向回调 + `CoreInputProvider` + `WorkspaceLeaseProvider` 端到端闭环。
- 全量 Rust/RPC/架构检查全绿后提交。

---

## Phase 3（P1-1）：`@devdesk/domain-sdk` 原生 WASM ABI v1 工具链

### 1. 现状审计与路径决策
- Host 侧 [wasm_worker.rs](../../../crates/adapters/src/domain_packages/wasm_worker.rs) 与 [domain-package.schema.json](../../../schemas/domain-package.schema.json) 已支持 `runtime/*.wasm`，但 `sdk/domain/` 中 [devdesk-domain.mjs](../../../sdk/domain/cli/devdesk-domain.mjs)（`init` / `check` / `test`）与 [package.mjs](../../../sdk/domain/lib/package.mjs) 仍硬假设 `.mjs` 与 Node `bootstrap.mjs`；此外 [scripts/release/package.sh](../../../scripts/release/package.sh)（L113-115）漏打 `domain-integration-templates.schema.json`。
- **路径决策**：落地**原生 `.wasm` ABI v1 工具链**（零外部 npm 依赖、零网络、Node 24 内置 `WebAssembly` 引擎直接校验与运行、产物体积 10–150 KiB）；**暂缓 QuickJS-in-WASM**（解释器本体 600 KiB–1.2 MiB 且在 `wasmi` 解释模式下冷启消耗 10M–30M fuel，不适合 2 MiB 归档上限）。

### 2. 改造方案
1. **新增 `sdk/domain/lib/wasm.mjs`、`sdk/domain/lib/wasm-scaffold.mjs` 与 `sdk/domain/worker/wasm-runner.mjs`**：
   - `inspectWasmModule(bytes)`：校验二进制魔数（`00 61 73 6d 01 00 00 00`）、大小上限（`<= 2 MiB`）、`WebAssembly.Module.imports(mod).length === 0`（零 WASI/宿主导入）以及导出表包含 `memory`、`devdesk_alloc`、`devdesk_handle`。
   - `invokeWasm(bytes, req)`：逐字节对齐 Host Guest ABI v1（独立 `WebAssembly.Instance`、`BigInt` 解包 `(out_ptr << 32) | out_len`、`jsonrpc === "2.0"` 与 `id` 校验）。
   - `wasm-runner.mjs`：供 `devdesk-domain test` 通过 `spawnSync(..., { timeout: 15_000 })` 执行，防止死循环卡死 CLI；导出至 `sdk/domain/package.json` 的 `"./wasm"` 与 `"./wasm-runner"`。
2. **升级 `devdesk-domain` CLI 生命周期**：
   - `init <id> [DIR] [--runtime mjs|wasm]`：`--runtime wasm` 生成 `domain.json`（`runtime.entry: "runtime/worker.wasm"`、`exclude: ["src", "target", "Cargo.toml", "Cargo.lock"]`）、**开箱即用的最小合法二进制 `runtime/worker.wasm`**（内建 `describe` + `<id>.ping`，不装 Rust 也能直接 `check && test && build`）、配套 Rust `cdylib`（`wasm32-unknown-unknown`）源码骨架以及使用 `DEVDESK_WASM_RUNNER` 的 `tests/handlers.test.mjs`。
   - `check`：对 `.wasm` 入口自动执行 `inspectWasmModule`。
   - `test`：对 `.wasm` 入口自动经 `wasm-runner.mjs` 执行 `describe` 握手并核对 `api === 2` 与 `handlers` 集合。
   - 可选提供轻量 Rust guest helper（`sdk/wasm-guest/`，约 150 行 `no_std + alloc` 宏封装）。
3. **补齐 `scripts/release/package.sh`**：补拷 `domain-integration-templates.schema.json` 及新增 `lib/wasm*.mjs` / `worker/wasm-runner.mjs`。

### 3. 验收门禁
- `tests/entrypoints/domain_sdk.mjs` 新增 5 项测试：`init --runtime wasm → check → test → build` 全链路、非法魔数拒绝、WASI 导入拒绝、缺导出拒绝、`describe` 处理器列表不匹配拒绝。
- `crates/adapters/tests/wave2_wasm_and_external_l1.rs` 新增 **Node SDK ↔ Rust `wasmi` 跨运行时契约测试**：直接将 `devdesk-domain init --runtime wasm` + `build` 产出的 `.wasm` ZIP 激活至 `DomainPackages` 并成功完成 `read_for_project` 调用。
- Node SDK 测试、Rust 跨运行时测试与 `phase5_ecosystem_contract.mjs` 全绿后提交。

---

## Phase 4（P1-3）：Web Kit 工程残留清零与 20+ 并发领域工作台拆解升级

### 1. 现状审计
1. **最后 2 处工程词汇残留**：
   - [web/src/kit/markdown-links.ts](../../../web/src/kit/markdown-links.ts)（L10, L57-118）：`linkGithubRevisions` 硬编码识别 `github.com` 与 40 位 SHA，全仓唯一调用方为 `plugins/software-development/web/src/ManagerInteraction.tsx:26`。
   - [web/src/core/DomainWorkbench.tsx](../../../web/src/core/DomainWorkbench.tsx)（L467-482, L1265, L1445-1452）：直接硬编码 `selected === "git"`、`query.core.git.head` 与 `query.core.git.diff`。
2. **20+ 并发领域 UX 与渲染短板**：
   - 侧栏把所有激活领域平铺为独立按钮，20+ 领域时高度 > 800px，把当前领域导航挤出首屏。
   - `DomainPageError` 仅提供 `location.reload()`，崩溃领域会困死工作台；`CorePages` 缺少 `ErrorBoundary`。
   - `DomainPage` 把每次 `refresh()` 新建的 `styles` 数组引用作为 `useLayoutEffect` 依赖，导致任一领域事件触发当前页 `<link>` 反复卸载重插（FOUC）。
   - `领域管理` 页平铺无搜索/分组/过滤、全局单一 `busy` 锁，且**尚未接入 Phase 5 已落地的 `domain.review` 权限审阅与 `domain.trust.*` 信任公钥管理 UI**。
   - `CorePages.tsx` 收到 `resource.changed` 无防抖全量重拉 `query.ui_bootstrap`。

### 2. 改造方案
1. **彻底清零 `web/src/` 工程残留并加锁门禁**：
   - `web/src/kit/markdown-links.ts` 仅保留领域无关的中文标点 URL 边界规范化；`MarkdownPreview` 与 `configuration-ui.tsx` 将 `linkGithubRevisions?: boolean` 替换为通用 `remarkPlugins?: PluggableList`；将 GitHub SHA 插件迁至 `plugins/software-development/web/src/github-revision-links.ts`。
   - 移除 `DomainWorkbench.tsx` 硬编码的 `query.core.git.*` 视图。
   - 升级 [scripts/check/check-web-boundaries.mjs](../../../scripts/check/check-web-boundaries.mjs)：新增 `web/src/{core,kit,sdk}/` 工程词汇零回归门禁（禁止 `github`、`query.core.git`、`worktree`、`pull_request`、`linkGithubRevisions`）。
2. **拆分 `DomainWorkbench.tsx`（1,593 行）并升级多领域工作台**：
   - 拆分为 `DomainSwitcher.tsx`、`DomainManagementPage.tsx`、`DomainPageHost.tsx`（为 Phase 5 沙箱预留清晰挂载点）与轻量外壳 `DomainWorkbench.tsx`。
   - **`DomainSwitcher`**：超过 4 个已激活领域时自动切换为紧凑可搜索下拉切换器（显示当前激活领域 + `已激活 N 个领域`，保留顶置 `领域管理` 按钮与既有 `aria-label`）。
   - **`DomainManagementPage`**：顶部汇总卡 + 搜索/状态过滤 + 按 `domain.id` 分组 + `.mjs`/`.wasm` 运行时标识 + 快捷跳转 + 按 `digest` 独立 `busy` 态；接入 **上传 ZIP → `domain.review` 展示签名/风险/权限 → 携 `approved_review_digest` 确认安装** 全流程，并提供 `domain.trust.{list,add,remove}` 受信任发布者公钥管理面板。
   - **稳定性修复**：`styles` 依赖改为稳定字符串 `stylesKey = (styles ?? []).join("\0")` 并前置空值守卫；`PageBoundary` 提供“重试加载”与“返回领域管理”并包裹 `CorePages`，崩溃时清理残留样式表；`CorePages` 事件刷新加 200ms 合并防抖。

### 3. 验收门禁
- `node scripts/check/check-web-boundaries.mjs`（含新增工程词汇 0 hits 门禁）、`node --test tests/entrypoints/web_boundaries.mjs` 全绿。
- `web` 的 `npm run lint -- --max-warnings 0`、`npm run typecheck`、`npm run format:check`、`npm run build:core` 与双插件前端构建全绿。
- 浏览器验证 20+ 领域切换器不溢出、`domain.review` + `domain.trust.*` UI 闭环、错误边界免刷新恢复与零 FOUC 后提交。

---

## Phase 5（P0-2）：Web 第三方领域 UI 沙箱化（`iframe` + Capability Bridge + Host 作用域鉴权）

### 1. 现状审计（4 个核心阻塞点）
当前同源动态 `import(/* @vite-ignore */ entry)` 使第三方领域 UI 共享宿主 `window`、`document` 与认证 Cookie；向 sandboxed `iframe` 迁移必须一并解决 4 个技术阻塞点：
1. [workbench-layout.tsx](../../../web/src/sdk/workbench-layout.tsx)（L137-161）的 `<DomainLayout navigation={...}>` 通过 React `createPortal` 写入宿主 DOM。
2. [DomainWorkbench.tsx](../../../web/src/core/DomainWorkbench.tsx)（L338-349）向领域返回依赖 `SameSite=Strict` Cookie 的原生 `EventSource("/events?...")`。
3. [crates/host/src/main.rs](../../../crates/host/src/main.rs)（L102-156）全局强设 `frame-ancestors 'none'`、`Origin == app.origin`（拒绝 `Origin: null`）且 `/domain-assets/` 强验认证 Cookie。
4. [crates/host/src/workspace/mod.rs](../../../crates/host/src/workspace/mod.rs)（L157-211）未在 `/rpc` 侧核验调用方法是否属于领域 `manifest.requires.rpc` 及 `project_id` 是否归属于该领域。

### 2. 改造方案
1. **Host 侧沙箱引导与无 Cookie 能力令牌静态资产路由（[crates/host/src/main.rs](../../../crates/host/src/main.rs) & [domains.rs](../../../crates/host/src/domains.rs)）**：
   - 新增只读路由 `GET /domain-sandbox/{domain_id}/{epoch}/{digest}/{contribution}`：
     - 响应头仅对该路由设为 `frame-ancestors 'self'`（主工作台保持 `frame-ancestors 'none'`，主页面 CSP 补充 `frame-src 'self'`）。
     - 沙箱严格 CSP：`default-src 'none'; script-src 'self' 'unsafe-inline' <host-origin>; style-src 'self' 'unsafe-inline' <host-origin>; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-ancestors 'self'`（**`connect-src 'none'` 从浏览器内核层封死所有直连 `/rpc`、`/events` 或外网请求**）。
   - 新增短时只读领域资产令牌路由 `GET /sandbox-assets/{asset_token}/{*path}`：令牌绑定 `(domain_id, epoch, digest)`，仅允许 `GET` `/assets/devdesk-{ui,kit}.mjs`、共享基础样式表与该领域自身资产（绝不可访问 `/rpc`、`/events`、`/artifacts`、`/setup`、`/shutdown`）；`guard()` 对该只读路由放行 `Origin: null` 并返回 `Cross-Origin-Resource-Policy: cross-origin`。
2. **`DomainPageHost` `MessageChannel` 能力桥接与 SDK 无侵入适配（`web/src/core/DomainSandboxHost.tsx` + `web/src/sdk/sandbox-runtime.ts`）**：
   - `iframe` 强制 **`sandbox="allow-scripts allow-forms allow-modals"`**（绝不授予 `allow-same-origin`、`allow-top-navigation`、`allow-popups`）。
   - 宿主通过 `MessageChannel` 传递专用 `MessagePort`，沙箱侧构造完全兼容现有 `DomainContext` 的 `createSandboxDomainContext(port)`：
     - **`request`**：接入 [workbench-request.ts](../../../web/src/sdk/workbench-request.ts) 已支持的自定义 `transport`，支持 `AbortSignal` 与 `RpcError` 透传。
     - **`events(projectId?)`**：提供 `EventSource` 兼容代理对象，由宿主在可信侧复用 `/events` 并仅向该 `MessagePort` 推送归属该领域项目的事件。
     - **`DomainLayout` 兼容**：检测到处于沙箱视口（无宿主 Portal 挂载点）时，在 `iframe` 内自动渲染原生双栏布局，现有 `software-development` 与 `ecommerce-outbound` 插件代码**零修改**兼容。
     - **`shutdown` 裁剪**：沙箱第三方领域默认禁止调用 `shutdown()` 与全局管理类 RPC。
3. **双层纵深鉴权（Bridge + Rust Host）**：
   - `ui.targets[*]` 新增可选字段 `isolation?: "iframe" | "inline"`，**第三方/非内建领域包强制默认 `"iframe"`**（仅内建/受信任包可按需配置 `"inline"`，且支持全局开关强制全部 `"iframe"`）。
   - Rust Host 侧对领域作用域 `/rpc` 强制执行两条硬校验：(1) 方法必须在 `manifest.requires.rpc`（或最小安全读白名单）内且不在全局管理黑名单（`domain.install/activate/deactivate/uninstall/trust.*`、`extension.external.*`）；(2) 若携带 `project_id`，必须归属该 `domain_id`，跨领域访问一律返回 `permission_denied`。

### 3. 验收门禁
- 浏览器安全契约测试（Playwright）：构造恶意第三方领域 UI 包，尝试 (a) 直接 `fetch("/rpc")`、(b) 访问 `window.parent.document` / `document.cookie`、(c) 通过 `DomainContext.request` 调用未声明 RPC（如 `domain.trust.add` / `extension.external.register`）、(d) 越权读取其他领域 `project_id` —— **4 项攻击 100% 拦截**。
- `ecommerce-outbound` 与 `software-development` 在强制 `iframe` 沙箱模式下核心页面、SSE 刷新、路由与表单交互全绿。
- `http_contract.py`、`web` 静态检查与构建全绿后提交。

---

## Phase 6（P1-2）：6 大巨型单体 Rust 文件拆解与 `crates/adapters` 目录模块化

### 1. 架构取舍
- **暂不再细拆 `devdesk-core` Cargo Crate**：`devdesk-core` 已清晰分为 7 个子目录且仅有 4 个轻依赖、无 I/O；其 122 个文件绝大多数是共享 `pub(crate)` 状态的 `impl Engine` 方法，再拆 Cargo crate 收益低、摩擦高。
- **高收益靶点**：全仓 6 个最大文件合计 **16,829 行**，且 `crates/adapters/src/` 有 **79 个扁平 `.rs` 文件**（共 84 文件 / 52,941 行）。将其置于本计划最后一个 Phase 执行纯结构拆解，可实现 0 业务冲突。

### 2. 拆解蓝图（100% 保持公共路径重导出兼容）
1. **拆解 6 个超级单体文件（子模块均控制在 ~150–900 行）**：
   - [crates/adapters/src/domain_packages/mod.rs](../../../crates/adapters/src/domain_packages/mod.rs)（3,963 行 → `domain_packages/{mod,manifest,package,lifecycle,invocation,project_scope,tests}.rs` + 既有 `signature`/`storage`/`worker`/`wasm_worker`）。
   - [crates/host/src/workspace/mod.rs](../../../crates/host/src/workspace/mod.rs)（3,744 行 → `workspace/{mod,projects,global_discussion,rpc_dispatch,scheduler,tests}.rs`，外置 1,525 行测试）。
   - [crates/adapters/src/harness/mod.rs](../../../crates/adapters/src/harness/mod.rs)（2,785 行 → `harness/{mod,contract,workers,protocol,routing,tests}.rs`，合并既有 `harness_*.rs`）。
   - [crates/adapters/src/storage/resource_commits/mod.rs](../../../crates/adapters/src/storage/resource_commits/mod.rs)（2,210 行 → `storage/resource_commits/{schema,read_value,read_revision,write,commit}.rs`）。
   - [crates/core/src/workflow/reconciliation/mod.rs](../../../crates/core/src/workflow/reconciliation/mod.rs)（2,091 行 → `workflow/reconciliation/{predicates,admission,repair_and_failure,driver,commit,tests}.rs`）。
   - [crates/adapters/src/lib.rs](../../../crates/adapters/src/lib.rs)（2,036 行 → 瘦身至 ~120 行，拆出 `storage/{sqlite_store,store_impls,file_artifacts}.rs`）。
2. **`crates/adapters/src/` 84 文件重组为 13 个高内聚子目录**（`lib.rs` 保留全部既有 `pub mod` / `pub use`）：
   - `configuration/`、`storage/`、`lifecycle/`、`workflow/`、`conversation/`、`harness/`、`runtime/`、`domain_packages/`、`experience/`、`extensions/`、`integrations/`、`security/`、`performance/`。
   - 同步调整迁移文件中的 `include_str!` 相对路径与 `docs/crates/devdesk-{adapters,core,host}/` 链接，保留 `files.md` 人工主题说明后运行 `python3 scripts/check/check-docs.py --write && check-docs.py`。

### 3. 验收门禁
- L0 核心代码不再存在超过 1,500 行的非测试单文件，`crates/adapters/src/` 顶层仅保留 `lib.rs` 与 13 个子目录。
- 全量最终总验收：`cargo fmt --all --check`、双模式 `clippy -D warnings`、`check-architecture.sh`（0 files / 0 hits）、`check-defaults.sh`、`rpc_contract_inventory.py`、`check-docs.py`、全 7 crate Rust 测试、Node 边界/SDK/生态契约测试、全部 5 项 Python 实机契约测试、`web` lint/typecheck/build/Playwright 沙箱测试全绿后提交。
