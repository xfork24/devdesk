# P5b 测试工程师的 Skill 改进

[原始验收方案与输入](acceptance/README.md)

## 实现

软件开发包提供可选的测试工程师 Agent、提案与反馈 Workflow、Skill、Spec 和 Delivery。Agent 使用 L0 的自我改进 Capability 协议，默认绑定 Codex Harness 与 GPT‑6.2 Sol High。通过新的 Capability 修订切换 Model、Harness 和所需资源。这一试点选择一个确切的 Agent 作为项目测试工程师和提案者，对照期间两版保持同一 Model、Harness、权限和其他方法资源。 [角色 Capability](../../../plugins/software-development/catalog/capabilities/builtin-capability-test-method-improvement-gpt-6-2-sol-codex-v2.json) · [L0 配置](RSI.md#l0-自我改进-capability)

1. 已启用项目策略时，Host 把完成的外部测试断言失败、报告摘要、执行记录和触发步骤原样关联到改进请求。从 Agent 经验发起的反馈保留原消息和经验快照，通过同一入口投递。
2. 测试工程师依据冻结的 Skill 与证据生成完整候选正文。Host 创建独立的 Skill、Capability、Agent 修订，只替换授权的 Skill 正文及直接引用。候选的可改范围由项目策略校验。
3. Host 先复跑旧 Skill，按预先冻结的条件复现原失败，再运行候选处理相同用例。实际隔离测试输出包含 Git 提交、Docker 镜像、运行器、权限、用例计数和报告摘要。核对同一环境、工作流、Model、Harness 和实际装载的 Skill 版本。原预期无法复现时保留回执并拒绝采用。
4. 验收通过后，Host 原子更新项目角色绑定和改进策略的基线，再实际复跑并把采用、验证和使用回执送回提案 Agent。另一类失败的对照条件需要由项目操作员登记。回退以原 Agent 引用创建新项目配置，并恢复该策略的确切基线引用。原运行保留各自的冻结配置和产物。

[L0 实现](../../../crates/core/src/workflow/improvement/) · [L2 提案](../../../plugins/software-development/catalog/workflows/builtin-workflow-test-method-proposal-v1.json) · [L2 反馈](../../../plugins/software-development/catalog/workflows/builtin-workflow-test-method-feedback-v1.json)

## 验收设计

使用 `xfork24/devdesk-project-2` 的实际源码提交 `fb319c0397699638c101d8ea335fb349ea2aec65`。隔离 Host 使用本机 Git 镜像和夹具仓库元数据，附加独立 Node.js 断言。试点 Worker 将测试工程师选择的验收来源映射到预先冻结的测试文件。DevDesk 通过 L1 `tests.run` 在 Docker 中执行实际断言。改进文本与方法决策均来自 Codex 会话。此试点的远端 Git 读写由本机夹具替代。

第一轮由验收来源选择错误产生断言失败。原用例检查欢迎标题，保留用例检查页面简介。第二轮由 Agent 经验反馈提出新签署规范优先的规则。独立验收同时核对原反例、第二个新签署规范场景和普通验收条款场景。

一次较早的试跑中，已采用的 Skill 在第二轮基线运行上已经选对验收来源。DevDesk 拒绝将当轮候选归因为改进，并把原因送回 Agent。后续夹具让工作流只使用 Skill 中明示的另存签署件优先规则，并保存此前真实结果和新一轮对照。

[验收运行器](../../../tests/live/p5b_skill_improvement.py)

## 验收结果

2026-12-11 在启用了 L0 Capability 契约的 Release Host 上，两轮均使用 Codex Harness 与 GPT‑6.2 Sol High 实际执行。独立断言按同一提交、Docker 镜像、执行器与权限比较。

| 入口与场景 | 旧 Skill | Agent 候选 |
|---|---|---|
| 断言失败 · 欢迎标题 | 失败 | 通过 |
| 断言失败 · 保留的页面简介 | 失败 | 通过 |
| 经验对话 · 新签署的标题规范 | 失败 | 通过 |
| 经验对话 · 保留的新签署简介规范 | 失败 | 通过 |
| 经验对话 · 仍适用原验收条款的简介 | 通过 | 通过 |

DevDesk 逐轮采用了确切候选，实际启动后继执行，并由原提案 Agent 在反馈会话中确认收到结果。回退后重新启用初版 Agent 与原策略，实际 Docker 执行复现了初版断言失败。最初失败步骤和其冻结回执仍可读取。P5a 在同一 Host 制品上也完成了真实仓库的失败反馈、经验反馈与回退回归。

[版本内容与执行回执](p5b-evidence/receipts.json)
