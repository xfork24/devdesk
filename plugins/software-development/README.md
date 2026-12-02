# 软件开发领域 ZIP

软件开发包 0.6.9 提供 Engineering Standard v8，包含 Feature v8、Task v7、角色、Agent、Skill、Spec、Delivery 和工程工具。项目为通用角色绑定 Agent，通过它的 Capability 选择 Harness 和模型。ZCode 提供 GLM 组合，MiniMax Code 提供 MiniMax 组合，DeepSeek Harness、OpenCode 和 Pi 提供 GLM、MiniMax 和 DeepSeek 组合。每个组合都提供 Project Manager Agent，可选作根工作流调度者。 [出厂目录](catalog/manifest.json) · [默认绑定](catalog/defaults.json)

角色讨论按 Role 选择 Agent，并通过 `query.role_experience` 读取角色经验。

新项目的配置草稿默认采用 Engineering Standard v8，并预填 Codex 项目经理、ZCode 需求分析师、DeepSeek 架构师、Pi 开发者、OpenCode 评审者和 MiniMax Code 测试工程师。保存配置时固定所选 Agent 的精确修订。 [出厂默认绑定](catalog/defaults.json)

- `catalog/` 保存软件开发源定义及正文。包不发布内核处理器的工具定义，也不发布工程扩展的（`tests.*`、`git.*`、`workspace.*`）：前者在 `kernel/core`，后者在 `kernel/engineering`，包通过 `requires.extensions` 取得工程扩展的工具，再在 Capability 与工作流里采用。Feature 和 Task 通过 `operation_evidence` 绑定已接纳的源发布、评审、测试、批准和同步结果。
- `runtime/worker.mjs` 提供仓库接入、Git 快照上的测试入口识别、分支命名、PR 文案及交付证据判断。它是纯模块，只导出处理器表 `handlers`，由内核的 worker 引导模块加载和调用；拒绝时抛出带代码的 Error。测试报告器也随包发布。
- `web/` 声明分支队列、交付工作台和工程设置，呈现目标为 `web.react`、Web SDK 主版本 1，使用 Web Core 的组件套件。

```bash
./scripts/release/package.sh software-development
```

在已运行的工作台中导入并激活生成的 ZIP。配置、处理器和页面随包的具体摘要冻结。安装、激活和部署命令见[运行指南](../../docs/design/run-binary.md)。协议和跨端扩展见[领域包架构](../../docs/design/domain-packages.md)。
