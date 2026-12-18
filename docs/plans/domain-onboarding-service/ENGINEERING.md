# P3 与 E2 的实证操作

本文说明 P7 如何取得证据。[验收条件](ACCEPTANCE.md)仍逐项核实。下列命令不会替代接入提单、工程人员工作、确认或发布决定。

## P3　原票接单

在仓库根目录用本轮已锁定的 Host、Web、SDK 和两个领域包。令 `HOST` 指向签名的 Host，`WEB`、`SDK` 指向解包目录，`SOFTWARE`、`ONBOARDING` 指向 ZIP。试验目录名末尾用 8 到 12 位数字，每轮单独建立。默认通过仓库私有 `.env` 临时配置 GLM，来源文件只读。脚本只取 GLM 凭据，按本次测试目录绑定，退出时清理绑定。两个项目默认用 GLM 5.3 Flash。工具禁网岗位使用具备独立执行器的 DSH，包括接入分析师、架构师、工程师及研发分析师、架构师、开发者。其他岗位使用 Pi。仅在重新选择旧组合时使用 `--mixed` 和新的试验目录。

```sh
umask 077
root=target/domain-onboarding/service-live-20261216
driver=tests/live/domain_onboarding/joint_engineering.py
python3 "$driver" host-v2 --output "$root" --host "$HOST" --web "$WEB" \
  --sdk "$SDK" --archive "$SOFTWARE" --domain work-area-summary \
  --release-credentials --seconds 10800
```

Host 占用一个终端，地址取 `$root/host/ready.json` 的 `url`。现有试验显式加 `--resume` 并沿用原制品及目录。Git 项目只连接本次目录的回环仓库。初始化只含 README、测试配方和两项基线检查，本地 PR 接口记录实际提交和合入，不能据此声称已在 GitHub 上创建 PR。

1. 生命周期驱动在同一 Host 安装并激活接入包，创建接入项目。调用 `joint_engineering.setup_onboarding_v2(root, client, scope, defaults)` 保存并复查该项目岗位。项目权限和原配置由 Host 校验，启动时由接入流程选择本次工作修订。
2. `python3 "$driver" setup-v2 --output "$root" --source-project "$SOURCE_PROJECT"` 只创建本次研发项目、确认配置和发布 `sdk.domain-package.v2` 入口。接入方从 `target.json` 取得研发项目，从 `discovery.json` 取得原 Git 提交。按每项服务分别完成 `service.bind`。
3. 由网站发起需求。只有获准的接入工作才会向研发项目发出原票。记录接入工作流根编号 `FLOW` 和委托编号 `TICKET`。若有修复，切换到新票并保留原票证据。
4. 以 `observe-v2` 核对工作阶段。每次 `review-v2` 读取实际待办并保存 `approvals/<摘要>.json`，须核对全部相关输出。研发追问走原请求和原问题编号。最后一次批准前先用 `candidate-v2` 逐项核对真实 Task、回归、独立 Red/Green、候选树和 PR。缺证时停止批准。指定与隔离 Host 相同的 SDK。驱动对精确合入候选执行 `devdesk-domain check`，再与原票的业务、服务、版本、交付模式和前端范围比对。正式审批须对应同一候选、委托与 H1。该检查不能代替真实合入后的受管构建。
5. 对指定的当前待办完成审查且获准后，才用 `approve-v2` 传入检查过的摘要及本次具体意见。存在风险时另按 `engineering_approval.reviewed_risks` 准备逐条理由，由 `--acknowledgements` 引用。不会自动批量签署。
   需退回需求或计划时分别用 `return-prd-v2` 或 `return-plan-v2`，明确传入 `--workflow-id`、`--delegation-id`、`--token`（本次已检查的快照摘要）和 `--opinion`。先核对本票的待办、输入摘要和产物。保留原拒绝记录，后续只处理新的实际请求。
6. 接入主管按原回报摘要签收后再用 `audit-v2`。每次确认前后的命令分别调用，避免把轮询写成自动批准。

```sh
python3 "$driver" observe-v2 --output "$root" --workflow-id "$FLOW"
python3 "$driver" review-v2 --output "$root" --workflow-id "$FLOW" --delegation-id "$TICKET"
python3 "$driver" candidate-v2 --output "$root" --workflow-id "$FLOW" --delegation-id "$TICKET" --sdk "$SDK"
python3 "$driver" approve-v2 --output "$root" --workflow-id "$FLOW" --delegation-id "$TICKET" \
  --token "$REVIEWED_DIGEST" --opinion "$REVIEWED_OPINION"
python3 "$driver" audit-v2 --output "$root" --workflow-id "$FLOW" --delegation-id "$TICKET" --sdk "$SDK"
```

审计核对源和合入候选、原始工程回执、受托根、岗位、合入主线及受信 ZIP。按归档摘要保留 `engineering-proof-<摘要>.json` 和 `delivered-<摘要>.zip`。在下一次主线改变前完成当前审计。未取得实际合入、主管签收或归档证据时只报告已经完成的步骤。

### 核对工程审批与分段读取

用 `query.orchestration` 的 `history` 视图按受托根分页查找需求、设计、计划和最终合入四项审批。再用 `decision` 视图逐一核对签署编号、意见、项目和纪元、原计划、当前步骤的执行编号、输入摘要与输出。用对应的 `approvals/<待办编号>-receipt.json` 查出冻结快照，重算快照摘要并核对原始请求。只计入该 Feature 当前执行的有效签署。同目录其他 Feature 的回执、已退回审批和被替换执行均须保留，但不能补足缺项。

核实评审人确实读过证据时，在评审会话和执行编号下查找 `workflow.outputs.read` 原始调用。从偏移 0 开始，按 `next_offset` 拼接同一引用的字节片段，核对总字节数、终止标志和完整摘要。若某一段缺失，退回对应评审。后继执行须从自己的索引读取全部分段。其他岗位或审核者另行读取的副本不能作为该评审的读取证明。

以下离线用例检查分页、跨 Feature 混用、执行已替换和签署编号错误。它们只验证审计工具。

```sh
python3 -m unittest discover -s tests/live/domain_onboarding -p 'engineering_receipt_tests.py'
```

### 原票取消后的只读审计

本次隔离项目的原票 `bc888b34…9716d` 在新加坡时间 2026-12-16 05:41:17.738 回报。子服务第 900 步发生 SQLite 写锁冲突，原票于 05:42:15.532 转为 `cancelled`，接入主管未签收。原研发工作已合入本地主线，不能据此认定 A4b 通过。首票未发生真实研发补问。第二版同一接入根下实际发起两次补问，两次都由模拟申请人答复。时区代答与公开信息边界未通过 A4a。详见[工程执行记录](EXECUTION.md#研发工程计划和进度)。

只读证据保存在本机 `target/domain-onboarding/service-round-20261216/p3/A-partial/`。核验 `checksums.sha256` 的 22 份记录后，对照 `cancelled-engineering-check.json` 中的 `status=partial`、`ticket_status=cancelled`、`accepted=false` 和事件顺序。与 `cancelled-package-check.json` 核对本地合入提交 `3f649adcc499d0e15f602ada24ca15566a0ccae6`、签名、归档及回报。已核对 4 项模拟工程审批、13 项实际岗位绑定记录、6 组读取证明、独立测试 14 项由红转绿，以及 Task 和 Feature 两层源提交与候选回归各 2/2。该归档只供核验，不能作为已签收的候选继续交付。

```sh
(
  set -eu
  cd target/domain-onboarding/service-round-20261216/p3/A-partial
  shasum -a 256 -c checksums.sha256
  shasum -a 256 cancelled-reported.zip
)
```

归档 SHA-256 为 `6b1ac5aa292df45eb4fd3fcf15efd78903608573c2ce5bf78c4d7dadc3bbdcd1`。原回报摘要为 `5f99ffd9324cd7395c34b71f6f60679586465f1e6374b4b4bb9e73862d4b90f9`。两者分别标识归档字节和原票回报。

### 复核旧候选和技术退回

见[本轮研发工程记录](EXECUTION.md#研发工程计划和进度)。复核人员用原 Task 的 `query.workflow_instance` 读取步骤、版本和输出，核对 `green`、`regression`、`publication`、`merge_regression` 的执行编号、来源及提交。对比这两棵树时，`REPOSITORY` 指向本次隔离项目的本地 Git 仓库，`COMMIT` 分别取平台回执里的完整源提交和合入候选。只导出已核对无链接的合成试验树，在各自新的临时目录执行检查。

```sh
checkout=$(mktemp -d)
git -C "$REPOSITORY" archive "$COMMIT" | tar -xf - -C "$checkout"
node "$SDK/cli/devdesk-domain.mjs" check "$checkout"
```

保留命令退出码、清单与入口文件摘要、H1 对照和 PR 状态。有未核实的中断时先用 `workflow.execution.reconcile` 的 `inspect` 核实原执行。确认原 PR 未合入、写者已释放且没有未核实的副作用后，获授权的技术复核人可对原 Task 的 `implementation` 提交 `workflow.step.rework`。指定原执行编号、计划修订、控制版本和步骤版本，在 `reason` 中写入实际失败依据和补测要求。核对后继引用的封存工作区、前驱和退回理由，保留原测试与原 Red，等待原主管重新调度。历史命令只供审计，不能重放为新的授权。

### 恢复已停机的隔离联调

**以下是原票仍在运行时的历史操作。现有原票已取消，不能重放这些命令恢复、批准或签收。** 同类中断也须先核实原票和服务仍可继续。

本节只针对[原请求的研发进度](EXECUTION.md#研发工程计划和进度)及同类的模型限额中断。停机后的核验见 `target/domain-onboarding/service-round-20261216/p3/A-stopped-audit.json`。两个主管最后都因 429、1308 停止。本次最早恢复时刻为新加坡时间 **2026-12-16 05:27:09**。申请和子请求的原截止时间均为 **2026-12-23 00:37:28.088**，早于委托票的截止时间。限额重置前只做离线检查。

从仓库根目录设置本次变量。后面的第二个终端也先执行这一段。不要再次执行 `prepare`、`setup-v2`、提交 A、重签 H1 或新建票。

```sh
umask 077
source .venv/bin/activate
unset DEVDESK_VERIFY_ACCESS_TOKEN
round="$PWD/target/domain-onboarding/service-round-20261216"
root="$PWD/target/domain-onboarding/service-live-2026121603"
HOST="$round/extract/devdesk-core-host-0.6.0-aarch64-apple-darwin/devdesk-host"
WEB="$round/extract/devdesk-core-web-0.6.0"
SDK="$round/extract/devdesk-domain-sdk-0.6.0"
SOFTWARE="$round/revised3/software-development-0.6.68.zip"
FLOW=7950f9b5-486f-7d79-f964-457a899dc5bb
TICKET=bc888b34f3438758a38eb989dbae4a030e9c818ebe301bdf05d99b273fd9716d
driver=tests/live/domain_onboarding/joint_engineering.py
inspect_trial_manager() {
  python3 tests/live/domain_onboarding/engineering_resume.py --output "$root" \
    --workflow-id "$FLOW" --delegation-id "$TICKET" --case A "$@"
}
inspect_trial_manager
```

默认只读。停机时对照原目录、申请、签署和授权摘要、原票、服务子请求、工程执行、写权、协议里的重置时间及本地 Git。当时 Task 已合入 Feature，Feature 为 `4dbb5611`、main 为 `f605f4a7`，两主管分别为研发第 4 代、接入第 3 代。离线检查不能证明 Host 登录、临时绑定或模型已恢复。

限额重置后，先确认没有旧 Host 进程和 `host/ready.json`，保留 `host/publisher.ed25519.pem` 和原数据库。首个终端执行以下命令。冻结的 Host 与现在的 `target/release` 散列不同。软件开发包和接入包使用原 `revised3`，不重新安装。保留启动日志，勿创建 `host/finished`。

```sh
(
  set -eu
  test ! -e "$root/host/ready.json"
  test ! -e "$root/host/finished"
  test -s "$root/host/publisher.ed25519.pem"
  test "$(date +%s)" -ge 1797370029
  python3 - "$HOST" "$SOFTWARE" "$root/host/release.json" <<'PY'
import hashlib, json, pathlib, sys
host, archive, expected = map(pathlib.Path, sys.argv[1:])
if {key: hashlib.sha256(path.read_bytes()).hexdigest() for key, path in
    (("host_sha256", host), ("archive_sha256", archive))} != json.loads(expected.read_bytes()):
    raise SystemExit("Frozen release mismatch")
PY
  python3 "$driver" host-v2 --resume --output "$root" --host "$HOST" --web "$WEB" \
    --sdk "$SDK" --archive "$SOFTWARE" --domain work-area-summary \
    --release-credentials --seconds 10800
)
```

上次正常退出已清除两处试验绑定及 50 份会话凭据副本，签名保留。驱动从原机私有配置中只提取 GLM，按该数据根和两种 Harness 创建新的临时引用。遇到仍配置的旧引用、缺失的镜像或验权失败，先核实原因，不能覆盖原引用。Host 新端口从 `ready.json` 读取。原会话使用已固定的凭据引用，恢复通过同一主管的正式交接创建后继会话，保留岗位、权限、策略和在途工作。不要把临时密钥、鉴权文件或原始模型消息写入报告。

新终端执行第一段后核对 `Live preflight` 输出。使用已审阅的本次摘要，一次只恢复一个主管。恢复前工具会重新核对在线原件、审批有效性、服务绑定和身份。若当前有运行中的子流程、未核实的副作用、待回答的问题或范围漂移，先查明原因。过时的 `definition` 补问指向已替换执行，不应作答，见 `p3/A-stale-decision.json`。

```sh
python3 tests/entrypoints/service_lifecycle_live.py --engineering-root "$root" --case A --action status
inspect_trial_manager
read -r engineering_digest
inspect_trial_manager --execute engineering --reviewed "$engineering_digest"
```

等待研发主管正常进入空闲等待且没有运行中的步骤，可以在 Feature 最终人工审批前再次检查。以下操作需要**新的**在线预检摘要。若预检拒绝，保留现场，不能借此批准或代答任何业务待办。

```sh
inspect_trial_manager
read -r onboarding_digest
inspect_trial_manager --execute onboarding --reviewed "$onboarding_digest"
python3 "$driver" review-v2 --output "$root" --workflow-id "$FLOW" --delegation-id "$TICKET"
```

恢复回执按 `trial-resume-<摘要>.json` 留在本次隔离目录。此次已实测同一 Host 的在线恢复和两种临时绑定。研发主管恢复至第 5 代，接入主管恢复至第 4 代，延续原执行。后续取消发生在工程合入并回报之后，见[原票取消后的只读审计](#原票取消后的只读审计)。

## E2　一次实际个人方法改进

使用第二个独立 Host，避免改动接入项目的实际选择。接入侧须已在 A2c 的 `answer.suggestion` 中传入“识别编号时先查前导零”，保留 `$root/lifecycle/A/request.json`。准备时查询原 Host 的 `service.trace`，核对人类建议的摘要、项目、原请求、交互人和分析师参与记录。后继输入还须取得 `$root/lifecycle/B/request.json`，核实原项目、分析师实例、包摘要及修改意图。来源 Host 在此期间须保持可访问。

```sh
e2=target/domain-onboarding/e2-live-20261216
method=tests/live/domain_onboarding/rsi_e2.py
python3 "$method" host --output "$e2" --host "$HOST" --archive "$ONBOARDING" --seconds 10800
```

E2 的 Host 仅加载相同的接入包。分析师使用包内 DSH 和 GLM 5.3 Flash，独立评审使用包内默认架构师及不同模型家族。只有 E2 或显式选择旧组合时需要按原隔离流程装载本机 Codex 授权，退出时清理临时副本。不得复制私有目录或凭据到验收报告。

```sh
python3 "$method" prepare --output "$e2" --source "$root"
python3 "$method" observe --output "$e2"
```

`prepare` 核对禁用状态、触发一次真实分析师讨论、用当前经验快照和人类建议登记改进。提案正文由该修订的 Agent 产出。五个真实对照任务各跑三组基线与候选，合计 30 次，含独立留验和保留用例。`observe` 核查独立会话、运行时、成对输入摘要、不可变输出、消耗、独立评审和采用预览。拒绝、结果不确定、额度不足或评审缺失时不采用。查看 `$e2/experiment/request.json`、`sealed-evaluation.json` 和 `preview.json`。经项目审查授权后才能签署该候选摘要。

```sh
python3 "$method" adopt --output "$e2" --digest "$REVIEWED_CANDIDATE"
python3 "$method" observe --output "$e2"
python3 "$method" use --output "$e2" --source "$root"
python3 "$method" observe --output "$e2"
```

`adopt` 在决定前冻结一次旧版工作，按项目预览摘要提交决定。待状态为 `using` 且 B 已有实际接入记录后，`use` 以 B 的变更摘要和获准合成样例发起新核查。最后核对在途工作继续使用旧版、新任务实际装载候选 Skill、结果和反馈回到提案者，完成后才写 `$e2/experiment/verified.json`。

若某次冷启动因模型输出协议错误导致整轮 `blocked`，先核实失败回执及所涉工作。原轮保留在 `experiment`。本轮在同一个隔离 Host 内另开项目，以原始人类建议重新讨论并登记，实际使用的命令在 `prepare`、`observe`、`adopt`、`use` 上均附加 `--protocol-retry`。该项目证据位于 `protocol-retry`，两个项目分别评价、分别计量。不得拼合两轮通过项或替换原始运行输出。

如果独立评审认为方法的附带行为缺少实际证据，须先保存拒绝回执和提案者反馈。重新核查时，在同一项目和同一个分析师讨论使用原经验快照，以 `--revision` 取代 `--protocol-retry`。该轮在 `revision` 保留新提案与独立对照。除触发条件外，逐次核对原编号、来源引用、原检查键、待决或核实、可能的第二读法、不外联及可见范围。这轮仍由实际分析师提出修改，由不同模型家族的评审独立判断。旧候选不会自动获准。

若评审进一步要求证明同事项回执复用，同项目用 `--replay`。从前一轮真实回执中取出编号、检查键、来源、输出编号、结论和备选读法，核验只读身份与不可变性后，作为本轮保留题单独复核。新事项和有旧回执的同一编号分别评价。旧事项须沿用原输出编号和结论，并且不再触发额外核对。单项配对最多八条判据，项目内可见性由交付类型的单值枚举限定，并在读取封存输出后逐个复核。若实际评审仍退回，按真实结论保留记录。

若回执复用完整但核对结果把无旧回执误判为来源缺失，须先比对数据契约、实际输入、封存输出和原提案人的反馈。只有观察到这一错误才能用 `--separate` 区分无回执与无来源，要求保留引用，即使没有触发核查。此轮采用新留题、相同原问题和原回执复用判据，且须重新提出方法。如仍失败则停止，不追加同类试验。

证据范围须分开记录。A 和 B 是原始接入工作。隔离试验使用同一 Agent 修订及不同项目实例，可证明该项目内的方法采用与后继反馈。若 B 自身未加载新修订，不能将隔离核查算成 B 正式工作已采用。缺少 A2c、B 或后继使用时保留未通过项，不能用本地测试样例顶替。

两端证据收妥后，分别 `touch "$e2/host/stop"` 和 `touch "$root/host/finished" "$root/host/stop"`，等待各自驱动清理并退出。还需恢复工程试验时仅停止，保留其私有签名材料。

## 2026-12-16 的 E2 实测记录

**E2 未通过，未采用任何候选。** 取自网站原请求 `5d7277e4-0944-4f20-bc4a-5849ba5b18f6`，交互 `84e81e8a-4a74-4c68-82b5-79bd8c25992f`。核对了服务保存的人类建议摘要、原答复人、原工作流、包摘要与实际参与者。提案、配对测量和反馈使用另一个隔离项目，同修订的分析师由 DSH 执行 GLM 5.3 Flash。获得评审资格的两轮使用 Codex 架构师独立评审。

| 轮次 | 基线 | 候选 | 结论 |
|---|---|---|---|
| `experiment` | 未完成 | 未完成 | 7 份测量后，分析师将执行状态写为中文，Host 中止执行 |
| `protocol-retry` | 9/15 | 15/15 | 独立评审拒绝，只有是否核对的布尔判据，未证明文字、引用和授权边界 |
| `revision` | 10/15 | 15/15 | 独立评审拒绝，缺少已有同一检查键的回执复用证据，方法中的对外交接未经核验 |
| `replay` | 7/15 | 13/15 | 既有回执按原检查键复用，另一保留例中基线不稳定。候选丢失部分授权引用，Host 判定证据不足 |
| `separate` | 7/15 | 11/15 | 显式区分无旧回执与无来源后，候选三次复用均正确，仍误报普通编号并遗漏来源。基线的旧回执复用不稳定，Host 判定证据不足 |

五轮合计 127 份不同运行的测量。后四轮在同一隔离项目，已逐次核对生成方法的分析师实例、封存交付和反馈归属。没有项目采用决定，在途旧版冻结和 B 后继使用尚未实证。不得把评审通过前的评分、隔离的分析师实例或合成样例作为 B 使用证据。

私有目录 `target/domain-onboarding/e2-live-2026121603/` 保留原记录。摘要见 `target/domain-onboarding/service-round-20261216/p3/E2-observed.json`，SHA-256 为 `9090d617bd1c75a2e9f50f65de9caad80d71f7fa1f3b09657e523565313ed84c`。独立 Host 已正常退出，`p3/e2-host-03.log` 记录测试 GLM 绑定和会话凭据副本清理完成。

## 仅局部检查

以下检查不会启动实证 Host，不提供 A、B 或 E2 正式结果。

```sh
cargo test --locked -p devdesk-host --bin devdesk-host domains::handoff::contract
cargo test --locked -p devdesk-host --bin devdesk-host domains::delegation::service
node --test tests/entrypoints/software_internal_services.mjs tests/entrypoints/domain_delivery_evidence.mjs
python3 tests/live/domain_onboarding/joint_service_tests.py
```
