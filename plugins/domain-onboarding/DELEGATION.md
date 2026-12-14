# 交给软件团队实现

固定报表的既有能力分三处核对。计划描述原表校验、日期、聚合、计算、单元格映射。受管 SDK 会生成网页选业务日、双表提交、错误显示、修订与取件，按项目、业务日和修订号核对重复提交。Host 负责项目授权、材料引用、整批成功后发布、试装校验和交接记录。已提供的网页能力不必在计算计划中重复表达，但必须在实际制表中复核。区分预计的日常数据量与要求强制拒绝的阈值。业务日由人选定，自动推算班次或特殊跨日边界需要单独确认。

H1 通过后，先查证当前工具和模型能否满足已确认的业务要求。可以直接生成时使用 `direct`。若有缺口，定位缺失的操作、边界条件和验收证据。以 `destination` 指定的软件项目为接收方。项目必须已发布 `sdk.domain-package.v1`，允许本项目委托，绑定 `software-development.feature:1` 与 `software-development.workflow-feature-development:20`，设置 `origin_field` 为 `origin`、`result_ports` 为 `["result"]`。该项目应已有工作仓库、可用的独立测试和冻结镜像的项目回归配置。缺项目、入口、材料、构建位置或验收条件时用 `needs_input` 补齐，不得猜测。

调用 `workflow.delegation.offer`。下面只展示输入结构，使用真实项目 ID、同一业务事项内稳定的请求键、H1 方案版本和原样的公开材料引用替换示例。若无材料，保留空数组。必须填写非空字符串 `data.acceptance` 列明可执行的验收条件，即使示例或范围已经描述了预期结果也需要单列。发件前校验失败且未取得委托编号时按诊断修正原请求后重试。已发出时先核对原票据与接收状态，禁止重复开工。委托来源与摘要由 Host 签发，不传 `origin`。不得转交留验答案、密钥或本机路径。

```json
{
  "destination": "接收软件项目的实际 ID",
  "entry": "sdk.domain-package.v1",
  "request_key": "daily-report-tool",
  "revision": 1,
  "data": {
    "title": "施工日报工具扩展",
    "request_revision": 1,
    "initial_requirement": "按 H1 确认的规则与模板实现已定位的能力缺口，交付可独立构建的领域包。",
    "objectives": "同一项目、日期、工区的两份原始记录生成一份日报。",
    "scope": "先交付网页上传和下载，不接入外部收发。",
    "constraints": "保持 H1 的模型身份、操作契约、输入和输出格式。",
    "decisions": "列出经确认的分组键、排除项、日期、单位、舍入和错误处理决定。",
    "model_ref": "H1 确认的领域模型版本与摘要",
    "materials": [],
    "examples": "逐项说明公开材料的用途、工作表、单元格、可公开的预期结果和反例。",
    "acceptance": "按已签方案验证结果，覆盖异常和重复输入，运行真实独立测试及源和候选回归。",
    "deliverables": "在指定目录提交含 domain.json 的完整 SDK 工程和构建依赖锁，预构建网页资源。合入后由 Host 从合并提交构建 ZIP 并回报。",
    "implementation_context": {
      "package_path": ".",
      "instructions": "按项目绑定的仓库、分支及 SDK 契约实施。修改已有扩展时保留无关实现。"
    }
  }
}
```

`package_path` 是仓库内的领域包源码目录。根目录用 `.`。保留返回的 `delegation_id`。用 `query.workflow_delegation` 直接传该编号查看问题、当前状态和报告。无参数时读取本次工作仍在等待的编号。保存发件凭证后结束本轮，禁止在 Agent 会话中轮询。主管与平台等待真实回报，记录被阻塞的原因或向业务分析师转交问题。业务答复绑定原问题 ID，工程项目仍需自行完成技术审批。实现交付使用 `route=delegated`、真实的 `delegation_id` 及非空 `evidence`。核对合入提交、源和候选回归、测试配方、制品摘要和来源清单。只收到 PR 或旧回报时不可转入验收。

若已签收的上版有缺陷，在同一事项、项目、入口和 `request_key` 下提新委托，`revision` 和 `data.request_revision` 同时加一。沿用已确认的需求和公开材料，在 `data.repair_of` 填入原 `delegation_id`、原 `report_digest` 和可复现的 `defect`。只公开修复所需的差异。重新构建并验证，旧版制品不能替代新修订。

已签业务需求的委托追问须区分事实补充和口径修改。补充原件或澄清已确认事实选 `supplement`。分组、单位、算法或范围变更选 `change_requirements`，由平台在原项目留存变更并停止原委托，不把新口径交给旧任务执行。主管查询原票据，待状态为 `cancelled`，由分析师复访、重新独立复核并取得新版 H1。使用同一接收方、入口、请求键，递增两个修订字段并提交新版模型与公开材料。不要给业务变更填写 `repair_of`。迟到的旧版回报只作历史核对，不能试装。
