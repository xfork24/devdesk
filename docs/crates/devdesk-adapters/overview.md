# `devdesk-adapters`：通用存储、运行协议、领域包与安全边界

`devdesk-adapters` 位于分层秩 2，依赖 `devdesk-domain` 与 `devdesk-core`，不包含任何工程专属依赖或词汇（Git / GitHub / 测试执行器以及 `execution_adapters` 工厂位于 [devdesk-engineering-adapters](../devdesk-engineering-adapters/overview.md)）。本 Crate 负责把 `devdesk-core` 的端口请求转化为真实的 SQLite 事务、产物文件、Docker 容器、Harness 协议帧、领域包沙箱、凭据访问与 HTTP/MCP 外部调用，并返回可核验的技术事实。

## 9 篇专题地图

| 专题 | 核心模块与实现 |
|---|---|
| [出厂配置嵌入与全局目录](factory-and-configuration.md) | `build.rs`（嵌入 `kernel/core/` 与 `kernel/engineering/`）、`factory_bundle.rs`、`catalog.rs`（`GlobalStore`）、`configuration_*.rs`、`examples/export_runtime_recipes.rs` |
| [SQLite、资源提交与产物文件](storage-and-source-codecs.md) | `SqliteStore`（`PROJECT_SCHEMA_VERSION=64`、`GLOBAL_SCHEMA_VERSION=25`）、`connection_pool.rs`、`resource_commits.rs`、`source_*.rs`、`FileArtifacts`、`named_artifacts.rs`、`payload_store.rs`、`domain_entity_page.rs` 及各类有界读模型 |
| [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md) | `feature_pack.rs`、`feature_cache.rs`、`feature_projection.rs`、`history_archive.rs`、`project_migration.rs`、`global_migration.rs`、`domain_work_purge.rs`、`storage_maintenance.rs`、`session_cache.rs`、`performance*.rs` |
| [领域包管理与跨项目经验索引](domain-packages-and-experience.md) | `domain_packages.rs`、`domain_packages/storage.rs`、`domain_packages/worker.rs`、`runtime/domain-worker.mjs`、`experience*.rs` |
| [Harness 协议与 Docker 容器](harness-and-protocols.md) | `harness.rs`（6 种提供方）、`harness_startup.rs`、`harness_workspace.rs`、`harness_pi.rs`、`harness_acp*.rs`、`harness_bridge.rs`、`jsonl.rs`、`native_command_output.rs`、`docker.rs`、`process.rs`、`runtime/mcode-tool-transport.mjs` |
| [运行环境准备与验证](runtime-preparation.md) | `runtime_preparation.rs`、`runtime_images.rs`、`runtime_registry.rs`、`runtime_verification.rs`、`session_resources.rs`、`model_providers.rs`、`runtime/dsh-model-catalog.mjs` |
| [凭据与权限后端](credentials-and-permissions.md) | `credentials.rs`、`credentials_macos.rs`、`codex_auth.rs`、`permissions.rs`、`permission_profiles.rs` |
| [macOS Host 签名与钥匙串](signing-and-keychain.md) | `dev.devdesk.host` 签名身份、开发固定运行路径、静默读取与交互授权互斥 |
| [HTTP、MCP、OAuth 与 Skill 接入](external-integrations.md) | `integrations.rs`（`NativeTools`）、`integration_oauth.rs`（PKCE S256）、`runtime/tool-worker.mjs` |

## 边界与测试说明

- `devdesk-adapters` 不推进业务状态，也不在生产代码中调用工作流编译或任务正文渲染（由 `check-architecture.sh` 强制守卫）。
- `crates/adapters/tests/` 包含大量使用真实 SQLite 与受控端口夹具的集成测试，它们同时覆盖 `devdesk-core` 的应用逻辑与本包存储/协议实现。

入口：[lib.rs](../../../crates/adapters/src/lib.rs) · 全量文件索引：[files.md](files.md) · 架构背景：[分层设计](../../design/layers.md) / [数据与恢复设计](../../design/data-and-recovery.md)。
