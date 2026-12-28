# 两个独立领域的接入演练

本页用两个公开样本演练两个独立组织/领域如何各自在独立开发 Host 上运行、彼此不共享内部底稿，只交换约定的公开字段（活动号 `campaign`、版本 `version`、时段 `slot`）：[场地预订](../../tests/fixtures/domain-models/venue-booking.json)（甲方，负责锁位预订）和[宣传素材审核](../../tests/fixtures/domain-models/campaign-review.json)（乙方，负责版权与素材审核）。两边各自选择团队、审批岗位、材料和预算。生产集群运行时的跨包调用是另一套机制，见[能力绑定](../runtime/capabilities.md)与[多服务部署](../runtime/deployment.md)。

## 快速检查

```sh
python3 tests/entrypoints/business_pair.py --host target/debug/devdesk-host --out <新目录> --reserve
```

脚本启动两个隔离 Host，分别编译、安装、激活、创建项目和对象，运行生成处理器的正反例，并检查错域写入、错版本和多出的私有字段被拒收。`--reserve` 会并发发起两边的目标并验证重放。结果写入 `pair.json`，包含模型、包、激活和规划预留。

脚本不覆盖真实会话、外部服务读回、业务签收和双机运行。

## 从空白工作台开始

1. 两边分别访谈，确认活动号、版本和时段的含义，登记错误时段、锁位失败和版权范围不足的拒收规则。用 `devdesk-domain compile-model MODEL --out SRC`、`check SRC` 和 `build SRC --out ZIP` 生成并复查领域包。正式发布时按签名流程重建。
2. 甲创建 `booking`，乙创建 `material`。输入都有 `campaign`、正整数 `version`、带时区的 `slot` 和只留在本地的依据 `basis`。甲的 `available` 来自场次可用证明，乙的 `licensed` 来自版权证明，依据缺失时不得置真。
3. 两边的 `check` 流程先由 `gate` 检查前提，再由本地专业角色核对，分别交 `venue-owner` 与 `editor-in-chief` 签署，90 分钟未处理转 `duty-manager`。`publish` 只输出活动号、版本和时段三项公开字段。
4. 甲用集成模板 `venue-booking.reservations` 配置已授权的测试服务，服务地址、凭据和写授权不随包分发：
   - 先用 `GET /reservations` 查询，再单独授权 `POST /reservations/reserve`。
   - 结果不确定时只查原单，须同时匹配三个字段、唯一 `event_id` 和递增 `sequence`。状态为 `confirmed` 才算锁位，两分钟未确认转人工核对。
   - 补偿用单独授权的 `/reservations/release`，状态为 `released` 才算完成。
5. 双方约定只发送三项公开字段和对方可查的交付标识。接收方核对版本、场次和批准稿，拒绝缺字段、错版本、多出私有字段和错域类型。

## 各自规划与联合收据

1. 两边各自以获准的项目负责人建立专业角色会话，用 `agent.channel.configure` 登记同一 `contract`、`deadline` 和消息预算。每端设置自己的 `local_spend`（通信模型费用上限）和 `local_allocation`（每份受托计划的 `agent_steps`、`tool_steps`、`human_decisions`，三项都必须填写，0 表示禁止）。
2. 一方 Agent 发送 `delegate`，对方明确 `accept`。双方分别确认本地分析师规则。
3. 各端准备本地 JSON 文件，不写凭据：

   | 字段 | 内容 |
   |---|---|
   | `project_id`、`domain_id`、`epoch`、`package_digest`、`expected_revision` | 本地项目与包 |
   | `command_id`、`user_request` | 唯一命令编号和用户请求 |
   | `rules` | 本地确认的规则，含 `session_id` 与 `digest` |
   | `session_id`、`binding`、`delegation_id`、`digest` | 本机专业会话、通道、委托和对应原件摘要 |

4. 分别运行 `devdesk-domain joint-start local.json --url HOST`，只向本机发起目标。丢失回执时用相同命令复查，不要换编号重发。激活代次、规则、接单或本地额度不符时，只处理失败的一方。返回的 `execution_id` 登记为本地的 `root`。
5. 专业角色按原委托交付 `result`，委托人在通道上用 `result_review` 绑定具体版本和摘要签收。
6. 双方分别运行 `devdesk-domain joint-report local.json --url HOST > site.json`。同意共享脱敏对账数据后，复核方运行 `devdesk-domain joint-compare left.json right.json`。该命令不写任何 Host，核对两边的委托、接单、结果摘要、收妥时间和签收。

对账只累计双方实际观测的模型费用，同币别相加，缺计价时 `model_complete` 为 `false`。外部服务、工具账单和人工成本按原始凭单另核。离线比较只检查一致性，原始凭单的来源仍要在双方环境中核实。
