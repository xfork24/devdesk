# 领域包公共页面集中到外层

日期：2026-12-23。状态：已实施。按用户要求未做统一验收：完整门禁和全量浏览器套件未跑完，部分旧浏览器用例仍按包内入口编写。

## 1. 目标

每个领域包现在都在自己的折叠框下重复显示角色讨论、流程与规范、角色与代理、基础组件、历史记录。改为在外层各保留一份，集中展示所有包的内容并标明来源。

改完后的侧栏：

| 位置 | 内容 |
|---|---|
| 外层 | 工作与待办、领域管理、各领域包、角色讨论、流程与规范、角色与代理、基础组件、历史记录、设置 |
| domain-onboarding | 领域接入、执行与交付、项目设置 |
| software-development | 工作总览、执行与交付、项目设置 |

### 已确认的决定

1. 三个目录页（流程与规范、角色与代理、基础组件）默认展示所有包的内容，支持按包过滤和搜索。
2. 前端用现有接口逐个领域读取，合并后标来源。打开和编辑条目时，请求带上它所属的领域。
3. 来源标签：领域包用首字母缩写（DO、SD），平台内置标 `Core`，用户自建标 `Custom`。
4. Agent 列表改为两级可折叠：一级是 Role，二级是 Harness 与 Model 的组合。
5. 角色讨论和历史记录先选项目再看内容。

### 不做

- 不新增 RPC，不改 SQLite 结构。
- 不做跨项目混排的讨论或历史时间线。
- Capability 列表（两个包共 351 个）本期保持平铺，靠过滤和搜索查找。它可以服务多个 Role，按 Role 分组会重复出现。

## 2. 现状与约束

以下均来自读代码、目录文件和现有测试，没有在运行中的 Host 上实测。

| 编号 | 事实 | 对方案的影响 |
|---|---|---|
| F1 | 外层已有五个页面的全局版（`web/src/core/CorePages.tsx`）。启用任何领域包后，前三个入口被隐藏（`DomainWorkbench.tsx:783`） | 页面可复用，去掉隐藏条件 |
| F2 | 请求不带 `domain_epoch` 时，目录不含任何包的条目（`project_scope.rs` 的 `configuration_scope`）。带上 `domain_id` 和 `domain_epoch` 才返回该包内容 | 必须逐领域读取再合并 |
| F3 | 两个内置包的目录条目标识全部以 `<包 id>.` 开头。平台条目以 `builtin-`、`engineering-`、`core-` 开头 | 可以由标识判断来源 |
| F4 | 前端配置缓存只记一个 `project_sources` 版本（`configuration-client.ts`），而每个领域返回的值不同 | 逐领域读取会反复清空缓存，并发时可能报“配置已变化”。**必须先修** |
| F5 | 包内目录页带项目上下文，会列出项目私有的 Agent、Workflow、Skill 等。外层目录页没有项目上下文 | 外层要加可选的项目范围，否则看不到、也改不了项目私有配置 |
| F6 | 包的流程详情页要求 `pages` 同时声明 `discussion` 和 `execution`（`DomainWorkspace.tsx` 的 `supportsWorkPages`） | **不能从 `domain.json` 删 `pages`**，只能不在导航里显示 |
| F7 | 包内讨论页有包自己的功能：SD 可选当前 Feature 或 Task，DO 使用自己的附件封存 | 外层通用讨论页不能直接替代它 |
| F8 | 包内跳转会优先留在包内的同名页面（`navigateConfiguration`，SD 的 `App.tsx` 另有一份） | 两处都要改为跳到外层 |
| F9 | 两个包各有 164 个 Agent，共 328 个，只属于 14 个 Role，每个 Role 有 23 或 24 个。所有 Agent 都能经 Capability 查到 Harness 和 Model | 两级分组可在前端完成，索引已有所需引用 |
| F10 | `DomainWorkspace` 属于 Host 提供的 `devdesk-kit`。DO 和外部的 pile-driving-report 都用它，SD 有自己的导航 | 改 kit 一次即可覆盖前两者，它们不用重新打包。SD 要改代码并升版本 |

## 3. 设计

### 3.1 合并读取

新增 `web/src/core/catalog-request.ts`，提供一个与现有 `request` 签名相同的函数，交给现有目录组件使用。Role、Agent、Workflow 等管理组件的读写逻辑基本不用改。

| 请求 | 处理 |
|---|---|
| `query.configuration_index`、`query.integrations`，未选项目 | 先不带领域读一次（Core 与 Custom），再逐个已启用领域读取，各自翻完所有页，按条目 id 去重合并 |
| `query.configuration_records` | 按每个引用的所属领域分组读取，再合并 |
| 其他带 `id` 或 `target` 的读写 | 带上该条目所属领域的 `domain_id` 和 `domain_epoch` |
| 新建 | 按所引用的条目确定领域。没有引用任何包时不带领域。引用了两个包时拒绝保存并说明原因 |
| 已选项目 | 全部请求带该项目及其所属领域，与现在的包内行为一致 |

条目所属领域的判断顺序：标识前缀命中已启用的包；否则看它只在哪个领域的结果中出现；都没有则不带领域。

**失败处理**

- 某个领域读取失败时，其他领域照常显示，列表顶部注明哪个包没有读到并提供重试。
- 领域代次变化（`domain_epoch_conflict`）时，刷新领域目录后重读一次。
- 写入失败不自动重试。

### 3.2 缓存版本按领域分开

`configuration-client.ts` 的 `sources` 改为按 `domain_id` 分别记录，缓存键使用请求所属领域的版本。某个领域的版本变化只让该领域的缓存失效。Host、全局版本和数据集变化仍全部失效。

### 3.3 来源标签

| 条目 | 标签 | 悬停提示 |
|---|---|---|
| 标识以包 id 加点号开头 | 包缩写，如 DO | 包 id 和标题 |
| 平台内置，包括 L1 扩展工具 | Core | 平台内置 |
| 用户自建 | Custom | 依赖某个包时注明包名 |
| 项目私有 | Custom | 项目名和所属包 |

- 包条目或平台条目被修改过时，来源标签不变，沿用现有的“已修改”标识。
- **缩写规则**：按 `-`、`_`、`.` 分词取首字母并大写，单个词取前两个字母。两个包缩写相同时，对这几个包逐个加长末词，直到不同。例如 `pile-driving-report` 为 PDR。
- 标签显示在列表条目右侧，由 `ConfigurationList` 统一渲染。没有来源信息时不显示，因此包内其他用到该列表的地方不受影响。

### 3.4 过滤与搜索

- 列表搜索框下方增加一行来源选项：全部、各已启用的包、Core、Custom。默认全部。
- 过滤与搜索同时生效。选择写入 URL 的 `source` 参数，刷新和分享链接后保持。
- 按包过滤时，也包含依赖该包的 Custom 条目。
- 搜索范围增加包 id、包标题和缩写。
- 页面顶部增加可选的项目范围，默认“全部（不限项目）”。选定项目后显示该项目可用的配置，包括项目私有配置。

### 3.5 Agent 两级列表

```text
搜索…
[全部] [DO] [SD] [Core] [Custom]

▾ Domain Architect                    23   DO
    Pi · GLM 5.3 Flash          v4 · Global
    Pi · DeepSeek Pro           v4 · Global
    OpenCode · MiniMax M3       v4 · Global
▸ Domain Business Analyst             23   DO
▸ Software Architect                  23   SD
```

- 一级按 Role 标识分组，不按 Role 版本分组。同名但属于不同包的 Role 分开显示。
- 二级名称由 Capability 引用的 Harness 和 Model 名称组成，按 Harness、Model 排序。少数 Role 下有两个 Agent 使用同一组合，这时附上 Agent 名称以便区分。
- 默认全部折叠，分组行左对齐。只有指向某个 Agent 的链接（URL 带 `config_object`）会展开它所在的 Role。搜索时自动展开有匹配的 Role，清空后恢复原状态。
- 查不到 Role 或 Capability 的 Agent 归入“未关联角色”，按原名显示。
- Custom 的 Agent 放在它所属的 Role 下，自身显示 Custom 标签。
- 一级行用按钮实现，带 `aria-expanded`，支持键盘操作。

实现为新组件 `web/src/kit/AgentTree.tsx`，与 `ConfigurationList` 共用搜索、过滤和标签。

### 3.6 角色讨论

外层提供入口和项目选择，讨论内容仍由项目所属的包渲染，保留 F7 中的功能和现有权限边界。

- 外层选择器列出全部项目，按包分组并显示 DO、SD 标签。项目归属通过逐领域读取 `query.project_directory` 得到。
- 选定项目后，打开该包的讨论页（`domain`、`project_id`、`tab=discussion`）。侧栏高亮外层的“角色讨论”，不展开领域包，页面顶部保留项目选择器。旧的讨论链接继续有效。
- 保留现有的“全局 / 跨项目”选项，仍使用 `CoreDiscussion`。
- 从“执行与交付”打开的步骤会话（带 `root` 和 `session_id`）仍属于执行与交付，不改变高亮。
- 查不到所属包的项目使用通用讨论页，不显示包标签。

### 3.7 历史记录

外层历史页增加项目选择，与角色讨论共用选择器，选中的项目写入 `history_project`。选“全局”时与现在一致，选项目时使用 `CallHistory` 的项目范围。

### 3.8 包内导航和跳转

- `DomainWorkspace` 的导航不再列出这五项，页面声明和权限保持不变。
- 包内指向目录和历史的链接一律打开外层页面，带上原对象、项目和来源。旧链接（如 `tab=actors`）自动转到外层对应页面。
- SD 的 `App.tsx` 做同样调整：移除五个导航项、目录页和历史页，保留讨论页供外层入口和步骤会话使用，并升包版本。

## 4. 实施步骤

每步先写失败的测试，再实现。

| 步骤 | 内容 | 主要文件 | 完成标准 |
|---|---|---|---|
| S0 | 验证后端假设：带领域代次可修订包内 Role 和 Agent；Core、Custom 条目在各领域结果中的出现规则 | `crates/host/src/domains/engineering_tests.rs` | 测试给出明确结果。与 §3.1 不符时先修订本计划 |
| S1 | 缓存版本按领域分开 | `web/src/sdk/configuration-client.ts` | 交替和并发读取两个领域时互不失效；单领域变化只影响自身 |
| S2 | 合并读取与请求路由 | `web/src/core/catalog-request.ts` | 合并、去重、翻页、路由、单领域失败、代次变化均有测试 |
| S3 | 来源标签、过滤、搜索 | `web/src/kit/catalog-source.ts`、`ConfigurationList.tsx`、`style.css` | 三个目录页的所有列表显示标签；缩写冲突有测试 |
| S4 | Agent 两级列表 | `web/src/kit/AgentTree.tsx`、`AgentCatalog.tsx` | 328 个 Agent 显示为 14 个 Role 分组（另加 Core 的 Role），搜索与深链接正常 |
| S5 | 外层导航、项目范围、讨论与历史的项目选择 | `DomainWorkbench.tsx`、`CorePages.tsx`、`CoreDiscussion.tsx`、新增 `ProjectPicker.tsx` | 启用包后外层显示全部入口；SD 讨论可选 Feature/Task，DO 讨论可上传附件 |
| S6 | 移除包内导航并调整跳转 | `DomainWorkspace.tsx`、`configuration-links.ts`、SD 的 `App.tsx` 和版本号 | 包内只剩三个入口；旧链接到达正确页面；DO 流程详情页正常 |
| S7 | 更新受影响的浏览器测试和文档 | `tests/browser/**`、`tests/entrypoints/**`、`docs/web`、`docs/sdk`、`docs/onboard` | 全部检查通过 |

S1 到 S4 不改变现有入口，可以先合入。S5 和 S6 必须一起发布，否则会出现重复入口或缺少入口。

## 5. 验收

**自动检查**

```bash
./scripts/check/check-style.sh
./scripts/check/check-architecture.sh
node scripts/check/check-web-boundaries.mjs
cargo test --workspace --locked
node --test tests/entrypoints/catalog_sources.mjs tests/entrypoints/configuration_links.mjs tests/entrypoints/configuration_query_cache.mjs
npm --prefix web run test:e2e
```

`catalog_sources.mjs` 为新增文件，需要加入 `scripts/check/check.sh`。按名称搜索，约 18 个浏览器测试文件和 2 个入口测试用到这五个入口，需要逐个核对。不能只删断言，要改为验证新位置上的同一功能。

**同时启用 DO 和 SD 后人工核对**

1. 角色与代理默认显示两个包的 Role，标签为 DO、SD；过滤 DO 后只剩 DO 和依赖它的 Custom。
2. 分别修改一个 DO Role 和一个 SD Agent，刷新后内容正确，另一个包没有变化。
3. 自建一个引用 DO Role 的 Agent，它显示在该 Role 下并标 Custom。
4. 选择项目后能看到并编辑项目私有配置。
5. 停用 SD 后，SD 条目和过滤项消失，DO 不受影响。
6. 从流程步骤跳到 Role、Spec 和会话，返回后仍在原步骤。
7. 不启用任何包时，外层页面与现在一致。

**性能**：在同一台机器上比较改动前后的目录页首次打开和再次打开时间。目标沿用工作台标准，简单操作 P95 不超过 200 ms，级联操作不超过 500 ms。

## 6. 风险

| 风险 | 处理 |
|---|---|
| 包越多，首次打开的读取次数越多 | 并行读取，先到先显示。S5 实测超标时再评估由后端一次返回 |
| Host 只缓存 8 份目录视图，多个包加多个项目可能反复重建 | S5 用现有的缓存命中计时确认，必要时调整容量 |
| 外层页面权限高于包内沙箱，原来只读的条目变为可编辑 | 与现有外层页面的权限一致。保存包条目时提示会产生新修订，已有使用方保持原引用 |
| 第三方包使用自己的导航，仍会显示旧入口 | 旧入口继续可用，只是重复。在 SDK 文档中说明如何调整 |
| 讨论页同时处于外层入口和包内页面，返回和高亮容易出错 | S5 为直接进入、步骤会话、旧链接、切换项目、浏览器后退分别写浏览器测试 |

## 7. 待评审的三处补充

这三处是分析中发现的，超出最初的要求，默认按下面的做法实施：

1. **目录页增加可选的项目范围**：否则项目私有配置搬出后无处查看。
2. **讨论内容仍由各包渲染**：外层只提供入口和项目选择，否则 SD 和 DO 会丢失已有功能。
3. **Capability 暂不分组**：只提供过滤和搜索。
