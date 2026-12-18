# 浏览器事件与容量验收记录

## 候选和范围

使用 `codex/browser-capacity` 的独立 worktree。基线为 `8b16f5045202d88507c42fe9ee9406ca81fa4cfd`，候选为 `305c1cd6914ff9e6e4b36eb34db6ec05ea32a337`。对照使用同一套生产 Web 构建方式和两份领域 ZIP。使用本机 macOS 26.7.3 arm64、8 逻辑 CPU、16 GiB 内存及本机 Docker Desktop。Host 使用 `release-speed`，浏览器为 Playwright 1.65.0 的 Chromium 158.0.8127.18，Rust 版本为 1.99.1。两个传输场景分别走 HTTP/1.1 代理和协商 HTTP/2 的 TLS 代理，代理至 Host 为 HTTP/1.1。所有浏览器与协议探针使用临时数据集。

## 功能及资源覆盖

- 全局目录与配置共用一个物理尾流。项目流按项目、领域代次及配置范围合并。同源标签页使用 SharedWorker，不支持时使用页内共享。父桥核验 iframe 租约和项目代次，转发项目事件前去掉配置目录时钟。
- 多领域实测发现旧的 SSE 结束条件误把目录代次当作项目的领域代次，导致较早启用的领域流反复结束。项目流现在核对绑定的活动代次，其他领域更新目录时继续监听。
- 浏览器 HTTP/1 连接池为 4 个流，认证会话和进程分别为 384 和 512 个流，旧式精确回放另计 16 个流。当前单会话 Host 的实测先命中会话额度。对协议客户端返回 429 及 `Retry-After`，浏览器收到 `stream-deferred`。缓存窗口之外通过权威读恢复，旧 SDK 的精确历史仍可读取。

## 基线测量

五个真实页面分布在两个 BrowserContext，覆盖两个电商项目及另一领域的软件项目。稳定时两个基线传输都占满 4 个浏览器流槽。目录流占多数，写入观察页与项目流会争用长连接。

| 基线代理 | 流让渡次数 | 第一次写入到同源观察页可用 | 第一次写入到独立上下文可用 | 断线期间提交后的恢复 |
| --- | ---: | ---: | ---: | --- |
| HTTP/1.1 | 113 | 3,279 ms | 15,199 ms | 35 秒超时 |
| HTTP/2 | 79 | 4,092 ms | 6,434 ms | 35 秒超时 |

两次基线的重启后动作均未执行，样本台账保留 `not_started`。旧式精确历史的独立探针同时持有 17 条认证流，均取得首条配置变更消息。浏览器与 Host 在同机，表中反映定向诊断的逐次耗时。

## 候选本机结果

协议契约在 Release Host 上通过。100 个认证订阅收到提交事件，520 次提交后用旧游标收到重置，再从查询读到已提交状态。旧式历史流保留逐事件回放，同一旧游标返回一致的事件内容及 ID，第 17 条历史流返回 429，关闭后可重新接入。会话第 385 条流返回 429，普通能力查询保持可用。Phase 5 验证独立 SDK、21 个签名领域包，以及并行的 100 条 SSE 和 100 次 RPC。

五页候选对照在两个 BrowserContext 中各加载一个 SharedWorker。同一电商项目各使用一条物理流，两个同源观察页共享其浏览器上下文内的连接。两个配置目录流和四条项目流共持有 6 条接入连接，其中同一电商项目占 2 条。三次订单均在正确项目可见且可用，另一电商项目未出现相同订单。关闭最后的页面后，这两组代理连接均归零。

| 候选代理 | 流让渡次数 | 正常写入后同源页／独立上下文可用 | 断开项目流期间写入后可用 | 重启并恢复代理认证后写入可用 |
| --- | ---: | ---: | ---: | ---: |
| HTTP/1.1 | 0 | 974／974 ms | 1,829／1,818 ms | 1,045／1,056 ms |
| HTTP/2 | 0 | 938／954 ms | 1,894／1,872 ms | 458／532 ms |

以上是到 Playwright 确认可用的逐次耗时，包含测试驱动等待。驱动到实际点击独立留样。网络回环初测发现标签页离线时 SharedWorker 仍可推进游标。修正后环回 Release 复测在同源和独立上下文分别于 986 ms、1,157 ms 读到断线期间提交的订单，Host 重启后同一页面自动恢复会话，后续订单仍送达。禁用 SharedWorker 的 HTTP/1.1 复测收到 30 次流让渡，断线提交后两个观察页分别在 1,138 ms 和 478 ms 恢复，关闭后连接归零。早期回退失败样本一并保留。

Playwright 定向回归 12 项通过，覆盖 iframe 租约、跨领域及过期代次拒绝、租约撤销、跨标签订单、故障恢复、配置草稿、审批入口和材料读取。Rust 格式及 Clippy、RPC 清单、架构守卫、Web 边界、TypeScript、ESLint 和文档链接检查通过。Host 的 debug 全量回归为 91 通过、2 失败、4 忽略。后台额度用例与全局目录发布到工程 A 的用例后来均在单独复测中通过。原始日志保留。最后一轮 Web 制品再测 iframe 授权和跨标签订单，两项通过。

## 上一轮本机工作流诊断

- W1 的 debug 夹具首轮 0 路和 100 路各测 15 秒，四个实际根在测量窗口内均未完成步骤。100 路的 1,500 读和 150 写中记录到 1,174 个 `storage_busy`，另有超时和读回失败。原始动作队列和错误保留。
- 增加 `--startup-ready-seconds` 后，每个根完成至少一步才开始采样。0 路重测在就绪后 30 秒内观察到 4 次状态提交，四个根均未完成下一步，持续吞吐门槛仍未满足。补充以每秒 10 读、1 写运行 45 秒，100 个认证客户端发出 450 次读和 45 次写。45 次写均成功，读因修订冲突失败 6 次。四个根各完成一步，共 11 次状态提交。
- W2 的两次本机 0/100 尝试均在专用 Git 数据生成阶段失败。现有工厂尝试在 `dataset/projects/…` 创建仓库，新布局把项目放在 `dataset/core/projects/…`，所以两轮均未进入测量窗口。另跑当前 Git/Docker 工作流集成用例，8 个工具调用均成功，其中 6 次为实际 Docker 测试，完成用时 80.4 秒。该用例使用独立数据集，未叠加协议负载。

制品哈希与原始证据位于 worktree 中被 Git 忽略的 `target/browser-capacity-evidence/`。其中 `binary-digests.txt`、`web-manifest.sha256` 和 `load-tools.sha256` 分别记录 Host/领域包、Web Core 和运行脚本。`final-candidate-h1`、`final-candidate-h2`、`final-candidate-direct` 和 `fallback-h1-final` 保存最终生产制品上的浏览器对照。`final-event-tail.log` 和 `final-phase5.log` 保存协议契约收据。`host-tests.log` 与单独复测日志保存 Rust 回归异常。

## 本机联合复验

W2 夹具从 Host 已打开的项目存储定位仓库，用 Git 适配器准备主线和四个 Feature 工作副本，登记各自实际的 Git HEAD 与工作区回执。启动后通过公开 RPC 取得软件开发领域代次，RPC 和 SSE 都携带该代次。工作流使用当前领域包的工具和交付协议，每个根完成 Git 读取、快照冻结和一次 Docker 测试后才开始计时。验收读取两个项目的实际 SQLite 库，核对工具回执、产物摘要、上下文写入回读及退出清理。

复核上轮 debug 的 1,174 次 `storage_busy`，其中 1,173 次等待数据库连接超时，1 次发生于 SQLite 短事务竞争。低速复测另外发现 `query.tool_calls` 会在查询前尝试发布项目配置目录并返回修订冲突。现在它读取已提交的调用及其引用的源修订。新增回归在全局目录已更新时读取已有调用，并核对项目目录修订保持原值。连接预算、等待期限与 SQLite busy handler 沿用原配置。

以同样的 debug 低速负载复测 100 路，45 秒内 450 次读全部成功，45 次写有 2 次 SQLite 短事务竞争。两次写入在同一项目库分别尝试 15 次和 14 次，整个重试窗口与调度提交事务重叠。对应写事务从 BEGIN 到提交返回分别为 1,303 和 810 ms，前台等待提交连接累计均低于 1 ms。该轮在同机编译期间运行，读连接获取 P95 落在 0.01 ms 桶，原始追踪保留。

### W2 真实 Git 和 Docker

0 路与 100 路各采样 60 秒，四个工作流根覆盖整个窗口并持续推进，两轮各完成 15 次真实 Docker 测试。100 路全部完成 6,000 次读和 600 次写，保持 100 条 SSE 连接，100 个上下文的最终内容及版本全部回读相符。6,600 个前台请求全部关联 Host 追踪，`storage_busy` 为 0，读连接获取 P95 落在 0.01 ms 桶，前台成功写事务占锁 P95／P99 为 7.5／16.3 ms。两轮的四个 Feature 检查点均推进了真实 Git 提交，工作副本 HEAD、已登记版本和 Docker 报告依据一致。停机后分别核对 27 和 28 个已登记产物的摘要，SQLite 完整性、外键及容器清理检查均通过。

100 路的聚合读 RPC P95 为 162 ms。`query.history`、`query.tool_calls` 和 `query.workflow_instance` 的 P95 分别为 353、345 和 404 ms，均高于 200 ms。写 RPC P95 为 331 ms，高于 300 ms。依赖接纳到后继派发的观测 P95 在 0 路为 6,707 ms、100 路为 6,244 ms。W2 的两轮使用同一优化生产 Host，使用 Rust 工具链的 LLD 与本机 macOS 26.5 SDK 链接，数据工厂在独立的测试进程中运行。

### W1 确定性工作流

0 路与 100 路使用同一个 `release-speed` 测试入口，各采样 60 秒。四个工作流根覆盖整个窗口并逐步推进。100 路全部完成 6,000 次读和 600 次写，保持 100 条 SSE 连接，100 个上下文的最终内容及版本全部回读相符。`storage_busy` 为 0，6,600 个请求全部关联 Host 追踪，读连接获取 P95 落在 0.01 ms 桶，前台成功写事务占锁 P95／P99 为 7.4／22.8 ms。停机后 SQLite 完整性和外键检查通过。

0 路记录 128 次后台状态提交，100 路记录 83 次，约为基线的 65%。100 路平均每秒 1.38 次后台状态提交，低于每秒 2 次及基线 80% 的要求。依赖接纳到后继派发的观测 P95 为 3,806／4,123 ms。100 路的聚合读和写 RPC P95 为 79／309 ms，`query.history` 和 `query.workflow_instance` 的 P95 为 233／253 ms。

本机联合复验四轮均完成，两个 100 路窗口合计 13,200 个前台读写请求，均无 `storage_busy`、意外版本冲突或未发送请求。对应的普通读追踪未记录业务 SQL 写事务。所有样本在同一台 Mac 上运行。制品及脚本哈希、请求、存储追踪、Git 与 Docker 回执、退出检查和失败预检样本保存在忽略目录 `target/browser-capacity-followup/`。

## 正式验收门禁

当前仅有本机运行环境，尚无独立发生器。本机 Chrome 与 Host 会争用计算资源。依据 [单 Host 并发合同](../../single-host-concurrency/ACCEPTANCE.md)，正式容量状态保留为待验收。

| 门禁 | 待取得的证据 |
| --- | --- |
| 环境和制品 | 独立浏览器及协议发生器、固定 CPU/RSS/Docker 预算、可重复的 D1/D2/D3 专用验收数据、最终整合后的 Host/Web/领域包身份 |
| W1/W2 和 L1–L8 | 各自的 0/100 基线、100 路协议与 100 个真实 BrowserContext，规定的预热、重复轮数、读写突发、断网及限速和 60 分钟长稳 |
| C1–C15 | 按合同核对全部修改入口、实际版本冲突、跨作用域、审批材料及故障恢复，保留排队、失败和超时样本 |
| 工作台 P95 | 300 个独立动作起的发布抽样、代表和 10 倍历史、基线与混合负载、各场景的 200/500 ms 门槛 |

现有 `joint_frontends.py` 的协议层可单独运行。其 `--browser` 入口仍需把当前 Web Core、两个领域包和显式项目路由接到现有 W1/W2 夹具。当前浏览器诊断以真实领域页面覆盖事件路径。 [工作台 P95 计划](../../workbench-latency-slo/PLAN.md)

## 复现入口

以下在独立 worktree 运行。Web Core 由 `npm --prefix web run build:core` 生成。两个领域使用各自的 `build.py` 生成 `target/web/software-development.zip` 和 `target/web/ecommerce-outbound.zip`，Python 环境需含 `jsonschema`。

```bash
cargo build --locked --profile release-speed -p devdesk-host
python3 tests/entrypoints/event_tail_contract.py target/release-speed/devdesk-host
DEVDESK_PYTHON=/path/to/venv/bin/python3 \
  node tests/entrypoints/phase5_ecosystem_contract.mjs target/release-speed/devdesk-host
node tests/performance/browser-event-capacity.mjs \
  target/release-speed/devdesk-host web/dist/core /new/evidence/path h1 candidate
```

更换前端代理协议用 `h2`，验证环回 Host 自动恢复用 `direct`，验证不具备 SharedWorker 的浏览器路径用 `fallback`。将 Host 和 Web 参数指向基线制品、使用 `baseline` 可重跑对照。每轮保留 `result.json`、`streams.json`、`rpc-timing.json` 和 Host trace。用请求 ID 关联代理 RPC 首部时刻与 Host 处理 span。导航从发起到语义页面就绪，订单从点击到对应项目出现且可用。记录写入页、同源页和独立浏览器上下文的可用时间。计划动作发生超时或未执行时分别计入原始记录。短定向样本只报告逐次耗时。

本机联合复测用 `cargo build --locked --profile release-speed -p devdesk-host --bins --tests --message-format=json` 生成 Host 和测试入口。以下 `TEST_BINARY` 指向 Cargo 输出的 Host 测试可执行文件，`TEST_IMAGE_ID` 为本机受管 Docker 测试环境的镜像 ID。每轮使用新的输出路径。

```bash
python3 tests/performance/joint_frontends.py \
  --test-binary "$TEST_BINARY" --clients 100 --seconds 60 \
  --startup-ready-seconds 180 --sse-configuration --trace --renew \
  --output /new/evidence/w1-100
python3 tests/performance/joint_frontends.py \
  --test-binary "$TEST_BINARY" --clients 100 --seconds 60 \
  --startup-ready-seconds 180 --sse-configuration --trace \
  --real-runtime --host-binary target/release-speed/devdesk-host \
  --test-image "$TEST_IMAGE_ID" --output /new/evidence/w2-100
```

将 `--clients` 设为 `0` 可复测对应的无前台对照。协议发生器在 100 路时保持每秒 100 次业务读、10 次独立修改和 100 条 SSE。
