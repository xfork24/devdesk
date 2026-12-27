# Agent RSI 增强实施与验收记录

2026-12-14 · 从 `4988a90d91155a86b30187d998bd3e5d98afd1f1` 开始实施。[批准计划](PLAN.md)和[验收方案](ACCEPTANCE.md)保留完整退出条件。本记录按实际证据更新。**未通过 P7 全量验收。**

2026-12-27 补充了[三类 RSI 隔离实测](../workflow-scheduling-wait/ACCEPTANCE-2026-12-27.md)。周期反思分别完成首次学习和已有项目技能热升级。升级后 Host 进程保持不变，新任务未重述规则即可按新版处理。跨项目经验传播及 P7 其余条件仍按原方案验收。

## 已落地的路径

| 范围 | 本次实现 | 仍有限制 |
|---|---|---|
| P1 源定义与 SDK | [Agent RSI](../../../crates/domain/src/configuration/agent_rsi.rs) 支持省略、继承、同岗自定义和关闭。自定义默认沿用目标组合，显式委托才能切换。校验确切引用、同岗、专用能力与可见性。旧空定义不重写，未授权旧项目不外发 | 新旧 Host、还原旧库和签名包实装矩阵仍需验证 |
| P2 运行与 P3 个人方法 | [内核模板](../../../crates/core/src/workflow/improvement/personal.rs) 按项目生成不可变提案、独立评审和反馈任务。操作员可从项目绑定建立首条 `@new` 方法。使用目标有效 Model、Harness 和岗位，原始业务配置保持冻结。独立样例、用量、独立评审通过后按授权自动采用或等待操作员签署确切预演。后续工作提供实际使用凭证，支持按前一版本回退 | 仍需有可评价的业务步骤、输出端口、样例和独立评审人。仅参与自由讨论或仅任调度器的 Agent 还缺无业务步骤的个人验收、实际使用闭环 |
| P4 资产入口 | [策略匹配](../../../crates/core/src/workflow/improvement/matching.rs) 复用原有失败、讨论与专用改进策略。可显式从聊天向工作流或平台移交，接收方须授权。交付和发布仍有各自的授权与回执 | 本轮没有对真实外部代码库提交工程任务或发布平台版本。已有试点不计入本次真实通过数 |
| P5a 经验 | [来源分类](../../../crates/core/src/workflow/improvement/experience.rs) 支持人复核、撤回和单份经验反思时提议观察。新项目默认提供并接收。跨项目以同一全局 Agent 的沿革为准，显式私有实例和复制实例保持隔离。每轮按任务选取至多三条，派发前重新检查。讨论轮次展示已确认的只读摘要，原始材料和来源标识留在原项目 | 采用五类受限观察，覆盖旧数据兼容、例外、过期输入、独立核对和重试效果。超出词表的自由文本留在本项目。使用过可撤回摘要的会话后续轮次开启新原生线程，可能失去供应商线程的隐含上下文 |
| P5b 正式采用 | [发布与接收](../../../crates/core/src/workflow/improvement/sharing.rs) 要求本地已采用并使用过的通用版本、独立可迁移结论和单独发布操作。B 的目录仅显示摘要标识与适用条件。导入需要 B 的独立试验和明确决定。普通撤回停止新增分发，风险撤销或来源不可核实阻止后续装载 | 现有跨项目采用自动化使用协议夹具。实际服务商下的发布、升级、冲突和恢复仍需补测 |
| P6 工作台与恢复 | [项目改进](../../../web/src/kit/ProjectImprovement.tsx) 读取岗位覆盖，分别设置参考、自动反思和采用。支持失败、显式反馈及按业务任务计数的周期反思。改进回执可批准、拒绝、回退和另行发布。DSH 从原生消息读取用量并按消息去重 | 自动化默认值用于新建个人策略，修改默认值不追改既有委托。尚未覆盖所有创建入口、无代码引导、并发恢复和性能矩阵 |

## 真实服务商试验

在本机 macOS arm64 上用 [独立试验脚本](../../../tests/live/agent_rsi.py) 启动临时端口 Host，使用独立数据目录和合成业务材料。未连接在用项目。使用工作区构建的调试 Host 与本机 Docker，正式发布包另验。输出保存在被忽略的 `target/rsi-live-*` 目录中，不能提交凭据、原始提示或项目库。

- **双项目参考通过指定样例。** `ref3` 采用相同的全局实例，`ref4` 只选同一全局 Agent，两个项目分别生成不同实例。均使用 DSH 和 MiniMax M3.1 Flash。A 的业务讨论同时包含旧数据读写教训和私有标记，明确选取通用观察。B 直接读 A 快照被拒。检查发给供应商的 `session/prompt`，存在通用观察，缺少 A 名称空间标识、快照 ID 和随机私有标记。A 撤回后 B 在同一会话发新轮，实际输入已没有上述参考。`ref4` 还逐条比对 `query.session` 的派发回执和原生输入，撤回保留历史回执。两次均未创建共享 Skill。
- **无初始 Skill 的个人方法。** 人工明确反馈后，由业务分析师本人提案。5 个冻结案例，每版每例 3 次，2 个需人工核对，3 个回归。新工作使用未出现的编号。目标为 DSH 和 MiniMax M3.1 Flash，独立评审指定 GLM 5.3 Flash，是否实际执行以回执为准。每个试验目录独立计算，不拼接结果。
- **`08` 配对通过，独立评审阻塞。** `target/rsi-live-08/request.json`、`pairs.json`、`blocked.json` 分别保存请求、配对统计和评审中止回执。基线 9/15，候选 15/15。需要人工核对的两个案例均从 0/3 改善到 3/3，其余三个均维持 3/3。候选归类为项目专用。基线计量 244,897 tokens，候选 235,457 tokens，仅含 30 个样本。按 `native_session` 连接 DSH 的 `session/prompt` 和 `system/message`，30 个线程互异。每对样本的案例、任务、输入和环境摘要相同。候选修订和正文仅见于候选组，两组均没有历史读取工具或跨项目参考，未知用量轮数为零。实际 GLM 评审收到 HTTP 429，服务商报告 5 小时额度耗尽。评审执行停在 `needs_reconciliation`，未签发通过回执，未采用、未使用、未反馈。须先核对本次评审的执行和计量，保留原身份及修订。不能替换评审人、修改原判据或拼接其他试验的通过回执。
- **排除的试验。** `01` 遇到服务商 HTTP 402，`02` 发现调度权限不足，已增加配置前检查，`03` 遇到 HTTP 429。`04` 基线曾通过历史工具读到提案，整轮作废，现隔离试验及评审历史工具并复核恢复路径。`05` 暴露 DSH 用量缺失，停止后补充原始协议计量。`06` 的布尔字段含义有歧义，改为明确的 `needs_human_review` 后重开。`07` 第 16 次判断输出 JSON 未正确转义，内核拒收并阻止采用，未改写答案。`ref1` 暴露异步打开丢失参考，`ref2` 恢复时被原会话身份不可变约束拒绝。已改为保留会话身份、按轮核对派发及工具调用线程。

## 验收台账

| 编号 | 本轮证据与缺口 |
|---|---|
| S1 出错改进 Skill | 已测策略匹配与试验隔离，真实失败到修复、复跑及本人反馈未闭环 |
| S2 聊天改进 Skill | 真实反馈、本人提案、配对判断已执行。独立评审限额阻塞。人工审批、后继使用、回退有独立夹具覆盖 |
| W1 出错改进 Workflow | 既有调度、结构变更、独立评价和回退回归。未进行新的真实交接失败验收 |
| W2 聊天改进 Workflow | 已接入口与接收授权，未完成真实主管转交、复验和新实例生效 |
| D1 出错改进平台 | 已回归既有平台交付与发布授权边界，未实际立项、签名发布或切换运行 Host |
| D2 聊天改进平台 | 已接明确反馈转交，未运行真实交付及升级回退 |
| E1 分类与拆分 | 实际分离通用观察与项目内容。未完成自动分类、多来源拆分和反向复验 |
| E2 默认复用 | 实际检索、派发、轮次回执已核对。业务表现未独立量化 |
| E3 身份及项目隔离 | 同一全局 Agent 不同实例已实测。其他主体、无关任务和跨库访问另有自动化覆盖。尚缺完整组合矩阵 |
| E4 旧入口与间接泄露 | 真实跨项目原件访问被拒。历史导入、权限和恢复有回归。尚须检验所有 Harness 缓存、引用和归档 |
| E5 纠正与撤回 | 同会话撤回后下一轮真实输入已核对。备份恢复、并发与两侧撤权组合未全部验证 |
| E6 参考与候选分离 | 真实参考未采用 Skill。独立发布、接收目录和采用决定另用双库夹具验证 |
| E7 本地验收与使用 | 两个独立项目各自执行 15 次基线与 15 次候选、采用和后继任务。回复为夹具，未完成真实跨项目独立试验 |
| E8 生命周期 | 双库夹具验证 A 普通撤回后 B 目录为空、已采用方法仍可完成新任务。A 风险撤销后 B 显示不可用且新讨论装载受阻。B 回退不改变 A，A 可独立回退。升级、合并、冲突和断线恢复待测 |

| Harness | 实际运行结论 |
|---|---|
| DSH | 真实参考、撤回和 30 次个人方法对照通过。独立评审收到 429，整条链未通过 |
| Codex | 未执行本轮完整真实链 |
| Pi | 未执行本轮完整真实链 |
| OpenCode | 未确认实际用量证据，未执行完整真实链 |
| MCode | 未确认实际用量证据，未执行完整真实链 |
| ZCode | 未确认实际用量证据，未执行完整真实链 |

## 自动化核验

- SDK 的 18 项用例覆盖三个模式、非法引用、领域生成和当前目录。按 manifest 选最新修订，内核 2、软件开发 163、电商出库 6，合计 171 个 Agent 识别为默认继承。该数字只说明静态解析结果。
- 分批运行的 Rust 测试通过。Core 65、Domain 37、Agent 能力 22、会话 31、经验目录 8、历史导入 4、治理 8。另有 5 项 DSH、用量与权限相关测试。编排定向回归 29 项通过，含专用提案、并发决定、重启恢复、平台发布、经验引用和双库采用。另在更新后的代码上复跑 2 项，专用提案及含接收方风险撤销的双项目用例均通过，未重复累计。
- [项目改进浏览器测试](../../../tests/browser/kernel/project-improvement.spec.ts) 5 项通过，涵盖真实 Host 授权、过期修订、项目开关隔离、窄屏回退和岗位预填。最后一项在真实空项目上先查空目录，再用固定的岗位响应核对预填，不能证明真实模型会通过评审。
- 通过 Rust 格式与工作区 Clippy、Web 与两个领域的类型及样式检查、Web 构建、架构边界、默认源、RPC 清单、文档链接与库存核验。RPC 清单含 300 个内核、23 个工程方法。此次没有运行整个仓库所有套件。

独立构建领域包成功。本次本机产物位于 `target/web`，未发布或覆盖在用安装。

| 文件 | SHA-256 |
|---|---|
| `software-development.zip` | `978a1f9e8e4284bb0471bf93f7c6552a499534330c7bc1c14403d597761e1239` |
| `ecommerce-outbound.zip` | `abf10af498ce4a3a9a1aa7f02e60f6fba74224823c845bb14d4651227c1a138b` |

## 复现

从根目录执行。真实测试会使用服务商额度，`--output` 需要新目录。`--reference` 单独验证参考，追加 `--implicit` 验证跨项目不同托管实例。

```sh
cargo build --locked -p devdesk-host
.venv/bin/python tests/live/agent_rsi.py --host target/debug/devdesk-host --credentials .env --output target/rsi-live-recheck --model builtin-model-minimax-m3-1-flash:1 --reviewer-model builtin-model-glm-5-3-flash:1
.venv/bin/python tests/live/agent_rsi.py --host target/debug/devdesk-host --credentials .env --output target/rsi-live-reference-recheck --model builtin-model-minimax-m3-1-flash:1 --reference --implicit
cargo test --locked -p devdesk-core -p devdesk-domain --lib
cargo test --locked -p devdesk-adapters --features test-fixtures --test conversations --test agent_capabilities --test experience_imports --test governance --test experience_directory
cargo test --locked -p devdesk-adapters --features test-fixtures --test orchestration -- decision_principals improvement_matching platform_release peer_learning native_context_recovery --test-threads=4
npm --prefix web run test:e2e -- project-improvement.spec.ts
node --test tests/entrypoints/domain_sdk.mjs
```
