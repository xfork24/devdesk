# R4 受限 Agent 与内置包回归

本页记录 R4 的实施与验收。生产执行端、模型调用的登记和丢失后的自动接续由 M5.2 增加，现行规则见 [Agent 执行端](../../runtime/agent-executor.md)。

## 授权与恢复

[生产会话](../../../crates/host/src/cluster/agent.rs)按合同中的操作、角色、输入结构和交付规范建立逻辑轮次。部署配置绑定身份、模型、可用工具和轮数。一次 `service.agent.claim` 只返回当前受权范围的输入、已有上下文、已执行的工具名和短期凭据。数据库保留凭据摘要和领取命令占位，迟到的旧领取命令不会获得下一轮权限。凭据有效期最多 120 秒。交付、主动交接、取消、过期、授权世代改变后禁止原工具桥继续使用。

- [本地 Pi 适配器](../../../scripts/domain/agent_bridge.py)使用 macOS 的 `sandbox-exec` 及独立临时目录。模型只接收本轮受权数据和岗位提示。外层适配器持有服务令牌并转发受权调用。Pi 禁用工具、MCP、扩展、技能自动加载、上下文文件和会话保存。沙箱允许 Pi 安装文件、模型认证及所需系统库读取，写入限定于本轮临时目录和必要的锁文件。Pi 仍需访问模型网络。缺少本机沙箱或 Pi 时直接失败，此适配器未验证 Linux 和 Windows。
- [工具桥](../../../crates/host/src/cluster/bridge.rs)只执行部署预先声明的动作。模型只提交定义中的参数，不能提交地址、文件路径或资源变化模板。写动作要求独立审批，工具回执与 R3 原子组同时提交。业务写入身份绑定逻辑轮次、工具名与参数，换进程、换命令号或重新领取后复用已核对的工具结果。定义的写法见[能力绑定](../../runtime/capabilities.md#工具)。
- `service.agent.checkpoint` 接收当轮消息和可恢复 JSON 上下文。服务端记录实际身份、模型、轮号、摘要和时间。每轮限一次检查点，消息最多 4096 字节，上下文最多 16384 字节。持久化的是对外的任务消息、模型输出及决策事实。不得上传原始授权、凭据或私有工作目录。
- `service.agent.yield` 核对轮号和检查点摘要，收回当前授权及未使用的审批。下一实例凭新授权继续同一逻辑轮次。默认上限 8 轮，最多 32 轮。宿主意外退出后，在授权过期前禁止抢占。缺少可靠检查点时重新领取返回 `needs_reconciliation`。管理员核实执行结果后可用 `service.agent.reconcile` 和证据执行 `resume_checkpoint` 或 `close_without_retry`。禁止自动重发可能计费的模型调用。
- `service.agent.deliver` 依据冻结的规范记录交付、引用及决定。交付通过和业务请求完成是两个事件。审批中的子调用必须完成并采纳后才可结束父请求。

## 初验

[G 用例](../../../tests/entrypoints/runtime_agent.py)在同一次请求中使用合成登记材料、真实 Pi 与 GLM-5.3-Flash、独立审批、工具原子写入和同包私有复核服务。第一次模型调用后保存讨论和上下文，主动收回凭据，另一 Control 与空目录中的第二个 Pi 进程接续。两轮判定均为登记。交付只接纳一次，子服务问题经复核人确认后采纳，最终业务结果为登记。另一个不符合规范的交付被拒并留下 `spec_mismatch`。已验证带检查点过期后管理员核对恢复至第二轮，缺少检查点则禁止恢复。

| 验收项 | 证据 |
| --- | --- |
| 两轮、嵌套与交付 | 请求 `67f83937-0c9c-4957-b84b-8ebcd6d8ea39`，交付引用 `a88c8718fe068f8bf636b250d1ee01b9af27a1fbfbcfe3b581b78235051d3a4c` |
| 工具与撤销 | 第二项预期修订错误时整组无变化，重新审批后从 2/0 变为 1/1。另一请求写入并取消，独立补偿后两项均为 1、修订均为 4 |
| [N 用例](../../../tests/entrypoints/runtime_nested.py) | 请求 `ad0930f5-4a10-44d6-ba52-e42e4b862fab`，覆盖换实例、过期修订、转交、重放、父子取消及越权拒绝 |
| 软件开发包 | 从源码重建，`software_intake.py` 验证两份材料、已发布版本、嵌套委托拒绝和接单启动后取消 |
| 领域接入包 | 从源码重建，`domain_onboarding.py` 验证独立证据、需求主题和业务启用。首轮隔离环境未传递 Docker 套接字，指定当前 Docker Desktop 的 Unix 套接字后通过 |
| 驱动模式 | 显式运行 `builtin_packages_run_in_every_driver_mode`，选择软件开发 Feature v29 及领域接入主流程 v21。两条流程各验证 manual、rust、agent、agent_auto，共 8 格通过。此项以脚本驱动验证调度和门禁，覆盖启动及首轮派发 |

复跑时使用本工作树的 Host、SDK 和独立数据目录。在构建好两个 ZIP 后运行 `tests/entrypoints/package_driver_modes.py`，按上述两条流程分别传入 `--case`。G 使用实际模型额度。机器拓扑由本机独立进程和目录模拟。

```sh
export DEVDESK_SDK="$PWD/sdk/domain"
python3 -B tests/entrypoints/domain_runtime.py --topology machines --suite G --out target/r4-agent/G2
python3 -B tests/entrypoints/domain_runtime.py --topology machines --suite N,P --out target/r4-agent/NP
```

本轮临时证据保留在 `target/r4-agent/` 下的 `G2/agent.json`、`NP/N/nested.json`、`NP/P/parity.json`、`software-development.log`、`onboarding2.log` 与两份 `driver-modes.json`。未执行全量测试，未要求将内置研发包整体部署到生产池。
