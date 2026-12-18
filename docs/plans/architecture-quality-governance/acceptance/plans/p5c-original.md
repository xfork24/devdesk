# P5c DevDesk Manager 的平台改进

DevDesk Manager 的第 2 版保留原 Role，通过新的 L0 Capability 声明 `platform` 改进对象。默认使用 Codex Harness 与 GPT‑6.2 Sol High。宿主从已提交的流程失败或 Agent 经验对话创建请求，保留具体来源，并用冻结的 Capability 执行提案。

项目操作员先指定诊断流程、允许登记的领域对象类型和正式交付流程。软件开发包验证诊断交付，使用普通的 `entities.create` 登记 Feature。完成登记后，Host 从实际活动领域读取已授权的工作流绑定，冻结确切包和 Feature 后启动正常的工程流程。独立评审、测试与人工确认继续使用原流程。交付完成后向原 DevDesk Manager 反馈确切交付回执。制品验证、部署版本和回退另以运行记录为据。

试点使用实际 Host 的认证 `/capabilities?detail=1` 响应复现缺口。已有 RPC 能力列表可发现改进 API，外部消费者还需要确切的改进对象目录，以区分 Workflow、Skill 和平台改进支持。独立验收比较详细 HTTP 和 CLI、旧格式客户端与轻量目录、延迟以及切回基线后的历史。

[能力定义](../../../kernel/core/capabilities/builtin-devdesk-capability-administrator-v2.json) · [验收入口](../../../tests/live/p5c_platform_improvement.py)
