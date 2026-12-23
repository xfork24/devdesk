# 领域包管理与跨项目经验索引

本专题说明 `devdesk-adapters` 如何以数据集为单位安全管理可插拔领域 ZIP 包、在受限 Docker 或 WASM 沙箱内执行领域只读处理器，以及如何跨权威项目库构建只读经验目录投影。

## 1. 领域包存储、安装与代次切换

| 模块 | 核心职责与约束 |
|---|---|
| [domain_packages/mod.rs](../../../crates/adapters/src/domain_packages/mod.rs) | `DomainPackages`、`DomainConfigurationSources`、`ProjectVisibility`、`package_catalog_sources`、`is_digest`、`safe_path`。管理单数据集下的已安装领域包与当前活动代次（epoch）：校验 ZIP 路径安全、包 manifest 与配置源（归档体积没有平台上限），并调用 `core::domain_protocol::Capabilities` 完成协议版本与依赖协商 |
| [domain_packages/storage.rs](../../../crates/adapters/src/domain_packages/storage.rs) | 可选外部项目存储绑定（`project_storage_root`、`externally_stored_projects`、`project_import_root`、`recover_configured_projects`、`restore_package_identities`、`require_configured_storage`）。项目一旦绑定外部存储根目录即固定其位置；外部目录不可达时返回 `DOMAIN_STORAGE_UNAVAILABLE` 而绝不静默新建空库 |
| [domain_packages/signature.rs](../../../crates/adapters/src/domain_packages/signature.rs)、[release_trust.rs](../../../crates/adapters/src/domain_packages/release_trust.rs) | 离线验证包内 Ed25519 签名。普通安装默认接受未签名包，审阅会标出风险；设置 `DEVDESK_REQUIRE_SIGNED_DOMAINS`、为领域配置发布公钥或走受管发布时，要求可信签名 |
| [domain_packages/builtin.rs](../../../crates/adapters/src/domain_packages/builtin.rs) | 将随 Host 提供的内置包与数据集已启用的包比较，支持启动时升级 |
| [domain_packages/release_gate.rs](../../../crates/adapters/src/domain_packages/release_gate.rs)、[service_upgrade.rs](../../../crates/adapters/src/domain_packages/service_upgrade.rs) | 受管包切换的准入栅栏，以及升级后旧调用继续使用原 ZIP 运行时 |

## 2. 有界只读领域沙箱与引导进程

- **[domain_packages/worker.rs](../../../crates/adapters/src/domain_packages/worker.rs)**：实现领域处理器的隔离执行传输：
  - 固定基础镜像摘要（`IMAGE = "sha256:..."`、`RUNTIME = "node-24"`、`API = 2`）、单次调用超时 `TIMEOUT = 15s`，通过 `limits()` 向 Host `/capabilities` 暴露运行资源限制；
  - `describe(package, runtime)` 在激活前执行协议握手校验；
  - `invoke(...)` 在无网只读容器中运行引导模块并解析单条 JSON 应答（`answer`），把业务拒绝映射为 `domain_handler_rejected`，把容器/协议/超时异常映射为 `domain_worker_failed`。
- **[domain_packages/wasm_worker.rs](../../../crates/adapters/src/domain_packages/wasm_worker.rs)**：用 `wasmi` 执行 WASM 处理器，限制内存 128 MiB 与指令配额，无文件和网络能力。
- **[runtime/domain-worker.mjs](../../../crates/adapters/runtime/domain-worker.mjs)**：内核自持的领域 worker 引导脚本（运行在容器内）。它从 stdin/参数读取单条请求，加载包入口模块（`export const handlers = { "package.handler": (input, core) => value }`），调用目标处理器并写出结果。领域包入口模块本身不做任何 I/O，只通过携带自定义 `code` 的 `Error` 表达业务拒绝。

## 3. 跨项目只读经验投影

| 模块 | 核心职责与边界 |
|---|---|
| [experience.rs](../../../crates/adapters/src/experience/experience.rs) | `Reader`（实现 `ports::AgentContextReader` 经验读取）、`query`、`query_role`、`visible_entry`、`visible_role_entry`、`discussion_catalog`。以只读方式按 Agent 身份与可见性跨权威项目库检索经验，绝不因读取经验而激活源项目写路径 |
| [experience_directory.rs](../../../crates/adapters/src/experience/experience_directory.rs) | 仅从权威经验行提取有界展示头信息（`headers`、`source`），不重建源视图、执行历史或大快照正文 |
| [experience_index.rs](../../../crates/adapters/src/experience/experience_index.rs) | 维护按角色分区的只读经验索引（`ensure_role_index`、`entries`）与逻辑删除集（`DeletedExperiences`），按需读取不可变快照文本 |
| [lessons.rs](../../../crates/adapters/src/experience/lessons.rs) | 按主题检索个人经验条目并汇总使用与结果；排序规则在 `devdesk-domain` |

相关验证：[intake.rs](../../../crates/adapters/tests/intake.rs)、[experience_directory.rs](../../../crates/adapters/tests/experience_directory.rs)、[experience_imports.rs](../../../crates/adapters/tests/experience_imports.rs) 与 `tests/entrypoints/domain_packages.mjs`。架构背景见[领域平台设计](../../design/domain-platform.md)。
