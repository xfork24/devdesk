# 领域接入统一主流程执行记录

**2026-12-15 · 已完成首轮实现与隔离初验，尚未联合放行。** [主计划](PLAN.md) · [验收条件](ACCEPTANCE.md) · [操作说明](../../plugins/domain-onboarding.md)

基于 `main` 的 `54939042` 和本地未提交改动构建。使用 macOS arm64、独立 Host、临时项目、Docker 和合成输入。首轮隔离验证未改动 4317，未执行真实研发投递或生产发布。后续本地升级见下文。

## 实施进度

| 批次 | 实现与验证 | 边界 |
|---|---|---|
| P0 | 对比 0.3.3 与 0.4.0 的 ZIP，原 98 个配置定义逐字节一致，原 7 个实体定义逐项一致。新增配置和实体以新修订提供 | 仍需用旧数据副本核实运行中事项和归档 |
| P1 | [接入目录](../../../plugins/domain-onboarding/lifecycle.mjs)默认采用 `standard:7`、`onboarding:1` 和 `agent_auto`，新建与扩展共用定义、实现、试装、上线四阶段。H1 校验业务依据、设计复核、样例与增量基线 | 已到自动规划入口。预留编号不计为实际主管派发 |
| P2 | [研发授权](../../../crates/host/src/domains/release/lifecycle.rs)独立绑定本根 H1、目标项目和环境。沿用软件开发包 `sdk.domain-package.v1` 与 Feature 队列。软件包独立接单测试覆盖拒绝、受理启动和取消 | 当前限定合成和公开说明，委托和补问均禁止转交附件。文本内容仍须审查。平台缺口保留单独受理路径 |
| P3 | [候选构建](../../../kernel/core/tools/builtin-tool-package-prepare-v2.json)支持 SDK 配方和已签收的工程 ZIP。[通用试装](../../../sdk/domain/lib/materials/domain_trial.py)核验正例、反例、留样与旧业务回归。H2、H3 绑定本次构建。完成前要求目标激活、真实首单和独立核对凭证 | 直接装配的登记页适用于单输入、单结果、可声明的标量字段。自动调度业务需声明隔离试装入口，离线通过不代表正式 Agent 已运行 |
| P4 | [接入工作台](../../../plugins/domain-onboarding/web.mjs)展示阶段、后续处理和配置差异。用户明确采用新版后影响新事项。保留原签署和交接入口。流程目录按项目统计实际根执行并区分仅历史引用 | 已验证旧规范选择、草稿迁移、第二事项和切回旧选择。真实在途升级及平台回退待验 |
| P5 | 六件发行产物已构建并通过摘要校验。使用解包 Host 依次启用软件开发、领域接入和电商包，每次重读各包默认配置和项目成功 | 旧数据、真实主管调度、业务签署、上线和回退须另外验收 |

## 逐项验收状态

| 用例 | 已取得的证据 | 尚缺的证据 |
|---|---|---|
| A1 新建打桩日报 | 接入启动、跨项目委托与重启、软件包接单、原报表试装分别通过 | 同一事项的两位主管协作、研发补问、独立测试、合入、签署、首单及工作簿回读 |
| A2 扩展已有包 | 公共基线、两个业务页签、基线过期拒绝、回退通过。隔离回退记录 `01825a48-e46c-43df-90d5-fd4022253b4b` | 原日报仓库扩展周报，验证原数据和旧业务再运行 |
| A3 来件分类登记 | SDK 从模型构建，工作台提交并按编号查回。独立试装正例、拒绝、留样和故意不符的预期均符合判定 | 经接入主管组织直接装配并完成 H1–H3 和目标首单 |
| B1 授权 | 校验目标、请求键、入口、禁止原件、平台缺口 | 无可用接收方、多候选和授权补齐后的原地恢复 |
| B2 变更 | 独立样例、扩展回归和过期基线拦截 | 改规则后的设计返工、重复签署及迟到回报 |
| B3 恢复 | 相同启动命令复用预留编号，委托重启回归通过 | 同根在合入、发布登记、首单提交后分别断连重试 |
| B4 签署 | 未授权和同摘要不同构建的拒绝条件已分测 | 全部撤权、目标变更、签署重放和实际签署顺序 |
| B5 上线异常 | 回退分测通过，Host 完成检查要求签署、首单和独立核对一致 | 在发布任务中断、激活漂移、首单缺失及错误时演练恢复 |
| B6 工作与归档 | 浏览器验证待办、轮次、原文、缺失会话降级和软件包查阅隔离 | 在旧数据副本归档、重启、删除并核对共享材料与受托侧 |

## 分项复核

- [跨版本迁移](../../../tests/entrypoints/domain_onboarding.py)在独立项目 `a6210d63-efdf-45b7-96d9-dd34b5fdb62d` 先安装 0.3.3、保存项目配置并创建草稿。再启用 0.4.0，确认项目原选择未被改写。显式采用新版，再切回旧选择，两次均比对原草稿完整内容通过。这里切换的是项目配置，平台二进制版本保持不变。
- 新接入隔离项目 `2a65dac1-d31a-4ed7-b98a-320aade23e42`。首次与重试均返回 `47257fc9-e38e-339e-7011-a8804303bf02`。仅确认自动规划受理。
- [来件登记模型](../../../tests/fixtures/domain-models/intake-register.json)构建的 ZIP 摘要为 `55acf210f48923fd3531077410df10f47c5dce76065c313501ece813c78742aa`。正例执行 `24d69459-7333-8fd2-9978-0abdb7cf7dc3`，拒绝执行 `e62d5085-9cf4-a484-7768-8b99b4a85509` 无结果记录，留样执行 `062bba8e-dea2-9aa2-a4c4-feb93de30972`。并行初试一次 Docker 握手超时，单跑和解包复跑通过。
- `cargo test --locked -p devdesk-host domains::` 21 通过、4 忽略。另运行 `cargo test --locked -p devdesk-host compile_public_sdk_record_package -- --ignored` 通过。核心 `workflow_delegation` 13 通过。Host 全目标 Clippy 按警告即失败执行通过。默认目录、架构、Web 边界和文档校验均通过。
- `node --test tests/entrypoints/domain_team.mjs` 9 通过。按 [Playwright 配置](../../../tests/browser/playwright.config.ts)执行 `kernel/domain-onboarding.spec.ts`、`kernel/operations.spec.ts` 和 `software-development/workflow-read-isolation.spec.ts` 共 48 通过。使用 release Host 和 Web Core 复测前两组及 `kernel/domain-record.spec.ts` 共 10 通过，两次运行有重叠。接入用例由夹具现场构建测试包。
- [软件接单](../../../tests/entrypoints/software_intake.py)使用发布包和合成委托方，止于流程启动后取消。[跨项目委托](../../../tests/entrypoints/delegation_smoke.py)、[重启](../../../tests/entrypoints/delegation_restart.py)、[扩展](../../../tests/entrypoints/domain_extension.py)及[旧版报表](../../../tests/entrypoints/report_trial.py)各自使用临时项目。

以下复核命令在仓库根目录执行。要同时检查跨版本迁移，在第一条命令后追加 `--previous` 和旧版 0.3.3 ZIP 的路径。将 `DEVDESK_SDK` 和 `DEVDESK_SDK_HOST` 指向解包 SDK 和 Host，`OUT` 指向制品目录，`TEMP` 指向空的临时目录。使用安装了测试依赖的 Python 环境。

```sh
python3 tests/entrypoints/domain_onboarding.py --host "$DEVDESK_SDK_HOST" --archive "$OUT/domain-onboarding-0.4.0.zip"
python3 tests/entrypoints/software_intake.py --host "$DEVDESK_SDK_HOST" --archive "$OUT/software-development-0.6.65.zip"
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" compile-model tests/fixtures/domain-models/intake-register.json --record-workbench --out "$TEMP/source"
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" build "$TEMP/source" --out "$TEMP/register.zip"
python3 tests/entrypoints/domain_trial.py --host "$DEVDESK_SDK_HOST" --archive "$TEMP/register.zip"
```

## 发行候选

通过 `scripts/release/package.sh` 分目标构建。Host 使用本地源码，Web、SDK 和三个领域包使用隔离源码快照。产物保存在 `target/unified-intake/release/`，以下为 SHA-256。

```text
b2eb68fa16b1de637b9e950ebdf4a2679a73e0613be282aca878f69280d32461  devdesk-core-host-0.6.0-aarch64-apple-darwin.tar.gz
86db28429a43ecd15773088c0135b7126bf9003d17b4f5b0b5b665196dc11bb9  devdesk-core-web-0.6.0.tar.gz
1d9e75748322b97e9fd743e57055884ad1dfabf365939fd0f516fade2d5e32b2  devdesk-domain-sdk-0.6.0.tar.gz
116f4efcd806974a91c76e16c91f79c63ce818411daa85b578e38a27e6f6ac57  domain-onboarding-0.4.0.zip
abf10af498ce4a3a9a1aa7f02e60f6fba74224823c845bb14d4651227c1a138b  ecommerce-outbound-0.1.21.zip
0d0c406b86e20b1873047b51678098f29d4ef319d92949d92a44a28d0a81b744  software-development-0.6.65.zip
```

## 0.4.1 工作台兼容与单日默认值

- 旧 Host 内嵌的 `core-v14` 缺少 `builtin-tool-package-prepare:2`，导致 0.4.0 ZIP 审阅失败。先在原数据副本上验证 `core-v15` 与配套 Web Core、SDK，再备份本地数据并更新 4317。原 0.4.0 和新 0.4.1 均通过实际页面审阅。发行版启动等待 macOS 钥匙串授权，工作台使用同源码、本机签名的开发版 Host，未验证 GitHub 和模型凭据。
- 启用接入包 0.4.1 和打桩日报 0.2.5。项目选择及工作编号不变，51 条业务实体的编号、修订和内容摘要一致。软件开发包保持 0.6.65。已有项目仍须显式采用新版流程。
- 接入表单、留样页、SDK 报表和打桩日报采用浏览器本地日期。数据副本验证新加坡与洛杉矶跨日场景。4317 实测打桩日报自动恢复当日批次、手动换日、切换标签保留日期、清空和指定日期链接。浏览器回归 16 项、打桩日报单测 32 项、SDK 团队配置 9 项及签名报表试装通过。

下一步先在获授权的专用测试环境完成 A3 同根签署和首单，再让两包主管在 A1、A2 自主协作。同步完成 B1–B6 未验部分和旧数据副本迁移。保留各次真实回执。产品联合放行仍须满足全部验收条件。
