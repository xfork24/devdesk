# 统一服务页面

开发 Host 的工作台为每个领域服务提供一个标准页面。页面由服务的公开契约（`service.describe`）驱动，领域包不需要为服务手写页面。集群没有这个页面，[集群管理页](../../web/core-workbench.md#集群管理页)只按原样显示 JSON。

对只交付服务和契约的领域包，点击侧栏包名可查看已接入服务。包名下只列服务名称。点击服务名称或总览中的「进入服务」都会打开同一个标准页面。工作台优先沿用当前标签页中该领域的有效项目，只有一个项目时自动选中。存在多个项目且尚未确定项目时，在服务页选择一次。点击包名可返回总览。

左侧的一级页「领域服务」列出全部已加载领域包的服务，见[领域服务页](#领域服务页)。

实现：`web/src/kit/ServiceWorkbench.tsx`（表单与页面）、`web/src/kit/service-call/`（输入形态、文件、代码示例、技术规范）、`ServiceRequests.tsx`（请求列表）、`ServiceViews.tsx`（标准视图）、`ServiceDecision.tsx`（通用作答）；外壳接入在 `web/src/core/DomainWorkbench.tsx`、`DomainServicesPage.tsx` 和 `ServiceCall.tsx`。总览、服务路由和项目选择均由平台负责。

## 展示方式

| 层 | 写什么 | 适用 |
|---|---|---|
| 0 自动 | 什么都不写，只靠契约 | 大多数服务 |
| 1 提示 | 服务契约里的 `ui`，只是数据 | 需要标签、字段顺序、视图选择 |

### 第 0 层：按契约自动生成

| 区块 | 依据 | 呈现 |
|---|---|---|
| 提交表单 | `input_schema` | 按[输入形态](#输入形态)选择控件，可以嵌套组合；提交前按整份 Schema 校验，错误写在字段旁 |
| 上传 | `min_files`、`max_files` | 多文件，数量与类型校验，可调整顺序，分块上传；重试时不重复上传 |
| 交付方式 | `modes` | 一个则固定，多个可选 |
| 审批方式 | 输入里的 `approval_mode` | 与交付方式放在一起。仅隔离演练允许选 `silent`，此时，声明了受理前检查的服务先补齐授权再提交 |
| 幂等键 | 平台 | 自动生成，可在高级选项里指定。没有收到回执时再次提交同样的内容，沿用同一个键 |
| 示例 | `examples` | 一键填入 |
| 代码示例 | 表单当前内容 | Python、cURL、JSON-RPC，随表单更新。令牌只写环境变量名，页面不签发令牌 |
| 请求列表 | 服务请求 | 状态、进度、具体错误、取消、下载、签收、删除历史记录 |
| 原始文件 | 请求的输入文件 | 图片缩略图；每行一个文件时，第 i 个文件对应第 i 行 |
| 结果 | `output_schema` | 对象数组→表格；其余标量→键值；见[结果视图](#结果视图) |
| 作答 | 交互的 `schema` | 文本、枚举、文本映射（逐项编辑）、其他→JSON；见[记录复核](#记录复核交互) |

出现多个对象数组时，优先使用 `ui.result.table`。没有显式指定时，优先展示与置信度明细中字段匹配最多的非空表。无法判断时依次选择 `rows` 或第一个候选表。试装读取版面、核对标注用同一个选法，`schemas/result-layout-cases.json` 的用例同时约束两边。除置信度列表外有多个对象数组的服务，H1 前必须在 `service_schema.ui.result.table` 写明主表。`ui.result.confidence` 只写置信度列表的字段名，`output_schema` 没有的名字在 H1 前退回（S20），两处取数都忽略它并按形状找列表。

已交付、已取消和失败的提交可逐条永久删除。操作员确认后，平台清除该提交的记录、专属业务状态、上传材料、识别缓存、生成文件和签收凭据，原下载链接失效。其他提交仍在使用的文件保留到最后一份引用删除。共享计数器、独立的上线凭据和平台外的副本仍保留。进行中的提交需先完成或取消。

### 输入形态

表单支持的是形态，不是某个服务。新服务的契约只要由这些形态组成，就不需要改页面。实现在 `web/src/kit/service-call/input-kinds.tsx` 的注册表，从上到下取第一个匹配的。

| 契约写法 | 控件 |
|---|---|
| `widget: json` | JSON 编辑框 |
| `widget: service_target` | 选择已安装的领域包和业务，填出 `{business_id, baseline_ref}` |
| `widget: request_ref` | 选择或填写本服务以前的请求编号 |
| `enum`、`const` | 下拉，可选项保留「未指定」 |
| `oneOf`、`anyOf` | 先选填写方式，再显示该方式的字段 |
| 枚举数组 | 多选 |
| 数组（标量或对象） | 可增删的列表 |
| 只有 `additionalProperties` 的对象 | 键值表 |
| 有 `properties` 的对象 | 分组，可选对象启用后才提交 |
| 布尔、数字、日期、日期时间、多行文本、文本 | 对应的输入框 |
| `widget: directory` | 路径输入，注明是服务所在机器的路径。平台不向该目录写文件，页面仍以下载方式取件 |
| 其他写法 | JSON 编辑框 |

`allOf`、`if`/`then`/`else`、`dependentRequired` 和 `dependentSchemas` 按已填的值生效：条件要求的字段变成必填，被排除的字段不显示。没有 `ui.fields.<字段>.order` 时，必填字段在前。对象和数组都可以改成按 JSON 编辑。

### 第 1 层：`ui` 提示

写在 `domain.json` 的 `services[].ui`，结构由 `schemas/domain-package.schema.json` 约束（封闭对象，写错字段会被 SDK 和 Host 拒绝）。所有项都可省略，省略时按第 0 层推断。

```json
"ui": {
  "fields": {"operation": {"label": "操作", "order": 1}, "reference": {"label": "关联编号", "order": 2}},
  "files": {"label": "待处理材料", "accept": ["application/pdf", "image/jpeg"]},
  "result": {"view": "table", "table": "rows", "confidence": "confidences",
             "flags": {"pending_review": "待复核", "unchecked": "待核"}, "threshold": 0.9},
  "interaction": {"view": "records", "rows": "rows", "cells": "keys"}
}
```

| 项 | 含义 |
|---|---|
| `fields.<输入>` | `label`、`order`、`hidden`、`widget`（text、textarea、number、date、datetime、select、checkbox、directory、json、service_target、request_ref）。嵌套字段写路径，如 `site.name`，数组元素不带下标 |
| `files` | 上传区标签与 `accept` 文件类型 |
| `result.view` | `table`、`fields`、`raw`（原样 JSON） |
| `result.table` / `columns` / `labels` | 哪个数组作表格、显示哪些列、列名 |
| `result.fields` | 需要显示的标量结果字段；不写则不显示（避免罗列内部字段） |
| `result.confidence` | 置信度列表字段，元素为 `{row, field, confidence, box?, file?}`，`row` 默认从 1 起。若记录明确连续标号为 0 至 n−1，使用相同的零基行号 |
| `result.flags` | 每行的标记列表字段及其中文名，列表内是该行需提示的字段名 |
| `result.threshold` | 低于等于该置信度的格高亮。阈值是业务规则，不写时页面只高亮置信度为 null 的格和服务标记为待确认的格 |
| `interaction.view` | `records`（记录复核网格）或 `form`（通用表单） |
| `interaction.rows` / `cells` / `columns` | 交互数据里行数组、待确认格列表的字段名，网格列 |

### 兼容已有定制工作台

以下仅适用于已经提供界面贡献的包。新接入的服务通过契约描述展示方式，不交付区块代码。

`ui.slots.result` 或 `ui.slots.interaction` 把该区块交给本包的一个界面贡献（`contribution` 必须在本包 `ui/contributions.json` 声明，Host 安装时检查）。外壳在包沙箱中渲染该贡献，路由参数带 `slot`、`request_id`、`service`、`version`；组件用 `useDomain().request` 调服务接口（`service.get`、`service.respond` 等）自行读写该请求，不能绕过服务契约。区块属于服务契约，须在 H1 中签署。

## 记录看板（识别结果）

识别类服务（每张图一行、每个字段一格）在复核中和交付后都用同一个看板：左侧是当前行的原图，右侧是识别表格。点表格行切换原图，点格子高亮图上对应的框。

- 原图：请求的输入文件，第 i 张对应第 i 行（格子可用 `file` 指定从 0 起的图片序号）。
- 框：格子带 `box: {x, y, w, h}`（相对图片宽高的比例，0–1），图上画出矩形并标注字段名和置信度；待确认、被标记或置信度不高于阈值的框为红色，其余为绿色。平台保存交互数据前，用核对结果的同一校验按已签 `output_schema` 核对这些框，写成像素时拒绝该步骤并指出字段。
- 复核中：只有待确认的格可编辑（原地确认），其余只读；没有待确认格时不需要确认。
- 交付后：同一看板只读显示；结果的标量字段默认不显示，只显示 `ui.result.fields` 点名的字段。

## 结果视图

- 表格：`result.table`（或推断出的第一个对象数组）。列为数组元素的属性，字符串数组属性视为“标记列表”，不作为列。
- 高亮：格子出现在该行某个标记列表里，或置信度不高于阈值，则高亮，悬停显示标记名与置信度。
- 标量字段只显示 `ui.result.fields` 点名的。文件由请求列表的下载按钮提供。

## 记录复核（交互）

当交互的答复 schema 含一个“文本映射”属性（`type: object`、`additionalProperties: {type: string}`），且交互数据里有行数组（缺省 `rows`）时，显示为复核网格：

- 每行一条记录，列为记录的字段。支持平铺行或带连续 `row` 的 `{row, file, values: {...}}`。后者依据格元数据展开业务列。行号默认从 1 起，显式零基行沿用零基的格键和答复键，图片索引始终从 0 起。结果的 `pending` 若给出 `{row, field}` 列表，对应格显示待人工复核。
- 待确认格：交互数据 `data.keys`（可由 `ui.interaction.cells` 改名）列出的格，元素为 `{key: "<行号>:<字段>", current, confidence, box?, file?}`；或 `data.prefill.<答复属性>` 的键。待确认格高亮、可编辑，显示置信度。
- 全部格（可选）：`data.cells`，元素为 `{key, confidence, box?, file?}`，用于在图上画出高置信的框。也可用 `row` 与 `field` 代替 `key`。
- 预填：`data.prefill` 是一份符合答复 schema 的答复（例如 `{"values": {"1:<字段>": "<当前值>"}}`），优先于 `keys` 里的 `current`。
- 提交的答复为 `{<答复属性>: {"<行号>:<字段>": 值}}`，与签署的答复 schema 一致。逐格复核有明确 current 时，只提交与原值不同的更正，原值确认提交空映射。清空非空值保留空字符串。映射要求必填键或最少条目时保留完整作答。可选枚举未指定时省略该输入键，显式选择时传入所选值。

其他交互按通用表单作答，同样读取 `data.prefill` 作为初值。

## 决策卡片

审批在哪个页面出现，都用同一张卡片（`web/src/kit/DecisionOpinion.tsx` 的 `DecisionCard`）：服务页的审批待办、接入工作台的签署，研发工作台的评审确认和批准合入。服务页由 `ServiceDecision.tsx` 在交互带有验收意见时选用它，页面不自己拼按钮和说明。

| 从上到下 | 内容 |
|---|---|
| 验收意见 | 结论、判据通过数、理由，留到后续核对的事项。逐条判据与依据折叠显示，有阻断项时展开。结构见 [acceptance-opinion.schema.json](../../../schemas/acceptance-opinion.schema.json) |
| 接纳一并授予什么 | 例如接纳 H1 同时授权的研发范围。没有就不显示 |
| 接纳按钮 | 只点一次。意见为“不接纳”时没有这个按钮 |
| 退回、请主管说明或答复 | 折叠在按钮下方，都要写明依据。意见为“需要决定”时展开答复 |
| 依据 | 审批所依据的材料、报告和执行记录的链接 |

- 卡片显示哪些按钮由交互的 `actions` 决定：`approve`、`return`、`explain`、`answer`。
- 请求以外的人读到的是公开形式：没有评审人和内部编号，依据只写“平台回执已核对”或“独立评审已核对”。
- 所有页面用 `decisionAuthor` 读取 `decided_by`，标明是谁作的决定。人签署的显示“人工决定”和账号。主管在静默授权下的决定显示“主管受托决定”和授权人，不显示为人的签署。

## 领域服务页

地址为 `?view=services&service=<服务 id>@<版本>&tab=spec|call|requests`，项目写在 `project_id`。左栏按领域包分组，可搜索。内部服务折叠显示，只能看规范，不能调用。数据来自 `query.domain.services`，没有项目的领域包也能看规范。

| 页签 | 内容 |
|---|---|
| 技术规范 | 简介、所属业务、包版本与摘要、调用方式、输入与输出字段表、交互协议、服务水平、接口地址与限制、依赖、请求状态与错误码、原始契约 |
| 调用 | 选择项目（只有一个时自动选中，没有时可新建）、表单、代码示例。提交后转到请求记录 |
| 请求记录 | 本项目中这个服务的请求、作答、结果与下载 |

服务水平并列两个数：契约 `slo` 写的承诺值，和 `query.domain.service_stats` 按近 30 天请求算出的实测值。没写承诺显示「未声明」，没有完成的请求显示「暂无数据」。完成耗时扣除等人答复的时间。承诺值只用于展示，平台不据此告警或限流。

项目还停留在旧版领域包时，表单和请求记录使用该项目实际运行的契约。

## 平台入口

业务清单用 `businesses[].services` 引用服务 id 和版本。Host 只投影具有处理器的公开服务。平台读取激活目录，在 `?domain=<包名>&view=overview` 展示服务，通过 `view=service:<服务 id>@<版本>` 打开通用页面。服务包无需业务 `entry`、顶层 `ui`、页面资产和页面专用权限。

```bash
devdesk-domain service-page <包目录> [--service <服务 id>]
```

该命令只打印相对链接，服务不唯一时需指定服务。工作台验收按 `verification.page = "platform"` 核对激活目录并调用服务。历史委托的 `standard` 保留只读模板校验。已有专用工作台继续由原绑定打开。

### 试装时怎样核对页面

`verification.page = "platform"` 的交付，隔离试装用真实浏览器渲染本页的平台组件，领域包的代码和令牌都不进入浏览器。试装器按契约的 `services[].ui` 取字段名，按试装请求实际提交的全部文件和返回的全部行核对：

- 提交表单按已签输入填写，提交内容与签署相同。没有填写的可选枚举不出现在提交内容里。
- 每一行显示它所属文件的原图，图上的框与数据一致，需要人处理的框为红色。没有行的文件不影响其他行。
- 待确认的格都能修改，其余格只读。修改后再改回原值，不作为更正提交。只改一格时，只提交这一格。

浏览器和网页源码由 Host 设置指定，见[命令行与打包](../../sdk/cli-and-packaging.md#隔离试装的-host-设置)。没有设置时，试装结果的 `page` 为 `{"status": "not_verified", "passed": false, "reason": …}`，不会写成已通过。
