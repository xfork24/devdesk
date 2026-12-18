# 工程委托隔离联调

这组探针验证接单后的真实软件团队。来源是 SDK 生成的嵌套流程夹具。正式接入团队有自己的需求确认和试装流程，应另外留证。

测试使用专用的本地裸仓库、回环 Git 服务和本地 PR 台账。Git 创建分支、提交、推送、构造候选、比较并交换主分支和核对回执都在该仓库完成。PR 与账号服务由本地测试适配器提供，证据不能外推到真实 GitHub 的权限、分支保护或 API 兼容性。

## 前提

- 使用测试专用 Host、已构建软件包、Docker 测试镜像和 SDK。仓库根目录的 Python 环境需能运行 SDK 校验器。
- 准备允许本次试验使用的 Codex 登录与 GLM 凭据。启动脚本仅向隔离 Host 的模型环境转交受支持的 GLM 凭据。不要把密钥值放在命令参数中。
- 自动调度会调用真实模型并产生费用。首次执行前确认样本和操作范围。以下所有人工审批仅用于明确授权的合成项目。

## 运行

在仓库根目录启动 Host。另开终端执行后续命令。首次使用空目录。恢复同一试验时给启动命令带上 `--resume`，不要重复提交。

```sh
.venv/bin/python3 tests/live/domain_onboarding/engineering_host.py --seconds 7200
```

等 `target/domain-onboarding/engineering-live/host/ready.json` 出现后创建软件项目。若仓库还在准备，重试 setup。确认已保存配置后提交一次，随后核对公开输入和保留答案隔离。

```sh
.venv/bin/python3 tests/live/domain_onboarding/engineering_trial.py setup
.venv/bin/python3 tests/live/domain_onboarding/engineering_trial.py submit
.venv/bin/python3 tests/live/domain_onboarding/engineering_trial.py observe
.venv/bin/python3 tests/live/domain_onboarding/engineering_trial.py isolation
```

每次待审批时执行 review。它校验运行、计划、输入、交付物及其来源关系，保存当前申请和原件到 `approvals/<摘要>.json`。分别核对需求、设计、任务计划、合入结果。每项审批单独记录意见。最后一次合入审批还需执行 candidate 并核对两个子任务的声明、实际改动、独立测试、源分支测试和合并候选测试。

```sh
.venv/bin/python3 tests/live/domain_onboarding/engineering_approval.py review
.venv/bin/python3 tests/live/domain_onboarding/engineering_evidence_run.py --candidate
.venv/bin/python3 tests/live/domain_onboarding/engineering_approval.py approve --token "$SNAPSHOT_SHA256" --opinion "$REVIEW_OPINION"
```

候选核对将额外用冻结镜像、无网络容器显式运行两个新增正式测试和原始回归。额外回执单独存放为 `official-tests-<提交>.json`，原平台的项目测试与 Red/Green 回执分别保留。没有可核验的当前证据时不应继续审批。

若产品意见列出遗留问题，先核对每项问题和相应证据。仅在已获授权、风险可接受且产品意见允许继续时，向单项 `approve` 提供 `--acknowledgements "$REVIEWED_RISKS_JSON"`。该文件是按原顺序排列的数组，每项的 `candidate` 为确切候选提交，`issue` 为问题原文，`decision` 为 `accept_risk`，`reason` 为独立具体的理由。普通审批不能代替逐项签署。

Task 验收在合入前进行。核对其 `candidate_test_evidence.current` 中两张独立测试回执、冻结配方、源 SHA、候选 SHA 和真实执行 ID。Feature 验收在两个 Task 合入后进行，核对 `candidate_test_evidence.children` 的两条记录、源分支祖先关系及候选中保留的改动。两者的原始测试回执都通过本轮证据索引读取。

完成合入后，从源项目取回 ZIP，核对签名、文件内容、测试版本与真实合入版本。检查 `engineering-proof.json` 后，使用其中的 `report_digest` 签收。最后确认来源与研发项目状态一致。

```sh
.venv/bin/python3 tests/live/domain_onboarding/engineering_evidence_run.py
.venv/bin/python3 tests/live/domain_onboarding/engineering_evidence_run.py --review-digest "$REPORT_DIGEST"
.venv/bin/python3 tests/live/domain_onboarding/engineering_trial.py settled
.venv/bin/python3 tests/live/domain_onboarding/engineering_trial.py observe
```

结束时清理测试进程、临时登录和签名私钥。等待服务退出后核实清理结果。若仅需停机恢复，先只创建 stop，保留该试验的签名身份。

```sh
touch target/domain-onboarding/engineering-live/host/finished target/domain-onboarding/engineering-live/host/stop
```

运行目录和原始会话仅供本机测试。不要提交或发布该目录。

新启动的试验在 Host 退出后自动检查本轮产生的会话登录副本。对已经停止的旧探针，可用 `.venv/bin/python3 tests/live/domain_onboarding/probe_credentials.py --output target/domain-onboarding/engineering-live/host` 复核并清理相同试验账号的副本。指定原 `rsi_host.py` 的输出目录，自定义登录时传入相同的 `--auth`。脚本核对私有目录、进程锁和登录归属，不会处理运行中或根目录以外的数据集。

## 中断恢复

出现 `needs_reconciliation` 时先保存原执行和错误，核对试验服务的 `api.log`、`pulls.json` 与 `git --git-dir=target/domain-onboarding/engineering-live/loopback/trial.git show-ref`。通过正式核对入口让 Host 检查原回执。原执行明确未生效时才可重试，不能通过修改数据或直接推进分支消除异常。记录技术介入、业务返工及人工确认，避免将有人工维护的运行算作无人值守样本。

旧版 Host 可能在软件团队恢复同一 Feature 之前误将委托记为失败。保留失败委托的完整 `value` 到 `mistaken-terminal.json`，在原 Feature 恢复后运行 `engineering_trial.py resume`。该探针比对原票据、目标、摘要和恢复后的运行身份，重放同一命令校验幂等，并记录 `resume.json`。正常接单路径无需该操作。

早期冻结的产品验收时限为 300 秒。遇到反复超时，先核对实际失败和重试记录，确认原执行已停止、无效果、无输出，主管正在等待。仅对该已授权合成场景运行 `engineering_timeout.py` 预演。核对 `pm-timeout-preview.json`，确保唯一变化为将原时限延长至 1800 秒。再用同一脚本加 `--apply-preview "$PREVIEW_HASH"`，等待变更实际生效，并在 `pm-timeout-verified.json` 核对保留的所有执行和审批。若已收到受理凭证，先检查原变更状态，不能重复提交。新开流程已配置 1800 秒，无需此项维护。

## 签署后的补件与业务变更

使用独立空目录 `target/domain-onboarding/change-live`，先准备合成公开图片 `target/domain-onboarding/samples/public/口径示例.png`。此项使用专门的来源工作流和真实业务分析师，经 H1 人工确认和完整签署输入检查，再交给启用自动调度的软件项目。它验证重签和重新接单，第二次接单后即停，不重复执行软件开发或整套接入验收。

```sh
.venv/bin/python3 tests/live/domain_onboarding/engineering_host.py --output target/domain-onboarding/change-live --seconds 5400
```

等 Host 就绪后，在另一终端运行下列命令。每次操作前用 `observe` 查看实时状态，逐一核对原件和待答问题。只有当对应状态实际出现、内容符合本试验并获明确授权时，才运行要求输入确切 ID 的命令。

```sh
probe=tests/live/domain_onboarding/change_requests.py
.venv/bin/python3 "$probe" setup
.venv/bin/python3 "$probe" start
.venv/bin/python3 "$probe" observe
.venv/bin/python3 "$probe" confirm --expected "$INITIAL_H1_OUTPUT"
```

如果来源分析师先询问现场图，核对 `source-view.json` 的原问题及 `turn_id`，在原 H1 签署前运行 `"$probe" clarify --expected "$SOURCE_TURN"`（同样使用上述 Python 解释器）。它会告知已知业务数据来源和接单后补图约定，图片本身仍须由软件团队核对。

软件团队索取来源图后先运行 `observe` 保留原问题和进程号。在工作空闲时创建 `change-live/host/stop`，等待退出，随后在相同启动命令后加 `--resume`。确认原问题仍在。第一次答复只补图，不变更已签口径。第二次应由同一岗位在新轮次提出口径冲突。确认待答是实际业务变更后，停止旧委托，待停止生效再退回原分析师，核对新 H1 的工时除工程量和 0.40 h/m3 算例。

```sh
.venv/bin/python3 "$probe" supplement --expected "$EVIDENCE_QUESTION"
.venv/bin/python3 "$probe" change --expected "$BUSINESS_QUESTION"
.venv/bin/python3 "$probe" rework --expected "$OLD_TICKET"
.venv/bin/python3 "$probe" confirm --expected "$NEW_H1_OUTPUT"
.venv/bin/python3 "$probe" verify --expected "$NEW_TICKET"
.venv/bin/python3 "$probe" cancel --expected "$NEW_TICKET"
```

第二次签署前核对来源图引用。旧任务看到的副本不具备再次授权的资格。如果新需求仍要求工程团队核对图片，但返回的清单为空，先用 `correct-attachment --expected "$OLD_TICKET"` 退回补正。复核新输出沿用修订 2，附件数组包含原来源项目的图片引用。

最后确认旧委托不能重开或签收，原问题的真实读图回执在 `supplement-reads.json` 中。新旧签署、请求修订、两个独立 Feature 和新授权的项目副本见 `change-proof.json`。等待两项受托工作停止后，用 `stop-sender --expected "$SOURCE_ROOT"` 停止本次专项的发件流程。首轮执行后等待该根停止，再次运行同一命令记录终态。核对会话写入权已收回后，依本目录的 `host/finished` 和 `host/stop` 约定清理。

## 无模型核验

### Feature Request 的手工和平台改进入口

以下命令分别运行两项隔离引擎测试，并只读核对已保存的工程试验。后者不启动 Host，也不向项目目录写入数据。

```sh
mkdir -p target/domain-onboarding/feature-intake
cargo test --locked -p devdesk-adapters --features test-fixtures --test orchestration feature_intake:: -- --nocapture
.venv/bin/python3 tests/live/domain_onboarding/feature_dispatch_trace.py target/domain-onboarding/engineering-live > target/domain-onboarding/feature-intake/dispatch.json
```

2026-12-14 的两项 Rust 测试通过，日志为 `target/domain-onboarding/feature-intake/combined.log`。测试模型由本地 Harness 应答，目录与实体 Schema 来自正式软件包。使用临时 SQLite、文件封存、真实策略匹配、调度、工具与岗位输入装配。试验没有启动第二轮真实模型开发。

- 平台入口用空键触发批量登记失败。改进策略启动 `software-development.workflow-platform-improvement-proposal:3`。提案岗位通过 `needs_input` 请求补件，从 `workflow.step.input` 收到修订 2 的 CSV 和修订 1 的说明文件。伪造摘要、重复文件及留验材料均被拒绝。核对提案候选数据、`entities.create` 立项原件、正式注册回执、Feature Request v2、Feature v20 需求岗位派发中的字段和附件引用。提案 `2787f8e5` 注册实体 `bd1c5b45` 后，策略自动启动根 `ea072755`。触发失败本身仅带失败事实，附件来自正式补件。
- 手工入口在实体写入层验证新建、读取、换版及受理。原 CSV 换版后两版字节分别可读。请求修订 2 显式保留第二个附件。伪造自动立项来源、复用旧请求修订或过期实体版本均被拒绝。另将符合 Feature Request v1 的简版请求提交给当前 Feature v20。两个请求均逐字段核对到需求岗位。该分项未操作网页。
- 只读核验把 `engineering-live` 中 8 个已完成的真实派发对应到绑定的 Agent、会话、轮次和输入。两份 Task 的独立测试均携带已批准 PRD 和设计原件，正文摘要与签署快照相同。需求、设计、计划、产品验收和两个 Task 的独立测试、实现均持有相同 Feature 和材料引用。这次真实工程样例包含一份公开说明文件。核验能证明材料随输入到达，不能据此断言每个岗位都打开了文件。旧版请求的全流程以及平台改进多附件从 PRD 到独立测试尚未以同一项目运行。

### 本地 Git 与历史工作流

本地 Git 单测覆盖两个并列 PR 在同一基线上先后合入、第二个候选随目标更新、重复更新拒绝和外部目标拒绝。升级探针用上一版包建立人工模式的运行，确认在途运行阻止升级。经正常取消、升级和 Host 重启后，比对旧记录的输入、角色、计划和步骤，同时核对新项目选择的新版本。

```sh
.venv/bin/python3 -m unittest discover -s tests/live -p test_local_engineering_git.py
.venv/bin/python3 tests/entrypoints/software_upgrade_replay.py --previous "$SOFTWARE_0_6_60_ZIP" --current "$SOFTWARE_0_6_61_ZIP"
```

## 2026-12-14 隔离分项记录

本次工程试验的原件保存在 `target/domain-onboarding/engineering-live/`，没有将运行数据或凭据加入源码。签署仅适用于授权的本地合成项目。

| 检查项 | 实际证据 |
| --- | --- |
| 旧版本启动与回放 | `legacy-replay.json` 记录 0.6.60 的在途运行阻止升级，经取消及升级到 0.6.61 后核对原计划、输入、角色和步骤。 |
| 自动调度 | `agent-evidence.json` 中的 17 个实际岗位绑定覆盖 Codex、Pi、DSH、OpenCode 和 ZCode。Feature 使用 4 个阶段，每个 Task 使用 2 个阶段。 |
| 真实仓库与测试 | `engineering-proof.json` 记录两份 Task 的独立 Red 各 8 项失败、Green 各 8 项通过。Feature 与两份 Task 的源分支、合入候选均有项目测试各 2 项通过。另用隔离容器执行合并候选的 18 项正式测试，见 `official-tests-2d33d280889cb538fa02139cca6e6dbb3d902133.json`。 |
| 异常恢复 | 核对同一预览摘要后，仅将原产品验收预算由 300 秒增至 1800 秒。`pm-timeout-verified.json` 核对其他执行、已交付结果与合入门禁保留。历史失败委托经 `resume.json` 续接原接单对象和根实例。 |
| 人工复核 | `approvals/` 保存需求、设计、计划与最终合入四份原件。产品意见带有待关注项，`candidate-opinions.json` 记录逐项核对与采纳理由，`actual-advisory-reads.json` 记录实际读证。 |
| 合入与回传 | 仅在本地试验仓库完成 3 次 PR 合入，最终主分支为 `2d33d280889cb538fa02139cca6e6dbb3d902133`。委托方签收的 `delivered.zip` 摘要为 `c4005e295f0448e6a884bd535e09c0e468481f7e429ec86b8a510be5d99c86a1`。`accepted.json` 和 `settled.json` 记录签收及双方完成。未执行上线激活。 |

另在 `target/domain-onboarding/change-live/` 使用 SDK 定向发件包和真实软件团队验证两次追问。首版需求确认后，软件分析师主动索要数据来源图。等 Host 重启并保留原问题后补图，原会话在新轮次调用材料检查，识别 12 + 18 = 30 和 3 + 9 = 12 两组明细，主动询问口径冲突。见 `question-*.json`、`actors-*.json`、`supplement.json` 和 `supplement-reads.json`。

业务方在合成样本中选择改为工时除以工程量，原 `56e0f5d4` 根自动取消。第二版需求保留 12/30 = 0.40 h/m3 算例，零工程量拒绝，正工程量且零工时为 0.00。因初稿未带图，签署前先退回补正，见 `rework-attachment.json`。第二次签署后，新委托获得单独授予的图片副本，与原件字节一致。新主管实际启动 `d8f250cf` 根并派发需求分析，见 `target-view-2-running.json`。旧签署与旧委托报告的签收、续接全部被拒，见 `stale-signature.json` 和 `change-proof.json`。原报告为真实待答问题，取消后迟到的已完成报告另由 `join_requires_current_completed_report` 单测覆盖。复派达到检查点即停止，不重复整条软件回归。

## J2 结算规则的可复现检查

这条旅程从真实接入团队发起。自动组的业务资料、两次追问和重新签署在同一接入事项中完成。固定组仅对照最终软件委托，使用独立工程 Host 和相同的未实现仓库基线。上一节的旧资料不能充当本次验收结果。

### 重现功能缺口

在全新空路径运行以下命令。程序从 Git 读取基线提交 `a1fae5e6` 的离线计算模块，比较工作簿，保留旧结果和两套人工预期。它不改检出目录，已有目录会拒绝覆盖。

```sh
.venv/bin/python3 -B tests/live/domain_onboarding/settlement_baseline.py target/domain-onboarding/settlement-replay/baseline
```

| 口径 | 工程量 | 工时 | 工效 |
| --- | ---: | ---: | ---: |
| 旧包直接相除 | 30.95 | 11.1 | 2.79 |
| 首签按整方舍尾、整小时进位 | 30 | 12 | 2.50 |
| 新签按整方舍尾、半小时进位 | 30 | 11.5 | 2.61 |

旧计划编译器拒绝 `compute.settlement`，旧结果与两份人工预期都从日报 C3 开始不同。新 SDK 生成的受托草稿包含两个抛错的结算函数。试验启动时 `unimplemented.json` 要逐个验证两处失败。最终工程验收还须检查实际合入、源和候选回归、受托制品运行样本及独立留验。

### 操作边界和证据

- `settlement_trial.py` 的 `status`、`review` 仅观察。已接单分析师索图时在原根等待，核对两端无在途写入后停机，保留原工作与签署。续启时用同一发行件和 `--resume`。以原问题编号 `supplement` 补原图。再次核对新问题及实际图片读取回执后，才可以 `change` 记录批准的业务修改。通过 `obsolete` 检查被取消的旧回报不可签收或续接。
- 人工签署逐次核查确切原件和角色。签署需求后 `holdout` 按版本封存，`isolation 1` 或 `isolation 2` 从软件项目实际尝试描述、下载和检查三份留验材料，也核对来源无法把留验用作普通输入。软件门禁用 `review` 冻结当前摘要，收到业务退回时 `return-prd` 仅适用于首个委托。合入前运行 `candidate` 独立核对，合入后运行 `audit`。接入主管自行接收委托报告。业务验收还需核对封存的三份实际运行回执。
- `settlement_fixed.py` 从第二版签署及其公开附件构造固定对照，拒绝复制答案。只有在固定组最终 PR 待签并检查候选后，才能在新的故障副本运行 `settlement_fault.py` 和 `settlement_return.py`。各副本分别留存原提交、故障、重启、回报或退修结果，严禁向计分项目注入故障。
- `settlement_meter_copy.py capture auto` 和 `capture fixed` 读取当前正式会话用量。停稳对应 Host 后，以输出的捕获文件名执行 `backup`，再用 `replay <副本名> --host <发行版 Host 路径>` 重算。隔离副本剔除测试凭据引用，按已登记的项目目录改定位指针，保留修订清单。仅通过查询读取复算结果，逐轮核对实际模型和用量。未披露的价格保持未知。

### P5 原始履历与对照边界

本段证据在 `review/p5-20261214-1841/engineering/`。业务委托运行的是 R3 的原始项目和冻结包。接入主管首轮因额度耗尽中断。在写入者全部撤销、核实尚无外部动作后，以 `orchestration.resume` 恢复原事项，见 `quota-*.json`。后续两次在原库停稳后延长隔离服务时限，保留原问题及签署。应计入恢复干预。

第一份软件委托的需求评审放行时还没有收到约定的工作截图。代签人核对材料后退回。软件分析师提出问题、补图并读取后，业务方改为半小时结算，启动新签署。旧任务已取消，两次签署的三份留验均未交给受托团队。核对 `initial-review/`、`withdrawal/`、`holdout-boundary-1-with-analyst.json`、`h1-b/`。第二次委托的工效括注有误，两组业务判断均以签署的算式 30 ÷ 11.5 = 2.61 为准。受托工程编号不可固化为试点业务项目。

`A26-initial.json` 记录两组相同的业务摘要、两个附件摘要及未实现基线 `2fe0292f`。自动组以主管启动。对照组由 Rust 派出需求和独立评审，首次评审的提交格式错误触发平台自动转交主管，主管自行重试评审并发起人审。见 `fixed-first-failure/`、`driver-d421*.json` 和试验根的 `automatic-handoff.json`。此后按实际驱动统计，不能据此得出纯固定流程的对照结论。计分组没有手动切换驱动。若隔离故障副本需要恢复初始驱动，必须留存原件、正式切换回执和业务快照一致性证明。

独立核对合入时，候选摘要必须与原始签署材料一致。对存在风险的产品验收结果，`--acknowledgements` 逐条指定同一候选的原问题和判断依据。缺漏、替换、阻断或已失效的候选均拒绝。离线用例见 `settlement_tests.py`，结果在 `approval-checks.log`。

### 2026-12-14 22:20 停机交接

按停止指示保留两组原项目，未再次调度或审批。停机快照在 `review/p5-20261214-1841/engineering/stop-2220/`。两组主分支均保留 `2fe0292f`。各自释放了四个临时模型绑定、八份会话副本及合成签名私钥，二次检查剩余会话副本为零。后续接续需重新配置受信任签署材料。

- 自动组两次按审批退回了开发期间无法取得的 Host 构建锁和正式制表条件。证据见 `plan-return/` 与 `plan-return-2/`。主管自行组织返工，形成两项独立结算开发计划，全部 11 条验收责任保留。复审时 GLM 输出 JSON 不合法，见 `plan-failure/`。主管已自行在原根重试，停在计划复审，尚未签署此项。
- 固定起步组已完成两项独立测试、实现和真实子 PR 合入。其间一次 Red 超时由主管核对原操作，`fixed-red/` 中的运行器与平台结果绑定相同容器及八条失败断言。两次子 PR 的合并提交为 `2ebee65b`、`e2c9f73b`，已在 Feature 分支汇合。停在父级评审，代码和测试差异另存 `stop-2220/p5-j2-fixed-20261214/feature-unmerged.patch`。
- 两组均未完成父 PR、合并提交的受管制品回传、业务验收与上线。J2 的 `receipt-oracle-preview-46-r3.json` 仅是样本及预期值的 SDK 试算，不能代替候选的实际网页和受管 ZIP 验证。未启动本轮分支变动、退修或停机故障副本。

### R9 冻结后的需求变更修补

P5 的 R3 实验保持原发行件。原委托取消后，分析师能查到变更，但尝试读取先前签署的完整需求时权限不足。独立评审再次提出排序、日期、回退三个已决问题，证据在 `review/p5-20261214-1841/engineering/withdrawal/rework/delivery-audit-3a5c5920-180a-d637-22ad-b83eeb5f7af5.json`。主管随后自行查阅原签署，分析师在完整性复核时读回原件。主管的原始工具与答复记录见同目录 `reused-answers.json`。该轮还有一次只提交五项检查的技术失败，见同级 `withdrawal/review-failed` 中保存的原回答与冻结契约。

R9 冻结后补充的读取权限只覆盖同项目、同事项根、同工作所有者在业务变更退回时的原签需求。分析师须参与原签输入、处于返工且已获委托查询与原件读取授权。核验取消原因、签署、原件摘要及材料归属后只读该输出，拒绝其他项目和留验材料。分析师技能要求复用原答复，列出未决差异后追问。契约校验另补充脱敏的实际数量与上下限。定向验证结果在 `engineering/prior-approval.log`、`schema-args.log`、`prior-architecture.log`。独立重建并核对 `onboarding-after-r9.json`，与 R9 相比仅分析师技能、派生默认配置和清单不同。此项单独验证，不能据此认定 R3 或 R9 已包含补丁。

软件包 0.6.62 通过显式版本授权给独立评审员 v6 增加 `builtin-tool-spec-lint:2`。评审阶段存在内容检查项时，平台也不会据此给未获授权的角色自动增加工具。实测重启后旧 v20 实例沿用 v5 的两项权限，新建项目按预设绑定 v6 的三项权限。v19 到 v20 的工作流升级也单独回放。见 `engineering/reviewer-6/reviewer-replay.json`、`legacy-replay.json` 和 `configs.json`。
