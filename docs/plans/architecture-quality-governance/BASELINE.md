# P0 基线报告

## 基线身份与验收范围

2026-12-11（UTC+08:00）开始时，本地 `main`、`origin/main` 与 `git ls-remote` 返回的提交同为 `6a631aee886d385e35bd812cce8361335ff0be2a`，工作区干净。本轮运行使用该提交的源码及锁定依赖，交付 [架构–功能地图](ARCHITECTURE-FUNCTION-MAP.md)。先验证工作流重试与恢复，再盘点配置采用与冻结、纯 L0 通用工作区、工程候选回归与合入。

| 环境 | 实际配置 |
|---|---|
| 主机 | macOS 26.7.3（25G342），Apple M1 arm64，8 核，16 GiB 内存 |
| 工具链 | Rust/Cargo 1.99.1，Node 24.13.0，npm 11.6.2，Python 3.12.14（项目虚拟环境），Playwright 1.65.0，Chromium 158.0.8127.18 |
| 容器环境 | Docker Engine 29.10.1（Linux），Node 交付镜像按 digest 固定 |
| 构建 | Rust 使用 `--locked`，Web 使用 `npm ci`。本机 Host 是同提交的 debug 构建，Web Core 使用生产构建，领域 ZIP 以各包入口单独构建 |
| 隔离 | 测试使用临时数据集、环回监听及测试会话。浏览器的工作流故障响应由现有夹具注入 |

原始输出保存在本地 `review/architecture-quality-governance/p0-6a631aee/`。下面的锁定提交与 [上一轮联合验收](../architecture-review-2026-12-11/INTEGRATION.md#联合验收) 的测试与性能数据分别记录。

## 静态与制品检查

| 检查 | 本轮结果 | 本地原件 |
|---|---|---|
| `./scripts/check/check-architecture.sh` | 通过。包含 Rust 分层、纯领域、应用权威、锁和领域边界。工程词汇命中 0，工程历史债务命中 0 文件、0 处 | `architecture.log` |
| `node scripts/check/check-web-boundaries.mjs` | 通过。Web Core 反向引用、领域越界引用、工程词汇命中皆为 0 | `web-boundaries.log` |
| `python tests/entrypoints/rpc_contract_inventory.py` | 通过。289 条内核与 23 条工程 RPC 契约、13 个 HTTP 路由、62 个非方法字面量 | `rpc-inventory.log` |
| `npm --prefix web run build:core` 与两个领域 ZIP | 构建通过。软件开发 `0.6.51`，428 个归档条目。电商 `0.1.20`，89 个归档条目 | `web-build.log` |
| `target/debug/devdesk-host capabilities --print` | Host `0.6.0`、领域协议 `3`。扩展快照列出 `core.workspace/1`、`engineering.git/1` 和 `engineering.tests/1` | `host-capabilities.json` |

| 制品 | SHA-256 |
|---|---|
| Debug Host | `0bc2c29f904550631e0d9606080a7fe0cb30e765933aca1027ee7bfdb2106c0b` |
| Web Core 清单 | `82ef94605656937c2d9e6d5c9877b626dab6ea8a5f2efa1220ce15bc068a195b` |
| 软件开发 ZIP | `a9b2e5d8d429755efe150e97a68ff612f038e001a425a1093ae8723aa4826995` |
| 电商出库 ZIP | `27961a8c40db7b7d6759cea7438b473a56fbb5fc074759be0b3849fd7e5ae6d8` |

Web Core 摘要取自按路径排序的逐文件 SHA-256 清单。依赖锁、制品及清单校验值见 `artifacts.sha256.txt` 和 `web-core.sha256.txt`。软件开发浏览器夹具使用上述 ZIP 的测试签名副本启用受信内联模式。Rust 夹具使用基线提交内已归档的两份 ZIP，版本和独立摘要见 `fixture-archives.txt`。

## 试点一 · 工作流重试与恢复

按三项可观察结果拆分验证。第一，已确认无副作用的技术失败可以受控重试，重试引用原冻结输入，保留原执行和尝试预算。第二，结果未知时先核对原操作，原写者未撤销或可能已开 PR 时阻止自动重发。第三，主管待办、步骤卡和回执读回引用确切执行，重复命令保持同一业务结果。

### 分层证据

| 验证层 | 本轮结果与边界 | 本地原件 |
|---|---|---|
| Core 重试与核对规则 | 2 项通过，涵盖原写者权威已撤销，以及证明未发生业务副作用后才允许重试 | `reconciliation-unit-selected.log` |
| SQLite 幂等与版本 | 12 项通过，1 项默认忽略。并发重放只提交一次，同版本竞争和事务回滚保留一致状态 | `resource-commits.log` |
| 工作流编排和会话 | `configured_workflows` 127 项、`orchestration` 96 项、`conversations` 14 项通过。包括外部结果未知、Host 中断后拿回原回执、故障重试预算和旧写者撤销 | `configured-workflows.log`、`orchestration-conversations.log` |
| 冻结输入与工程副作用 | 已验证无效结构化输出后重试创建新执行且输入不变、重启延续同一逻辑预算、确认候选分支不存在后可受控重试、已授权 PR 创建时维持未知状态并阻止重发 | `configured-workflows.log` |
| 软件开发交付政策 | 4 项通过，验证确切版本、人工批准、独立 Green 及准许跳过回归的条件 | `domain-delivery-evidence.log` |
| 工作流浏览器 | 6 项通过。涵盖主管恢复、原冻结来源、回执版本和命令身份、核对失败回显、取消后的禁重试 | `browser-recovery.log` |
| 真实 Host 生命周期 | 1 个初始化胜者，99 个同版本冲突，过期实例指令被拒绝，响应丢失后取回原回执 | `host-lifecycle.log` |

应用层、页面及 Host 生命周期分别提供证据。真实 Host 下从浏览器按钮到真实工程侧副作用、断线后核对再恢复的单条链路留作端到端回归缺口。

### 复跑入口

```bash
cargo test --locked -p devdesk-core --lib workflow_reconciliation::tests
cargo test --locked -p devdesk-adapters --test resource_commits
cargo test --locked -p devdesk-adapters --features test-fixtures \
  --test orchestration --test conversations
cargo test --locked -p devdesk-engineering-adapters --features test-fixtures \
  --test configured_workflows
node --test tests/entrypoints/domain_delivery_evidence.mjs
python tests/entrypoints/lifecycle_contract.py target/debug/devdesk-host

npm --prefix web run test:e2e -- workflow-read-isolation.spec.ts \
  --grep 'reconciliation shows|cancelled workflow|passing Red baseline|original draft versions|paused root manager|Agent 模式在经理页展示步骤人工确认'
```

浏览器入口预先构建 `cargo build --locked -p devdesk-host`、`npm --prefix web ci`、`npm --prefix web run build:core` 和 `python plugins/software-development/build.py target/web/software-development.zip`，并准备 Playwright Chromium。测试启动实际 Host 和 Web Core，故障与状态切换由对应 Playwright 用例的 RPC 夹具提供。Rust 集成用例通过生产应用层和真实 SQLite 执行，Harness、Git/托管等端口按用例明确选用真实本地实现或替身。测试类型和制品边界见 [现有测试入口](../../../tests/README.md#默认检查)。

## 试点二至四 · 入口、已测范围与待补证据

| 试点 | 现有入口及本轮采样 | 后续完整验证与预算 |
|---|---|---|
| 配置采用与冻结 | `cargo test --locked -p devdesk-adapters --features test-fixtures --test standard_snapshots` 通过 8 项，含同一 Feature 的两个 Task 采用不同规范、修改后重开仍读原历史。实际 Host 新旧包/新旧草稿入口为 [HTTP 契约](../../../tests/entrypoints/http_contract.py)，配置性能入口为 [配置加载诊断](../../../tests/README.md#配置加载性能) | 本轮未运行整组 Host 旧包、升级和发布矩阵。持续报告需关联保存回执、新运行及旧运行各自的配置标识、摘要和重新打开结果。配置简单切换及复杂闭包可按工作台 P95 200 / 500 ms 的动作分类选样 |
| 纯 L0 通用工作区 | `cargo tree --locked -p devdesk-host --no-default-features --edges normal,build` 无工程 crate。`cargo test --locked -p devdesk-host --no-default-features pure_l0_host_runs_non_engineering_domain_and_gates_engineering_packages` 通过 1 项，验证通用扩展仍注册、缺工程能力时拒绝软件包、可激活非工程夹具。通用租约、快照及导出入口在 [工作区适配回归](../../../crates/adapters/tests/phase4_l2_capabilities.rs) | 本轮未全跑纯 L0 发布制品、通用工作区真实 Worker 与租约端到端组合。建立纯 L0 启动到自检可用的测量，拆出本地交接与外部准备时间，并以默认 Host 对照 |
| 工程候选回归与合入 | `configured_workflows` 的实际本地 Git 用例与 4 项交付政策检查均有入口。额外直跑 [Docker 交付夹具](../../../crates/engineering-adapters/tests/delivery_acceptance.rs)，1 项通过。真实 Git 生成基线、源与候选，真实 Docker 生成 Red、Green 和候选回执 | 本轮覆盖本地候选与测试合同。真实 GitHub PR、完整 Feature 的项目源/候选回归、候选更新后的再审批和合入回执另做场景验收。性能按候选准备、容器排队/启动、实际测试、回执接纳各段采样 |

两个附加浏览器用例通过。使用默认 Host 验证空领域自检生成并由操作者确认回执，以及旧 Standard 可查看、项目草稿继续引用确切版本。前者补充 `--no-default-features` 的扩展准入证据。原件见 `other-pilot-browser.log`。

Docker 夹具使用固定镜像 `sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f`。Red 的断言在基线 `e39b130abf0c61c6c90ce8eb0598651bf85a5181` 如期失败，Green 在源 `66bf2e686261791c43d98a25a432ec366985ea6e` 通过，候选 `4de67615038cd76f50ed3579de3424cadc4f359b` 的同项测试通过。原始回执摘要、镜像和 Git 对象标识见 `delivery-docker.log`。失败样本是夹具验证的预期 Red 结果。

```bash
image_ref=node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f
image_id=$(docker image inspect "$image_ref" --format '{{.Id}}')
DEVDESK_ACCEPTANCE_NODE_IMAGE="$image_id" cargo test --locked \
  -p devdesk-engineering-adapters --features test-fixtures --test delivery_acceptance -- \
  actual_docker_red_green_candidate_reports_and_git_diff_match_their_specs --exact --ignored
```

## 目录重构候选

审查了七个 Rust crate 的生产目录、公开模块声明、装配和源码路径依赖。归并了 167 个 Rust 文件，Rust 源码根目录的直接文件数从 98 降至 11。另将软件开发包的 18 个工作流 Web 文件集中到主管、执行记录和材料模块。新增的模块根和从 Domain 根提取的错误、项目记录由现有根重导出。完整模块入口和独立验收命令见 [Rust workspace 模块入口](ARCHITECTURE-FUNCTION-MAP.md#rust-workspace-模块入口)，文件级统计见候选目录下的 `crate-inventory.tsv`、`rust-moves.tsv` 和 `moves.tsv`。

185 个迁移文件中，161 个内容逐字节相同。其余 24 个迁移文件的差异集中在引用路径、模块连接和格式。逐文件核对见 `move-content-audit.log`。

- `adapters` 已按配置、Harness、领域包、运行时和存储分组，保留现有布局。工程适配包原 `tests.rs` 是生产执行器，物理归到 `execution/command_tests.rs`，库的既有访问入口继续可用。
- 发现架构锁检查依赖具体源码路径。三处路径已随模块更新，检查继续覆盖同一组锁边界。Domain 有四个物理路径参与 Harness 自身源码指纹，保持这些路径和内容，避免目录归并触发旧绑定的构建指纹变化。
- Cargo 依赖与 feature、Schema、SQL、出厂目录、RPC 登记及领域包清单与原基线一致。领域包 Web 的静态引用和动态加载边界仍可分别核对。错误诊断的源码位置反映归并后的路径。

原基线和候选的原始证据分别保存在 `review/architecture-quality-governance/p0-6a631aee/` 和 `review/architecture-quality-governance/p0-module-reorganization/`。

Host `capabilities --print` 的 JSON 逐字节一致。软件开发 ZIP 摘要仍为 `a9b2e5d8d429755efe150e97a68ff612f038e001a425a1093ae8723aa4826995`。候选 Debug Host 摘要为 `711d54ddbf9605cfad7bd427366c8b240821f021ced01c5066f29b10ec94ba1d`，源码差异摘要和制品清单见候选目录的 `code-diff.sha256.txt` 与 `artifacts.sha256.txt`。

### 候选验证结果

| 验证 | 结果 | 候选原件 |
|---|---|---|
| Rust 全 workspace | `cargo test --workspace --locked` 通过 941 项，0 失败，41 项默认忽略。69 个测试目标含文档测试。工程配置工作流 127 项、编排 96 项、会话 14 项复跑均通过 | `workspace-tests.log`、`workspace-test-counts.txt` |
| L0 独立 Host 单元与集成入口 | `cargo test -p devdesk-host --no-default-features --locked` 通过 67 项，2 项显式基准默认忽略 | `pure-l0-host-tests.log` |
| Rust 与静态架构 | workspace 和纯 L0 Host 的 Clippy 均以 `-D warnings` 通过。rustfmt、Rust 与 Web 分层、RPC inventory 通过 | `workspace-clippy.log`、`pure-l0-clippy.log`、`architecture-workspace.log`、`rpc-inventory-workspace.log` |
| 软件开发与空领域浏览器回归 | 11 项通过。覆盖基线中的 6 项重试与恢复、2 项配置/空领域自检，以及 3 项材料与执行记录路径 | `browser.log` |
| 前端构建与静态检查 | Web TypeScript、ESLint、迁移文件的 Prettier 与软件开发包构建通过。包内动态导入与工作台制品摘要相同 | `web-typecheck.log`、`web-lint.log`、`software-package-build.log` |
| 真实 Host 生命周期与本地工程交付 | 初始化竞争、过期实例和断线恢复通过。真实 Git/Docker 复验候选与 Red/Green 回执，1 项通过 | `lifecycle-workspace.log`、`delivery-docker-workspace.log` |

### 本机工作流交接对照

使用 [Host 工作流交接探针](../../../tests/performance/workflow_handoffs.py) 在同机、同 Web Core 和同夹具包上做三轮基线与候选对照。每次启动独立数据集，完整运行 6 条各 12 步的控制流程。样本来自 SQLite 里前一步接纳和后一步派发的持久事件，覆盖真实 Host 调度。每轮基线和候选各有 66 次交接，均使用 Debug Host。

| 本机采样条件 | 原始 `main` 的 P50 / P95 / P99 | 目录候选的 P50 / P95 / P99 |
|---|---:|---:|
| 并行运行整仓测试，基线先测 | 38 / 41 / 49 ms | 39 / 43 / 55 ms |
| 整仓测试结束，基线先测 | 38 / 41 / 46 ms | 38 / 44 / 141 ms |
| 整仓测试结束，候选先测 | 38 / 42 / 90 ms | 38 / 41 / 55 ms |

三轮均通过探针的 500 ms P95 检查。候选第二轮出现 1 个 141 ms 样本，逆序复测未复现。样本数适合诊断本机调度路径，尾延迟仍需用固定负载和 Release 制品验证。原 `workflow_performance` 组件夹具在原基线的 `project.create` 上返回 `method_not_found`，未产出有效样本。替代探针复跑时，以保存的基线 Host 和重建后的候选 Host 分别运行，使用全新的输出目录。两侧结果及事件原件在 `workflow-handoffs/`、`workflow-handoffs-quiet/` 与 `workflow-handoffs-repeat/`。

```bash
python tests/performance/workflow_handoffs.py \
  --host "$host_binary" --web web/dist/core \
  --runs 6 --steps 12 --output "$new_evidence_dir"
```

## 架构与质量基线的缺口

| 项目 | 本轮可核对的基线 | 待补证据 |
|---|---|---|
| 场景与功能定位 | 4/4 个试点可反查，引用的 11/11 个代表模块均有源码、契约和验证入口。地图链接与模块 ID 已逐项检查 | 全量模块和生产源码分母、依赖入出度、环和私有面使用、实际变更的定位与测试选取数据 |
| 分层与领域中立 | 现有架构守卫的工程词汇和历史债务均为 0，Web 越界计数均为 0。纯 L0 生产依赖树没有工程 crate，定向检查覆盖能力缺失拒绝 | 统一的 Rust、Web、配置、工具依赖图和独立制品交叉升级。现存守卫的零命中以各自检查范围为准 |
| Rust 和 TS/JS 覆盖率 | 本轮采集定向测试结果和静态检查结果 | 两种语言的覆盖率未采集。后续按源码分母、模块、单元与集成套件、变更行和关键分支分别统计 |
| 工作台与关键性能 | 已有可复用的 [SLO 预算与计时边界](../workbench-latency-slo/PLAN.md#目标和计时) 和 [正式容量合同](../single-host-concurrency/ACCEPTANCE.md) | 本轮待建立用户动作到正确结果可用的性能基线，以及 Release 制品、固定负载和正式容量验证。工程用例还需区分 Docker 冷启动、测试运行及回执接纳 |

P0 交付物用于共同审查试点范围、权威归属、行为断言与缺口。后续 CI 报告、覆盖率门槛和模块治理实施等待 P0 审查后启动。
