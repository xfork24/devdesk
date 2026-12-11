# P5a 团队主管生成与改进工作流

[原始验收方案与输入](acceptance/README.md)

## 试点条件

隔离项目安装从软件开发包抽取的最小包，复用团队主管 Role `software-development.role-team-manager:2`、Agent `software-development.agent-gpt-6-2-sol-team-manager:11`、Capability `software-development.capability-team-manager-gpt-6-2-sol-codex:8` 及其已有 Skill。真实 Codex Harness 执行主管会话。包中没有 Workflow 或 Standard 入口，项目启动前没有已选工作配置。主管获得验收要求、不可变 Spec、受托项目范围和现有工具契约，从空白定义初版。 [试点包构建](../../../tests/fixtures/p5a/build.mjs) · [验收入口](../../../tests/live/p5a_team_manager.py)

领域 Worker 实现固定的发布证据试点。缓存回执的被测版本为 `candidate-16`，待验收版本为 `candidate-17`。核验工具要求回执对应当前候选且已通过。复验工具依据当前候选工件重新生成证据。两轮的最终裁决均由同一核验工具依据同一 Spec 产生。 [Worker 实现](../../../tests/fixtures/p5a/worker.mjs)

## 2026-12-11 验收

在同一项目中，两个真实 Codex 会话使用同一个 Team Manager 定义。主管在两轮中均通过原生工具预演、发布并启动确切 Workflow 修订。验收程序提供任务、转交初版失败事实，并按 Host 的租约规则交接主管控制器。工作流定义、发布、派发与结束由主管发起。

| 修订 | 主管定义的流程 | 实际执行与验收 |
|---|---|---|
| `software-development.p5a.project-release:1` | 读缓存回执 → 核验当前候选 | 核验拒绝了旧候选回执。主管请求核对，Host 以原调用确认未产生副作用，随后按主管请求结束该轮。失败原因及原执行保留。 |
| `software-development.p5a.project-release:2` | 读缓存回执 → 对当前候选复验 → 用同一工具核验 | 三步完成。封存的 `software-development.p5a.verified:1` 交付确认 `candidate-17` 通过。后继执行完成后，仍可读取初版及其失败。 |

使用同一 Host 制品和领域包在第二个空白项目完整复跑，重现初版拒绝，后继核验再次通过。保留了首次验收的不可变定义、两轮运行 ID、冻结配置、主管原生工具调用、初版失败和后继交付，以及复跑的项目、失败和交付回执。完整会话和 Host 原始记录在本机 `review/architecture-quality-governance/p5a/acceptance/` 和 `review/architecture-quality-governance/p5a/recheck/`。 [初版定义](p5a-evidence/workflow-v1.json) · [后继版定义](p5a-evidence/workflow-v2.json) · [验收回执](p5a-evidence/receipts.json)

该次验收覆盖一次基于失败事实的改进闭环。试点候选与测试工件为可重复生成的本地夹具。

## 真实仓库验收

仓库试点复用正式软件开发包的 Feature 和 Task 交付流程，并将两种证据路径发布为两个仓库试点修订。改进版在打开 PR 后针对实际合并候选运行回归，并在步骤完成时核对测试回执的候选 SHA 和发布回执的候选 SHA 一致。初版复用源提交作为末次测试的目标。两个修订继续使用原有的合入证据规则和人工确认。 [试点运行器](../../../tests/live/p5a_repository_delivery.py) · [双视口验收](../../../tests/live/p5a_page_acceptance.mjs)

从 `xfork24/devdesk-project-2` 的 `main` 建立 `codex/p5a-delivery-20261211` 专用集成分支，在该分支添加两条已有页面行为的基线回归。验证采用真实 Codex Team Manager 与 Docker 测试，目标分支保留在工作配置中。 [测试仓库](https://github.com/xfork24/devdesk-project-2) · [验收分支](https://github.com/xfork24/devdesk-project-2/tree/codex/p5a-delivery-20261211)

仓库版由验收脚本从 Feature v17 派生，团队主管负责实际交付。主管自行生成初版并从失败证据改进的证据来自上面的无预置 Workflow 试点。真实仓库采用的两个修订仍需单独验证由主管生成和改进的路径。

仓库改进版的独立保留任务已启动并暂停，回退初版的实际启动尚待验收。先按 P5 闭环合同配置正式 Agent 能力和两种反馈入口，再运行用于产品验收的真实仓库场景。 [三类 Agent 的闭环合同](RSI.md)

### 第一次真实交付

欢迎页正文通过真实 Feature 和一个 Task 交付。独立测试在原页面因缺少正文失败，在实现提交以同一组冻结断言通过。Task 和 Feature 两层的源提交回归与候选回归均为 2 项通过。Feature 测试、Chromium 双视口复查和实际合入指向同一候选 `fb319c0397699638c101d8ea335fb349ea2aec65`。该候选是专用分支发布策略认可的 PR 头提交。由操作者按用户授权核对四次人工门禁，主管通过原生工具推进余下步骤。 [Task PR #5](https://github.com/xfork24/devdesk-project-2/pull/5) · [Feature PR #6](https://github.com/xfork24/devdesk-project-2/pull/6)

代码评审曾因容器缺少浏览器中断。验收操作者用宿主 Chromium 验证确切提交，把脚本和回执封存为本流程材料，由主管转交原评审。首次 PR 发布也曾因本机发布策略未登记而被拒绝，登记限定仓库、确切分支与实际 GitHub 账号后，主管按原结果恢复发布。两处原始失败与恢复记录均留存在本机 `review/architecture-quality-governance/p5a/repository/delivery/`。该目录还保留 `repository-delivery-audit.json`、候选测试、浏览器和审批回执。

## DevDesk 产品闭环试点

团队主管的改进 Agent 采用版本化 Capability，默认绑定 `builtin-harness-codex-managed:2` 与 `builtin-model-gpt-6-2-sol-high:1`，使用专门的 Skill、提案 Delivery 和 Spec。项目可登记其他 Agent 修订或提案、反馈 Workflow 修订，并验证新 Agent 具备项目要求的 Skill。普通软件交付的默认团队主管配置继续由软件开发包发布的选择管理。 [提案 Agent](../../../plugins/software-development/catalog/agents/builtin-agent-workflow-improvement-gpt-6-2-sol-codex-v1.json) · [提案 Workflow](../../../plugins/software-development/catalog/workflows/builtin-workflow-improvement-proposal-v1.json)

项目操作员用 `workflow.improvement.configure` 明确选择基线、可改的工具参数及允许值、原问题和保留任务的输入及产物断言、提案与反馈流程、尝试上限。首次策略的 `expected_revision` 为 `0`；随后读取 `query.workflow_improvement` 返回的策略修订。当前自动采用试点面向直接选择 Workflow 的项目。绑定 Standard 的项目需要独立验证 Standard 与新入口的版本选择。 [项目策略与来源接入](../../../crates/core/src/workflow/improvement/intake.rs)

- **失败入口。** Host 在提交由项目策略命中的失败时同时登记改进请求，并保存原执行、步骤、输入摘要和失败回执。未知副作用继续走原流程核对。
- **对话入口。** 在当前项目的角色讨论中引用 Agent 经验，打开策略绑定的改进 Agent，再使用「发送为流程改进反馈」。对话和请求一起持久化。改进请求仅接受本项目相同角色下可核对的快照。
- **验收与采用。** Agent 提交结构化候选，Host 核对确切基线及参数范围。独立的产物断言验证实际执行的候选。拒绝后续轮使用原始反馈与拒绝回执。通过后沿用项目配置采用接口的校验，在后继执行读取实际选择并检查结果。最后由原 Agent 的后继反馈流程提交回执。 [版本与反馈](../../../crates/core/src/workflow/improvement/driving.rs)

真实仓库入口 `tests/live/p5a_improvement.py` 使用既有验收分支的 Git 提交，运行正式 Docker 回归和结果比对，逐轮收集实际回执。旧的仓库完整交付和此处的自动改进验收各有自己的运行记录。 [产品验收运行器](../../../tests/live/p5a_improvement.py)

### 真实仓库闭环结果

在 `xfork24/devdesk-project-2` 的 `codex/p5a-delivery-20261211` 分支，实际 Git 提交为 `fb319c0397699638c101d8ea335fb349ea2aec65`。初版的 Docker 回归通过 2 项，但后续比较步骤从输入取到旧提交，因此被只读 Worker 拒绝。DevDesk 随失败登记请求，主管按冻结证据提出改用 `/current`，平台独立验证原失败输入与保留输入。随后从 Agent 经验提交人机反馈，主管提出改用 `/authoritative`。两轮均由 DevDesk 采用确切候选，各自再启动一次新配置，并由原提案 Agent 接收实际结果。六次候选验证和实际使用都针对同一确切提交，Docker 回归各通过 2 项。 [真实仓库闭环回执](p5a-evidence/native-repository.json)

另一轮以对话建议测试拒绝回路。第一候选用 `/cached`，通过原输入但未通过保留输入。DevDesk 记录拒绝并给主管下一轮，主管提交 `/current` 后通过并完成采用和反馈。在先前运行中，Host 重启后接续已保留的候选与独立验证回执并完成采用。实际回退启动初版后，旧提交比对再次报出预期的不匹配，旧执行仍可按原修订读取。Web 端用 Chromium 引用真实经验并点击「发送为流程改进反馈」，Host 返回带来源的请求回执。 [反馈、回退和重启回执](p5a-evidence/native-repository.json)

本轮使用真实仓库的回归和证据比对 Workflow 验收自动改进。完整 Feature/Task 交付及基于 Standard 的采用仍以单独的交付验收为准。原始数据在本机 `review/architecture-quality-governance/p5a/native-closure-06/`，拒绝和重启证据在 `review/architecture-quality-governance/p5a/native-closure-05/`。

## 冷启动修正

- 项目没有工作流时，从项目所属的已启用领域包解析主管角色。旧有核心默认角色继续服务无领域主管声明的项目。
- 主管的配置写入权限按项目所属领域的主管身份重验，并保留原有项目范围、原生调用、会话租约和预演摘要校验。
- 主管通过原生 `workflow.start` 创建工作入口时，在此前没有采用调度配置的项目中将首个根实例绑定到当前主管。已显式采用的调度方式仍按原配置解析。

Rust Release 验证通过 314 项，8 项按现有设置跳过。分层检查、Rust 格式、文档链接与试点夹具的重复拒绝和复验检查通过。

## 复跑

需要已构建的 Web Core、可用的 Docker 与 Codex 登录。运行器启动独立的本机 Host 和临时数据集，将当前登录材料仅用于该数据集，并在 Host 停止后清理临时目录。传入一个新证据目录保留每次执行的输出。

```bash
out="$PWD/review/architecture-quality-governance/p5a-recheck"
export DEVDESK_PYTHON="$PWD/.venv/bin/python"
cargo build --locked --release -p devdesk-host
node tests/fixtures/p5a/build.mjs "$out/pilot"
node sdk/domain/cli/devdesk-domain.mjs build "$out/pilot" --out "$out/pilot.zip"
"$DEVDESK_PYTHON" tests/live/p5a_team_manager.py \
  --host target/release/devdesk-host \
  --codex-auth-source "$HOME/.codex/auth.json" \
  --archive "$out/pilot.zip" --output "$out/acceptance"
```
