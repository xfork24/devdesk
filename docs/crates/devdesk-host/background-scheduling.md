# 后台调度与跨项目协调

Host 通过 [workspace/scheduler.rs](../../../crates/host/src/workspace/scheduler.rs) 的 `Workspace::tick` 与 [background.rs](../../../crates/host/src/workspace/runtime/background.rs) 的 `Background` 持续驱动所有持久化的待执行意图，同时保障多项目之间的并发公平性、故障隔离与可验证的优雅停机。

## 1. `Background` 调度循环（[background.rs](../../../crates/host/src/workspace/runtime/background.rs)）

`Background` 是进程内的有界调度协调器，核心原语包括 `Wake`、`spawn`、`poll`、`stage_due`、`stage_finished` 与 `stop_and_drain`：

- **去重而非业务锁**：`Background` 仅用于对相同项目与相同协调阶段的后台任务去重；普通 HTTP 请求和 SQLite 资源提交**绝不**获取调度器锁，避免前台交互被后台 I/O 阻塞。
- **事件唤醒与按需轮询**：当新意图入库、MCP 工具调用到达或 Harness 推送唤醒提示（`subscribe_wakeup`）时触发 `Wake`，减少空转；但唤醒提示丢失绝不影响正确性，所有权威状态仍以数据库记录为准。

## 2. 驱动 9 个 `SchedulingStage`

每轮 `Workspace::tick` 先回收已完成的后台任务，按需执行目录摘要、经验索引和配置同步维护，再读取各项目的 `scheduling_read` 提示与活跃运行计数，按可用并发配额安排 `devdesk_core::SchedulingStage` 中的 9 个阶段。下面按职责列出，实际次序以 `SchedulingStage::ALL` 为准（从 `Conversations`、`Workflows` 开始）：

1. `Controllers`（经理事件与唤醒）
2. `Tools`（外部 HTTP/MCP 工具轮询与核对）
3. `Platform`（平台工具准备、执行、观察与回执回复）
4. `Extensions`（按通用扩展账本推进操作并核对回执，包含 Git 仓库操作）
5. `Conversations`（会话启动、轮次派发、协议轮询与回收）
6. `Workflows`（待处理意图驱动、输出接纳与规则求值）
7. `PlanChanges`（计划变更等待停止与提交）
8. `Segments`（分段委托确定性动作推进）
9. `Drivers`（确定性 Rust 工作流驱动）

所有阶段都只是调用 `Engine` 的公开应用方法；即便后台闭包已经排入队列，真正执行前仍须重新核对数据库中的最新资格与版本，防止基于陈旧提示重复派发。

## 3. 公平性、故障隔离与优雅停机

- **防饥饿与故障隔离**：通过项目轮转与 `Engine` 内的分页游标避免单个未就绪项目长期霸占队首；单个项目读取失败或异常不会中断其他项目的调度推进。
- **未知容量保守处理**：若某个项目的当前活跃运行计数读取失败，调度器绝不把未知计数当作 `0` 而超发任务，而是保守保留配额，避免压垮宿主机 Docker 资源。
- **优雅停机协调**：收到停机信号后，先阻断新阶段入队，调用 `stop_and_drain` 等待已派发阶段收敛并汇总错误，再交给 `core::live_runs` 逐一核对所属容器停止证明，确保进程退出前没有失控的写进程残留。

相关验证：[workspace/mod.rs](../../../crates/host/src/workspace/mod.rs) 内联单项目故障隔离回归测试、[workflow_live.rs](../../../crates/host/src/workspace/runtime/workflow_live.rs) 与 `tests/entrypoints/lifecycle_contract.py`。
