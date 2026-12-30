# 软件开发领域 ZIP

软件开发包 `0.6.113` 提供 Engineering Standard v31，包含 Feature v31、Task v25、Repository Preflight v2、Project Test Preflight v3、7 个通用角色、Agent、Skill、Spec、Delivery 和工程工具。项目为通用角色绑定 Agent，通过其 Capability 选择 Harness 和模型：Codex 提供 GPT 6.2 Sol 与 GPT 6.3 Astra 组合，Claude Code 提供 Claude Opus 5.6、Sonnet 5.6 与 Fable 5.2 组合，ZCode 提供 GLM 组合，MCode 提供 MiniMax 组合，DSH、OpenCode 和 Pi 提供 GLM、MiniMax 与 DeepSeek 组合。团队主管（Team Manager）默认负责根工作流的全自动规划和调度。 [出厂目录](catalog/manifest.json) · [默认绑定](catalog/defaults.json) · [插件详细文档](../../docs/plugins/software-development.md)

七项[内部研发服务](../../docs/plugins/software-development.md#内部研发服务)分别授权。调研、设计、原型和验证只接收受限结构化输入。正式交付、修改和修复经 `sdk.domain-package.v2` 绑定原委托，复用 Feature、Task、独立测试和合入流程。原委托入口 v1 继续可用。

项目可发布 `software-development.intake` 版本 1，工作台在「服务请求与交付」核对外部申请。实际受理进入同一 Feature 队列。服务交付范围为已确认的设计文档，详见[受理和交付说明](../../docs/plugins/software-development.md#服务受理和设计交付)。

包内的 `software-development.workflow-test-method-evaluation:1` 从 Task 的已有工作区派生隔离副本，重做测试设计、保存测试检查点并在修改业务代码之前的基线上执行 Red。只有冻结计划确实要求断言失败，且原生报告、退出状态、容器和测试版本全部对应时，才认可复现。未复现、环境错误和跳过用例均不能判为通过。正式任务仍需独立 Green、回归和评审。它沿用 Task v25 的岗位和输入输出合同，受评 Skill 由本轮方法绑定。该流程没有合入或发布操作，必须在受托评价中使用。

角色讨论按 Role 选择 Agent，并通过 `query.role_experience` 读取角色经验。

新项目默认采用 Engineering Standard v31 和 `agent_auto`。启动 Feature 时可单独选择任一调度模式，未指定时沿用已保存的工作或项目设置。团队主管负责调度，项目经理负责产品验收与发布意见。团队主管、需求分析师、架构师和测试工程师默认使用 Pi，开发者使用 DSH，独立评审者使用 OpenCode，项目经理使用 ZCode，模型均为 GLM 5.3 Flash。保存配置时固定所选 Agent 的精确修订。 [出厂默认绑定](catalog/defaults.json)

7 个岗位各提供 24 种受支持的 Harness 与模型组合，共 168 个 Agent 和 168 个岗位 Capability。目录另提供 24 个通用工程 Capability、1 个额外的 Project Manager Agent，以及改进流程用的 2 个 Agent 和 2 个 Capability。Project Manager 使用对应 Harness 的原生工具，并引用 Engineering Context、Deliverable Validation 和 Product Acceptance Opinion Specification。

Capability 的 Spec 按实际交付选择。Software Architect 同时引用设计文档和任务计划规范。通用工程 Capability 引用平台证据规范，供核对 Git、测试和审核证据。

- L2 的 `catalog/` 保存软件开发源定义及正文。包不发布内核处理器的工具定义，也不发布工程扩展的（`tests.*`、`git.*`、`workspace.*`）：前者在 `kernel/core`，后者在 `kernel/engineering`，包通过 `requires.extensions` 取得工程扩展的工具，再在 Capability 与工作流里采用。Feature 和 Task 通过 `operation_evidence` 绑定已接纳的源发布、评审、测试、批准和同步结果。
- L2 的领域服务按包结构 v3 放在 `services/<服务短名>/`（契约 `service.json`、入口 `src/handler.mjs`），共用代码在 `shared/`（`technical-task`、`delivery-observer`），由 SDK 构建时链接成每个服务一个文件。`runtime/worker.mjs` 只放扩展钩子：仓库接入、Git 快照上的测试入口识别、分支命名、PR 文案及交付证据判断。它是纯模块，只导出处理器表 `handlers`，由内核的 worker 引导模块加载和调用；拒绝时抛出带代码的 Error。测试报告器也随包发布。
- L3 的 `web/` 声明分支队列、交付工作台和工程设置，呈现目标为 `web.react`、Web SDK 主版本 1，使用 Web Core 的组件套件。

```bash
./scripts/release/package.sh software-development
```

在已运行的工作台中导入并激活生成的 ZIP。配置、处理器和页面随包的具体摘要冻结。安装、激活和部署命令见[运行指南](../../docs/design/run-binary.md)。协议和跨端扩展见[领域包平台架构](../../docs/design/domain-platform.md)。
