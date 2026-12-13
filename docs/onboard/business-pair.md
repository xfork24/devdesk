# 两个独立领域的接入演练

公开样本分别是[场地预订](../../tests/fixtures/domain-models/venue-booking.json)和[宣传素材审核](../../tests/fixtures/domain-models/campaign-review.json)。两个项目各自选择团队、审批岗位、材料和预算。业务包仅依赖通用 DSL、纯 Worker 和可选的连接模板。

## 从空白工作台开始

1. 两边分别访谈，确认活动号、版本和时段的含义，登记错误时段、锁位失败和版权范围不足的拒收规则。在独立的工作台中用对应模型试用。通过 `devdesk-domain compile-model MODEL --out SRC`、`check SRC` 和 `build SRC --out ZIP` 复查生成物。正式发布按签名流程重建并复核权限，保留来源摘要。
2. 甲创建 booking，乙创建 material。示例输入均有 `campaign`、正整数 `version`、带时区的 `slot` 和限本地的依据 `basis`。甲的 `available` 来自场次可用证明，乙的 `licensed` 来自版权证明。依据缺失不得置真。两份模型的 `check` 先用 gate 检查前提，再由本地专业角色核对，分别交 venue-owner 与 editor-in-chief 签署，超时转 duty-manager。publish 只产生三项公开字段，签发时保留原版本。
3. 甲在本地接入已授权的测试服务，通过 `venue-booking.reservations` 模板配置服务地址与凭据。先按活动号、版本 GET /reservations，再独立授权 POST /reservations/reserve，提交含三项公开字段的 body。收到不确定结果后仅查原单，须同时匹配三个字段、唯一 event_id 和递增 sequence。confirmed 才可作为锁位依据。两分钟未确认转人工核对。独立授权 /reservations/release 后以 released 核实补偿。服务连接和写授权均不随包分发。
4. 在双方授权通道约定只发送三项公开字段和对方可查的交付标识。接收方核对版号、场次和批准稿。缺字段、错版本、额外私有字段与错域类型拒绝。保留本地审批、外部原件与对方签收的关联。工作台目标入口走 agent_auto，需按项目重新绑定已确认的规则、角色、计价和审批策略。演练不会自动接通外部服务。

## 快速检查

在仓库根目录运行 `python3 tests/entrypoints/business_pair.py --host target/debug/devdesk-host --out <新目录> --reserve`。新起两个隔离 Host，分别编译、安装、激活、创建项目和对象，运行生成 Worker 正反例，检查错域写入前后不变、许可字段和错版拒收。加上 `--reserve` 会并发发起两份目标并验证重放。输出 pair.json 记录模型、包、激活和规划预留。后续核对仍需要真实会话、外部服务读回、独立业务签收与双机运行。
