# 交给软件团队实现

岗位执行时读的是技能 `domain-onboarding.skill.engineer` 的当前修订。本文给维护者说明委托怎样往返，不参与执行，也不随包发布。两侧怎样验收见[委托验收标准](../../docs/design/service-package-acceptance.md)。

## 什么时候委托

H1 通过后按已签的 `delivery_route` 走。`direct` 直接装配，不需要委托。`delegated` 由工程岗向软件研发项目发起委托。通用平台能力有缺口时另提平台需求，不让领域包自己补一个。

接纳 H1 时一并授权内部研发团队在默认范围内开发。研发项目不是内部团队，或目标与已签内容不同时，平台另发授权事项。

## 领域服务的委托（`sdk.domain-package.v2`）

| 字段 | 怎样取值 |
|---|---|
| `request_key` | 已签蓝图的 `blueprint.domain`，同一事项内不变 |
| `revision`、`data.request_revision` | 从 1 开始，两者相同，每次修订同时加 1 |
| `data.service` | 新建或增设用 `package-delivery`，修改用 `package-change`，原签署范围内修复用 `package-repair`（都加前缀 `software-development.`） |
| `data.materials` | 空数组。只交公开说明和合成样例 |
| `data.defect` | 只在修复时填写。平台按原签收回执核对并生成 `data.repair_of` |
| `data.previous_attempt` | 只在上一版停止后重发时填写：停止原因和修复提示 |

- 已签契约、验收标准、判据附录和平台能力清单由 Host 附上。来源、仓库凭据、目标分支和自写的契约都不传。
- 不转交业务原件、留验内容、内部身份或整份 `verification`。
- 发出后本步骤结束，不在会话里轮询。平台在状态变化时唤醒主管。主管核对合入提交、回归回执、受管制品与摘要后签收，再由独立评审核对票据和验收回执。
- 交付规则由 Host 在研发侧判定一次并出具回执，接入侧采信回执，只补验没有覆盖的部分。

### 修复、补问与变更

- **已签范围内的缺陷**：同一 `request_key` 递增修订，发 `package-repair`。`data.defect` 写可复现的差异和复测要求。因留验未达标修复时，引用判据附录的编号，不写留验内容。要求里有合入以后才能取得的证据时，写明“合入后由谁取证”，不写“由平台阶段核验”。平台随委托附上 `facts.evidence_after_merge`，列出这类证据、取证的人和合入前的代替办法，研发不把它们当作合入条件。
- **事实补问**：研发沿原委托提问，答复绑定原问题，不另开项目。
- **改变已签口径**：停止原委托，重新设计、复核并签 H1，再用同一键发下一修订，不填 `repair_of`。迟到的旧回报只作历史核对。

## 通用委托入口（`sdk.domain-package.v1`）

早期流程使用这个入口，旧工作仍可继续。接收项目先发布入口、允许本项目委托，并设置 `origin_field` 为 `origin`、`result_ports` 为 `["result"]`。输入结构如下，各文本字段都必填，来源与摘要由 Host 签发，不传 `origin`：

```json
{
  "destination": "接收软件项目的实际 ID",
  "entry": "sdk.domain-package.v1",
  "request_key": "<稳定的请求标识>",
  "revision": 1,
  "data": {
    "title": "<领域能力名称>",
    "request_revision": 1,
    "initial_requirement": "按 H1 确认的规则实现已定位的能力缺口，交付可独立构建的领域包。",
    "objectives": "<本次要交付的业务结果>",
    "scope": "只实现本次签署的服务，不接入外部收发。",
    "constraints": "保持 H1 的模型身份、操作契约、输入和输出格式。",
    "decisions": "列出经确认的规则、例外和错误处理决定。",
    "model_ref": "H1 确认的领域模型版本与摘要",
    "materials": [],
    "examples": "逐项说明公开样例的用途、可公开的预期结果和反例。",
    "acceptance": "按已签方案验证结果，覆盖异常和重复输入，运行真实独立测试及源和候选回归。",
    "deliverables": "提交含 domain.json 的完整 SDK 工程。正式合入后由 Host 从合并提交构建 ZIP 并回报。",
    "implementation_context": {
      "package_path": ".",
      "instructions": "按项目绑定的仓库、分支及 SDK 契约实施。修改已有扩展时保留无关实现。每项开发任务需有待实现的行为、可独立验证的失败基线及可合入的改动。已有能力的联合核对随对应实现或交付验收完成。"
    }
  }
}
```

`package_path` 是仓库内的领域包源码目录，根目录写 `.`。需要转交公开材料时，`data.materials` 原样复制完整引用。

## 回报附带的逐条证据

Host 在回报时从受托项目的正式回执生成 `report.package.evidence`，绑定本次合入的源版本。委托方用自己发出的 `delegation_id` 调用 `query.workflow_delegation` 读取，不需要、也没有权限读取研发项目的其他内容。

- `reviews`：给出结论的独立评审，含执行编号、产物编号、版本和内容摘要。
- `clauses`：逐条列出判据编号、`verdict`、评审依据和对应的用例。`signed` 为 `true` 的是委托方签署的条款，编号取自 `review_ids`。评审没有覆盖的签署条款照实列为 `not_reviewed`。必测类别（`T<编号>`）另带 `required_case`，写明用例须证明的要求。签署的验收条款（`B<编号>`）另带 `statement`，是条款原文。
- 用例的名称和结果取自 `report.package.candidate_regression.tests`。它来自平台执行的回归回执，带 `operation_id`、`report_sha256`、源码树和计数。运行器没有逐条列出名称时，`tests` 为 null。

研发给用例命名时以编号开头（例如 `T1 缺少必填项`），平台据此把条款与用例对应起来。评审依据里逐字引用的用例名也会对应。

## 复用早先已完整交付的成果

当同一事项的前一次根流程因自身缺陷失败，但受托研发侧此前已经合入代码、构建完成并回报交付时，**不要重新向研发团队发新委托**，应复用已有成果：

1. **查询可复用候选**：先调用 `query.workflow_delegation`（不传参数），查看返回的 `reusable` 列表（操作员可用 `view: "reusable"` 加 `root` 读取同一列表）。平台只列出满足基本条件的旧委托：同一目标项目、入口与请求键，已回报完成，原发件根流程已终止，且本根已签契约与旧委托依据一致。每条候选包含 `delegation_id`、`report_digest`、`revision`、合入提交与制品摘要。
2. **提交复用请求**：存在合适候选时，仍调用 `workflow.delegation.offer`，入口、请求键、`revision` 沿用候选值，`data` 仅填 `materials: []` 与 `reuse_of`：

```json
{"destination":"目标项目 ID","entry":"sdk.domain-package.v2","request_key":"同候选",
 "revision":2,"data":{"materials":[],"reuse_of":{"delegation_id":"候选编号","report_digest":"候选回报摘要"}}}
```

3. **平台核验与续接**：平台不会再次向研发团队派单，而是在本根直接建立一条沿用旧票的已回报委托，随后由 `verify_delivery` 按原流程核对并执行 `workflow.delegation.adopt`。建立前平台会逐项核验：
   - 回报摘要、旧票状态、归属同一业务且未被后续修订取代；
   - 本根已签契约与旧委托依据一致；
   - 原发件根已终止且未被其他存活根占用；
   - 受管归档重算摘要一致，且合入提交仍位于目标项目远端主干上。
4. **拒绝处理与签署边界**：任一项核验不符时，平台以 `reuse_refused` 拒绝并给出原因，此时改走常规研发委托，不要改写旧票。复用仅免除重复开发，**不授予也不转移 H1、H2、H3 或研发授权**，本根仍须完成自身全部签署。
