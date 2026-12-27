# 平台制品发布执行器

`platform-release.mjs` 在 Host 进程外领取[平台改进请求](../../docs/design/reference/rpc.md#平台制品委托)。支持单次动作和服务管理器常驻运行两种方式。它不接收 Agent 提供的命令行。项目必须事先提供可执行的构建和服务管理适配器，以及独立的只读核对适配器。仅具备 Host 和领域包时请保留交付模式，不填写 `platform.release`。

## 准备与授权

在独立试验项目使用同机回环端口、同一数据集和同一操作员授权。两版 Host 都要支持 `workflow.improvement.release` 和同一项目存储格式。发布者在可信发布机核对源码提交、构建记录及平台签名，仅为该提交构建的产物签发来源证明。发布者和执行器各自保管独立 Ed25519 PEM 私钥，文件权限设为 0600。不要把密钥、访问令牌或数据集放进工作区、探针目录或日志。

```sh
node scripts/release/platform-release.mjs attest "$BINARY" "$PUBLISHER_PEM" "$SOURCE_COMMIT"
node scripts/release/platform-release.mjs grant "$RECIPE" "$EXECUTOR_PEM"
node scripts/release/platform-release.mjs step "$RECIPE" "$EXECUTOR_PEM" "$REQUEST_ID" "$JOURNAL"
```

第一条命令输出发布者公钥与绑定完整提交、文件 SHA-256 的签名证明。第二条读取以下 UTF-8 JSON 配方，输出可交给项目操作员的 `platform.release`。文件名均为本机规范绝对路径，摘要为小写十六进制 SHA-256。

| 配方字段 | 来源 |
|---|---|
| `project_id`、`domain_epoch`、`port`、`data` | 当前试验项目、激活代次、Host 端口和传给 `--data` 的父目录。父目录设备号、inode、路径和 `core/.devdesk-dataset` 标记文件参与身份摘要 |
| `repository`、`branch` | 允许合入的确切仓库与目标分支 |
| `publisher_key`、`baseline`、`previous`、`candidate` | 第一条命令的 `publisher_key` 与基线 `identity`、基线制品路径和独立的候选输出路径 |
| `modules`、`modules_digest`、`capabilities` | 相关模块地图文件、文件摘要与能力目录顶层字段名数组。缺失字段记为 null。各摘录限 8192 字符 |
| `limits` | 每次观测的整数上限，至少包括 `http_ms` 和 `cli_ms`。总耗时、用量和可选费用上限仍由 `evaluation` 冻结 |
| `driver`、`inspector` | 两个独立对象，各含 `file` 和 `sha256`。正式执行和核对必须使用不同程序 |

项目操作员通过 `workflow.improvement.configure` 保存配方委托、正式交付流程和评价计划。第三条命令读取 `DEVDESK_ACCESS_TOKEN` 访问本机 Host。日志目录使用私有规范绝对路径，执行器按操作 ID 分目录保存带签名的观测。进程外凭据、服务启停和系统签名由授权环境提供。

## 后台服务

Host 归档包含 `platform-release.mjs`。使用稳定安装路径和 Node 22 或更新版本。操作员在 Host 的项目身份目录单独登记 `release_executor`，绑定项目和版本，只允许读取发布队列、当前动作所需材料、能力目录和自身授权，以及提交签名执行回执。服务拒绝普通管理员会话和其他项目身份。不要把操作员令牌交给服务。

首次接入可执行下列安装命令。四个参数依次为受信配方、执行私钥、持久化日志目录和专用访问令牌文件。使用由当前非 root 用户独占、预先存在的规范绝对路径。安装会核对配方、授权及队列可读性，再按数据集摘要注册用户服务。无需为每次修复手工拉起执行器。

```sh
node platform-release.mjs install "$RECIPE" "$EXECUTOR_PEM" "$JOURNAL" "$RELEASE_TOKEN_FILE"
```

- macOS 使用当前图形用户的 LaunchAgent。Linux 使用默认用户配置目录的 systemd 用户服务。服务依赖相应的用户会话管理器可用。安装输出服务名。更换委托前先确认无未核对动作，使用系统管理器卸载旧服务并保留日志，安装不覆盖不同配置。
- 注册项仅包含固定路径、配方摘要和执行公钥。受管实例在启动时复核配方、密钥与原日志目录。服务管理器也可用 `node platform-release.mjs serve "$RECIPE" "$EXECUTOR_PEM" "$JOURNAL"`，通过 `DEVDESK_RELEASE_ACCESS_TOKEN` 注入独立凭据。
- 每次从项目队列取至多一个匹配配方的动作，重读操作与修订，切换前核对正式批准。遇到已领取或结果不明的操作先核对。进程复用专有会话。失效后重新认证、重新查队列，禁止直接重发上次写入。独立恢复请求不进入自动执行队列。

服务注册不能证明目标 Host 已受管。仍需提供可信配方、构建与启停驱动、独立核对器和签名环境。此版本未提供跨用户、跨主机或无用户会话的系统级安装。

## 适配器边界

每次调用仅传动作名，一个 JSON 对象从 stdin 进入，一个 JSON 对象从 stdout 返回。执行器只传固定 PATH。适配器须限制自身权限，不得把未经核对的项目输入解释成命令。缺失、超时或异常时返回非零。普通动作均携带 `operation_id`、`project_id` 和 `request_id`。

| 动作 | 输入和结果 |
|---|---|
| `assess` | 从 `origin`、`capabilities`、`modules` 实测归因并返回 `route`、`reason`。配置、授权、组合可解决时分别用 `configuration`、`permission`、`composition` 终止。仅 `platform` 继续交给原 Manager 检查和登记 |
| `build` | 核实正式交付的已合入、已同步提交后传入 `revision`、`repository`、`binary`。受信构建系统按该提交构建，安装到候选路径并返回发布者签发的 `identity` 对象。执行器复核本地字节和签名 |
| `measure` | 每项独立收到 `operation_id`、`run_id`、`ordinal`、`binary`、`sandbox`、`inputs`。在该私有目录内用同一冻结基准的独立副本启动确切二进制，按输入测量并清退进程。结果须含相同 `run_id`、实测 `subject` 文件摘要、`environment_digest`、`outputs`、`metrics`、`elapsed_ms`、`interventions` 和用量 `tokens`、`cost_micros`。未知用量为 null，无模型请求时才可记零。输出按步骤和端口分组，Host 根据预登记断言计算成败 |
| `adopt`、`rerun`、`rollback` | 传入 `binary`、`data`、`port`、`origin`、`inputs`。服务管理器只切换受委托的试验服务，等待原项目可读并给出 `pid`。复跑和切回还须给出原例的 `outputs`。执行器通过 ps、lsof、制品字节、同端口 API 和原请求复核身份。切回还要核对封存历史和基线症状 |

领取后断线时用同一命令、同一日志目录核对。适配器必须按原操作 ID 持久化尝试。核对程序只读现场或读取原尝试结果，禁止重做构建、交付、探针调用或切换。未开始的隔离样本可继续运行。若 Host 未就绪，先由受权服务管理器按原意图恢复可查询状态。任一已启动尝试无法核对时停止，保留现场。

## 验收

执行 `node --test tests/entrypoints/platform_release.test.mjs` 与 `cargo test --locked -p devdesk-adapters --features test-fixtures --test orchestration -- v08_ v09_ v16_` 验证本地协议。真实验收另需可信签名的基线与候选、真实 Agent、原人审、合入与同步原件。每侧至少三次交替测量原例、两项留出、两项既有通过例，覆盖发现与调用、权限负例、HTTP 和 CLI。中断一次验证并核对每次尝试计量、服务身份、原 Manager 签收、归档和切回。不得把本地程序夹具结果作为真实发布证明。
