# 测试组织与入口

测试按边界组织。默认回归使用临时数据集和明确的原生端口替身，不调用付费模型或真实 GitHub 服务。MCP 浏览器用例实际运行 Docker 容器：需要 Linux Docker Engine，首次构建运行资源需要访问镜像与 npm/apt 包源。

| 位置 | 验证内容 |
|---|---|
| `crates/*/src/` | 领域规则、协议解析、权限落实、进程/凭据边界、Host 装配及项目隔离。 |
| `crates/engineering-adapters/tests/configured_workflows.rs` | 自由 Role、Workflow v6 发布和重载、确切任务派发、动态 Spec、结构化产物、人工确认、补充输入、重试、返工、子流程集合、取消、祖先暂停、平台调用防伪及真实 Git 工作空间/候选。 |
| `crates/adapters/tests/standard_snapshots.rs` | 不可变规范闭包与关联、通用工作采用、同一 Feature 的不同 Task 实际执行不同 Standard、运行切换与旧依据恢复。 |
| `crates/adapters/tests/conversations.rs` | 原生轮次、消费及停止证明、不可变绑定、未知结果不重发、通用材料提案与输入引用。 |
| `crates/adapters/tests/schema_contracts.rs` | 离线编译全部 Schema / `$defs`，检查当前配置、Serde、实际冻结计划及 StepExecution。 |
| 其他 `crates/adapters/tests/` | SQLite、Artifact、配置修订、Git、运行安装、Tool/Skill、权限及 Docker 资源边界。 |
| `tests/browser/` | 浏览器编辑/保存/发布/重载、任务上下文、输入输出引用、阶段与真实子流程、确认规则、配置导航、权限、接入和历史。 |
| `tests/entrypoints/` | 真实 Host 的 HTTP、安全、SQLite 分库、幂等、模板重置、延迟环境准备、退出与重启。 |
| `tests/entrypoints/test_docs_checker.py` | 离线文档检查器回归：独立文件索引、增删检测、生成稳定性、忽略本地构建产物、二进制资源和链接/锚点。 |
| `tests/entrypoints/lifecycle_contract.py` | 100 次同版本初始化竞争、Host 实例围栏、原回执重放、失败重试及响应丢失恢复；独立临时数据，不代表 100 前端容量验收。 |
| `tests/fixtures/` / `tests/support/` | 协议样本、固定数据和只编译进测试的接口替身。业务示例不是产品限制。 |
| [`tests/fixtures/replay/`](fixtures/replay/arch-utilities/README.md) | 历史失败的脱敏回放语料，每份注明复现哪一次失败和期望处理。修复先用它复现，再证明通过。 |
| [`tests/e2e/onboarding/`](e2e/onboarding/README.md) | 真实模型的端到端验收：从提交接入申请到首单交接，自动记录并按五条标准判定。默认检查只运行它的离线部分。 |
| `plugins/software-development/runtime/node-reporter.mjs` | 软件开发包的 Node 测试报告器，返回真实分类、错误消息/堆栈/原因链及隔离测试的 stdout/stderr；测试输出始终作为数据封装，不能伪造顶层分类。 |

## 默认检查

先激活 Python 虚拟环境，安装固定的 Schema 校验依赖；缺少依赖时检查会失败，不再静默跳过。完整浏览器回归还需要 Docker 与 Chromium。

```bash
python3 -m pip install -r scripts/check/requirements.txt
./scripts/check/check.sh
```

入口执行 Permission/出厂/架构检查、CI 依赖门禁的离线测试、风格/类型/Web 构建、Rust、debug/release 正式 Host HTTP/数据集/环境准备与 Chromium。浏览器测试位于 `tests/browser/`，直接运行正式 `devdesk-host`、`web/dist/core` 与 `target/web/software-development.zip`；Playwright 截图和报告写入 `target/web/test-results/`。接入浏览器用例使用逐测试独立 Host，避免运行准备状态污染其他规格。可使用 `DEVDESK_E2E_PORT=4329` 避免占用日常开发端口。HTTP standalone 检查会将二进制复制到临时空目录，验证运行不依赖源码。

内核恢复专项直接使用同一套 Host、Web Core、领域 ZIP 与固定的领域 worker
镜像。运行 `npm --prefix web run test:e2e -- --grep @kernel-reliability`，
核对隔离 iframe 重试及原租约撤销、Host 拒绝超范围请求、来件登记隔离工作台
发起流程并在独立浏览器会话中打开原执行。该入口无模型或 GitHub 凭据要求，
也在 CI 的 Docker 原生验收之前运行。共享 Rust 源码扫描的自测入口为
`python3 tests/entrypoints/test_architecture_checker.py`，覆盖架构守卫、RPC
分类及锁解包检查。

工作流专项：

```bash
cargo test -p devdesk-engineering-adapters --features test-fixtures --test configured_workflows --locked
cargo test -p devdesk-adapters --features test-fixtures --test conversations --test schema_contracts --locked
npm --prefix web run build:core
python3 plugins/software-development/build.py target/web/software-development.zip
cargo build --locked -p devdesk-host
DEVDESK_E2E_PORT=4329 npm --prefix web run test:e2e
```

删除的 v3 动作/配方测试由当前执行合同回归替代。当前测试不创建占位 Agent/Session，不将端口替身结果宣称为真实模型或外部系统验收。

## 变更影响与质量证据

[模块与用例清单](../scripts/quality/pilots.json)和[归属索引](../scripts/quality/impact.py)共用 Host RPC、HTTP 合同和软件包清单。核对路径、装配入口、写入责任、直接依赖、验收和回退时可执行以下命令。

```bash
python3 scripts/quality/run.py --inventory
python3 scripts/quality/run.py --lookup workflow.execution.reconcile
python3 scripts/quality/run.py --impact tests.project plugins/software-development/runtime/worker.mjs
python3 tests/entrypoints/test_quality_impact.py
python3 tests/entrypoints/test_quality_evidence.py
node --test tests/entrypoints/ci_workflow_gate.mjs
```

`--impact` 按前置顺序列出所有命中的检查与选择理由。公共契约、权限、状态、存储、未知路径和空变更扩大到全套。开发者新增功能时，在对应模块登记实现、回退和独立检查，将跨层行为加入场景。为关键 Rust 回归登记 `required_names`，保证过滤器和实际成功日志都覆盖它。既有驱动切换、归档反馈和工程导出检查只能证明已交付的能力。后续子计划仍需追加专属场景。

推送 `main` 和 PR 只触发会读取所改文件的工作流，范围写在各工作流的 `paths`：只改文档时只跑 [docs](../.github/workflows/docs.yml)，只改 `web/` 时不跑 `rust` 和 `runtime`。发布标签和合并队列不过滤，全部运行。`e2e` 等本次提交实际触发的前置工作流都成功后开始，未触发的不等。新增顶层目录或测试目录时要登记到对应的 `paths`，`ci_workflow_gate.mjs` 会检查有没有文件不被任何工作流覆盖。GitHub 只比对差异的前 300 个文件，更大的推送之后要核对应跑的工作流是否都已启动，缺的手动触发。

[质量工作流](../.github/workflows/quality-pilots.yml)在 PR 上运行静态合同、Python 3.12 与 cloc 2.10 的规模核对、影响范围内无容器依赖的 Rust 与 Node 检查。命令为 `python3 scripts/quality/run.py --pr <基线提交> --output <新目录>`，用同一命令加 `--report` 验证。报告的 `selection.json` 分开列出完整选择和 PR 快速集合。合并队列、main 推送、每周和手动任务运行含 Release、覆盖率、Docker、浏览器与短性能的全套检查。完整报告使用 `python3 scripts/quality/run.py --output <目录> --report`，不能拼接 PR 结果。合并队列和 main 的 E2E 复用同仓、同分支、同事件、同 SHA 最新的 Rust、Web、领域发行验收与质量工作流，输出 `candidate.json`。正式发布授权不变。

报告缺项、缺少命名测试、超时、空或被替换的日志、候选不符和缺失必要产物均返回非零。使用原执行命令附加 `--retry` 复跑，首次结果与各次日志保留在 `logs/`。源码和候选 SHA 变化时必须新建目录。覆盖率按[原四个试点](../docs/plans/architecture-quality-governance/P1-P2.md)的 Rust 与 Web 口径逐文件校验分母和命中数。低于此基线时报告预警，不因用例数量增加而改写基线。

## 领域制品验收

```bash
export DEVDESK_RELEASE_OUT="$(mktemp -d)"
# 检出 scripts/release/domains.json 锁定的提交
export DEVDESK_REPORT_SOURCE=/path/to/chec-integration-test
./scripts/release/package.sh all
python3 tests/entrypoints/domain_release_set.py "$DEVDESK_RELEASE_OUT"
node --test tests/entrypoints/domain_delivery_evidence.mjs
node tests/entrypoints/domain_release.mjs "$DEVDESK_RELEASE_OUT"
```

`node --test tests/entrypoints/domain_worker.mjs` 用本机的 Node 运行内核的领域 worker 引导模块，覆盖握手、处理器调用、处理器拒绝与 worker 失败，不需要 Docker。`node --test tests/entrypoints/domain_sdk.mjs` 验证 SDK 命令行工具：引用索引与内核目录一致、init/check/build 可复现、领域工具必须指向本包注册的处理器。两者都由 `check.sh` 与 Rust 的 CI 作业执行。

用 `domain_packages.mjs` 配合解压后的 Host、Web Core 目录和软件 ZIP，验证浏览器与 Python 协议客户端操作同一领域目录、对象、流程和代次，以及真正的 Docker 处理器调用。双客户端用例在临时数据集信任测试公钥，用归档的受信任内联副本执行；默认 iframe 和强制隔离由 `browser/kernel/domain-sandbox.spec.ts` 覆盖。制品验收校验六个 SHA-256 文件，用发行 SDK 核对三包能力，验证日报 ZIP 单独激活、软件开发版本回切和重启恢复。运行前准备[领域 worker 镜像](../docs/design/run-binary.md#领域工作台独立发行)。

`entrypoints/host_tuning.py target/debug/devdesk-host` 使用临时数据集验证启动参数的保存、重启、初始化入口、项目池和 Worker 配置。浏览器用例为 `browser/kernel/host-tuning.spec.ts`。两者只验证功能。

`entrypoints/http_contract.py` 从当前目录构建一个使用旧 Workflow 和 Standard 修订的测试包来创建旧项目，再激活 `target/web/software-development.zip` 复验新旧草稿的启动以及既有流程的冻结修订。两个包使用同一组内核依赖。

## 配置加载性能

配置加载性能使用 `tests/performance/configuration_loading.py`，显式传入冻结的 Host 测试二进制、源数据库副本、全新输出目录和样本数。该入口在线备份 SQLite 并添加 `.performance-copy` 标记，只装配查询，不运行调度器、模型或 Git；普通配置与 SQLite 路径为真实实现。浏览器模式使用明确的实时模型目录夹具，配置查询不模拟，保存原始请求、导航、主线程/空闲 CPU 证据。构建与测量分开执行，基线与优化采样顺序运行。导航同时记录 RPC 数据完成时间和可操作控件出现后的两帧展示时间，避免把缓存命中的零 RPC 误报为零渲染耗时。

```bash
cargo test --locked -p devdesk-host --no-run
python3 tests/performance/configuration_loading.py --test-binary target/debug/deps/devdesk_host-实际摘要 --dataset /独立数据库副本 --output /全新证据目录 --samples 30
# 同进程切页加 --browser；每次重载浏览器配置缓存加 --cold-browser。
# 慢/失败模型目录同条件夹具加 --model-conditions；每条件 samples 次。
# release 使用 cargo test --release --no-run 产生的测试二进制。
# 优化后 RPC 采样增加 --assert-configuration-isolation，检查完整快照与事务次数为零。
node --test tests/entrypoints/configuration_query_cache.mjs
cargo test -p devdesk-adapters --features test-fixtures --test configuration_catalog configuration_source_scaling -- --ignored --exact --nocapture
```

## 工作台与存储性能

单 Host 的项目、十项目、同步突发和三包嵌套服务对照使用 `tests/performance/build_host_tuning.sh` 与 `tests/performance/host_tuning_compare.py`，负载检查、原始证据和复现命令见[并发调优执行记录](../docs/plans/host-concurrency-tuning/EXECUTION.md)。

页面交互基准是 `tests/performance/run_all.sh` 的 `navigation` 步骤（`workbench_fixture.py --browser` 调用 `workbench-navigation.mjs`），场景与回归门禁见[性能基准说明](../docs/benchmarks/README.md)。除左侧入口、顶部标签、项目切换和冷启动外，它还覆盖角色经验筛选、角色经验展开快照、打开 Agent 讨论、切换执行轮次和项目级材料深链。夹具需要先跑完一条工作流，因此要求 Docker 与托管 Pi Harness 镜像（缺少镜像时自动构建，需要联网）；模型由脚本内的本地假服务应答，不调用真实模型。单独运行：

```bash
env DEVDESK_BROWSER_SAMPLES=10 DEVDESK_COLD_SAMPLES=5 .venv/bin/python -B tests/performance/workbench_fixture.py \
  --host target/release/devdesk-host --web-dir web/dist/core --package target/web/software-development.zip \
  --output target/perf/navigation --history 20 --browser
```

针对改版前界面和接口的历史重放脚本，以及依赖它们的重置恢复探针 `workbench_reset_recovery.py`，已于 2026-12-24 删除，需要时从 git 历史读取（提交 `bfe798b6` 仍包含它们）。重置过程中强制退出 Host 的恢复目前没有脚本覆盖。当时的记录见[工作台存储验收记录](../docs/plans/workbench-storage-performance/VALIDATION.md)和[交互时延验收记录](../docs/plans/workbench-latency-slo/VALIDATION.md)。

## 单 Host 并发验收设计

[底层并发重构方案](../docs/plans/single-host-concurrency/PLAN.md) 和 [100 前端验收合同](../docs/plans/single-host-concurrency/ACCEPTANCE.md) 定义待实施的并发测试入口、数据规模、负载与门禁。目标是单 Host/SQLite 在工作流持续推进时支持 100 个活跃 Web 前端，覆盖同项目热点、多项目独立选择、持续混合读写、突发竞争与重连。现有 `configuration_loading.py` 关闭调度器，只能作为离线查询基准，不能代替该验收。

正式容量成绩使用固定 release Host/Web、独立数据集、独立负载发生器和实际工作流推进证据；可控原生端口夹具与真实 Docker/Git 执行分别出具结果。测试脚本、100 前端浏览器队列及正式验收尚待实施，不能将文档门禁记作通过。

## 真实资源检查

```bash
./scripts/check/check-live.sh --groups git,docker,permissions
```

真实 Docker 用例要求预先存在固定镜像，验证 Node Red/Green、环境故障、停止/清理、资源归属、嵌套权限和私有状态。Git 用例创建真实临时仓库，验证单父候选、CAS、过期目标、幂等与恢复；不需要 GitHub。

完整 Docker 外部验收覆盖原本 `#[ignore]` 的测试：命令 Red/Green、Delivery、Docker 资源、DSH 服务商、权限、运行资源、HTTP/MCP/OAuth。执行前从实际测试二进制枚举每个套件，并逐项核对执行数量；Codex/DSH 镜像须通过环境变量显式选择，不回退旧版固定标签。它们保留显式入口以免便携单元测试隐含要求 Docker；E2E CI 实际执行这些测试，不只编译或列出它们。

```bash
# AppArmor Linux 宿主先加载已有的命名策略，不修改 docker-default 或全局限制。
sudo ./scripts/platform/linux/install-linux-sandbox-policy.sh --install
# 从 manifest 选定的 Harness 与 Sandbox 用 Rust 组合器生成配方并准备镜像，检查并冻结本平台 image ID。
python3 tests/entrypoints/native_acceptance.py --docker-only --prepare --reports /tmp/devdesk-native
# 加入 GitHub 专项，恢复专用仓库的既有 PR；request 为 PullRequestRequest JSON。
python3 tests/entrypoints/native_acceptance.py --prepare --github-request /专用/pr-request.json --github-repo owner/dedicated-test-repo --reports /tmp/devdesk-native-all
```

GitHub request 的 repository/number 必须指定已存在的验收 PR；测试先读取它，再按原 marker 两次恢复同一回执，并核对 number/head/marker/merged。此项需要本机 `gh` 授权，只访问专用仓库；不要用业务仓库或凭据文件代替 request。入口按测试二进制核对实际执行数量，失败不会被 skip 或重试掩盖，日志、镜像身份与源内容摘要写入指定临时证据目录；执行期间源码输入改变也会使验收失败。Pi 套件通过 Host `runtime.prepare` 准备并记录不可变镜像，再用本地模型夹具验收。Codex 和 DSH 已有准备好的镜像时可省略 `--prepare`，但必须提供 `DEVDESK_TEST_CODEX_IMAGE`、`DEVDESK_TEST_DSH_IMAGE`、`DEVDESK_DSH_MOCK_IMAGE`、`DEVDESK_TOOL_TEST_IMAGE`、`DEVDESK_ACCEPTANCE_NODE_IMAGE` 五个确切 `sha256:` ID。外部服务与模型响应使用明确的协议夹具；这不等于通过真实付费模型的工程验收。

DSH 原生 SDK 夹具使用不可变镜像和禁外网容器内的本地端点，不调用真实模型：

```bash
DEVDESK_DSH_MOCK_IMAGE=sha256:… cargo test -p devdesk-adapters --features test-fixtures --test model_providers pinned_dsh_uses_local_fixture_streams_tools_and_native_resume --locked -- --ignored
```

`tests/live/probe_workflow_workbench.py` 使用当前配置与真实执行器，在专用 GitHub 测试仓库中创建或继续运行。它不按固定业务节点推导行为。需预先配置相应 Agent；可传入精确绑定、输入及补充文本。人工确认默认保留等待，显式 `--confirm` 才确认当前版本，永远不自动覆盖失败完成条件。该入口会调用实际模型和修改测试仓库，只能显式执行；历史 v3 验收报告不代表 v4 已通过同样的原生工程验收。

两项隔离数据集的原生探针使用现有 Codex 登录文件的临时副本，退出时清理登录文件。前者验证自由业务 Role、Skill、结构化输出和后继消费；后者运行默认工程图，使用实际 Docker 测试与 GitHub PR。后者必须指定专用测试仓库，且会产生真实提交和发布：

```bash
python3 tests/live/probe_configured_workflow.py --binary target/debug/devdesk-host --codex-auth-source /专用/auth.json
python3 tests/live/probe_streamlined_workflow.py --binary target/release/devdesk-host \
  --domain-zip "$SOFTWARE_DEVELOPMENT_ZIP" --mode agent \
  --codex-auth-source /专用/auth.json --github-repo xfork24/devdesk-integration-test \
  --test-configuration /专用/项目回归.json \
  --requirement-file /专用/requirement.md --report-directory /新的证据目录 --performance
```

两者都可用 `--report-directory` 指定临时证据目录。完整工程推荐使用 `target/release/devdesk-host`。通过同一证据目录的 `--resume` 可接管原根实例，先核对中断执行，再以新执行身份重试，保留已接纳成果。工程探针默认最多等待 30 分钟，可用 `--timeout-seconds` 调整验收入口的等待时限，不改变工作流本身的预算或门禁。运行程序先复制二进制，避免同时构建影响正在执行的程序。不要把登录文件或证据写入源码目录。

自仓交付需另获明确授权。使用 `--github-repo xfork24/devdesk --mainline codex/teams-live-g1-<批次> --initial-sha <起点的40位SHA>`，并传入已核对的 `--test-configuration`。探针仅允许独立 Host。启动前在证据目录下 `data/core/github-publication-policy.json` 登记同一账号的两个目标，分别为本次分支和该分支名后追加的 `-features/*`。按实际分支保护配置策略。禁止授权 `main`。恢复时复核原分支、命名空间、起点、Host 和包。`adoption-receipt.json` 与 `start-receipt.json` 分别保留保存、启动回执。`attempts/` 下的 `usage.json` 逐页对账，订阅缺逐次费用时保留未知。探针不代签。

软件开发包支持 `--mode manual`、`--mode rust` 和 `--mode agent`。当前验收应核对完整状态、无绕过或豁免、确切人工确认、真实 Red/Green 与两类回归、原始文件和 Git blob，以及每个 Task 和 Feature 的 PR 合入与同步版本。`probe_streamlined_workflow.py` 等待根流程完成且经理关闭后才停止自己启动的 Host，并清理复制的认证。通过 `python3 tests/live/verify_engineering_evidence.py /临时证据目录` 离线复核，`context.json` 的 `suite=streamlined` 选择当前工作流，其余保留原合同。外置数据目录用 `--data-root`，要求已切换至封包读取时加 `--require-pack`。在线回归另用 `verify_project_regression.py --context /临时证据目录/context.json`，远端签收须另查 GitHub 实际回执。

`node tests/live/workflow_improvement_v07.mjs /签名的/devdesk-host /专用认证源/auth.json /新的证据目录` 在隔离项目使用当前 Web Core、软件开发 ZIP 和受限 Codex 提交经验反馈。签名调试 Host 通过显式设置的 `DEVDESK_ENV_FILE` 读取已配置的 MiniMax 凭据，DSH 使用 MiniMax-M3.1-Flash 独立评审。评审只读，工具禁网。原失败、两条留出任务、两条保留任务在两侧各运行三次。30 次纯工具运行的预算独立于模型提案、评审和反馈费用。核对真实回执、首次使用、重启后的配对结果和回退。运行会消耗模型额度，确认由获授权的测试程序严格比对项目、请求、版本和预演摘要后代办，不能用于独立真人签收。附加 `--check` 只准备环境、核对权限并打开讨论。每次退出清理私有凭据副本和临时数据集，证据目录保留回执编号与截图。

发布包中的核心权限预设由 `domain_release.mjs` 和 Rust 权限回归验证。其他 `tests/live/` 探针覆盖凭据、供应商协议、安装、经验和外部接入。运行前阅读其参数和外部依赖。

macOS 钥匙串的后台调用和显式授权隔离由 `cargo test -p devdesk-adapters --lib credentials_macos` 检查。签名后的 Host 可用独立测试数据集验证系统钥匙串访问。Linux Secret Service 与权限后端须在 Linux 实机单独验证。

日志、JSON/JSONL、截图和临时脚本写入临时目录；计划目录只保留 Markdown 计划、合同和执行报告。

Harness 编排回归由 `crates/adapters/tests/orchestration.rs` 验证显式驱动、版本、替代材料、绕过、有界委托和原生调用来源。`tests/entrypoints/dataset_protocol.py` 覆盖空目录初始化及不兼容旧库保护。离线迁移的当前目标为全局 v24、v25 → v26，项目及讨论 v64、v66 → v67。迁移到 v65 时的验收结果和旧项目只读导出见[存储兼容性验收](../docs/plans/architecture-review-2026-12-11/storage-compatibility/ACCEPTANCE.md)。

使用存储基线兼容的旧版 Host 时，可用本地模型重演旧讨论、权限漂移、后继会话与升级后的 Pi 工具链。探针创建隔离数据集并执行实际 Docker，无需系统凭据。历史 v24 Host 的 v62 项目及讨论使用只读导出验收。

```bash
python3 tests/entrypoints/pi_harness.py --binary target/debug/devdesk-host \
  --v25-binary /path/to/previous/devdesk-host --reports /tmp/devdesk-pi-upgrade
```

同一入口以 `--provider opencode` 或 `--provider mcode` 核验正式 Runtime 配方、续跑、取消、冻结权限、两个依赖步骤的实际平台回执及项目 HTTP 回执。可加 `--v25-binary` 使用批次 A Host 先准备隔离数据集，验证批次 B 更新目录和显式重绑后的历史恢复。

```bash
python3 tests/entrypoints/pi_harness.py --provider opencode \
  --binary /path/to/release/devdesk-host --reports /tmp/devdesk-opencode-product
```

托管 Codex 镜像可独立验证 app-server 动态工具、长正文、重启恢复和中断。先由隔离 Host 的 `runtime.prepare` 获取该版本 Codex 的 `artifact.image_id`，将此值赋给 `CODEX_IMAGE_ID`。使用容器内部回环模型，无凭据，不执行原生命令。这项检查不覆盖 Host 的账号绑定、沙箱命令执行和真实订阅验收。

```bash
docker run --rm -i --network none --tmpfs /state:mode=1777 --tmpfs /work:mode=1777 \
  -w /work --entrypoint node "${CODEX_IMAGE_ID:?}" --input-type=module - \
  < tests/entrypoints/codex_offline.mjs
```

批次 B 的 `harness_g0.py` 在真实容器中运行固定版本的 OpenCode、mcode 或 ZCode，使用宿主回环上的测试模型和 MCP 服务。它在全新的报告目录保留协议与 HTTP 审计供 P0 核对。`--image` 接受预先准备的镜像。磁盘空间有限时，OpenCode 可选 `--executable` 挂载已校验的 Linux 二进制，mcode 和 ZCode 可选 `--installation` 挂载容器内安装后的 npm prefix。相关版本和结果见 [Harness 实施记录](../docs/plans/harness-shared-foundation/EXECUTION.md#macos-验证结果)。

```bash
python3 tests/entrypoints/harness_g0.py --provider opencode \
  --image node:24.13.0-bookworm-slim --executable /path/to/verified/linux/opencode \
  --reports /tmp/devdesk-opencode-g0
```

Linux 宿主需用 `--listen` 指向本地 Docker 网桥地址。mcode 可以在两次运行中分别验证项目配置发现和 `--mask-project-config` 下的只读覆盖。ZCode 的 `--zcode-account-probe` 在断网容器中验证账号请求关联、宿主拒绝供给的终态，以及夹具认证能进入模型请求阶段。

`tests/live/probe_harness_orchestration.py` 使用实际 Codex 团队主管和业务 Agent，验证运行时绕过、实际平台调用及暂停重启后的后继 Session。`probe_streamlined_workflow.py` 使用独立数据集、专用 GitHub 仓库与真实 Codex、Docker、Git 执行默认 Feature/Task；人工确认精确绑定当前材料，不覆盖拒绝。二者必须显式提供二进制与认证源；临时复制凭据在退出时清理。

`tests/live/probe_mixed_harness_workflow.py` 为六个通用岗位中的五个配置测试专用 Agent，在独立验收 ZIP 中验证五种 Harness 的调度、冻结模型、产物及 Codex 调度回执。提供 MiniMax Key、签名 Host、真实 Codex 认证源、软件开发 ZIP 和新证据目录。`--feature-entry` 使用标准出厂 Agent 验证 Feature 启动至第一个人工门禁。

`tests/live/probe_default_combinations.py` 对每个出厂默认的 Harness 与模型组合各跑一轮只读会话，检查可见工具、写入被拒、首轮输出封套和限流错误分类。不带 `--run-real-sessions` 时只列出要覆盖的组合，不连接 Host，不启动容器，不调用模型：

```bash
python3 tests/live/probe_default_combinations.py                                  # 只列出组合
DEVDESK_VERIFY_ACCESS_TOKEN=<Host 令牌> python3 tests/live/probe_default_combinations.py \
  --run-real-sessions --url http://127.0.0.1:<端口> --report /新的/smoke.json      # 每个组合一次真实模型调用
```

目标 Host 须已启用软件开发包、准备好运行时并登录各供应商。探针新建自己的项目，不改动已有项目。`--harness pi` 可只跑一种，`--every-role` 覆盖全部默认岗位。没有真的遇到限流时，限流一项改为回放该 Harness 的已录拒绝，报告里标为 `recorded`。判定规则的离线测试为 `python3 -m unittest discover -s tests/live -p test_probe_default_combinations.py`。

Standard 捕获、采用、历史冻结与项目隔离由 `crates/adapters/tests/standard_snapshots.rs` 覆盖。当前出厂精简版的真实完整工程使用 `probe_streamlined_workflow.py`；`probe_standard_snapshots.py` 和 `verify_standard_history.py` 保留用于旧版本独立两 Task 的历史证据复核，不作为当前出厂默认验收入口。

Workflow 执行性能的显式组件入口为 `crates/adapters/tests/workflow_performance.rs`，通过 `DEVDESK_WORKFLOW_PERF_OUTPUT` 指定全新输出文件，测量确定性隔离流程；`frozen_history_performance.rs` 只读取明确选择的备份，使用 `DEVDESK_HISTORY_DATASET`、`DEVDESK_HISTORY_PROJECT` 和 `DEVDESK_HISTORY_OUTPUT`。两者默认 ignored，不启动模型或恢复原 worker。它们不是 100 前端或完整原生往返验收。

隔离数据集上的显式执行入口覆盖本地交接、真实工具和真实模型。

- `python3 tests/performance/workflow_handoffs.py --host /冻结的/devdesk-host --web /Web-Core --output /新的证据目录` 使用正式 Host 调度器连续运行独立的 Rust 控制流程，关联前序接纳和后继派发的持久事件。保存每次交接以及对应的决定 ID 和事件游标，P95 超过 500 ms 时返回失败。
- `DEVDESK_WORKFLOW_LIVE_OUTPUT=/新的证据目录 cargo test --release -p devdesk-host actual_git_docker_workflow_handoffs -- --ignored --nocapture`：真实 Host 调度、SQLite、Git、Artifact、6 次 Docker Node 测试。初始化场景用实际本地 Git 回执登记工作空间，生产推进使用正常 Rust driver；不模拟 Docker/工具/接纳，不调用模型或 GitHub。
- `python3 tests/performance/workflow_runtime.py --binary /冻结的/devdesk-host --codex-auth-source /专用认证源/auth.json --output /新的证据目录`：实际 Codex 经理与 Agent 完成独立流程，输出原生收包到写入、经理/Agent 耐久登记、逐调用 native_phase 及启动时间线。需开启对应源码测点；认证只用于显式真实模型验收，退出删除临时副本。`--frontends 16` 或 `--frontends 100` 增加同机 HTTP/SSE 请求和独立 Draft Feature 写入，同时记录计划发送时间和实际响应。真实浏览器及独立负载机使用容量合同中的长跑验收。
- `python3 tests/performance/step_gaps.py <项目目录>` 只读解析真实项目库，列出每一步从可以执行到派发、从完成到接纳的等待，并归因为等人、等额度、并发已满、主管思考、等委托、等操作员推进（`manual` 方式）、Host 停机或原因不明。已打包归档的流程也能读。停机时间不在库里，用 `--record run.jsonl` 或 `--host-log` 提供。
- `python3 tests/performance/cluster_latency.py --container <PostgreSQL 容器> --after <游标>` 从生产集群的 `runtime_events` 计算受理到开始、步骤之间和完成的 P50、P95、P99。`--slots` 查出有空闲执行位却等待超过 5 秒的请求。有请求没有完成事件时报错。
- `python3 tests/live/probe_native_shutdown.py --binary /冻结的/devdesk-host --codex-auth-source /专用认证源/auth.json --output /新的证据目录`：实际经理原生请求时发送 SIGTERM，验证 Host 清理、旧 writer 撤权、重启不重发原输入，随后由后继经理自主完成独立技术流程。加 `--during-startup` 在实际容器运行、首条输入尚未消费时停机，另核对 consumed=0。它不是业务 Feature 的恢复入口。

`python3 tests/entrypoints/host_launcher.py` 在 macOS 以一次性 worker 验证独立进程组、SIGTERM/SIGHUP 转发、退出日志、子进程清理，以及同一数据目录的固定运行路径和并行启动互斥。其他系统显式跳过。测试替换签名验证，子进程和信号使用生产启动器。

## 团队主管自主 Feature 验收

默认工程探针以 start_workflow=false 保存草稿，再通过一次 workflow.start 启动 agent 根驱动。新场景不注入 business_facts、不发送编排指导。人类审批必须由经理先发起并准备材料，操作者在团队主管页面作出决定；探针只观察。严格 unattended 仍单独表示不能出现任何人类决定，不能通过删除默认确认点获得该成绩。

完成后 engineering_evidence 调用 autonomous_orchestration，审计原生 Turn 输入、Controller/Segment 来源、零补充指导、原始人类决定、计划和全部工程证据。其负向回归为 python3 -m unittest discover -s tests/live -p 'test_autonomous_orchestration.py'。真实页面的只读验证入口为 node tests/live/verify_manager_page.mjs /证据目录/human-request-ID.json，检查本轮材料、上下文、执行记录的真实导航及桌面/窄屏截图；不提交人类决定。


## 工作流读取与审批观察专项

`python3 -m unittest discover -s tests/live -p test_workflow_observer.py` 覆盖精简版和子流程探针审批请求先保存后检查、诊断失败继续观察、重启端口变化和原件不可覆盖、两类材料联合覆盖、确切版本及只读观察。生产命令合同另由 `configured_workflows` 中的 `human_interaction_uses_production_union_and_exact_execution_context` 验证；单独运行适配器测试时加 `--features test-fixtures`。这些入口不调用模型或推进真实 Feature。

`tests/performance/workflow_reads.py --test-binary <release测试入口> --dataset <专用兼容备份> --output <新证据目录> --samples 200` 通过关闭调度的实际 HTTP 服务测 control、状态页及执行详情，保留逐请求错误、bytes、内容摘要和 trace 关联。结果只用于本机定位，不等于原生往返或正式容量。`joint_frontends.py --browser` 的 1/2 页面诊断支持混合读、写和导航，较高并发仍分别记录动作数和真实 RPC；导航取消只对已观测到的只读请求单列，修改失败不豁免。

`joint_frontends.py` 的本机协议模式可用 `--scale 1 --projects 10 --seconds 120 --renew --trace --sse-configuration --sse-reconnect --reconnecting-clients 10`，让 10 个客户端各重连 10 次，剩余客户端维持连接。输出 `sse-reconnections.json` 记录重连游标、收到首条消息和读回项目状态的时延。

`DEVDESK_STORAGE_PROFILE_OUTPUT=/tmp/全新目录 cargo test --release --locked -p devdesk-adapters --features test-fixtures --test workflow_storage_scaling workflow_storage_growth_profile -- --ignored --exact --nocapture` 创建四个隔离数据集，分别测冷实例数、当前 DAG 及真实历史尝试的十倍增长；每项预热另存、30 个组件样本，保存版本回读、WAL/checkpoint、进程 I/O 及完整性结果。只测空正文 Control 和可信单步骤存储 patch，没有模型、外部 writer 或业务并发，不代表业务延迟、真实执行或容量通过。使用归档二进制时把构建与采样分开。

预算专项在 `configured_workflows` 中用可控 UTC/单调时钟、真实 SQLite 验证显式 time_limits v1 的 Human 截止、签署/补充输入、技术重试/重启、时钟倒退及计划采用；缺省旧预算的序列化由 schema_contracts 验证。新项目基线为 62，支持显式迁移 60 和 61。旧 59 数据集拒绝测试核对原文件字节未改写。

`DEVDESK_TRANSACTION_PROFILE_OUTPUT=/tmp/全新文件 cargo test --release --locked -p devdesk-adapters --test resource_commits transaction_observation_profile -- --ignored --exact --nocapture` 在新全局库交错执行启用/关闭 Trace 的同尺寸提交，预热另存，分别保存千样本。计时不含报告文件/日志输出，结果只定位内存观测开销；逐事务记录的上限、冲突/回滚、重放及内容排除另有默认回归。

`configured_workflows::out_of_bounds_review_is_repaired_by_lint_in_the_same_turn_before_admission` 使用真实 SQLite 和生产原生工具桥合同，验证 63 行文本的越界草稿先被 lint 拒绝、同一 Turn 依照冻结位置指导修正后接纳，没有新评审尝试或历史覆盖。该确定性端口测试不调用付费模型。

## 运行与改进抽检

下列命令从仓库根运行。将脱敏的输入、启动回执和报告保存在仓库外的 `$E`，按[阶段五](../docs/plans/agent-teams-roadmap/05-operations/PLAN.md)预先登记样本。首轮只打印登记摘要，独立复核人封存摘要。带 `--frozen-digest` 的复算拒绝改题。与 Host 连接的入口沿用本机测试会话，读取项目绑定代次。只有 `--launch` 会发起新工作。

```bash
python3 tests/live/project_operations.py "$HOST" "$PROJECT" "$ROOT" > "$E/first.json"
python3 tests/live/project_operations.py "$HOST" "$PROJECT" "$ROOT" --previous "$E/first.json"
python3 tests/live/operations_cohort.py "$E/cases.json"
python3 tests/live/operations_cohort.py "$E/cases.json" --frozen-digest "$CASES_SHA" --url "$HOST" --launch "$CASE"
python3 tests/live/operations_cohort.py "$E/cases.json" --frozen-digest "$CASES_SHA" --url "$HOST" --readbacks "$E/business.json"
python3 tests/live/first_use.py "$E/roster.json"
python3 tests/live/first_use.py "$E/roster.json" --frozen-digest "$ROSTER_SHA" --observations "$E/first-use.json"
```

- [业务样本与反例](live/test_operations_cohort.py)给出登记数组与读回格式。交付、对照、恢复、升级、终态反查分组为 `delivery/control/recovery/escalation/trace`。每项冻结独立对象、版本、配置、命令 ID 和业务判据。目标入口用 `goal_only`，对象填项目，配置填包摘要，输入为目标文字的规范 JSON 摘要。四模式对照采用各自已保存的配置。读回按案例 ID 建索引，记录外部事件序列、实际结果、可用时间、决定与介入。效果未明时只查回，重新发出会判失败。计价由 Host 明细复算，业务判据和外部回执由独立复核人确认。
- [首用记录样例](live/test_first_use.py)覆盖参与资格、任务轮换、双观察者、求助和超时。复核失败原因填 `failure_category`，分歧另附裁定。O17–O18 必须使用未参加演练的新参与者。浏览器专项 `tests/browser/kernel/operations.spec.ts` 需要含 jsonschema 的 Python 环境，公开制版包只验到目标启动，权限冲突和会签用响应回放。

```bash
python3 scripts/quality/run.py --baseline HEAD^1 --output "$E/quality/$(git rev-parse HEAD)" --report
python3 scripts/quality/cohort.py "$E/blind.json"
python3 scripts/quality/cohort.py "$E/blind.json" --frozen-digest "$BLIND_SHA" --root "$E/quality" --faults "$E/faults.json"
python3 tests/live/learning_cohort.py "$E/learning.json"
python3 tests/live/learning_cohort.py "$E/learning.json" --frozen-digest "$LEARNING_SHA" --url "$HOST" --readbacks "$E/observations.json"
```

- 每个候选使用同一基线、输出路径运行既有质量步骤。带 `--report` 只复核证据并写 `impact.json`，不会执行缺失步骤。O19 盲核对文件用 `start` 排除起始基线，`end` 包含末次候选，两者均为完整 SHA。`reviews` 按首父顺序逐项登记 `head/author/reviewer/blind/layers/required`。四次隔离注入 `contract/empty/missing/performance` 分别提供 `output/step`，契约和性能另填日志中的 `failure_marker`。保留原始路径及候选工具版本用于重新核验。
- O20–O22 登记 `platform/rejection/rollback` 的 `project/request` 和四个 `groups`。主管与专职各用一项 `workflow/skill`，两个不同项目各用一项 `team`。每组冻结 `id/project/kind/assessor/currency/max_micros/repetitions/cases`。岗位填 `request`，团队填 `metric/adopted_at/cycles`，每个角色登记 `role/kind/first/second` 两次采用。每个新任务冻结输入、环境摘要和验收规则，环境的取值见 [read_run](live/learning_cohort.py)。关联 SDK 采用时，另填 `package` 为采用回执的 `applied`，复核时提供 `package_receipt` 原件。
- 后继读回文件用 `rollback_run` 和按组 ID 索引的 `groups`。每组的 `samples` 沿用 [配对顺序及反例](live/test_learning_cohort.py)。团队另附 `handoff/conflict/refusal` 和第 7、30 天的 `reviews`，逐期记录 `at/source/applicable/used/recurrences/declined/fallbacks`。首次准入依据 Host 的独立配对评审，所有新任务另计，未满观察期保留待验。
