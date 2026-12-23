# 仓库地图与 Workspace 总览

DevDesk 后端由单个 Cargo Workspace 组成（见根目录 [Cargo.toml](../../Cargo.toml)）。当前工作区版本 `0.6.0`，使用 Rust `edition = "2024"`、`resolver = "3"`，包含 6 个库 crate 与 1 个二进制 crate（`devdesk-host`）。

## 7 个 Workspace 成员

| Crate | 路径 | 分层秩 | 入口 | 核心职责 |
|---|---|---|---|---|
| `devdesk-domain` | `crates/domain` | 0 | [lib.rs](../../crates/domain/src/lib.rs) | 纯领域类型、配置引用图、完成规则与失败语义；`#![forbid(unsafe_code)]`，零 I/O/时钟/环境访问 |
| `devdesk-spi` | `crates/spi` | 1 | [lib.rs](../../crates/spi/src/lib.rs) | 领域协议、RPC 合同、通用扩展、处理器和驱动能力描述 |
| `devdesk-core` | `crates/core` | 2 | [lib.rs](../../crates/core/src/lib.rs)、[ports.rs](../../crates/core/src/application/ports.rs) | `Engine`、端口、OCC 资源提交、工作流、经理用例与扩展注册 |
| `devdesk-engineering` | `crates/engineering` | 3 | [lib.rs](../../crates/engineering/src/lib.rs) | L1 工程端口、工具语义、仓库与交付计划、证据校验与恢复 |
| `devdesk-adapters` | `crates/adapters` | 3 | [lib.rs](../../crates/adapters/src/lib.rs)、[build.rs](../../crates/adapters/build.rs) | SQLite、扩展账本、领域包加载、外部扩展桥接、凭据、权限与 Harness |
| `devdesk-engineering-adapters` | `crates/engineering-adapters` | 4 | [lib.rs](../../crates/engineering-adapters/src/lib.rs) | L1 工程执行装配、`CliGit`、`CommandTests`、`GitHubPullRequests` |
| `devdesk-host` | `crates/host` | 5 | [main.rs](../../crates/host/src/main.rs)、[workspace/mod.rs](../../crates/host/src/workspace/mod.rs) | CLI、HTTP/SSE、认证、数据集生命周期、领域管理、页面授权与调度 |

> **关键边界澄清**：构造 `ports::ExecutionAdapters`（`RoutingHarness`、`CliGit`、`CommandTests`、`GitHubPullRequests`）的工厂函数 `execution_adapters(root)` 位于 [`devdesk_engineering_adapters::execution_adapters`](../../crates/engineering-adapters/src/lib.rs)，而非 `devdesk-adapters`。Host 只在 [composition.rs](../../crates/host/src/composition.rs) 引用 L1 crate；关闭 `builtin-engineering` 时改用 `devdesk_adapters::noop_execution_adapters`。通用适配器与内核 Crate 不得引入工程词汇（由 [check-architecture.py](../../scripts/check/check-architecture.py) 强制守卫）。

## 源码模块目录

下表的路径以各 crate 的 `src/` 为根。`lib.rs` 或 `main.rs` 汇总模块声明和公开入口。查找跨层业务场景时，可从[架构–功能地图](../plans/architecture-quality-governance/ARCHITECTURE-FUNCTION-MAP.md)反查调用链和验证入口。

| Crate | 按职责定位 |
|---|---|
| `devdesk-domain` | `records/` 项目与材料归属，`error/` 错误契约，`configuration/` 配置源与引用，`workflow/` DAG、驱动和失败语义，`delivery/` 交付与检查，另有 `agents/`、`execution/`、`permissions/` |
| `devdesk-spi` | `protocol/` 领域协商与 RPC，`extensions/` 扩展注册与驱动能力，`resources/` OCC 资源契约。RPC 数据清单位于 `src/rpc_contracts.json` |
| `devdesk-core` | `application/` 端口与可信调用上下文，`runtime/` 执行协调，`workflow/` 按编排、委托、审批、执行、计划、证据、读取、恢复和改进分组，`configuration/` 负责目录、采用、权限规则与运行配置 |
| `devdesk-adapters` | `storage/` SQLite 与产物，`lifecycle/` 迁移与归档，`harness/` 协议与容器，`domain_packages/` 领域包运行，`extensions/` 扩展装配，`security/` 权限与凭据 |
| `devdesk-engineering` | `extension/` 端口与装配支持，`platform/` 计划、发布和交付，`delivery_recovery/` 回执核对，另有 `repository/`、`testing/`、`workspace/` |
| `devdesk-engineering-adapters` | `git/` 本地 Git，`github/` 远端认证、发布和交付，`execution/command_tests.rs` 生产测试执行器，`storage/` 工程存储迁移 |
| `devdesk-host` | `transport/` 会话、事件与材料传输，`services/` 领域服务与 `/v1` REST 接口，`domains/` 领域准入、沙箱、委托、交接与发布，`lifecycle/` Host 生命周期，`workspace/` 路由与装配，`diagnostics/` 性能测试夹具 |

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

分层秩约束由 `scripts/check/check-architecture.sh` 在 CI 中检查：任何低层 Crate 不能依赖高层 Crate，同层 Crate 之间（如 `devdesk-adapters` 与 `devdesk-engineering`）无生产依赖；运行时 `Engine` 通过 `devdesk-core::ports` trait 与 `PlatformRegistry` 动态回调具体适配器。详细架构分层见[分层设计](../design/layers.md)。

## 编译期嵌入与运行时脚本资产

1. **出厂配置**。两个构建入口共用[目录校验与嵌入实现](../../scripts/rust/catalog_build.rs)，按 `schemas/` 中的 JSON Schema 校验各自的目录。每个入口只读取自己的配置，生成文件与链接边界相互独立。
   - `kernel/core/` 由 `adapters` 生成 `OUT_DIR/template_files.rs`（`TEMPLATE_FILES`），内核出厂目录由 `factory_bundle::initialize()` 装载。 [通用构建脚本](../../crates/adapters/build.rs) · [配置装载](../../crates/adapters/src/configuration/factory_bundle.rs)
   - `kernel/engineering/` 由 `engineering` 生成 `OUT_DIR/engineering_files.rs`（`ENGINEERING_FILES`），随工程扩展注册。领域包声明相应扩展组后才装配该组工具。 [工程构建脚本](../../crates/engineering/build.rs) · [工程注册](../../crates/engineering/src/lib.rs)
2. **适配器运行时脚本（[crates/adapters/runtime](../../crates/adapters/runtime)）**：共 5 份受管 Node 运行资产，与业务配置目录隔离：
   - [domain-worker.mjs](../../crates/adapters/runtime/domain-worker.mjs)：领域包只读沙箱引导进程，加载包入口并按名称执行 handler，将业务拒绝映射为 `domain_handler_rejected`。
   - [tool-worker.mjs](../../crates/adapters/runtime/tool-worker.mjs)：HTTP/OpenAPI/MCP 外部集成工具受管执行器，运行在调用方 Docker 沙箱内。
   - [dsh-model-catalog.mjs](../../crates/adapters/runtime/dsh-model-catalog.mjs)：DSH 运行时模型目录查询插件（有界上限 256 条）。
   - [mcode-tool-transport.mjs](../../crates/adapters/runtime/mcode-tool-transport.mjs)：MiniMax Code 工具权限检查与受控只读 Skill 目录路径映射桥。
   - [egress-relay.cjs](../../crates/adapters/runtime/egress-relay.cjs)：限定目的地的出网代理，由 `harness/egress.rs` 内嵌并在独立容器中启动。

## Workspace 构建 Profile 与 Lint 基线

- **Lint 基线**：根目录 `Cargo.toml` 统一配置 `clippy::all = "warn"` 与 `rust::unused = "warn"`；CI 及 `scripts/check/check-style.sh` 以 `-D warnings` 阻断警告。
- **Debug 哈希优化**：`[profile.dev.package.sha2]` 启用 `opt-level = 3`，保证数百 MB 运行时镜像与归档在本地开发模式下的校验速度。
- **Release Profile**：
  - `release`：`opt-level = "s"`、`lto = "thin"`、`strip = "symbols"`（体积优先的默认发布配置）。
  - `release-speed`：继承 `release`，覆盖 `opt-level = 3`（吞吐与基准测试优先）。
  - `release-symbols`：继承 `release`，覆盖 `strip = "none"`（保留符号表用于性能剖析与崩溃排查）。

## 按问题定位模块

| 问题类型 | 先看哪里 |
|---|---|
| 配置结构、引用图、完成规则或失败分类是否合法？ | [devdesk-domain](devdesk-domain/overview.md) 与 `schemas/` |
| 谁有权发起/批准/派发？状态迁移与 OCC 冲突如何处理？ | [devdesk-core](devdesk-core/overview.md) |
| 工程扩展组有哪些 handler、hook 和受保护路径？ | [devdesk-engineering](devdesk-engineering/overview.md) |
| SQLite 落盘、离线迁移与备份、Payload/归档、Docker/Harness 协议、凭据或领域包沙箱怎么跑？ | [devdesk-adapters](devdesk-adapters/overview.md) |
| Git 工作树、代码投影、GitHub PR 门禁或 Docker 测试执行器怎么实现？ | [devdesk-engineering-adapters](devdesk-engineering-adapters/overview.md) |
| HTTP 路由、领域服务接口、认证、SSE 预算、CLI 运维命令或跨项目调度在哪？ | [devdesk-host](devdesk-host/overview.md) |
| Web 外壳、Kernel 配置目录、Domain SDK 或具体领域包在哪？ | [Web](../web/README.md)、[Kernel](../kernel/README.md)、[SDK](../sdk/README.md)、[Plugins](../plugins/README.md) |

下一步建议阅读[跨 Crate 端到端调用链](execution-flows.md)。
