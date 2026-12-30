# 领域包管理与跨项目经验索引

本页说明领域 ZIP 包的安装与版本切换、处理器的沙箱执行、集群使用的服务包，以及跨项目的只读经验目录。

## 1. 领域包存储、安装与代次切换

| 模块 | 核心职责与约束 |
|---|---|
| [domain_packages/mod.rs](../../../crates/adapters/src/domain_packages/mod.rs) | `DomainPackages`、`DomainConfigurationSources`、`ProjectVisibility`：单个数据集下已安装的领域包与当前活动代次（epoch） |
| [domain_packages/manifest.rs](../../../crates/adapters/src/domain_packages/manifest.rs)、[package.rs](../../../crates/adapters/src/domain_packages/package.rs) | 清单结构与路径安全检查，读取并校验 ZIP、配置源、公开服务契约和 `execution_v1` 能力清单。归档体积没有平台上限 |
| [domain_packages/registry.rs](../../../crates/adapters/src/domain_packages/registry.rs)、[lifecycle.rs](../../../crates/adapters/src/domain_packages/lifecycle.rs)、[project_scope.rs](../../../crates/adapters/src/domain_packages/project_scope.rs) | 登记、审阅与安装，激活、停用与卸载，项目绑定。`registry.rs` 还读取开发 Host 的能力快照（`DEVDESK_EXECUTION_PROFILE`） |
| [domain_packages/storage.rs](../../../crates/adapters/src/domain_packages/storage.rs) | 可选外部项目存储绑定（`project_storage_root`、`externally_stored_projects`、`project_import_root`、`recover_configured_projects`、`restore_package_identities`、`require_configured_storage`）。项目绑定外部存储根目录后位置固定。外部目录不可达时返回 `DOMAIN_STORAGE_UNAVAILABLE`，不新建空库 |
| [domain_packages/signature.rs](../../../crates/adapters/src/domain_packages/signature.rs)、[release_trust.rs](../../../crates/adapters/src/domain_packages/release_trust.rs) | 离线验证包内 Ed25519 签名。普通安装默认接受未签名包，审阅会标出风险。设置 `DEVDESK_REQUIRE_SIGNED_DOMAINS`、为领域配置发布公钥或走受管发布时，要求可信签名 |
| [domain_packages/builtin.rs](../../../crates/adapters/src/domain_packages/builtin.rs) | 将随 Host 提供的内置包与数据集已启用的包比较，支持启动时升级 |
| [domain_packages/release_gate.rs](../../../crates/adapters/src/domain_packages/release_gate.rs)、[service_upgrade.rs](../../../crates/adapters/src/domain_packages/service_upgrade.rs) | 受管包切换的准入栅栏，以及升级后旧调用继续使用原 ZIP 运行时 |

## 2. 处理器沙箱

- **[domain_packages/worker.rs](../../../crates/adapters/src/domain_packages/worker.rs)**：维护常驻的容器 worker 池，容器只读、无网络。`check_node` 供生产节点判断能否执行处理器：
  - 固定基础镜像摘要（`IMAGE = "sha256:..."`、`RUNTIME = "node-24"`、`API = 2`），调用超时 15 秒，握手超时 45 秒；`limits()` 将资源限制暴露给 `/capabilities`；
  - `describe(package, runtime)` 核对每个模块导出的处理器与清单一致；
  - `invoke(...)` 从池中取一个 worker 执行一次调用；业务拒绝返回 `domain_handler_rejected`，容器、协议和超时异常返回 `domain_worker_failed`。
- **[domain_packages/sandbox.rs](../../../crates/adapters/src/domain_packages/sandbox.rs)**：决定容器在哪里运行。默认使用本机 `docker` 与 `~/.local/state/devdesk/handlers`；生产节点调用 `deploy(...)` 后改用指定套接字的 rootless Podman 与部署目录。`sweep()` 清理已退出进程留下的文件与容器，由 `harness::upkeep` 在启动时和运行中定期调用，`confined(...)` 核对 [node-check.mjs](../../../crates/adapters/runtime/node-check.mjs) 从容器内回读的隔离限制。
- **[domain_packages/shared_files.rs](../../../crates/adapters/src/domain_packages/shared_files.rs)**：容器挂载的处理器文件，按内容命名并由各容器共用，久未使用且无人占用时删除。
- **[domain_packages/wasm_worker.rs](../../../crates/adapters/src/domain_packages/wasm_worker.rs)**：用 `wasmi` 执行 WASM 处理器，内存上限 128 MiB，指令上限 5000 万，无文件和网络能力。
- **[runtime/domain-worker.mjs](../../../crates/adapters/runtime/domain-worker.mjs)**：容器内的引导脚本。池中的 worker 以 `--serve` 启动，加载一次包入口（`export const handlers = { "package.handler": (input, core) => value }`），再逐行处理 JSON-RPC 请求。入口模块不做 I/O，用带自定义 `code` 的 `Error` 表示业务拒绝。

### 服务调用与 `ServiceBundle`

[domain_packages/invocation.rs](../../../crates/adapters/src/domain_packages/invocation.rs) 提供两条调用路径，共用同一套包校验和 worker：

- 开发 Host 通过 `DomainPackages` 执行，包来自数据集的登记。升级后，旧请求仍使用原 ZIP。
- 集群通过 `ServiceBundle` 执行。`open` 按摘要、服务 ID 和版本打开一个 ZIP 的字节，要求服务公开、有处理器且 `requires.extensions` 为空，不需要数据集。`advance` 执行公开服务的一步，`advance_internal_from` 执行同包私有服务的一步，`inventory` 给出能力清单，`trusted` 核对签名。

## 3. 跨项目只读经验投影

| 模块 | 核心职责与边界 |
|---|---|
| [experience.rs](../../../crates/adapters/src/experience/experience.rs) | `Reader`（实现 `ports::AgentContextReader` 经验读取）、`query`、`query_role`、`visible_entry`、`visible_role_entry`、`discussion_catalog`。按 Agent 身份与可见性跨项目库检索经验，读取不会激活源项目的写路径 |
| [experience_directory.rs](../../../crates/adapters/src/experience/experience_directory.rs) | 从权威经验行提取展示头信息（`headers`、`source`），不重建执行历史或快照正文 |
| [experience_index.rs](../../../crates/adapters/src/experience/experience_index.rs) | 维护按角色分区的只读经验索引（`ensure_role_index`、`entries`）与逻辑删除集（`DeletedExperiences`），按需读取不可变快照文本 |
| [lessons.rs](../../../crates/adapters/src/experience/lessons.rs) | 按主题检索个人经验条目并汇总使用与结果；排序规则在 `devdesk-domain` |

相关验证：[intake.rs](../../../crates/adapters/tests/intake.rs)、[experience_directory.rs](../../../crates/adapters/tests/experience_directory.rs)、[experience_imports.rs](../../../crates/adapters/tests/experience_imports.rs) 与 `tests/entrypoints/domain_packages.mjs`。架构背景见[领域平台设计](../../design/domain-platform.md)。
