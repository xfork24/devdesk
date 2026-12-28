# `devdesk-adapters`：存储、运行协议、领域包与安全边界

`devdesk-adapters` 位于分层秩 3，依赖 `devdesk-domain` 与 `devdesk-core`。它把内核端口请求转成 SQLite 事务、产物文件、Docker 容器、Harness 协议帧、领域包沙箱、凭据访问与 HTTP/MCP 调用，并为集群角色提供 PostgreSQL 与对象存储。工程操作的适配实现与装配工厂位于 [devdesk-engineering-adapters](../devdesk-engineering-adapters/overview.md)。

## 专题

| 专题 | 核心模块与实现 |
|---|---|
| [出厂配置嵌入与全局目录](factory-and-configuration.md) | `build.rs` 嵌入 `kernel/core/` 与 `kernel/core-workspace/`。`configuration/factory_bundle.rs` 装载出厂源，`configuration/catalog.rs` 提供 `GlobalStore` |
| [SQLite、资源提交、产物与集群存储](storage-and-source-codecs.md) | `storage/` 负责连接池、资源提交与产物存储，`configuration/source_*.rs` 管理配置源，`workflow/` 提供有界读模型。SQLite 基线为全局 25、项目 66。`storage/service_cluster.rs` 是集群存储 |
| [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md) | `lifecycle/feature_pack/` 保存终态工作包，`lifecycle/` 还承载归档、投影、缓存、项目搬迁与清理，`storage/schema_migration/` 提供离线升级、备份与恢复。性能观测位于 `performance/` |
| [领域包管理与跨项目经验索引](domain-packages-and-experience.md) | `domain_packages/` 负责登记、作用域、Worker 和集群使用的 `ServiceBundle`，`experience/` 提供经验索引 |
| [Harness 协议与 Docker 容器](harness-and-protocols.md) | `harness/` 负责供应商路由、容器启动、工作区租约、协议帧与宿主工具桥 |
| [运行环境准备与验证](runtime-preparation.md) | `runtime/` 负责配方、镜像、会话资源和离线验收，`integrations/model_providers.rs` 读取模型目录与提供方状态 |
| [凭据与权限后端](credentials-and-permissions.md) | `security/` 提供凭据保管、权限预设和执行边界 |
| [macOS Host 签名与钥匙串](signing-and-keychain.md) | `dev.devdesk.host` 签名身份、开发固定运行路径、静默读取与交互授权互斥 |
| [HTTP、MCP、OAuth 与 Skill 接入](external-integrations.md) | `integrations/` 提供 `NativeTools`、OAuth 和外部调用端口，运行脚本由 crate 根的 `runtime/` 提供 |

## 边界与测试

- 本 crate 不推进业务状态，生产代码不调用工作流编译或任务正文渲染，由 `check-architecture.sh` 检查。
- `crates/adapters/tests/` 用真实 SQLite 与受控端口夹具同时覆盖 `devdesk-core` 的应用逻辑和本 crate 的存储、协议实现。
- 集群存储的单元规则测试位于 `storage/service_cluster/` 内（`cargo test -p devdesk-adapters --locked --lib service_cluster`），跨进程持久化、故障切换与对象存储场景由 `tests/entrypoints/runtime_*.py` 覆盖。

入口：[lib.rs](../../../crates/adapters/src/lib.rs) · 全量文件索引：[files.md](files.md) · 架构背景：[分层设计](../../design/layers.md) / [数据与恢复设计](../../design/data-and-recovery.md)。
