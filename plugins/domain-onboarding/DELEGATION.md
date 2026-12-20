# 交给软件团队实现

固定报表的既有能力分三处核对。计划描述原表校验、日期、聚合、计算、单元格映射。受管 SDK 会生成网页选业务日、双表提交、错误显示、修订与取件，按项目、业务日和修订号核对重复提交。Host 负责项目授权、材料引用、整批成功后发布、试装校验和交接记录。已提供的网页能力不必在计算计划中重复表达，但必须在实际制表中复核。区分预计的日常数据量与要求强制拒绝的阈值。业务日由人选定，自动推算班次或特殊跨日边界需要单独确认。

H1 通过后，先查证当前工具和模型能否满足已确认的业务要求。可以直接生成时使用 `direct`。若有缺口，定位缺失的操作、边界条件和验收证据。以 `destination` 指定的软件项目为接收方。项目必须已发布 `sdk.domain-package.v1`，允许本项目委托，绑定 `software-development.feature:1` 与 `software-development.workflow-feature-development:20`，设置 `origin_field` 为 `origin`、`result_ports` 为 `["result"]`。该项目应已有工作仓库、可用的独立测试和冻结镜像的项目回归配置。缺项目、入口、材料、构建位置或验收条件时用 `needs_input` 补齐，不得猜测。

发出委托前，逐格核对示例、需求正文、验收条件与当前 H1 的公开试算结果。替换旧版本的数值、单位和精度。发现不一致时先按签署的规则复算，无法消解时请分析师澄清。接单的软件项目 ID 仅用于定位开发工作，不能写成业务试点项目 ID，报表中的业务项目值取自原表。

调用 `workflow.delegation.offer`。下面只展示输入结构，使用真实项目 ID、同一业务事项内稳定的请求键、H1 方案版本和原样的公开材料引用替换示例。将 H1 的 `requirements.materials` 中允许公开的每项原样复制到 `data.materials`，保留 `project_id`、`material_id`、`revision`、`sha256`、`name`、`size`、`media_type`、`purpose`。查阅材料用的简写引用不能代替委托材料。若无材料，保留空数组。`data.model_ref` 限 512 个字符，只写 H1 确认的模型版本标识和摘要值，将实现细节写入需求正文。必须填写非空字符串 `data.acceptance` 列明可执行的验收条件，即使示例或范围已经描述了预期结果也需要单列。有接单后、提交某项交付前必须完成的补问或查验时，将责任岗位、原始前置条件和完成时点明确写入 `data.initial_requirement`，并在 `data.acceptance` 要求提供查验记录。发件前校验失败且未取得委托编号时按诊断修正原请求后重试。已发出时先核对原票据与接收状态，禁止重复开工。委托来源与摘要由 Host 签发，不传 `origin`。不得转交留验答案、密钥或本机路径。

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
    "deliverables": "提交含 domain.json 和预构建网页资源的完整 SDK 工程。有第三方构建依赖时提交对应锁文件，无第三方依赖时注明即可。正式合入后由 Host 从合并提交构建 ZIP 并回报。",
    "implementation_context": {
      "package_path": ".",
      "instructions": "按项目绑定的仓库、分支及 SDK 契约实施。修改已有扩展时保留无关实现。每项开发任务需有待实现的行为、可独立验证的失败基线及可合入的改动。已有能力的联合核对随对应实现或交付验收完成。"
    }
  }
}
```

明确交付顺序。受托团队在合入前验证代码、独立测试、源版本和合并候选。没有第三方依赖时，保留仓库中的依赖说明即可。Host 在合入后记录实际构建配方、SDK 版本和 `catalog.json` 的 SHA-256。接入团队收到受管 ZIP 后才进行试装、留验和业务验收。这些后续回执不能作为受托开发或合入前的必交材料。

委托时把实际执行环境写入约束。例如，报表项目的开发容器只有 Node，不能运行目标 Host 的制表工作流时，开发阶段验证处理器及调用契约，正式工作簿的生成和回读由接入团队在试装时核对。每项验收仍须明确责任人、输入和期望结果。

`package_path` 是仓库内的领域包源码目录。根目录用 `.`。保留返回的 `delegation_id`。用 `query.workflow_delegation` 直接传该编号查看问题、当前状态和报告。无参数时读取本次工作仍在等待的编号。保存发件凭证后结束本轮，禁止在 Agent 会话中轮询。主管与平台等待真实回报，记录被阻塞的原因或向业务分析师转交问题。业务答复绑定原问题 ID，工程项目仍需自行完成技术审批。实现交付使用 `route=delegated`、真实的 `delegation_id` 及非空 `evidence`。核对合入提交、源和候选回归、测试配方、制品摘要和来源清单。只收到 PR 或旧回报时不可转入验收。

若已签收的上版有缺陷，在同一事项、项目、入口和 `request_key` 下提新委托，`revision` 和 `data.request_revision` 同时加一。沿用已确认的需求和公开材料，在 `data.repair_of` 填入原 `delegation_id`、原 `report_digest` 和可复现的 `defect`。只公开修复所需的差异。重新构建并验证，旧版制品不能替代新修订。

已签业务需求的委托追问须区分事实补充和口径修改。补充原件或澄清已确认事实选 `supplement`。分组、单位、算法或范围变更选 `change_requirements`，由平台在原项目留存变更并停止原委托，不把新口径交给旧任务执行。主管查询原票据，待状态为 `cancelled`，由分析师复访、重新独立复核并取得新版 H1。使用同一接收方、入口、请求键，递增两个修订字段并提交新版模型与公开材料。不要给业务变更填写 `repair_of`。迟到的旧版回报只作历史核对，不能试装。

存在 `compute.settlement` 时，按 H1 冻结的左右汇总、步长、方向、精度及口径委托开发。保留整份计划、公开依据和版本，不得退化为直接生成、改提示或按示例硬编码。由软件项目独立实现和验证两侧结算，分别覆盖整数、非整倍数与跨行合计，核对最终工效。委托方只转交所需公开材料。缺既有依据时向原事项请求补件，改动算法的答复须停用旧委托，重新签署后才能按新修订继续。

## 服务工作流的 V2 委托

`domain-onboarding.onboarding:2` 及 `:3` 应用本节。`:3` 默认采用 Standard 9。修复时填写 `data.defect`，平台根据原签收回执核对并生成 `data.repair_of`。H2 对原签条款的实现退回通过 `answer.retest` 提交反例。正式研发目标选择 Standard 21 后，审批计划前还要核对基线回归、所需文件、创建者和依赖关系。工程步骤在有效 H1 和独立授权后，使用原工具 `workflow.delegation.offer`，入口为 `sdk.domain-package.v2`。以 `blueprint.domain` 为稳定请求键，`revision` 和 `data.request_revision` 从 1 同步递增。对同一修订只能有一张票，由接入服务绑定该票，受托方只能通过原票接单。

沿用既有公开需求字段。新增 `data.service` 选择 `software-development.package-delivery`、`software-development.package-change` 或 `software-development.package-repair`。目录取 `extension.package_path`，新建包在仓库根目录时写 `.`。提交 `materials: []`，仅转交获准的合成样例和说明。不得传来源、仓库凭据、目标分支、原件、隐藏验收答案。Host 按实际签署取回 `contract`，开发任务没有签署、合入、上线权限。收到受管候选，主管须先按原票核实测试、合入和回报摘要，再调用 `workflow.delegation.adopt`。不得为轮询、补问或重启另开研发项目或 Feature。

## 复用早先已完整交付的成果

同一事项的前一个根因自身缺陷失败，而受托侧早已合入、构建并回报完成时，不要重新委托研发。先用 `query.workflow_delegation`（不带参数）查看结果里的 `reusable`：平台只列出已通过无外部依赖判定的旧委托（同目标项目、入口、请求键，回报完成，原发件根已终止，且本根已签的契约与旧委托所依据的一致），每项含 `delegation_id`、`report_digest`、`revision`、合入提交和制品摘要（操作员可用 `query.workflow_delegation` 的 `view:"reusable"` 加 `root` 取同一份列表）。有候选时仍调用 `workflow.delegation.offer`，入口、请求键、`revision` 取候选的值，`data` 只写 `materials: []` 与 `reuse_of`：

```json
{"destination":"目标项目 ID","entry":"sdk.domain-package.v2","request_key":"同候选",
 "revision":2,"data":{"materials":[],"reuse_of":{"delegation_id":"候选编号","report_digest":"候选回报摘要"}}}
```

平台不会向软件团队再发件，而是在本根建一张已回报的委托，请求和回报沿用旧票；随后由 `verify_delivery` 按原流程核对并 `workflow.delegation.adopt`。平台会逐项核验：回报摘要、旧票状态、同一业务、未被后继修订取代、已签契约一致、原根已终止且未被另一存活根占用、受管归档重算摘要、合入提交仍在目标项目远端主干上。任一项不符会以 `reuse_refused` 拒绝并说明原因，此时按原路径正常委托，不要改写旧票。复用不授予也不转移 H1、H2、H3 或研发授权，本根自己的签署照旧必需。
