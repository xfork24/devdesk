# E0 隔离验收基线

2026-12-27，分支 `950eb3033`。验收对象为本机隔离进程、独立配置目录、临时 PostgreSQL 17 和 MinIO。基线二进制 SHA256 `56abbf22455c4a18536a64f501fd61ad04617befd6dca212309de221c1fae9ae`。以下摘要只标识本轮实际样本，不要求不同时间构建的正式制品具有相同摘要。

## E0.1 与 E0.5 产品、操作与权限

| 单元 | 入口 | 兼容及权限 |
|---|---|---|
| Host | `crates/host/src/services`，默认角色和 `--role import-rsi` | 独占开发数据根和 SQLite。按用户配置访问项目、Git、文件及 Harness。导入只读授权证据并写开发项目，无生产写权 |
| Core | `crates/core/src/service_runtime`、`service_binding` 和 `service_transactions` | 纯库，接收受信事实和时钟，禁止自行连接网络或持有凭据 |
| 生产角色 | `crates/host/src/cluster`，同一程序的 `control` 和 `runtime` | 旧单服务配置、受管协议 1/2。Control 持入口授权，Runtime 仅读取配置、包和获准目标，两者读写部署专用 PostgreSQL、对象存储，均无需开发数据集。真实外部业务出口、观察者和审批独立授权 |

隔离启动用例分别创建进程目录并复制 ZIP，检查启动不读取开发项目。入口绑定回环地址，网关终止 TLS。生产身份不得继承开发凭据。具体字段见[试点配置](../domain-service-runtime/RUNBOOK.md)。

| L2 v1 契约或行为 | SDK、Core | 开发 / 集群端口 | 公开入口和验收 |
|---|---|---|---|
| 来件 `continue/file/complete` | SDK 校验 ZIP，`reduce` 校验作用域及事实 | runner / worker 等价子集 | `service.submit/get/download`，P 正反例、E 恢复 |
| 问题及等待 | SDK 声明角色，Core 记录定时与修订 | reviewer、requester 双端，任意会签不作为基线 | 交互、取消和过期答复，P/J |
| 业务 `transaction` | 共享计划、独立业务键、回执和补偿裁定 | 本地库存组 / 受信适配器，依赖部署 | `service.transaction.local` 或事务 HTTP，T 用真实 L2 入口，不用 `transaction_only` 代替 |
| OCR、Agent、私有子服务 | 材料、岗位、Spec 与子依赖声明 | 依赖授权 Provider、受控工具和包范围 | V、G、N，缺能力拒绝 |
| 工程扩展、Git、任意项目 RPC | 开发包声明 | 开发专用，生产缺能力拒绝 | 两个内置包保留在开发侧 |

## E0.2 输入与回执

| 样本 | SHA256 |
|---|---|
| software-development | `912b0f865ff9b2886baaae3213900d81de77bb364360ba58fe1d368e5f987182` |
| domain-onboarding | `8c9431008db31ce0a9248c2e097e6661346d84e5a09a01f58161a110a8dacd94` |
| 点检日报 0.1.0，源码 `31b4df0e9` | `83ea1795d4f10c5d0f024739f24ede5ee237fc4bf377590b6426d33a2203201b` |
| P 来件包 | `38258e3f28608d6387dd02fcd18d6c847f7d3ead818b246ac941a01924dec539` |
| T 订单包 | `4d654a3e1c27033ac7cc2e3b6febd27c99367f1bc5068cc84f38d8d9ece32dac` |

按[运行手册](../domain-service-runtime/RUNBOOK.md)以 `--topology machines --suite P,J,T,E` 和独立 L、J 进程运行。[固定交互输入](../../../tests/entrypoints/runtime_parity.py)、[订单和目标回执](../../../tests/entrypoints/runtime_binding.py)同一场景内不换业务身份。

## E0.3 与 E0.4 验收裁定

沿用委托审批授权，只针对测试样例。商户订单号、动作和批准代次唯一。CNY 按分，收 10000，已退 4000 后只剩 6000 可分配，未决占用不释放。目标封闭且批准仍有效才可复试，技术尝试最多 3 次。样例业务有效窗口 600 秒，撤销以批准的补偿期限为准。独立项分别结清，原子组不得拆单。全程及重放期间保留防重记录，无可信上界不复用。生产政策与容量预算须由实际接入方另行提供。

受理和步骤以事务提交及回执为准，派发以消费许可为可能生效边界，撤权以权威修订提交为准，业务效果以目标流水与核销记录为准，归档另核对版本与对象摘要。单进程或模拟单机中断目标为零已确认丢失，测试租约 3 秒，60 秒内恢复原调用。同步备机、写端点切换由隔离操作员控制，缺完整见证停止写入。物理故障域或存储整体丢失未承诺恢复时间。业务方未提供正式吞吐和 P99 门槛，仅记录基线。

## 初验结果

P 双态确认、拒绝、取消及文件一致。J 等待 3.23 秒，换题后旧答复无效，冲突阻断且归档保持修订 16。T 目标一次生效、独立项尝试 1/2/1，部分取消和补偿完成。E 接管 3.33 秒，完成事件一次，缺记录和旧世代拒写。`npm --prefix sdk/service-client run check` 与两个客户端 Node 测试文件 15 项通过。

L 单池 100 笔，1/4 Runtime 分别为 23.63、16.59 单/秒，排队 P95 4328、6313 毫秒。J 在已阻断请求上连续 20 次读取争议，P95 为 15.668 毫秒。此为单次基线，不能据此推断规模化吞吐。
