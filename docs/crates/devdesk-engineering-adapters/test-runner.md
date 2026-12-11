# 受管 Docker 测试执行器

生产执行器 `CommandTests` 位于 `src/execution/command_tests.rs`，实现 `devdesk_engineering::ports::Tests`。crate 继续导出 `CommandTests` 和原有的 `tests` 模块入口。 [生产实现](../../../crates/engineering-adapters/src/execution/command_tests.rs) · [工程端口](../../../crates/engineering/src/extension/ports.rs)

## 核心职责与隔离边界

`CommandTests` 为 `engineering.tests/1`（`tests.run` / `tests.project`）提供可审计、可复现的工程测试执行：

1. **无凭据隔离容器**：每次测试运行在独立的、由 Host 拥有生命周期的 Docker 容器中执行（复用 `devdesk_adapters::docker` 原语），不挂载任何模型/GitHub/集成凭据，也不暴露 Docker socket。
2. **固定修订源码**：测试源码必须来自 `CliGit` 导出的精确固定修订（绝不信任工作目录里的未封存变更），配合冻结计划中的测试命令、环境配方与领域包提供的 `reporters` 脚本。
3. **事实独立于模型输出**：测试成功/失败与结构化报告完全由容器退出码和受管报告器产物决定，绝不从 Agent 自然语言回复推断测试通过。
4. **完整异步操作语义**：
   - **启动**：基于唯一 `operation_id` 标记容器并记录容器回执，避免重复创建；
   - **`poll`**：只读观察容器运行态与有界日志/报告产物；
   - **`stop`**：显式停止测试容器并核验进程不再运行；
   - **`cleanup`**：在原始回执落盘入库后，安全清理测试容器、只读源码导出与临时目录；
   - **`reconcile`**：在进程重启、超时或回执丢失时，按 `operation_id` 只读核对既有容器与产物状态，不盲目重跑或制造孤儿容器。

## 相关集成测试

- **[tests/command_tests.rs](../../../crates/engineering-adapters/tests/command_tests.rs)**：验证 `CommandTests` 固定修订导出、容器执行、超时/停止与清理回执。
- **[tests/configured_workflows.rs](../../../crates/engineering-adapters/tests/configured_workflows.rs)**：验证工作流编译与运行对 `engineering.tests/1` / `engineering.git/1` 扩展组的准入约束（包括未声明扩展组时拒绝调用工程处理器）。
- **[tests/delivery_acceptance.rs](../../../crates/engineering-adapters/tests/delivery_acceptance.rs)**：结合生产 `CliGit` 与 `CommandTests` 的完整本地交付门禁验收。
