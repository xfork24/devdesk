# 架构–功能地图

对应基线 `6a631aee886d385e35bd812cce8361335ff0be2a`。地图覆盖四个治理试点涉及的主要模块，源码链接指向 P0 目录归并后的候选。按场景找到权威和公开入口，再查源码与独立验证。模块标识用于跨表引用。基线与候选的结果和环境见 [P0 基线报告](BASELINE.md)。


P1/P2 以包含目录归并的 `8c3827d4` 为基线。下表的稳定模块 ID 与四个场景在[机器可读清单](../../../scripts/quality/pilots.json)中登记。可由入口或文件反查模块，运行单个模块的验收，并查看同一候选的分层依赖与场景结果。 [P1/P2 试点与运行手册](P1-P2.md)

```bash
python3 scripts/quality/run.py --lookup workflow.execution.reconcile
python3 scripts/quality/run.py --lookup tests.project
python3 scripts/quality/run.py --output review/quality-workflow --module L0-WORKFLOW
```

## 制品与能力入口

| 制品及所属层 | 发布或装配入口 | 首批能力与消费边界 |
|---|---|---|
| L0 Host、Web Core、共享 Web SDK/Kit | [Host feature 与二进制](../../../crates/host/Cargo.toml) · [Web Core 构建](../../../web/vite.core.config.ts) · [通用出厂目录](../../../kernel/core/manifest.json) | `capabilities --print` 给出发行能力，目标 Host 的 `/capabilities` 用于运行时协商。工作流、配置、SQLite 状态、域作用域和共享 UI 走公开契约 |
| L0 领域开发 SDK | [SDK](../../../sdk/domain/package.json) · [发行脚本](../../../scripts/release/package.sh) | 通过 Schema、能力快照和 Web 运行时构建、验证领域 ZIP 中的 L2 与可选自带 L3 |
| L1 内置工作区和工程扩展 | [工作区扩展](../../../crates/adapters/src/extensions/core_workspace.rs) · [工程描述符](../../../crates/engineering/src/lib.rs) · [工程适配器工厂](../../../crates/engineering-adapters/src/lib.rs) | `core.workspace/1` 使用通用扩展契约，仍随纯 L0 Host 装配。`engineering.git/1`、`engineering.tests/1` 由默认 Host 装配，经声明开放。外部 L1 装配另有 [SPI 契约](../../crates/devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展) |
| L2 软件开发服务 | [软件开发清单](../../../plugins/software-development/domain.json) · [打包入口](../../../plugins/software-development/build.py) | 通过公开契约和已声明的两个工程扩展交付 Feature、Task、角色与策略 |
| L2 电商服务样本 | [电商出库清单](../../../plugins/ecommerce-outbound/domain.json) | 需要通用能力，工程扩展声明为空。作为领域中立性夹具 |
| L3 领域前端 | [软件开发工作台](../../../plugins/software-development/web/src/) · [接入工作台](../../../plugins/domain-onboarding/web.mjs) | 自带界面随领域包交付，外部界面独立部署。下文自动化模块归属试点度量软件工作台，其他前端按各自项目验收 |

## 从场景反查模块

| 场景 | 行为和状态权威 | 公开入口与关键验证 |
|---|---|---|
| 工作流重试与恢复 | `L0-WORKFLOW` 裁定确切执行、冻结输入和可否重发，`L0-STORE` 提交原回执与后继。`L1-GIT` 核对工程侧副作用。`L2-SOFTWARE-POLICY` 定义工程政策，`L3-SOFTWARE-UI` 与 `L0-WEB` 提供主管操作与原执行入口 | `workflow.step.retry`、`workflow.execution.reconcile`、`query.workflow_instance`。Rust 工作流编排与工程适配器用例，浏览器步骤卡和主管待办，资源提交幂等 |
| 团队主管改进 Workflow | L0 [改进模块](../../../crates/core/src/workflow/improvement/) 持有触发、候选、验收和采用回执，L0 [角色讨论](../../../web/src/kit/RoleConversation.tsx) 提交人机反馈。L2 声明 [提案 Workflow](../../../plugins/software-development/catalog/workflows/builtin-workflow-improvement-proposal-v2.json)、主管 Skill、Capability、Delivery 和 Spec。软件仓库试点使用既有 L1 回归能力 | `workflow.improvement.configure`、`query.workflow_improvement`、`conversation.send` 的显式反馈。`cargo test --locked -p devdesk-core workflow_improvement --lib`，[真实仓库验收](../../../tests/live/p5a_improvement.py) |
| 测试工程师改进 Skill | L0 [Capability 契约](../../../crates/domain/src/configuration/source.rs) 声明改进对象，[Skill 改进](../../../crates/core/src/workflow/improvement/skill.rs) 负责候选与证据。L1 `tests.run` 执行隔离测试。L2 [测试方法提案](../../../plugins/software-development/catalog/workflows/builtin-workflow-test-method-proposal-v2.json) 和反馈流程定义角色交付 | 通过相同改进 API 和角色讨论入口触发；验收需冻结旧、新 Skill，比较相同提交与运行条件。 [独立验收入口](../../../tests/live/p5b_skill_improvement.py) |
| DevDesk Manager 改进平台 | L0 [平台改进](../../../crates/core/src/workflow/improvement/platform.rs) 校验目标、范围及交付绑定，L1 提供真实源码工作区和测试，L2 [平台改进提案](../../../plugins/software-development/catalog/workflows/builtin-workflow-platform-improvement-proposal-v4.json) 登记 Feature 并复用正式交付 | 同一改进入口接收失败与经验反馈，领域工作对象按原门禁交付。 [P5c 验收](P5C.md) |
| 配置采用与冻结 | `L0-CONFIG` 解析已保存的项目或工作配置并冻结所选修订。`L0-WORKFLOW` 持有运行使用的配置闭包。`L0-STORE` 保存原修订。`L2-SOFTWARE-POLICY` 发布 Feature、Task 的默认 Standard。`L3-SOFTWARE-UI` 提供设置与历史入口 | `project.configuration.update`、`work.configuration.update`、`query.work_configuration`、`query.workflow_instance`。验证新运行采用已保存配置，旧运行重启后保留原冻结引用 |
| 团队主管冷启动与修订 | `L2-SOFTWARE-POLICY` 声明主管角色、能力和业务标准。`L0-DOMAINS` 提供项目绑定领域的主管声明。`L0-CONFIG` 校验委托并发布不可变修订。`L0-WORKFLOW` 绑定主管控制器，冻结两轮执行并保留回执 | `orchestration.open`、`configuration.change.preview`、`configuration.change.apply`、`workflow.start`、`workflow.execution.reconcile`。验证真实主管在同一隔离项目中的两次发布与执行。 [P5a 验收](P5A.md) |
| 纯 L0 通用工作区 | `L0-HOST` 装配能力与访问边界。`L0-DOMAINS` 验证包声明。`L0-WORKFLOW` 执行空领域自检。`L1-WORKSPACE` 提供通用租约和快照。`L0-WEB` 展示共享入口 | Host `--no-default-features`，`/capabilities`，`workflow.start`，`core.workspace.prepare` / `.snapshot`。验证空领域入口、独立运行、缺失工程能力的拒绝与通用租约 |
| 工程候选回归与合入 | `L2-SOFTWARE-POLICY` 定义源、候选、独立 Green 与人工审批的条件。`L1-GIT` 提供原提交、目标与候选的事实。`L1-TEST` 生成实际测试回执。`L0-WORKFLOW` 依冻结版本核对证据、提交终态 | `tests.run`、`tests.project`、`git.delivery.open`、`git.delivery.merge`。验证候选变化导致测试和适用审批重取，外部状态与可追溯回执一致 |

## 模块、职责与独立验证

| 模块 | 主要源码与状态权威 | 公开边界和直接协作 | 独立验证入口 |
|---|---|---|---|
| `L0-HOST` | [RPC 分派](../../../crates/host/src/workspace/rpc_dispatch.rs)、[调度](../../../crates/host/src/workspace/scheduler.rs)、[项目候选](../../../crates/host/src/workspace/runtime/ready.rs)。Host 持有当前实例围栏、生命周期及会话准入 | HTTP、RPC、SSE 与能力协商。负责向 Core 装配注册的适配实现 | `python tests/entrypoints/lifecycle_contract.py target/debug/devdesk-host` · [调度回归](../sqlite-read-models/SCHEDULING.md) |
| `L0-WORKFLOW` | [按根驱动](../../../crates/core/src/workflow/execution/workflow_driving.rs)、[重试](../../../crates/core/src/workflow/recovery/retries.rs)、[恢复](../../../crates/core/src/workflow/recovery/test_recovery.rs)、[外部结果核对](../../../crates/core/src/workflow/recovery/reconciliation/)。Core 裁决执行状态、版本、派发及恢复资格 | [RPC 合同](../../../crates/spi/src/rpc_contracts.json)。依赖领域规则、持久化与运行端口，扩展事实经注册钩子进入 | `cargo test --locked -p devdesk-core --lib requested_retry_after_reconciliation`。[编排集成](../../../crates/adapters/tests/orchestration.rs) |
| `L0-CONFIG` | [配置应用用例](../../../crates/core/src/configuration/)、[冻结视图](../../../crates/core/src/configuration/adoption/frozen_views.rs)、[源存储](../../../crates/adapters/src/configuration/source_store.rs)。配置发行修订与采用记录持有各自的版本，实例持有原冻结依据 | 配置发布、采用及 `query.*_configuration`。消费 L0 的源契约、配置存储、领域版本绑定 | `cargo test --locked -p devdesk-adapters --features test-fixtures --test standard_snapshots` |
| `L0-STORE` | [资源提交](../../../crates/adapters/src/storage/resource_commits/)、[调度提示](../../../crates/adapters/src/workflow/scheduling_read.rs)、[对象计数](../../../crates/adapters/src/storage/resource_commits/owners/rollup.rs)。SQLite 保存已提交版本、幂等键、事实和事件 | `ResourceCommitStore`。由应用层准备可提交变更，适配器原子核对与持久化 | `cargo test --locked -p devdesk-adapters --test resource_commits concurrent_replays_precede_version_checks_and_commit_once` |
| `L0-DOMAINS` | [扩展管理](../../../crates/core/src/extension_spi/)、[领域包运行](../../../crates/adapters/src/domain_packages/)。清单、激活代次和能力绑定决定准入 | 包安装、激活、`/capabilities`、L1 SPI、Worker 协议。消费路由的作用域、版本化包和扩展描述符 | `cargo test --locked -p devdesk-host --no-default-features pure_l0_host_runs_non_engineering_domain_and_gates_engineering_packages` |
| `L0-WEB` | [共享外壳](../../../web/src/core/)、[Web SDK](../../../web/src/sdk/)、[Kit](../../../web/src/kit/)。界面按 Host 状态、项目作用域与领域代次读取和显示 | Web SDK、Kit、领域贡献和能力桥。步骤复用 [Workflow 视图](../../../web/src/kit/WorkflowInstanceView.tsx) | `npm --prefix web run test:e2e -- core-workbench.spec.ts`。`node scripts/check/check-web-boundaries.mjs` |
| `L1-WORKSPACE` | [通用工作区扩展](../../../crates/adapters/src/extensions/core_workspace.rs)。工作区目录、租约和有界快照是宿主事实 | `core.workspace/1`，工作区准备、写入、快照、导出和租约端口。经注册进入 L0 调度与证据链 | `cargo test --locked -p devdesk-adapters --features test-fixtures --test phase4_l2_capabilities phase4_wms_reconcile_5000_sku_index_atomic_patch_and_core_workspace` |
| `L1-GIT` | [交付恢复](../../../crates/engineering/src/delivery_recovery/recovery.rs)、[Git/托管适配](../../../crates/engineering-adapters/src/)。Git/托管平台提供分支、提交和 PR 的外部事实，Core 提交工作流结果 | `engineering.git/1`、`git.delivery.open`、`git.delivery.merge` 和相关核对钩子。依赖 L0 SPI、Git/托管端口与已声明的 L2 回调契约 | `cargo test --locked -p devdesk-engineering-adapters --features test-fixtures --test configured_workflows retry_`，其中发布超时/核对测试使用明确的端口夹具 |
| `L1-TEST` | [测试扩展规则](../../../crates/engineering/src/testing/mod.rs)、[宿主测试执行器](../../../crates/engineering-adapters/src/execution/command_tests.rs)。返回绑定确切版本的实际测试回执 | `engineering.tests/1`、`tests.run`、`tests.project`。消费固定运行镜像、项目测试配置、候选引用和领域报告器 | [`command_tests`](../../../crates/engineering-adapters/tests/command_tests.rs) 与 [`delivery_acceptance`](../../../crates/engineering-adapters/tests/delivery_acceptance.rs)。真实 Docker 用例显式运行 |
| `L2-SOFTWARE-POLICY` | [领域 Worker](../../../plugins/software-development/runtime/worker.mjs)、[Feature 与 Task 工作流](../../../plugins/software-development/catalog/workflows/)。领域包定义交付条件与业务证据 | 清单声明的处理器、钩子与 `operation_evidence`。消费公开 L0/L1 能力和冻结业务输入 | `node --test tests/entrypoints/domain_delivery_evidence.mjs` |
| `L3-SOFTWARE-UI` | [软件开发工作台](../../../plugins/software-development/web/src/)、[主管流程](../../../plugins/software-development/web/src/workflow/manager/WorkflowController.tsx)。页面使用 Core 投影和原回执 | [页面贡献](../../../plugins/software-development/ui/contributions.json)、共享 Web SDK/Kit、公开 RPC。使用 L0 的共享步骤卡和请求上下文 | `npm --prefix web run test:e2e -- workflow-read-isolation.spec.ts --grep 'reconciliation shows\|cancelled workflow\|passing Red baseline'`。[配置界面用例](../../../tests/browser/software-development/configuration-loading.spec.ts) |

## P0 目录归并

### Rust workspace 模块入口

源码根目录数只计 `src/` 直接下的 `.rs` 文件，包含 `lib.rs` 或 `main.rs`。各模块适用的处理规则、状态权威和集成场景继续按上面的稳定标识查找。

| 层与 crate | 根目录 Rust 文件数 | 归并后的职责入口 | 可单独运行的验收 |
|---|---:|---|---|
| L0 `devdesk-domain` | 28 → 5 | [聚合与导出](../../../crates/domain/src/lib.rs) · [纯配置规则](../../../crates/domain/src/configuration/) · [工作流规则](../../../crates/domain/src/workflow/) · [交付规则](../../../crates/domain/src/delivery/) · [项目记录](../../../crates/domain/src/records/) · [错误契约](../../../crates/domain/src/error/) · [运行](../../../crates/domain/src/execution/) · [Agent](../../../crates/domain/src/agents/) · [权限](../../../crates/domain/src/permissions/) | `cargo test --locked -p devdesk-domain` |
| L0 `devdesk-spi` | 7 → 1 | [协议与协商](../../../crates/spi/src/protocol/) · [扩展注册](../../../crates/spi/src/extensions/) · [事务与资源类型](../../../crates/spi/src/resources/)。RPC 清单仍由原路径供 SDK 和工具读取 | `cargo test --locked -p devdesk-spi` |
| L0 `devdesk-core` | 10 → 1 | [应用入口与端口](../../../crates/core/src/application/) · [运行协调](../../../crates/core/src/runtime/) · [工作流](../../../crates/core/src/workflow/) 内按编排、运行、计划、证据、读取和恢复定位 · [配置](../../../crates/core/src/configuration/) 内按目录、采用、规则及运行分工 · [会话及对话](../../../crates/core/src/session/) | `cargo test --locked -p devdesk-core --lib`。通过 `workflow_recovery` 选择恢复子模块 |
| L0 `devdesk-adapters` | 1 → 1 | [配置](../../../crates/adapters/src/configuration/) · [SQLite 与产物](../../../crates/adapters/src/storage/) · [Harness](../../../crates/adapters/src/harness/) · [运行准备](../../../crates/adapters/src/runtime/) · [领域包](../../../crates/adapters/src/domain_packages/) · [生命周期](../../../crates/adapters/src/lifecycle/) 等现有分组延续 | `cargo test --locked -p devdesk-adapters --features test-fixtures --test orchestration` |
| L1 `devdesk-engineering` | 18 → 1 | [扩展端口与装配支持](../../../crates/engineering/src/extension/) · [平台交付、发布和计划](../../../crates/engineering/src/platform/) · [交付恢复](../../../crates/engineering/src/delivery_recovery/) · [仓库](../../../crates/engineering/src/repository/) · [测试配置与候选证据](../../../crates/engineering/src/testing/) · [工作区](../../../crates/engineering/src/workspace/) | `cargo test --locked -p devdesk-engineering --lib`。通过 `delivery_recovery` 选择恢复子模块 |
| L1 `devdesk-engineering-adapters` | 12 → 1 | [Git 实现](../../../crates/engineering-adapters/src/git/) · [GitHub 认证、发布与交付](../../../crates/engineering-adapters/src/github/) · [Docker 测试执行](../../../crates/engineering-adapters/src/execution/) · [存储迁移](../../../crates/engineering-adapters/src/storage/) | `cargo test --locked -p devdesk-engineering-adapters --features test-fixtures --test git_resources`。真实 Docker 入口见 `L1-TEST` |
| L0 `devdesk-host` | 22 → 1 | [HTTP 装配根](../../../crates/host/src/main.rs) · [会话与事件传输](../../../crates/host/src/transport/) · [领域准入与沙箱](../../../crates/host/src/domains/) · [生命周期](../../../crates/host/src/lifecycle/) · [工作区配置、记录、运行](../../../crates/host/src/workspace/) · [测量夹具](../../../crates/host/src/diagnostics/) | `cargo test --locked -p devdesk-host --no-default-features`。Host 生命周期可独立走 HTTP |

Domain 的 `agent_context.rs`、`agent_task.rs`、`model_provider.rs`、`permission_profile.rs` 是 [Harness 安装指纹](../../../crates/adapters/src/harness/contract.rs) 的源码输入。本轮保持路径和字节，兼容仍按原构建指纹验证的旧绑定。crate 公共模块名和重导出保持现有入口，目录分组从 `lib.rs` 或 `main.rs` 可追踪。返回的源码诊断位置随文件与行号移动。

### 重试与恢复场景的四层定位

| 层与模块 | 归并后的入口 | 下一步定位 |
|---|---|---|
| L0 `L0-WORKFLOW` | [Core 工作流恢复模块](../../../crates/core/src/workflow/recovery/mod.rs) | 自动及人工重试到 `retries.rs`，草稿到 `retry_drafts.rs`，经理修复到 `repair_attempts.rs`，独立测试恢复到 `test_recovery.rs`，核对准入与回执到 `reconciliation/` |
| L1 `L1-GIT` | [工程交付恢复模块](../../../crates/engineering/src/delivery_recovery/mod.rs) | 冻结交付动作恢复在 `recovery.rs`，已完成发布的精确回执复用在 `publication_retry.rs` |
| L2 `L2-SOFTWARE-POLICY` | [工作流](../../../plugins/software-development/catalog/workflows/)与[处理器](../../../plugins/software-development/runtime/worker.mjs) | 检查恢复所需的证据、交付条件和冻结业务规则 |
| L3 `L3-SOFTWARE-UI` | [软件开发工作流 Web 模块](../../../plugins/software-development/web/src/workflow/) | `WorkflowScope.tsx` 装配流程界面，`manager/` 管主管操作与审批，`records/` 管执行证据和上下文，`materials/` 管材料浏览 |

## 从一次改动选测试

例如调整「已取消的步骤允许查原结果」。从 `workflow.execution.reconcile` 找到 `L0-WORKFLOW` 的准入规则、`L0-WEB` 的步骤按钮与 `L3-SOFTWARE-UI` 的入口。若影响外部发布结果的判定，沿 `L1-GIT` 查核对和已授予 PR 的负向用例。若改变回执提交或原命令重放，追加 `L0-STORE` 的幂等测试。该场景保留取消后禁止重发、原回执版本和错误显示三类断言。使用同一候选的单独测试与跨模块证据来收敛改动范围。
