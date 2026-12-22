# 产品需求文档（PRD）：arch-utilities 打桩日报领域包（piling-report v1）

**基线依据**：委托冻结请求（request_revision=1，delegation_id=8ad7ac0f0df5835f75c277f39fe64a2b3a5527dbb38ac6a6d05e759ea0c25ec1，requirement_digest=dc124e19cdcbea763072a6779ae2002dbf4fc6d953313caeb5c89a3858354c95）；已签契约 arch-utilities.piling-report v1；蓝图 arch-utilities（mode=light，revision=1，H1 model_revision=1，23 条目 D01–D12，其中 4 条 reference 条目 refs=[builtin-tool-material-process:4]，无 method=open/platform 条目）；开发基线 commit `d1f943a41898d80ebb4366698b2bfd3fd737b2e2`。

## 问题与目标

**痛点**：施工现场每天产生大量打桩记录 PNG 图片（含手写内容），九列关键信息（location of work、pilecap reference、Pile ID 1–3、installation load、final penetration、temp comp/blow、set/last 10 blows）依赖人工誊录进 Excel 日报，费时、易错、难追溯。

**目标**：新建领域包 arch-utilities，实现服务 arch-utilities.piling-report v1：提交人按批次上传 PNG → 平台 L1 GLM-OCR 按区域自识别九列 → 值规范化 → 置信度评估（>0.9 自动接纳）→ 低置信格由提交人在平台统一服务页面逐格确认 → 生成 Excel 打桩日报。一次提交=一个批次=一份 Excel；同日批次序号 01、02… 持久递增、服务重启不重置；批次状态 draft/formal/voided 可管理，本人可撤销草稿批次。

**上线后可观察变化（可重复复核判定）**：
1. 提交一批 PNG 后立即得到九列识别值与逐值置信度框结果，并生成可下载日报 `pile-daily-<归属日期>-<批次序号>.xlsx`（确认前为可下载的未审核草稿）。
2. 同日连续提交两批，第二批序号 02；服务重启后序号不重置。
3. 撤销不存在或不可撤销的批次逐字返回「批次不存在或不可撤销」，不产生任何批次。

**已核实事实（源自已签契约 facts 与条款）**：识别引擎为平台 L1 GLM-OCR（material.process recognize，OCR 配置 profile=local）；九列字段与表头顺序、低置信处理、批次与文件命名规则均已签定。本 PRD 不引入任何超出已签事实的业务设定。

## 用户与流程

- **调用方/角色**：提交人（requester，岗位 D04.submitter）；服务获授权平台能力见权限（最小声明，未声明一律无权）。
- **前置状态**：无（首单即可用）；跨请求状态由平台领域实体承载。
- **主流程（operation=submit，默认）**：
  1. 提交人上传 1–999 张有效 PNG（处理器校验，仅收 PNG，ui.files.accept=image/png）；
  2. 服务按提交日取得持久递增同日序号 sequence（从 1 起，≥1）；
  3. 每图 9 个相对宽高比例区域（rect:[x,y,w,h]，0–1，区域按字段位置定义：顶部 location of work 与 pilecap reference、右侧 Pile ID 1–3、中下部四个测量列）经平台 recognize 分批调用（单次≤32 图），适应图片缩放；回执 rect 数组转换为 box 对象输出、file 从 0 起、识别不出 confidence=null；
  4. 值规范化（去空格、kn→kN、测量列带单位原样写入）；
  5. 置信度评估：>0.9 自动接纳；≤0.9 或 null → 发起 requester confirm 交互（keys 仅含待确认格；data 含 rows/keys/cells/prefill，prefill 为符合 answer_schema 的预填答复）；全部高置信则自动完成、不打扰人；
  6. 提交人以文本映射作答（空映射=认可当前识别值、不覆盖任何识别值；空串=留空并标「待人工复核」）后批次转 formal；确认前为 draft、日报可下载；
  7. 经平台 sheet_write 生成 `pile-daily-<归属日期>-<批次序号>.xlsx`（九列固定表头、每图一行，行号=图片序号从 0 起）。
- **静默模式（interaction_mode=none）**：无确认环节，批次保持 draft，低置信值照常写入并标「待人工复核」，不拒绝整批。
- **撤销流程（operation=cancel）**：携带 batch（同日序号，如 01、02）、无附件；仅限提交人本人且仅限草稿（转正式前）；成功后批次保留为 voided。
- **终态**：formal（提交人确认完成）、voided（本人撤销后保留）或 draft（静默模式/确认前）；日报均可下载。

## 范围与非目标

**范围（收敛到蓝图 arch-utilities 领域增量，method=domain）**：D02.batch 提交批次对象、D02.row 记录行对象、D02.report 日报文件对象、D03.input 输入口径与批次动作、D05.state 批次状态与同日序号管理、D07.recognition 识别工作方法（区域定义、分批调用、rect→box 转换与规范化、阈值）、D07.confirmation 确认工作方法（交互数据组装与作答应用）、D08.flow 业务流程、D09.report-spec 日报文件与列规范、D09.exception 异常与拒绝规范、D10.confidence-policy 置信度与复核策略、D10.persistence-policy 跨请求持久化策略、D11.display 画框与置信度展示数据。

**复用平台能力（不得重复造轮子，method=reference/configuration）**：material.process recognize（GLM-OCR，profile=local）与 sheet_write（builtin-tool-material-process:4）生成 xlsx；材料能力授权 service_schema.materials=[recognize,sheet_write]；提交人岗位与逐格确认交互（answer_schema 文本映射）；平台统一服务页面（D11.page，契约驱动）；跨请求持久化 RPC query.domain.entity / domain.entity.put（contract.requires_rpc）；工作台查询 query.workspace；L1 扩展组与 SDK 契约（entry=sdk.domain-package.v2）。

**交付内容**：①arch-utilities 领域包（package_path="."）实现 arch-utilities.piling-report v1，满足已签 contract 全部条款（service_schema 的 input_schema/interactions/operations/output_schema、exceptions、requires_rpc、permissions）；②蓝图全部 method=domain 条目实现；③经平台受管试装（正例/反例/回归）与结构检查通过；④代码与提交记录留存授权仓库，随平台研发流程交付，由主管统一核对签收。

**命名与标识（照抄签署值）**：package_id=arch-utilities；manifest_domain_id=arch-utilities（domain.json 顶层 id 必须等于它）；package_title=arch-utilities（domain.json 顶层 title）；service_title=piling-report（服务 title）；business_id=piling-report（entry=none）；first_package：businesses=1、has_ui=false；requires_rpc=[query.workspace, query.domain.entity, domain.entity.put]；delivery_modes=[interactive, none]。

**非目标（明确不做）**：
- 不单独开发页面：不加业务 entry、顶层 ui、页面脚本或仅供页面使用的 RPC（page=platform，页面完全由公开契约驱动）。
- 不自行实现或模拟识别；不把样例值硬编码或用人工答案补齐识别结果；不假定任何固定格低置信。
- 不重复实现平台 L0/L1 能力（OCR、sheet_write、领域实体存储、工作台查询等）；不写 required_skill_refs 之类自定义字段；核心推理用 Agent、能力经服务注册暴露。
- 不拆数值列、不做小数位归一；同日多次提交不合并。
- 不在确认交互中作废整条记录（整条撤销走批次撤销）。
- 跨请求业务状态（同日序号、draft/formal/voided、确认答复）不存 worker 内存。
- 验收标准之外没有其他验收；接入方缩放留验（委托方在全新隔离环境以单独保管的缩放留验图运行）不决定本次交付合格性；materials=[]，本请求不含业务原件、留验输入/答案、内部身份与内部核验依据。

**兼容与迁移**：新建领域包，无旧版业务；领域包扩展须保持其他业务不变（first_package businesses=1）；新业务只交付服务实现与契约。

## 验收条目

**总则**：验收由平台承载（受管试装与独立验证），研发方以自查配合。候选核验与委托方构建在隔离 Host 中逐条运行委托 verification 用例：**正例 expected 字段逐字相等、反例错误信息包含 reason 原文，任一不过候选被拒**。独立测试运行器 independent_runner=node_test（JavaScript/Node.js）；项目回归文件 `tests/package.test.mjs`（runner=node_test，timeout_seconds=120）由实现阶段维护；冻结的独立工作流断言不得修改。

**AC-1 服务契约与命名一致性（结构检查）**
- 前置：以系统附加的已签 contract 与 facts.acceptance_criteria 为唯一口径；开发基线 commit `d1f943a41898d80ebb4366698b2bfd3fd737b2e2`。
- 触发：构建 domain.json 并运行候选核验/委托方构建。
- 预期：domain.json 顶层 id=arch-utilities、title=arch-utilities；服务 id=arch-utilities.piling-report、title=piling-report、version=1、handler 为字符串（填运行时处理器名）、internal 不为 true；modes=[interactive,none]、min_files=0、max_files=999、materials=[recognize,sheet_write]、input_schema/output_schema/interactions/operations/exceptions/requires_rpc 与已签 service_schema 完全一致（凡出现的字段照抄、取值相同）；services 只写 SDK 必填项（id、version、title、handler、modes、input_schema）。
- 验证方式：结构检查（node_test 断言）+ 委托方构建逐字段比对；本 AC 为 AC-2~AC-16 的结构前提。

**AC-2 正例：单图批次识别、空映射确认转正式（委托 verification 正例，试装第 1 笔序号 01）**
- 前置：全新隔离项目，同日无历史批次。
- 触发：operation=submit 提交 1 张 `pile-record-SB07-19.png`（sha256=22cb5ef89fa869ea2d047c19bde962fedef348acdcb947c83d7f98aa39acf412）；服务经平台 GLM-OCR 区域化自识别九列（不得硬编码样例值或用人工答案补齐）；若存在待确认格，提交人本人以空映射 `{"values":{}}` 作答（仅认可当前识别值、不覆盖任何识别值、不预填测量真值）。
- 预期：sequence=1、status=formal；rows[0]（row=0、file=0）九列值逐字等于 expected：location_of_work=N3D2、pilecap_reference=SB07-19、pile_id_1=TTF3-21940、pile_id_2=TTF3-21937、pile_id_3=TTF3-23316、installation_load=2300kN、final_penetration=33.5m、temp_comp_blow=21mm、set_last_10_blows=66mm；生成 `pile-daily-<提交日>-01.xlsx`。
- 验证方式：independent_test（node_test，隔离 Host 运行正例，result_fields=sequence、status、rows 逐字比对 expected）；对应委托首单场景（first_use）。

**AC-3 反例：撤销不存在批次逐字拒绝（委托 verification 反例）**
- 前置：任意状态（不存在序号 99 的批次）。
- 触发：operation=cancel、batch="99"、无附件。
- 预期：逐字返回「批次不存在或不可撤销」，不产生任何批次或状态变化（expected 为空）。
- 验证方式：independent_test 断言错误信息包含 reason 原文。

**AC-4 回归：同日第二次提交序号递增、静默草稿（委托 verification 回归）**
- 前置：同日已有 sequence=1 批次（紧接 AC-2/AC-3 之后）。
- 触发：静默模式（interaction_mode=none）再次提交同一 PNG。
- 预期：sequence=2、status=draft；rows 九列同 AC-2 expected；低置信值照常写入标「待人工复核」，不拒绝整批；日报可下载。
- 验证方式：regression（`tests/package.test.mjs`，runner=node_test，timeout_seconds=120）。

**AC-5 批次与同日序号持久性**
- 前置：服务已部署，可在重启前后各触发一次提交。
- 触发：同日多次提交（互不合并）；重启服务后再提交。
- 预期：一次提交=一个批次=一份 Excel；文件名 `pile-daily-<归属日期>-<批次序号>.xlsx`（归属日期=提交日，YYYY-MM-DD）；序号从 1 起按提交顺序持久递增（01、02…）、服务重启不重置；同日多次提交不合并。
- 验证方式：independent_test（含重启场景）+ regression。

**AC-6 置信度策略与逐格确认**
- 前置：提交含低置信（≤0.9）或识别不出（null）格的批次（不假定任何固定格低置信）。
- 触发：operation=submit，观察交互数据与作答应用。
- 预期：>0.9 的格自动接纳、不发起确认；确认交互 role=requester、actions=[confirm]、answer_schema 为文本映射（values：键「行号:字段」、值为字符串）；keys 仅含待确认格（key 形如「0:installation_load」，含 current、confidence、box、file）；data 含 rows/keys/cells/prefill（prefill 为符合 answer_schema 的预填答复，给出各格当前识别值供人逐项修改）；只应用需更正的格；空映射=认可当前识别值、不覆盖；空串=留空并标「待人工复核」；确认完成后转 formal；作答人与作答时间由平台记录；确认不废整条记录。
- 验证方式：independent_test 按 verification 的 responses（交互答复）模拟作答并核验输出 schema。

**AC-7 静默模式**
- 前置：interaction_mode=none。
- 触发：operation=submit。
- 预期：无确认环节，批次保持 draft，低置信值照常写入并标「待人工复核」，不拒绝整批。
- 验证方式：regression（与 AC-4 同用例覆盖）。

**AC-8 批次状态流转与撤销边界**
- 前置：分别存在本人 draft 批次、本人 formal 批次、他人批次。
- 触发：operation=cancel 分别撤销上述批次。
- 预期：本人 draft → 保留 voided；formal/非本人/已作废/不存在 → 逐字返回「批次不存在或不可撤销」且无状态变化；转正式后不可撤销；撤销仅限提交人本人且仅限转正式前（以顶层 requester_id 判断同一提交人）。
- 验证方式：independent_test（经 piling_batch 实体校验本人+草稿状态后流转）。

**AC-9 输入口径与空批次拒绝**
- 前置：submit 无附件或附件不含有效 PNG；cancel 携带 batch。
- 触发：operation=submit（0 张或全部非有效 PNG）；operation=cancel（携带 batch、无附件）。
- 预期：仅收 PNG；min_files=0 仅为无附件 cancel 保留；submit 由处理器校验 1–999 张有效 PNG，空批次或无有效 PNG 逐字返回「空批次或无有效 PNG 图片」且不产生批次；cancel 须携带 batch 且无附件。
- 验证方式：independent_test 反例断言（错误信息含短语原文，无实体写入）。

**AC-10 值规范化与空值口径**
- 前置：识别回执含带空格值、小写 kn、四个测量列带单位文本；个别字段或整图识别不出。
- 触发：规范化处理。
- 预期：去空格；kn 统一为 kN；installation_load/final_penetration/temp_comp_blow/set_last_10_blows 按带单位原样写入、不拆数值列、不做小数位归一；识别不出为空串；个别字段识别不出保留该行留空待核；整图识别不出保留一行整行标待核；不拒绝整批。
- 验证方式：independent_test 与结构检查（对照 expected 值 2300kN/33.5m/21mm/66mm）。

**AC-11 识别纪律与缩放容差**
- 前置：实现代码与运行回执可查。
- 触发：代码走查 + 任意尺寸（含缩放后）PNG 提交。
- 预期：识别一律经平台 material.process recognize（GLM-OCR，profile=local），领域包不自行实现或模拟识别；每图 9 个相对宽高比例区域（rect:[x,y,w,h]，0–1），图片缩放后仍识别有效；单次图数≤32 分批调用；回执 rect 数组转换为 box {x,y,w,h} 对象输出、file 从 0 起、识别不出 confidence=null；不假定任何固定格低置信。
- 验证方式：代码走查 + independent_test（box/file/null 结构断言）。

**AC-12 跨请求持久化**
- 前置：实体类型 piling_batch/piling_batch_sequence/piling_confirmation 已在包 entity_types 声明。
- 触发：跨请求、跨重启读取序号、批次与确认答复。
- 预期：同日序号计数器、批次状态、确认答复经六个命名实体操作（piling_batch_get/put、piling_batch_sequence_get/put、piling_confirmation_get/put）持久化到平台存储；同一提交人以顶层 requester_id 判断；created_at 为受理时刻 Unix 毫秒值；严禁存 worker 内存。
- 验证方式：代码走查 + independent_test（AC-5 重启场景佐证）。

**AC-13 Excel 日报与表头顺序**
- 前置：批次识别完成（draft 或 formal）。
- 触发：生成日报。
- 预期：经平台 sheet_write 生成 `pile-daily-<归属日期>-<批次序号>.xlsx`；九列固定表头按签署顺序：location of work、pilecap reference、Pile ID 1、Pile ID 2、Pile ID 3、installation load、final penetration、temp comp/blow、set/last 10 blows；每张记录一行、行号与图片序号一致（从 0 起）；确认前即可下载（未审核草稿）；material 效果直接取得 receipt.output.file_id，不另行编码。
- 验证方式：independent_test（material 回执断言）+ 结构检查。

**AC-14 页面与权限边界（平台承载）**
- 前置：服务注册成功。
- 触发：统一服务页面访问与操作。
- 预期：page=platform，平台按业务的 services 引用自动提供入口、总览与交互，包内无业务 entry/顶层 ui/页面代码；左侧原图逐值画框标置信度（待确认红框、已接纳绿框）、低置信格高亮可原地编辑；提交人权限：上传 PNG 批次、逐格确认、下载日报（含草稿）、撤销本人草稿批次；服务权限：recognize、sheet_write、query.domain.entity/domain.entity.put、query.workspace；未声明权限一律无权。
- 验证方式：候选核验 + 委托方构建（first_package businesses=1、has_ui=false）。

**AC-15 受管试装顺序（平台承载，研发自查配合）**
- 前置：候选交付通过 AC-1~AC-14 自查。
- 触发：同一隔离项目依次运行——正例 01（interactive，转 formal）→ 撤销反例（不产生批次）→ 回归第二次提交 02（静默，draft，低置信标「待人工复核」）。
- 预期：三步结果分别满足 AC-2/AC-3/AC-4；同日序号连续 01→02。
- 验证方式：平台受管试装回执；独立验证对正例九列逐字段比对真值。

**AC-16 结构检查清单（硬性契约项）**
- 前置：AC-2~AC-13 产出物就绪。
- 触发：结构检查执行（一次执行覆盖服务输出与交互数据全部结构项）。
- 预期：①answer_schema 为文本映射（values 为对象，键「行号:字段」、值为字符串）；②confidence 列表元素 {row,field,confidence,box,file}、confidence 类型 [number,null]、file 最小 0；③box 为 {x,y,w,h} 对象（由 recognize 回执 rect 数组转换）；④九列固定表头顺序正确；⑤值已规范化（去空格、kn→kN、测量列带单位原样）。
- 验证方式：independent_test（node_test）+ regression（`tests/package.test.mjs`）逐项断言；本条承接委托验收⑦结构检查。

## 异常与恢复

- **撤销异常**：批次不存在、非本人批次、已转正式或已作废 → 逐字「批次不存在或不可撤销」，不产生任何状态变化或批次。
- **空批次**：submit 空批次或无有效 PNG → 逐字「空批次或无有效 PNG 图片」，不产生批次。
- **识别缺值**：个别字段识别不出 → 该行留空标待核；整图识别不出 → 保留一行整行标待核；不拒绝整批，既有数据不受影响。
- **低置信**：interactive → 进入提交人本人逐格确认；none（静默）→ 照常写入标「待人工复核」。
- **重复提交/补正**：同一根桩补正后重交以最新一次为准，旧批次保留不改。
- **服务重启/执行中断**：同日序号与批次状态经平台领域实体持久化，重启不重置、不丢批次；一切拒绝路径不产生任何实体写入。

## 约束与未决问题

**约束（已签，逐字承接）**：
1. materials=[]：本请求不含业务原件、留验输入/答案、内部身份、本地路径、签署凭证、verification 或内部核验依据；已签契约与平台能力清单以系统附加内容为准。
2. 识别纪律：识别一律经平台 recognize；严禁自行实现或模拟识别；严禁把样例值硬编码或用人工答案补齐；不假定任何固定格低置信。
3. 输出契约硬性项：answer_schema 文本映射；confidence 元素 {row,field,confidence,box,file}、类型 [number,null]、file≥0；box 为 {x,y,w,h} 对象（rect 数组转换）。
4. 文件口径：min_files=0、max_files=999（下限仅为无附件 cancel 保留）；submit 校验 1–999 张有效 PNG；cancel 须携带 batch、无附件。
5. 持久化：跨请求业务状态必须经六个命名实体操作写入平台存储，严禁 worker 内存。
6. 阈值：>0.9 自动接纳；≤0.9 或识别不出进入逐格确认；静默照常写入标待复核；不拒绝整批。
7. 公开异常短语逐字：「批次不存在或不可撤销」「空批次或无有效 PNG 图片」。
8. 缩放容差：区域按相对宽高比例划定；缩放留验由委托方在全新隔离环境运行，材料不随本请求发送。
9. 权限最小声明；未声明一律无权。
10. 测试口径：independent_runner=node_test（JavaScript/Node.js）；regression 文件 `tests/package.test.mjs`（node_test，120s）；冻结的独立工作流断言不得修改；本地测试模拟实际回执，不伪造平台回执。

**未决问题**：无阻断性未决问题。若实施中发现真实 L0/L1 平台能力缺口，按流程回传确认（needs_input @question），在此之前不得自行造轮子或扩大权限声明。

## 下游分工（设计 / 规划 / 评审 / 测试）

- **设计（design / design_review）**：依据本 PRD 与已签 contract/blueprint 输出领域包设计：piling_batch/piling_batch_sequence/piling_confirmation 三实体 schema 与键设计、九个区域常量（相对宽高 0–1）、识别分批（≤32 图/次）与 rect→box 转换、规范化规则（去空格、kn→kN、测量列原样）、置信度策略与交互数据组织（rows/keys/cells/prefill）、六命名实体操作承载的状态机（draft/formal/voided、序号持久递增、本人撤销校验）、异常映射与逐字短语；明确 L0/L1 复用边界与最小权限声明；对 AC-1~AC-16 逐条给出设计落点。
- **规划（planning / plan_review）**：按蓝图领域增量拆分 Task；每个 Task 必须有独立可验证的产品增量，先证实原行为失败（Red）再实现、复测、合入；单点修复保持一个 Task；纯回归与合入后受管构建列作验收条件，不另建开发任务；任务验收统一引用本 PRD 的 AC 编号。
- **评审（review）**：对照冻结 user_request 与已签契约核对：命名与 schema 照抄一致性（AC-1）、九列/规范化/阈值/异常短语无缩水（AC-2~AC-10）、识别纪律与持久化（AC-11~AC-12）、复用不重复造轮子、权限最小声明、非目标未越界；评审口径与委托方构建核验一致。
- **测试（regression / independent / 试装）**：实现阶段维护 `tests/package.test.mjs`（node_test，120s）覆盖 AC-2~AC-4 回归与 AC-16 结构检查；独立测试按委托 verification 三用例与结构检查在隔离 Host 逐条运行（正例 expected 逐字相等、反例错误信息包含 reason 原文）；平台承载受管试装（AC-15）与独立验证，研发以自查配合；本地测试模拟实际回执（material/business 效果），不伪造平台回执。