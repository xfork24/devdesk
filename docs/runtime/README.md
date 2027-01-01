# 领域服务运行时手册

本目录说明如何部署、发布和维护领域服务的生产运行时。运行时的设计依据见[领域服务运行时架构](../design/domain-service-runtime.md)，开发领域包见[上手指南](../onboard/README.md)。

## 两种运行形态

DevDesk 只有一个可执行文件 `devdesk-host`。不带 `--role` 时启动开发 Host，带 `--role` 时进入下表的其他入口。

| 入口 | 用途 | 状态放在哪里 |
|---|---|---|
| 默认启动 | 开发 Host：领域接入、软件开发、工作流与 Agent、试装和验收。一个数据集由一个进程独占 | SQLite 与本地目录 |
| `--role control` | 生产入口：鉴权、受理、交互、事务命令、发布、事件、Webhook、归档。可多副本 | PostgreSQL 与 S3 兼容对象存储 |
| `--role runtime` | 生产执行：领取调用，运行包内处理器，提交步骤。可多实例 | 同上，进程不保留业务状态 |
| `--role adapter` | 受信出站：按账本派发 Saga 操作，向目标系统查询执行结果（查单），收取签名回执并执行补偿 | 同上，另持有目标凭据 |
| `--role agent` | Agent 执行端：领取 Agent 轮次，在无网容器里运行 Pi，经自己的网关访问模型 | 不保留业务状态，另持有模型凭据 |
| `--role preflight` | 离线[检查一份配置](configuration.md)，预检签名包能否部署到目标，或重算一个请求的历史 | 不写状态 |
| `--role migrate` | 由数据库所有者离线升级运行时表结构，见[升级表结构](storage-and-recovery.md#升级表结构) | PostgreSQL |
| `--role import-rsi` | 把生产侧授权证据导入开发数据集，完成后退出 | 开发数据集 |

把开发 Host 的监听地址改成远程地址，得到的仍是单数据集的开发 Host。生产部署使用 Control、Runtime，以及按需启动的 Adapter 和 Agent 执行端。

## 哪些包能在生产运行

包加载器（[`ServiceBundle::open`](../../crates/adapters/src/domain_packages/invocation.rs)）要求目标服务是公开服务、声明了 `handler`，并且包的 `requires.extensions` 为空。[准入检查](../../crates/host/src/cluster/admission.rs)再核对签名或授权摘要、能力清单与部署授权。

| 能力 | 生产运行时的支持范围 |
|---|---|
| ESM、WASM 处理器 | 支持。处理器只接收冻结输入、已提交状态和可信回执 |
| 文件、材料识别与表格写出 | 支持 `file` 效果和材料操作 `recognize`、`sheet_write`、`workbook` |
| 人工交互 | 支持 requester、reviewer 应答，以及声明了人数门槛的 approver 会签 |
| 业务实体 | `state_get`、`state_put` 按修订检查写入集群自己的实体记录，并按实体 Schema 校验。写进 `complete.state` 的写入与办结在同一个提交里生效，内部服务和受托处理的请求不能使用。处理器能读到 `requester_id` 与 `created_at` |
| Agent 步骤 | 工作流效果转为受控的 Agent 轮次，由 [Agent 执行端](agent-executor.md)领取和交付 |
| 外部业务操作 | 按 `transactions` 声明登记，由受信适配器执行。需要审批与查单 |
| 同包私有依赖 | 支持多层嵌套与同一步并发发起多个子请求，子服务失败由父服务处理。子服务仅允许使用 `interaction`、`complete`、`fail`、`continue`、`wait`、`call`、`observe`、`forward`、`adopt`、`cancel_call`（不支持 `answer`、文件产出或外部事务） |
| 跨包依赖 | 支持一层只读计算，需要双方部署互相授权 |
| Git、工程容器和其他宿主扩展 | 不支持。`domain-onboarding` 与 `software-development` 声明了工程扩展，只在开发 Host 运行 |

加载成功只说明包可以被打开。用[预检](releases.md#预检)核对每个分支需要的能力。

## 阅读入口

| 要做的事 | 页面 |
|---|---|
| 准备数据库、对象存储和配置，启动各角色，接入网关 | [部署](deployment.md) |
| 查字段，一次找出配置中的全部错误 | [配置检查与字段表](configuration.md) |
| 预检、签名、分发、灰度、回退和协议升级 | [发布与升级](releases.md) |
| 绑定 OCR、模型、Agent 岗位和工具，设置配额 | [能力绑定](capabilities.md) |
| 安装 Agent 执行端，配置模型，处理丢失的轮次 | [Agent 执行端](agent-executor.md) |
| 接入扣款、库存等外部操作，审批、核对和补偿 | [业务事务](transactions.md) |
| 为银行、库存等外部系统开发适配器并做一致性测试 | [接入目标系统](../sdk/target-adapter.md) |
| 理解检查点、租约和节点接管，做备份、表结构升级和数据库换主 | [存储与恢复](storage-and-recovery.md) |
| 健康检查、告警、诊断、停止受理、证据回流 | [日常运维](operations.md) |
| 安装、启动和维护开发 Host | [开发 Host 运行指南](../design/run-binary.md) |

## 已验证的范围

运行时已在本机用隔离进程、容器化 PostgreSQL 17、MinIO 和独立的模拟业务目标验证过。用例位于 [`tests/entrypoints/`](../../tests/entrypoints/)，统一套件入口为 [`scripts/check/runtime-suites.py`](../../scripts/check/runtime-suites.py)（也可直接调用 `domain_runtime.py` 或各专题脚本 `runtime_*.py`）。

```sh
export DEVDESK_SDK="$PWD/sdk/domain"
cargo build --locked -p devdesk-host
python3 scripts/check/runtime-suites.py --list
python3 -B tests/entrypoints/domain_runtime.py --topology machines --suite J,T,E --out "$(mktemp -d)"
```

运行需要 Docker、Node、Python 3、MinIO 和支持 AWS SigV4 的 curl。`machines` 拓扑用不同进程、端口、目录和 ZIP 副本模拟多台机器。这些套件已接入 [`.github/workflows/runtime.yml`](../../.github/workflows/runtime.yml) CI 流水线（PR、`main` 推送、合并队列及夜间构建自动运行），不在本地 `check.sh` 中；修改运行时代码后建议本地主动执行相关套件。

Linux 部署用 [`runtime_deployment.py`](../../tests/entrypoints/runtime_deployment.py) 在 Ubuntu 24.04 arm64 虚拟机上验证过，覆盖发布包安装、多角色启动、ESM/WASM 请求与系统重启恢复（该脚本会创建系统账户与 systemd 单元，仅限在可丢弃的测试机上运行），对应的 CI 作业同样定义在 `runtime.yml` 中。

x86_64、独立物理机部署、真实商户或 ERP 的事务语义、跨机房切换和生产容量尚未验证，上线前须在目标环境复验。历次验收记录见[计划归档](../plans/README.md)。
