# 领域服务运行时执行评估与加固计划

**2026-12-27 · 实施中，已勾选的任务附提交与适用条件。** 第一、二节是实施前的评估，对象为 `codex/domain-service-runtime@1dba530fe`，范围是[原计划](PLAN.md) R0–R7 与[增强计划](../domain-service-runtime-enhancement/PLAN.md) E0–E5。加固后的正式验收见[端到端验收方案](E2E-ACCEPTANCE.md)。

| 阅读目的 | 入口 |
|---|---|
| 两份计划到底做到了什么程度 | [一、执行评估](#一执行评估) |
| 哪些问题已用真实二进制复现 | [二、实测结果](#二实测结果) |
| 接下来改什么、按什么顺序 | [三、加固批次](#三加固批次) |
| 需要维护者拍板的事 | [四、待定决策](#四待定决策) |

## 一、执行评估

分支已经跑通签名包、多实例执行、Saga、数据库交接和受管发布。防重、围栏、一次性许可、事件顺序和见证拒写实现扎实，审计中没有找到会造成重复发送、超额退款或漏读事件的交错。

"57/57 完成"指定向初验通过。按任务原文逐项对照代码后，E1–E5 的 52 项中有 20 项完成，26 项部分完成，6 项的完成说明强于代码。缺口集中在扩容、数据保留、非计划数据库切换、生产 Agent、失败处理和部署。E0 为基线准备，本次没有逐项复审。

| 阶段 | 完成 | 部分完成 | 说明强于代码 |
|---|---|---|---|
| E1 共享内核 | 1.2（仅限声明 `execution_v1` 的包）、1.7、1.9 | 1.1、1.4、1.6、1.8 | 1.3、1.5 |
| E2 业务事务 | 2.4、2.10、2.13 | 2.1、2.2、2.3、2.5、2.6、2.7、2.9、2.11、2.14 | 2.8、2.12 |
| E3 目录与仲裁 | 3.1、3.2、3.3、3.5、3.6、3.7、3.8 | 3.4 | |
| E4 存储与并发 | 4.1、4.4、4.7、4.8 | 4.2、4.3、4.6 | 4.5 |
| E5 部署与恢复 | 5.6（仅测过的版本对）、5.11、5.12（须配置 `durability`） | 5.1–5.5、5.7、5.8、5.10、5.13 | 5.9 |

原计划中，R1.1、R1.3、R1.4、R2.2、R6.1、R6.2 完成。R1.2、R2.1、R4.1、R4.3、R6.3 部分完成。R5.2、R5.3 只在一台 Mac 上验证过。R4.2、R5.1、R7.1–R7.3 的完成说明强于代码。R3 的事务内容由 E2 覆盖，R2.3、R2.4 未深入复审。

六个"说明强于代码"的 E 项如下。

| 任务 | 说明 | 代码现状 |
|---|---|---|
| E1.3 | 两端共用岗位与交付裁定 | 开发侧只在回放预录回执时经过 `capability::round`，见 [local.rs:100](../../../crates/host/src/services/runner/local.rs) |
| E1.5 | 两端逐步对照同一签名包 | Agent 对照给两边喂同一个硬编码 `{"confirmed":true}`，见 [runtime_execution.py:265](../../../tests/entrypoints/runtime_execution.py)。P 套件只比 4 个场景的里程碑与结果 |
| E2.8 | 有人工接管入口 | 只有按 ID 的 RPC，没有待办列表。`resume` 以外的处置只做记录，见 [saga.rs:258](../../../crates/host/src/cluster/saga.rs) |
| E2.12 | 拒批、到期、部分生效都有下一动作 | 退款被拒或过期后永久停在 `undo_expired_or_rejected` |
| E4.5 | 增加 Control 提高独立键吞吐 | 1/4/8 个 Control 时每秒 81/59/59 与 114/68/56 次，随数量下降，见[存储验收](../domain-service-runtime-enhancement/STORAGE.md) |
| E5.9 | 数据库高可用切换 | 没有接入任何高可用管理器，切换靠人工执行五阶段脚本 |

### 当前分支状态

- **CI 不会通过。** `cargo clippy --workspace --all-targets -- -D warnings` 在 [registry.rs:750](../../../crates/adapters/src/domain_packages/registry.rs) 报 `needless_borrow`。`cargo test -p devdesk-host` 定向运行 174 通过、1 失败、2 忽略，失败项为 `the_published_event_types_match_what_the_ledger_may_record`。两处都由 `a8a98d000` 引入。
- **落后 `main` 24 个提交，领先 32 个。** 模拟合并只有 [docs/plans/README.md](../README.md) 冲突。双方都改过的代码有 `registry.rs`、`core/src/lib.rs`、`improvement/observer.rs`、`host/src/main.rs` 和 `rpc_contracts.json`，文本能合并仍须复核语义。
- **运行时套件没有进 CI。** 分支未改动 `.github`。集群模块只有 13 个单元测试在 CI 运行，`service_cluster` 存储层没有测试。证据都在仓库外的 `../verification` 或 `target/`，只拿到仓库的评审者无法复核。

## 二、实测结果

以下结果来自本次评估用当前二进制、临时 PostgreSQL 与 MinIO 做的探针。探针脚本与日志在工作树外的 `../verification/hardening-probe`，后续可改写为回归测试。

| 场景 | 观察 | 对应任务 |
|---|---|---|
| 续租遇到一次 5.6 秒的锁等待，租约 9 秒 | 锁释放时租约还剩 1.4 秒，心跳线程已退出，租约过期后执行代次由 1 变 2，同一步重复执行 | M1.3 |
| 向 Runtime 发送 SIGTERM | 约 1 毫秒内退出，请求仍为 `running`，等租约自然过期后才被接管 | M1.4 |
| 节点上 Docker 不可用 | 5 个请求全部终态 `failed`，加入健康节点后，第 6 单仍被坏节点取走并失败，`service.health` 没有告警 | M1.1、M1.2 |
| 处理器运行超过 15 秒 | 请求变为 `blocked/needs_reconciliation`，没有恢复入口 | M1.1、M1.8 |
| 一个请求的检查点历史超过 64 MiB | 归档报 `object_limit`，同作用域其余 5 单等待 20 秒仍未归档 | M1.5 |
| 首次启动后修改并发、队列上限或增加公钥 | 启动失败，报 `scheduler_policy_mismatch` 或 `scope_mismatch` | M4.1 |
| 轻量处理器，每组 80 单，1 增至 4 或 8 个 Runtime | 四组测量中三组吞吐下降，一组持平。500 毫秒处理器由 1.59 升至 6.13 单每秒 | M3.1、M3.2 |
| v2 账本写入 240 单 | 变更日志 4.3 MB，事件与记录表合计 4.1 MB，没有任何清理 | M3.5 |

容量探针在负载较高的开发机上运行，两轮中 v1 与 v2 的快慢相反，**本次数据不能用来选择账本布局**。可以采信的只有"增加 Runtime 不提高轻量步骤吞吐"，它与[历史记录](HIGH_AVAILABILITY.md)的 17.1 降至 13.8 单每秒一致。

## 三、加固批次

M0 → M1 → M2 依次完成，前一批验收通过后才开始下一批，每批在独立的上下文中实施。M2 之后分两条线并行：

| 线路 | 任务 | 说明 |
|---|---|---|
| 主线 | M3.1–M3.8，然后 M4.1、M4.3、M4.4、M4.5、M4.6 | 都涉及存储、调度与登记，按顺序做 |
| 副线 | M5.5、M4.2、M4.8、M5.3、M5.2 | 独立的工具、部署文件、页面和 Agent 角色，在本地分支实施，逐项验收后合回 |
| 收尾 | M5.1、M5.6、M5.4、M4.7 | 改动核心执行代码或依赖其他改动定型，两线合并后再做 |

M0 至 M2 是正式验收的前置条件。每项先写能复现问题的测试，单独证明修复，再跑整套。

落实时沿用以下约束：
- 平台不自设数量、大小和重试次数上限。预算来自签名契约、目标声明或部署策略，只有防止资源失控的安全保护保留在代码里。
- 等待人工没有期限，执行步骤有期限。
- 外部依赖不可用时给出明确原因并重试，不自动换用其他实现。
- 业务条件（退款窗口、审批层级、手续费）写在领域契约和签收标准里，平台只执行声明。

### M0　恢复合入门禁

- [x] M0.1　**统一公开事件枚举。** [service-api.schema.json](../../../schemas/service-api.schema.json) 已有 12 个 `saga.*`，开发账本的 [`EVENT_TYPES`](../../../crates/host/src/services/store.rs) 没有。集群另有约 30 种事件未进入 schema，如 `request.blocked`、`request.migrated`、`effect.deferred`。把枚举收到 core 一处，两端引用，每种事件明确标为公开或内部，Feed 与 Webhook 只发公开事件。*验收：失败的现有测试通过。新增集群侧同款测试，记录未登记事件时失败。*

  已完成 `cedce3db2`。对外事件与账本内部事件分成两份枚举，SSE、Feed 与 Webhook 把内部事件折叠为 `request.progress`，修订号保持连续。`service.events` 返回原始类型。
- [x] M0.2　**修复 clippy** 并跑完整个工作区，确认没有被首个错误遮住的问题。*验收：`rust.yml` 列出的命令全部通过。*

  已完成 `cedce3db2`、`0925145e4`。除评估列出的两处，还有第二处 clippy、24 个集群 RPC 未登记、模板固定 SDK 归档过期。全部命令在 macOS 本地通过，GitHub Actions 未实跑。
- [ ] M0.3　**合并 `main`。** 对上文双方都改过的文件逐个复核语义。*验收：合并后重跑两侧相关测试，记录复核结论。*
  2026-12-28 开发项全部完成后合入。冲突文件已逐个复核：文档结构取本分支，新事实取 `main`。软件开发包的标准与两个工作流取 `main` 的修订，Agent、能力与技能取本分支。`domain.install` 核对审阅摘要，取 `main`。合并结果通过编译、Clippy 与静态检查，两侧测试尚未重跑，所以本项未勾选。
- [x] M0.4　**运行时套件进 CI。** 每次提交运行单机能完成的 A、B、E、J、N、P、R、S、T 和 Saga 核心场景，夜间运行 HA、WAL、K、L、目录和存储。存储层补真实 PostgreSQL 集成测试。依赖付费模型、点检包或旧二进制的套件单独列为手工项。*验收：故意破坏一条围栏规则，CI 变红。*

  已完成 `3ec2d7e09`，入口为 [runtime-suites.py](../../../scripts/check/runtime-suites.py) 与 [runtime.yml](../../../.github/workflows/runtime.yml)。每次提交组与夜间组各 13 套在本机通过，`runtime.yml` 尚未在 GitHub 上运行。机器过载时夜间套件会因 M1.7、M2.3 所列的短时限失败，空闲时通过。去掉写事务的代次条件后，`store` 套件失败。
- [x] M0.5　**补齐发布制品。** [package.sh:176](../../../scripts/release/package.sh) 漏拷 `transactions.mjs` 与两个类型文件，SDK 的 `./transactions` 入口不可用。Host 包没有 `sql/runtime`、`scripts/domain` 和部署单元。*验收：从发布包安装 SDK 能导入 `./transactions`，只用发布包能建库并启动三个角色。*

  已完成 `0925145e4`，由 [runtime_package.py](../../../tests/entrypoints/runtime_package.py) 在 macOS arm64 发布包上验证，含一单 Saga。部署单元引用的文件齐全，单元能否在 Linux 运行归 M4.2。

### M1　失败处理与请求连续性

**已实施，未跑全量测试。** 按维护者要求只验收基本功能。`failures`、`continuity`、`backlog`、`semantics` 的全部场景与 `saga`、`E` 用最终代码复测通过，其中几处场景在机器过载时先失败，原因是测试自身的时限，已改为不依赖短时限。B、C、J、P、R、S 与相关 crate 的定向单测、clippy 在实施时通过。完整 gate、夜间套件和 GitHub Actions 没有运行，合并前需要补跑。

- [x] M1.1　**重做失败分类。** 当前 [`decide`](../../../crates/core/src/service_runtime/decision.rs) 对未列出的错误码一律判失败。应改为：
  - Docker、领域进程和处理器超时属于无副作用的技术失败，暂缓后重试。
  - `ocr_busy`、`capability_busy` 等资源等待不设 8 次上限，有进展即清零。
  - `transaction_rolled_back`、`writer_unavailable`、`commit_unknown` 按原身份重查，不判失败，不消耗 `lease_losses`。
  - 未知错误码停止并要求核对，编译期或单测保证每个错误码都有分类。
  - 生产保留处理器给出的拒绝原因，目前只剩代码。

  *验收：每类错误在两端得到同一裁定。上表 Docker、超时和资源占用场景在恢复后自动完成。*

  已完成 `4e94a976f`。分类表在 [failure/codes.rs](../../../crates/core/src/service_runtime/failure/codes.rs)，两端都从 core 取裁定，漏登记的错误码由单测扫描源码拦下。Docker、超时、`ocr_busy` 场景由 [runtime_failures.py](../../../tests/entrypoints/runtime_failures.py) 在生产端验证，开发端由同一裁定的单测覆盖，没有在开发 Host 上断开 Docker 复跑。技术失败不限次数，原因保留在 `last_step_error`。
- [x] M1.2　**节点健康参与领取。** Docker 或镜像不可用的 Runtime 停止领取并从就绪中摘除，`service.health` 给出节点和原因。*验收：坏节点与健康节点并存时，全部请求由健康节点完成。*

  已完成 `4aaa84ad4`，由 [runtime_failures.py](../../../tests/entrypoints/runtime_failures.py) 的 `docker` 场景验证。坏节点每 3 秒复查，恢复后自动领取。健康信息新增 `runtimes`，告警为 `node_unusable` 与 `no_usable_node`。WebAssembly 包不受影响。镜像缺失只经过代码路径检查，没有实跑。
- [x] M1.3　**心跳在租约内持续重试。** [worker.rs:416](../../../crates/host/src/cluster/worker.rs) 遇一次错误即退出。改为重试到租约截止，确认丢失执行权后终止处理器和外部调用。*验收：重放 5.6 秒锁等待，代次不变，步骤只执行一次。*

  已完成 `4e94a976f`，由 [runtime_continuity.py](../../../tests/entrypoints/runtime_continuity.py) 的 `heartbeat`、`takeover`、`disconnected`、`receipts` 验证。已发出的付费识别不会被终止，回执按原身份保存，由下一个执行者使用。
- [x] M1.4　**优雅停机。** 收到 SIGTERM 后停止领取，等当前步骤提交或主动释放租约，再退出。Control 先摘除就绪，再关闭连接。*验收：滚动重启期间无请求等待租约过期，Runtime 在部署单元的停止时限内退出。*

  已完成 `9d6c888fa`，由 [runtime_continuity.py](../../../tests/entrypoints/runtime_continuity.py) 的 `restart` 验证，租约设为 60 秒。`stop_drain_ms` 默认 5 秒，`stop_grace_ms` 默认 30 秒，部署单元时限 45 秒并改为 `KillMode=mixed`。单元本身没有在 Linux 上运行，归 M4.2。
- [x] M1.5　**消除队首阻塞。** [archive](../../../crates/host/src/cluster/mod.rs) 与 [delegation::poll](../../../crates/host/src/cluster/delegation.rs) 总取队首，失败不改期。改为退避、记录原因、告警并继续后面的任务。归档分段写入，取消单对象 64 MiB 的限制。*验收：一个持续失败的任务不影响同作用域其他任务，超大归档能完整读回。*

  已完成 `0fd2aeeea`，由 [runtime_backlog.py](../../../tests/entrypoints/runtime_backlog.py) 验证，含一份超过 64 MiB 的归档。归档按 8 MiB 分段，多段归档用 `segment` 参数逐段读取。领取也有同样的队首阻塞，节点没有对应包的请求现在退后重试。
- [x] M1.6　**补齐生产侧语义。**
  - 提供 SDK 承诺的 `requester_id` 与 `created_at`，目前只有[开发侧](../../../crates/host/src/services/requests.rs)设置，处理器做跨请求身份校验时会比较两个空值。
  - `state_put` 按实体 Schema 校验。
  - `revalidate` 扣除等待人工的时间。
  - 过期的外部事实允许按原身份重新核对，不永久判 `external_fact_stale`。
  - OCR 等长步骤按批次刷新进展时间，超过 5 分钟仍能完成。

  *验收：同一签名包在两端对上述五点结果一致。*

  已完成 `0a82361e2`，过期外部事实的重新核对随 `4e94a976f` 提交。前三点由 [runtime_semantics.py](../../../tests/entrypoints/runtime_semantics.py) 用同一签名包在两端对照。过期外部事实在生产端由 `runtime_continuity.py` 的 `successor` 场景、开发端由单测验证（`a0e82755e`）。OCR 按批次刷新只在生产端验证，用缩短的停滞期限代替 5 分钟，开发 Host 没有步骤停滞期限。
- [x] M1.7　**区分错误响应。** `commit_unknown`、`writer_unavailable`、`transaction_rolled_back` 和 `queue_full` 目前返回 400，SDK 只重试 429 与 503。改为可重试响应，提交结果未知时提示用原键重查。*验收：断连注入下 SDK 用原键取回同一请求。*

  已完成 `6f231ce62`，由 [runtime_continuity.py](../../../tests/entrypoints/runtime_continuity.py) 的 `answers` 用发布的 SDK 验证。容量不足返回 429，存储暂不可用返回 503，错误体带 `retryable` 与 `outcome`（`not_applied` 或 `unknown`）。
- [x] M1.8　**有权恢复入口。** 对 `blocked` 请求展示原因、责任人和允许的动作。管理员可在留痕后恢复或取消，目前只有原请求者能取消。*验收：每种 `blocked` 原因至少有一个可执行动作。*

  已完成 `a1cd89b07`。新增管理员命令 `service.resolve`，请求视图与健康信息给出 `handling`。单测逐个检查每种错误码都有动作，恢复与取消由 [runtime_failures.py](../../../tests/entrypoints/runtime_failures.py) 的 `blocked` 验证。费用不明的 OCR 只能先对账。Saga 的专用处置归 M2，操作页面归 M4.8。

### M2　Saga 结案路径

**已实施，未跑全量测试。** 只运行了被修改模块的单测和 M2 自己的场景，另加受影响的 `C`、`T` 套件与 `failures` 的 `blocked` 场景。`saga-promotion`、其余套件、完整 gate 和 GitHub Actions 没有运行，合并前需要补跑。

- [x] M2.1　**退款被拒或过期后可以继续。** [saga.rs:136](../../../crates/core/src/service_transactions/saga.rs) 之后没有可执行动作，请求永久占用队列名额，也不触发告警。增加经授权的替代冲正，以及注明残留金额的结案状态。[runtime_saga_matrix.py:433](../../../tests/entrypoints/runtime_saga_matrix.py) 把停滞当作预期结果，同步改写。*验收：拒绝一次后重新授权，原流水只退一次，名额释放。*

  已完成 `1518f1c52`，由 [runtime_saga_settlement.py](../../../tests/entrypoints/runtime_saga_settlement.py) 的 `refused_refund`、`late_approval`、`residual` 验证。替代冲正（`replace_undo`）与残留结案（`accept_residual`）都由管理员经 `service.resolve` 提交，残留金额必须等于账本中尚未收回的数量，结束状态为 `failed` 加 `closed_with_residual`。结果未知的操作不能按残留结案。冲正被拒一次后，平台不再自动登记这笔原流水的冲正。
- [x] M2.2　**目标证书可以续期。** 冻结策略包含整份路由与签名，续期后 [driver.rs:472](../../../crates/host/src/cluster/saga/driver.rs) 会在写入收件箱之前拒绝有效回执。改为只冻结稳定身份，接受同一身份的续期链，回执先入库再判断。*验收：在途扣款期间续期，迟到回执入账，原单结案。*

  已完成 `bb9362dd2`，由 [runtime_saga_targets.py](../../../tests/entrypoints/runtime_saga_targets.py) 的 `renewal`、`renewed_refund`、`unreadable`、`expired_certificate` 验证。冻结内容是目标身份与签名密钥链，换钥时在 `lineage` 中附旧密钥的签名。证书过期时节点仍可启动，新业务和新许可仍要求有效证书。早期版本写入、只记录整份路由的请求以 `unsupported_ledger_revision` 拒绝。
- [x] M2.3　**查单预算由目标声明。** 目前写死 3 次，间隔 0.5、1、2 秒，见 [reconciliation.rs:35](../../../crates/core/src/service_transactions/effects/reconciliation.rs)。预算用完后转为低频后台查询并通知责任人。*验收：目标停机 10 分钟后恢复，无人工介入即核清原单。*

  已完成 `bdf963c15`，由 [runtime_saga_targets.py](../../../tests/entrypoints/runtime_saga_targets.py) 的 `outage` 验证，提交组把停机缩短为 10 秒。另用同一场景经 HTTPS、默认查单节奏实跑停机 600 秒：恢复后无人工介入查清扣款，只扣一次。停机期间预留已到期，原单因此按契约退款结束。 节奏由证书的 `capabilities.probe` 声明，没有声明时使用文档中的默认值，两种情况都以低频查单收尾，不会停止。
- [x] M2.4　**以目标签名回执认定 `confirm`。** 回执晚于预留到期或暂缺正文时，[driver.rs:544](../../../crates/host/src/cluster/saga/driver.rs) 会停止请求并开始逆向一笔已付、已确认的订单。改为先认定生效，缺正文时等待补齐。*验收：两种顺序下订单都正常完成，没有产生逆向操作。*

  已完成 `d66b6531a`，由 [runtime_saga_targets.py](../../../tests/entrypoints/runtime_saga_targets.py) 的 `late_confirmation`、`confirmation_without_body` 验证。
- [x] M2.5　**完成后的退款。** 新请求引用原流水，与原单共用可退余额并单独授权。*验收：原单完成后分两次退款，合计不超过原额，并发申请只放行余额内的部分。*

  已完成 `b90668300`，由 [runtime_saga_contract.py](../../../tests/entrypoints/runtime_saga_contract.py) 的 `later_refunds`、`refused_later_refund` 验证，目标端每笔流水都核对原流水号。契约需要声明动作为 `refund` 的操作。只在集群可用，开发 Host 没有生产出口。
- [x] M2.6　**每个未结操作都有责任人和下一动作。** 覆盖租约耗尽、包被撤销后 `saga_next` 为空的情况。审批人失去权限后，新审批可以替换旧审批。*验收：扫描全部未结操作，动作或责任人为空的数量为零。*

  已完成 `3cb9d4789`，由 [runtime_saga_settlement.py](../../../tests/entrypoints/runtime_saga_settlement.py) 的 `second_approver`、`revoked_package`，[runtime_saga_contract.py](../../../tests/entrypoints/runtime_saga_contract.py) 的 `lost_nodes` 和 [runtime_saga_manual.py](../../../tests/entrypoints/runtime_saga_manual.py) 的 `disputed` 验证。全部 Saga 场景运行时持续扫描未结请求，动作、原因或责任人为空即失败。`revoked_package` 在修改前已通过，`lost_nodes` 没有修改前的失败记录。没有使用 Saga 的操作由自建执行程序推进，只提供责任人与处置入口。
- [x] M2.7　**放开契约表达。** 同一动作可声明多次，如两种支付方式。批次成员被拒时按声明决定继续或整单停止。业务代次按订单批准，能放行新尝试。*验收：双支付方式订单与部分拒绝批次各跑通一单。*

  已完成 `520de3065`，由 [runtime_saga_payment.py](../../../tests/entrypoints/runtime_saga_payment.py) 的 `split_payment`、`partly_refused`、`stopped_and_tried_again` 验证。`saga.leg`、`on_refused`、`business_attempts` 都是可选声明，缺省保持原行为。`continue` 只用于没有前序操作的 `independent` 批次。给已有操作补 `leg` 等于换业务身份。
- [x] M2.8　**适配器按目标隔离。** 现为单循环，逐笔处理，慢目标会拖住全部目标。改为每目标独立队列、并发和限速，失败写回请求并带目标与操作编号。先证明再处理两项疑似问题：节点与目标时钟偏差烧掉尝试，防重期满后的否定回执被接受。*验收：一个目标挂起时其他目标延迟不变。*

  已完成 `bd3f4e442`，由 [runtime_saga_isolation.py](../../../tests/entrypoints/runtime_saga_isolation.py) 验证。两项疑似问题都已复现：目标时钟快 3 秒时三次尝试在许可阶段耗尽，订单失败；防重期满后的否定回执使已扣款的订单按未发生结案。现在未使用的许可不计入尝试，期满后的否定回执只有带 `history_complete: true` 签名才算证明。`hanging_target` 中正常目标的派发延迟在挂起前为 0.16–0.28 秒，挂起期间为 0.23–0.34 秒。通道按部署计数，两个部署共用一个目标时各自计数。
- [x] M2.9　**补齐入口级测试。** 原契约 C1–C19 的缺口见[验收方案](E2E-ACCEPTANCE.md#主线二业务事务契约)。Saga 用例目前全部使用 `saga_fixture=true`，补 HTTPS 与真实查单间隔。`link_child`、`link_remote`、`remote_proof` 没有宿主调用，接入或从 [EFFECTS.md](EFFECTS.md) 删除相应说明。*验收：AT-05 至 AT-07、AT-12 至 AT-16、AT-27。*

  已完成 `f5e4df2a3`。[runtime_saga_orders.py](../../../tests/entrypoints/runtime_saga_orders.py) 覆盖 AT-06、AT-07、AT-12 至 AT-16，[runtime_saga_tls.py](../../../tests/entrypoints/runtime_saga_tls.py) 覆盖 AT-27，测试 CA 与证书在运行时生成。AT-05 随 M2.8 完成。随机模型测试（AT-28）在 [model_tests.rs](../../../crates/core/src/service_transactions/model_tests.rs)。子请求目前不能拥有业务事务，`link_child`、`link_remote`、`remote_proof` 没有接入，[EFFECTS.md](EFFECTS.md) 已改为记录缺少的三项。内部服务返回事务时的拒绝有端到端测试，跨服务委托的拒绝只核对过代码。

### M3　扩容与数据保留

- [x] M3.1　**单进程并发执行。** [scheduling.rs:140](../../../crates/host/src/cluster/scheduling.rs) 一次只跑一单，每个存储只有一个通用连接。引入连接池和可配置的执行并发。

  已完成 `57c67f197`，由 [runtime_parallel.py](../../../tests/entrypoints/runtime_parallel.py) 的 `together`、`declared`、`isolated`、`ended`、`broken` 验证。修改前 8 个请求逐个执行。连续性与故障场景另以 `parallel_requests: 4` 各跑一遍通过。缺省仍为 1。包的 `limits.concurrency` 按进程计数，而 SDK 构建时会从清单中去掉 `limits`，目前只有直接写入清单的包受此约束。
- [x] M3.2　**按请求加锁。** 领取、步骤提交和查询都锁作用域行，v2 也是如此，见 [service_cluster.rs:210](../../../crates/adapters/src/storage/service_cluster.rs)。步骤提交只锁请求与受影响的业务键，查询不加锁。同时验证独占写者不会被共享锁长期挤占。*M3.1 与 M3.2 共同验收：独占机器上，独立键的完成率随 Runtime 数增长，曲线与瓶颈写入报告。*

  锁的改动已完成 `91edbbd4e`，加锁顺序见 [locks.rs](../../../crates/adapters/src/storage/service_cluster/locks.rs)。两种账本布局都按请求加锁，缺省仍为 v1：v1 的账本是一条记录，涉及事务的提交逐个进行。
  - [runtime_races.py](../../../tests/entrypoints/runtime_races.py)：3 个 Runtime 与 2 个 Control 争用同一批业务键，每种布局随机强杀 17 或 18 次，由独立 SQL 核对不变量。种子 21663707、7 至 10 在两种布局下通过，没有死锁，独占者最长等待 0.76 秒。它先后查出续租中的租约未计入并发上限等问题，已修正并补了存储测试。
  - 独占者不被挤占：16 个连接持续持有共享锁时，只用行锁的独占者等待 20.5 秒，经过闸门时最长 0.13 秒。
  - [runtime_throughput.py](../../../tests/entrypoints/runtime_throughput.py)：独立键、几乎不耗时的处理器、v1 布局、每个 Runtime 150 单，单轮测量。8 核开发机与其他工作共用，测量时负载 6 至 15。单位为每秒完成的请求：

    | Runtime × 并发 | 1×1 | 2×1 | 4×1 | 1×4 | 2×4 | 4×4 |
    |---|---|---|---|---|---|---|
    | 改锁之前（`57c67f197`） | 28.9 | 31.5 | 43.4 | 31.7 | 36.5 | 40.6 |
    | 改锁之后 | 59.0 | 83.3 | 94.6 | 65.9 | 66.4 | 80.1 |

  - 剩余的作用域级瓶颈是事件游标行，从最后一条语句占用到提交。Agent 轮次、撤权与发布仍独占作用域。
  - **尚未验收**：独占机器上的扩容曲线没有测。上表只说明趋势，1×4 到 2×4 没有增长，原因未查明。
- [x] M3.3　**降低空闲轮询。** 归档 300 毫秒、Webhook 500 毫秒、委托 150 毫秒、每个订阅 250 毫秒，都是加锁事务。改为只读检查配合 `LISTEN/NOTIFY`，保留低频兜底扫描。*验收：空闲时写事务接近零，丢通知后仍能推进。*

  已完成 `ecfb9f478`，由 [runtime_idle.py](../../../tests/entrypoints/runtime_idle.py) 验证，20 秒空闲期内计数：
  - `quiet`：2 个 Control、2 个 Runtime、一个 Webhook 和一个等待人工的订阅者，写事务由 341 个降到 2 个。`adapter`：带两个适配器和一个等待批准的订单，由 481 个降到 1 个。剩下的是节点心跳。
  - `prompt`：新请求在受理后约 10 毫秒被领取，机器繁忙时 25 至 92 毫秒。
  - `lost`：反复切断全部通知连接，请求与归档照常完成。没有通知的到期任务由每 3 秒一次的兜底扫描发现。

  没有消除的等待期写入：跨包委托在等子请求时仍每 350 毫秒写一次。受管发布的登记行仍随 3 秒心跳重写，见 M3.6。
- [x] M3.4　**配额与健康查询不扫历史。** 用计数行和部分索引。`bytes` 配额随对象释放而减少。*验收：历史增长 100 倍后，领取与健康查询延迟不变。*

  已完成 `1bce36e8e`，由 [runtime_history.py](../../../tests/entrypoints/runtime_history.py) 验证：
  - `hundredfold`：请求记录由 347 条用 SQL 增长到 35047 条，`service.health` 中位数由 6.4 到 6.0 毫秒，受理到领取的中位数由 11 到 10 毫秒。修改前的程序在增长后 `service.health` 超时并返回 503。`runtime_events` 没有随之增长，领取与健康查询不读它。
  - `counted`：`bytes` 配额在对象回收后释放，`--role migrate --check` 能发现错误的计数。
  - [runtime_races.py](../../../tests/entrypoints/runtime_races.py) 在随机强杀后用全部记录重算计数，结果一致。
- [x] M3.5　**数据保留与压缩。** 事件表每步存一份完整检查点，变更日志再存一份。换代又要求事件从游标 1 连续，无法直接删除。方案为签名压缩检查点、按时间分区、增量检查点，心跳不进变更日志，对象按引用回收。*验收：压缩后仍能换代、回放和审计，已归档请求可读回，未决操作的证据不被清理。*

  已完成 `61ab08f91`，规则见[保留与清理](../../runtime/storage-and-recovery.md#保留与清理)，由 [runtime_retention.py](../../../tests/entrypoints/runtime_retention.py)、[runtime_retention_ledger.py](../../../tests/entrypoints/runtime_retention_ledger.py) 与 [runtime_migration.py](../../../tests/entrypoints/runtime_migration.py) 的 `bounded` 验证：
  - 每单 10 步，6 批各 60 单，每单在库中留下的行：默认布局由 36.7 KB 降到 2.6 KB，v2 布局由 102 KB 降到 4.5 KB。各批数值相同，剩下的是归档条目和文件登记，不含事件。清理之后增量是常数，不是零。
  - 检查点存为差异，变更日志不再复制事件，也不记心跳与续租。没有声明策略时不删除任何内容。
  - 清理后换代、审计和读回归档在两种布局下通过。在清理的 8 个位置强杀 Control，历史始终完整，下一轮接着完成。
  - 未结清的操作、争议、Agent 未了结的写入和待投递的任务让请求保持完整，`service.health` 给出原因。已清理的交易仍可退款，超额仍被拒绝。
  - 没有按时间分区：请求可以任意久不结束，按时间整段删除会带走未结请求的事件。改为每个请求一个短事务。
  - 未验证：4 小时连续运行（AH-18）、百万级请求下的清理速度。
- [x] M3.6　**拆分发布登记。** 发布、证据、节点存在同一行 JSON 中，每次提交与每 3 秒心跳都重写整行。证据、绑定和节点各自成行，失联节点可过期或移除，不再阻塞协议升级。*验收：登记行大小不随请求数增长，AH-12 通过。*

  已完成 `728632298`，由 [runtime_registry.py](../../../tests/entrypoints/runtime_registry.py) 与 [runtime_migration.py](../../../tests/entrypoints/runtime_migration.py) 的 `registry` 验证：
  - `constant`：5、50、150 单后登记行固定为 187 字节，修改前为 6287、41112、118562 字节。
  - `lost_node`：失联节点由 `remove_node` 移除并留下审计，随后可以提升协议下限。被移除的节点恢复后须重新登记。
  - `publish_race`：两个 Control 同时发布，只有一个成功，另一个得到 `release_revision_changed`。
  - `idle`：空闲的受管部署 20 秒内写 2 次，修改前 16 次。
  - 受管部署吞吐（每 Runtime 120 单，开发机有其他负载）：4 个 Runtime 各 4 个名额由 6.6 到 76.7 单每秒，单 Runtime 单名额由 24.0 到 41.8。数字只用于前后比较。
  - 真实的第 5 版 Host 建库并执行后升级到第 6 版，证据链与绑定保持不变。
- [x] M3.7　**目录故障隔离。** [api.rs:61](../../../crates/host/src/cluster/api.rs) 打开任一成员失败，整个进程就无法启动。逐个加载并标记不可用，按数据库共享连接与调度线程，取消 63 个服务的固定上限。*验收：一个成员库停机时，其他服务可启动、可受理。*

  已完成 `1168ab696`，由 [runtime_members.py](../../../tests/entrypoints/runtime_members.py) 验证，Control、Runtime、Adapter 均覆盖：
  - `down`、`main_down`、`adapter`：一个成员的数据库停机时重启各进程，0.2 秒内开始服务，其他服务照常受理和执行，调用停机成员得到可重试的 503。数据库恢复后该成员在 0.8 秒内自行加入。修改前进程无法启动。
  - `wrong`：身份或配置错误的成员被拒绝并在 `/ready` 中写明原因，不当作故障反复重试，改正后须重启。主配置本身有错，或目录自相矛盾，进程仍拒绝启动。
  - `slow`：一个服务的数据库被锁住时，另一个服务的请求中位数 0.12 秒，最慢 0.16 秒，修改前最慢 2.07 秒。
  - `many`：3、24、72 个服务共用一个库，Control 的连接数为 4、4、4，Runtime 为 6、6、7，Control 线程数为 13、13、13，Runtime 为 16、16、19。修改前 3 个与 24 个服务时 Runtime 的连接数为 9 与 32，Control 线程数为 18 与 60，72 个服务拒绝启动。
  - 72 个服务启动后全部就绪需 11.4 秒，各成员逐个打开。
  - `back`：数据库恢复、健康检查返回 200 之后，下一次调用直接成功。修改前 12 轮断开重连中有 5 轮仍返回 503：健康检查与业务各自记录"连不上"，断线前空闲的连接也没有被发现。
- [x] M3.8　**版本化迁移器。** 增加版本表、逐版本脚本和启动兼容检查，替代手工 psql。*验收：旧库逐版升级，中断后可续，不兼容的二进制拒绝启动。*

  已完成 `2336551cd`，由 [runtime_migration.py](../../../tests/entrypoints/runtime_migration.py) 的 `steps`、`interrupted`、`broken`、`accounts`、`newer` 验证，另用两份较早的真实 Host 建库后升级并继续执行。修改前的 Host 会在版本号更高的库上启动。升级由 `devdesk-host --role migrate` 离线执行，每版一个事务，不提供降级。升级后旧版本的程序不能再启动，已经运行的进程不会被中断，升级前应先停止。

### M4　部署、变更与切换

- [x] M4.1　**在线变更策略。** 并发、配额、停滞时限、发布公钥、审批人、令牌轮换改为带修订和审计的管理命令。令牌轮换不再要求五签交接。运行中持续比对副本配置，目前只在 Control 启动时检查。*验收：AH-14、AC-11。*
  已完成 `46c61100c`、`412462e4d`、`ae754f5ff`，由 [runtime_policy.py](../../../tests/entrypoints/runtime_policy.py) 的六个场景验证，规则见[配置变更](../../runtime/operations.md#配置变更)。修改前，改动其中任一项后 Control 都无法启动，配置不同的进程在运行中也不会被发现。
  - `online`：请求持续提交时调低和调高并发、增加公钥并发布新版本、轮换令牌，没有请求被拒绝，每次变更有修订和审计。
  - `drift`：运行中改掉一个 Control 或 Runtime 的文件，只有它停下，`/ready`、健康检查和告警给出字段名，改回后自行恢复。
  - `rights`：同一修订上的并发变更只成功一个，重复命令返回第一次的回执。新权限要第二名管理员确认，撤销的令牌立即失效，打开着的事件流在 3 秒内结束。
  - `limits`、`offline`、`adapter`：调低并发不中断在途请求，单管理员部署离线接受新权限，配置不同的 Adapter 不发出操作。
  - 数据库升级到版本 8。旧程序升级后不能启动，已在运行的旧进程看不到在线变更，修改规则前要全部换成新程序。没有做运维页面，用 [policy.py](../../../scripts/domain/policy.py) 操作。
- [x] M4.2　**可运行的 Linux 部署。** [systemd 单元](../../../scripts/domain/deploy/devdesk@.service)启用 `PrivateTmp`，而 ESM 处理器通过 Docker 绑定挂载临时文件，两者冲突，单元也未授予 Docker 权限。按[决策 1](#四待定决策)确定隔离方式，提供单元、容器镜像和前提清单，在 Linux CI 中安装运行。Control 允许配置监听地址。*验收：AH-16。*
  已完成 `db6fefd8f`、`26aa62953`、`3331c93af`，由 [runtime_deployment.py](../../../tests/entrypoints/runtime_deployment.py) 在 Ubuntu 24.04 arm64 虚拟机上验证，含安装指南逐条执行、系统重启和强制断电。处理器由独立账户的 rootless Podman 执行，见[安装说明](../../runtime/deployment.md#在-linux-上安装)。容器镜像中的 Runtime 只支持 WASM 包。CI 作业已编写，尚未在 GitHub 上运行。x86_64、物理机和云主机没有验证过。
- [x] M4.3　**非计划数据库切换。** 候选库必须与最后一次快照摘要完全一致，快照后有任何写入都无法完成交接。每阶段还要全量重算，客户端限时 35 秒，见 [handover.py:119](../../../scripts/domain/handover.py)。接入高可用管理器的任期作为围栏，使用增量摘要，公布支持的拓扑。未配置 `durability` 时启动须告警。*验收：持续写入期间杀主，已确认记录零丢失，恢复时间达到约定。*
  已完成 `713129a35`、`7b3db0292`、`f5d4c41a3`、`7b421f150`、`e217d506b`，由 [runtime_failover.py](../../../tests/entrypoints/runtime_failover.py) 在 macOS 上用真实的 Patroni 4.1.5、etcd 3.6.18 和三个 PostgreSQL 17 验证。持续写入期间分别杀掉主机、等待备库时的主机和数据库进程，29.2、19.6、20.7 秒后恢复确认，357 条已确认记录零丢失。换主保留写入世代，理由写在 [term.rs](../../../crates/adapters/src/storage/service_cluster/term.rs) 开头。交接只有第二阶段读取全部内容。支持的拓扑与手册见[存储与恢复](../../runtime/storage-and-recovery.md#数据库高可用)。AH-09 的停机缩短为 30 秒，五分钟留待最终验收：`runtime_failover.py standby --gone 300`。与 M4.5 合并后重跑了 `crash`（23.2 秒恢复，132 条零丢失）、`standby`、`cold`、`order` 和 `migration`，没有重跑 `stale`、`adopt`、`lost` 和 `takeover`。没有验证网络分区、Linux、TLS 的 REST 端口和托管数据库。
- [x] M4.4　**数据库与对象客户端。** 数据库启用 TLS、套接字超时与保活，连接损坏后重建并反映到就绪。对象客户端支持区域、分段上传和会话令牌，正常读取只访问一份。*验收：AH-04、AH-10。*
  已完成 `d63036c42`、`74f536508`、`43af109df`，由 [runtime_clients.py](../../../tests/entrypoints/runtime_clients.py) 与 [runtime_objects.py](../../../tests/entrypoints/runtime_objects.py) 在 macOS 上验证。数据库连接静默后，健康检查 1.2 秒内失败，调用 4 秒内结束，恢复后 0.1 秒就绪；提交的应答丢失时每个事件只记一次；目标不应答时只扣一次款。AH-10 的停机时长缩短为 10 秒，五分钟的完整时长留待最终验收：`runtime_objects.py outage --outage 300`。断连用代理静默和暂停进程模拟，没有在网络层丢包，也没有在 Linux、托管数据库和真实云存储上验证。已有部署的明文远程连接只告警，新部署须写明 `sslmode`。
- [x] M4.5　**租户隔离落到数据库。** 目前只有应用代码过滤，一个应用角色能读写库内全部作用域。增加行级策略或按租户分角色，Control 与 Runtime 权限分开，订阅名额按租户计算，鉴权先于解析 24 MB 请求体。*验收：用 Runtime 的数据库账号直接查询，读不到其他租户的数据。AC-15 通过。*
  已完成 `6dce48898`、`8c5c95ca2`，由 [runtime_tenants.py](../../../tests/entrypoints/runtime_tenants.py) 的四个场景在 macOS 上验证，说明见[数据库账户与租户隔离](../../runtime/storage-and-recovery.md#数据库账户与租户隔离)。
  - `apart`：两个租户共用一个库和同一组进程，请求键、文件名和订单号相同，各付款一次。用一个租户的 Runtime、Adapter 和 Control 账户直接连库，查询全部表、分区、视图并调用全部所有者函数，都得不到另一租户的内容，也改不了。Runtime 账户不能写令牌、发布、审计和配额归属。常用查询在策略下仍走索引。
  - `roles`：v2 账本上的一笔 Saga 订单由 Control、Runtime 和 Adapter 各用自己的账户完成预留、扣款、记账和确认。
  - `full`（AC-15）：一个租户占满订阅名额时，另一个租户仍能订阅。陌生令牌只发出请求头就得到 403，拒绝留有记录和计数。
  - `single`：单一账户的部署照常工作并告警没有隔离，有未结订单时切换到分开的账户，再收回旧账户，数据没有变化。
  - 数据库升级到版本 11。数据库所有者、离线工具、公共目录中的总量和对象存储的共用凭据不在隔离范围内。没有做策略前后的吞吐比较，没有用分开的账户运行委派部署、受管发布和五阶段交接，留待最终验收。
- [x] M4.6　**可观测性。** 结构化日志带请求与节点编号，提供指标端点，告警主动推送。死信 Webhook 可查询、可重投，审计记录可查询，被拒绝的调用留痕。*验收：注入 Docker 故障、归档停滞和死信，告警均包含节点、请求编号与原因。*
  已完成 `49ce9b97f`，由 [runtime_operators.py](../../../tests/entrypoints/runtime_operators.py) 的八个场景验证，说明见[日志](../../runtime/operations.md#日志)、[指标](../../runtime/operations.md#指标)、[告警推送](../../runtime/operations.md#告警推送)和[审计](../../runtime/operations.md#审计)。
  - `alerts`：Docker 故障、归档停滞和死信各推送一次开始和一次结束，都带节点、请求编号和原因。两个 Control 不重复发送，接收方停机期间的消息在恢复后送达。
  - `log`、`metrics`、`workers`：四种角色的每行日志是一个 JSON 事件，指标在单独的地址，标签不含请求编号和主体，数据库不可用时仍有应答。
  - `deliveries`、`audit`、`refusals`：停止投递的回调能查询并以原编号重发，决定按时间、类别、主体和请求查询，被拒绝的调用按调用者、方法、原因和小时计数。
  - `agents`：等人批准的写入单独告警为 `tool_approval_overdue`，等待撤销时给出责任人 `compensator`。
  - 数据库升级到版本 9。升级前的审批只留在请求的事件里，没有补进审计。告警推送和死信处理没有做运维页面，用接口操作。向公网接收方的投递没有验证。
- [x] M4.7　**配置 Schema 与校验命令。** 约 64 个字段目前没有 Schema。启动前一次报出全部问题。*验收：含多处错误的样例配置，一次运行列出每处字段与期望值。*
  已完成 `2128f353d`、`20e7db796`、`850756d53`、`092ce289b`。[Schema](../../../schemas/runtime-deployment.schema.json) 描述生产进程读取的全部字段，`--role preflight --config 文件 --for 角色` 按它一次列出全部错误，给出路径、期望和现状，不连接任何地址，也不显示文本值，见[配置检查与字段表](../../runtime/configuration.md)。启动时做同样的检查，每处写一行 `configuration.finding`。是否拒绝启动仍由原来的代码决定，所以现有部署不受影响。取值范围与代码的常量由单元测试比对，代码读取 Schema 没有的字段时测试失败。[runtime_configuration.py](../../../tests/entrypoints/runtime_configuration.py) 验证一份含 8 处错误的配置，以及带多余字段的 Runtime 仍能完成请求。名单中的字段名（`cfg[*key]`）扫描不到，要由新增的人登记。配置与现行规则的矛盾、`containers` 目录的归属，离线检查不能发现，后者由 `check-node.py` 检查。
- [x] M4.8　**审批与运维界面。** 待审批列表、Saga 处置、请求检索、暂停与取消。修复审批人答复成功后页面仍报错的问题，见 [ClusterWorkbench.tsx:251](../../../web/src/core/ClusterWorkbench.tsx)。*验收：审批人与运维人员只用页面完成一次退款审批和一次停滞处置。*
  已完成 `f0b6ac5b1`、`ced3b39be`、`64c4e1f9c`、`dfde11481`、`b1360a55e`，由 [runtime_desk.py](../../../tests/entrypoints/runtime_desk.py) 验证，数据库账本和目标自己的流水分别核对。浏览器场景为手动运行，提交时只跑 `lists` 与 `split`。历史很长时，不带条件的检索还缺一个索引；提交签名回执和对账识别费用仍用接口。

### M5　补齐共享内核、Agent 与改进闭环

- [x] M5.1　**宿主不再自行裁定。** 取消、租约耗尽、恢复复核失败、委托失败、开发侧步骤重试与期限都交给内核，宿主执行返回的动作。删除没有读者的裁定字段或让它生效。*验收：AK-06，宿主代码不再直接写入阻塞、取消和失败状态。*
  已完成 `38e098f13`、`8455dee6d`、`53e00ec28`、`65d47c6ab`，规则在 [transition.rs](../../../crates/core/src/service_runtime/transition.rs) 与 [deadline.rs](../../../crates/core/src/service_runtime/deadline.rs)。[runtime_states.py](../../../tests/entrypoints/runtime_states.py) 用同一 ZIP 在两端各取消三次，状态序列与期望表一致。`upgraded` 场景由旧版 Host 留下停住、停止中、等人和计算中的请求，新版接着完成，需要旧版二进制，为手动运行。[state_tests.rs](../../../crates/host/src/cluster/state_tests.rs) 扫描两个宿主的源码，四处例外各有理由。裁定里没有读者的 `required`、`retry_delta` 和 `reconcile` 动作已删除，旧检查点仍可读取。两端仍有两处不同，没有改动：识别费用未核清时，生产拒绝取消；请求因错误停住后被取消，开发侧以 `failed` 结束，生产以 `cancelled` 结束。
- [x] M5.2　**生产 Agent 执行端。** 现在 Runtime 停在 `waiting_agent`，只有测试去领取。[agent_bridge.py](../../../scripts/domain/agent_bridge.py) 是库，Linux 路径没有网络。增加复用现有 Harness 适配器的执行角色，经受控网关访问模型。*验收：Linux 上无人值守完成一单真实岗位步骤，断线后换节点继续。*
  已完成 `96c8e72b2`、`44c7e0b62`、`faef3dd0c`、`824397395`、`85fb672b5`、`1fc753584`、`41296c10e`。场景测试里的模型由本机替身扮演，按真实的线上格式回答。2026-12-28 另用付费模型 `glm-5.3-flash` 做了一单：两次调用，输入 1926、输出 488 tokens，经审批后领料 2 件，库存从 10 减到 8。这次运行还发现执行端交还轮次前给出的批准会作废，由 `658fb35a6` 修复。真实模型只在 macOS 上验证过，Linux 节点上没有。执行端是 `devdesk-host --role agent`，用无网容器运行 Pi，自己的网关持有模型凭据。每次模型调用前后都在请求记录里登记，授权过期后不能再添加：没有产生费用，或答复已经保存的一轮由其他节点继续，结果不明的一轮停下来等管理员。[runtime_turns.py](../../../tests/entrypoints/runtime_turns.py) 验证登记与接续规则，[runtime_executor.py](../../../tests/entrypoints/runtime_executor.py) 验证真实执行端，[runtime_executor_nodes.py](../../../tests/entrypoints/runtime_executor_nodes.py) 在两台由 systemd 启动的 Debian 13 arm64 容器节点上按安装脚本部署，一单在单节点上无人值守完成；另一单在执行中强制停掉一台，另一台自动接着做完，其中的写入照常由审批人批准。节点场景为手动运行。x86_64、发行版自己的内核、AppArmor 和整机重启没有验证。1000 个轮次等待时，一次查询从数据库读 0.25 MB，之前是 12 MB。用法与限制见 [Agent 执行端](../../runtime/agent-executor.md)。
- [x] M5.3　**Agent 写工具参数化。** 变更内容与期望修订写死在部署配置，成功一次后都会 `revision_conflict`。改为按 Schema 校验参数，审批时读取修订。*验收：同一工具连续服务三个请求，每次按当时的修订生效。*
  已完成 `b97e9cbc3`、`95fff3288`、`176b3d419`、`d43c32155`，由 [runtime_tools.py](../../../tests/entrypoints/runtime_tools.py) 验证，数量与修订直接从数据库账本核对。三个请求先后使用同一工具，各按当时的修订写入。提出、批准、写入是同一条记录，批准后资源有变化就不写入，带着最新数量重新询问。审批人可以拒绝并说明原因，没有人持有轮次时也能决定。撤销按数量退回本请求的写入，其他请求后来的写入保留，此前遇到其他写入会拒绝撤销。定义的写法见[工具](../../runtime/capabilities.md#工具)，旧的固定模板在启动时被拒绝。Agent 由脚本扮演，`G` 套件用替身镜像通过，真实模型与 Linux 执行端归 M5.2。页面场景 `card` 为手动运行。
- [x] M5.4　**两端逐步对照。** 建立规范化轨迹与独立期望表，覆盖事件、原因、写入次数和外部调用次数，取代只比里程碑的 P 套件。离线回放须重新执行归约并与历史结果比较，目前只核对事实摘要。*验收：AK-01、AK-10。在内核中植入一条错误规则，期望表能发现。*
  已完成 `68152a4fa`、`bb4d68e78`、`22c8561cb`、`8d365ba68`、`7ab763d44`、`0c7b8cdc4`。期望表 [expected.json](../../../tests/fixtures/parity/expected.json) 由人按契约和文档写成，[runtime_parity.py](../../../tests/entrypoints/runtime_parity.py) 让同一 ZIP 在两端运行，各自与表比较轨迹、原因、结果、文件、写入次数和外部调用次数，次数从数据库和被调用的程序取得。用例为正常完成、人工拒绝、三种取消、超时后恢复、未声明的操作，以及三个子请求中一个失败。Agent 写入与 Saga 补偿只有集群支持，单独与表核对。归一化时略去的内容和已知差异各有理由，没有用到的条目会使对照失败。识别费用未核清时取消、取消途中的争议、调用过子请求后的 `fail` 三处差异列在表中，没有运行。`preflight --replay` 逐个事件重新归约，能读取数据库的差异行、归档和签名归档，[runtime_replay.py](../../../tests/entrypoints/runtime_replay.py) 在数据库和对象存储销毁后运行。此前写入的检查点没有保存处理器给出的效果，报告为不可比并写明字段，不算一致。场景 `planted` 用带 `planted-rules` 特性的调试构建植入三条错误规则，两端结果相同而期望表各自发现。该特性在关闭调试断言的构建中不能编译。CI 中新增的步骤尚未在 GitHub 上运行。
- [x] M5.5　**目标适配器开发包。** 提供协议 Schema、模板和一致性测试工具，至少接通一个预生产目标并由业务方签收。*验收：未参与开发的人员用模板接入新目标并通过一致性测试。*

  已完成 `f515fcb7a`、`f42d4aba7`、`6c3811755`、`60b5935b5`，**两项验收未做**：没有接通真实的预生产目标，也没有业务方签收；没有请未参与开发的人员试用，指南只由实施者从空目录照做过。协议见 [target-protocol.schema.json](../../../schemas/target-protocol.schema.json)，由 [contract_tests.rs](../../../crates/host/src/cluster/saga/contract_tests.rs) 逐一对照：100 个证书、路由和回执样例比较 Schema 与 Host 的裁定，Adapter 生成的调用按 Schema 校验。`devdesk-domain target init` 生成模板，`target check` 逐项检查任意 HTTPS 目标，用法见[接入目标系统](../../sdk/target-adapter.md)。模板和业务在另一系统中的变体全部通过，16 种故意写错的目标各被指定的检查发现（[target-kit.test.mjs](../../../sdk/domain/tests/target-kit.test.mjs)）。[runtime_saga_kit.py](../../../tests/entrypoints/runtime_saga_kit.py) 用模板作三个目标，经 HTTPS 完成一单正常结案，以及一单扣款、换钥续期、取消和两笔退款。工具只对证书签署 `environment: test` 的目标运行，这个字段是新增的，Host 目前不检查。协议中的调用没有签名，来源由 TLS 与凭据保证。评审后修正三处：模板的 `stop` 和 `restart` 只结束能证明是本目标的进程；许可已消费但没有发出的调用，经目标证明未生效后不再占用 `max_attempts`，由 [runtime_saga_orders.py](../../../tests/entrypoints/runtime_saga_orders.py) 的 `never_sent` 验证；目标场景的证书和预留时限已放宽，机器繁忙时也能通过。
- [x] M5.6　**子调用能力。** 允许一个请求先后或并行发起多个私有子调用，父流程能处理子调用失败。未声明的效果在导入时拒绝。*验收：AK-13，另用一单并行调用三个子服务且其中一个失败。*
  已完成 `fa39211b6`、`0fdb82477`、`09f66c105`、`19592af47`、`eeede112d`、`a1d6628f1`。`call` 和 `observe` 可以用 `calls` 列出几个子请求，用 `until` 等全部或第一个，规则在 [children.rs](../../../crates/core/src/service_runtime/children.rs)，两端共用。生产把子请求保存在父请求的记录里，由同一个节点同时运行，没有新的数据库版本。[runtime_children.py](../../../tests/entrypoints/runtime_children.py) 用同一 ZIP 在两端运行：三个各计算 2.5 秒的子请求重叠 2.1 秒以上，其中一个被拒时父请求用其余两个的结果完成，另有取第一个、更正后重做、两次转交提问；并验证计算中失去节点和取消。`upgraded` 由旧版 Host 留下停在子请求提问处的请求，新版接着完成，为手动运行。预检和上传新包一次列出缺少的全部能力，两个内置包各指出缺少的扩展。只有运行时才知道的错误不在预检里，例如处理器返回了没有声明的效果。契约写了但处理器从不使用的能力，生产不提供时也会被拒绝。仍有一处不同，没有改动：单独发起的必要子请求失败时，生产直接以它的错误结束父请求，开发侧把失败告诉父请求。
- M5.7　**改进闭环不在本分支实施**，由 `codex/rsi-productization` 负责。该分支未改动集群代码，合并后再核对 `propose_runtime_change` 的消费方和证据导出范围。开发 Host 的目录与调度性能由 `main` 负责，本计划的 M3 只涉及集群。

## 四、待定决策

| 决策 | 建议 | 影响 |
|---|---|---|
| 1. 生产节点怎样运行 ESM 处理器 | 使用专用账户的 rootless 容器运行时，挂载节点可见的独立目录，业务进程不接触系统 Docker socket | M4.2、M1.2 |
| 2. 首个支持的数据库高可用拓扑 | 先支持 Patroni 加同步备库。托管数据库只承诺计划内切换，验证后再扩大 | M4.3 |
| 3. 新作用域默认账本 | M3.1、M3.2 完成并在独占机器上重测后，再决定是否默认 v2 | M3.2、M3.8 |
| 4. 两个内置包是否进入生产运行时 | 维持现状。它们依赖工程扩展，继续由开发 Host 运行，预检给出明确拒绝原因 | M5.6 |

## 五、完成标准

- 每项任务附失败在前、通过在后的测试，以及实现提交。
- M0 至 M2 合入后冻结候选版本，按[端到端验收方案](E2E-ACCEPTANCE.md)执行第一轮。M3、M4 合入后执行扩容与高可用轮次。
- 勾选时写明适用条件，如"仅在配置 `durability` 时"或"仅限声明 `execution_v1` 的包"。
