# P5c DevDesk Manager 的平台改进

DevDesk Manager 的第 2 版保留原 Role，通过新的 L0 Capability 声明 `platform` 改进对象。默认使用 Codex Harness 与 GPT‑6.2 Sol High。宿主从已提交的流程失败或 Agent 经验对话创建请求，保留具体来源，并用冻结的 Capability 执行提案。

项目操作员先指定诊断流程、允许登记的领域对象类型和正式交付流程。软件开发包验证诊断交付，使用普通的 `entities.create` 登记 Feature。完成登记后，Host 从实际活动领域读取已授权的工作流绑定，冻结确切包和 Feature 后启动正常的工程流程。独立评审、测试与人工确认继续使用原流程。交付完成后向原 DevDesk Manager 反馈确切交付回执。制品验证、部署版本和回退另以运行记录为据。

试点使用实际 Host 的认证 `/capabilities?detail=1` 响应复现缺口。已有 RPC 能力列表可发现改进 API，外部消费者还需要确切的改进对象目录，以区分 Workflow、Skill 和平台改进支持。独立验收比较详细 HTTP 和 CLI、旧格式客户端与轻量目录、延迟以及切回基线后的历史。

[能力定义](../../../kernel/core/capabilities/builtin-devdesk-capability-administrator-v2.json) · [验收入口](../../../tests/live/p5c_platform_improvement.py)

## 当前回执

DevDesk Manager 从实测失败生成了 L0 诊断，登记了 Feature，并启动 Software Development 的 Feature Development v17。实际会话冻结为 `builtin-devdesk-agent-administrator:2`、Codex Harness 与 GPT‑6.2 Sol High。需求的独立评审五项通过，按操作员对专用分支的委托核对两份原件后通过人工门禁。

首次设计派发报告源码导出超过 2,000 个文件。试点提交有 2,130 个常规 Git 文件，约 30.7 MiB，且两个已跟踪的大文件超过通用命令的 1 MiB 输出限制。恢复 Host 的导出使用独立文件数和总字节预算，沿用原 Feature 和需求确认，通过现有技术重试重新派发。

平台改进提案可以读取请求中的冻结失败，试跑中的五类项目与工作流读取调用在普通流程步骤被权限路由拒绝。原始调用与 Agent 的说明保留在诊断会话中。
