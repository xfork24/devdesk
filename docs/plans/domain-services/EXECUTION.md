# 领域服务改造与隔离验收记录

2026-12-15 · [计划](PLAN.md) · [逐项要求](ACCEPTANCE.md) · [接入参考](../../design/reference/domain-service-api.md) · [工作台](WORKBENCHES.md) · [电商退役](RETIREMENT.md)

## 结论与边界

**按本轮确认的范围，L2/L3 改造已验收收尾。** 软件开发与领域接入以内部工作台为主，保留原页面、配置、流程、讨论和交付入口。两包默认不对外发布，隔离网站的接单与补问只用于验证协议通用性。打桩日报面向外部网站，默认直接交付、交互式交付和外部取消三条浏览器主线均已跑通。

本轮重点是服务分层、工作台体验与交付链路。真实模型与 GitHub 工程交付、真实业务签署、工地手写 OCR 准确率评估和穷举跨版本、跨端组合均不作为本轮收尾条件。下文保留原方案各项的实际覆盖范围，后续按实际问题补充回归。

- 先提交分层文档和计划 `73b68359`。改造期间做基本检查。集中验收前的工作台基线为 17 项通过。正式回归只组织一轮，失败后只复测相关路径，保留首轮结果。下文文件名均相对本机 `review/domain-services/final/`，不提交身份凭据、原始数据或二进制包。
- 采用单 Host。平台负责认证与授权、请求和事件、文件、待办、调度、执行关联与撤销。领域包声明各自的输入、角色、流程、业务结果和服务操作。自带前端保留受信操作和必要的平台管理入口，外部凭据只能执行发布范围内的操作。工作台的原有业务入口经 SDK 绑定到声明的服务操作。领域包内的流程和已有项目按原依据运行。
- 使用临时数据集、本地端口、合成图片、本机 OCR 和隔离签署身份。异常分值和计费争议使用可控回环提供方。软件开发、领域接入的真实模型与 GitHub 联测需按 [AGENT.md](../../../AGENT.md) 使用明确授权的专用账号、仓库和数据集，本轮未向外部仓库写入。合成图片上的准确度不能推定真实工地识别率。

## 候选与修复

| 项目 | 依据 |
|---|---|
| Host、Web Core、领域 SDK | 0.6.0，macOS arm64，发行模式。Host、Web 与两包构建快照 `d8b70233`。SDK 的浏览器试装入口在 `ee4e9e40` 修复后单独打包，见 `sdk-repack.log`。服务运行时见 `f3035068`，工作台绑定见 `493a7e40` |
| 软件开发和领域接入 | `software-development@0.6.67` 与 `domain-onboarding@0.4.2`。各有 84 和 71 个工作台操作，以及 3 和 5 个受限后台操作 |
| 日报 | 独立仓库 `xfork24/chec-integration-test`，最终 `0.3.2` 对应 `16e600992c2d3e0bddb94b2b3a11f821e614a636`。版本、来源与载荷摘要见[发行清单](../../../scripts/release/domains.json) |
| 发行核验 | `candidate/` 保留六件制品及来源回执。`candidate.sha256` 包含实际 Host 与制品摘要。`candidate2.log` 记录独立源码复建、临时密钥副本签名、漏包、混入退役包、错误来源和重复签名输入的拒绝 |

日报 0.3.0 在极快轮询时会过早结束等待。0.3.1 加入持久等待和退避，重验审批、取消、同日发布冲突。浏览器读取多页事件时曾因提前读到终态快照而关闭订阅，网站改为收到终态事件后关闭。0.3.2 解决从业务总览返回时丢失历史表单和日期的问题。与 0.3.1 相比，服务 Worker 未变。后续使用 0.3.2 定向复验跨端接续、批量取消、离线重放、历史和升级。未将不同构建的记录写成同一产物全量通过。

## 日报专项

[独立网站](../../../tests/fixtures/domain-services/site/server.py)使用自身会话。浏览器只访问网站同源接口，后端持有限定项目、服务版本、主体和角色的凭据。主线使用 Chromium 上传、查看事件、操作待办、下载和签收。受控时序和故障注入部分直接通过同一公开服务协议发起，触发窗口由只读观察器判定。下表分别标明。

| 范围 | 结果 | 证据 |
|---|---|---|
| PR1、A1 默认交付 | 网站上传两种表式的同名文件及一份重复图片，省略交互模式，提交即关页。重开后取回未审核的 Excel 与逐值 JSON。两行共 14 个字段，重复输入有记录。列位、零、小数、原始分值、摘要和独立回读通过，无人工待办 | `website3.log`、`website3/direct.{xlsx,json,png}` |
| A2 异常 | 受控引擎覆盖低分、缺值、校准回退、未识别及整批无可用值。整批失败没有最终交付。退回修改和签署后可独立回读 | `ocr3.log`、`ocr3/` |
| A3 重放与恢复 | 17 张图片，同键六路并发仅一个请求，换图、换模式拒绝。识别到第 8 张重启 Host。网站未连接期间自主完成，重开站点收齐跨页 140 条连续事件，页面核对 119 个字段 | `recovery4.log`、`recovery4/offline-events.json`、`recovery4/reopened.png` |
| B1 交互交付 | 独立网站三种身份。复核后下载首稿，重启 Host 后退回，修改 E2 并留空 A3，再审。错误身份、旧待办及错误摘要拒绝。实际审批工作流完成，最终文件与第二稿逐字节相同 | `website3/approved-snapshot.json`、`website3/draft-{1,2}.xlsx`、`website3/approved.{xlsx,json,png}` |
| B2、PR2 前端接续 | 网站与内置工作台相互发起和复核，工作台审批，两个方向取消，5 条通过。授权失效、过期与双人会签使用独立服务另验。未对日报每种配置变更组合重复此流程 | `handoff4.log`、`handoff4/`、`signatures.log` |
| B3 同日竞争 | 两单以同一日基线送审，先成功的一单发布修订 1。另一单被送回重新复核，随后取消。无覆盖 | `races3/conflict.json`、`races3/winner-snapshot.json` |
| C1 执行中取消 | 浏览器真实上传 17 张不同图片和一份重复图，进度至第 8 张时点击取消。回执为 `cancelling`，最终 `cancelled`，重新加载与重发后无最终文件。回执约 55 ms，Host 从接受取消到终态 136 ms，点击至页面显示约 419 ms，均为单次样本 | `site-cancel/browser-cancel.json`、`site-cancel/browser-cancel-events.json`、`site-cancel/{mid-batch,cancelled}.png` |
| C2 等待人工 | 网站分别在等待复核、审批时取消。旧窗口提交被拒绝。无最终文件 | `website3/cancel-{reviewer,approver}-snapshot.json` |
| C3 排队、C4 已签未发布 | 通过公开 API 占用执行名额，取消未派发的第 5 单。另在实际签署已写入、最终发布前取消，决定留存，未产生正式文件。未单独制造带规划任务的全部预留窗口 | `races3/cancel-batch-4-events.json`、`races3/cancel-signed-snapshot.json` |
| C5 回执未知 | 回环计费方暂扣回执，取消后跨两次重启。未知保持待核对，错误回执拒绝，有效原签名只记一次费用，原调用未重发。该场景使用 0.3.0 与相同的 Host 核对实现 | `unknown.log`、`unknown/reconciled.json` |
| C6 终态竞争 | 完成后取消保留原结果，先取消则无发布，重复取消只返回现状。逐单检查仅一个终态 | `website3/direct-events.json`、`races3.log`、`site-cancel.log` |
| PR3 历史与升级 | 0.2.7 待审批执行升级后保留步骤、输入和输出，审批后重新下载核对。0.2.8 建立旧工作簿，升级后新建修订，回退并再激活。仅排除由 SQLite 行号投影的 `creation_order`，比较其余记录字段。检查预览、缩放拖动、分值颜色、保留改值与留空。分析与反馈流程只验证入口和取消，未调用真实改进模型 | `upgrade3.log`、`legacy6.log`、`report-unit2.log` |

**批量结果**　0.3.1 的真实本机 OCR 通过公开 API 处理 150 张合成输入，150 行、1,050 个字段，独立读取 Excel 与样本真值逐行比较，差异 0 行。1,119 条事件，受理至首条进度 72 ms，受理至完成 594.870 秒。此时间不含上传，也没有分离每次 OCR、排队和持久化的开销。见 `volume/volume.xlsx`、`volume/volume-events.json`、`volume/differences.json`。

## 三包共同门禁与工作台

下表列出每个组合本轮拿到的证据。标注部分的格子仍有计划中的组合未跑。完整工作台继续使用项目操作权限，外部站点使用发布后的服务权限。短命令不会为每次编辑新建一个外部订单。

| 范围 | 软件开发 | 领域接入 | 打桩日报 |
|---|---|---|---|
| U1 独立运行 | 部分。无页面受理、启动 Feature、停止。缺真实设计产出 | 部分。无页面接单、启动和停止。缺真实分析师与 H1 | 两模式在无 Web 的 Host 完成，关站重启后可继续，过往业务分析未全覆盖 |
| U2 前端边界 | 工作台声明及桥接检查、外部底层调用拒绝通过 | 声明、接手待办与授权检查通过 | 新请求经服务，旧批次材料处理验证实际网络方法为已绑定操作。未覆盖每个历史按钮 |
| U3 两端一致性 | 部分。受理和接单配置通过，缺真实设计及工程交付物逐份比对 | 部分。隔离签署与下载通过，缺两端真实 H1 对照 | 同一请求交付摘要和取件通过，未做所有升级组合的双基线重放 |
| U4 双向接续 | 部分。网站补问、工作台收件和外部取消已验，真实返工未验 | 部分。工作台接手并确认、外部取消、状态恢复通过 | 双向复核和取消通过，审批及重启恢复通过。未枚举各历史客户端协议 |

- SW1 与 ON1 的受理部分通过。同一独立网站分别选择两个真实服务，创建与修改草稿，拒绝旧版本写入，发起、答复、核对配置，实际启动工作流再取消。独立 SDK 稿件另验通用工作流输出与签收。详见 `intake-site.log`、`workbench_services.py.log`、`workbench_service_receipt.py.log` 及[工作台证据](WORKBENCHES.md)。
- SW2、SW3、G2 的真实设计、实现、测试、故障返工和远端交付未执行。ON1–ON3、G3 的真实访谈、授权研发与正式签署未执行。跨包委托的隔离验证见 `delegation_smoke.py.log`、`on-nested-restart.log`。需求、验收、上线三次模拟签署及首单、复算、更正和关联修订见 `../workbenches/onboarding-web-service.json`，使用合成角色。
- 两包浏览器首轮 211 项中 208 项通过。三处工具列表与页签预期遗漏已有项，补齐后逐项复测均通过，保留精确列表检查。原始日志 `browser.log` 与 `../workbenches/browser-{permission,usage,tab-order}.log`。测试覆盖已选路径，无法证明全部交互零退化。

## 共用机制和退役

| 编号 | 覆盖及证据 |
|---|---|
| G1、G5 | 无前端的来件登记包执行短查询、版本控制、重复提交、补问及取消，停用阻止新单。另用强制交互的稿件包拒绝省略交互和显式免审。`website3.log`、`signatures.log` |
| G4、G6 | 跨用户、跨项目、错误版本、冒名、撤权、旧决定、文件越权、错误游标与订阅上限。64 路并发时第 65 路返回 429，查询和决定仍可用。原流撤权关闭，按 Last-Event-ID 重连后无重复决定。未做长时慢读压力。`stream.log`、`races3.log` |
| 会签 | [无 UI 稿件服务](../../../tests/entrypoints/service_signatures.py)要求两名独立审批人，单人换令牌无法重复投票。过期产生新待办，原投票不沿用，撤权身份被拒。新决定达到两票才交付原稿。`signatures/signed-events.json` |
| E1、E4 | 中立来件夹具覆盖纯 L0、确认、返工、跳过和恢复。电商样例、插件、专属运行依赖和发行入口移除。旧包在合成数据副本核对项目、执行和文件摘要。用户数据未卸载或改写。详见[退役清单](RETIREMENT.md) |
| E2 | 领域隔离、重装、沙箱和 HTTP 检查通过。浏览器跨上下文诊断在直连、HTTP/1.1、HTTP/2 通过。各结果标注 `formal_capacity=false`，不据此认证生产容量。`http2.log`、`capacity-{direct,h1,h2}/result.json` |
| E3 | 清单恰含三包，夹具不参与发布。正式源码快照经独立构建和拒绝反例校验。未执行远端 CI、正式签名或发布 |

## 平台回归

- `validation2.log` 核对 RPC 清单、分层和 Web 依赖、默认配置、类型检查、ESLint、Prettier、Clippy。SDK 和相关工具 57 项通过，报表 SDK 6 项通过，独立日报包单测 41 项通过。见 `sdk.log`、`reportsdk.log`、`report-unit2.log`。
- 材料修订 4 的 9 项检查、OCR Host 及 HTTP 合同通过。HTTP 测试允许构建输出的相对资源路径，仍要求有效的 JS 资源。见 `material-v4.log`、`ocr-host.log`、`http2.log`。

- Host 生命周期、事件断线与扇出、临时副本重置、数据集协议及本地模拟环境的运行准备 5 组通过，见 `host-checks.log`。补充权限、架构、文档、RPC、启动器、Python 与 JS 格式检查和 Clippy 通过，见 `wrap.log`。
- 领域接入回归保留首轮 `report-checks.log`、`on-checks.log`。隔离工作簿试装首轮等待在业务总览，SDK 试装浏览器已同时支持总览和直接入口。500 行复测通过，1,800 行的末行差异被定位到 E1802。撤回测试由按数组位置取决定改为精确选择需求签署，签名冻结与重复请求拒绝通过。见 `trial-web2.log`、`on-trial-large.log`、`withdraw-recheck.log`。
- 旧模板升级、更正、原项目范围、历史三笔订单下载与摘要，以及接入过程撤回、中断、发布重启与留验样本选择通过。见 `ex-report_template_upgrade.log`、`ex-upgrade_smoke.log`、`ex-onboarding_web-*.log`、`ex-release*.log`。
- 已签范围漂移及缺少派发权限两个升级反例通过，均在采用前阻断。见 `ex-upgrade_smoke-drift.log` 与 `ex-upgrade_smoke-permission-probe.log`。
- Rust 工作区首轮 1,217 项通过，2 项失败，52 项由测试配置忽略。修正服务协商负例中的声明，并为不合法服务绑定新增反例。出厂配置检查补入保留的历史审阅能力引用，仍逐项比对准确版本。原失败项和新增项均定向通过。无默认扩展的纯 L0 Host 另验通过。首轮退出码保留为 101，见 `rust.log`、`rust-protocol.log` 和 `rust-factory.log`。
- 最终复核见 `verified.json`。独立核对 18 条请求时间线，序号连续且各有一个终态。逐一检查取消单没有最终文件，直接交付与批准交付各有 14 个原始置信度，两份工作簿的摘要均匹配相应 JSON，第二稿与批准结果字节一致，150 行逐格复算匹配独立样本。

## 复核入口

在仓库根目录使用已安装依赖的 Python 3.12 环境、Chromium、本地 Docker 和可用的本机 OCR 引擎。独立日报仓库检出清单中的提交。以下命令供复核时选用，输出目录需为本次运行新建。首次构建、重跑与定向修复的历史输出分别保留。

```bash
export PATH="$PWD/.venv/bin:$PATH"
export DEVDESK_PYTHON="$PWD/.venv/bin/python"
export DEVDESK_REPORT_SOURCE="$PWD/../chec-integration-test"
export DEVDESK_E2E_PROFILE=release
export DOCKER_HOST="$(docker context inspect --format '{{.Endpoints.docker.Host}}')"
OUT="$(mktemp -d)"
export DEVDESK_RELEASE_OUT="$OUT/candidate"
./scripts/release/package.sh all
H="$PWD/target/release/devdesk-host"
R="$OUT/candidate/pile-driving-report-0.3.2.zip"
mkdir "$OUT/sdk"
tar xzf "$OUT/candidate/devdesk-domain-sdk-0.6.0.tar.gz" --strip-components=1 -C "$OUT/sdk"
export DEVDESK_SDK="$OUT/sdk"
python3 tests/fixtures/intake/build.py target/web/intake-service.zip
python3 tests/fixtures/intake/build.py target/web/intake-register.zip --ui
python3 tests/entrypoints/domain_services.py --host "$H" --report "$R" --out "$OUT/website"
python3 tests/entrypoints/service_handoff.py --host "$H" --web web/dist/core --report "$R" --out "$OUT/handoff"
python3 tests/entrypoints/service_ocr.py --host "$H" --report "$R" --out "$OUT/ocr"
python3 tests/entrypoints/service_races.py --host "$H" --report "$R" --size 150 --out "$OUT/batch"
python3 tests/entrypoints/service_stream.py --host "$H" --out "$OUT/streams"
python3 tests/entrypoints/service_signatures.py --host "$H" --out "$OUT/signatures"
python3 tests/entrypoints/service_intake_site.py --host "$H" --out "$OUT/intake" \
  --software "$OUT/candidate/software-development-0.6.67.zip" \
  --onboarding "$OUT/candidate/domain-onboarding-0.4.2.zip"
python3 tests/entrypoints/domain_release_set.py "$OUT/candidate"
npm --prefix web run test:e2e -- software-development/ kernel/domain-sandbox.spec.ts kernel/intake.spec.ts kernel/workbench-services.spec.ts kernel/domain-onboarding.spec.ts
cargo test --workspace --locked --no-fail-fast
cargo test --locked -p devdesk-host --no-default-features pure_l0_host
```

两套工作台另见[回归记录](WORKBENCHES.md)。来件事件与授权、双人会签、生产工作台服务、稿件签收和网站接单现已接入常规隔离检查，不依赖独立日报仓库。补充隔离流程采用 [领域接入检查脚本](../../../scripts/check/check-domain-onboarding.sh) 的分项入口，指定发行 Host。历史日报在独立仓库使用 `PILE_LOCAL_OCR=1 PILE_MANUAL_GATE=1 PILE_VERIFY_L1=1 DEVDESK_HOST="$H" python3 authoring/smoke.py`，分别传 `PILE_LEGACY` 和 `PILE_UPGRADE_FROM` 加 `PILE_UPGRADE_KEEP_WAITING=1`。两个旧版 ZIP 均为已有隔离样本。重放本轮本机制品清单时使用 `GITHUB_SHA=d8b7023344677cb9f89fa910c735a7c2a8df94e8 python3 scripts/release/domains.py verify review/domain-services/final/candidate`。新建候选使用其实际源码版本。
