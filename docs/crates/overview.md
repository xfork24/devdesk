# 仓库地图与 Workspace 总览

DevDesk 后端是一个 Cargo Workspace（见根目录 [Cargo.toml](../../Cargo.toml)），版本 `0.6.0`，`edition = "2024"`，`resolver = "3"`，包含 6 个库 crate 和 1 个二进制 crate（`devdesk-host`）。

## 7 个 Workspace 成员

| Crate | 路径 | 分层秩 | 入口 | 核心职责 |
|---|---|---|---|---|
| `devdesk-domain` | `crates/domain` | 0 | [lib.rs](../../crates/domain/src/lib.rs) | 领域类型、配置引用图、完成规则、失败语义与服务步骤类型。`#![forbid(unsafe_code)]`，不访问 I/O、时钟和环境 |
| `devdesk-spi` | `crates/spi` | 1 | [lib.rs](../../crates/spi/src/lib.rs) | 领域协议、RPC 合同、事务声明类型、扩展与处理器注册、驱动能力描述 |
| `devdesk-core` | `crates/core` | 2 | [lib.rs](../../crates/core/src/lib.rs)、[ports.rs](../../crates/core/src/application/ports.rs) | `Engine`、端口、OCC 资源提交、工作流、经理用例、扩展注册，以及领域服务的步骤内核与事务账本 |
| `devdesk-engineering` | `crates/engineering` | 3 | [lib.rs](../../crates/engineering/src/lib.rs) | L1 工程端口、工具语义、仓库与交付计划、证据校验与恢复 |
| `devdesk-adapters` | `crates/adapters` | 3 | [lib.rs](../../crates/adapters/src/lib.rs)、[build.rs](../../crates/adapters/build.rs) | SQLite、集群 PostgreSQL 与对象存储、扩展账本、领域包加载、外部扩展桥接、凭据、权限与 Harness |
| `devdesk-engineering-adapters` | `crates/engineering-adapters` | 4 | [lib.rs](../../crates/engineering-adapters/src/lib.rs) | L1 工程执行装配、`CliGit`、`CommandTests`、`GitHubPullRequests` |
| `devdesk-host` | `crates/host` | 5 | [main.rs](../../crates/host/src/main.rs)、[workspace/mod.rs](../../crates/host/src/workspace/mod.rs) | CLI、HTTP/SSE、认证、数据集生命周期、领域管理、领域服务、调度，以及 `--role` 集群入口 |

构造 `ports::ExecutionAdapters`（`RoutingHarness`、`CliGit`、`CommandTests`、`GitHubPullRequests`）的工厂 `execution_adapters(root)` 位于 [`devdesk-engineering-adapters`](../../crates/engineering-adapters/src/lib.rs)。Host 只在 [composition.rs](../../crates/host/src/composition.rs) 引用 L1 crate，关闭 `builtin-engineering` 时改用 `devdesk_adapters::noop_execution_adapters`。通用适配器与内核 crate 不得引入工程词汇，由 [check-architecture.py](../../scripts/check/check-architecture.py) 检查。

## 源码模块目录

路径以各 crate 的 `src/` 为根。`lib.rs` 或 `main.rs` 汇总模块声明和公开入口。查找跨层业务场景时，可从[架构–功能地图](../plans/architecture-quality-governance/ARCHITECTURE-FUNCTION-MAP.md)反查调用链和验证入口。

| Crate | 按职责定位 |
|---|---|
| `devdesk-domain` | `records/` 项目与材料归属，`error/` 错误契约，`configuration/` 配置源与引用，`workflow/` DAG、驱动和失败语义，`delivery/` 交付与检查，`execution/` 运行环境与服务步骤，另有 `agents/`、`permissions/` |
| `devdesk-spi` | `protocol/` 领域协商、RPC 与服务事务声明，`extensions/` 扩展注册与驱动能力，`resources/` OCC 资源契约。RPC 数据清单位于 `src/rpc_contracts.json` |
| `devdesk-core` | `application/` 端口与可信调用上下文，`runtime/` 执行协调，`workflow/` 按编排、委托、审批、执行、计划、证据、读取、恢复和改进分组，`configuration/` 负责目录、采用、权限规则与运行配置，`service_runtime/`、`service_binding/`、`service_transactions/` 是领域服务的共享执行内核 |
| `devdesk-adapters` | `storage/` SQLite、产物与集群存储（`service_cluster`），`lifecycle/` 迁移与归档，`harness/` 协议与容器，`domain_packages/` 领域包运行，`extensions/` 扩展装配，`security/` 权限与凭据 |
| `devdesk-engineering` | `extension/` 端口与装配支持，`platform/` 计划、发布和交付，`delivery_recovery/` 回执核对，另有 `repository/`、`testing/`、`workspace/` |
| `devdesk-engineering-adapters` | `git/` 本地 Git，`github/` 远端认证、发布和交付，`execution/command_tests.rs` 生产测试执行器，`storage/` 工程存储迁移 |
| `devdesk-host` | `transport/` 会话、事件与材料传输，`services/` 领域服务与 `/v1` REST 接口，`domains/` 领域准入、沙箱、委托、交接与发布，`lifecycle/` Host 生命周期，`workspace/` 路由与装配，`assistant/` 讨论中的能力发现与调用，`cluster/` 集群角色，`diagnostics/` 性能测试夹具 |

## Crate 依赖关系（DAG）

```mermaid
flowchart TD
    host["devdesk-host (rank 5, binary)"]
    eng_adapters["devdesk-engineering-adapters (rank 4)"]
    adapters["devdesk-adapters (rank 3)"]
    engineering["devdesk-engineering (rank 3)"]
    core["devdesk-core (rank 2)"]
    spi["devdesk-spi (rank 1)"]
    domain["devdesk-domain (rank 0)"]

    host --> eng_adapters
    host --> adapters
    host --> engineering
    host --> core
    host --> domain

    eng_adapters --> adapters
    eng_adapters --> engineering
    eng_adapters --> core
    eng_adapters --> domain

    adapters --> core
    adapters --> domain

    engineering --> core
    engineering --> domain

    core --> spi
    core --> domain
    spi --> domain
```

`scripts/check/check-architecture.sh` 检查分层秩，低秩 crate 不能依赖高秩 crate。同秩的 `devdesk-adapters` 与 `devdesk-engineering` 之间没有生产依赖。`Engine` 通过 `devdesk-core` 的端口 trait 与 `PlatformRegistry` 回调适配器。分层说明见[分层设计](../design/layers.md)。

开发 Host 和集群角色链接同一组 crate。两者都调用 `devdesk-core` 的 `service_runtime`，差别在 `devdesk-host` 选用的存储与端口：开发 Host 使用 SQLite，集群使用 `devdesk-adapters` 的 `service_cluster`。

## 编译期嵌入与运行时脚本资产

1. **出厂配置**：两个构建入口共用[目录校验与嵌入实现](../../scripts/rust/catalog_build.rs)，按 `schemas/` 中的 JSON Schema 校验各自的目录。每个入口只读取自己的配置。
   - `kernel/core/` 与 `kernel/core-workspace/` 由 `adapters` 分别生成 `OUT_DIR/template_files.rs`（`TEMPLATE_FILES`）与 `OUT_DIR/core_workspace_files.rs`（`CORE_WORKSPACE_FILES`），内核出厂目录由 `factory_bundle::initialize()` 装载。 [通用构建脚本](../../crates/adapters/build.rs) · [配置装载](../../crates/adapters/src/configuration/factory_bundle.rs)
   - `kernel/engineering/` 由 `engineering` 生成 `OUT_DIR/engineering_files.rs`（`ENGINEERING_FILES`），随工程扩展注册。领域包声明相应扩展组后才装配该组工具。 [工程构建脚本](../../crates/engineering/build.rs) · [工程注册](../../crates/engineering/src/lib.rs)
2. **数据库基线**：[sql/global/schema.sql](../../sql/global/schema.sql)、[sql/project/schema.sql](../../sql/project/schema.sql) 用于开发 Host，`sql/runtime/` 下带版本号的脚本用于集群，都编译进 `devdesk-adapters`。`sql/runtime/` 的其余脚本由运维工具执行，见[存储与恢复](../runtime/storage-and-recovery.md)。
3. **适配器运行时脚本**（[crates/adapters/runtime](../../crates/adapters/runtime)）共 7 份 Node 脚本：
   - [domain-worker.mjs](../../crates/adapters/runtime/domain-worker.mjs)：领域包沙箱的引导进程，加载包入口并按名称执行处理器。
   - [tool-worker.mjs](../../crates/adapters/runtime/tool-worker.mjs)：HTTP、OpenAPI 与 MCP 集成工具的执行器，运行在调用方的 Docker 沙箱内。
   - [dsh-model-catalog.mjs](../../crates/adapters/runtime/dsh-model-catalog.mjs)：DSH 的模型目录查询插件，最多 256 条。
   - [mcode-tool-transport.mjs](../../crates/adapters/runtime/mcode-tool-transport.mjs)：MiniMax Code 的工具权限检查与只读 Skill 目录映射。
   - [egress-relay.cjs](../../crates/adapters/runtime/egress-relay.cjs)：限定目的地的出网代理，由 `harness/egress.rs` 内嵌并在独立容器中启动。
   - [node-check.mjs](../../crates/adapters/runtime/node-check.mjs)：容器隔离限制自检脚本，由 `domain_packages/sandbox.rs` 在容器内回读核验。
   - [turn-supervisor.mjs](../../crates/adapters/runtime/turn-supervisor.mjs)：生产集群 Agent 执行端容器内的轮次守护脚本，由 `harness/turn.rs` 内嵌。

## Workspace 构建 Profile 与 Lint 基线

- **Lint**：根 `Cargo.toml` 配置 `clippy::all = "warn"` 与 `rust::unused = "warn"`。CI 和 `scripts/check/check-style.sh` 以 `-D warnings` 阻断。
- **dev**：`debug = "line-tables-only"`，只保留文件与行号，减小 `target/debug`。`sha2` 单独启用 `opt-level = 3`，因为开发时也要校验数百 MB 的运行时文件。
- **release**：`opt-level = "s"`、`lto = "thin"`、`strip = "symbols"`。
- **release-speed**：继承 `release`，`opt-level = 3`。
- **release-symbols**：继承 `release`，`strip = "none"`，用于性能剖析与崩溃排查。

## 按问题定位模块

| 问题类型 | 先看哪里 |
|---|---|
| 配置结构、引用图、完成规则或失败分类是否合法？ | [devdesk-domain](devdesk-domain/overview.md) 与 `schemas/` |
| 谁有权发起、批准或派发？状态迁移与 OCC 冲突如何处理？ | [devdesk-core](devdesk-core/overview.md) |
| 领域服务的步骤、检查点、事务账本和 Saga 判断在哪？ | [领域服务执行内核](devdesk-core/service-runtime.md) |
| Control、Runtime、Adapter 的受理、领取、归档和出站在哪？ | [集群角色](devdesk-host/cluster-roles.md) |
| 工程扩展组有哪些 handler、hook 和受保护路径？ | [devdesk-engineering](devdesk-engineering/overview.md) |
| SQLite 与 PostgreSQL 存储、离线迁移与备份、归档、Docker/Harness 协议、凭据或领域包沙箱怎么实现？ | [devdesk-adapters](devdesk-adapters/overview.md) |
| Git 工作树、代码投影、GitHub PR 门禁或 Docker 测试执行器怎么实现？ | [devdesk-engineering-adapters](devdesk-engineering-adapters/overview.md) |
| HTTP 路由、领域服务接口、认证、SSE 预算、CLI 运维命令或跨项目调度在哪？ | [devdesk-host](devdesk-host/overview.md) |
| Web 外壳、Kernel 配置目录、Domain SDK 或具体领域包在哪？ | [Web](../web/README.md)、[Kernel](../kernel/README.md)、[SDK](../sdk/README.md)、[Plugins](../plugins/README.md) |

下一步见[跨 Crate 调用链](execution-flows.md)。
