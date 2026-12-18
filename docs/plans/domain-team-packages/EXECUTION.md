# 团队型领域包执行记录

**2026-12-15 · 本地工程联测与发布演练。** [主计划](PLAN.md) · [分层复查](ARCHITECTURE.md) · [定义契约](DEFINITION.md) · [验收标准](ACCEPTANCE.md)

## 本轮交付

- P1–P2.1。领域接入 0.3.1 支持向已有包新增业务、核对基线、共享已有定义并装配多个业务页。软件开发 0.6.65 可从接入包的已签范围预填平台 Feature。真实委托沿用原项目和工作队列。新源码仓库按需补齐构建脚本、说明与忽略规则，保留项目已有文件。
- P3。内核目录 core-v14 提供材料工具第 3 版。基础组件新增「Extended Tools」，同时列出通用服务、已注册扩展及 L1 接口，可按名称或方法查找。公共目录无需上传材料。项目另查受权的 OCR 方案。见[材料接口](../../sdk/office-materials.md)和[引擎策略](../../sdk/ocr.md)。
- P4–P5。日报仓库 `xfork24/chec-integration-test` 的本地 main 提交 `952d93f`，由开发代理并行实现，未走真实软件开发包 Feature。源码执行 `./build.sh`，通过团队定义核对。制品 `dist/pile-driving-report-0.2.0.zip`，SHA-256 `b24d457c11ab064eeef3c57937da332d353035deadd4d52a384eeba833c72e32`。采用合成记录启动隔离 Host 和真实浏览器。
- P6–P7。已模拟人工批准、下载和版本回退，已验证反馈入口、流程可启动及工程分流。未以业务方名义代签 H1/H2/H3，未对外投递、上线或产生外部模型费用。4317 仍使用原制品。只读复查能力、活动包、工程项目摘要、5 个业务日与 9 份修订均与 P0 基线一致。

## 联测结果

下列日志位于本机 `target/domain-team-final/`，属于可重建的测试输出。真实客户留样和正式签署未计入通过数。

| 链路 | 已核实的工程行为 | 证据与剩余范围 |
|---|---|---|
| A1 目录与装配 | 0.2.3 升至 0.3.1，原 85 项源修订不变，新目录 98 项，软件包同时激活。全局和包内可查看 L1，未选项目不读取项目策略。 | `upgrade2.log`、`verify-web.log`。复测覆盖 6 项。旧包、错误绑定和交付反例见 [SDK 测试](../../../tests/entrypoints/domain_team.mjs)。 |
| A2 识别到下载 | 一张合成图产生 6 个本机候选。核实 7 项决定，刷新后保留更正和留空。手工批准执行 `bfea34ed-0f6f-d646-358f-483b87cba4bb` 后独立回读 XLSX，行值为 `AB-101 / 空 / AB-103 / 2300 / 33.5 / 0 / 66`。 | `pile-settings3.log`。工作簿 SHA-256 `fa2aeaf639cafbbb2e1eac4902f77e14b97ddedf987a04f9af674acc74fe25a7`。两张真实留样仍待验。 |
| A3 识别方案和岗位 | Apple Vision 和 Tesseract 实测均识别出 `ALPHA 284`。专用 OCR 与视觉 LLM 回环服务覆盖分歧、重放、预算和撤权。项目页展示方案，保存人工调度并重载后，新发布流程等待人工确认。 | [Host 验证](../../../tests/entrypoints/ocr_host.py)、`ocr.log`。商用端点、真实账单、替换 Agent 后的模型调用未验证。 |
| A4–A5 批次与恢复 | 日报 27 项测试含 2、50、65、200 条模拟批次和 105 天历史，异常、迟到结果、重复与发布冲突。真实浏览器演练刷新恢复。 | `pile-final.log`、`pile-settings3.log`、[批次调度](../../../tests/entrypoints/material_batch.mjs)。长批量全程实图、停机注入和性能待测。 |
| A6 升降级 | 0.1.1 创建旧修订，升级后旧表只读。发布新表后回退并重新激活，核对两版记录保留。 | 日报仓库 `authoring/smoke.py` 与 `authoring/browser.mjs`。设置 `PILE_LEGACY` 指向旧 ZIP，`PILE_LOCAL_OCR=1` 和 `PILE_MANUAL_GATE=1`。正式首单未执行。 |
| A7–A8 改进与交接 | 分析、发布、反馈三条流程完成启动检查，探针随后取消。发布另走完整的人工演练。已签范围可预填平台 Feature，确认前不提交。跨项目委托独立测试通过。 | `delegation.log`、`verify-web.log`、`final-sdk.log`。真实 Agent 改进提案、独立评价、采用后运行、工程变更与 PR 未验。 |
| A9 新增业务 | 已有包选择、两个业务页切换与刷新、保留草稿、旧基线拒绝、回退及接入申请通过。 | [隔离用例](../../../tests/entrypoints/domain_extension.py)、[浏览器用例](../../../tests/browser/kernel/domain-workbench.spec.ts)、`final-onboarding.log`。在真实项目上的二次交付仍须单独批准。 |

[文档处理](../../../tests/entrypoints/document_materials.py) 5 项通过。SDK、报表、团队定义和批次共 39 项通过。原材料回归 20 项通过，另以 500 行双表样例完成签名试装、浏览器下载、修订和拒绝后保留有效版本的检查（`final-trial.log`）。Host 和 SPI 共 137 项通过，7 项忽略（`final-host.log`）。日报最终重跑执行 `85a36472-3386-b398-9eaa-c7c714219623`，工作簿摘要一致，升降级复查通过（`final-pile.log`）。首轮浏览器联测出现沙箱握手超时及切页抢先刷新，前者单独复测通过，后者改为等待实际目标页和地址再刷新，连续 3 次通过。项目设置演练补充了指定操作的授权确认，Web Core 动态加载路径改为相对当前沙箱模块解析。

## P0–P2 历史基线与范围

- DevDesk 源码起点 `7d1109e9`，开工前工作区已有未提交修改。日报仓库 `xfork24/chec-integration-test`，主线 `main`，本地 `41da06e`，未改动。4317 可见该仓库的工程项目有一个 Feature。未核实到已绑定 DevDesk 仓库的可用工程项目，尚未验证真实写权限和 CI。
- 4317 活动领域代次 12，能力清单有 65 个处理器、348 个 RPC。软件开发包 0.6.64、接入包 0.2.3、日报包 0.1.1。基线与结束时的能力、三个活动包、项目查询和日报清单相同。5 个业务日、9 份修订，每日保留的来源数按查询顺序为 1、2、2、1、1。保留的是当前实体有据可查的数量，未推断旧修订已丢失的来源。
- 实际 Host 没有重启，也没有向 4317 安装包或写入业务项目。构建时发现 4317 使用开发输出目录 `web/dist/core`，该目录曾临时写入候选版。已经恢复，原源码重建与恢复目录逐文件一致，通过 4317 HTTP 回读首页和 Kit 验证。后续用专用输出目录，先检查是否与运行实例共用。
- 初验使用临时 Host、独立目录和合成材料。恢复演练复制的是停机后的测试数据集。未复制真实原图、业务数据集或私有留样。日志和临时制品位于本机 `target/domain-team-p0-p2/`，该目录会被清理，重跑入口见下表。

| 对象 | 基线或候选 SHA-256 |
|---|---|
| 原工作台首页 | `cee207891914a8d489e765c0efbe592ed025f3f50b0527b25baed91496725022` |
| 原接入 ZIP | `f93457fb492c850829e29b641e3018bc7269effde44dd0c2107b5c36e18847a5` |
| 原软件 ZIP | `8a256221a82161206ab216a2e7245d9ef14dc017465c09a2d2d78cf12e5909d0` |
| 原日报 ZIP | `bc932da5224d79d61b881588285b2ae0318318e13874144262908a59bb207070` |
| 初验前本地 debug Host，非 4317 进程 | `2ba3e14dda66f99cfd7e56ff1e6ad19bc8dd9bade40e1b5f2e2718b01a0a3a30` |
| 初验 debug Host 0.6.0 | `4ec4df6f1e1d347764d69d1e8ac68602b4ff8b988fc1c7e39a72ca6f6752ad1e` |
| 初验 Web Core 0.6.0 首页 | `19bfaaee0ad2cbc7347ee375b416dab6abf892f7cb4a396de108b3c2583fc1d7` |
| SDK 0.6.0 开发能力目录文件 | `19f03ba4bcf1cff56a13f824e43cba5d74e557635bd19a526b74c2e3335df6e9` |
| 初验接入包 0.3.0 | `e93a0b704544ac326d8fb28d11ca62f984a5d528035674e20d387732dc9b7c35` |
| 初验软件开发包 0.6.65 | `c9d6a7dee8a672dfc145a30b37fc694ef384ff997c574ea5a3dd1ea5e47e4325` |

## 工作项

| 工作项与责任 | 已交付和实测 | 剩余条件 |
|---|---|---|
| P0 · 平台与独立验收 | 旧包在原版和候选 Web Core 都可打开。合成 2、50、65、200 项分别拆为 1、7、9、25 批，实体实际保留 2、50、64、64 项。105 个业务日只读第一页遗漏 5 日。刷新丢失未发布决定。停机恢复后首批 100 项及续页游标一致。 | 这是批次与持久化测试，未对 200 张原图做模型性能测试。P3、P4 修复后把截断、丢失改为负例。 |
| P01a、P01b、P01c · 平台与两包 | [构建装配](../../../sdk/domain/lib/workbench.mjs)和[共享页面](../../../web/src/kit/DomainWorkspace.tsx)支持按包声明顺序、首页、项目上下文和缺少依赖提示。接入包迁移，软件开发包复用目录。非 Git 制版示例可浏览、刷新和切换，旧日报继续独立入口。 | 共享设置页首版展示已保存的标准、流程和绑定。软件项目配置编辑和 Git 操作仍用专页。继续覆盖所有可选页面的权限组合。 |
| P02a、P02b、O01–O03 · SDK 与接入团队 | [结构化契约](../../../sdk/domain/lib/team-definition.mjs)检查编号、分组、引用、责任、依据和验收。接入包新发 `discovery:2`、`standard:5`。Host 从冻结步骤核对独立草案、复核意见和 H1。日报合成草案识别 3 项领域开发、1 项平台开发。 | 示例用于测试，不代表正式业务范围。实际账户授权、外发与模型可用性需单验。 |
| O04、O05 · 接入工程师、软件工程项目 | [编译及核对](../../../sdk/domain/lib/team-audit.mjs)复用现有领域模型生成和三方差异机制。接入包提供 `engineering:3` 交接入口，按签署步骤复用事项，平台工作单分开。新旧两个真实 ZIP 隔离升级，85 个旧修订逐字节一致，旧项目仍为 `discovery:1`。 | 已测交接草稿、流程选择、委托基础设施和队列。未完成真实两包对同一 H1 的补问、重试、合入和回报。 |
| O06、P02c · SDK、Host 与验收岗 | 制版示例经源码、ZIP、安装及项目绑定检查。拒绝缺角色、错绑 Skill、无匹配流程、错误执行器和过期确认。单独读取真实隔离委托的执行记录，核对步骤、工具及输出编号。 | 静态检查不能证明 UI 所有路径都调用了流程。执行核对不替代交付正文、条件分支和逐次工具回执的独立业务验收。 |
| O07 · 业务项目和工程项目 | SDK 能输出关联记录和六种变更路由草案，覆盖数据、配置、方法、需求、领域代码、平台代码。 | 输出由调用方保存。工程项目关联仍需核验真实受理关系，正式包反馈 UI、持久化回传及采纳效果留待 P4、P7。 |

## P0–P2 初验记录

| 初验入口 | 结果 | 本机证据 |
|---|---|---|
| 4317 只读盘点、旧版缺陷复现与副本恢复 | 前后对照一致，三项旧缺陷均可复现 | `before.json`、`after.json`、`p0.log`、`legacy.log` |
| `cargo test --locked -p devdesk-host domains::` | 17 通过，3 项依赖其他验收环境或回执而忽略 | `host-test.log` |
| [SDK](../../../tests/entrypoints/domain_sdk.mjs)与[定义、负例](../../../tests/entrypoints/domain_team.mjs) | 28 通过 | `sdk-final.log`、`pile-preview.json` |
| [接入包](../../../tests/entrypoints/domain_onboarding.py)、[跨项目委托](../../../tests/entrypoints/delegation_smoke.py)、隔离升级 | 接入包 93 个配置修订、软件开发包 469 个。共存、升级、制版包项目配置核对、合成双项目委托回报通过。 | `smoke.log`、`upgrade-exact.log`、`delegation.log`、`run-proof.log` |
| [接入](../../../tests/browser/kernel/domain-onboarding.spec.ts)、[公共示例](../../../tests/browser/kernel/domain-workbench.spec.ts)、软件包配置列表、执行与 Feature 队列 | 首轮 29 通过。新增项目执行页曾误用个人待办接口，改为项目查询后重测。补齐电商测试 ZIP 后，最终 9 项兼容检查通过，含前述 4 项接入和公共示例，两个数字不累加。 | `browser.log`、`browser-compat.log` |
| Web Core 构建、Web 与软件包 TypeScript、相关 ESLint、Web 边界 | 通过。内核和领域间违规依赖计数为零。 | `web.log`、`typecheck.log`、`software-type.log`、`lint.log`、`boundaries.log` |
