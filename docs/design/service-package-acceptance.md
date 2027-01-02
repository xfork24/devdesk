# 软件开发委托的验收标准

领域接入（委托方）通过委托契约把开发交给软件开发（实施方）。两侧只通过委托契约交互，也只按委托契约里的**验收标准**验收：

1. 同一个委托，两侧用同一份验收标准，它是委托契约的一部分。实施方完全按契约交付，委托方就必须接受；不存在“按契约做完却验收不了”的情况。
2. 委托方需求变化或发现问题时，可以反复向实施方发修改委托，每次委托带自己的验收标准。
3. 两个领域包互相隔离：实施方只读委托契约，不解析委托方的内部定义；写出委托契约的代码只在委托方一侧。

## 规则登记表

规则只登记一次，登记在 [`schemas/service-acceptance-rules.json`](../../schemas/service-acceptance-rules.json)。本文的规则表由它生成，两者不一致时测试失败。Host 的检查按编号引用规则，拒绝信息以 `[编号]` 开头，例如 `[S4] 服务标识……`。

岗位技能也从登记表取文字。[skill-blocks.py](../../scripts/release/skill-blocks.py) 按 `owner` 写明的步骤和默认流程找到岗位，把该岗位要负责的规则写进它的技能，附一行自检。由工具、试点人员或平台办理的步骤，规则写进接入主管的技能。改了登记表运行 `--write` 重新生成，`check-defaults.sh` 用 `--check` 的同一逻辑核对：区块过期，或有规则没有出现在负责岗位的技能和自检里，检查失败。多个技能共用的文字放在 `scripts/release/skill-text/`，用同一方式生成。

| 规则组 | 编号 | 谁先检查 |
|---|---|---|
| 交付规则 | R1–R11 | 实施方候选核验，委托方 build 再核对 |
| 设计规则 | S1–S20 | 设计岗的 `spec.lint`，H1 签署门禁用同一入口再核对 |
| 平台能力边界 | P1–P3 | 同设计规则 |
| 证据规则 | E1–E12 | 研发检查点（E11）、build、acceptance 和 handover 派发前、H2、H3、交接核对的交付和流程关闭（E12） |

新增或修改规则先改登记表和本文，再改检查和 Schema，并说明差异、适用的流程修订、影响范围和是否需要重新签署。

## 验收标准是什么

- 委托发起时，委托方按 H1 已签定义（含已返回的公开复测样例）写一次，存进委托的 `source_basis.acceptance_criteria`。委托发起后任何一方都不能改，也不重算。格式见 `schemas/delegation-acceptance-criteria.schema.json`。
- 实施方在任务说明的 `facts.acceptance_criteria` 里看到它。委托里没有验收标准时，实施方拒绝受理，委托方不构建。
- 公开用例和首单 `first` 的文件随验收标准一起交付，并放进实施方项目，供实施方打开原件。首单里属于留验用例、又没有公开用例提交的文件不写进验收标准，也不放进项目。
- 内容只有已签的东西：

<!-- rules-delivery:begin -->
| 编号 | 规则 | 字段 | 不通过的情形 | 负责步骤 | 怎样改 |
|---|---|---|---|---|---|
| R1 | 包标识 | id | 交付包的 id 与 package_id 不同 | 研发 implementation | 把 domain.json 顶层 id 改成 package_id，处理器键沿用同一前缀 |
| R2 | 服务存在且可调用 | services[] | 没有已签 id 和版本的服务，handler 不是字符串，或 internal 为 true | 研发 implementation | 登记已签的 id 与 version，handler 填运行时处理器名，不写 internal: true |
| R3 | 交付模式 | services[].modes | 模式集合与已签 delivery_modes 不同 | 研发 implementation | modes 逐项沿用 acceptance_criteria.service.modes |
| R4 | 业务列出服务 | businesses[] | 已签业务没有列出该服务和版本，或业务写了页面 entry | 研发 implementation | businesses[].services 写 {id, version}，省略业务 entry |
| R5 | 输入输出结构 | services[].input_schema、output_schema | 结构与已签不同（忽略 description、title、$comment、examples 和 required 的顺序） | 研发 implementation | 两份 Schema 的结构与 acceptance_criteria.service 保持一致，说明文字可自行补充 |
| R6 | 资源与文件数 | services[].materials、ocr、dependencies、operations、resources、ui、min_files、max_files | 授权操作、识别引擎及顺序、已签页面提示或文件数范围与已签契约不符（ocr 默认 ocr.local/1，文件数默认 0） | 研发 implementation | 契约已声明的字段原样保留，未声明的字段省略且不填空列表；ui 原样保留已签提示，可额外补充其他提示 |
| R7 | 平台 RPC 与扩展 | requires.rpc、requires.extensions | 与已签 requires_rpc 或 requires_extensions 的集合不同 | 研发 implementation | requires.rpc 原样沿用 acceptance_criteria.requires_rpc，requires.extensions 原样沿用 requires_extensions，未签署扩展时不写 |
| R8 | 首次交付范围 | businesses、services、ui | 首次交付有别的业务或服务，或带了页面 | 研发 implementation | 只留一个业务和已签服务，删除顶层 ui 与 ui/ 文件 |
| R9 | 公开用例 | verification.cases、verification.first | 正例 expected 字段未逐字匹配、文件输出字段未填写对应文件的 file_id，或反例未报错/报错信息未包含 reason 原文 | 研发 implementation | 将每条公开用例写成自动化测试并在本地全部通过后再提交；预期为 $workbook 或 $sha256 的字段应填对应文件的 file_id（与 complete.files 一致），不要填文件名 |
| R10 | 未改动的服务 | unchanged_services | 基线包里除 changed 以外的服务缺失，契约变化，或独立模块的路径、字节变化 | 研发 implementation | 从基线提交开始修改，只动 changed 列出的服务 |
| R11 | 显示名称 | naming | 申请人指定的包名或服务名没有原样写进清单 | 研发 implementation | naming.package_title 写成 domain.json 顶层 title，naming.service_title 写成该服务的 title |
<!-- rules-delivery:end -->

对于 `workbench` 和 `internal`，Host 在委托时写入 `verification.page = "platform"`。试装激活候选后，验收器核对 `query.domain.active` 返回的包摘要、业务标识、服务和版本，确认其可从平台目录进入，再通过服务接口执行 R9。候选核验和委托方构建都不写入页面，不因导航要求业务声明 `query.workspace`。历史委托按已冻结条件核验。

R10 的基线摘要由两侧各自在核对时从基线归档读出（`DomainPackages::service_manifest_against`），验收标准里只写基线摘要和被修改的服务，不写摘要值。

R6 里的 `min_files`、`max_files` 是 Host 受理服务请求时的实际文件数范围：`max_files` 缺省为 0，即不接收任何文件。

验收标准的 `service` 块里还有交互协议 `interactions`。它可以照抄进 `domain.json`，因为清单 schema 接受这个字段，两侧检查器也不比对它。交互行为由 R9 的用例 `responses` 验证。`"handler":"string"` 只要求 `handler` 是字符串，`"internal":false` 只要求 `internal` 不为 `true`。

验收标准里还有六项由 Host 附加的内容，它们不增加判定交付的规则：

- `quality_policy`：H1 已签的留验质量政策，让实施方知道能否上线的门槛。它不放在 `verification` 里，公开用例不按它判断。
- `required_cases`：Host 从已签契约推出的必测类别，每类有编号 `T1`、`T2` ……。实施方逐条写成自动化测试，独立评审逐个编号判定，没有判定通过就不能离开研发方（E13）。只列类别和契约里的依据，不编造业务取值。
- `signed_acceptance`：H1 已签的验收条款原文，编号 `B1`、`B2` ……，与委托方试装验收时要回答的编号相同。正文写明由研发证明的部分属于本次交付，研发逐条写自动化测试。只有试装、页面检查、留验、上线操作或首单才能取证的部分，研发评审写 `not_reviewed` 并注明由哪一步取证。含留验用例取值的条款只保留编号，原文由平台撤下。
- `addenda`：判据附录，见下文。
- `review_ids`：实施方独立评审要逐条给出结论的编号：适用的 R 规则，附录每条 `A<编号>`，公开用例每条 `C<序号>`（`C1` 是 `verification.cases` 的第一条），必测类别每条 `T<编号>`，签署的验收条款每条 `B<编号>`。
- `naming`：申请人指定的显示名称，对应 R11。

Host 写入和读取验收标准时都按 `delegation-acceptance-criteria.schema.json` 校验（E7）。空的 `operations`、`resources` 跟空列表一样不写入验收标准。

## H1 的设计规则

`spec.lint`、待签页面和签署门禁调用同一个入口（`release/lifecycle/definition_check.rs`），检查的内容完全相同，结果一次列全。签署门禁另外核对增量业务的线上基线此刻有没有变化，这只有签署时才知道。

<!-- rules-design:begin -->
| 编号 | 规则 | 字段 | 不通过的情形 | 负责步骤 | 怎样改 |
|---|---|---|---|---|---|
| S1 | 依据齐全 | brief、draft | 签署步骤缺少接入申请或已复核的设计稿 | 接入 definition | 由主管重新派发签署步骤，输入须含 brief 与 draft |
| S2 | 蓝图 | blueprint | 编号、必填项、引用或关联不完整，或留有 open 条目 | 接入 outline | 每组至少一项，method=reference 的条目写出 refs，关联指向存在的条目 |
| S3 | 交付路线 | delivery_route、blueprint.items[].method | 有 method=platform 的条目，或路线与是否需要领域开发不符 | 接入 outline | 复用平台能力改为 method=reference 并写 refs，需要写代码的条目用 method=domain 且路线为 delegated |
| S4 | 服务命名空间 | contract.service | 服务标识没有以领域标识加点号开头 | 接入 outline | 领域标识为 demo 时写 demo.<服务名> |
| S5 | 服务身份一致 | contract 与 verification 的 business_id、service、version | 两处取值不同 | 接入 outline | verification 的这三个字段与 contract 保持逐字一致 |
| S6 | 与申请一致 | contract.frontend、delivery_modes、extension.intent | 与接入申请的形态、模式或意图不符 | 接入 outline | frontend 和 delivery_modes 与申请保持一致；新建业务省略 extension，增设填 extend，修改填 modify |
| S7 | 增量范围 | extension | 变更清单不完整，或与原包基线不符 | 接入 outline | added、changed、retained 合起来恰好覆盖 blueprint.items 的每个 id 各一次 |
| S8 | 基线提交 | contract.baseline_commit | 增设或修改时缺少基线提交，与 extension.commit 不同，或不是 40 位哈希 | 接入 outline | 增设或修改时原样沿用 extension.commit；新建且无基线时省略 |
| S9 | 交互协议与答复 | service_schema.interactions、cases[].responses、interaction_mode | 交互服务没有写协议，或用例的角色、动作、答复不在协议里 | 接入 outline | interactions 写 [{role, actions, answer_schema}]，用例的 responses 按它作答 |
| S10 | 用例的文件 | cases[].files、first.files | 文件数超出已签范围，或没有写成封存材料引用 | 接入 outline | files 写 [{material_id, name, sha256}]，数量在 min_files 与 max_files 之间，反例也一样 |
| S11 | 用例矩阵 | verification.cases、result_fields、first | 缺少正例、反例、留验或回归，用例重复，或预期没有覆盖核验字段 | 接入 outline | 每类至少一条，正例的 expected 写全 result_fields，反例的 expected 为 {} |
| S12 | 公开的拒绝原因 | cases[].reason、reason_exact | 反例的 reason 不是 contract.exceptions 里的原文，或 reason_exact 不是布尔值 | 接入 outline | 先在 contract.exceptions 中定义对外错误码或拒绝短语，再逐字填入 reason。试装默认允许服务在原因里补充行号等内容，申请要求逐字一致时写 reason_exact: true |
| S13 | 留验独立材料 | cases[kind=holdout].files | 需要文件的留验没有自己的封存文件，或用了公开样本的文件 | 接入 outline | 向申请人索取另一份真实材料并封存，把引用写进留验的 files，不能调低 min_files 代替 |
| S14 | 答复不带真值 | cases[].responses、first.responses | 交互答复中直接填入了本应由服务识别得出的真值 | 接入 outline | 人工原值确认用例应提交空的更正项，真值仅写在 expected 中；人工更正场景须单独建用例 |
| S15 | 可生成合法清单 | contract、service_schema | 已签内容无法生成合法的领域包清单或验收标准 | 接入 outline | 按 domain-package.schema.json 改正所指字段，状态操作的 fixed.type_ref 写完整类型，例如 demo.batch:1 |
| S16 | 状态读写成对 | service_schema.operations、requires_rpc | 声明了平台 RPC 却没有对应的命名操作，或读取与写入指向不同的实体类型 | 接入 outline | 读取和写入各写一个操作，两者的 fixed.type_ref 取同一个值 |
| S17 | 签署稿与复核稿一致 | blueprint、contract、verification、extension、model_revision、changes、delivery_route | 签署稿改动了已通过独立复核的内容 | 接入 definition | 用 $reviewed_draft 引用原稿，只补 coverage、resolutions、complete、open |
| S18 | 质量政策 | verification.quality_policy | 服务会调用结果不确定的能力（如 OCR）却未签署质量政策，或政策字段不完整、阈值无法达成 | 接入 outline，取值由业务方确认 | 向业务方确认三项指标：最少核对留验样本数 min_samples、字段准确率下限 min_field_accuracy、允许未提示错误数上限 max_unflagged_errors |
| S19 | 签署的工作簿 | cases[].expected.<字段>.$workbook | 工作簿预期错写在 first 或与首单同输入且无附件的正例中，或 sheets 的 name、columns、rows 不完整 | 接入 outline | 按 {"$workbook":{"sheets":[{"name","columns","rows"}]}} 填写，放入带文件的正例或回归用例，每行列数与 columns 一致；output_schema 须说明该字段值为文件 file_id 并另写文件名格式；不带附件的首单，文件由平台按同输入公开正例的交付摘要核对；首单要上传附件时按首单文件的写法 |
| S20 | 写明结果主表和置信度列表 | service_schema.ui.result.table、service_schema.ui.result.confidence | output_schema 除置信度列表外存在多个对象数组，但未指定主表；或者主表、置信度列表写的不是 output_schema 里的字段名 | 接入 outline | 在 service_schema.ui.result.table 中指定面向用户展示的主表字段名，service_schema.ui.result.confidence 只写逐格置信度列表的字段名，说明文字写在 ui.result.labels；平台页面与留验核对均据此取数 |
<!-- rules-design:end -->

S13 判断留验是否需要文件的方法：公开的成功用例里，与留验输入字段相同、枚举取值也相同的那些都带了文件，留验就必须带自己的文件。S16 只在读和写都声明时比较两者的实体类型。

“缺少质量政策”只对写得出这一项的流程修订生效，由冻结流程的 `definition-rules:quality-policy` 标签选定（接入流程 16 起）。更早的实例按原流程继续，留验逐字段精确比较。S20 同样由 `result-table` 标签选定（接入流程 19 起），更早的设计交付类型写不出 `service_schema.ui`。

## 平台能力边界

<!-- rules-platform:begin -->
| 编号 | 规则 | 字段 | 不通过的情形 | 负责步骤 | 怎样改 |
|---|---|---|---|---|---|
| P1 | 平台操作名 | service_schema.materials | 写了平台没有的操作，例如把文件类型写在这里 | 接入 outline | 只写平台材料处理操作名，接收的文件类型写在 ui.files.accept |
| P2 | 单次调用的范围 | blueprint.items[].calls | 声明的调用没有获得授权，或单次文件数超出该操作的范围 | 接入 outline | 按 platform_operations 写 files_per_call，输入更多时在设计里写明分几次调用 |
| P3 | 统一页面的数据 | service_schema.output_schema、interactions[].answer_schema | 逐格置信度列表或更正答复的结构画不出平台页面 | 接入 outline | confidence 允许 null，file 写 minimum: 0，box 为 {x, y, w, h} 且四项都是 0–1 的 number（minimum: 0、maximum: 1），更正用文本映射 |
<!-- rules-platform:end -->

单次调用的文件数和必填参数登记在 `platform_operations`。Host 按这张表核对调用，下面的表、拒绝时的说明和 SDK 本地测试的报错都取自它。识别由平台自动分批，服务一次可以传任意多张图，所以没有上限。设计在 `blueprint.items[].calls` 写明怎样调用（`{"operation","files_per_call"}`），与范围不符就在 H1 拒绝。契约本身看不出的情形不猜测。

<!-- platform-operations:begin -->
| 操作 | 单次文件数 | 必填参数 | 结果不确定 |
|---|---|---|---|
| `inspect` | 1–8 | 无 | 否 |
| `preview` | 1–8 | `plan`（报表规则）、`day`（报表日期） | 否 |
| `render` | 1–8 | `plan`（报表规则）、`day`（报表日期） | 否 |
| `recognize` | 不少于 1 | 无 | 是 |
| `layout` | 1 | `document.templates`（候选版式，每个写 id、anchors 和 regions） | 否 |
| `extract` | 1 | `document.fields` 或 `document.table.columns`（要提取的字段或表格列） | 否 |
| `workbook_read` | 1 | 无 | 否 |
| `image_info` | 1 | 无 | 否 |
| `pdf_read` | 1 | 无 | 否 |
| `sheet_read` | 1 | 无 | 否 |
| `word_read` | 1 | 无 | 否 |
| `pdf_render` | 1 | `filename`（输出文件名，以 .png 结尾） | 否 |
| `image_transform` | 1 | `filename`（输出文件名，以 .png 结尾） | 否 |
| `pdf_merge` | 2–8 | `filename`（输出文件名，以 .pdf 结尾） | 否 |
| `word_write` | 0–1 | `filename`（输出文件名，以 .docx 结尾）、`document.blocks` 或 `document.replace`（要写入的段落和表格，或模板占位符的替换值） | 否 |
| `sheet_write` | 0–1 | `filename`（输出文件名，以 .xlsx 结尾）、`document.sheets`（要写入的工作表） | 否 |
| `workbook` | 0 | `filename`（输出文件名，以 .xlsx 结尾）、`workbook.sheets`（工作表，每张写 name、columns 和 rows） | 否 |
| `ocr_options` | 0 | 无 | 否 |
| `document_capabilities` | 0 | 无 | 否 |
<!-- platform-operations:end -->

## 必测类别

<!-- case-kinds:begin -->
| 类别 | 名称 | 从哪里推出 |
|---|---|---|
| `negative` | 反例 | 每条已签的拒绝原因，以及输入里的必填项和枚举 |
| `boundary` | 边界值 | 输入 Schema 写明的上下限、长度和枚举，以及文件数范围的两端 |
| `state_transition` | 状态转移 | 读写跨请求状态的操作：首次写入、再次读取、版本冲突、重启后续办。已签交互的每个动作各走一遍 |
| `multiple_inputs` | 多份输入 | 一次提交多个文件，或输入里的数组有多个元素。平台操作单次收不下时含分批 |
| `empty_result` | 空结果 | 输出里可以为空的数组和字段，以及识别不到内容的输入 |
<!-- case-kinds:end -->

## 平台场景

取消、文件存不下、引擎没有应答、别人来取件，这些情形公开用例表达不了，已签条款却经常要求。试装器在公开用例全部通过后自己运行它们，不需要操作员代测。

<!-- trial-scenarios:begin -->
| 场景 | 名称 | 适用 | 核对 |
|---|---|---|---|
| `repeat` | 同一输入再次办理 | 有业务写入的服务 | 第二件办结，或由服务明确拒绝且不留文件和写入。首件的答复和文件不变，已有状态不丢 |
| `cancel_before_write` | 业务写入前取消 | 有业务写入的服务 | 结束为已取消，没有结果和文件可取，业务状态不变，下一件按已签预期交付 |
| `cancel_before_delivery` | 交付前取消 | 全部服务 | 结束为已取消，未交付的文件不列出也不能下载。此前单独写入的状态保留，随办结提交的写入没有发生，业务状态不变，下一件按已签预期交付。下一件正常办结，它的正式文件由申请人实际下载并回读，记录文件编号、摘要和工作簿行数 |
| `cancel_while_waiting` | 待确认时取消 | 公开用例走到待确认的服务 | 结束为已取消，没有结果和文件可取，业务状态不变，取消后的答复被拒绝 |
| `file_not_stored` | 交付文件无法保存 | 交付文件的服务 | 请求保持可重试，不办结、不交付、不再写入。取消后，下一件按已签预期交付 |
| `recognition_unavailable` | 识别引擎没有应答 | 公开用例调用识别的服务 | 请求保持可重试，没有写入和交付。引擎恢复后同一请求办结 |
| `other_subject` | 他人访问 | 全部服务 | 同一服务的另一申请人不能读取、列出、下载、答复或取消别人的请求，申请人本人可以读取和下载 |
| `disguised_upload` | 伪装的上传文件 | 接收文件的服务 | 文本或 JPEG 改名为 .png 上传时以 invalid_material 拒收，不产生请求 |
| `damaged_upload` | 损坏的图片 | 公开用例提交了 PNG 或 JPEG 图片的服务 | 公开样例图片截断后按原文件名上传，以 invalid_material 拒收，不登记材料，不产生请求，不占编号，下一件按已签预期交付 |
| `unaccepted_type` | 契约没有列出的文件类型 | 契约写明 ui.files.accept 的服务 | 真实的其他类型文件由服务在识别前拒绝，没有写入和文件 |
<!-- trial-scenarios:end -->

- **怎样推出**：适用范围取自契约声明的操作、材料能力和文件类型，以及公开用例实际走到的步骤。基准输入是第一条公开正例，它的已签预期同时用来判断没有交付的请求不影响下一件。不适用的场景记 `not_applicable` 并写明原因。
- **在哪里运行**：同一个隔离 Host，每个场景用新的试装项目，业务状态从零开始。
- **只核对平台通用的事**：取值、编号能否留空、拒绝的措辞由已签条款和评审判断。场景把写入前后的状态值、两件的结果写进记录，供评审对照条款。
- **精确的时点和故障**：试装器用 `DEVDESK_ISOLATED_TRIAL` 告诉自己启动的隔离 Host 一个控制文件的路径，Host 只在这个变量存在时读取它（[trial.rs](../../crates/host/src/services/runner/trial.rs)）。请求在写入或交付这一步执行前停住，取消不靠抢时间。文件保存和识别按真实故障的错误码失败。没有接口能触到它，普通 Host 不带这个变量。
- **记录**：`trial.scenarios[]` 每项含 `id`、`title`、`status`（`passed`、`failed`、`not_applicable`）、`reason`、输入、请求编号与终态、状态前后值、文件和逐项核对 `checks`。研发在 `acceptance_report.checks.public_tests.scenarios` 读到它，它也随验收回执进入候选的 `trial.scenarios`，委托方直接引用。
- **放行**：有一项不通过，研发检查点不放行（E11），委托方 build 也不放行（`acceptance.scenarios`）。`owner` 写明责任方：`delivery` 退回研发修改，`platform` 重试本步骤，不改代码。

## 设计、实施与评审

独立评审每轮对全部判据逐条给出结论，不能只报新发现。结论是 `passed`（通过）、`failed`（不通过）或 `not_reviewed`（未审），每条都附依据。有一条不通过，整体就不通过。未审要写明原因，不能当成通过。判据是本次验收标准适用的 R 规则，加上附录的每一条（编号 `A1`、`A2` ……）和委托所带的每条签署验收条款（编号 `B1`、`B2` ……）。实施方评审还要逐条核对公开用例和必测类别，完整编号见 `review_ids`。必测类别的结论和平台执行的回归回执随候选交给委托方，委托方直接引用，不再重跑。设计评审对六个主题逐个给出同样的结论，不通过和未审的主题必须在 `missing` 里有对应缺口。


同一委托的设计和评审引用任务中的 `facts.acceptance_criteria`。签署前先核对文件、模式、交互与 RPC。状态操作的 `fixed.type_ref` 须与实体类型文件中的完整键一致，例如 `demo.batch:1`。旧首版已签短名仅在唯一的本包同名版本 1 声明下允许等价，例外不适用于新增合同。

实施执行 SDK check 和 ci。Host 在实现检查点核验归档、合同与公开试装，`acceptance_report` 提供结果或具体问题，失败时保留已封存代码。独立评审复查实际变更和覆盖范围，引用通过的证据。发布前重新导出源码计算摘要，只有平台台账中相同委托、归属、签署依据、判据、树和工具链的通过记录可以复用。SDK 编译器、试装器、Schema 和引导代码变化都会使旧报告失效。失败、缺失或无法验证的报告不能放行。

## 两侧怎么验收

| | 实施方（软件开发） | 委托方（领域接入） |
|---|---|---|
| 时机 | 实现检查点预验，源码推送及开合并请求前确认报告有效 | build 步骤，回执没有覆盖或对不上的部分 |
| R1–R8、R10、R11 | `handoff/acceptance.rs` | `release/service_trial.rs` |
| R9 | 用 SDK 试装器在隔离 Host 中跑委托里的用例 | 用同一个 SDK 试装器跑同一组用例 |
| 不通过 | 候选被拒（`candidate_check_failed`），软件主管在软件流程内退回实现 | 归为上游缺陷（`upstream_defect`），委托方主管退回 `implement` 发修改委托 |

- 两侧共享状态操作的比较规则。`crates/host/src/domains/package_acceptance_cases.json` 是两侧测试共用的用例表（委托契约格式，不在运行时使用），两侧对它的结论必须一致。
- 任何一侧都不得增加本文没有写的规则。

## 验收回执：交付规则只判定一次

两侧用同一份标准和同一个试装器，判两遍结论必然相同。所以 R1–R11 只在实施方候选核验时由 Host 判定一次，委托方采信 Host 出具的回执。格式见 `schemas/delegation-acceptance-receipt.schema.json`。

- **出具**：公开用例和平台场景跑完后，Host 再按“派发前证据清单”核对试装凭据，用的是委托方构建时的同一个函数（`release/evidence.rs::trial_gaps`）。缺项当场退回并写明责任方（E11），不出具回执。齐全后 Host 把每条规则的结论、试装结果和试装成品（按内容摘要封存在实施方项目）写成回执，绑定委托与签署依据、源码树、包内容、判据和试装器版本（`handoff/receipt.rs`）。回执由 Host 写，开发 agent 碰不到。试装器版本不含 Host 程序本身，无关的重新部署不会让回执失效（`trial_toolchain.rs`）。
- **随交付回报**：回报时 Host 用合入后的源码树和包内容找回执。绑定的内容都相同才写进 `report.package.acceptance_receipt`，并把试装成品只读授权给委托方项目。否则写 `{"status":"absent","reason":…,"consequence":…}`。`consequence` 告诉读到它的岗位：交付照常有效，接入侧构建会自己试装，不用退回研发。
- **逐条证据随回报交付**：Host 同时把 `report.package.evidence` 写进回报：每条签署条款的评审结论与依据、对应用例的名称和回归结果，以及评审产物和回归回执的编号（`handoff/itemised.rs`）。用例名称取自平台回归回执里运行器自己的逐条输出，条数与回执计数不符时不列。委托方的 `verify_delivery` 只读自己委托的这份回报，不需要读取研发项目，也不必请人转抄。
- **委托方采信**：build 用自己手里的委托记录、判据、收到的归档和当前试装器核对回执（`release/receipt.rs`），一致就采信，不再比较契约，也不再跑公开用例（`release/delivered.rs`）。
- **只补验没有覆盖的部分**：回执没有本契约需要的凭据时，只重跑公开用例，契约结论照样采信。现在的研发侧不会出具这种回执，只有升级前的回执才会遇到。旧版回执只有 R9 的结论，其余规则在本侧比较。委托、归档、内容、判据或试装器任何一项对不上，回执整份不用。
- **记录**：`trial.acceptance.rules` 逐条写明 `source`（`receipt` 采信，`rerun` 补验）和补验原因。`mode` 是 `adopted`、`partial` 或 `rerun`。
- 回执只替代重复执行，不增减规则。补验不通过照旧归为上游缺陷。留验不在回执里，由委托方独立运行，结论随得随存（见“留验与质量政策”）。
- 包审查按归档摘要和信任库版本缓存，各关口仍然逐项比对审查结果。

## 证据规则

<!-- rules-evidence:begin -->
| 编号 | 规则 | 字段 | 不通过的情形 | 负责步骤 | 怎样改 |
|---|---|---|---|---|---|
| E1 | 复用验收回执 | report.package.acceptance_receipt | 验收回执与当前标准、交付包、源码树或试装器版本不一致 | 接入 build | 无需人工处理，build 会自动完整重跑公开用例 |
| E2 | 试装证据绑定一致 | candidate.trial | 试装记录未绑定本次归档、签署、输入及操作序列 | 接入 build | 重新执行 build，不能沿用其他候选的试装记录 |
| E3 | 留验达到质量政策 | candidate.holdout_cases | 留验没有达到已签质量政策，没有政策时为逐字段不一致 | 接入 implement | 由主管退回 implement，工程岗发修复委托，按判据附录里的脱敏场景说明缺陷。不重做试装，不重签 H1 |
| E4 | 首单文件 | trial.first_files | 首单动态生成的文件并非来自同输入公开正例的交付文件 | 接入 build | 首单不带附件时，在 cases 中保留一条与 first.input 相同且不带附件的公开正例；首单要上传附件时没有这一项，不传取件摘要，也不为此退回设计 |
| E5 | 签署引用当前候选 | build_id、archive_sha256、sample_sha256 | H2 或 H3 引用了其他构建或摘要 | 接入 acceptance、release | 逐字沿用 inputs.candidate 中的 build_id、archive.sha256、sample.sha256 |
| E6 | 评审逐条结论 | delivery_review.criteria | 没有对每条验收标准给出结论和依据 | 独立评审岗 | criteria 逐条写 {id, verdict, evidence}，verdict 取 passed、failed、not_reviewed，未审也要写明原因 |
| E7 | 验收标准的格式 | source_basis.acceptance_criteria | 写入或读取的验收标准不符合 delegation-acceptance-criteria.schema.json | 平台 | 委托方重新发起委托，由 Host 按当前格式写入 |
| E8 | 试装凭据齐全 | candidate.evidence | 已签契约需要的试装凭据有缺项 | 接入 build | 按各缺项标注的责任方处理：平台问题由负责人补齐配置或直接重试 build，研发交付问题由主管退回 implement，委托方问题退回 outline 补充公开用例；同时涉及多方时优先退回研发交付问题，平台问题不计为交付缺陷 |
| E9 | 交接凭据齐全 | runtime_context.service_status | 首单执行、交付文件下载、目录发现或已签 H2 等交接凭据尚未齐备 | 试点人员、平台 | 等待拒绝信息列出的事件发生，凭据齐备后平台会自动唤醒主管，再派发 handover |
| E10 | 验收意见的范围 | trial_acceptance.receipts、trial_acceptance.opinions | 没有列出所依据的 Host 回执，或没有对留给人判断的事项逐项给出意见，或 not_reviewed 没有写明为什么只能等首单、首单核对什么 | 接入 acceptance | receipts 原样列出 candidate.evidence.receipts 的全部 id；opinions 对 candidate.evidence.open 的每个 id 各写一条 {id, verdict, evidence}；只有已签条款表明须到正式首单才能看到的事项，以及没有依据可查的 D 编号建议，才写 not_reviewed，并带 defer {reason, first_order_check}，分别写依赖理由和首单核对内容，其他结论不带 defer；试装能取证却缺证或证据不符的按 failed，用 needs_manager 写明签署项、缺失或不符的证据、补证责任岗、退回步骤和复验要求；存在 failed 时不得提交 |
| E11 | 检查点凭据齐全 | acceptance_report.public_tests | 公开用例虽全部通过，但试装未产生已签契约要求的凭据（例如没有用例真实调用识别引擎，或未记录跨请求写入后的重启核对），或平台在公开用例之后自动运行的平台场景有一项没有通过 | 研发 implementation | 识别必须通过已获准的平台操作调用引擎（不得返回写死结果），且至少一条公开用例真实触发；跨请求状态须使用 state_get/state_put 保存（平台会在写入后重启并复核结果与后续用例）。平台场景的结论、请求编号和状态前后值在 public_tests.scenarios：先生成交付文件再写状态，写入带上读到的版本，契约列出的文件类型以外的文件在识别前拒绝，再次办理要能办结或明确拒绝。若报告缺项，按标注责任方处理：平台问题重试本步骤，委托方问题用 needs_input 提出，均无需修改代码 |
| E12 | 未核实项完成闭环 | first_review.resolved | H2 遗留的未核实事项，或首单中与签署不一致的答复，未逐项给出核对结论与依据 | 接入 handover | 对 service_status.acceptance.accepted_open 和 first.differences 的每个 id 各写一条 {id, conclusion, evidence}，不遗漏也不多写；存在反证时不得提交通过，改用 needs_manager 报告；两项均为空时由平台直接给出结论，无需派发岗位 |
| E13 | 必测类别有测试 | delivery_review.criteria（T 编号） | required_cases 列出的某个类别没有自动化测试，或独立评审没有判定它通过 | 研发 implementation | 每个 T 编号的每条依据都写成自动化测试并放进项目的回归命令，用例名以编号开头，例如“T1 缺少必填项”；独立评审在 criteria 里逐个写 passed，evidence 写测试文件和用例名。平台按用例名和评审引用把条款与回归结果对应起来，随回报交给委托方。不得写 not_reviewed，也不得写成待关注事项留给委托方 |
<!-- rules-evidence:end -->

## 派发前证据清单

接入流程的 `acceptance` 和 `handover` 各有一份凭据清单，登记在规则登记表的 `step_evidence`。流程步骤用标签 `dispatch-evidence:acceptance`、`dispatch-evidence:handover` 选用（接入流程 16 起）。只检查已签契约用得到的项目，例如没有页面就不要求页面凭据。

- Host 在派发和重试前核对（`release/dispatch.rs`）。缺项时步骤不派发，原因一次列全缺什么、来源是什么、什么事件会解除。凭据到齐后平台唤醒主管。
- 每个缺项写明责任方。清单里登记的是通常的责任方，检查知道得更准时以检查为准，例如公开用例没有一条带文件的正例，识别记录的缺项归委托方。只有研发交付的缺项才退回研发。
- 证据没有变化时不重派。测试岗已经按同一份凭据报告过缺口的，原样重试会被拒绝。补充事实在原会话继续，要改交付物就退回产出它的步骤。
- `acceptance` 的凭据都由 `build` 产生，`build` 结束前先按同一份清单自检，缺项时 `build` 自己失败，一次列全所有缺项和责任方，留验没有达标也同时列出（`release/gaps.rs`）。缺项全部属于平台时按技术故障重试，不返工。齐全时把回执清单和留给人判断的事项写进 `candidate.evidence`。

**acceptance**

<!-- step-evidence-acceptance:begin -->
| 凭据 | 规则 | 内容 | 适用 | 责任方 | 来源 | 什么事件解除阻塞 |
|---|---|---|---|---|---|---|
| `acceptance.build` | E2 | 构建与签署绑定 | 全部候选 | 平台 | build 封存的候选和试装记录 | 按当前 H1 和当前交付重新执行 build |
| `acceptance.trust` | E8 | 发布签名受信 | 服务交付 | 平台 | Host 的发布签名配置 | 负责人配置受信发布签名后重试或重新执行 build |
| `acceptance.delivery_rules` | E1 | 交付规则结论 | 委托研发的交付 | 平台 | 研发侧 Host 回执，回执没有覆盖的由 build 补验 | 重新执行 build |
| `acceptance.public_cases` | E2 | 公开用例 | 全部候选 | 平台 | build 采信的回执或本次隔离试装 | 重新执行 build |
| `acceptance.required_cases` | E13 | 必测类别 | 委托研发且契约推出了必测类别 | 研发交付 | 研发方独立评审的逐条结论和平台执行的回归回执，直接引用，不重跑 | 研发方补齐测试并重新评审、交付后，重新执行 build |
| `acceptance.holdout` | E3 | 留验达到质量政策 | 已签用例含留验 | 研发交付 | build 用保密材料独立运行的留验 | 修复委托交付后，新一次 build 的留验达标 |
| `acceptance.answers` | E8 | 交互作答 | 公开用例写有答复 | 平台 | 隔离试装按已签答复实际作答 | 重新执行 build |
| `acceptance.recognition` | E8 | 识别引擎 | 服务获准使用结果不确定的平台操作 | 研发交付 | 隔离试装记录的实际引擎和模型 | 交付实际调用已获准的识别操作，且只由契约选择的引擎完成后，重新执行 build |
| `acceptance.files` | E8 | 文件下载核对 | 已签预期含文件 | 平台 | 隔离试装实际下载并按签署核对的文件 | 重新执行 build |
| `acceptance.restart` | E8 | 重启后状态 | 服务声明跨请求写入，且已签用例能在正例之后再次办理 | 平台 | 隔离试装在正例之后重启 Host 并核对 | 重新执行 build |
| `acceptance.scenarios` | E8 | 平台场景 | 服务交付且有公开正例或回归用例 | 平台 | 隔离试装在公开用例之后自动运行的平台场景，每项写明不通过由谁处理 | 责任方为平台的重新执行 build，责任方为研发交付的修复交付后重新执行 build |
| `acceptance.page` | E8 | 统一页面 | 由平台页面办理的服务 | 平台 | 隔离试装用真实浏览器核对的平台页面 | 负责人在 Host 配置核对页面所需的网页源码和浏览器后重试 build |
<!-- step-evidence-acceptance:end -->

**handover**

<!-- step-evidence-handover:begin -->
| 凭据 | 规则 | 内容 | 适用 | 责任方 | 来源 | 什么事件解除阻塞 |
|---|---|---|---|---|---|---|
| `handover.released` | E9 | 发布已交接 | 全部发布 | 平台 | 平台的发布记录 | 同一发布的状态到达 handed_over，首单答复与签署不同时到达 awaiting_review |
| `handover.first_order` | E9 | 首单完成并取回结果 | 全部发布 | 试点人员 | 试点人员在投产项目办理的约定首单 | 试点人员提交约定首单并获取执行结果 |
| `handover.downloads` | E9 | 首单交付文件下载 | 已签首单含文件 | 试点人员 | 试点人员下载正式交付文件时的平台回执 | 试点人员下载首单的全部正式交付文件 |
| `handover.discovery` | E9 | 正式目录发现 | 服务交付 | 试点人员 | 原试点账号查询正式服务目录时的平台回执 | 原试点账号从正式服务目录重新发现本版本 |
| `handover.acceptance` | E9 | 已签 H2 | 服务交付 | 委托方 | 绑定同一构建、归档和试装的 H2 签署 | H2 签署仍然有效且与发布版本一致。已撤回的须重新验收 |
<!-- step-evidence-handover:end -->

`candidate.evidence.receipts` 列出 Host 已经判定的凭据和引用。`candidate.evidence.open` 是 Host 不能判定的事项：已签的业务验收说明逐条编号 `B1`、`B2` ……。测试岗只对 `open` 逐项给意见，并列出所依据的回执（E10），不重做回执已经判定的核对。

意见有三种。凭据支持且没有反证写 `passed`。已签条款表明须到正式首单才能看到的事项写 `not_reviewed`，例如申请人的正式确认，并带 `defer`：`reason` 写依赖理由，`first_order_check` 写首单核对内容（接入流程 30 起）。有反证，或者试装能取证却缺证、证据不符的写 `failed`，用 `needs_manager` 报告签署项、缺失或不符的证据、补证责任岗、退回步骤和复验要求。有 `failed` 或者一项都没确认时，报告不能提交；`not_reviewed` 随验收意见交给 H2 决定人，签署即接受，由首单交接继续核对。

平台核对过的事项要写进凭据，写明核对了哪些字段，不写值。否则接收的岗位只能当作缺口报回来：

- 留验回执的 `exact` 列出每条留验逐字核对一致的签署字段。
- 上线步骤的 `runtime_context.platform_facts` 给出 H2 签署、线上基线、发布签名和在途请求此刻的核对结果，以及 H2 决定人接受的未核实项。
- 交接步骤的 `service_status.first.checked` 列出首单的提交人、输入、原件、交互模式、取件和答复的核对结论。`acceptance.accepted_open` 列出 H2 留下的未核实项（编号、说明、依据、首单核对内容 `first_order_check`、由哪一步核对），`first.differences` 列出与签署不同的答复。

交接由平台判定（接入流程 19 起，标签 `release-handover:open-items`，`release/handover.rs`）：

- 凭据齐全、没有未核实项、首单答复与签署一致时，平台直接给出交接结论，不派岗位。交付的来源记为 `platform_verdict`。
- 否则由测试岗在 `resolved` 里对每个编号写一条结论和依据（E12）。交付时和关闭流程时都比对编号集合，少一项就不能关闭。
- 首单答复与签署不同时，发布停在 `awaiting_review`（待核对），领域不对其他项目开放。交接步骤逐项核对并完成后才转为 `handed_over`。负责人也可以在这时回退。

更早冻结的流程没有这个标签，按原来的方式由岗位复核。

H3 只核对发布范围、风险、在途请求、线上基线，以及 H2 仍然有效且对应同一候选，不重复 H2 的检查。

## 留验与质量政策

留验用例只在委托方保管和运行，从不进入验收标准或回执，防止实施方针对答案开发。
发给实施方的每段文字都先核对一遍（`release/sealed.rs`）：委托、判据附录和对研发提问的答复。长文本按内容查找，数字、布尔和短文本按同名字段的等值查找。含答案的委托和答复被拒绝并指出字段，附录保留编号、去掉正文。

- **不决定交付是否合格。** 研发交付只按委托里的公开判据接收。
- **决定能否上线。** 委托方 build 独立运行留验，按已签质量政策判定（E3）。未达到时 build 以上游缺陷结束，候选不派给测试岗。
- **质量政策**写在 `verification.quality_policy`，由业务方在 H1 确认，只用于留验：`min_samples`（至少核对几条留验，整数，不小于 1）、`min_field_accuracy`（字段准确率下限，0 到 1）、`max_unflagged_errors`（允许几处没有提示人核对的错误，整数，不小于 0）。平台不提供默认值。服务获准使用结果不确定的操作时必须有政策。没有政策的服务，留验逐字段精确比较。
- **回执**记在候选的 `holdout_cases`：政策、样本数、字段数、命中数、准确率、未提示的错误数和是否达标。
- **保存**：结论一得出就保存，按包内容、留验用例与政策、试装器三者识别（`release/kept_holdout.rs`）。build 因别的原因失败后重试，或返工后包内容没有变化，都直接取用，不再运行留验。
- 试装没能运行（例如识别引擎不可用）不是留验未达标，build 直接报错，恢复后重试。
- 服务结果与留验不符时，结论列出全部不符的字段名和数量，不写任何取值。

留验未达标是上游交付的缺陷，处理方式是在原交付上修复：

1. Host 从试装结果生成脱敏场景，写进判据附录：提交的形态（输入字段名、文件数和类型、模式、作答动作）、不符的结果字段和差异类型、政策与实测。不写入输入、预期值、实际值或文件名。
2. 主管退回 `implement`，工程岗用 `package-repair` 发修复委托。原样重试 build 会得到同一结论，不会重跑。新委托的验收标准带上附录。不重做原试装，不重签 H1。
3. 实施方按场景自备公开样例复现并修复。委托方在新的 build 里重跑留验。

## 判据附录

运行中产生的澄清和场景按先后编号，追加在 `acceptance_criteria.addenda`，实施与评审读同一份，主管不转述、不改写。

| 类别 | 来源 | 内容 |
|---|---|---|
| `clarification` | 研发补问及委托方的答复 | 问题和答复原文，所属请求修订 |
| `holdout_scenario` | build 的留验未达标 | 上文的脱敏场景 |

- 附录解释已签条款，不能新增规则或改变取值。改变业务口径须重签 H1。
- 编号只增不改。委托发出时写入当时的全部附录。委托执行中新得到的答复排在其后，下一次委托写入。
- 一份委托此刻的完整附录由所存标准加上该委托的问答得出（`release/addenda.rs::current`）。

## 复测与人工验收

- **复测样例**（H2 退回的公开样例）加入验收标准的公开用例，由下一次委托带给实施方。
- **委托方的交付复核评审**（`verify_delivery`）只按验收标准判断，不以标准之外的要求退回。人工 H2 拒绝同样走修改委托。

## 修改委托

- 委托方主管退回 `implement` 后，工程岗按 `package-repair`（`repair_of` 写明原委托、原回报和缺陷）或按修改意图发新委托。新委托从上一次交付的提交（`service_baseline`）开始，并存自己的验收标准。
- 软件开发编排技能给出修改委托的最小计划骨架：保留基础流程要求的设计和评审节点，不重做需求分析与任务计划。

## 已删除的检查

以下检查找不到签署依据，两侧都不再做：服务不得是 `catalog`、不得带 `delegation_entry`；扩展交付时包内服务只能是已签服务或旧服务；`manifest.upgrade` 必须指向线上旧包；H1 必须为每个旧服务写回归入口。

替换线上包时的运行安全检查（在途请求、其他客户授权、试点、基线未变）不属于交付验收，保留。
