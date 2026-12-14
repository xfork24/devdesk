# 领域接入实施记录

**2026-12-14，P1–P4 已完成分项联调，[P5 隔离技术验收已收尾，待人工验收](P5-EXECUTION.md)。** [实施计划](PLAN.md) · [正式验收定义](ACCEPTANCE.md) · [P5 执行方案](P5.md) · [使用与部署](../../plugins/domain-onboarding.md)

本轮在共享开发工作区并行实施。使用临时目录、专用 Host、一次性签名和合成工作簿。没有改动真实项目，没有代表用户签署真实业务决定，没有向外部仓库提交 PR 或上线业务包。下表只记录局部证据。本轮不安排正式全量验收。

| 工作项 | 已实现与初检依据 | 仍需覆盖 |
|---|---|---|
| P0 | 原 Host 已退役，`baseline/catalog.json` 和二进制摘要已归档。隔离仓库、样例、留验和不同业务日首单由 `scripts/dev/report_samples.py` 与本地测试目录提供 | 业务方真实材料和口径、正式运行账号、软件试点仓库和签署人 |
| P1a | 引用、分块续传、跨项目授权及撤回、客户端验收回执。Host 定向测试及 `tests/browser/kernel/materials.spec.ts` | 正式容量、清理与负载场景 |
| P1b | 工作流原子发件、项目入口、嵌套配额、接收方正式启动和回报核对。双领域不同项目含嵌套源实测，错摘要、受理和签收重放、接收方回执同步验证 | 双向故障注入、长时过期和取消时外部效果核对 |
| P1c | 原生追问支持材料，跨层携带问题版本和回答主体。强制签署禁止豁免、删除和跳过。测试签署各验证一次错误输出拒绝 | 动态换版、撤回、暂停及多层嵌套追问联调 |
| P1d | 模拟审核员验证确认被撤回和 Host 重启后不重复生效，实际软件团队验证返工后重新派发 | 通用审核在外部操作结果未知时的完整恢复 |
| P2a、P2b | SDK 材料读取、识别、计划校验、预览、渲染和独立复算。材料测试及样表初检，中文图片实测识别出“施工日报工程量30” | 实际模版、关键识别不确定项与业务反例 |
| P2c | Feature Request v2、声明与建单。隔离软件项目上传两份材料、修订、拒绝摘要篡改及伪造来源 | `feature-intake/combined.log` 和 `joint-dispatch-check.log` 补验三种入口与两件材料的实际派发，旧请求未全程再跑研发 |
| P2d | `build-report` 生成带实体、Standard、网页和运行计划的 ZIP。发行 SDK 独立构建与隔离安装试算、下载核对通过 | 业务变化后的增量再生成、非报表类动态生成 |
| P2e | Host 持久化发布意图、隔离试装、检查签名与影响范围、绑定原件。初次失败在目标配置缺少操作员授权与项目版本，修复后已复验 | 并发激活、崩溃后恢复和多项目迁移演练 |
| P2f | 软件包 0.6.61，Feature v20 四阶段、Task v17 两阶段、Standard v20。工程专项完成两个 Task、本机三次 PR 合入、回归、历史执行及升级检查 | 两种调度的同题工时与费用对照 |
| P3a | 独立接入包 0.1.0，接入主管与六个岗位。实际网页建项、材料、检查、启动规划、再次打开事项通过。配置和启动重放通过 | 已验证多轮澄清、图片和文本补件、纠正与重签。新增六类覆盖报告单独核对 |
| P3b | 完整软件包与嵌套发送包同 Host 测过拒绝、重新收件、冻结输入、手动模式启动及撤回。受理专项已完成实际多任务开发、软件确认、源码打包与签名回报 | 跨层补件与变更重签、原成果被拒及新委托启动见 `change-live/change-proof.json`，第二版止于重新接单 |
| P3c | 直接生成和委托成果走相同试装。签署和原件校验在 Host 实施，委托检查最新修订与回报 | 两种路径均完成试装。联合回传和恢复见[真实记录](LIVE-AGENTS.md) |
| P4a | 测试包在隔离 Host 签署、安装、激活和项目采用，重启后沿用原签署及项目，首单网页制表下载、独立复算后交接，回退首次激活并保留项目 | 已有双项目升级、回退、首单和后继日下载记录。真实试点属 P5 |
| P4b | 每个岗位具备 Skill 和 Workflow 改进声明。接入页接入岗位经验与改进管理，新项目启用反思，默认不自动采用 | 真实六岗完成采用、后继与回退。工程岗的拒绝与误触发见[逐岗记录](../../../tests/live/domain_onboarding/RSI.md) |
| P5 | [实测记录](P5-EXECUTION.md) | 按 J1、J2、J3 组织正式联合验证，不能用下方测试包结果抵扣 |

## 18:36 P5 复审与隔离环境清理

已补充 [P5 执行方案](P5.md)，尚未启动正式联验。需重点验证开发新增报表行为、同一事项换版后交接、主管自动获知回报和验收岗自行获取批次证据。保留七岗改进及实际计费的未决项，分项成绩不抵扣 P5。

- 退役前把主要回执、签署记录、样表、候选、三个已核对引用的 Git bundle 及执行记录归档至本机 `review/domain-onboarding-20261214/`。核验 `SHA256SUMS` 的 3,066 项及压缩包内 17,743 条记录。可在归档根目录执行 `shasum -a 256 -c SHA256SUMS`。归档只供本机复核，未保留完整可启动环境，未纳入 Git。
- 已移除隔离数据、工作树、临时浏览器和 SDK 目录、试验辅助文件、本轮 11 个测试可执行文件与 122 个 Rust 增量缓存目录。仅在已确认归属的试验挂载目录上解除 2,103 项删除保护。此为人工退役操作，平台自动回收仍须在 P5 复验。
- 清理后无 Docker 容器或卷。仅移除未被引用的 DSH v2 镜像 `8663014465b1`，保留实测 v3 镜像 `5e94e93a33ce`、其他 Harness 和本机 OCR 语言文件。保留归档后，工作卷可用空间相较归档前约增加 10.8 GiB。该数按两次文件系统读数计算，未将硬链接和镜像分层重复相加。

## 18:08 分项结束，停在 P5 之前

- **开发实施**按 P1a–P4b 的 15 个工作项计，15/15 均有实现。**分项初验**按 A00–A28 的 29 个编号计，29/29 已有可定位操作记录。以上两个 100% 均表示完成本轮实施或初验覆盖。早期百分数是当时的剩余工作量估计。没有按用例或正式通过率折算。**P5 最终全量验收为 0%**，按要求未启动。逐项限制见[分项覆盖](COVERAGE.md)。
- 两条建筑日报路径均用真实岗位走到网页制表取件、首单交接、主管完成和新业务日独立运行。委托路径的同一接入根关联两个研发任务、一次 Feature 合入、H2 补件和 H3 退回后重交。重启审计结果一致，详见[联合上线和归档](LIVE-AGENTS.md)。这是有技术介入的隔离联调，未验证生产连续无人值守。
- 实际 RSI 七岗已测，六岗完成采用及回退。工程岗仍有误触发，独立审核未通过或对照不确定，未采用。提案格式退回机制单独通过测试。部分运行缓存和旧工作树受文件系统 ACL 保护，已保留待办并限制重试。未计作清理成功。实际模型计量和定价仍不完整。
- 本轮隔离 Host 已停止，联合试验旧会话凭据探针最后复查为零。受托测试代码仅合入本地试验仓库，未上线生产项目。外部文件收发和跨 Host 执行仍后置。

## 进度口径

2026-12-14 15:46（新加坡时间）盘点。按剩余开发和查漏工作量估计 P1–P4 实现约 90%，分项核验与 Agent 联调约 55%，P5 统一全量验收尚未开始。前两项是估计值。A00–A28 中 26 项有部分证据，3 项当时缺少对应专项证据。26/29 只表示有记录，不能当作通过率。J1 已在隔离数据集完成，J2 和 J3 的其余要求单列在[分项覆盖](COVERAGE.md)。技术介入和未验证项计入后续工作。

16:17 更新。开发约 91%，分项验收与真实联调约 60%，P5 仍为 0%。补充 A08 三种调度与 A25 阶段验收后共 28 项有分项证据。A23 还缺少完整故障链，J2 在隔离仓库实际发生目标变化和合并冲突，J3 仍需核对修订与回退。比例是工作量估计，不能据此推断正式验收结论。

16:42 估计开发约 95%，分项验收与真实联调约 75%，P5 未启动。A23 补入[签署并发与换版](RELEASE-RACES.md)后，29 项均有分项记录，覆盖深度仍不同。六主题独立复核在 `coverage-live` 走到待签 H1 并完成复算后停止。开发岗的首次报告格式错误由软件主管按原工作请求补交，随后通过 Green。两条委托和最后一个岗位的方法试验还在执行。

16:45 领域接入专项脚本通过。第一次单独运行时，`target/web/software-development.zip` 仍为旧构建，交付审核时限断言失败。按 CI 顺序从当前源重建软件包后重跑 `bash scripts/check/check-domain-onboarding.sh`，包含大表、样本差异、签署撤回、下载中断、跨项目采用、恢复、权限不足和回退。见 `prelim-onboard-check2.log`。五个受影响 Rust 包的 Clippy 通过，测试环境恢复与 Git 专项 14 项通过，分别见 `clippy-onboarding3.log` 与 `probe-recovery-selected.log`。

17:46 联合第二版已在本机合入并签收。签收唤醒、扣除等待时长、无效果核对、受托包大小、材料拒绝的修复和补验见[联合记录](LIVE-AGENTS.md)。独立验收岗先退回证据，收到 11 个批次的网页实测回执后再出具 H2。签收和验收分别留证。

17:51 前端和 Host 复查。Web Core 早于改进配置源码，重建后旧测试仍在单一事项下找项目接单入口。现分别核对本事项的发件和软件项目的收件入口。连续两轮 4 项通过，调整夹具的浏览器临时目录后又通过 2 项，见 `section-ui3.log`、`section-ui4.log` 和 `section-type3.log`。实际模型未参与这两项浏览器测试。材料及 Python 文件检查见 `section-material.log`，接入包重新构建、安装和规划见 `intake-post-guard.log`。签收事件作为内部事件在 RPC 清单登记。独立发行与裁剪验证见[包准入](REPORT-ADMISSION.md)。

## 真实联调的隔离范围

分项证据与复测见 [真实 Agent 联调记录](LIVE-AGENTS.md) 和 [试装、升级、回退与交接](RELEASE-TRIAL.md)。

本轮使用独立 Host、测试签名、合成业务资料和本地 Git 目标。由用户授权测试人员逐件核对输出后通过正常门禁代办，仅限本次测试。需求方提供真实资料、正式业务签署和生产投产不在这项授权中。下表记录现场进度，不能把脚本存在或发件成功计作交接。

| 路线 | 现场定位 | 分步证据 |
|---|---|---|
| 正式接入包直接制表 | `intake-live`，根工作 `3d795f89-ba37-cd1e-ffbb-514698d7aeea` | Codex 主管派发分析师。三份工作簿触发两轮正式问题，随后补充 TXT 和图片。核对小计翻倍和去重反例。架构师及独立评审重算样例。发现引用转录和材料类型信息不完整，已增加精确引用解析和原始单元格类型。15:41 同根完成三次测试确认、发布、首单网页下载、交接及关闭。第二天两份各 500 行独立制表成功。详见 `intake-live/verified.json` |
| 正式接入包委托 | `joint-live/host`，根工作 `9c69c073-8646-5dc0-a1c6-f5cd543f87a8` | 同 Host 的受托软件项目已完成需求、设计和任务计划确认。既有施工日报源码无需更改计算口径，业务要求按文件类型在页面显示两个独立上传提示。首个任务合入后第二个任务遇到目标变化与冲突。经正式架构师评估，从实现恢复，原红测保留。后续合并、签收和三次确认完成。实装新建试点，首单 41/19，关闭后次日两表各 500 行、合计 4,500/4,000，重启复核见 `joint-live/host/verified.json` 与 `post-restart.json` |
| 软件受理专项 | `engineering-live` | 独立 SDK 发送方，真实软件团队。需求、设计、计划和最终合入均经核对，两个独立 Task 已完成红绿测试，三个本机 PR 合入，受托制品和回报已核对。旧 0.6.60 在途运行阻止升级，取消后升级，再次启动并核对旧计划和冻结输入 |
| 升级及恢复 | `upgrade-live` | 双项目试点，5 次网页收件核对，代次 2→3→4。非试点配置漂移使原 H3 失效。使用新旧精度、重启、回退和后继制表分别核对 |
| 主管流程改进 | `rsi-live/bounded/dispatch/verified.json` | 30 次对照中旧版 9/15、新版 15/15。独立评价后采用，后继任务命中新映射，正式回退后再次命中旧映射。单岗方法试验另计 |

历史回执现相对于被忽略的 `review/domain-onboarding-20261214/domain-onboarding/`。复跑命令仍使用新的 `target/domain-onboarding/`。摘要与回执可以在本机核对，私有数据集、凭据、签名私钥及模型原始响应不进入仓库。冷启动故障保留原轮次，核对未消费输入、工具历史和写权限撤销后才能建立后继会话。

## 可重复执行的分步检查

使用仓库 Python 虚拟环境并先安装锁定依赖。每个阶段使用对应命令即可。浏览器检查需要单独构建 Web Core，浏览器用例自行启动独立 Host，受管发布的测试 Worker 还需要本机 Docker。完整脚本参数以仓库版本为准。

```sh
source .venv/bin/activate
mkdir -p target/domain-onboarding
cargo build --locked -p devdesk-host
python plugins/domain-onboarding/build.py target/domain-onboarding/intake.zip
python -B tests/entrypoints/domain_onboarding.py --host target/debug/devdesk-host --archive target/domain-onboarding/intake.zip
python -B tests/entrypoints/delegation_smoke.py --host target/debug/devdesk-host --nested
python -B tests/entrypoints/report_materials.py
python -B tests/entrypoints/report_trial.py --host target/debug/devdesk-host
npm --prefix web run build:core
NODE_PATH="$PWD/web/node_modules" npm --prefix web run test:e2e -- kernel/domain-onboarding.spec.ts kernel/materials.spec.ts
python -B tests/entrypoints/release_smoke.py --host target/debug/devdesk-host --web web/dist/core
python -B plugins/software-development/build.py target/domain-onboarding/software-development.zip
python -B tests/entrypoints/software_intake.py --archive target/domain-onboarding/software-development.zip
```

## 初检的证据边界

- 双领域委托测试使用小型 SDK 测试包。嵌套源根 `f80b5528-8223-3c80-9438-9e1bcf9b2275`，目标根 `3c60bf04-6843-d5f5-ba4e-59a0299ef1dc`。在源根签收前验证禁止完成。
- 受管发布使用合成 Worker 返回三份审阅材料，均经真实 `workflow.step.confirm`，临时密钥仅信任于测试 Host。试装日 2026-12-14，首单日 2026-12-16。受测根 `0e1bf916-1bdb-09fc-59ad-9b9771647668`，发布 `2403f707f2094e49ed15effe779db2b4f57739520a277975f3a7c4b842956468`，浏览器取回文件并核对明细，独立复算两组汇总值为 41 和 19。确认上线后关闭 Host，再启动并核对同一任务的三份签署、项目和激活代次。交接后测试错误回退摘要被拒、原版本回退及决定重放。临时 Host 与凭证随测试退出释放。
- 存储复用项目已有版本化扩展记录和工件库。本次未新增表，未重置旧库。兼容性、数据保留和备份还原须在正式试点前复查。
- 外部收发、跨 Host 委托按已商定的范围后置。SDK 来源、接入团队发起的委托、单独的多层追问各有自己的工作编号。核对时须分别追踪。
## 发行物复建

15:58 在临时源目录独立安装 Web 依赖，使用最新构建的 Host 导出能力并构建三个发行物。解压 SDK 后在隔离目录再次构建领域接入包，逐字节比对通过。入口、完整性检查和跨域委托接收专项通过，见 `compare-bundles.log`。输出目录 `target/domain-onboarding/release-ready/` 仅为开发制品，早期真实项目仍按建项时的冻结包执行，禁止用新版本号回填旧实验。

16:09 独立构建比对通过，见 `target/domain-onboarding/compare-final.log`。本次 `target/domain-onboarding/release-candidate/` 的 SDK、接入包、软件工程包依次为 `39b102cc21109382766ec173d713785edd1668ad9cc2bce58d246bdf145e39a3`、`738401cfc7cfd81b7a8145b575576f052f9ea2d9ad95cc07e7fb384c50920c9b`、`2b75442529267b1008a94d21450125f6826efa1b858f31e7a6eb3e1241f585c7`。各次运行仍以现场冻结版本为准。

## 首轮发行物和检查

本地 `target/domain-onboarding/packages/` 目录保存本轮开发制品和各自的 SHA-256。这里的三个 ZIP 未使用生产签名，日常工作簿来自示例计划。清理 target 后可根据上文和部署文档重新构建。

| 制品 | SHA-256 |
|---|---|
| `domain-onboarding-0.1.0.zip` | `0b3eb18352138c9e2531371cf9a141c77070410aff1c593603146013387cc9c3` |
| `software-development-0.6.61.zip` | `e8428279ded3a11efc653efd7272ae37b82edf652f4fde118d280ee00824b71c` |
| `construction-daily-1.0.0.zip` | `97cf788c21f884815aecb3130f3cc45a4e149a34db2074bc4475608c21e4dd5f` |
| `devdesk-domain-sdk-0.6.0.tar.gz` | `1bd97e8af5ae3041e8b16f83bae3a2a4d739d807aea7e79708d76c23ae1d18c5` |

- SDK 单独解压后以接入包目录独立构建，ZIP 与仓库版本逐字节相同。7 岗、5 种 Harness、三项不可覆盖的人工决定及非空验收证据已检查。最终测试启动的全自动规划预留编号为 `d28a9cf6-97c0-3e52-d64c-33debaf32e36`。只验证规划入口，未使用真实模型。
- 受管制表包用公开样本通过独立 Host 制表，`target/domain-onboarding/施工日报-2026-12-14.xlsx` 回读与预期逐格一致。两表先按项目和工区分别求和，工程量 30，工时 12，工效 2.5。测试样例未确认任何实际项目的业务口径。
- 发现并修复了 SDK 独立打包时目录顺序造成摘要差异、首次提交时读取未接纳的工作流、冻结原始执行配置后重复提交冲突、Harness 网络许可与新岗位不匹配等问题。旧版 Web Core 缺少 MaterialDownload 导出，已重新构建并复跑强制 iframe 接入页。首轮固定流程验证覆盖了日期错误、补正、重提、刷新和取件。
- 中文 OCR 在临时目录使用 `TESSDATA_PREFIX=$PWD/target/domain-onboarding/tessdata`，本机系统 Tesseract 原有 eng，临时目录补充 chi_sim。语言文件随测试目录管理，未改系统安装。跨环境须自行配置运行依赖。
- 通过了 Host 默认与无默认扩展构建检查、核心与 Host 定向 Clippy、强制决定保护、工作流委托、工程阶段与材料专项测试、架构及 Web 边界、出厂目录、RPC 清单、JSON Schema 和文档检查。工作区未运行最终全量验收。
