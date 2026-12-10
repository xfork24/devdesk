# 仓库地图与 Workspace 总览

DevDesk 后端由单个 Cargo Workspace 组成（见根目录 [Cargo.toml](../../Cargo.toml)）：当前工作区版本 `0.6.0`，使用 Rust `edition = "2024"`、`resolver = "3"`，包含 5 个库 Crate 与 1 个二进制 Crate（`devdesk-host`）。

## 6 个 Workspace 成员

| Crate | 路径 | 分层秩 | 入口 | 核心职责 |
|---|---|---|---|---|
| `devdesk-domain` | `crates/domain` | 0 | [lib.rs](../../crates/domain/src/lib.rs) | 纯领域类型、配置引用图、完成规则与失败语义；`#![forbid(unsafe_code)]`，零 I/O/时钟/环境访问 |
| `devdesk-core` | `crates/core` | 1 | [lib.rs](../../crates/core/src/lib.rs)、[ports.rs](../../crates/core/src/ports.rs) | `Engine`、15+ 端口 trait、OCC 资源提交、工作流与经理用例、动态 `PlatformRegistry` 与领域协议协商 |
| `devdesk-engineering` | `crates/engineering` | 2 | [lib.rs](../../crates/engineering/src/lib.rs) | 零 I/O 工程扩展组元数据（`engineering.git/1`、`engineering.tests/1`）、工具语义与 `.git` 受保护路径 |
| `devdesk-adapters` | `crates/adapters` | 2 | [lib.rs](../../crates/adapters/src/lib.rs)、[build.rs](../../crates/adapters/build.rs) | `SqliteStore`、`GlobalStore`、`FileArtifacts`、`RoutingHarness`、`DomainPackages`、`NativeTools`、凭据/权限与存储维护 |
| `devdesk-engineering-adapters` | `crates/engineering-adapters` | 3 | [lib.rs](../../crates/engineering-adapters/src/lib.rs) | `register()` 与 `execution_adapters(root)` 装配工厂、`CliGit`、`CommandTests`、`GitHubPullRequests` |
| `devdesk-host` | `crates/host` | 4 | [main.rs](../../crates/host/src/main.rs)、[workspace/mod.rs](../../crates/host/src/workspace/mod.rs) | 唯一可执行入口 `devdesk-host`：CLI、HTTP/SSE/认证、数据集生命周期、领域包目录与 9 阶段后台调度 |

> **关键边界澄清**：构造 `ports::ExecutionAdapters`（`RoutingHarness`、`CliGit`、`CommandTests`、`GitHubPullRequests`）的工厂函数 `execution_adapters(root)` 位于 [`devdesk_engineering_adapters::execution_adapters`](../../crates/engineering-adapters/src/lib.rs)，而非 `devdesk-adapters`；通用适配器与内核 Crate 保持零工程词汇污染（由 [check-architecture.py](../../scripts/check/check-architecture.py) 强制守卫）。

## Crate 依赖关系（DAG）

```mermaid
flowchart TD
    host["devdesk-host (rank 4, binary)"]
    eng_adapters["devdesk-engineering-adapters (rank 3)"]
    adapters["devdesk-adapters (rank 2)"]
    engineering["devdesk-engineering (rank 2)"]
    core["devdesk-core (rank 1)"]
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

    core --> domain
```

分层秩约束由 `scripts/check/check-architecture.sh` 在 CI 中检查：任何低层 Crate 不能依赖高层 Crate，同层 Crate 之间（如 `devdesk-adapters` 与 `devdesk-engineering`）无生产依赖；运行时 `Engine` 通过 `devdesk-core::ports` trait 与 `PlatformRegistry` 动态回调具体适配器。详细架构分层见[分层设计](../design/layers.md)。

## 编译期嵌入与运行时脚本资产

1. **出厂内核配置（构建期校验并内嵌）**：[crates/adapters/build.rs](../../crates/adapters/build.rs) 在编译期按 `schemas/` 中的 JSON Schema 校验并同时嵌入两套目录：
   - `kernel/core/` → 生成 `OUT_DIR/template_files.rs`（`TEMPLATE_FILES`），由 [factory_bundle.rs](../../crates/adapters/src/configuration/factory_bundle.rs) 的 `initialize()` 装载为默认内核出厂配置。
   - `kernel/engineering/` → 生成 `OUT_DIR/engineering_files.rs`（`ENGINEERING_FILES`），由 `engineering_bundle()` 独立提供，仅当领域包声明需要对应工程扩展组时才装配到项目目录。
2. **适配器运行时脚本（[crates/adapters/runtime](../../crates/adapters/runtime)）**：共 4 份受管 Node/ESM 运行资产，与业务配置目录隔离：
   - [domain-worker.mjs](../../crates/adapters/runtime/domain-worker.mjs)：领域包只读沙箱引导进程，加载包入口并按名称执行 handler，将业务拒绝映射为 `domain_handler_rejected`。
   - [tool-worker.mjs](../../crates/adapters/runtime/tool-worker.mjs)：HTTP/OpenAPI/MCP 外部集成工具受管执行器，运行在调用方 Docker 沙箱内。
   - [dsh-model-catalog.mjs](../../crates/adapters/runtime/dsh-model-catalog.mjs)：DSH 运行时模型目录查询插件（有界上限 256 条）。
   - [mcode-tool-transport.mjs](../../crates/adapters/runtime/mcode-tool-transport.mjs)：MiniMax Code 工具权限检查与受控只读 Skill 目录路径映射桥。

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
| SQLite 落盘、Payload/归档、Docker/Harness 协议、凭据或领域包沙箱怎么跑？ | [devdesk-adapters](devdesk-adapters/overview.md) |
| Git 工作树、代码投影、GitHub PR 门禁或 Docker 测试执行器怎么实现？ | [devdesk-engineering-adapters](devdesk-engineering-adapters/overview.md) |
| HTTP 路由、认证、SSE 预算、CLI 运维命令或跨项目调度在哪？ | [devdesk-host](devdesk-host/overview.md) |
| Web 外壳、Kernel 配置目录、Domain SDK 或具体领域包在哪？ | [Web](../web/README.md)、[Kernel](../kernel/README.md)、[SDK](../sdk/README.md)、[Plugins](../plugins/README.md) |

下一步建议阅读[跨 Crate 端到端调用链](execution-flows.md)。
