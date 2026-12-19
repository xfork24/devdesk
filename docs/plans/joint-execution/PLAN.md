# 三计划联合执行清单

2026-12-19 起草 · 状态：**待执行** · 分支 `restore/cleanup-regressions`（就在当前目录改，不开 worktree）

覆盖三个计划：[遗留工作](../architecture-gap-remaining/PLAN.md)（全部条目）、[验收](../architecture-gap-acceptance/PLAN.md)、[领域接入统一主流程](../domain-onboarding-orchestration/PLAN.md)（剩余代码加打桩日报端到端验收）。本文只放清单和规则；每项做完后的记录写回该项所属计划的目录（见第 1.4 节）。

## 1. 规则

### 1.1 做法

1. 按清单顺序**一项一项做**。每项：先写失败的测试，再实现，再过快速门，最后单独提交（`<type>: <description>`）。
2. 每个阶段结束是一个**检查点**：写执行记录、提交、汇报，然后清空上下文，下一阶段从本文和执行记录重新开始。
3. 所有改动都在当前目录的 `restore/cleanup-regressions` 上做。并行只能交给子 Agent，而且同时进行的几项不能改同一个文件；cargo 共用一个 `target/`，构建会互相排队，所以并行只省编辑时间，不省构建时间。表里“并行组”一列相同的条目才可以同时做。
4. E2E 运行期间不做大构建，也不合入与 E2E 无关的改动。
5. 不推送、不删远端分支，除非你明确要求。

### 1.2 验收门（按你的选择：中门加后台全量）

| 门 | 何时 | 命令 |
|---|---|---|
| 快速门 | 每次提交前 | `scripts/check/check-gap.sh --fast`（P0-1 固化），加上该项自己的定向测试 |
| 中门 | 每个代码阶段结束 | `scripts/check/check-gap.sh --mid` |
| 全量门 | P5 后台跑一次，不阻塞 E2E | `scripts/check/check-gap.sh --full` |
| 实机门 | P5 | A4 的 5 个脚本；本机做不了的（Linux bubblewrap）写明未验 |

### 1.3 E2E 规则（来自上一轮复盘与你的要求）

- 业务需求、代答口径、预期值以上一轮记录为准：[E2E 计划](../domain-onboarding-orchestration/E2E-PILE-DRIVING-PLAN.md) 第 4、5、8 节和 [报告](../domain-onboarding-orchestration/E2E-PILE-DRIVING-REPORT.md) 第 4 节。输入图 `e2e-run/inputs/pile-record-SB07-19.png`。
- 数据目录用**全新的 `./data-e2e`**，端口 4318；签名私钥沿用 `~/.devdesk-e2e/publisher.ed25519.pem`。
- 模型：所有岗位 GLM 5.3 Flash；Harness 用 **Pi**（上一轮跑得最多；ZCode、OpenCode 都出过最终消息尾部丢失）。
- 每轮开跑前预检必须全过。同一个失败点出现第二次，就停下来汇报，不再重跑。每个修复都要先有秒级复现的测试，证明修好了才能重启 Host。
- **从里程碑继续**：完成某个里程碑（见 P4-6）之后再失败，就从这个里程碑继续，不回到前面返工；只有确实必要时才返工，并写明原因。
- 问题分四类，分别处理：平台缺陷（改 Rust，加测试）；包定义（新增工作流、Standard、Spec 修订）；Agent 行为（新增 skill、能力、Agent 修订）；外部环境（仓库、镜像、配额、本机资源，修预检）。

### 1.4 记录写到哪里

| 内容 | 位置 |
|---|---|
| P0–P3 各项结果 | `docs/plans/architecture-gap-remaining/EXECUTION.md`（新建）；`docs/architecture-gap-progress.md` 只留一行指针 |
| P4 结果 | `docs/plans/domain-onboarding-orchestration/EXECUTION.md` 新增一节 |
| P5 结果 | `docs/plans/architecture-gap-acceptance/EXECUTION.md`（新建），格式按验收计划第 6 节：跑了哪道门、结果、没跑什么 |
| P6–P7 结果 | `docs/plans/domain-onboarding-orchestration/E2E-PILE-DRIVING-REPORT.md` 新增“第 2 次验收”一节 |
| 本清单的状态列 | 本文 |

计划目录只放 Markdown（`docs/plans/README.md` 的规定）。脚本、JSON 和日志放到 `tests/e2e/pile_driving/` 或被 git 忽略的 `target/e2e/`。

## 2. 清单

状态：`待做` / `进行中` / `完成` / `跳过（原因）`。

### P0 准备

| # | 内容 | 验收 | 并行组 | 状态 |
|---|---|---|---|---|
| P0-1 | 固化 `scripts/check/check-gap.sh --fast/--mid/--full`，命令按验收计划第 1–3 节；实测并回填快速门、中门的耗时 | 三个参数都能跑；耗时写进验收计划 | — | 完成 |
| P0-2 | A1：判断 `service_lifecycle_reducer.mjs` 里起点就失败的那条用例（期望 `cancel_call`，实际 `file`）是测试过期还是产品回归，按结论修 | `node --test tests/entrypoints/service_lifecycle_reducer.mjs` 全绿 | a | 完成 |
| P0-3 | A2：把 W1-10 余项的结论写进文档（`repository_effect_` 前缀、`git-operations` 目录、`project_migration` 的 `repository` 目录：不改，因为要做数据迁移） | 文档 | a | 完成 |
| P0-4 | 把 `domain-onboarding-orchestration/e2e-run/` 里的脚本、JSON、日志挪到 `tests/e2e/pile_driving/`（脚本、输入图）和 `target/e2e/`（日志）；计划目录只留 `README.md` 和 `state-snapshot.md` 的 Markdown 内容；修正报告里的链接 | `check-docs.py` 不新增失效链接 | a | 完成 |
| P0-5 | 新建三个执行记录文件（见 1.4），`architecture-gap-progress.md` 改成指针 | — | a | 完成 |

检查点 0：快速门全绿，提交，汇报。

### P1 W3 外部平台契约

| # | 内容 | 验收 | 并行组 | 状态 |
|---|---|---|---|---|
| P1-1 | A3：计划预览里列出受影响的在途票据（只读） | core 单测 | b | 完成 |
| P1-2 | A5：会签的 Rust 测试补回：多个本地 `Access` 完成会签、同一主体重复签被拒、旧票迟到答复被拒 | `cargo test -p devdesk-host --locked composition_tests` | c | 完成 |
| P1-3 | B2：`/service/feed`：全局游标、`wait=` 长轮询、范围隔离；同步改 `service-api.schema.json` | host 单测：游标单调、超时空返回、跨范围看不到 | c | 完成 |
| P1-4 | B3：token 轮换（重叠窗口、`last_used_at`）和 bearer 认证失败限流 | host 单测：重叠期新旧都可用、过期后旧令牌被拒、连续失败被限流 | c 之后 | 完成 |
| P1-5 | B6 余项：`tests/fixtures/domain-services/site/app.js` 的签署界面改成跳转到 Host 深链，不再直接调 `respond` | Node 夹具测试；P5 实机脚本覆盖 | b | 完成 |
| P1-6 | B4a：从 `service-api.schema.json` 生成 `@devdesk/service-client` 的类型 | 生成物可通过 `tsc` | d | 完成 |
| P1-7 | B4b：客户端（重试、分块续传、SSE 续传），放进 SDK 拷贝清单 | 单测用假服务器；P5 用真实 Host 做集成 | d | 完成 |
| P1-8 | B5a：出站 HTTP 客户端依赖对比：体积、是否复用 `rustls`、能否按目标地址做 SSRF 过滤、`check-dependencies.py` 的结果。写进执行记录，我按这几条选一个，你在检查点 1 可以否决 | 文档；依赖审计通过 | — | 完成 |
| P1-9 | B5b：Webhook outbox（Intent-First：先落意图，在事务外投递，再对账回执）、签名、重试退避、SSRF 规则（拒绝私网、回环、链路本地地址，DNS 解析后再校验） | host 单测：SSRF 各类地址被拒、重试有上限、重启后续投、同一事件只投一次 | — | 完成 |
| P1-10 | B7：IdP 签名断言（方案 B），作为 `host_session` 之外另一种 `assurance` | host 单测：验签、过期、受众不符、重放 | — | 完成 |

检查点 1：中门，提交，汇报（包括 B5 选了哪个依赖）。

### P2 W4 经验与 RSI

| # | 内容 | 验收 | 并行组 | 状态 |
|---|---|---|---|---|
| P2-1 | C4：放宽单步评审者合同（`evaluation.rs:59-69`） | improvement 单测 | e | 完成 |
| P2-2 | C5：`ImprovementOutputCheck.op`（`equals/present/schema_valid/step_completes_without`） | improvement 单测 | e | 完成 |
| P2-3 | C1a：先提交 `ImprovementRequestData` 的黄金 JSON 往返测试（不改行为） | 测试通过，单独提交 | — | 完成 |
| P2-4 | C1b：类型化 `ImprovementRequestData`（大约 373 处字符串键访问） | 黄金测试不变；core 全部单测 | — | 完成 |
| P2-5 | C2：拆分 `verify_candidate` / `adopt`（`AssetVerifier` trait） | improvement 单测 | — | 完成 |
| P2-6 | C3：`AdoptionMode` 闸门（auto/human/canary），所有资产都支持 `require_human_decision`，Web 上能看到 | 单测；`check-style.sh` | — | 完成 |
| P2-7 | C9：删掉 5 值的 `Observation`，词汇移到包目录；同步交付类型 schema | `check-defaults.sh`；schema 测试 | — | 完成 |
| P2-8 | C6：`agent_lesson` / `lesson_use` / `lesson_outcome` 存储和 FTS5 投影，项目基线升到 v66 | 有“旧库被拒绝”的测试；存储单测 | — | 完成（用治理记录加两个索引，不建 FTS5 表，见执行记录） |
| P2-9 | C7：lesson 注入，并修撤销检查（`conversation_start.rs:1231`） | 有“lesson 排序漂移不会触发 `experience_revoked`”的测试 | — | 完成（注入与撤销检查已改；无整条派发的集成测试，见执行记录） |
| P2-10 | C8：lesson 提炼器授权、`LessonsRecorded`、反馈观察器 | 单测 | — | 部分：提炼门、LessonsRecorded 转移、结果判定与自动停用已做；策略触发与驱动器未接 |
| P2-11 | C10：灰度加自动回滚（以协调者身份回滚） | 单测：指标越界时自动回滚，回滚有审计 | — | 部分：自动回滚已接，未经真实 Host 验证 |
| P2-12 | C11：自动策略合成与用例生成 | 单测 | — | 未做（需要真实运行与入口接线） |
| P2-13 | C12：元策略规则和递归深度 | 单测：超过深度被拒 | — | 部分：规则与自环检查已做，其余规则未接入准入 |
| P2-14 | C13：proptest 和三个环路的端到端测试 | 测试通过 | — | 部分：状态表全域测试已做；未引入 proptest，三环路端到端未做 |

检查点 2：中门，提交，汇报。

### P3 W1 / W2 余项

| # | 内容 | 验收 | 并行组 | 状态 |
|---|---|---|---|---|
| P3-1 | D9：探索额度的项目级覆盖实体；把 `acceptance_remodel` 和 `definition_review` 的额度拆开 | host `gates` 测试；`check-defaults.sh` | f | 部分：两条返工额度（`definition_review`、`acceptance_remodel`）在 onboarding-v5 里早已分开；探索额度仍是 `worker.mjs` 里的常量，项目覆盖实体未做 |
| P3-2 | D12：两条专项用例放在 `crates/adapters/tests/`：同一扩展的 `/1` 和 `/2` 同时注册，两个包各自解析到需要的版本；不改 core 和 host，进程外示例 L1 `doc.summarize/1` 经领域包声明后，被工作流调用成功（用注入的 Harness） | 两条测试通过 | f | 未做（E2E 优先，推迟） |
| P3-3 | 5.1 夹具：在 `crates/host` 里用“两个项目的 Workspace + 真实领域包 + 注入 Harness”（`Workspace::open_with_adapters`、`packages.activate_for_test`，参考 `tests/support/peers.rs`） | 夹具能跑通一条委托往返 | — | 未做（推迟） |
| P3-4 | D6：`matter` / `model-review` v2 / `reviseModel` | 用夹具写的测试 | — | 未做（依赖 P3-3） |
| P3-5 | D7：`amend`；先验证 `SetInputs` 的计划变更能走通“预览→暂停→应用” | 用夹具写的测试 | — | 未做（依赖 P3-3） |
| P3-6 | D8：控制器来源的结构化答复、`request_material` 路径、Web 答复界面 | 夹具测试；`check-style.sh` | — | 未做（依赖 P3-3） |
| P3-7 | 整链场景（原计划 4.4 的 7 步）用夹具写成一条回归 | 测试通过；进中门 | — | 未做（依赖 P3-3） |
| P3-8 | D4：外部扩展的回执校验器、乐观并发读集、工作区挂载 | extension_spi / external_tool_workflow 测试 | g | 未做（按原计划：只有外部扩展要做有副作用工具时才需要） |
| P3-9 | D5 代码部分：OCR 和报表组迁出 SDK 路径（真实打包和带密钥启动放到 P5） | material 测试 | g | 未做（推迟） |
| P3-10 | D1：W1-4 算法迁移（目标刷新、候选测试证据等移入 engineering crate） | `check-architecture.sh`；宽 ratchet 下降 | — | 未做（原计划结论：不做，除非引入第二个 L1 扩展） |
| P3-11 | D10：随 D1 把宽口径 ratchet 降下来，同时收紧 `engineering-wide-ratchet.json` | ratchet 只降不升 | — | 未做（随 D1） |
| P3-12 | D2：拆分 `EngineExtension`（52 个钩子）和 `PlatformExtension`（27 个钩子） | 编译通过；extension 测试 | — | 未做（原计划结论：推迟，无调用方受益） |
| P3-13 | D3：`Workspace.connection` 不透明化（会动到项目实体、落盘数据和 Web） | 全部 host 测试；`check-style.sh`；旧数据按规则拒绝 | — | 未做（原计划结论：推迟，风险最高） |
| P3-14 | D11：原方案（`linkme`）在 `forbid(unsafe_code)` 下做不了。改为评估 build 脚本按 Cargo feature 生成注册表（不需要 unsafe）；可行就实现，不可行就写明原因 | `--no-default-features` 构建；架构检查 | — | 未做（`linkme` 在 `forbid(unsafe_code)` 下不可行，build 脚本方案未评估） |
| P3-15 | D13：组织/租户隔离、多进程多机。体量远超本计划，只出设计稿（`docs/design/organization-boundaries.md` 的落地方案），不实现 | 设计稿 | — | 未做（范围外，仅记录） |

检查点 3：中门，提交，汇报。

### P4 领域接入剩余代码

| # | 内容 | 验收 | 并行组 | 状态 |
|---|---|---|---|---|
| P4-1 | 开工前预检脚本 `tests/e2e/pile_driving/preflight.py`，逐项检查并列出缺什么：Host 二进制比最后一次源码改动新；两个包的版本和摘要；软件项目已配置回归，基线测试在远端 `main`；记录的主干头等于远端主干头；发布策略已写入；7 个服务依赖绑定已启用；岗位 Agent 绑定是最新修订；签名公钥受信；磁盘余量；GLM 额度 | 故意缺一项时能报出来 | h | 完成（`preflight.py`，缺项时逐条 FAIL，已用缺 Host 二进制和包验证） |
| P4-2 | 重新委托的集成测试（用 P3-3 的夹具）：软件侧停止 → 同一 `request_key` 修订加一 → 新票取代旧票，请求内容不变 | 测试通过 | — | 未做（依赖 P3-3 夹具） |
| P4-3 | 开 PR 重试时 lease 判断里“同父提交”的比较：用真实的临时 git 远端做夹具测试 | 测试通过 | h | 未做 |
| P4-4 | 卡在“取消中”的收口：给运营一个“核对后收口”入口（先核对受托侧根流程，再收口），调度器对这类请求不再空转 | host 单测 | h | 未做 |
| P4-5 | 重装软件开发包后，依赖绑定失效要给出提示，并有一键重绑入口；Host 重启后控制器自动核对，能确定的直接恢复，不需要先接管再恢复 | host 单测 | — | 未做 |
| P4-6 | **里程碑续跑（设计）**：定义接入侧里程碑 M1 H1 与研发授权已签、M2 委托交付已签收、M3 试装通过与 H2、M4 H3 与激活、M5 首单交接；软件侧 S1 计划批准、S2 合入、S3 受管 ZIP、S4 回报。写清楚每个里程碑保留哪些产物、凭什么校验，以及与“旧批准不得转成新版授权”“不得跨构建挪用签署”这两条怎么兼容 | 设计写进 PLAN.md；检查点 4 交你确认 | — | 设计已写（见本文末），待你确认 |
| P4-7 | 里程碑续跑（同一个根）：失败发生在某个里程碑之后，只重开它下游的步骤；已签收的步骤在“必要时”允许返工，但必须写明原因，同时让下游的签收和签署失效；有返工策略时，`confirmation_blocked` 也允许按策略直接返工；自动修订可以在 Standard 上限内提高已授权节点的预算，扩大权限仍要人批准 | domain/core/host 单测，每条规则一条 | — | 未做（见设计的实现范围说明） |
| P4-8 | 里程碑续跑（跨根）：原根确实恢复不了时（例如 skill 修订要新根才能生效），新根可以引用原根已达成的里程碑产物，校验摘要后跳过已完成的阶段 | 夹具测试：从 M2 续接后不再发新委托 | — | 未做 |
| P4-9 | 软件侧续跑：重新委托时，如果上一修订已经合入，就识别出已合入的提交，跳到构建和回报，不重做开发 | 夹具测试 | — | 未做 |
| P4-10 | 岗位复审：分析师、架构师、复核、测试、开发、产品验收的 skill/spec 各出新修订；领域包 SDK 编写 skill 绑定到开发者能力；软件调度 Agent 不得把平台运营动作（如主干同步）编进计划 | `check-defaults.sh`；`configuration_usage.py`；两个包可构建 | — | 未做：沿用现有岗位修订（上轮验收已迭代到 coordinator v12 等），按新轮次表现再改 |
| P4-11 | 评审门禁：核对 `obligations.rs` 在评审给出 `approve:false` 时会拦住流程并进入返工；多个评审步骤交付类型相同时不能因为歧义被跳过 | domain 单测 | h | 已有测试覆盖 `approve:false` 触发返工；歧义情形未单独补测 |
| P4-12 | 两个包升版本、重建，记录摘要 | 构建通过 | — | 随 P5-3 重建，不升版本（没有改包内容） |

检查点 4：中门，提交，汇报（P4-6 的设计要你确认）。

### P5 架构缺口验收

| # | 内容 | 验收 | 状态 |
|---|---|---|---|
| P5-1 | 中门（全部代码阶段完成后） | 全绿 | 完成 |
| P5-2 | 全量门放后台，`DEVDESK_TEST_PYTHON_RUNTIME` 指向 Python 运行时目录；结果出来后回填 | 所有 `test result` 行都是 0 failed；负载敏感用例单独记录 | 完成（1513 通过，1 个旧模拟失败已修） |
| P5-3 | 构建 Host、Web Core、SDK 和两个包（之后 P6 也用这一次构建） | 记录提交号和摘要 | 完成 |
| P5-4 | A4：在真实 Host 上跑 `domain_services.py`、`service_composition.py`、`service_handoff.py`、`service_signatures.py`、`service_races.py`，修掉暴露的问题（`organizations` 分支、重启后沿用会话） | 5 个脚本通过 | 完成（6 个脚本通过，含新增 service_platform.py） |
| P5-5 | B4 客户端、B5 webhook 用真实 Host 做集成 | 通过 | 部分（B5 登记规则、B3、feed 实机通过；B4 重试/续传未验） |
| P5-6 | D5 实机部分：带编译密钥的 `package.sh host` 和 Host 启动后跑一次 `material.process`。需要 `DEVDESK_BUILTIN_EXTENSION_KEY_FILE`，由你提供；没有就写明未验 | 通过，或写明未验 | 未验（缺编译密钥） |
| P5-7 | 按验收计划第 5 节逐条填结论；Linux bubblewrap 写明未验 | `architecture-gap-acceptance/EXECUTION.md` | 完成 |

检查点 5：汇报验收结论，冻结基线（记录提交号）。

### P6 打桩日报端到端验收

| # | 内容 | 里程碑 | 状态 |
|---|---|---|---|
| P6-1 | 新建 `./data-e2e`，Host 跑在 4318；写入 `evidence/github-publication-policy.json` 里的发布策略；Host 信任 `~/.devdesk-e2e/publisher.ed25519.pub` | — | 待做 |
| P6-2 | 装包、启用；建「CHEC集成」「chec-integration」两个项目；岗位绑定全部换成 Pi + GLM 5.3 Flash 的最新修订；软件项目的回归配置（`node_test`，`tests/service.test.mjs`，超时 120 秒）；7 个服务依赖绑定；发布委托入口 | — | 待做 |
| P6-3 | 远端 `xfork24/chec-integration`：核对主干头和基线测试，以人的身份执行 `repository.refresh`。列出历次留下的候选分支；删不删由你决定 | — | 待做 |
| P6-4 | 跑预检，必须全过 | — | 待做 |
| P6-5 | 提交申请（文字加 PNG），记录请求号和根编号 | — | 待做 |
| P6-6 | 访谈、建模、独立复核，按代答口径答复，签 H1 和研发授权 | M1 | 待做 |
| P6-7 | 委托 → 软件侧 Feature：计划 → Task → 代码与独立测试 → 评审 → 回归 → 合入 → 受管 ZIP → 回报 | S1–S4 | 待做 |
| P6-8 | `verify_delivery` 签收 | M2 | 待做 |
| P6-9 | 隔离试装，用附件图逐格对比，签 H2 | M3 | 待做 |
| P6-10 | 签 H3，热上线，确认激活版本 | M4 | 待做 |
| P6-11 | 首单：在试点项目用附件图办理，下载 Excel，独立回读，与预期行逐格一致 | M5 | 待做 |
| P6-12 | 核对完成判定：接入侧一个根、受托侧一个 Feature；回报能追到合入提交和受管 ZIP；没有人工代调度、没有手改状态 | — | 待做 |

出错时：先按 1.3 归类，修复并证明；然后从最近完成的里程碑继续，只有恢复不了才从头。每次续跑或重开都记在报告里：现象、根因、改动、验证命令、从哪个里程碑继续。

### P7 收尾

| # | 内容 | 状态 |
|---|---|---|
| P7-1 | 用同一业务从头再跑一遍，确认修复是稳定的 | 待做 |
| P7-2 | 写完 E2E 报告“第 2 次验收”一节；更新三个计划和 `docs/plans/README.md` 里的状态 | 待做 |
| P7-3 | 清理远端候选分支（要你确认）；推送（要你要求） | 待做 |

## 3. 需要你决定或提供的

| 何时 | 事项 |
|---|---|
| 检查点 1 | B5 的依赖选择，可以否决 |
| 检查点 4 | P4-6 里程碑续跑的设计，尤其是跨根引用已签产物的边界 |
| P5-6 | 内置扩展的编译密钥（没有就写明未验） |
| P6-3、P7-3 | 删远端分支、推送 |

## 附：P4-6 里程碑续跑设计（待检查点 4 确认）

**原则**：续跑只复用“已签收、可校验”的产物；任何签署（H1/H2/H3、研发授权）都绑定它签的那一版内容，内容变了签署就失效，不能转给新版。

| 里程碑 | 达成标志（系统事实） | 保留的产物 | 校验方式 | 失效条件 |
|---|---|---|---|---|
| M1 接入侧 H1 + 研发授权 | H1 签署记录；`service` 请求处于已授权，授权摘要等于当前领域定义摘要 | 领域定义（`model` 实体修订）、复核报告、H1 签署 | 签署摘要 = 定义摘要 | 定义修订变化（`proof` 不同）：reducer 先 `cancel_call` 停掉按旧定义发出的委托，再要求重新授权（P0-2 已实现） |
| M2 委托交付已签收 | 接入侧 `verify_delivery` 通过，持有软件侧回报的受管 ZIP 摘要 | 受管 ZIP、合入提交、回报 | ZIP 摘要、合入提交在远端可达 | 交付复核判定不合格，或定义改变 |
| M3 试装通过 + H2 | 隔离试装回执 + H2 签署 | 试装回执、逐格比对结果 | H2 签署绑定 ZIP 摘要 | ZIP 摘要变化 |
| M4 H3 + 激活 | 激活版本记录等于 M3 的 ZIP 摘要 | 激活记录 | 激活版本摘要 | 重新交付 |
| M5 首单交接 | 首单交接回执 | Excel 与回读报告 | 回读逐格一致 | — |
| S1 软件侧计划批准 | 请求的冻结计划修订 | 计划 | 计划摘要 | 请求内容变化 |
| S2 合入 | 远端 `main` 含合入提交 | 合入提交 | 提交可达 | 远端回退 |
| S3 受管 ZIP | 受管 ZIP 记录 | ZIP | 摘要 | S2 变化 |
| S4 回报 | 回报事件 | 回报 | 摘要 | S3 变化 |

**续跑方式（按代价递增）**：
1. **同一根流程内重开下游**：沿用平台已有的 `workflow.step.rework`（只重开该步骤及下游）；已签收的步骤“必要时”允许返工，必须写明原因，同时使其下游的签收与签署失效（P4-7）。
2. **受托侧停止后重新委托**：已实现（同 `request_key` 修订加一，请求内容不变，新票取代旧票）；若上一修订已合入，软件侧识别合入提交并直接到构建和回报（P4-9）。
3. **跨根**：原根恢复不了（如 skill 修订要新根才生效）时，新根引用原根已达成里程碑的产物，校验摘要后跳过已完成阶段（P4-8）。

**与两条规则的兼容**：“旧批准不得转成新版授权”——续跑只复用产物，不复用签署，除非签署摘要与要复用的内容一致；“不得跨构建挪用签署”——ZIP 摘要变化就让 M3/M4 的签署失效。

**本次实现范围（诚实标注）**：当前只落实 1 的“恢复自动核对”（P4-5）和既有的 2；P4-7 的“签收后返工与下游失效”、P4-8 跨根引用、P4-9 软件侧识别合入属于较大的平台改动，E2E 前不实现；E2E 中遇到时按“最近里程碑 + 既有恢复手段（takeover/resume、retry、重新委托）”续跑，仍不行才重开，并在报告里记录。
