# 受托开发成果的跨根复用（设计与实现记录）

状态：本分支实现 §3 的跨根复用原语；§6 的同根重排计划只写设计，未实现。动机见 [e2e-run-2/NOTES.md](e2e-run-2/NOTES.md) 发现 5，上位原则见 [joint-execution/PLAN.md](../joint-execution/PLAN.md) 附“P4-6 里程碑续跑设计”（本文实现其中“跨根”一项，即 P4-8 的一部分）。

## 1 问题

软件侧完整交付（合入目标仓库主干、受管 ZIP 构建、回报送达），接入侧 `verify_delivery` 已通过，之后接入根因自身计划缺陷（`build` 缺 `title`）失败。`build` 带 `delegation-join` 标签，计划变更拒绝改它，新请求只能重做访谈、设计和整个研发。`workflow.delegation.adopt` 只能在**发出委托的同一个根**里签收（`validate_adoption` 要求 `ticket.root == 当前根`），没有跨根接续的原语。

## 2 原则（沿用 P4-6，不改）

- 只复用“已签收、可校验”的产物；任何签署（H1/H2/H3、研发授权）都绑定它签的那一版内容，复用不复用签署，也不授予任何业务签署权。
- 校验靠平台已有的数据，不靠 Agent 的话；`source_immutable_update`、预览摘要、包签名守卫在本仓库不恢复，本设计不依赖它们。
- 外部操作先记录意图；业务写携带 `command_id` + 版本；旧修订不可变。

## 3 方案：`workflow.delegation.offer` 的 `data.reuse_of`

不新增工具、RPC 或事件。与既有 `data.repair_of` 同形：新根里持有研发授权的工程步骤（`implement`，`decision-source:current-definition` + `delegation-grant`）照常调用 `workflow.delegation.offer`，请求里用

```json
{"destination":"<原目标项目>","entry":"sdk.domain-package.v2","request_key":"<blueprint.domain>",
 "revision":<原请求修订>,"data":{"materials":[],"reuse_of":{"delegation_id":"<原票>","report_digest":"<原回报摘要>"}}}
```

平台识别 `reuse_of` 后**不向接收方发件**，在同一个事务里为新根建一张**已回报**的票：

| 字段 | 取值 |
|---|---|
| `id` | `ticket_id(源项目, 新根, request_key, revision)`，与普通发件同一公式，新旧票互不冲突 |
| `status` | `reported`（之后仍由新根的 `verify_delivery` 用既有 `workflow.delegation.adopt` 签收，签收动作与人工/主管权限不变） |
| `request`、`report`、`report_digest`、`target_root`、`target_owner` | 原样取自旧票，摘要保持不变，`validate_adoption`、`implementation()`、`require_current` 无需改动 |
| `source_basis` | **新根**当前已签依据（`confirmation_id`、`output_id` 属于新根），下游 `check_ticket_authority` 等守卫照旧生效 |
| `reuse` | `{of, of_root, of_revision, report_digest, original_basis, evidence, verified_at}`，可审计 |

没有接收方票（`in:`）和投递任务（`job:`）；Host 的 `advance` 对带 `reuse` 的票只清理任务，不再镜像状态到接收方。

调用方怎么知道旧票？`query.workflow_delegation` 不带 `delegation_id` 时，Host 在结果里追加 `reusable`：同项目、同请求键、通过**无外部依赖**的判定（见 §4 的 1–8）的候选，含 `delegation_id`、`report_digest`、修订、合入提交、制品摘要。Agent 看不到其他根的工单正文，只看到这份摘要。操作员用 `query.workflow_delegation` 的 `view:"reusable"` 加 `root`（新根）取同一份列表；该根尚无已签定义时返回 `reuse_refused` 并说明原因，而不是空列表。接续后 `verify_delivery` 的 `query.workflow_delegation(delegation_id)` 投影含 `report`、`report_digest`、`source_basis`（新根的）和 `reuse`（来源票、验证时间、外部证据），`build` 的 `implementation()` 条件在被采纳的票上全部成立（受管 ZIP 取自回报的归档引用）。

### 3.1 “操作员或授权主管执行”

- 授权主管（本根的工程步骤）：只有持 `delegation-grant` 标签、且 `lifecycle::offer` 通过（H1 已签、研发授权存在且摘要吻合、目标项目与入口与已签定义一致）的步骤能发起，门槛与普通发件完全相同。
- 操作员：既有 `workflow.delegation.review` 路径不变；复用后票处于 `reported`，操作员同样可用 `review` 签收。复用本身不是一个额外的人工签署，也不授予 H1/H2/H3。

## 4 平台侧校验（任一不符即拒绝，错误码 `reuse_refused`，附明确原因）

纯函数 `reuse::check_reusable`（core，无 I/O）按顺序判定：

1. 引用形状：`delegation_id`、`report_digest` 为 64 位十六进制；旧票存在且 `report_digest == hash(report)`、等于调用方给出的摘要；
2. 旧票状态为 `reported` 或 `accepted`，`report.status == completed`；不是 `failed/cancelled/rejected/expired/cancelling`；
3. 同源项目：`old.source == 本项目`，`old.root != 新根`；
4. 同一业务：`destination`、`entry`、`request_key`、`revision` 与新请求一致，入口须为受管入口；
5. 未被取代、未被修复：旧根台账 `latest_by_key[request_key].id == 旧票`（有更高修订、修复票即不再是最新）；
6. 签署内容一致（`portable_basis`）：服务入口比对 `contract`（去掉只随仓库推进的 `baseline_commit`、`facts`）、`public_blueprint`、`extension`，旧入口比对 `digest`；**不比对** `confirmation_id`、`output_id`、授权摘要（它们属于各自的根，不能转用）；
7. 单一占用：旧票上没有被**仍存活的**他根占用的 `reuse_claim`；原发件根本身也必须已终止（`Failed/Cancelled/Completed`），暂停或进行中的原根拒绝（先取消原根）——只有一个存活根持有这份成果；占用者已终止则允许改占，旧占用追加到 `reuse_history`；
8. 回报自洽（取自旧回报，不是 Agent 转述）：`package.commit` 为完整提交、`package.archive_sha256 == package.archive.sha256`、`package.request_revision == request.revision`。

Host 再补外部/跨库核验，结果作为 `evidence` 传入同一判定（`evidence_matches_report`）：

9. 制品：读取源项目内受管归档素材，重算 SHA-256，必须等于回报的 `archive_sha256`；素材属于本项目；
10. 合入提交可达：经工程扩展（`PlatformExtension::verify_mainline_commit`）对目标项目远端主干执行只读核对：`git ls-remote` 取主干头，头即该提交，或该提交是本地镜像里头的祖先；镜像没有该头对象时拒绝并提示先 `repository.refresh`；
11. 授权范围：新根的研发授权目的地等于旧请求目的地（`lifecycle::offer` 已强制）。

## 5 Intent-First、幂等与版本

- 命令身份 `offer:{新票}`，指纹为 `hash(请求, 调用实例, 步骤执行)`，与普通发件同一公式。因此 `inspect_offer` / 平台对账对未知结果的核对原样适用：已提交即回放回执，不重复核验、不再访问远端；
- 单事务写入：新票 `out:{新}`、新根索引 `root:{新根}`、旧票 `out:{旧}`（追加 `reuse_claim`）和回执；读集合钉住旧票版本、旧根索引、旧根头、新根头、发起步骤；并发改动 → 版本冲突，在重试内重新读取并重新校验，不复用旧写集；
- 唯一的外部操作是**只读**的远端核对，在事务之前执行，无副作用，因此无需对账；其结果写进票的 `reuse.evidence`；
- 旧票只追加 `reuse_claim` / `reuse_history`，其 `request`、`report`、`report_digest`、`source_basis`、状态一律不变；
- 回放（同命令同指纹）返回同一回执；第二个活根要同一旧票得到“已被占用”。

## 6 同根变体：计划无法修订、上游产物均已签署（设计，未实现）

跨根复用要求新根重新取得与旧根一致的已签定义（§4.6）。若失败只源于接入侧计划缺陷，更直接的做法是**同根重排**：新计划修订保留已完成步骤的执行与产出（`NativePreview.restored_executions`），保留已签收的委托票，只替换尚未成功的步骤。因为仍在同一个根，H1、研发授权、签收的绑定无需转移，P4-6 的原则天然满足。

阻碍在两处，不在台账：

- `workflow_change_preview.rs::preserve_decisions` 要求带 `delegation-join` 的步骤在新计划里**逐字不变**；
- 协调员的计划修订经 `structural_improvement`（`editable_steps` 只含默认权限的普通 Agent 步骤），`build` 是工具步骤，因此被“结构操作改变了未授权节点”拒绝。

建议的放宽，须同时满足才允许（均可用现有数据校验）：

1. 该 `delegation-join` 步骤此前的**全部**票据已是 `accepted`，且与该步骤读取的 `implementation` 输出一致（join 的目的已达成）；
2. 变更只**追加**工具参数，且追加值只能来自 `$input` 或已完成步骤的既有输出；原有绑定（definition、implementation、review）逐项不变；
3. 被改步骤自身状态为 `Failed`、失败为 `Technical + NotApplied`、尚无输出（与现有 `retry` 放宽同一条件）；
4. 变更落在 `preview → quiesce → apply` 内，保留旧执行与拒绝记录，新修订的摘要照常记录。

此变体需要改 `domain` 的结构授权（工具步骤的“只追加参数”授权）与 `core` 的计划预览，范围与风险大于本次，列为后续；未做之前，同类失败走本文 §3 的跨根复用，或在失败根上走既有 `workflow.step.rework`。

## 6.1 测试覆盖

- 内核判定单测（`reuse/tests.rs`，14 项）：每一项拒绝（摘要被改/不符、状态、跨项目/本根/连环复用、业务不同、被取代、契约不一致、原根存活、占用者存活、回报凭证不全、外部证据不符、远端找不到合入提交、`reuse_of` 形状错误）；
- 真实台账集成（`delegation/reuse_tests.rs`，9 项）：接续+运营者签收+`advance` 清理任务、同命令重放无二次效果且不再核验、拒绝后台账逐字不变、回报落库后被改被摘要拒绝、同根换载荷再采纳被拒、存活占用者阻止他根、占用者终止后改占并留 `reuse_history`、接收方无收件记录被 Host 证据拒绝、`view:"reusable"` 路由；
- 真实 git 只读核对（`tests/published_head.rs`）：identical / ancestor / diverged / unknown_head。

## 7 局限（如实记录）

- §4.6 要求新根的**已签**契约与旧根相同。新请求会重新访谈、重新设计，Agent 重写的定义通常不会逐字相同，所以单靠本原语，新根要拿到一致的签署内容仍依赖人把原已签定义带入新请求；“把上游已签定义随请求带入新根”（P4-8 的另一半）未做。这也是 §6 同根重排更有价值的原因。
- 远端核对依赖本机镜像与 GitHub 可达；未做真实 Host 与真实远端的验证。
- 本设计不新增工具、RPC、事件；`rpc_contracts.json` 只更新既有方法的实现位置。
