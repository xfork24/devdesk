# 内核和 Host 可靠性实施与验收

基线为 `8b16f504`，实施分支为 `codex/kernel-reliability`。对应[内核和 Host 可靠性计划](PLAN.md)。

## 锁与恢复权威

| 所有者 | 临界区、持久状态及外部调用 | 中断后的处理 |
| --- | --- | --- |
| Host 工作区发布 | 数据集打开、磁盘初始化及凭据准备在锁外执行。写锁保护生命周期票据核对和工作区指针发布。事件通知在释放锁后执行。 | 拒绝读取部分发布的工作区，返回 `storage`。能力探测返回 503。失败票据保留原命令回执与生命周期修订，重启从原数据集重新打开。 |
| Host 隔离页面租约 | 领域绑定和共享资源文件在租约锁外读取。短锁内先编辑租约副本再整体发布。桥接请求在锁内验证完整租约及超时，续期用原 watch sender 原子替换时间。 | 编辑中断后保留已发布的租约、授权属性和事件接收端。未发布的租约不可用。每次请求继续核对领域代次、摘要及项目归属。 |
| 领域登记与替换 | 槽目录短锁只发布完整槽句柄。槽锁排除同领域项目执行与切换之间的竞争。插件 worker 描述和项目前置准备在槽写锁外执行。替换时槽写锁仍覆盖项目静止检查。时钟和 registry 连接在原 SQLite 事务中共同推进领域代次，worker 清理在锁外执行。 | 用已提交登记重新读取槽与时钟，核对包身份、摘要、存储和扩展依赖。连接处于 autocommit 时可重新使用。仍有悬而未决的事务时返回 `storage` 并等待重启恢复。目录事件读取失败时结束该订阅，客户端重连后重新读取登记。 |
| 内核调度游标 | 短锁只保护本进程的扫描位置，分页、事实读取、外部调用和资源提交都在锁外执行。 | 丢弃受影响的游标，由原存储分页从队首重读。生命周期与副作用核对继续使用原 Session、冻结资源版本及意图回执。其他游标仍可推进。 |

## 会话切口

原调用链由 `Engine::tick_conversations` 分别维护活动和排队游标以及查询回绕。现在两个游标由 `SessionSchedule` 持有，统一通过 `RuntimeQueueStore::conversation_page` 读取同一持久队列。活动会话仍沿用 provider 观察交接，排队会话仍沿用配额、当前 Turn 状态及 `start_conversation` 的冻结资源检查和提交。

清理恢复通过 Harness 协商只读核对能力。明确缺少能力时，保留原清理意图等待处理。旧适配器沿用原 inspection 方法及 `unsupported` 回退。已经记录的原回执永远先于端口核对。管理型 Harness 按 Session 的冻结 provider 路由此能力。共有冲突、忙碌和缺少支持分支使用 `ErrorCode`，扩展专有代码继续按原字符串分支。

## 守卫与兼容性

Rust 源码中的嵌套注释、字符、普通及 raw 字符串独立分词。测试项按其范围过滤。沿现有 out-of-line 模块路径识别归属，同一路径从生产和测试引用时保留生产扫描。架构、RPC 和锁守卫共用过滤结果。锁守卫覆盖所选工作区、领域登记、租约及调度所有者，检查直接解包的 `unwrap` 和 `expect`。新发现的两个 `runtime.display_cache_*` 仅为测量标签，归入清单的 `non_methods`。

与基线逐项对照了 289 个内核 RPC、23 个工程 RPC、13 条 HTTP 路由及 161 份软件开发 Agent 定义。SQL、Schema、核心与领域包源配置逐字节相同。历史读取、旧配置冻结与重启由相应入口验证。

基线运行重现了一个会话测试假设。活动队列可能在处理一个 Turn 后达到 25 ms 的生产时间片，原测试要求同一 tick 同时取消原启动和派发下一请求。验收改为在受检 Turn 数量限定的 tick 内等待两项事实，同样核对原输入从未派发、配额释放和后继身份。两个原有停止和不重发用例已在基线上通过，候选版本沿用同一组用例。

## 本地验收

在 macOS ARM64 和 Linux ARM64 Docker Desktop 上运行。测试数据集和本地 Git 仓库均为当前任务专用。真实资源测试使用固定 Node Docker 镜像，镜像 ID 为 `sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f`。本轮任务的授权用于本地工作树和隔离验收资源。

| 验收项 | 结果 |
| --- | --- |
| 架构、RPC、锁守卫和文档 | 10 项自测通过。架构零越界，RPC 盘点为 289 个内核方法、23 个工程方法、13 条 HTTP 路由。rustfmt、Clippy 和 TypeScript 类型检查通过。 |
| Rust 锁中断与会话兼容 | 工作区、租约、领域登记、调度游标四项中断注入通过。基线和候选各通过同一组停止及不重发用例，候选的会话套件 14 项全部通过。 |
| Rust 全 workspace | 运行 `cargo test --workspace --locked --no-fail-fast`。首轮 WASM SDK 因工作树缺少 Python 的 jsonschema 失败，接入已锁定的项目虚拟环境后，该套件 4 项全部复跑通过。工程集成套件因本机并行负载改由同一测试二进制以 8 线程完整复跑。合并首轮和复跑结果，930 项通过，41 项显式忽略。逐套件结果见证据目录的 `workspace-summary.json`，未执行场景见 `not-run-matrix.json`。 |
| 纯 L0 和 HTTP 生命周期 | 65 项通过，2 项显式忽略。初始化竞争实测 1 次成功、99 次冲突，断连初始化回执可恢复。事件尾流入口单独核对了 100 个协议订阅与关停。调试版和复制到空目录的发布版 HTTP 合同均通过，覆盖旧包历史、重启、目录分区及真实信号退出。调试版首次在并行构建期间达到客户端时限，按原合同复跑通过。 |
| Node 与 CI 合同 | 35 项通过，覆盖领域 SDK、领域 worker、电商处理器、交付证据以及 CI 和 Web 边界。 |
| 生产浏览器专项 | 发布版 3 项全通过。覆盖 iframe 启动故障后的用户重试和旧租约撤回、跨领域拒绝及同领域正向请求、电商项目创建和在独立浏览器会话打开原执行。发布版另通过软件开发与测试用文稿领域的浏览器及 Python 双客户端合同，包含实际 Docker 处理器调用。 |
| 真实本地 Git 与 Docker 交付 | 15 项 Git 用例通过。真实容器中 Red 得到预期断言失败，Green 和合并候选通过，另核对固定提交的 Git diff、报告 Schema 和同回执重读。原始三份测试报告、Git 对象和已封存 diff 见证据目录的 `native-delivery-receipts.json`。 |
| 实际流程重启与未知结果 | 原六次接力用例达到其 180 秒时限，已完成 Git 读取和快照以及前两次容器执行。原数据集重开后，原执行、计划修订和这四步输出继续可读，第三个容器步骤保留同一执行 ID 和未知效果，后三步仍排队。独立新数据集按原 180 秒门槛复跑通过，工作流在 70.363 秒完成。8 条成功工具回执、步骤决定和最终快照见证据目录的 `git-docker-handoffs-final/`。 |

发布版 Host、Web Core 逐文件摘要、软件开发和电商 ZIP 的身份见[制品清单](/tmp/devdesk-kernel-reliability-evidence/artifacts.json)。同目录保留浏览器 JSON、Git 日志、Docker 执行和重启后的原始读回。

## 发布验收

2026-12-11 在同一工作树执行。实现提交为 `d0825b5c1616b01c4c1e9de03d08ec761d61cd31`。验收提交另修正了镜像标签、领域发布、配置目录和运行时准备的既有测试。当前候选提交为 `9de6dd584cc13d87bd5617a4fafc4dc4649ea117`。原始证据保存在 `/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/`。

### 真实模型

发布版 Host 使用现有 Codex 授权的临时副本在隔离数据集调用 OpenAI `gpt-6.2-sol`，原生 Codex CLI 版本为 `0.167.0`。工作流 `131a6584-e5bd-82b4-6ce4-d3e43e1bfd65` 的研究与消费两步均完成。模型经原生工具成功写入 `materials.capture` 回执，下游按精确引用消费 `{"ordered":[3,3,2,1],"sum":9}`。经理最终关闭，探针确认运行写入授权已撤回，退出后清理临时认证。[验收摘要](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/real-codex/result-summary.json) · [原生工具回执](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/real-codex/native-platform-call.json) · [工作流持久快照](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/real-codex/free-workflow.json)

真实 Codex 权限切换探针验证了可写和联通阶段的原生工具输出及 HTTP 请求回执。绑定切换为只读、断网后，模型仍能完成响应，自有测试文件写入和本地测试 HTTP 请求均被阻止。Host 创建后继 Session，旧 Session 的权限绑定与回合身份保持可读，两次发信的命令重放均返回原回执。该次临时适配探针的核心凭据目录、领域项目入口和会话事件字段。[真实权限结果](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/real-codex/permission-runtime-final.json) · [临时探针差异](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/real-permission-probe-final.patch)

### 专用 GitHub PR

通过真实 GitHub API 读取用户指定仓库中已合并的 PR #2，再清除请求中的 PR 编号，按原 marker 连续两次恢复同一回执。PR 编号、候选 head `5b9989797e96c1280335d9516a5b038169cebd39`、合并标记及状态一致。相同 head/base 的 PR 查询在前后各返回唯一一条记录。使用已有的 GitHub 授权和仓库内的原始回执作为输入。[专用 PR](https://github.com/xfork24/devdesk-project-2/pull/2) · [严格比较结果](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/github-project-2/result.json) · [原生测试日志](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/github-project-2/receipt-recovery.log)

### 远端 Linux CI

候选 `9b41cf07` 的 Linux Rust、Web 和领域发布通过。Rust 全工作区在 Ubuntu 上 929 项通过，40 项显式忽略。Linux x86_64 发布检查通过 7 项，下载后独立核对了 5 个归档的 SHA-256。双客户端热加载通过。[候选草稿 PR](https://github.com/xfork24/devdesk/pull/1) · [Linux Rust](https://github.com/xfork24/devdesk/actions/runs/48718240590/job/149757984184) · [Web](https://github.com/xfork24/devdesk/actions/runs/48718240607) · [领域发布](https://github.com/xfork24/devdesk/actions/runs/48718240552) · [Rust 整组计数](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/ci/rust-linux-final-counts.json) · [五个归档的独立核对](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/ci/domain-artifacts-verify-final.log)

候选 `9b41cf07` 的 E2E 通过具名 AppArmor 安装与 Docker 原生 24 项。运行时准备夹具随后把 `data-interrupted` 的合法只读清理扫描判成违规。候选 `9de6dd58` 增补两次启动各自的允许目录，保留对容器创建和无关目录扫描的拒绝断言。调试与发布版的准备合同已重跑通过。[远端 E2E 首轮](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/ci/e2e-final-attempt1.log) · [远端 Docker 原始报告](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/ci/e2e-final-attempt1-artifacts/tmp/devdesk-native-acceptance/native-acceptance.json) · [路径断言核对](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/runtime-dataset-scan-check.log) · [调试版](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/http-runtime-preparation-debug-final.log) · [发布版](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/http-runtime-preparation-release-final.log)

`9de6dd58` 的 Ubuntu 全工作区 929 项通过，40 项显式忽略。Web 和领域发布通过，远端再次通过归档、双客户端及目录恢复检查。五个下载归档的 SHA-256 已复核。[最新 Linux Rust](https://github.com/xfork24/devdesk/actions/runs/48723500082/job/149775356264) · [Rust 整组计数](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/ci/rust-linux-cleanup-sha-counts.json) · [最新 Web](https://github.com/xfork24/devdesk/actions/runs/48723500067) · [最新领域发布](https://github.com/xfork24/devdesk/actions/runs/48723499986) · [最新归档核对](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/ci/domain-artifacts-verify-cleanup-sha.log)

同一候选的 Rust 与 Web 成功回执触发了 Linux E2E。按用户要求停止本地监看时，GitHub 作业仍在执行，最终结论和原始制品待归档。[最新 Linux E2E](https://github.com/xfork24/devdesk/actions/runs/48727768362) · [门禁原始日志](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/ci/e2e-gate-cleanup-sha.log)

前一候选 `bd140f23` 的远端 E2E 通过具名 AppArmor 策略安装及 24 项 Docker 原生验收，Debug 浏览器 213 项通过，失败项与已修正的两项本地断言一致。[前一候选 E2E](https://github.com/xfork24/devdesk/actions/runs/48718178490) · [前一候选 Linux Docker 原始报告](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/ci/e2e-bd-artifacts/tmp/devdesk-native-acceptance/native-acceptance.json)

基线与第一轮远端领域发布检查都在顶层页面查找隔离工作台而超时。修订后的探针使用打包装载的 iframe 验证实际领域页面，核对 Host 的目录写入授权，并验证软件开发领域目录离线时文稿领域仍可用。用 5 个生产归档通过 7 项本地发布检查，覆盖版本回滚、SIGKILL 恢复和并发 Host 目录写入隔离。干净 Core 上的 Chromium 和 Python 双客户端热加载检查也通过。[基线远端失败](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/ci/baseline-workbench-failed.log) · [本地打包复验](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/domain-release-local-multidomain.log) · [双客户端原始回执](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/domain-dual-client-final.log)

本地发布版 Chromium 首轮 213 项通过，2 个目录用例失败。纠正配置搜索的首行假设，通过目录索引定位并读取确切新增的 Capability 修订。两项定向复验通过，最后全量 215 项通过，无跳过。[首次 Chromium 全量报告](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/browser-release-full.json) · [最终 Chromium 全量报告](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/browser-release-recheck.json)

### 全量 Docker Harness 与权限专项

本地第一轮在真实 Docker 镜像保留测试处失败。现行运行镜像合同保留已有历史标签，每个内容地址只登记一个受管标签。更新既有测试后，两项真实镜像用例重新通过。首轮日志和修正后的定向日志均保留。[首次失败](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/docker-local/runtime_resources.log) · [两项镜像复跑](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/runtime-resources-recheck.log)

在 Linux ARM64 Docker 上通过 `native_acceptance.py --prepare` 从正式配方构建镜像，并用 `--github-request` 指向专用仓库的已有 PR。候选提交复用报告中不可变的镜像 ID 全量复跑。四轮均实际枚举和通过 25 项，含 Docker 24 项、专用 GitHub PR 1 项。最终源输入摘要为 `dee20517d40e1991f93b266a78fd3514b6cea6de01dfd6a18226356a12faa857`，入口核对了运行前后一致。逐项名称、镜像 ID 和执行日志见报告。[配方构建与验收](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/native-combined/native-acceptance.json) · [最终候选全量报告](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/native-combined-cleanup-sha/native-acceptance.json)

| Docker 套件 | 通过 |
| --- | ---: |
| 命令测试与交付验收 | 5 |
| Docker 资源与运行镜像 | 8 |
| DSH 模型协议和历史桥接 | 2 |
| Codex/DSH 权限配置与执行边界 | 5 |
| HTTP、MCP 和 OAuth 工具集成 | 4 |

固定镜像上的 Pi Host 探针通过准备、流式讨论、只读与读取边界、重启恢复、取消、连续两步和项目 HTTP 工具。OpenCode 和 mcode 用同一发布版 Host 通过这组探针。OpenCode 的容器协议验证也通过。mcode 裸 CLI 启用原生项目 MCP 发现，提供只读项目配置覆盖的容器探针通过了拦截验证。两套协议均使用本地模型和服务夹具。[Pi Host 日志](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/native-combined/pi-host.log) · [OpenCode Host](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/extended-harness/opencode-host.log) · [mcode Host](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/extended-harness/mcode-host.log) · [mcode 覆盖验证](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/extended-harness/mcode-masked.log)

ZCode 固定镜像通过本地模型与 MCP 的终态、恢复及原生 Bash/Read 回执，断网账号夹具核对了请求作用域、拒绝供给，以及测试凭据进入模型请求后由网络边界拦截的结果。独立的只读覆盖验证确认了项目设置、Hook 和 MCP 均隔离。真实商业模型的验收范围为上节的 Codex。[Docker 镜像清单](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/extended-harness/images.txt) · [ZCode 账号与协议](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/extended-harness/zcode.log) · [ZCode 覆盖验证](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/extended-harness/zcode-masked.log)

单独通过旧容器停止与清理、Docker Desktop 重建数据集挂载、领域 worker 容器命名和原生 Codex 登录程序缓存四项。历史工程测试发现等价探针在独立夹具的安装阶段因缺少 `engineering.git.snapshot` 停止。实际发布版 Host 已通过工程项目的测试发现和双客户端入口。性能基准及需要历史数据副本的独立场景列在覆盖矩阵。[默认忽略项的本轮覆盖](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/coverage.json) · [独立夹具失败](/tmp/devdesk-kernel-reliability-evidence/release-2026-12-11/extra-software_domain_worker_matches_legacy_test_discovery-final.log)
