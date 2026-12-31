# 后台调度与跨项目协调

开发 Host 由 [workspace/scheduler.rs](../../../crates/host/src/workspace/scheduler.rs) 的 `Workspace::tick` 与 [background.rs](../../../crates/host/src/workspace/runtime/background.rs) 的 `Background` 推进各项目已持久化的待执行意图，并负责项目间的公平、故障隔离和停机排空。领域服务请求由独立线程调度，见[领域服务](domains-and-templates.md)。集群的领取循环见[集群角色](cluster-roles.md)。

## 1. `Background`

`Background` 是进程内的有界调度协调器，主要入口有 `spawn`、`poll`、`stage_due`、`stage_finished` 与 `stop_and_drain`。

- **去重**：同一项目的同一阶段同时只运行一个后台任务。HTTP 请求和资源提交不获取调度器锁。
- **唤醒**：新意图入库、MCP 工具调用到达或 Harness 推送提示（`subscribe_wakeup`）时触发 `Wake`。唤醒丢失只会推迟执行，状态以数据库为准。

## 2. 9 个 `SchedulingStage`

每轮 `Workspace::tick` 先回收已完成的后台任务，按需执行目录摘要、经验索引和配置同步维护，再读取各项目的 `scheduling_read` 提示与活跃运行计数，按可用名额安排以下阶段。实际次序以 `SchedulingStage::ALL` 为准，从 `Conversations`、`Workflows` 开始。

| 阶段 | 内容 |
|---|---|
| `Conversations` | 会话启动、轮次派发、协议轮询与回收 |
| `Workflows` | 待处理意图、输出接纳与规则求值 |
| `Controllers` | 经理事件与唤醒 |
| `Tools` | 外部 HTTP/MCP 工具的轮询与核对 |
| `Platform` | 平台工具的准备、执行、观察与回执回复 |
| `Extensions` | 通用扩展账本中的操作与回执核对，包含仓库操作 |
| `PlanChanges` | 计划变更的等待停止与提交 |
| `Segments` | 分段委托的确定性动作 |
| `Drivers` | 确定性 Rust 工作流驱动 |

`Workflows`、`Controllers`、`Segments`、`Drivers` 只处理已提交的事实。一次执行没有改变任何东西时，下一次要等到有新提交，或满 1 秒兜底，避免等待委托的经理让调度空转。项目只剩这四类阶段时，提示也按提交、到期时间或 1 秒兜底重新计算。其余阶段还要轮询数据库以外的对象，不受此限。

各阶段只调用 `Engine` 的公开方法。后台任务入队后，执行前仍要重新核对数据库中的资格与版本。

## 3. 公平、隔离与停机

- **公平**：项目轮转与 `Engine` 内的分页游标防止单个未就绪项目长期占用队首。单个项目读取失败不影响其他项目。
- **未知容量**：读不到某个项目的活跃运行计数时，按该项目的并发额度已占满计算，不会超发。
- **停机**：先阻断新阶段入队，`stop_and_drain` 等待已派发的阶段结束并汇总错误，再由 `Engine::stop_owned_runtime` 核对所属容器已停止。

相关验证：[workspace/tests.rs](../../../crates/host/src/workspace/tests.rs)、[workflow_live.rs](../../../crates/host/src/workspace/runtime/workflow_live.rs) 与 `tests/entrypoints/lifecycle_contract.py`。
