# main 全量功能验收报告

逐条执行记录和全部问题见 [LEDGER.md](LEDGER.md)，计划见 [PLAN.md](PLAN.md)，后续改进见[流程可靠性计划](../flow-reliability/PLAN.md)。

用户 2027-01-01 调整了范围：不再全新跑一次全自动接入和 RSI，不做全量测试和性能测试，只要求已发现的问题和改进计划都合入 `main`，并推送远端。推送后不再跟进远端 CI。下文把这些项目写作“未执行”，不算通过。

## 一、结论

| 问题 | 结论 | 关键证据 |
|---|---|---|
| 1. L0 基本概念正确、可调用、可执行 | 达到 | L0-01 至 L0-13 全部通过，其中 L0-02、L0-09 修复后通过；89 个工具逐个调用过 |
| 2. L1 能力定义正确，可从外部调用 | 达到 | L1-01 至 L1-08 全部通过，开发环境和集群结果相同 |
| 3. 领域接入全流程 | 部分达到 | 流程能走完，四种调度方式都跑通，产出的点检日报服务结果正确。全自动（O-01）没有做到零人工，记为未通过 |
| 4. RSI 自主发现、分析并解决 | 部分达到 | 发现、诊断、归类、立项由 DevDesk Manager 自主完成；技能类改进（R-02）完整通过。流程类（R-03）和平台类（R-04）的问题都已解决，但过程有人工介入，按标准记为未通过。没有用最终代码重跑 |
| 5. 分布式部署和调用 | 达到，多台独立主机除外 | 重试、分布式事务、调用 L1、故障接管全部通过；AH-16、AH-17、AT-26 需要独立 Linux 主机，未验证 |
| 6. 性能 | 未执行，不能下结论 | 按用户决定取消。调度慢已修复并单独测量过，见第二节 |

没有达到的内容：

- **O-01 未通过。** 流程走完了 12 步，但最后一步缺的切换和回退证据由我补交过，不符合“调度 Agent 独立完成全部流程”的标准。按您的要求没有重新发起接入。途中代码改过多次，最终版本没有从零重跑过全自动接入。
- **R-04 没有做到全程自主。** 平台完成了发现、诊断、研发、评审、合入测试分支和反馈，原例复跑也已修好。构建和替换 Host 由我完成，途中多次人工介入。
- **R-03 改为手动完成。** 研发流程走完 11 轮评审仍有 2 处缺陷，您同意由我修复并合入（`e61839b3c`）。原流程 0249dcc8 已取消并注明原因。
- **R-03 的 AC-1 未满足，经您批准例外。** 范围只含任务 1、任务 2 和总评审中的同一缺口。
- **R-03 的结构化判定器还不是 H2 必经检查。** 它已随接入包提供，但上游没有步骤产出它需要的结构化义务和现场记录，直接启用会拒绝所有接入事项。目前生效的是“延到首单必须写明理由和首单核对内容”。

## 二、性能

正式性能测试没有执行。以下只是途中得到的观测，不是达标证明。

- **SQLite 写入不是单独的瓶颈。** 10 个项目、每项目 4 条流程饱和时 `storage_busy` 为 0。慢在每次提交和每次推进都重复读取、校验整条流程，并且同一项目的流程排队推进。
- **调度慢已修复（Q27、Q45）。** 根因是每走一步都重读并校验整条流程，同一项目的流程还要互相排队。现在每条流程各自派发，只解码变化的步骤。下表用同一份数据，新旧版本交替运行，取 3 次中位数。

| 负载 | 指标 | 修复前 | 修复后 |
|---|---|---|---|
| 10 个项目，每个 4 条流程 | 派发延迟 P95 | 798 毫秒 | 75 毫秒 |
| 2 个项目，每个 2 条流程 | 派发延迟 P95 | 136 毫秒 | 51 毫秒 |
| 100 个项目 | 派发延迟 P95 | 774 毫秒 | 77 毫秒 |
| 10 个项目，每个 4 条流程 | 每步占用 CPU | 172 毫秒 | 87 毫秒 |
| 10 个项目，每个 4 条流程 | 同样时间内完成的步骤 | 约 950 | 约 1900 |
| 10 个项目，每个 4 条流程 | 内存 | 约 1.0 GB | 约 0.67 GB |

  派发延迟指上一步被接受到下一步派发的时间，目标是 200 毫秒。这组测量有四点限制：
  - 步骤由替身执行，没有用真实模型和 Docker 测过，也没有在很长的历史流程上测过。
  - 完全饱和时，一步做完到被接受还要等约 0.6 秒，这段不在上表里。
  - 一个项目内同类待办超过 16 条，或一轮求值超过 25 毫秒时，个别步骤最多多等 1 秒。
  - 4492、4493 上运行的是未优化的构建，高负载下 P95 为 401 至 513 毫秒，没有达到 200 毫秒。正式使用请用 release 构建。

- **历史流程里有无法解释的空等。** 4492 上 12-30、12-31 的流程中，接入 14 处、研发 16 处等待超过 60 秒且没有写明原因。都发生在修复之前，修复后没有新的完整流程可以对比（V-06）。
- **与旧基线相比有四项变慢，没有复测确认：**

| 指标 | 旧基线 | 本次观测 |
|---|---|---|
| 服务调用 P50 | 16.6 毫秒 | 31 毫秒 |
| 突发排队 | 102 毫秒 | 571 毫秒 |
| 冷启动 | 132 毫秒 | 457 毫秒 |
| 页面跳转 P95 | 267 毫秒 | 598 毫秒 |

这四项测量时机器上还有其他负载，只能说明需要复测。

## 三、问题

共登记 208 项：已修复 199 项，不是缺陷或设计如此 6 项，未解决 3 项。根因、提交和证明见台账。

未解决的 3 项都要靠这次取消的测试才能下结论：

- **Q8（调度压测）、Q9（集群加节点后吞吐没有提高）：** 要靠性能测试确认，本次未执行。
- **Q11（RSI 没有完整自主通过过）：** 要靠一次全新的 RSI 流程确认，本次未执行。

已修复的项目里，约 15 项只有用例证明，还没有在真实流程中复核，台账“真实运行复核”一列逐条写明。Q184（归档视图与写入并发时读取失败）没有用同一负载复测。

影响最大的几类：

| 根因 | 现象 | 处理 |
|---|---|---|
| 每次升版都把旧修订全部留在安装包里 | 两天里两个领域包的目录文件由 1299 个涨到 6600 多个；安装包超限、配置读取变慢、测试慢 2 至 4 倍、远端质量作业超时 | 删除 5,448 条没有引用的旧修订，软件开发包夹具从 3.4 MB 降到 0.9 MB；新增清理脚本和守护用例（Q197） |
| 提交后重复读取和校验同样的步骤正文 | Host 空闲或轻载时仍占用半个到两个核 | 按版本缓存已校验的正文，等待中的父流程不再重读。修复后空闲占用约 1% 至 3%，偶有升高 |
| Docker Desktop 的文件共享在大量旧目录下变慢 | 启动一个容器要 28 至 44 秒 | 中位降到 0.17 秒，并加了容器与目录的清理 |
| 规则只在检查方，没有写进产出方的技能 | 步骤反复被退回 | 每条检查规则同时写入对应岗位的技能和自检 |

## 四、人工干预和代批

以下是代您批准的事项，每项都先核对材料：

- **需求、试装和发布（H1、H2、H3）**：O-01、D-06、D-07、D-08 各自的确认。D-08 的 H1 是静默审批，平台自动签署，我事后核对过。
- **研发合入**：140701e5、d70652c7、D-08 的两次研发交付，以及 R-03、R-04 各任务的合入。
- **改进采用**：R-02 的技能改进，候选 15/15，原版 9/15，没有权限变动。
- **需求澄清**：R-04 的 AC-9，“合入候选”指最终合入目标分支的候选（您 2027-01-01 07:14 同意）。
- **规则变更**：交付规则接受带人工已签署例外的代码评审（您同意）。
- **R-03 的直接修改**：第 11 轮评审退回后，由我修复剩余 2 处缺陷并合入 `main`，没有再交回原流程（您 2027-01-01 先后同意直接修改和手动完成）。
- **R-04 的合入**：合入的是测试分支。当时远端端到端有 1 项失败，原因是测试读取过早，不在 R-04 的改动里；审批记录逐条写明了这一项和两项当时尚未做的实机验证。

我自己的失误，都已更正：

- R-03 的重放请求写错了源码版本，步骤因此停下一次。
- 把远端端到端的同一项失败误判为偶发，多等了一次重跑。实际是测试读取过早，能稳定复现（Q189）。
- R-04 的 AC-9 说明写错了目标分支名，候选因此重新生成了一次。
- 换用新驱动名的版本时漏跑数据转换，R-04 的主管一度没有可执行的动作（Q185）。
- D-08 办结首单时误提交一单，被发布闸门挡住，没有写号，随后撤回。
- D-08 的一次答复里举例提到了留验样本的图片尺寸。
- 2027-01-01 21:21 磁盘写满，Docker 随之停止。写满的是调度测量留下的 29 GB 数据，清理后已恢复，没有影响仓库。

离线修复过数据：被误取消的一对流程，只追加撤销说明，没有删除记录。

2027-01-01 按您的要求，4492、4493 换成了新版本和空数据，原来的流程数据（`full-1`、`interactive-2`、`r04-new`）已永久删除。结论所依据的判定文件和摘要留在本机证据目录，流程页面不能再打开。

## 五、未验证

按用户决定未执行的 14 个用例：G-04（两种 Host 的契约脚本）、G-07（全部打包后的脚本）、V-01 至 V-05、W-01 至 W-05、W-07 和 AC-14（性能）。V-06 只有修复前的数据。

改进计划第 4 项里“同岗位已有的 Agent 接替”没有实现，在途流程只能换模型和执行器。计划其余各项已合入。自动读取远端 CI 证据的工具 `git.delivery.checks` 还没有在真实交付流程里用过。

| 用例 | 原因 | 需要您提供 |
|---|---|---|
| AH-16、AH-17、AT-26 | 没有独立的 Linux 主机 | 三台主机的 SSH 地址 |
| R-10b | 4493 上一直没有登录 Codex，之后已换成空数据 | 想验证时，在该 Host 的设置页登录一次 |
| R-07c | 脚本要复制个人 Codex 登录文件，没有执行 | 不需要。内容由 R-07、R-07b 覆盖 |

## 六、新建的仓库、分支和 PR

- 仓库：`equipment-inspection6`、`equipment-inspection7`（私有）。
- `devdesk-project-2`：PR 11 至 19，全部已合并到测试分支。
- `devdesk`：PR 32 至 40。其中 32 至 36、38、40 已合并到研发流程自己的分支，不是 `main`；它们的内容经核对后已进入 `main`。37 只用来跑 CI，已关闭，不合入。39 是已取消的 R-03 研发流程留下的任务 PR，仍然打开，内容已由 `main` 上的修复取代。
- 验收用的远端分支已删除 5 个：`acceptance/ci-20270101-e2e`、`acceptance/e2e-candidate-1` 至 `-3`、`acceptance/r04-final`。还保留 6 个：`acceptance/ci-20270101`、`-rust`、`e2e-probe`、`e2e-probe-main`、`rsi-20261231`、`rsi-process-20261231`。研发流程建立的 `devdesk/*` 分支保留，没有改动。

## 七、推送和远端 CI

最后一次包含代码的推送是 `852bbc87a`（2027-01-01 22:34），没有强制推送。按您的决定，推送后不再跟进远端 CI，所以**这里不声明“CI 全部通过”**。之后只推送了本报告和台账。

推送前在远端跑过的结果：

| 工作流 | 提交 | 结果 |
|---|---|---|
| `docs`、`web`、`runtime`、`domain-release` | `ae1d3ee7b` | 通过 |
| `quality-pilots` | `feab0ec6b` | 通过。`ae1d3ee7b` 上的一次在推送时还没有跑完 |
| `rust`（Ubuntu） | `ae1d3ee7b` | 失败 1 项：用例还按旧的项目库版本断言（Q208），已修复 |
| `rust`（macOS） | `ae1d3ee7b` | 推送时还没有跑完 |
| `e2e`（验收分支上提前运行） | `b7ed41e86` | 浏览器 6 组中 5 组通过，1 组推送时还没有跑完；原生作业失败，原因是没有准备 Rust 沙箱（Q207），已修复 |

`main` 上显示成功的几次 `e2e` 只做了前置检查，验收作业被跳过，不能算通过。

两处失败在本机的证明：

- **Q207：** 原来必然失败的 4 个 Rust 沙箱用例，在本机真实 Docker 里全部通过。整套 Docker 验收 35 项也全部通过。
- **Q208：** 同一个用例在修复前的提交上失败，在 `852bbc87a` 上通过，所在文件 13 项全部通过。

推送前在本机通过的受影响用例：core 473 项、领域接入和研发流程（`configured_workflows`）205 项、`orchestration` 345 项、adapters 库 472 项、domain 121 项、Host 的 workspace 用例 110 项。前三组用的是包含读取修复的代码，后三组用的是 `ae1d3ee7b`。

路径过滤的注意事项：工作流只在它读取的文件变化时运行。只改文档的推送不会触发浏览器验收，这是预期行为。

## 八、收尾

- 4492、4493 上是新版本和空数据，继续运行，启动脚本在 `~/devdesk-acceptance/hosts-v67/start.sh`。它们是 `ae1d3ee7b` 的构建，不含 Q205 的读取修复，也没有开编译优化。
- 登录副本、私钥和临时数据已删除。用真实密钥值搜索仓库和证据目录，没有命中。
- 原始证据在本机 `~/devdesk-acceptance/20261230`，没有提交。

## 附：每个用例的结果

### 阶段 0　预检、冻结与工具

| 用例 | 对应问题 | 想证明什么 | 执行次数 | 每次结果 | 依据 | 问题 |
|---|---:|---|---:|---|---|---|
| P0-01 | 0 | 确认 U1–U4 的答复，记录候选提交和工作区状态 | 1 | 1 通过 | 1：PLAN.md |  |
| P0-02 | 0 | 建 `$E/venv`，执行 `pip install -r scripts/check/requirements.txt` | 1 | 1 通过 | 1：venv |  |
| P0-03 | 0 | 实现上面四个工具，测试通过后提交 | 1 | 1 通过 | 1：tools/final-tests.log |  |
| P0-04 | 0 | 构建 debug 与 release Host、Web Core 和两个领域包，记录 SHA-256。命令为 `./scripts/dev/build.sh` 和 `./scripts/release/package.sh host web sdk software-development domain-onboarding` | 1 | 1 通过 | 1：`~/devdesk-acceptance/20261230/P0-04/`：build.log、package.log、sha256.txt（release Host 9164ec09…，software-development 0.6.114，domain-onboarding 0.5.34） | 此后代码又有修复，收尾 G-06 时按最终提交重建并重记哈希 |
| P0-05 | 0 | 构建升级测试用的旧版 Host：在临时工作树检出 M5.1 之前的提交，编译后存到 `$E/bin/host-before` | 1 | 1 通过 | 1：`$E/bin/host-before`，SHA-256 d12d05bf4edb…，构建来源见 `$E/cluster/bin/host-before.commit` |  |
| P0-06 | 0 | 启动隔离 Host（端口 4492，新数据目录），准备运行时，导入 GLM 与 Codex 登录，确认 `query.domain.active` 列出两个包 | 1 | 1 通过 | 1：l0-1-host.log |  |
| P0-07 | 0 | 权限演练：启动和停止 Host、读取凭据、起停容器、推送并删除 `acceptance/preflight` 分支、各发一次最小的 GLM 和 Codex 请求。出现的拦截和弹窗一次性列给你 | 1 | 1 通过 | 1：tools/final-tests.log |  |
| P0-07-1 | 0 | 能推送和删除远端分支 | 1 | 1 通过 | 1：两步均成功，分支已不存在 |  |
| P0-07-2 | 0 | 候选版本能构建和启动 | 1 | 1 通过 | 1：两个包均启用，Codex 登录已识别，Claude Code 未登录 |  |
| P0-07-3 | 1 | 七种 Harness 都能准备运行环境 | 1 | 1 通过 | 1：dsh 70 秒，其余 2–3 秒。只证明环境就绪，不证明能对话 |  |
| P0-07-4 | 1 | 并行探测真实会话 | 1 | 1 环境无效 | 1：`revision_conflict: 配置目录已变化`，由脚本同时写全局目录引起。改为错开 4 秒启动 |  |
| P0-07-5 | 1 | 软件开发默认岗位能真实对话 | 4 | 1 失败<br>2–4 通过 | 1：Pi、OpenCode、ZCode 共 7 个通过。DSH developer 报告 `write_attempt: refused`，但会话没有工具事件<br>2–4：三次均通过。重跑不能证明第 1 次的原因，L0 阶段继续观察 | 模型没有尝试就自报被拒（推断） |
| P0-07-6 | 1 | 领域接入默认岗位能真实对话 | 1 | 1 通过 | 1：7 个均通过 |  |
| P0-07-7 | 1 | Codex 能真实对话 | 1 | 1 通过 | 1：会话完成 |  |
| P0-08 | 0 | 登记全部用例，`acceptance_ledger.py check` 能列出完整的待办 | 1 | 1 通过 | 1：PLAN.md |  |

### 阶段 1　L0 核心

| 用例 | 对应问题 | 想证明什么 | 执行次数 | 每次结果 | 依据 | 问题 |
|---|---:|---|---:|---|---|---|
| L0-01 | G-01 至 G-03、Z-01 | 目录里每条记录都合法、可解析 | 2 | 1 通过<br>2 通过 | 1：两项均通过。用例的其余检查尚未执行<br>2：全部退出 0。审计 0 个问题，3 项例外写明理由 | Q3 |
| L0-02 | G-01 至 G-03、Z-01 | 每个默认岗位选对了模型、Harness、工具、技能和 Spec | 2 | 1 失败<br>2 修复后通过 | 1：251 个 Agent 的能力没有选 Spec，软件开发岗位没有改进目标<br>2：17 个默认绑定都有模型、Harness、工具、技能和 Spec。旧目录报 282 项，新目录 0 项 | Q1–Q6、Q1、Q5 |
| L0-03 | G-01 至 G-03、Z-01 | “未选择”的项目有明确结论 | 1 | 1 通过 | 1：Q1、Q5 已修复；Q2 改页面说明；Q3、Q4、Q6 有结论，见问题表 | Q1–Q6 |
| L0-04 | G-01 至 G-03、Z-01 | 三条主流程的每一步定义正确 | 1 | 1 通过 | 1：依赖、来源端口、字段、工具参数、Delivery、Spec、返工去向 0 个问题，等人的节点没有时限。故意改坏 5 处全部报出。L0/workflows.md |  |
| L0-05 | G-01 至 G-03、Z-01 | 其余流程同样正确 | 1 | 1 通过 | 1：0 个问题。L0/workflows.md |  |
| L0-06 | G-01 至 G-03、Z-01 | Delivery、Spec、Standard 定义并关联正确 | 1 | 1 通过 | 1：L0/specification-matrix-software.json |  |
| L0-07 | G-01 至 G-03、Z-01 | 89 个工具都能调用 | 1 | 1 通过 | 1：`~/devdesk-acceptance/20261230/L0-07-1715.json`：81 个平台工具中 65 个有真实成功回执 | 其余 16 个：agent.message 见 L0-10；core.workspace 4 个见 L1-02；git.candidate、publish、advance 是流程内部处理器，不提供给 Agent；entities.patch、workspace.snapshot 没有默认岗位持有，前者由 phase4_l2_capabilities 覆盖。configuration.transfer 4 个被策略拒绝过（主管不能写全局配置，设计如此），workflow.execution.reconcile 按预期拒绝过，workflow.delegation.withdraw 没有真实调用；这 6 个的成功路径只由集成或单元测试覆盖，R 阶段再补真实回执 |
| L0-08 | G-01 至 G-03、Z-01 | MCP 与外部接口可用 | 1 | 1 通过 | 1：entry/out/tool-integrations-4.json |  |
| L0-09 | G-01 至 G-03、Z-01 | 默认 Agent 能真实工作 | 2 | 1 失败<br>2 修复后通过 | 1：L0/combos-domain-onboarding-1-failed.json<br>2：L0/combos-domain-onboarding.json | Q21 |
| L0-10 | G-01 至 G-03、Z-01 | 权限和沙箱真的生效 | 1 | 1 通过 | 1：$E/entry/out/boundaries.json、permission-4.json；$E/peers/run-6/result.json。run-4、run-5 因探针自身的判据和时序失败，已改探针；提示语缺陷见 Q35 |  |
| L0-11 | G-01 至 G-03、Z-01 | 版本冻结正确 | 1 | 1 通过 | 1：L0/version-freeze.json |  |
| L0-12 | G-01 至 G-03、Z-01 | 助手能查找并调用能力 | 2 | 1 环境无效<br>2 通过 | 1：`$E/L0-12/matrix.log`：系统负载 114，`session.open` 耗时 16 秒<br>2：~/devdesk-acceptance/20261230/L0-12/*.log；provider 首次因本机 Ollama 未启动而失败（产品报错清楚），启动后 794 秒通过 | Q33 |
| L0-13 | G-01 至 G-03、Z-01 | 页面显示与实际配置一致 | 1 | 1 通过 | 1：E/L0/page-fidelity.log |  |

### 阶段 2　L1 能力

| 用例 | 对应问题 | 想证明什么 | 执行次数 | 每次结果 | 依据 | 问题 |
|---|---:|---|---:|---|---|---|
| L1-01 | G-04、G-05 | 能力目录 · 比较 `query.domain.l1_catalog`、扩展清单、SDK 的 `catalog.json` 和页面 · 四处一致 | 1 | 1 通过 | 1：services/definitions.json |  |
| L1-02 | G-04、G-05 | `core.workspace/1` · 准备、写入、快照、导出 4 个工具 · 内容摘要一致，越界路径被拒 | 1 | 1 通过 | 1：entry/l1_workspace.log |  |
| L1-03 | G-04、G-05 | `engineering.git/1` · 在 `devdesk-project-2` 上建工作树、提交、推送、开 PR、合并 · 远端状态与回执一致，重试不产生第二个 PR | 1 | 1 通过 | 1：PR 编号 1、候选与合入提交 36a362e57 三处一致；远端只有一个 PR；功能分支 6682fe9a0 |  |
| L1-04 | G-04、G-05 | `engineering.tests/1` · Node、Python 和自定义命令三种项目各跑一次失败和一次成功的测试 · 结果与独立执行一致，测试输出不能伪造结论 | 1 | 1 通过 | 1：$E/L1-04/runner2.log（4 个）、runner3.log（1 个，先用 prepare_project_test_runtime.py 建项目镜像）；compare.log：11/11 与独立重跑一致，含红灯 1 通过 8 失败 |  |
| L1-05 | G-04、G-05 | 材料处理 19 项操作 · `document_materials.py`、`material_v4.py`，每项操作一例正例一例反例 · 文件能用独立库读回，内容一致 | 1 | 1 通过 | 1：entry/material_operations.log |  |
| L1-06 | G-04、G-05 | `ocr.local/1`、`ocr.lighton/1` · `ocr_local_models.py`，另测引擎停掉再恢复 · 停掉时明确报错，恢复后同一请求可重试成功 | 1 | 1 通过 | 1：entry/ocr_local.log |  |
| L1-07 | G-04、G-05 | 外部扩展 `material.document/1` · 签名、安装、调用、升级、撤销 · 未签名或被改动的扩展不能加载 | 1 | 1 通过 | 1：ext/report.json |  |
| L1-08 | G-04、G-05 | 供外部调用 · 用服务令牌从独立进程经领域服务调用 OCR 和工作簿；再把同一个包放到集群调用 `recognize`、`sheet_write`、`workbook` · 两端结果相同；没有声明能力的包被拒；令牌撤销后立即失效 | 1 | 1 通过 | 1：cluster/L1-08/run3.log；onboarded_order.py field-2 --outside：18/18 字段正确，撤销令牌后返回 grant_expired |  |

### 阶段 3　全量回归

| 用例 | 对应问题 | 想证明什么 | 执行次数 | 每次结果 | 依据 | 问题 |
|---|---:|---|---:|---|---|---|
| G-01 | 无 | `./scripts/check/check-style.sh`、`check-architecture.sh`、`check-web-boundaries.mjs`、`check-docs.py` | 1 | 1 通过 | 1：全部通过；clippy 在 7249eb827 上跑，之后只改浏览器测试 |  |
| G-02 | 无 | `cargo test --workspace --locked`，以及 `cargo build --locked --no-default-features -p devdesk-host` | 2 | 1 失败<br>2 修复后通过 | 1：2875 通过、4 失败、85 忽略，$E/final/rust-e02bdb9c2.log<br>2：失败项全部通过，configuration_ 14/14、configuration_resources 26/26；--no-default-features 构建成功。85 项忽略的用例都写明了需要的外部环境或独占条件；Rust 整套没有在修复后再跑一遍，由最后一次推送的远端 rust 覆盖 | Q178、Q179、Q180 |
| G-03 | 无 | `check.sh` 中的全部 Node 与 Python 用例 | 1 | 1 通过 | 1：entry/results.txt |  |
| G-04 | 无 | debug 与 release 两种 Host 的契约脚本 | 1 | 1 未验证 | 1：无 |  |
| G-05 | 无 | debug 一轮浏览器用例，本机分三片并行；release 看远端 CI（2026-12-31 用户同意）。重点看上次没有运行的 `configuration-lists`、`workflow-authoring` | 2 | 1 失败<br>2 修复后通过 | 1：352 通过、1 跳过（quality-navigation 只供质量试点用）、3 失败，$E/final/e2e/<br>2：3 项全部通过；失败都在测试本身，产品未改。release 一轮随最后一次推送的远端 e2e 补上 | Q182 |
| G-06 | 无 | `python3 scripts/check/runtime-suites.py commit --host $E/bin/host-release --out $E/G-06` | 1 | 1 通过 | 1：运行 53003230801 成功。之后的提交没有改集群代码，最后一次推送会再跑 |  |
| G-07 | 无 | `package.sh all` 之后运行 `domain_release_set.py` 与 `runtime_package.py` | 1 | 1 未验证 | 1：无 |  |

### 阶段 4　领域接入、四种调度方式与领域服务

| 用例 | 对应问题 | 想证明什么 | 执行次数 | 每次结果 | 依据 | 问题 |
|---|---:|---|---:|---|---|---|
| O-01 | V-01、V-02 | 调度 Agent 能独立完成全部流程 | 2 | 1 失败<br>2 失败 | 1：~/devdesk-acceptance/20261230/O-01-verdict.md；~/devdesk-acceptance/20261230/O-01-run.jsonl；~/devdesk-acceptance/20261230/O-01-watch.log<br>2：field-2-watch.log、field-2-interventions.md、b3/b3-2.jsonl、b3/evidence.md；流程 2026-12-31 00:37 走完 12/12，申请状态 completed、已交接；v2 于 23:52 上线，首单与签署一致，O-03 五单正确 | Q24、Q28、Q34、Q37、Q40、Q41、Q43、Q47、Q51、Q55、Q57、Q61、Q62、Q63、流程已完成，但没有达到“零人工”标准：最后一步缺的切换、回退证据由人工补交 1 次（Q90），上线后的错误退回靠修复平台后才撤回（Q91）；过程中为修复平台缺陷换过 12 次 Host |
| O-02 | V-01、V-02 | 需要人参与时同样正确 | 2 | 1 失败<br>2 修复后通过 | 1：O-02-watch.log；onboarding/O-02-first-order.json<br>2：E/O-02-watch.log、data-acceptance/interactive-1/report.md | Q22、Q19、Q22 |
| O-03 | V-01、V-02 | 业务结果正确 | 2 | 1 失败<br>2 修复后通过 | 1：~/devdesk-acceptance/20261230/onboarding/O-01-{first-order,H1,H2,reject,second}.json<br>2：onboarding/O-03-*.json；4 份工作簿 45 格与原图逐格一致，序号 1、2 连续，拒绝文案与要求逐字相同 | Q63、首次交付的 v1 拒绝文案不符合要求，由 O-01 的修改流程改正 |
| O-04 | V-01、V-02 | 委托双方分工正确 | 1 | 1 通过 | 1：~/devdesk-acceptance/20261230/O-04.txt；~/devdesk-acceptance/20261230/O-01-watch.log |  |
| O-05 | V-01、V-02 | 留验没有泄漏 | 1 | 1 通过 | 1：~/devdesk-acceptance/20261230/O-05.json |  |
| O-06 | V-01、V-02 | 故障后能接着做 | 2 | 1 失败<br>2 修复后通过 | 1：o06.jsonl 13:34–13:36；field-2-interventions.md 13:43<br>2：o06.jsonl、o06-integrity.txt：强停瞬间的数据库全部完整；已完成步骤的执行身份不变；发布前后只新增 1 个包、1 次安装、1 次启用，正式首单 1 件。Q153 由新用例证明，发布这次强停没有再出现 | Q153 |
| D-01 | V-01、V-02 | `package_driver_modes.py` 用替身覆盖“每条入口流程 × 四种方式”，证明机制可用。 | 1 | 1 通过 | 1：entry/driver_modes.log |  |
| D-02 | V-01、V-02 | 软件开发 · `manual` · 在 `devdesk-project-2` 完成一个小 Feature，每一步由我以操作员身份派发 | 1 | 1 通过 | 1：drivers/manual.log |  |
| D-03 | V-01、V-02 | 软件开发 · `rust` · 另一个小 Feature，由内核规则推进 | 1 | 1 通过 | 1：drivers/rust.log | 观察：评审退回类异常处理后不会自动交回 rust，只有外部原因才会；设计文档表述含糊 |
| D-04 | V-01、V-02 | 软件开发 · `agent` · 另一个小 Feature，主管按固定流程调度 | 1 | 1 通过 | 1：drivers/agent.log |  |
| D-05 | V-01、V-02 | 软件开发 · `agent_auto` · 另一个小 Feature，主管自行规划。O-01 的受托研发作为第二份证据 | 1 | 1 通过 | 1：drivers/agent_auto.log | 观察：计划缺口一次只报一项，主管来回修正 4 次 |
| D-06 | V-01、V-02 | 领域接入 · `manual` · 修改 O-01 的服务：增加一个识别字段 | 2 | 1 失败<br>2 修复后通过 | 1：流程 49a056d4，acceptance 第 1、2 轮；平台没有把研发用例依据和隔离演练交给验收岗<br>2：流程 49a056d4；线上首单 e76ee50f 用 v4 得到 20261227-inspection-001.xlsx，3.8mm/s→是；d06/evidence.md、evidence-2.md | Q130 |
| D-07 | V-01、V-02 | 领域接入 · `rust` · 修改同一服务：调整文件命名 | 1 | 1 通过 | 1：`naming-1-watch.log`、`data-acceptance/naming-1/report.md`：27 次步骤执行，失败 0 次；文件名与 `report_name` 按新规则，留验 18/18 字段一致，首单 `20261226-inspection-001.xlsx` | 我把调度方式从 `agent` 切回 `rust` 一次，用来验证中途切换；判定里唯一的一次规定以外操作就是它 |
| D-08 | V-01、V-02 | 领域接入 · `agent` · 为同一个包增加一项业务 | 2 | 1 失败<br>2 修复后通过 | 1：流程 c15ed2bc，acceptance 第 2 轮；field-2-interventions.md 15:10、15:46<br>2：正式首单 df6517ba：downtime-2026-12-24-01.xlsx，序号 1、formal、99 分钟，独立下载回读一致；留验两张 10/10 字段一致；d08/d08-2 至 d08-9、d08/first-order.json。最后一次拦截是 Q162，修复后以 d08-9 复验 | Q154、Q156、Q157、Q158 |
| D-09 | V-01、V-02 | 领域接入 · `agent_auto` · 由 O-01、O-02 证明 | 1 | 1 修复后通过 | 1：O-01 两轮与 O-02 都由主管自行规划并走到交接完成；O-02 修复后没有重做步骤 | O-01 的“零人工”标准没有达到，仍单独记为失败，不因本条改变 |
| F-01 | V-01、V-02 | 12 个内置服务的定义正确 | 1 | 1 通过 | 1：services/definitions.json |  |
| F-02 | V-01、V-02 | 每个服务都能真实完成一次 | 1 | 1 通过 | 1：f333e5fc 有条件可行；58531453 有条件；ae9eb7a8 假设成立，1/1，临时文件已释放；20fc68b0 独立复验一致，1/1。直接提交内部服务被拒（permission_denied），符合内部边界 |  |
| F-03 | V-01、V-02 | 内外边界正确 | 1 | 1 通过 | 1：services/boundary.json |  |
| F-04 | V-01、V-02 | 调用机制可靠 | 1 | 1 通过 | 1：entry/service_races-3.log |  |

### 阶段 5　RSI

| 用例 | 对应问题 | 想证明什么 | 执行次数 | 每次结果 | 依据 | 问题 |
|---|---:|---|---:|---|---|---|
| R-01 | V-03 | DevDesk Manager 能自主发现、分析并推进解决 | 1 | 1 通过 | 1：自动发现并诊断：接入项目 78 项、研发项目 89 项等，见两个 Host 的“系统改进”。助手：rsi/r01-assistant.json，一轮 4 分钟核对 4 个项目 39 条记录，指出构建超时后操作其实已完成（接入项目 #78，与 Q124 同一问题），另准备 6 项处置，未经批准没有执行任何一项；人批准后 6 项全部生效（rsi/r01-approve.log） |  |
| R-02 | V-03 | **Agent 类**：修改技能 | 1 | 1 通过 | 1：自然失误：研发项目 fc88c392 #13、#15，接入项目 40956da7 #69，批准后连续三次不再犯，自动关闭（期间 4492 因换版重启过，不作为“不用重启”的证据）。反例：#16 在两次正常后再犯，自动重新打开。对照评测：rsi/agent-10，原版 9/15，候选 15/15，留出样本全过，采用后在同一个 Host 进程内，新会话用上新技能。rsi/agent-8、agent-9 候选 14/15，按规则拒绝 | 两部分证据来自不同场景：自然失误走的是岗位经验，没有经过候选评测；候选评测用的是构造用例。agent-8、agent-9 被拒是因为我写的规则要求“必填检查日期缺失”，用例只写“未填检查日期”，模型判为不满足；agent-10 前改了规则文字，用例没有改 |
| R-03 | V-03 | **流程类**：修改工作流 | 1 | 1 失败 | 1：判定器 1337 项、接入包 1354 项、发布模块 180 项通过；流程 0249dcc8 取消并注明原因；$E/field-2-interventions.md | 功能已合入 main，但不是自主完成。AC-1 经用户批准例外。结构化判定器还没有接入 H2 必经检查 |
| R-04 | V-03 | **平台类**：修改平台代码 | 1 | 1 失败 | 1：流程 3ddd63b1 completed，改进请求 finished/delivered；$E/r04-verify-merged：三类提问首次选对工具，8 次合法查询与原版一致，9 次越权全部拒绝并给出正确入口 | 原例已修好。构建、换 Host 由操作员完成，途中多次人工介入，不满足“都由产品完成”。性能对比待机器空闲 |
| R-05 | V-03 | 归类不出错 | 1 | 1 通过 | 1：外部故障：40956da7 #7 模型供应商拒绝，按规则归为外部，不立项。配置错误：c9e073e6 #10 回归环境失败，判为证据不足；28ae9b3a #5、#9、#17 未接仓库或未登记发布目标，归为未定。权限不足：0f0dbaea #8、#9 缺全局写权限，只指出工具说明没有写明前提，没有建议放宽权限。业务退回：22c43d75 的设计被我退回，没有生成平台问题；40956da7 #29 至 #34 的取消、接纳记为人的操作。以上没有一条进入修复 | 观察：配置错误没有单独类别，落在“未定” |
| R-06 | V-03 | 反例与恢复 | 1 | 1 通过 | 1：拒绝审批：`rejected_platform_candidate_never_enters_switch_or_restore`，真实退回过 22c43d75 的设计和 #17 的修复；重复信号：`t02_ten_observers_register_once_and_keep_distinct_executions`、`reading_the_same_events_again_changes_nothing_and_the_observer_does_not_wake_itself`；版本变化：`only_live_deliveries_follow_a_continuous_unchanged_grant`，真实换版 6 次；额度用尽：`v09_budget_stop_and_foreign_ack_leave_authority_unspent`，GLM 限流后真实自动续跑；合入后回执丢失：`V09 a lost observation is reconciled from the sealed outbox, never reissued`；新版启动失败：`a new version that does not start leaves the old one serving`（本次补上）；采用后回退：`t09_five_abrupt_stops_preserve_ledger_history_and_rollback`、`v08_v16_one_request_to_review_adoption_rerun_acknowledgement_and_restore` | 编排组 135 项、发布脚本 14 项通过 |
| R-07 | V-03 | 机制回归 | 1 | 1 通过 | 1：rsi/mech/platform_release.log 13 项，orchestration 各组全过，浏览器 12 项 | 只证明机制，真实改进见 R-01 至 R-04 |
| R-08 | V-03 | 归因准确 | 1 | 1 通过 | 1：rsi/natural-0241.json：接入项目 #60、#61、#63 同因，#59 触发 #58、#58 触发 #61；研发项目 #4 与 #5、#7 与 #9 同因 | 归因逐条与源码核对，两处平台问题确有其事（Q90、Q91）。没有自然出现需要更正的误诊 |
| R-09 | V-03 | 同因问题整组处理 | 1 | 1 通过 | 1：整组转交：0f0dbaea #3–#6 共用一个修复请求并一起进入第 2 轮，c9e073e6 #4、#5 共用一个请求。整组上线：40956da7 #41/#43、#45/#46、#48/#49、#60/#61/#63。复发检查通过后关闭：c361a05c #2/#3、#5/#6。用例：`findings_of_one_cause_are_judged_repaired_and_reopened_together`、`a_later_diagnosis_corrects_an_earlier_one_and_takes_it_off_the_list`、`a_correction_goes_with_the_conclusion_it_rests_on` |  |
| R-10 | V-03 | 固定用 Codex，不换模型 | 1 | 1 通过 | 1：问题进入“等待登录凭据”，原因“请先完成 Codex 官方网页登录”，并写明不切换模型；没有启动任何轮次。提案和反馈阶段的同样等待由 `feature_intake`、`verify_release_cycle` 证明，页面文字和“去登录”按钮由 `project-improvement.spec.ts` 证明 |  |

### 阶段 6　生产集群

| 用例 | 对应问题 | 想证明什么 | 执行次数 | 每次结果 | 依据 | 问题 |
|---|---:|---|---:|---|---|---|
| AK-01 | V-03 | 正常完成，含计算、文件、状态写入、私有子调用、人工确认：逐步轨迹与期望表一致，产物业务字段相同 | 1 | 1 通过 | 1：parity-planted-1 + parity-1 ， $E/cluster/runs/parity-planted-1 rc=0 52s |  |
| AK-02 | V-03 | 处理器业务拒绝、抛错、返回非法效果：终态、原因码和可读原因一致 | 1 | 1 通过 | 1：parity-1 + failures-1 ， $E/cluster/runs/parity-1 rc=0 157s |  |
| AK-03 | V-03 | OCR 并发设为 1 并占用 3 分钟，同时提交第二单：资源释放后第二单自动完成 | 2 | 1 未验证<br>2 通过 | 1：failures-1 已通过<br>2：`cluster/gaps/occupied-3`：第二单报 `ocr_busy` 并排队，第一单完成后自动识别，两单共识别 2 次。occupied-2 失败是用例让单张识别占 180 秒，超过每批 115 秒的时限 | 占用由直接写配额模拟，没有真实占用 3 分钟 |
| AK-04 | V-03 | 处理器超过 15 秒，执行中停掉 Docker，随后恢复：不出现业务终态失败，恢复后原请求完成 | 1 | 1 通过 | 1：failures-1 ， $E/cluster/runs/failures-1 rc=0 140s |  |
| AK-05 | V-03 | 步骤提交前、外部调用返回后各切断一次数据库：原身份继续，外部调用不重复，不消耗丢租约次数 | 1 | 1 通过 | 1：continuity-1 ， $E/cluster/runs/continuity-1 rc=0 138s |  |
| AK-06 | V-03 | 等待人工、计算中、外部操作已派发时取消：三处状态序列一致，已派发项先核清 | 1 | 1 通过 | 1：states-1 ， $E/cluster/runs/states-1 rc=0 73s |  |
| AK-07 | V-03 | 能力撤销、模型锁定、禁止外发、路径越界、能力快照过期、包被篡改：两端在同一步拒绝，原因码相同，无副作用，外部请求数为零 | 1 | 1 通过 | 1：suite-J-1 + suite-Q-1 + suite-V-1 + execution-1 + parity-1 ， $E/cluster/runs/suite-J-1 rc=0 39s |  |
| AK-08 | V-03 | 处理器读取 `requester_id`、`created_at`，并尝试在输入中伪造：两端均有值，同一主体稳定，伪造无效 | 1 | 1 通过 | 1：semantics-1 ， $E/cluster/runs/semantics-1 rc=0 62s |  |
| AK-09 | V-03 | 状态写入违反实体 Schema：两端均拒绝，无部分写入 | 1 | 1 通过 | 1：semantics-1 ， $E/cluster/runs/semantics-1 rc=0 62s |  |
| AK-10 | V-03 | 生产检查点离线回放，再放入不兼容解释器：裁定与历史一致，未访问外部。不兼容时停住并保留原单 | 1 | 1 通过 | 1：replay-1 + parity-1 + execution-1 ， $E/cluster/runs/replay-1 rc=0 88s |  |
| AK-11 | V-03 | 等待人工超过步骤期限，再答复：两端均继续，等待时间不计入期限 | 1 | 1 通过 | 1：semantics-1 ， $E/cluster/runs/semantics-1 rc=0 62s |  |
| AK-12 | V-03 | 固定模型回执跑岗位步骤，再用真实 Harness 与模型跑一次：授权、工具拒绝、交付与 Spec 裁定一致。取消后旧授权无效 | 2 | 1 未验证<br>2 通过 | 1：executor-1、turns-1 已通过<br>2：`cluster/gaps/order-2`：GLM 5.3 Flash 共 3 次调用，第 1 次被服务商拒绝未计费；第 2 次申请领料并由人批准；第 3 次交付，库存 10 减到 8 | 真实模型部分待做，与 6-9 合并 |
| AK-13 | V-03 | 对两个内置包和未声明能力的包做预检：导入或预检阶段拒绝，指出缺少的扩展或能力 | 1 | 1 通过 | 1：children-1 + children-builtin-1 ， $E/cluster/runs/children-1 rc=0 176s |  |
| AK-14 | V-03 | 真实点检日报：GLM-OCR、低置信复核、复核时更换进程：业务字段与独立复算一致，确认只消费一次 | 2 | 1 失败<br>2 修复后通过 | 1：inspection-both-1 ， $E/cluster/runs/inspection-both-1/suite.log rc=1 25s load=81<br>2：suite-D-2 + inspection-both-2 ， $E/cluster/runs/suite-D-2 rc=0 41s | 外部包缺陷：equipment-inspection 1.0.1 的 plant_area 裁剪框止于 588 像素，手写 NORTH 6 延至 592 像素，本机 glm-ocr 高置信读成 NORTH；集群与开发 Host 结果相同，与集群无关。2026-12-29 的 RESULTS.md 已记录同一问题。改用 runtime_candidate.py --widen-area 从同一源码构建的测试包 1.0.2 验证 |
| AT-01 | V-03 | C1：同一笔付款更换包版本后用原键与新键重试 | 1 | 1 通过 | 1：suite-T-1 + suite-C-1 + occupations-1 ， $E/cluster/runs/suite-T-1 rc=0 78s |  |
| AT-02 | V-03 | C2：两单在目标端竞争最后一件库存 | 2 | 1 失败<br>2 修复后通过 | 1：saga-rivals-4 ， $E/cluster/runs/saga-rivals-4/suite.log rc=1 454s load=34<br>2：saga-rivals-5 ， $E/cluster/runs/saga-rivals-5 rc=0 736s | 测试环境：测试目标声明 600 毫秒后即可查单，发送权限随之到期；本机数据库往返慢于 600 毫秒时许可作废重来（实测一次丢失发生在核销后 829 毫秒），反复退避超过用例的 40 秒。没有多发一笔。用例改用协议默认的查单间隔（发送窗口 2.5 秒）后重跑 |
| AT-03 | V-03 | C3：Saga 的 `reject`、审批过期后重批、审批人撤权后由他人重批 | 1 | 1 通过 | 1：saga-settlement-1 + saga-full-1 ， $E/cluster/runs/saga-settlement-1 rc=0 74s |  |
| AT-04 | V-03 | C4、C5、C6：三处崩溃与迟到回执组合成一条完整订单 | 1 | 1 通过 | 1：saga-full-1 + saga-promotion-v1-1 + saga-promotion-v2-1 + saga-tls-1 ， $E/cluster/runs/saga-full-1 rc=0 270s |  |
| AT-05 | V-03 | C7：目标只读副本滞后，防重期届满后收到否定回执，尝试更换收款方 | 1 | 1 通过 | 1：saga-isolation-1 ， $E/cluster/runs/saga-isolation-1 rc=0 160s |  |
| AT-06 | V-03 | C8：父子请求同时撤销，另一单已合法改动库存 | 1 | 1 通过 | 1：saga-orders-1 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AT-07 | V-03 | C9：不可逆发货前后各取消一次，目标缺少回滚能力时经显式授权以人工模式受理 | 1 | 1 通过 | 1：saga-orders-1 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AT-08 | V-03 | C10：备份后新增交易，恢复旧库再重放 | 2 | 1 通过<br>2 通过 | 1：suite-K-1 ， $E/cluster/runs/suite-K-1 rc=0 68s<br>2：suite-K-2 ， $E/cluster/runs/suite-K-2 rc=0 79s |  |
| AT-09 | V-03 | C11、C12：双 Control 同键提交，不同项目操作同一商户订单 | 1 | 1 通过 | 1：suite-C-1 + directory-1 ， $E/cluster/runs/suite-C-1 rc=0 31s |  |
| AT-10 | V-03 | C13：100 元订单并发申请两笔 70 元退款，另测 40 元已退、60 元未知时再退 | 2 | 1 失败<br>2 修复后通过 | 1：saga-rivals-4 ， $E/cluster/runs/saga-rivals-4/suite.log rc=1 454s load=34<br>2：saga-rivals-5 ， $E/cluster/runs/saga-rivals-5 rc=0 736s | 测试环境：测试目标声明 600 毫秒后即可查单，发送权限随之到期；本机数据库往返慢于 600 毫秒时许可作废重来（实测一次丢失发生在核销后 829 毫秒），反复退避超过用例的 40 秒。没有多发一笔。用例改用协议默认的查单间隔（发送窗口 2.5 秒）后重跑 |
| AT-11 | V-03 | C14：出口代理重投同一请求，许可事务响应丢失 | 2 | 1 未验证<br>2 通过 | 1：saga-full-1 已通过<br>2：`cluster/gaps/resend-1`：许可提交后应答丢失，查询和扣款各到达两次，扣款只记一笔；5 个迟到的副本没有改动三本账 | 重复请求来自迟到的旧适配器，没有单独的出口代理重投 |
| AT-12 | V-03 | C15：预留前先到取消，确认、取消、到期三方同时到达 | 2 | 1 失败<br>2 修复后通过 | 1：saga-rivals-4 ， $E/cluster/runs/saga-rivals-4/suite.log rc=1 454s load=34<br>2：saga-orders-1 + saga-rivals-5 ， $E/cluster/runs/saga-orders-1 rc=0 157s | 测试环境：测试目标声明 600 毫秒后即可查单，发送权限随之到期；本机数据库往返慢于 600 毫秒时许可作废重来（实测一次丢失发生在核销后 829 毫秒），反复退避超过用例的 40 秒。没有多发一笔。用例改用协议默认的查单间隔（发送窗口 2.5 秒）后重跑 |
| AT-13 | V-03 | C16：并行子请求先后结束，父撤销指令先于委托到达 | 1 | 1 通过 | 1：saga-orders-1 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AT-14 | V-03 | C17：发货许可前、许可后未回包、发货成功丢回执时取消 | 1 | 1 通过 | 1：saga-orders-1 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AT-15 | V-03 | C18：第二次尝试可能已发出时，送达第一次的未执行证明 | 1 | 1 通过 | 1：saga-orders-1 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AT-16 | V-03 | C19：外部预留成功但回执丢失，三项批次分别成功、未生效、未知 | 1 | 1 通过 | 1：saga-orders-1 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AT-17 | V-03 | 退款被目标拒绝一次，或审批过期：有责任人和告警，重新授权后按原流水只退一次 | 1 | 1 通过 | 1：saga-settlement-1 ， $E/cluster/runs/saga-settlement-1 rc=0 74s |  |
| AT-18 | V-03 | 扣款在途时目标证书续期，随后送达旧回执：回执入账，原单结案 | 1 | 1 通过 | 1：saga-targets-1 ， $E/cluster/runs/saga-targets-1 rc=0 214s |  |
| AT-19 | V-03 | 目标停机 10 分钟，其间丢失扣款回执：恢复后自动核清，不重扣 | 1 | 1 修复后通过 | 1：saga-outage600-3，633s，扫描违规 0 | 第 1 次失败 |
| AT-20 | V-03 | `confirm` 在目标生效，回执晚于预留到期，另测先到无正文回执：订单完成，没有逆向操作 | 1 | 1 通过 | 1：saga-targets-1 ， $E/cluster/runs/saga-targets-1 rc=0 214s |  |
| AT-21 | V-03 | 订单完成后分两次退款，其中一次并发重复申请：共用原单余额，合计不超原额 | 1 | 1 通过 | 1：saga-contract-1 ， $E/cluster/runs/saga-contract-1 rc=0 56s |  |
| AT-22 | V-03 | 扣款后包被撤销，或执行者租约耗尽：请求有下一动作，管理员可处置 | 1 | 1 通过 | 1：saga-settlement-1 + saga-contract-1 + saga-manual-1 ， $E/cluster/runs/saga-settlement-1 rc=0 74s |  |
| AT-23 | V-03 | 一单两种支付方式，批次中一项被拒：各自防重，按契约继续或整单停止 | 1 | 1 通过 | 1：saga-payment-1 ， $E/cluster/runs/saga-payment-1 rc=0 44s |  |
| AT-24 | V-03 | 两个目标，其中一个挂起：正常目标的派发延迟不受影响 | 1 | 1 通过 | 1：saga-isolation-1 ， $E/cluster/runs/saga-isolation-1 rc=0 160s |  |
| AT-25 | V-03 | 占用、许可、核销、撤权四处提交后断连：以原身份重查，目标至多生效一次 | 1 | 1 通过 | 1：saga-full-1 ， $E/cluster/runs/saga-full-1 rc=0 270s |  |
| AT-26 | V-03 | 执行节点与目标时钟相差 3 秒：不耗尽尝试次数，不重复生效 | 1 | 1 未验证 | 1：saga-isolation-1 已通过 | 只在单机上移动时钟，正式要求三台主机 |
| AT-27 | V-03 | AT-04、AT-10 与 AT-17 至 AT-20 改用 HTTPS 与真实查单间隔：结论与夹具模式一致 | 1 | 1 通过 | 1：saga-tls-1 ， $E/cluster/runs/saga-tls-1 rc=0 401s |  |
| AT-28 | V-03 | 200 个随机种子，订单、退款、撤权、崩溃、丢包随机组合：I4、I5、I7、I11 全部成立，失败种子可重放 | 1 | 1 通过 | 1：200 个种子，每个 140 步，4.3 秒 | 此前的批次把过滤名写成 `service_transactions::model_tests`，实际执行 0 个用例，不计入 |
| AC-01 | V-03 | 100 个唯一键加重复提交与同键异参，提交期间交替杀两个 Control：I1、I6 成立，未知结果都能用原键查清 | 1 | 1 修复后通过 | 1：布局 1：races-v1-3（提交 `d31d54c04`，1584s）；布局 2：races-v2-3（1356s，5,887 个请求，杀进程 359 次、断网或延迟 200 次，扫描违规 0） | 此前四次未过：布局 1、2 各两次。最后一次是用例的 10 秒上限没有计入静默断网，`6d5ed3cbe` 改为逐次记录 |
| AC-02 | V-03 | 4 个 Runtime 领取同一批请求：I2、I3 成立，不同节点的执行区间确有重叠 | 1 | 1 通过 | 1：suite-L-1 ， $E/cluster/runs/suite-L-1 rc=0 31s |  |
| AC-03 | V-03 | 进程暂停超过租约后恢复，等锁直到租约过期再续租：旧代次提交与过期续租均为零 | 1 | 1 通过 | 1：suite-E-1 + continuity-1 ， $E/cluster/runs/suite-E-1 rc=0 24s |  |
| AC-04 | V-03 | 续租时遇到 5.6 秒锁等待，租约仍有余量：代次不变，步骤执行一次 | 1 | 1 通过 | 1：continuity-1 ， $E/cluster/runs/continuity-1 rc=0 138s |  |
| AC-05 | V-03 | 让先取得编号的事务最后提交，订阅者跨 Control 重连，Webhook 丢失与重复投递：I8 成立，Webhook 事件编号稳定，可去重 | 1 | 1 通过 | 1：storage-checks-1 + suite-H-1 ， $E/cluster/runs/storage-checks-1 rc=0 38s |  |
| AC-06 | V-03 | v2 持续共享锁负载下执行撤权、领取和发布：独占操作在时限内完成，无死锁 | 1 | 1 修复后通过 | 1：布局 1：races-v1-3（提交 `d31d54c04`，1584s）；布局 2：races-v2-3（1356s，5,887 个请求，杀进程 359 次、断网或延迟 200 次，扫描违规 0）；撤权最长 7.0 秒 | 此前四次未过：布局 1、2 各两次。最后一次是用例的 10 秒上限没有计入静默断网，`6d5ed3cbe` 改为逐次记录 |
| AC-07 | V-03 | 同库与跨库委托，在受理、签收、停止三处断网：子请求只有一个，父请求采纳一次，停止后无新前向操作 | 1 | 1 通过 | 1：directory-1 ， $E/cluster/runs/directory-1 rc=0 118s |  |
| AC-08 | V-03 | 两个服务争用同一商户占用，同时迁移账本：只有一个所有者，败者得到明确冲突 | 1 | 1 通过 | 1：directory-1 + occupations-1 ， $E/cluster/runs/directory-1 rc=0 118s |  |
| AC-09 | V-03 | 上传后引用前崩溃，清理与引用同时提交，对象内容损坏：I9 成立，损坏对象不交付 | 1 | 1 通过 | 1：suite-E-1 + suite-S-1 + retention-full-1 + objects-1 ， $E/cluster/runs/suite-E-1 rc=0 24s |  |
| AC-10 | V-03 | 一个请求归档持续失败，同作用域另有 20 单待归档：其余 20 单正常归档，失败项告警 | 1 | 1 通过 | 1：backlog-1 ， $E/cluster/runs/backlog-1 rc=0 124s |  |
| AC-11 | V-03 | 两个 Control 配置不同，同时发布两个版本：发布只成功一个，配置不同的副本停止写入 | 1 | 1 通过 | 1：registry-1 + policy-1 ， $E/cluster/runs/registry-1 rc=0 205s |  |
| AC-12 | V-03 | 重复导入同一证据，换代后使用旧游标：同一信号一份，旧游标要求重新同步 | 1 | 1 通过 | 1：suite-F-1 + retention-full-1 ， $E/cluster/runs/suite-F-1 rc=0 47s |  |
| AC-13 | V-03 | v1 迁移到 v2，在每个批次边界中断，再回退：迁移前后由独立 SQL 计算的净额、占用、事件集合相同 | 2 | 1 未验证<br>2 通过 | 1：storage-checks-1、migration-1 已通过<br>2：`cluster/gaps/storage-1`：回填两批、激活、回退都被打断后续上，账本前后相同，水位 26 | 只在复制提交前一处中断，没有覆盖每个批次边界 |
| AC-15 | V-03 | 两个租户使用相同外部键、文件名和订单号，一个租户占满订阅：I10 成立，另一租户仍能订阅 | 1 | 1 通过 | 1：tenants-1 ， $E/cluster/runs/tenants-1 rc=0 169s |  |
| AC-16 | V-03 | 混合负载 30 分钟，随机杀进程、断网和延迟，结束后静置：I1–I11 全部成立 | 1 | 1 修复后通过 | 1：布局 1：races-v1-3（提交 `d31d54c04`，1584s）；布局 2：races-v2-3（1356s，5,887 个请求，杀进程 359 次、断网或延迟 200 次，扫描违规 0） | 此前四次未过：布局 1、2 各两次。最后一次是用例的 10 秒上限没有计入静默断网，`6d5ed3cbe` 改为逐次记录 |
| 6-5 | V-03 | 该重试的重试，不该重试的不重试 | 1 | 1 通过 | 1：~/devdesk-acceptance/20261230/cluster/runs/{failures-1,continuity-1,backlog-1} |  |
| AH-01 | V-03 | 领取后、处理中、外部返回后提交前、提交后分别强杀 Runtime：35 秒内接管，I2、I3、I4 成立 | 1 | 1 修复后通过 | 1：kills-3、suite-E-35s-1 |  |
| AH-02 | V-03 | 滚动重启全部 Runtime 与 Control，发送 SIGTERM：无请求等待租约过期，探测最终失败为 0 | 2 | 1 未验证<br>2 通过 | 1：continuity-1、parallel-1 已通过<br>2：`cluster/gaps/rolling-1`：60 个请求全部完成，没有一个转手，没有失败的调用 | 只验证单个 Runtime 和两个 Control，没有滚动全部节点 |
| AH-03 | V-03 | 依次停止单个 Control 和整台应用节点：入口摘流，探测最终失败为 0，事件续读完整 | 1 | 1 通过 | 1：suite-HA-1 ， $E/cluster/runs/suite-HA-1 rc=0 162s |  |
| AH-04 | V-03 | 应用到数据库、对象存储、目标的连接变为半开，数据包静默丢弃：在期限内识别并恢复，不长期占住连接 | 2 | 1 失败<br>2 修复后通过 | 1：clients-1 ， $E/cluster/runs/clients-1/suite.log rc=1 343s load=183<br>2：clients-2 + objects-1 ， $E/cluster/runs/clients-2 rc=0 328s | 产品缺陷（诊断）：主机名有多个地址时，驱动只返回最后一个地址的错误。localhost 先解析到 127.0.0.1（服务端不支持 TLS）再到 ::1（拒绝连接），证书问题被报成 runtime_storage，运维看不到 database.untrusted。不影响安全，密码没有发出。已在 line.rs 记住不受信的原因并补单元测试 |
| AH-05 | V-03 | 一个节点 Docker 损坏，另一个健康：全部请求由健康节点完成，坏节点告警 | 1 | 1 通过 | 1：failures-1 ， $E/cluster/runs/failures-1 rc=0 140s |  |
| AH-06 | V-03 | 负载下计划内切换数据库：停写不超过阈值，I6 成立 | 1 | 1 通过 | 1：suite-WAL-1 ， $E/cluster/runs/suite-WAL-1 rc=0 25s |  |
| AH-07 | V-03 | **持续写入时强杀数据库主库**：恢复受理不超过阈值，I6 成立。签名事实来自高可用管理器，不由测试生成 | 3 | 1 失败<br>2 修复后通过<br>3 修复后通过 | 1：failover-crash30-1 ， $E/cluster/runs/failover-crash30-1/suite.log rc=0 1149s load=17<br>2：failover-crash6-1 ， $E/cluster/runs/failover-crash6-1 rc=0 585s<br>3：failover-crash30-2，1770s | 产品缺陷：30 轮强杀里已确认请求零丢失，但领取答复丢失后的一个租约内，Runtime 不按 150 毫秒间隔重试。两个 Runtime 各记下 404 万和 319 万条 claim.failed，单进程一秒最多 39986 条，日志各超过 700 MB。修复见 82797376c，crash 用例新增每秒失败领取不超过 20 次的检查 |
| AH-08 | V-03 | 旧主库、旧 Control 与旧出口在换主后恢复连接：新写入与新派发为零，迟到回执只进入核对 | 1 | 1 通过 | 1：takeover-1 + failover-rest-1 ， $E/cluster/runs/takeover-1 rc=0 84s |  |
| AH-09 | V-03 | 同步备库全部断开，5 分钟后恢复：停止确认写入并告警，恢复后自动继续 | 1 | 1 通过 | 1：failover-standby300-1 ， $E/cluster/runs/failover-standby300-1 rc=0 732s |  |
| AH-10 | V-03 | 主对象存储停 5 分钟，再停两份：单份故障可读，全部故障时不丢引用，恢复后积压清空 | 1 | 1 通过 | 1：objects-1 ， $E/cluster/runs/objects-1 rc=0 864s |  |
| AH-11 | V-03 | 带在途扣款与退款滚动升级，再回退二进制：旧单按原版本完成，I4、I5 成立 | 1 | 1 通过 | 1：suite-U-1 + suite-R-1 ， $E/cluster/runs/suite-U-1 rc=0 41s |  |
| AH-12 | V-03 | 一个节点永久下线后提升最低协议：失联节点可移除，升级完成 | 1 | 1 通过 | 1：registry-1 ， $E/cluster/runs/registry-1 rc=0 205s |  |
| AH-13 | V-03 | 目录中一个服务的数据库停机，随后重启 Control 与 Runtime：其他服务正常启动和受理 | 2 | 1 失败<br>2 通过 | 1：members-1 ， $E/cluster/runs/members-1/suite.log rc=1 435s load=139<br>2：members-2 ， $E/cluster/runs/members-2 rc=0 186s | 环境：系统负载 183 时 72 个服务的 Control 在 65 秒内没有开始监听，提交被拒绝连接。就绪时间随负载成倍变化：3/24 个服务当时要 10.0/32.7 秒，负载降到 40 以下后为 3 个 1.8 秒、24 个 5.4 秒、72 个 12.5 秒；数据库停机、错误配置、占锁各项两次都通过 |
| AH-14 | V-03 | 运行中调整并发、增加公钥、轮换令牌：无停写，变更有修订和审计 | 1 | 1 通过 | 1：policy-1 ， $E/cluster/runs/policy-1 rc=0 248s |  |
| AH-15 | V-03 | 业务卡死但仍续租，适配器许可后失联：停滞告警，替代节点接管，未决项先查单 | 1 | 1 通过 | 1：suite-S-1 + saga-full-1 + operators-1 ， $E/cluster/runs/suite-S-1 rc=0 41s |  |
| AH-18 | V-03 | 连续运行 4 小时，每 10 分钟注入一次故障：I1–I11 成立，延迟、内存、连接数平稳，记录每单存储增量 | 1 | 1 通过 | 1：cluster/runs/soak-1h-1；3601 单 0 失败，6 次故障，不变量违反 0；内存合计 74 至 76 MiB、连接 21 至 29；每单存储增量 13.6 KB；端到端中位数在 0.35 至 1.72 秒间随本机负载波动，数据量最大的最后两次采样为 0.40 和 0.42 秒，不随数据增长 |  |
| 6-8 | V-03 | 生产环境能调用 L1 | 1 | 1 通过 | 1：~/devdesk-acceptance/20261230/cluster/runs/{inspection-providers-1,inspection-both-2,tools-1} |  |
| 6-9 | V-03 | 生产环境能执行 Agent 步骤 | 2 | 1 未验证<br>2 通过 | 1：executor-1、turns-1、tools-1、tools-card-1、desk-1、desk-ui-1、suite-W-1 已通过<br>2：`cluster/gaps/order-2`：GLM 5.3 Flash 共 3 次调用，第 1 次被服务商拒绝未计费；第 2 次申请领料并由人批准；第 3 次交付，库存 10 减到 8；中断后不重复计费见 executor-1 的 survives | GLM 真实多轮调用待做 |
| 6-10 | V-03 | 从接入到生产贯通 | 1 | 1 通过 | 1：cluster/6-10/run5：表格行、两张工作表逐格相同，置信度最大差 0.0002 | 旧脚本把服务版本写死为 1，并且只认旧字段，已改为从安装包读取 |
| AH-16 | V-03 | 用随附部署单元在 Linux 安装三个角色并运行 ESM 包，重启主机：服务自动恢复，处理器正常运行 | 1 | 1 未验证 | 1：没有机器。同一套部署单元和故障用例已在单机多节点拓扑上通过（AH-01、AH-03 至 AH-09） |  |
| AH-17 | V-03 | 在独立主机上复跑 AH-01、03、04、07、08，断电一台主机：与 T2 结论一致，时限另记 | 1 | 1 未验证 | 1：没有机器。同一套部署单元和故障用例已在单机多节点拓扑上通过（AH-01、AH-03 至 AH-09） |  |

### 阶段 7　开发环境性能

| 用例 | 对应问题 | 想证明什么 | 执行次数 | 每次结果 | 依据 | 问题 |
|---|---:|---|---:|---|---|---|
| V-01 | V-04、V-05 | 调度优化后是否达标 | 1 | 1 未验证 | 1：无 |  |
| V-02 | V-04、V-05 | **SQLite 写入是不是瓶颈** | 1 | 1 未验证 | 1：无 |  |
| V-03 | V-04、V-05 | 100 个前端同时使用 | 1 | 1 未验证 | 1：无 |  |
| V-04 | V-04、V-05 | 真实工具执行时的表现 | 1 | 1 未验证 | 1：无 |  |
| V-05 | V-04、V-05 | 页面和服务调用 | 1 | 1 未验证 | 1：无 |  |
| V-06 | V-04、V-05 | **步骤之间有没有长时间空等** | 1 | 1 未验证 | 1：~/devdesk-acceptance/20261230/mainverify/gaps：接入 14 处、研发 16 处超过 60 秒的等待没有原因；均为 12-30、12-31 的流程 |  |

### 阶段 8　生产环境性能

| 用例 | 对应问题 | 想证明什么 | 执行次数 | 每次结果 | 依据 | 问题 |
|---|---:|---|---:|---|---|---|
| W-01 | W-01 至 W-05 | 空闲时多久开始执行 | 1 | 1 未验证 | 1：无 |  |
| W-02 | W-01 至 W-05 | 步骤之间的调度延迟 | 1 | 1 未验证 | 1：无 |  |
| W-03 | W-01 至 W-05 | 高负载时是否变慢或饿死 | 1 | 1 未验证 | 1：无 |  |
| AC-14 | W-01 至 W-05 | \| W-04 \| 加节点能否提高吞吐（集群方案 AC-14） \| `runtime_throughput.py`，1、2、4 个节点，每节点 1 和 4 个并发位，轻量步骤和 500 毫秒步骤，每组 1 轮 \| | 1 | 1 未验证 | 1：无 |  |
| W-04 | W-01 至 W-05 | 加节点能否提高吞吐（集群方案 AC-14） | 1 | 1 未验证 | 1：无 |  |
| W-05 | W-01 至 W-05 | 数据增长后是否变慢 | 1 | 1 未验证 | 1：无 |  |
| W-06 | W-01 至 W-05 | 故障时延迟多大 | 1 | 1 通过 | 1：主库故障后最长无确认 32.4 秒（中断 66 次，4696 笔确认，丢失 0，结束时无未知结果）；备库全停 300 秒期间不确认写入，备库恢复后 7.5 至 13.1 秒恢复；运行节点被杀后请求由别的节点接手 30.0 秒；人工接管整套数据库 67.4 秒恢复服务（丢失同步 0.16 秒内发现）；长稳 1 小时 3601 个请求 0 失败，故障窗口内单次最长 9.0 秒，端到端最长 17.9 秒。原始记录 cluster/runs 下 failover-crash6-1、failover-crash30-1、failover-crash30-2、failover-standby300-1、takeover-1、kills-3、soak-1h-1 |  |
| W-07 | W-01 至 W-05 | 有没有长时间不调度 | 1 | 1 未验证 | 1：无 |  |

### 阶段 9　最终复验与报告

| 用例 | 对应问题 | 想证明什么 | 执行次数 | 每次结果 | 依据 | 问题 |
|---|---:|---|---:|---|---|---|
| Z-01 | 全部 | 以最终提交重新构建并跑一次全量门禁；另外只重跑被后续提交影响、且还没有复验过的用例。已通过且不受影响的步骤不重复（2026-12-30 用户要求） | 1 | 1 通过 | 1：$E/mainverify/reread1、native、workflows.log |  |
| Z-02 | 全部 | 逐项确认问题表中的缺陷都已修复，每条都有“先失败后通过”的用例或现场证明。不再为复验重做一次完整接入（2026-12-30 用户要求）。报告如实写明：最终版本没有从零重跑过全自动接入，O-01 途中修过代码 | 1 | 1 通过 | 1：本文件“问题”一节 |  |
| Z-03 | 全部 | 回头处理“未解决”和已补授权的用例 | 1 | 1 未验证 | 1：无 |  |
| Z-04 | 全部 | `acceptance_ledger.py check` 确认每个用例都有结论 | 1 | 1 通过 | 1：本台账 |  |
| Z-05 | 全部 | 停止本次启动的 Host 和容器，清除登录副本，在证据目录中搜索密钥 | 1 | 1 通过 | 1：搜索输出为空 |  |
| Z-06 | 全部 | 写 `REPORT.md`，更新计划索引和已过时的文档，提交到本地 `main` | 1 | 1 通过 | 1：docs/plans/main-full-acceptance/REPORT.md |  |
| Z-07 | 全部 | 推送前核对：`git fetch` 后确认远端没有新提交，有则合并并重跑受影响的用例；检查待推送的提交里没有密钥和样例数据。然后执行 `git push origin main`，不强制推送 | 1 | 1 通过 | 1：origin/main 为 852bbc87a |  |
| Z-08 | 全部 | 跟进这次推送触发的全部工作流（`rust`、`web`、`runtime`、`e2e`、`domain-release` 等），每个作业在台账占一行 | 1 | 1 未验证 | 1：无 |  |
| Z-09 | 全部 | CI 失败时先读日志，在本地或同版本的 Linux 容器里复现，修复并证明后再推送，直到最新提交的作业全部通过 | 1 | 1 未验证 | 1：无 |  |
| Z-10 | 全部 | 把最终提交号和 CI 结果补进 `REPORT.md`，提交并推送 | 1 | 1 通过 | 1：REPORT.md 第七节 |  |

### 计划之外的记录

| 用例 | 对应问题 | 想证明什么 | 执行次数 | 每次结果 | 依据 | 问题 |
|---|---:|---|---:|---|---|---|
| P0-预检-1 | 0 | GitHub 令牌可用且权限足够 | 1 | 1 通过 | 1：账号 `xfork24`，四个仓库均有推送和管理权限 |  |
| P0-预检-2 | 0 | 能推送 `main` | 1 | 1 通过 | 1：远端与本地一致，没有实际推送 |  |
| P0-预检-3 | 0 | GLM 密钥可用 | 1 | 1 通过 | 1：列表含 `glm-5.3-flash`。没有验证剩余额度 |  |
| P0-预检-4 | 0 | Codex 登录有效 | 1 | 1 通过 | 1：约 138 小时后到期。没有验证剩余额度 |  |
| P0-预检-5 | 0 | 宿主环境齐全 | 1 | 1 失败 | 1：只有 `github_authentication` 一项未过：`gh` 没有登录。执行时改用环境变量传令牌 |  |
| P0-预检-6 | 0 | 可以长时间无人值守 | 1 | 1 通过 | 1：接电源、不休眠、可用 80 GB、Docker 8 核 8.2 GB |  |
| P0-预检-7 | 2 | 本机识别模型齐全 | 1 | 1 待授权 | 1：有 `glm-ocr`，缺 `LightOnOCR-3:4b`，见 U7 |  |
| R-07b | 4 | 真实模型提案经过独立评测后才采用，会话不用重启 Host 就使用新技能 | 1 | 1 通过 | 1：rsi/reference-1 评测通过并采用；rsi/agent-6 原例 3/3、留出样本一组 0/3，被判 `candidate_regression` 拒绝采用 | GLM 的提案把触发条件写窄，拒绝正确 |
| R-07c | 4 | 同上，脚本 `p5a_improvement.py`、`p5b_skill_improvement.py`、`p5c_end_to_end.py` | 1 | 1 未验证 | 1：无 | 脚本要复制个人 Codex 登录文件，没有执行。它们证明的内容由 R-07、R-07b 和真实改进覆盖 |
| R-10b | 4 | 登录后从原处继续 | 1 | 1 未验证 | 1：登录只能由用户本人完成。机制由 `verify_release_cycle` 证明；4492、4494 登录后的诊断全程使用 Codex | 等用户登录 |

