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
