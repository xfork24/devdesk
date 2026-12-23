# 领域包目录、模板编排与性能回归

Host 的领域请求从 [domains/mod.rs](../../../crates/host/src/domains/mod.rs) 进入，模板用例由 [workspace/configuration/templates.rs](../../../crates/host/src/workspace/configuration/templates.rs) 装配。多库历史与实跑夹具随各自模块保留，性能基准集中在 `diagnostics/`。

## 1. 领域包目录、静态资源与 `ProjectReader`（[domains/mod.rs](../../../crates/host/src/domains/mod.rs)）

`domains/mod.rs` 是领域平台在 Host 层的总入口，向各类客户端提供以下能力。

1. **RPC 路由拦截（`method` 与 `dispatch`）**。处理 `domain.*`、`query.domain.*`、`extension.external.*` 及已注册扩展拥有的 RPC。
   - 处理领域包的安装、激活、停用、卸载、项目绑定与外部存储迁移/删除（对除 `domain.project.remove` 外的项目级方法强制调用 `workspace.require_listed_project`）；
   - 通过 `adopt_extension_tools` 装配项目的扩展工具。领域包运行端按 `requires.extensions` 从已注册扩展配置包中筛选工具。 [Host 装配](../../../crates/host/src/domains/mod.rs) · [领域包工具筛选](../../../crates/adapters/src/domain_packages/package.rs)
   - 执行领域自定义只读查询，并把扩展注册的 RPC 分派给对应处理器。
2. **`ProjectReader`（实现 `devdesk_core::ports::DomainReader`）**：供 `Engine` 与 `core::extensions` 回调，按项目冻结的领域包摘要定位归档、采集 `CoreInputProvider` 事实并在 `adapters::domain_packages::worker` 沙箱中执行绑定 hook（`worktree_branch`、`pull_request_creation`、`test_discovery`）或读取扩展资源（`reporters`、`authoring_guidance`）及实体 Schema。
3. **代次事件流**。`GET /domain-events` 报告已启用领域的列表和目录时钟。项目流按目标领域的代次管理。
4. **前端资源**。`GET /domain-assets/{domain_id}/{epoch}/{digest}/{*path}` 在核验领域与版本后为同源场景提供脚本和样式。默认隔离页面由 [domains/sandbox.rs](../../../crates/host/src/domains/sandbox.rs) 提供页面和受令牌约束的资产及能力桥授权。

### 委托、交接与发布

| 模块 | 职责 |
|---|---|
| [domains/delegation.rs](../../../crates/host/src/domains/delegation.rs) | 项目级委托接口与同 Host 传输：来源项目保留发件箱，只有目标项目能接纳合同并创建工作 |
| [domains/handoff.rs](../../../crates/host/src/domains/handoff.rs) | 只依据不可变且已授权的交付回执构建受管 SDK 归档，接收项目得到新材料而非源码路径 |
| [domains/release.rs](../../../crates/host/src/domains/release.rs) | 用同一份包字节完成构建、试装、上线与交接核验 |
| [domains/preflight.rs](../../../crates/host/src/domains/preflight.rs) | 接受申请前的一次性预检，列出全部缺口，只报告不修复 |
| [domains/l1.rs](../../../crates/host/src/domains/l1.rs) | L1 能力的只读发现 |

## 2. 模板目录与重置作业编排（[templates.rs](../../../crates/host/src/workspace/configuration/templates.rs)）

`templates.rs` 编排内核出厂模板与领域包模板的目录读取、对比及全量重置：

- 协调 `core::templates`、`core::template_reset_jobs` 与 `adapters::configuration_reset`，在重置目录时严格保留历史项目与已运行工作流所绑定的不可变源修订；
- 将长耗时重置拆为可追踪的耐久作业，避免前端超时或中断导致目录处于半重置状态。

## 3. 内置测试与性能回归夹具模块

`crates/host/src/` 下还包含以下仅在测试或显式性能基准下使用的模块（均为 `#[cfg(test)]` 或 opt-in 入口，绝不污染生产运行路径）：

| 模块 | 用途与边界 |
|---|---|
| [history_tests.rs](../../../crates/host/src/workspace/records/history_tests.rs) | 验证全局库与多项目库物理隔离、合并历史查询与运营分页不重建聚合状态 |
| [workflow_live.rs](../../../crates/host/src/workspace/runtime/workflow_live.rs) | 工作流实时调度与端到端状态流转验证 |
| [active_frontend_performance.rs](../../../crates/host/src/diagnostics/active_frontend_performance.rs) | 本地 opt-in HTTP 回归夹具（真实资源提交与调度器，无模型 I/O），用于观测高并发读与事件尾流开销 |
| [loading_performance.rs](../../../crates/host/src/diagnostics/loading_performance.rs) | 显式离线冷加载性能基准，仅接受已复制的兼容隔离数据集 |
| [performance_history.rs](../../../crates/host/src/diagnostics/performance_history.rs) | 为性能基准生成带明确标签的类型化历史夹具（不伪造任何外部副作用或模型完成记录） |
| [workflow_snapshot.rs](../../../crates/host/src/diagnostics/workflow_snapshot.rs) | 仅测试用的工作流快照诊断 |
| [performance_repository.rs](../../../crates/host/src/diagnostics/performance_repository.rs) | 仅测试用的私有本地仓库种子构造器，基于真实 Git 回执初始化 |

相关验证：`tests/entrypoints/domain_packages.mjs`、`tests/entrypoints/domain_release.mjs` 与 `cargo test -p devdesk-host --locked`。
