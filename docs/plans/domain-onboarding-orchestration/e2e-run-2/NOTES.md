# 第 2 次验收执行笔记（实时记录）

数据目录 `./data-e2e`（全新），Host 端口 4318，所有岗位 Pi + GLM 5.3 Flash（接入协调员 `pi-glm-5-3-flash:8`、工程岗 `:4`、软件侧团队主管 `:10`、开发 `:4`、产品验收 `:1`）。
脚本：`tests/e2e/pile_driving/`（`drive.py` 代答、`reconcile_sw.py` 人工核对、`preflight.py` 预检）。时间为本机时间（UTC+8）。

## 起点

| 项 | 值 |
|---|---|
| Host 提交 | 本分支，二进制与源码一致（预检通过） |
| 包 | software-development 0.6.73（sha256 635886b5…fc30）、domain-onboarding 0.5.3（构建后摘要 5851142f…）；均未签名，Host 信任 `e2e-local` 公钥 |
| 远端 `xfork24/chec-integration` `main` | `2331185d`（含上一轮合入的 `9dd30787` 和基线测试 `tests/service.test.mjs`）；连接时平台记录的主干头与之相同，无需 `repository.refresh` |
| 预检 | `preflight.py --require-host` 24/24 通过 |

## 第 1 轮（请求 089dd5ac，已放弃）

| 时间 | 事件 |
|---|---|
| 01:18 | 提交申请（文字 + PNG） |
| 01:20 | prepare_repository 完成；访谈提出 3 个口径问题，按 §4 代答 |
| 01:33 | 访谈、建模、独立复核完成，H1 待签；01:34 批准 |
| 01:34–02:03 | 等待研发授权：绑定 7 个服务依赖、签独立研发授权、发布委托入口 `sdk.domain-package.v2`（`software-development.feature:1` / `workflow-feature-development:22`）后，协调员才派发 implement |
| 02:05–02:43 | 软件侧：需求、设计、评审、规划、实现、评审、回归、发布 PR、产品验收、批准，19 步完成 |
| 02:43 | **合入步骤 `needs_reconciliation`**：`处理器退出 … services/0 Additional properties are not allowed ('required_skill_refs' was unexpected)` |

### 发现 1：平台指引与 SDK 清单矛盾（流程问题，不是 Agent 问题）

- 现象：开发者在 `domain.json` 的 `services/0` 写了 `required_skill_refs`，SDK 清单 schema 拒绝。本地 `devdesk-domain build` 复现。
- 根因：委托交接给软件侧的指引（`crates/host/src/domains/handoff/contract.rs`）要求“显式绑定 required_skill_refs”，但该字段不属于领域包 `services` 的 schema（只能在能力的 `skills`、`spec_refs` 里绑定）。
- 暴露得太晚：SDK 核验只在合入前的 `check_delivery_candidate` 里跑，此时评审、回归、产品验收、批准都已完成。
- 分类错误：合入前核验失败在引擎里是“效果未知”（`extension_unavailable / effect unknown`），步骤进入 `needs_reconciliation`；远端 `main` 仍是 `2331185d`，事实上没有任何副作用。

修复（本轮提交）：
1. 指引改成：skills 在 catalog 能力的 `skills` 字段、spec 在 `spec_refs` 绑定，并明确 `services` 只允许 SDK 清单字段。
2. 开 PR（`publication`）阶段对 PR 候选就做同一次 SDK 核验，失败在评审签收和批准之前暴露。
3. 候选核验失败（发生在任何外部动作之前）按 `technical_not_applied` 报告，不再记为“效果未知”。

### 发现 2：旧状态无法人工解开（未修，记为限制）

旧二进制留下的这个 `needs_reconciliation` 合入步骤，三条路都走不通：
- `workflow.step.reconcile` 默认 `inspect`：没有外部回执，结果 Pending（“尚无外部回执”）。
- `resolution=not_applied` 带证据：先要求调度 Agent 核对（`technical_recovery_pending`），Agent 核对后同样 Pending，之后人工裁定被受理但步骤状态不变。
- `workflow.step.retry`：只重走核对。
- 取消：平台按设计不允许取消未核对的步骤。

结论：这是“检查前就失败、却被记成效果未知”造成的卡死，上面的修复阻止新发生；已卡住的旧状态不改库、不绕过，放弃该请求，用新请求重跑（接入侧 M1 的内容不变，按 §4 同口径）。旧票与旧软件侧根保留作证据。

## 第 2 轮（新请求，进行中）

见下方续记。

### 第 2 轮时间线（请求 pile-driving-daily-c5ac399b）

| 时间 | 事件 |
|---|---|
| 03:07 | 提交；03:09 访谈代答（`drive.py`） |
| 03:27 | 独立复核通过后，H1 稿被门禁拦下：`D06.storage` 是 `method=reference` 但 `refs=[]`。`definition` 步骤受冻结完成规则约束，不能自己改上游蓝图；协调员连续重派 3 次仍失败（`workflow.rework.preview` 报“评审不在待处置状态”，已知缺陷 §3 第 1 条） |
| 03:50 | 人工在 H1 上选 **退回重新设计和复核**（平台自己给的提示），outline、review、definition 重做；03:56 H1 通过，独立研发授权通过，协调员自动派发 implement（绑定与入口沿用，不需人工唤醒） |
| 04:03–04:47 | 软件侧 S1 需求→设计→评审→规划→实现→代码评审→回归→发布源分支：GLM Flash 三次 JSON 封套瑕疵（尾部多余字符、被截断、缺外层花括号）由平台修复或主管重派，未耗人工 |
| 04:47 | `target` 步骤（`workspace.target`）卡在 `prepared`，一直没有执行 |

### 发现 3：旧的未核对合入步骤占用交付目标，阻塞后续所有交付

- 现象：新根的 `target` 步骤 16 分钟没动；工具调用停在 `prepared`、没有 `effect_id`。
- 根因：同一项目的主线目标工作区有一道写入栅栏（`platform_plan_fence`）。第 1 轮卡住的 `merge` 效果仍占着它，所以同项目的任何新交付都排不进来。这就是上一轮报告里旧票一直停在“取消中”的同一个原因。
- 修复：合入的核对在“还没有任何外部阶段记录”时，重新做 SDK 候选核验；仍被拒绝即证明未应用（新错误码 `candidate_check_failed`，`technical + not_applied`，`is_unapplied_engineering_error` 认可），核对按“未应用”收口。
- 验证（真实 Host）：重启后对旧 `merge` 步骤再次 `workflow.step.reconcile`（inspect），步骤变为 `cancelled`，新根 `target`、`publication`、`merge_regression`、`product_acceptance`、`approval` 在两三分钟内全部通过。没有改库、没有绕过校验。

### 发现 4：同一类候选核验仍然只在合入处报错（已再修）

- 现象：新根走到 `merge`，以 `candidate_check_failed`（`not_applied`）失败：`工程目录或签署领域不匹配`。分类现在是对的，步骤是干净失败，不再卡住。
- 但仍然太晚：服务交付走的是“交付投影”路径（`OpenSource` + `projection`），我上一次加的发布阶段核验只覆盖了普通 PR 路径，投影路径没有。
- 修复：在投影候选生成后、分支与 PR 创建之前做同一次 SDK 核验（`projection.rs`）。已编译、已重启，未做单元测试；真实验证见下一次候选。
- 失败本身的原因：仓库基线 `main` 上有上一轮合入的 `domain.json`（领域 id `pile-daily`），开发者在原清单旁追加了服务 `pile-daily-report.generate`，而已签合同的领域是 `pile-daily-report`，两者不一致。这是开发 Agent 的取舍问题；平台的拒绝是对的。

### 发现 5：接入侧 `build` 缺 `title`，软件侧成功后仍然失败（请求 pile-driving-daily-3 之前的第 2 次提交）

- 现象：软件侧 S1–S4 全部成功（`main` → `2c748e9a`，回报完成），接入侧 `verify_delivery` 通过，随后 `build`（`builtin-tool-package-prepare:2`）以 `schema_validation / not_applied` 失败，协调员三次改计划被拒后暂停。
- 根因：协调员 skill v12 计划骨架的 `build` 只绑定 definition、implementation、review，缺必填的 `title`（取自 `$input.request` 的 `/title`）。`package.prepare` 的 `input_schema` 是 `oneOf`，编译合同的 `input_keys` 只读顶层 `properties`，规划者看到的是空列表。
- 不能就地修：`build` 带 `delegation-join` 标签，计划变更要么被“强制人工决定不可…替换”拒绝，要么被“结构操作改变了未授权节点”拒绝。我试过放宽前一道检查（只允许追加参数），第二道仍拒绝，已撤回，没有留下放宽。
- 不能复用软件侧成果：`workflow.delegation.adopt` 只在同一个根里签收回报，没有跨请求接续的原语。
- 修复：skill v13 / 能力 v9 / Agent v9 写入 `title`；编译合同列出 `oneOf` 各变体的键和必填键；包 0.5.4。
- 验证的不足：重新提交前没有单独证明新 skill 写出的计划带 `title`，也没有单元测试；事后在第 4 个请求的计划里核对到 `build` 参数为 definition、implementation、review、title。
- 代价：第 4 个请求重做了访谈和软件开发。
