# 领域服务页与已加载领域包导航

**状态　已实施。** 2026-12-24，基线 `bfe798b6`，直接在 `main` 上改。验证范围见[实施记录](#八实施记录2026-12-24)。

## 一、目标

1. 左侧新增一级项「已加载领域包」，位于「领域管理」下方，收纳全部已加载领域包，点击展开或收起，默认收起。
2. 左侧新增一级页「领域服务」，位于「角色讨论」上方，按领域包分组列出全部领域服务。每个服务有技术规范和可直接使用的调用界面。
3. 调用界面由契约驱动。页面支持的是输入输出的**形态**，不是某个服务。以后接入的服务只要用到已支持的形态，不需要改页面。

调整后的左侧顺序：

```
工作与待办
领域管理
已加载领域包 ▸        ← 新增，默认收起
  ├ 领域接入 ▸
  ├ 软件开发 ▸
  └ …
领域服务              ← 新增
角色讨论
流程与规范
角色与代理
基础组件 / 历史记录 / 设置
```

## 二、已确认的决定

| 事项 | 决定 |
|---|---|
| 输出目录 | 平台不新增写目录的功能，页面交付仍用浏览器下载。服务的输入里有目录参数时，页面把它作为参数显示。生成的调用脚本带 `--out`，和 `tests/e2e/daily_report_client.py` 一致 |
| 简介与 SLO | 契约增加可选的 `description`、`slo`、`examples`。页面并列显示承诺值和按历史请求统计的实测值。没有声明的显示「未声明」，不编造目标值 |

以下由我按默认处理，不同意请在评审时指出：

- **内部服务**（`internal: true`，内置包现有 9 个）只接受其他服务调用，Host 会拒绝页面提交。它们列在每个包的「内部服务」折叠区，只显示规范，没有调用按钮。
- **深链**：打开的页面属于某个领域包时，「已加载领域包」自动展开，否则看不到该包自己的菜单。其余情况默认收起。
- **原入口保留**：包名下的服务链接（`view=service:<id>@<版本>`）继续可用，与新页面共用同一套组件，因此一并得到增强。
- **令牌**：页面用操作员会话直接调用。给外部系统的示例只放占位符 `$DEVDESK_SERVICE_TOKEN`，页面不签发令牌。

## 三、现状与缺口

| 已有，直接复用 | 位置 |
|---|---|
| 契约驱动的表单、上传、交付方式选择、请求列表、交互作答、结果视图 | `web/src/kit/ServiceWorkbench.tsx`、`ServiceRequests.tsx`、`ServiceDecision.tsx`、`ServiceViews.tsx` |
| 列出全部领域的服务（含内部服务）和绑定项目 | RPC `query.domain.services`，`crates/adapters/src/domain_packages/overview.rs` |
| 静默申请的受理前检查和授权对话框 | `web/src/core/use-delegation-readiness.tsx`、RPC `domain.preflight` |
| REST 绑定与 OpenAPI | `crates/host/src/services/{rest,openapi}.rs` |

| 缺口 | 影响 |
|---|---|
| `service.describe` 必须带项目 | 没有项目的领域包看不到服务规范 |
| 表单只认标量，对象和数组要手写 JSON，`if/then`、`dependentRequired` 不处理 | `domain-onboarding.lifecycle` 的 `delivery_modes`、`naming`、`target`、`repository_request` 都难以填写 |
| 可选的布尔项没操作也会提交 `false` | 提交内容与用户意图不同 |
| `approval_mode: silent` 只在接入包自己的页面里触发授权检查 | 通用页面提交静默申请时，只能等 Host 拒绝 |
| 契约没有简介、SLO、示例，也没有耗时统计 | 规范不完整 |

## 四、设计

### 4.1 契约新增字段（全部可选）

写入 `schemas/domain-service.schema.json` 和 `domain-package.schema.json` 的服务项，两处须一致（已有契约测试）。

```json
"description": "一段话说明服务做什么、适合什么情况",
"slo": [
  {"metric": "completion_p95", "mode": "none", "target": 600, "note": "50 张以内"},
  {"metric": "success_rate", "target": 0.99}
],
"examples": [{"title": "单日日报", "input": {"day": "2026-12-24"}, "interaction_mode": "none"}]
```

- `metric` 取 `completion_p50`、`completion_p95`（秒）、`success_rate`（0–1）。每个指标都有对应的实测值，不收无法核对的承诺。
- `examples[].input` 在 SDK 检查时按 `input_schema` 校验，页面可一键填入。
- `ui.fields.<字段>.widget` 增加 `directory`、`json`、`service_target`、`request_ref`。
- 这三个新字段属于说明，不属于接口。[`carry_over.rs`](../../../crates/host/src/services/carry_over.rs) 的 `contract()` 已忽略 `title`、`handler`、`ui`，把它们加进去后，只补说明的升级不会让服务绑定失效。委托验收（`handoff/acceptance.rs`、`release/service_trial.rs`）同样不比较它们。

### 4.2 Host

- `query.domain.services` 的每个服务增加 `contract`（与 `service.describe` 相同的公开投影）、`businesses`、`preflight`（是否声明受理前检查）、各项目的 `published`。只增加字段，现有调用方不受影响。
- 新增只读 RPC `query.domain.service_stats`，参数 `domain`、`service`、`version`、可选 `window_days`（默认 30），仅限操作员。从服务账本的事件计算：
  - 总耗时：`request.accepted` 到 `request.completed`，给出 P50 和 P95，按 `interaction_mode` 分开。
  - 等人时间：`interaction.required` 到 `interaction.resolved` 或 `interaction.closed` 的合计，单独列出，不混进服务耗时。
  - 成功率：完成数 ÷（完成数 + 失败数），取消的不计入。
  - 样本数。已永久删除的请求不在统计内，页面注明。

### 4.3 前端：形态注册表

核心放在 `web/src/kit/service-call/`，每个文件单一职责：

| 文件 | 职责 |
|---|---|
| `schema-shape.ts` | 纯函数。合并命中的 `if/then/else` 与 `dependentRequired`，得出当前应显示的字段、必填项和约束 |
| `draft.ts` | 纯函数。草稿默认值、清除未填写的可选项、本地校验并定位到字段。Host 校验仍是最终依据 |
| `input-kinds.tsx` | 输入形态注册表，按顺序匹配 `(schema, 提示)`，选出控件 |
| `call-options.tsx` | 与业务字段无关的调用参数 |
| `examples.ts` | 纯函数。从同一份草稿生成 Python、cURL、JSON-RPC 示例 |
| `ServiceSpec.tsx` | 技术规范 |

**输入形态**（可以嵌套，互相组合）

| 契约里的写法 | 控件 |
|---|---|
| 字符串，`widget: textarea`，`format: date` / `date-time` | 单行、多行、日期、日期时间 |
| 数字、整数 | 数字框，带上下限 |
| 布尔 | 必填用勾选，可选用「未指定 / 是 / 否」 |
| `enum`、`const` | 下拉、固定值 |
| 枚举数组 | 多选 |
| 标量数组、对象数组 | 可增删的列表 |
| 对象 | 分组，可选对象默认不启用，启用后才提交 |
| 文本映射（`additionalProperties`） | 键值表 |
| `oneOf` / `anyOf` | 选择分支后显示该分支的字段 |
| `widget: directory` | 路径输入，注明是服务所在机器的路径 |
| `widget: service_target` | 选择已安装的业务，自动填 `business_id` 和 `baseline_ref` |
| `widget: request_ref` | 从已完成的请求中选择 |
| 其他任何写法 | JSON 编辑器兜底，任何服务都能提交 |

**调用参数**

| 参数 | 出现条件 |
|---|---|
| 项目 | 总是。只有一个时自动选中，没有时可新建 |
| 上传文件 | `max_files > 0`，校验数量和 `accept`，显示每个文件的进度，可调整顺序 |
| 交付方式 | `modes` 有多项时选择：静默 `none`、交互 `interactive` |
| 审批方式 | 输入含平台约定的 `approval_mode`。选择静默且服务声明了受理前检查时，先走授权对话框，通过后才提交 |
| 幂等键 | 高级选项，默认自动生成。网络中断后重试沿用同一个键 |

**输出形态**：沿用现有的表格、键值、原始 JSON、看板、交互作答和逐个下载，增加「下载全部交付文件」。

### 4.4 领域服务页

`web/src/core/DomainServicesPage.tsx`，地址 `?view=services&service=<id>@<版本>&tab=spec|call|requests`。

- 左栏：按领域包分组，支持搜索，内部服务折叠。领域包没有服务时显示「没有领域服务」。
- 右栏三个页签：
  - **技术规范**：简介、所属业务、包版本与摘要；支持的调用方式；输入字段表（类型、必填、约束、默认值、条件）；文件要求；输出字段表；交互协议（角色、动作、答复格式）；私有资源；SLO 承诺值与实测值；错误码与请求状态；依赖的服务；固定限制（例如请求期限 7 天）；REST 地址、OpenAPI 地址和鉴权方式；原始契约。
  - **调用**：表单、调用参数和随表单同步更新的代码示例。
  - **请求记录**：现有 `ServiceRequests`。

## 五、实施步骤

每步先写失败的测试，再实现，单独提交。步骤 1 与步骤 2、3 互不依赖。

| 步骤 | 内容 | 主要文件 | 完成标准 |
|---|---|---|---|
| 1 导航 | 新增「已加载领域包」分组和「领域服务」入口（先接空页） | `core/DomainSwitcher.tsx`、`DomainWorkbench.tsx`、`style.css`、`tests/browser/support/workbench-nav.ts` | 顺序、默认收起、展开收起、深链自动展开有浏览器测试。受影响的现有用例（`domain-sandbox`、`domain-management`、`service-navigation`、`l1-catalog`、`shared-pages`）改完通过 |
| 2 契约 | 新增 `description`、`slo`、`examples` 和四种 `widget`；SDK 校验示例；绑定沿用与委托验收忽略说明字段 | `schemas/`、`sdk/domain/lib/`、`services/carry_over.rs`、`domains/handoff/acceptance.rs`、`domains/release/service_trial.rs` | 两份 schema 一致；错误示例被 SDK 拒绝；只改说明的升级不使绑定失效 |
| 3 Host 查询 | 扩展 `query.domain.services`，新增 `query.domain.service_stats` | `domain_packages/overview.rs`、`domains/mod.rs`、`services/`（新文件 `stats.rs`）、`spi/src/rpc_contracts.json`、`schemas/rpc.schema.json` | 没有项目的包也能取到契约；用固定事件核对 P50、P95、等人时间和成功率；外部令牌和领域页沙箱都被拒绝 |
| 4 形态注册表 | 4.3 的纯函数与控件，替换 `ServiceWorkbench` 内的表单 | `web/src/kit/service-call/`、`ServiceWorkbench.tsx`、`sdk/domain/lib/materials/trial-records.mjs` | 每种形态和三种组合有用例；三个现有对外服务和打桩日报的契约都能填出合法输入；试装的页面核对仍通过 |
| 5 调用参数与示例 | 审批方式接入授权检查、幂等键、下载全部、代码示例 | `service-call/call-options.tsx`、`examples.ts`、`ServiceRequests.tsx` | 静默申请有缺项时不提交；生成的 Python 示例对测试 Host 实际跑通一次 |
| 6 领域服务页 | 目录、规范、调用、请求记录 | `core/DomainServicesPage.tsx`、`kit/service-call/ServiceSpec.tsx` | 分包列出全部服务，内部服务只读；刷新后停在同一服务和页签 |
| 7 内置包说明 | 给 12 个内置服务补 `description`，给对外服务补 `examples`，给 `lifecycle` 的 `target` 等字段加 `widget`，两个包升版并写 CHANGELOG | `plugins/*/services/*/service.json`、`plugins/*/domain.json` | 两个包能构建并安装，已有绑定自动沿用 |
| 8 验收与文档 | 完整检查，用真实 Host 在浏览器里走一遍；更新 `service-page.md`、`domain-service-spec.md`、`rpc.md`、`docs/web/kit.md` | `docs/` | `cargo test --workspace`、`check-style.sh`、`check-architecture.sh`、`check-web-boundaries.mjs`、`check-docs.py` 和相关浏览器用例全部通过 |

**通用性的验证**（步骤 6 之后）：在测试里安装一个全新的样例包，它的服务用嵌套对象、对象数组、条件必填、目录参数、多文件和交互作答，不改任何页面代码就能看规范、提交、作答和下载。这条不过，目标 3 就不算完成。

## 六、风险

| 风险 | 处理 |
|---|---|
| 试装脚本用 `[name="input:<字段>"]` 找控件，并把对象当 JSON 填。换成结构化控件后它会找不到字段，页面核对就会漏掉 | 标量控件保留原 `name`。对象和数组提供「按 JSON 编辑」，保留原 `name`。脚本与控件在同一步修改 |
| 新建的项目还没有工作流配置，接入服务提交后可能无法启动 | 接入包页面会先写入默认配置。步骤 4 前先在隔离 Host 上验证通用提交，若确有此问题，页面在提交前复用同样的平台 RPC |
| 4392 端口的 Host 直接读取本仓库的 `web/dist/core`，`sdk/`、`schemas/` 的修改也会影响正在运行的 Agent | 开发时用单独的端口、数据目录和 Web 输出目录。动 `sdk/`、`schemas/` 前先确认没有流程在执行 |
| 打桩日报包在外部仓库 | 本次不改。它没有新字段也能正常显示和调用，简介和 SLO 显示「未声明」 |

## 七、不做

- Host 或浏览器写入指定目录。
- 在页面上签发、轮换令牌，管理 Webhook。
- 从页面直接调用内部服务。
- 按 SLO 告警或限流，本次只展示。

## 八、实施记录（2026-12-24）

八步都已提交到 `main`。验收范围按用户要求收窄为与改动直接相关的检查，没有运行 `cargo test --workspace`、`check-style.sh` 全量和软件开发包的整组浏览器用例。

与计划不同的地方：

| 计划 | 实际 |
|---|---|
| 单独的 `call-options.tsx` | 交付方式、审批方式和幂等键留在 `ServiceWorkbench.tsx`，文件输入在 `file-input.tsx` |
| 新项目可能要先写默认配置 | 不需要。Host 启动工作流时会自动写入领域包的默认配置 |
| 显示每个文件的上传进度 | 只显示上传中、已上传、上传失败，不显示百分比 |
| 四种新 `widget` | 另加 `datetime` |

**已验证**

- 通用性：用 SDK 生成全新样例包（嵌套对象、对象数组、条件必填、目录参数、多文件、交互作答），不改页面代码即可看规范、新建项目、提交、作答和下载（`tests/browser/kernel/domain-services.spec.ts`）。
- 页面生成的 Python 脚本对隔离 Host 实际运行，静默和交互两种方式都把交付写进 `--out` 目录。cURL 与 JSON-RPC 示例没有实际运行。
- 表单形态、导航、接入包和角色讨论的相关浏览器用例，SDK 测试，Host 相关单测，clippy，架构与 Web 边界检查。

**随后修复**：`domain-onboarding.spec.ts` 的「接入服务沿用项目显式选择的服务入口和规范」原来读取 `standard-v24.json`，该文件已由 `15cc2c43` 删除。用例改为在测试包里由当前修订生成上一版入口，不依赖仓库保留旧修订。
