# 领域运行时第二轮实施和验收

[返回任务清单](PLAN.md) · [首轮记录](EXECUTION.md) · 本地证据以工作树外 `../verification/v2/` 为根。继续沿用用户指定的独立本地进程模拟远端、点检日报样本和代理测试审批。仅运行定向验收。

## R0.1 单机基线

2026-12-27 记录实现分支 HEAD `36d4076b0`，分叉于 `5a2269966`。本机 main 已前进至 `2722865f9`，不在本次工作树合并范围。用 `git diff --name-only 5a2269966...2722865f9` 核对。合并时重点复核 controller 下的调用及可能动作、workflow_evaluation 与 workflow_readiness 的重评估、resource_commits 的 read_revision 和 read_value，以及改进分配和驱动逻辑。Rust 1.99.1、Python 3.15.3、Node 26.15.0、Docker 29.10.2。包 SHA256 为 `38258e3f28608d6387dd02fcd18d6c847f7d3ead818b246ac941a01924dec539`。

| 单机场景 | 归一化序列 |
|---|---|
| confirm | request.accepted → request.started → progress → interaction.required → interaction.resolved → progress → request.completed |
| cancel | request.accepted → request.started → progress → interaction.required → request.cancelling → request.cancelled |
| silent | request.accepted → request.started → progress → request.completed |
| file | request.accepted → request.started → progress → progress → progress → file.available → progress → request.completed |
| 委托 | source_started → admitted(received,2) → target_started(received,2) → reported(4) → accepted(5) |
| 人工重试 | fixture_send_failed → failed(not_applied) → workflow.step.retry → 同步骤会话第 2 轮，保留首轮输入和前次执行引用 → conversation.send 被接纳 |
| 未知副作用 | needs_reconciliation → unknown → 拒绝人工重发 |

使用冻结的原 Host 跑 `domain_runtime.py --topology processes --suite P` 和 `delegation_restart.py --sdk sdk/domain`，每个委托边界杀进程再启动，共 5 次，最终只有同一条委托。委托首次缺 defusedxml，切换至点检依赖环境成功。人工重试使用基线归档执行 `cargo test --locked -p devdesk-adapters --features test-fixtures --test orchestration child_agent_retry_preserves_document_inputs`，首次缺 test-fixtures，补上后 1/1。另跑原 core 用例 requested_retry 1/1。见 base/parity.json、delegate.log、manual2.log、retry.log。各序列来自相应的实测事件或已断言状态，互相独立。原副作用测试及复用的 OCR、并发路径见首轮 R0 和 P/D/L，施工日报专用脚本的业务断言不套用到点检包。
