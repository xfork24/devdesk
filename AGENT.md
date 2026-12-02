# Repository Guidelines

## 开始工作

- 先运行 `git status --short`，保留已有改动。优先用 `rg` 核对入口、引用和装载路径后再删除代码。
- 当前行为以源码、Schema、SQLite 基线和发布 manifest 为准。设计与代码手册放在 `docs/design/` 和 `docs/crates/`。计划及历史验收放在 `docs/plans/`。
- 使用专用测试数据目录。凭据、实际运行数据、日志和本地 `review/` 留在版本库外。

## 核心与领域边界

| 位置 | 职责 |
|---|---|
| `crates/domain` | 领域类型、源图、Spec、DAG 和有界校验。保持 I/O、时钟与环境无关 |
| `crates/core` | 配置编译、命令、查询、会话和调度。通过端口访问外部能力，裁定并提交权威终态 |
| `crates/adapters` | SQLite、产物、Docker、Harness、凭据及领域包运行端 |
| `crates/engineering` | 工程扩展组、平台处理器注册与语义声明 |
| `crates/engineering-adapters` | Git、GitHub、工作树及项目测试的实现 |
| `crates/host` | HTTP、SSE、认证、项目作用域、领域代次和端口装配 |
| `web/src/core/` | Web Core 入口与工作台外壳。领域组件通过客户端贡献和公开 SDK 加载 |
| `web/src/sdk/`、`web/src/kit/` | 分别提供浏览器运行时 `@devdesk/web-sdk` 与 `@devdesk/web-kit`。Core 可使用二者，Kit 可使用 SDK |
| `kernel/core` | 随 Host 构建的核心配置与内核处理器的工具定义 |
| `kernel/engineering` | 随 Host 构建的工程扩展工具定义，领域包声明扩展组时才提供给它的项目 |
| `plugins/software-development` | Feature/Task、工程交付、Engineering Standard、Worker 与领域 UI，使用 Git 和测试扩展 |
| `plugins/ecommerce-outbound` | 下单、库房操作、物流配送、Worker 与领域 UI，使用通用内核能力 |
| `sdk/domain` | 领域开发 SDK，发版时汇入 Host 能力快照、Schema、处理器引导、CLI、Web 类型与构建基线 |

Host 同时装配通用内核和工程扩展。内核依赖方向为 `adapters → core → domain`，工程实现依赖内核端口。Host 可独立构建并从空领域启动。业务配置在 ZIP 内发布，安装时校验包完整性，激活后由 Web Core 同文档渲染领域页面。程序通过领域的实际声明选择处理器。Web 和非浏览器客户端使用相同的项目、对象、运行和贡献标识。

发布 SDK 时由 Host 导出能力快照，`web/` 生成类型声明。两个领域的构建入口使用解包的 SDK 与各自源码。领域页面只依赖自己的模块、可随包打包的第三方依赖和两个公开 Web 入口。部署时 Host 通过 `--web-dir` 提供独立 Web Core，领域页面和处理器从所选 ZIP 装载。 [制品依赖图](docs/design/domain-packages.md#构建与运行依赖)

## 配置与执行

- 用不可变 `identity:revision` 引用配置。摘要包括根引用和数据，根引用遵循类型白名单。`source_definitions` 是配置存储，执行恢复使用冻结的源闭包与包摘要。
- Role 决定职责，Skill 记录方法，Step 指定任务，Spec 校验内容，Delivery 约定产物结构及来源，Standard 固定闭包。
- Agent 引用 Role 与 Capability；Profile 定义权限。执行同时满足 Harness 和 Sandbox 两层边界。配方组合器生成 Dockerfile，实际安装依镜像、驱动与权限资产核验。
- 人工、Rust 和 Agent 调度共享派发、接纳与完成约束。经理工作台和根调度分别授权，人工决定必须来自实际的人。在核心入口以冻结输入校验操作及其证明。
- 外部操作先持久化意图，再在事务外执行并核对回执。未知结果先核对，取消需要停止或撤销写权限的证据。
- 软件开发 ZIP 用 `operation_evidence` 定义交付门禁，领域运行端检查冻结证据。工程扩展的 Git 和托管端口执行确切提交、远端版本与同步核对。
- 工程工具在扩展描述符中登记 `ToolSemantics`，在 `kernel/engineering` 发布定义。安装和执行均检查当前领域的扩展声明。Feature 和 Task 是软件开发包的对象，使用领域对象 RPC 或已授权的 `entities.create`。
- 计划变更走 preview、quiesce、apply，保留旧执行、拒绝和迟到回执。改变业务路径时核对冻结历史的读取与恢复。

## Harness

- Codex、DSH、Pi、OpenCode、MiniMax Code 和 ZCode 提供根经理编排、讨论和有授权的步骤执行。软件开发包的 Engineering Standard 声明通用岗位，通过项目和工作的 Agent 绑定选择 Harness 和模型。 [岗位与交付流程](docs/design/engineering-delivery.md#岗位与-agent)
- 驱动能力、配方、出厂源和权限后端应一致。Pi 使用受管扩展，OpenCode、mcode、ZCode 的宿主 MCP 按当前轮次和冻结工具锁准入。ZCode 随 Host 发布固定官方源码的本地构建配方。 [协议与工具回执](docs/crates/devdesk-adapters/harness-and-protocols.md) · [运行准备](docs/design/run-binary.md#模型与运行准备)
- 凭据按数据集、Harness、服务商隔离。运行绑定固定模型连接、安装与权限。权限资产不兼容时按后继会话或绑定流程处理。修改受管驱动时核对会话接纳、工具回执、权限、取消和恢复。

## 数据与并发

- 一个数据集由一个 Host 独占，全局、项目与全局讨论分库。生产布局为 `single-host-domain-packages-v1`，数据标记为 `devdesk-profile-runtime-v2`，SQLite 基线为 global 25、project 64。归档 v63 及更旧的项目库，在空目录内重建。
- 同一工作台有一个活动领域，可为空。客户端按代次访问，过期代次由 Host 拒绝。项目按领域 ID 归属并保留登记时的包摘要。每个标签页独立选择项目。
- 可单独离线把兼容数据集的全局库从 v24 升到 v25，保留安装记录。模板重置按原事务进度恢复，安装包引用的历史出厂修订继续可读。 [数据与退出](docs/design/run-binary.md#数据与退出)
- 普通读使用已提交快照或有界版本视图。业务写带上原版本、读写集合与幂等身份，版本检查和事实提交保持原子。
- SQLite 短事务的物理竞争允许有界重试。副作用重发需要单独的核对。显示和缓存允许最终一致。编辑冲突保留草稿与原版本。
- 摘要、详情与事件按需有界读取，共享 SSE 失效尾流。并发容量以独立验收判据为准。见[并发合同](docs/plans/single-host-concurrency/ACCEPTANCE.md)。

## 构建和验证

```bash
./scripts/dev/dev.sh --data ./data --port 4317
./scripts/check/check-style.sh
cargo test --workspace --locked
python3 scripts/check/check-docs.py
```

运行完整 `./scripts/check/check.sh` 前安装 `scripts/check/requirements.txt`、Web 依赖和 Chromium。正式制品验证使用 `scripts/release/package.sh` 的 `host`、`web`、`sdk`、`software-development` 和 `ecommerce-outbound` 入口。浏览器与 HTTP 合同回归统一运行正式 `devdesk-host`、`web/dist/core` 与 `target/web/` 中的领域 ZIP；浏览器用例与夹具放在 `tests/`，生成的包、截图和报告放在忽略的 `target/web/`。跨端验收以正式制品为输入。见[测试索引](tests/README.md)。

Rust 使用 rustfmt、clippy `-D warnings`，Web 使用 ESLint、TypeScript 和 Prettier。修改行为时同步更新合同和当前文档。调整 crate 文件后运行 `python3 scripts/check/check-docs.py --write` 更新索引。

修改领域边界时核对架构与 Web 边界守卫、两个 ZIP 的独立构建及安装。修改 Harness 时按协议夹具、正式镜像、实际模型与交付分别记录验证结果。具体入口见[测试与扩展](docs/crates/testing-and-extension.md)。

默认回归使用隔离的数据集与明确的测试端口。真实模型和 GitHub 只在已授权的专用账号、仓库与数据集中验收。报告请写明命令、制品版本、实际结果及未验证范围。
