# 领域包目录、领域服务与模板

本页说明开发 Host 中与领域有关的三部分：领域包的安装与交付（`domains/`）、领域服务请求的执行（`services/`），以及模板目录（`workspace/configuration/templates.rs`）。性能基准夹具在 `diagnostics/`。

## 1. 领域包目录与 `ProjectReader`（[domains/mod.rs](../../../crates/host/src/domains/mod.rs)）

1. **RPC 分发（`method` 与 `dispatch`）**：处理 `domain.*`、`query.domain.*`、`extension.external.*` 及已注册扩展拥有的 RPC。
   - 领域包的安装、激活、停用、卸载、项目绑定与外部存储迁移。除 `domain.project.remove` 外，项目级方法都先调用 `workspace.require_listed_project`。
   - `adopt_extension_tools` 装配项目的扩展工具。领域包运行端按 `requires.extensions` 从已注册扩展的配置包中筛选工具。[工具筛选](../../../crates/adapters/src/domain_packages/package.rs)
   - 执行领域自定义的只读查询，并把扩展注册的 RPC 分派给对应处理器。
2. **`ProjectReader`**：实现 `devdesk_core::ports::DomainReader`。它按项目绑定的领域包摘要定位归档，采集 `CoreInputProvider` 事实，在 `domain_packages::worker` 沙箱中执行绑定的 hook（`worktree_branch`、`pull_request_creation`、`test_discovery`），或读取扩展资源（`reporters`、`authoring_guidance`）与实体 Schema。
3. **代次事件流**：`GET /domain-events` 报告已启用领域与目录时钟。
4. **前端资源**：`GET /domain-assets/{domain_id}/{epoch}/{digest}/{*path}` 核验领域与版本后提供脚本和样式。隔离页面、受令牌约束的资产和页面能力授权由 [domains/sandbox.rs](../../../crates/host/src/domains/sandbox.rs) 提供。

### 委托、交接与发布

| 模块 | 职责 |
|---|---|
| [domains/delegation.rs](../../../crates/host/src/domains/delegation.rs) | 项目级委托接口与同 Host 传输。来源项目保留发件箱，只有目标项目能接纳合同并创建工作 |
| [domains/protocol.rs](../../../crates/host/src/domains/protocol.rs) | 某一类委托在通用账本之上附加的规则。通用委托代码只通过这里的 hook 调用它们 |
| [domains/handoff.rs](../../../crates/host/src/domains/handoff.rs) | 依据已授权的交付回执构建受管 SDK 归档，接收项目得到新材料，不得到源码路径 |
| [domains/release.rs](../../../crates/host/src/domains/release.rs) | 用同一份包字节完成构建、试装、上线与交接核验 |
| [domains/preflight.rs](../../../crates/host/src/domains/preflight.rs) | 接受申请前的一次性预检，列出缺口，不修复 |
| [domains/l1.rs](../../../crates/host/src/domains/l1.rs) | L1 能力的只读发现 |

## 2. 领域服务（`services/`）

外部调用方、工作台页面和其他服务提交的请求写入数据集的 `domain-services.sqlite3`，由后台线程执行，客户端调用不会直接驱动步骤。

| 模块 | 职责 |
|---|---|
| [mod.rs](../../../crates/host/src/services/mod.rs)、[requests.rs](../../../crates/host/src/services/requests.rs)、[store.rs](../../../crates/host/src/services/store.rs) | `service.*` 方法、请求受理与查询、服务账本 |
| [rest.rs](../../../crates/host/src/services/rest.rs)、[openapi.rs](../../../crates/host/src/services/openapi.rs)、[problem.rs](../../../crates/host/src/services/problem.rs) | `/v1` REST 绑定、OpenAPI 描述与错误格式。与 RPC 走同一个分发函数 |
| [runner.rs](../../../crates/host/src/services/runner.rs)、[runner/local.rs](../../../crates/host/src/services/runner/local.rs) | 调度与步骤执行。`local.rs` 是唯一接触项目 `Engine`、材料和会话的端口层 |
| [operations.rs](../../../crates/host/src/services/operations.rs)、[operations/atomic.rs](../../../crates/host/src/services/operations/atomic.rs) | 操作日志与本地事务账本，核对 `execution_v1` 能力，本地库存原子组 |
| [calls.rs](../../../crates/host/src/services/calls.rs)、[registry.rs](../../../crates/host/src/services/registry.rs)、[controller.rs](../../../crates/host/src/services/controller.rs) | 服务间调用、依赖绑定，以及由工作流发起的服务请求 |
| [workflow.rs](../../../crates/host/src/services/workflow.rs)、[watching.rs](../../../crates/host/src/services/watching.rs)、[business.rs](../../../crates/host/src/services/business.rs) | 请求自己的工作流、对工作流进展的等待、业务级凭据 |
| [release.rs](../../../crates/host/src/services/release.rs)、[pilot_run.rs](../../../crates/host/src/services/pilot_run.rs) | 试用、发布映射和首单 |
| [webhooks.rs](../../../crates/host/src/services/webhooks.rs)、[feed.rs](../../../crates/host/src/services/feed.rs) | 事件外发与作用域变更流 |

`start_scheduler` 启动名为 `devdesk-service-scheduler` 的线程，使用独立的 tokio 运行时。每个请求同时只有一个执行者，每次最多推进 16 步。步骤通过 [`service_runtime::reduce`](../../../crates/core/src/service_runtime/continuation.rs) 提交，失败由 `decision::decide` 归类，其中技术与容量类的延迟重试（`Defer`）不设重试次数上限（按次数退避拉长间隔）。调用次序见[跨 Crate 调用链](../execution-flows.md)链路 5。

开发 Host 不派发外部业务操作：

- 普通事务声明登记后停在 `transaction_authorization_required`。
- 目标为 `local.inventory` 的原子组由操作员通过 `service.transaction.local` 处理：`review` 查看，`define` 登记库存，`approve` 批准并写入项目库，`rollback` 撤回。
- 声明 `execution_v1` 的服务从 `DEVDESK_EXECUTION_PROFILE` 指定的文件读取能力快照，它的 Agent 步骤只使用文件中登记的回执，不启动模型。

生产环境的行为见[集群角色](cluster-roles.md)。

## 3. 模板目录与重置（[templates.rs](../../../crates/host/src/workspace/configuration/templates.rs)）

`templates.rs` 读取、对比和重置内核出厂模板与领域包模板。它协调 `core` 的 `templates`、`template_reset_jobs` 与 `adapters` 的 `configuration_reset`。重置作业持久化推进进度，中断后可以续做。历史项目与已运行工作流绑定的源修订保持不变。

## 4. 测试与性能夹具

下列模块为 `#[cfg(test)]` 或 opt-in 入口，生产路径不使用。

| 模块 | 用途 |
|---|---|
| [effect_tests.rs](../../../crates/host/src/services/effect_tests.rs) | 服务效果的意图、回执、取消、本地原子组与冷恢复 |
| [history_tests.rs](../../../crates/host/src/workspace/records/history_tests.rs) | 全局库与多项目库隔离、合并历史查询与分页 |
| [workflow_live.rs](../../../crates/host/src/workspace/runtime/workflow_live.rs) | 工作流实时调度与状态流转 |
| [active_frontend_performance.rs](../../../crates/host/src/diagnostics/active_frontend_performance.rs) | HTTP 高并发读与事件尾流基准，使用真实提交与调度器，不调用模型 |
| [loading_performance.rs](../../../crates/host/src/diagnostics/loading_performance.rs) | 离线冷加载基准，只接受已复制的隔离数据集 |
| [performance_history.rs](../../../crates/host/src/diagnostics/performance_history.rs) | 为基准生成带标签的历史夹具 |
| [workflow_snapshot.rs](../../../crates/host/src/diagnostics/workflow_snapshot.rs) | 工作流快照诊断 |
| [performance_repository.rs](../../../crates/host/src/diagnostics/performance_repository.rs) | 基于真实 Git 回执的私有仓库种子 |

相关验证：`tests/entrypoints/domain_packages.mjs`、`tests/entrypoints/domain_release.mjs`、`tests/entrypoints/domain_services.py`、`tests/entrypoints/service_lifecycle.py`，以及 `cargo test -p devdesk-host --locked services::` 和 `domains::`。
