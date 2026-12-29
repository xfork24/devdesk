# 配置生命周期

岗位职责、模型与运行时、流程规则和权限策略都是按修订发布的配置源。执行启动时，内核解析选中的全部配置并冻结下来。之后的重试、核对和历史复盘都使用这份冻结配置，不受后续修订影响。

本页说明开发 Host 的配置源。生产运行时使用部署方的私有 JSON 配置和随包冻结的契约，见[部署](../runtime/deployment.md)。

## 15 类配置源

配置源共用一种结构，包含类型、`identity`、`revision`、名称、作用域、根引用与 `data`。按职责分为三组：

| 类别 | 配置源类型（共 15 类） | 核心职责 |
|---|---|---|
| 组织与流程 | `role`、`capability`、`agent`、`skill`、`workflow`、`delivery_type`、`spec`、`standard` | 定义岗位职责、工具与技能组合、Agent 装配、工作流 DAG、交付 Schema、内容校验规则与标准快照 |
| 模型与运行环境 | `model`、`model_provider`、`model_catalog`、`harness`、`sandbox` | 定义模型参数与服务商系列、Harness 专属协议与端点路由、模型目录快照、受管模型程序配方及 Docker 容器环境 |
| 工具与安全 | `tool`、`permission_profile` | 定义平台/工程/领域/原生/外部工具规格，以及 Harness 与 Sandbox 双层权限策略规则 |

配置源保存在全局库或项目库的 `source_definitions` 表。界面目录、只读投影与运行摘要都由它派生。

## 目录归属

配置源按归属分目录发布，安装与加载时校验引用完整：

| 目录来源 | 资产位置 | 职责与可见范围 |
|---|---|---|
| 内核核心目录 | [`kernel/core/manifest.json`](../../kernel/core/manifest.json) | 发布内置 Model、ModelProvider、ModelCatalog、Harness、Sandbox、PermissionProfile、内核平台工具、7 个 Harness 原生工具组、管理员与助手岗位及其 Agent、问题诊断 Workflow、Agent 改进 Capability，以及通用 Delivery 和 Spec。对所有项目与空领域工作台可用 |
| 工程扩展目录 | [`kernel/engineering/manifest.json`](../../kernel/engineering/manifest.json) | 发布 `engineering-` 前缀的工程扩展工具定义。仅当活动领域包在 `requires.extensions` 声明 `engineering.git/1` 或 `engineering.tests/1` 时，才对对应领域项目开放 |
| 通用工作区扩展 | [`kernel/core-workspace/manifest.json`](../../kernel/core-workspace/manifest.json) | 发布文件工作区工具定义，随 `core.workspace/1` 注册。领域包声明该扩展后可引用工具 |
| 领域包目录 | 各领域 ZIP `configurations/`（如 [`plugins/software-development/catalog/manifest.json`](../../plugins/software-development/catalog/manifest.json)） | 发布领域专属的 Role、Capability、Agent、Workflow、Delivery、Spec、Standard、领域工具与默认绑定。领域激活后，项目创建前即可从配置目录读取；包内及领域内新建的 Role/配置按领域作用域展示 |

扩展组的身份、钩子和运行要求写在 `extension.json` 中，包括 `kernel/engineering-git/`、`kernel/engineering-tests/`、`kernel/local-ocr/` 和 `kernel/lighton-ocr/`，它们不发布配置源。

编辑 Agent 时，可选 Capability 按所选 Role 过滤（优先读取 Capability 声明的 `role_refs`，未声明时参考已有 Agent 搭配）。仅供领域对象入口触发的专用工作流（例如仓库预检）不出现在日常可选配置列表中。详细内置目录说明见[核心目录](../kernel/core-catalog.md)与[工程扩展目录](../kernel/engineering-catalog.md)。

### Agent 自我改进 Capability

`capability.data.improvement` 声明 L0 改进协议。目前支持 `schema_version: 1`，`targets` 可选 `workflow`、`skill` 或 `platform`。Capability 根级仍用精确修订绑定 Model、Harness、Skill、Tool 和 Spec。在 Capability 编辑器可勾选支持的对象、填写适用 Role 并保存修订，再让 Agent 采用该修订。现有 `data: {}` 的 Capability 仍可用于日常运行。它表示这个 Agent 不为流程、Skill 或平台提出改进方案，不影响它按 `rsi` 设置改进自己的工作方法。软件开发包由专职的流程改进和测试方法改进 Agent 提案，各日常岗位因此不声明 `targets`。

项目操作员启用改进策略时，Host 核对提案 Agent 的 Capability 是否支持该资产类别。策略绑定确切资产、可改范围、独立验收、采用权限及提案和反馈 Workflow。领域包在 Workflow 中绑定各自的 Delivery 与 Spec。已有运行保留原来的冻结配置。 [内置 Capability](../../kernel/core/capabilities/builtin-capability-agent-improvement-v2.json) · [Agent 改进闭环](../plans/architecture-quality-governance/RSI.md)

一个项目可按 `policy_id` 保存多套改进策略，每套指定一个提案 Agent。Capability 可在多种角色和项目中复用。

## 不可变修订生命周期

```mermaid
flowchart LR
    D["Draft (草稿编辑)"] -->|"Schema + 引用闭包校验"| P["Publish (新的 identity:revision)"]
    P -->|"默认配置 / 项目绑定 / Standard"| A["Adopt (显式采用)"]
    A -->|"启动流程或打开会话"| F["Freeze (运行冻结闭包)"]
    P -->|"无活跃引用时"| R["Retire (停用归档，冻结执行仍可读)"]
```

1. 草稿（Draft）：用户在编辑器中修改配置，不影响运行中的执行。
2. 发布（Publish）：保存时校验 JSON Schema、允许的根引用类型与依赖闭包，写入新的 `identity:revision`，行为变化必须使用新修订。数据库禁止删除已发布的源修订，但不拦截更新：[`catalog_source_update`](../../sql/project/schema.sql) 触发器只推进目录时钟。因此旧修订不变只是发布流程的约定，存储层不强制，不能当作防篡改保证。
3. 采用（Adopt）：通过全局默认、领域默认、项目绑定或工作配置（`work_configuration`）显式指向新修订。仅创建领域对象（如 Feature）尚未冻结执行；在工作流启动前保存的项目配置可立即在启动时生效。升级领域包后保存项目配置时，Host 会将当前活动领域的新修订纳入项目目录，再校验 Standard 预览与 Agent 绑定。
4. 冻结（Freeze）：启动工作流实例或打开会话时，core 将所有涉及的源修订、Standard 快照、权限绑定与运行时凭据引用解析并持久化到执行记录中。后续重试、核对或重启恢复均严格沿用这份冻结闭包；若需在运行中途改变权限或流程结构，必须走后继会话或专门的计划变更流程。

### 即时应用与人工审阅

`configuration.change.apply` 未带预览且没有指定 `mode=reviewed` 时即时应用，仍校验对象修订、授权和事务冲突。要证明通过人工审阅，提交 `mode=reviewed` 和该操作员刚取得的 `preview_hash`。只要提交了摘要就会核对。回执 `review.mode` 区分两种路径。预览绑定主体、项目、变更内容、相关来源闭包、工作归属和受影响引用方。目录指纹用于排查，无关更新不使审阅失效。换人、改候选或影响变化须重新预览。升级前尚未提交的旧摘要也须刷新。

普通资源提交按身份与修订比较已存记录，相同内容可重放，异文回滚整个提交。改行为请发新修订，旧的内置名称维护迁移不属于普通写入口。计划变更仍须核对计划和控制版本。改进采用和回退使用当前操作员各自的 `preview_digest`，自动采用继续使用已授权的冻结依据。

## 模型服务商路由与 `model_profile_digest`

项目和工作配置可通过 `role_runtime_bindings` 按岗位覆盖默认 Harness 与模型。Host 在工作流启动时校验并冻结采用的组合。扩展专属配置通过通用 `extension_configurations` 保存，按扩展声明的槽位解释。例如测试扩展用相应配置填充流程的测试输入。

同一份 `model` 源修订可以被多种 Harness 的 Capability 共同引用：

- `model` 通过 `provider` 声明所属服务商系列（如 DeepSeek、智谱、MiniMax、OpenAI、Ollama）。
- 每个 Harness 各自维护对应服务商系列的 `model_provider` 连接定义（自定义连接可通过 `model_family` 归入共享系列），约定协议分支、服务端点与凭据账户。
- 会话装配阶段，Host 按 `model` 与当前 Harness 解析唯一的 `model_provider` 连接、端点、上下文/输出容量及凭据引用，并计算 `model_profile_digest` 持久化到会话运行绑定中。
- 修改 Model 参数、切换服务商地址或更新密钥都会产生新的修订、凭据引用或 `model_profile_digest`；既有会话与技术重试保持原有连接与凭据引用。

## 停用规则（Retirement）

停用 Model、Capability 等配置源或删除外部接入时，Host 会扫描全局目录及各项目的只读配置目录，检查直接与间接引用：

- 若任一项目仍通过 Capability、Agent、Workflow 或 Standard 间接引用该定义，停用请求将被拒绝并指出引用关系。
- 停用成功后，该定义不再出现在新草稿的可选目录中，但原始修订仍保留在历史存储中，确保已冻结的历史执行与审计记录始终可读。

## 多库模板重置与崩溃续传

恢复默认配置（模板重置）涉及全局配置库、全局讨论库和多个项目库，无法放进一个数据库事务，因此分阶段执行，中断后可以续传：

1. 只读预览与准备：扫描全局库与各项目配置目录，收集受影响的活动工作流及需重建历史正文的源引用事实；同一 SQLite 快照内重复引用的正文复用已核验解码结果。
2. 全局先提交：先原子提交全局配置目录，推进目录世代（`catalog_generation`），已安装领域包仍可解析其引用的历史出厂修订。
3. 逐库同步与世代切换：依次更新全局讨论库与各个项目工程库。每个项目同步期间，并发读查询仍可读取其上一次完整提交的目录快照；该项目提交完成后再切换到新世代。已有会话引用的 Agent 修订及其依赖保留在历史目录中，仅重写依赖配置源的历史正文和受影响的活动工作流。
4. 进度查询与续传：调用方通过 `query.template_reset_progress` 观察各库状态（全局受理、部分完成、全部完成或可重试故障）。若 Host 中途重启或响应超时，重启后自动续传未完成的重置作业（包括随后恢复可用的独立项目目录），也可使用原 `command_id` 幂等重放继续推进。

详细校验规则见[数据格式与契约](reference/contracts.md)，源码实现见 [core 配置与目录](../crates/devdesk-core/configuration-and-catalog.md)。
