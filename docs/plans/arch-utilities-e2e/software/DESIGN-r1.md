# arch-utilities 打桩日报领域包设计文档（piling-report v1）

**基线依据**：冻结 PRD（request_revision=1）；已签契约 arch-utilities.piling-report v1（service_schema / exceptions / requires_rpc / permissions 以系统附加 contract 为准）；蓝图 arch-utilities（mode=light，revision=1）领域增量 13 条；代码基线 commit `d1f943a41898d80ebb4366698b2bfd3fd737b2e2`——经实读核实为模板骨架：`domain.json`（顶层 id=arch-utilities）、`package.json`（devdesk-domain 脚本 + devDependencies 固定 @devdesk/domain-sdk 0.6.0，imports #shared/*）、托管回归入口 `tests/package.test.mjs`、`.gitignore`；无 services/shared/docs，无 node_modules。冻结测试配置：independent_runner=node_test，regression=`tests/package.test.mjs`（node_test，120s）。

## 架构边界

### 包结构与文件边界（domain-package-authoring 结构 v3，包根取「.」）

| 文件 | 职责 | 归属 |
|---|---|---|
| `domain.json` | 包清单：顶层 `id=arch-utilities`（等于 manifest_domain_id）、顶层 `title=arch-utilities`（package_title）；`entity_types=[piling_batch, piling_batch_sequence, piling_confirmation]`；`services` 只写 SDK 清单字段并照抄契约字段；`runtime.handlers` 每个键以 `arch-utilities.` 开头 | 改写模板（新建内容） |
| `services/piling-report/service.json` | 服务清单：id=arch-utilities.piling-report、title=piling-report（service_title）、version=1、handler 为字符串（填运行时处理器名 arch-utilities.piling-report）、internal 不为 true（写 false）；modes / input_schema / output_schema / materials / operations / min_files=0 / max_files=999 / interactions 凡契约 service_schema 出现的一律照抄、取值相同 | 新建 |
| `services/piling-report/src/handler.mjs` | 服务处理器：submit / cancel 两个批次动作的效果编排 | 新建 |
| `services/piling-report/fixtures/*.json` | verification 用例与结构检查的 service_step 回放夹具（托管入口自动发现） | 新建 |
| `shared/piling-core/src/index.mjs` | 无副作用纯函数库（经 package.json `#shared/*` 子路径引用） | 新建 |
| `tests/package.test.mjs` | 托管回归入口：由 devdesk-domain template upgrade 整份覆盖，保持原样不改；它自动逐个回放 fixtures 目录并按 Host 规则校验每步 effect | 既有文件，不修改 |

明确不做（承接 PRD 非目标）：不加业务 entry、顶层 ui、页面脚本或仅供页面使用的 RPC（page=platform，契约驱动）；不实现 OCR、Excel 编码、实体存储等平台能力；不写 required_skill_refs 之类自定义字段；不拆数值列、不做小数位归一。

### 模块职责与依赖方向

- **handler.mjs（编排层）**：输入校验 → 领域实体读写（六个命名实体操作）→ material 效果调用（recognize / sheet_write）→ 交互发起与作答应用 → 输出组装。只做编排与状态流转，不写领域规则。
- **shared/piling-core（领域规则层）**：九区域常量、rect→box 转换、值规范化、置信度评估（阈值 0.9）、交互数据组装（rows/keys/cells/prefill）、作答应用、报表文档组装、batch 序号解析。全部纯函数，可独立断言。
- **复用边界（不得重复造轮子）**：识别 = material.process recognize（平台 L1 GLM-OCR，profile=local，refs=builtin-tool-material-process:4），服务只组装 regions 与解析回执；报表 = material.process sheet_write，只组装 document.sheets；持久化 = 六个命名实体操作（state_get→query.domain.entity / state_put→domain.entity.put）；页面与提交人确认交互由平台统一服务页承载；工作台查询 query.workspace 仅平台侧使用，包内不新增 RPC。遇真实 L0/L1 缺口按流程回传确认，不自行造轮子。

### 并行切分边界（供规划拆 Task）

- 任务 A 契约骨架：domain.json / service.json / handler 可装载骨架 + 契约结构夹具（AC-1）。
- 任务 B 识别流水线：shared/piling-core 识别与规范化纯函数 + recognize 分批编排（AC-10、AC-11）。
- 任务 C 批次与持久化：三实体键设计、同日序号 CAS、撤销边界与空批次拒绝（AC-5、AC-8、AC-9、AC-12）。
- 任务 D 确认交互与输出：交互数据组装、作答应用、静默模式（AC-6、AC-7）。
- 任务 E 日报与回归收口：sheet_write 编排、fixtures 全量补齐、回归绿（AC-13、AC-16）。
- 文件边界：`shared/piling-core` 由 B/D/E 共同扩展需在任务说明中按子模块分段；fixtures 按用例分文件互不覆盖；`tests/package.test.mjs` 任何人不得改。

### 需保持不变的外部行为

全新包（first_package：businesses=1、has_ui=false），无旧业务行为需要保持；领域包扩展不得影响其他业务。

## 接口与数据

### 服务入口（契约照抄声明，不重述全文）

- 输入 input_schema：`operation ∈ {submit, cancel}`（默认 submit）；`batch`（cancel 必填，同日序号如 01、02；submit 时忽略）。附件口径：min_files=0 仅为无附件 cancel 保留；submit 由处理器校验 1–999 张有效 PNG，仅收 image/png（ui.files.accept=image/png）。
- 输出 output_schema：batch_id、biz_date、sequence、status（draft/formal/voided）、report_file、images、rows、confidence、pending 九字段照抄契约；rows.values 键为九列字段标识 `location_of_work / pilecap_reference / pile_id_1 / pile_id_2 / pile_id_3 / installation_load / final_penetration / temp_comp_blow / set_last_10_blows`。
- 交互：role=requester、actions=[confirm]、answer_schema 为文本映射 `{values: {行号:字段 → 更正文本}}`（只填需更正的格；空串=留空并标待人工复核）。
- 异常（逐字，且拒绝路径零写入）：「批次不存在或不可撤销」「空批次或无有效 PNG 图片」。
- 跨请求判定：以顶层 `requester_id` 判断同一提交人；`created_at` 取受理时刻 Unix 毫秒值。

### 识别调用（material 效果，不自行实现识别）

- 效果形如：{kind: material, operation: recognize, materials: [本批 PNG 文件引用], regions: [每图 9 个 {key, rect:[x,y,w,h]}]}。单次调用图数 ≤32，超出按图片分组切批；区域 key 以绝对图片序号为前缀（形如 f0:location_of_work），跨批可对齐回执。
- rect 为相对原图宽高的比例（0–1），天然适应缩放；区域按公开合成样例版式定义：顶部两列（location of work、pilecap reference）、右侧一列（Pile ID 1–3 上下排列）、中下部四个测量列。初值常量如下（实现阶段以公开样例校准数值，属非阻断校准项；识别值仍全部来自平台 recognize，不是硬编码样例值）：

| field | rect [x, y, w, h] |
|---|---|
| location_of_work | [0.06, 0.10, 0.30, 0.06] |
| pilecap_reference | [0.40, 0.10, 0.26, 0.06] |
| pile_id_1 | [0.72, 0.14, 0.24, 0.06] |
| pile_id_2 | [0.72, 0.22, 0.24, 0.06] |
| pile_id_3 | [0.72, 0.30, 0.24, 0.06] |
| installation_load | [0.10, 0.52, 0.18, 0.22] |
| final_penetration | [0.32, 0.52, 0.18, 0.22] |
| temp_comp_blow | [0.54, 0.52, 0.18, 0.22] |
| set_last_10_blows | [0.76, 0.52, 0.18, 0.22] |

- 回执：逐区域返回 text 与 confidence（识别不出 confidence=null）；`rect` 数组直接转换为 box={x,y,w,h} 对象输出，file 从 0 起。不假定任何固定格低置信。

### 效果协议与数据约束

- 实体读：{kind: business, operation: piling_batch_get | piling_batch_sequence_get | piling_confirmation_get, key} → 回执 {key, revision, data}，无记录时 revision=0、data 为空。
- 实体写：{kind: business, operation: piling_batch_put | piling_batch_sequence_put | piling_confirmation_put, key, expected_revision, data}（乐观锁；冲突必须重读重算后重试）。
- 报表：{kind: material, operation: sheet_write, filename: pile-daily-<归属日期>-<两位序号>.xlsx, document: {sheets: [...]}} → 直接取 receipt.output.file_id，不另行编码。
- worker 自产文件 {kind: file, name, content_base64|content} 本设计不使用（日报一律走 sheet_write）；complete.files 只放本请求已生成的文件 id。
- 交互发起：requester confirm 效果的 data 含 rows（各行当前值）、keys（待确认格：{key: 行号:字段, current, confidence, box, file}）、cells（全部格的置信度与框）、prefill（符合 answer_schema 的预填答复——各待确认格当前识别值，供人逐项修改后确认）。

### 领域实体与键设计（entity_types 三类）

| 实体 | key | data |
|---|---|---|
| piling_batch_sequence | `seq`（单键） | {biz_date, last_sequence} |
| piling_batch | `batch:<biz_date>:<NN>`（NN 为两位序号） | {batch_id, requester_id, biz_date, sequence, status, created_at, images:[{file,name}], rows:[{row,file,values}], confidence:[{row,field,confidence,box,file}], pending:[{row,field}], report_file, report_file_id} |
| piling_confirmation | `confirm:<batch_id>` | {batch_id, asked_at, answer:{values} 或空, answered_by, answered_at} |

- batch_id = `piling-<biz_date>-<NN>`（平台生成的批次唯一标识，确定性、可追溯、同批次内唯一）。
- 行对象（D02.row）与日报文件对象（D02.report）作为批次实体的内嵌结构，不单独建实体（取舍见「方案取舍」）。
- 撤销定位：cancel 输入仅有序号，按受理日归属日定位 `batch:<biz_date>:<NN>`，与「同日序号」口径一致；跨日历史草稿撤销不在本版支持（返回公开短语、无状态变化，见方案取舍）。

### 日报文档结构（D09.report-spec）

`document.sheets[0].rows`：首行固定九列表头，按签署顺序：location of work、pilecap reference、Pile ID 1、Pile ID 2、Pile ID 3、installation load、final penetration、temp comp/blow、set/last 10 blows；其后每张图片一行，行序=图片序号（从 0 起），单元格=规范化后的九列值（识别不出为空串）。

### submit 处理器编排（效果序列）

1. 输入校验：附件 1–999 张且为有效 PNG，否则逐字「空批次或无有效 PNG 图片」（此时零实体写入）。
2. 序号分配：读 `seq` → 同日取 last_sequence+1、跨日重置 1 → CAS 写 {biz_date, last_sequence}；revision 冲突重读重试（有界）。
3. 批次登记：写 `batch:<biz_date>:<NN>` draft 骨架（batch_id、requester_id、biz_date、sequence、created_at、images、status=draft）。
4. 区域识别：recognize 分批调用 → shared/piling-core 组装 rows（规范化）、confidence（box/file/null 口径）、pending（confidence>0.9 自动接纳；≤0.9 或 null 进 pending）。
5. 识别结果落实体：批次 put 更新 rows/confidence/pending。
6. 日报草稿：sheet_write 生成（确认前即可下载的未审核草稿）→ put report_file / report_file_id。
7. 收口分支：
   - pending 为空 → put status=formal → 输出结果（全部高置信自动完成，不打扰人）。
   - pending 非空且 interactive → 发起 requester confirm（data：rows/keys/cells/prefill）→ 平台回传答复按 answer_schema 解析并应用（规则见下）→ 必要时以同文件名重写日报 → put status=formal → 写 piling_confirmation 留痕 → 输出结果。
   - pending 非空且静默（interaction_mode=none，由平台注入）→ 不发起确认，put 保持 status=draft，低置信值照常写入并以 pending 清单标「待人工复核」→ 输出结果（不拒绝整批）。

### cancel 处理器编排

1. 解析 batch（01→1；缺失或非法 → 逐字「批次不存在或不可撤销」，零写入）；归属日取受理日。
2. 读 `batch:<biz_date>:<NN>`：不存在 / requester_id 不等（非本人）/ status ≠ draft（已转正式或已作废）→ 逐字「批次不存在或不可撤销」，零写入。
3. 校验通过 → put status=voided（其余字段原样保留）→ 返回撤销后批次摘要。

### 作答应用规则（applyAnswer，仅应用需更正的格）

- 提及且值非空串 → 覆盖 rows[row].values[field]，移出 pending。
- 提及且空串 → 该格值置空并保留 pending 标记（待人工复核）。
- 未提及的待确认格（含空映射作答）→ 认可当前识别值、不覆盖任何识别值，移出 pending。
- 应用后 rows 内容实际发生变化（更正或留空置空）→ 以同文件名重写日报（一次提交仍=一份 Excel）。

### 错误处理与向后兼容

异常只使用两个公开短语（逐字）；一切拒绝路径先校验后写、不产生实体写入或批次。新建包无向后兼容负担；后续服务演进须保持 input/output/answer_schema 兼容并升 version。

## 状态与不变量

### 批次状态机（D05.state）

- draft → formal：提交人逐格确认完成，或全部高置信自动接纳；
- draft → voided：本人撤销（仅限转正式前）；
- formal / voided：终态，不可撤销；静默模式停留 draft。
- 同一根桩补正重交以最新序号批次为准，旧批次保留不改、不合并。

### 不变量清单（实现与测试须始终维护）

1. 同日序号从 1 起单调递增、经实体 CAS 持久，服务重启不重置；同日多次提交互不合并。
2. 一次 submit = 一个批次 = 一份 Excel；行号=图片序号（从 0 起），每图恰一行九列。
3. 拒绝路径零写入：两个公开短语返回时不产生任何实体写或批次。
4. confidence 每行恰 9 条，元素 {row, field, confidence, box, file}；confidence 类型为 number 或 null；box 为 {x,y,w,h} 对象（由 recognize 回执 rect 数组转换）；file ≥ 0。
5. 值规范化：去掉值内空格；单位词 kn（不分大小写）统一为 kN；四个测量列按带单位的原样文本写入，不拆数值列、不做小数位归一；识别不出=空串。
6. 撤销仅限本人（requester_id 相等）且仅限 draft。
7. 跨请求业务状态（同日序号、draft/formal/voided、确认答复）只存在于三实体，严禁 worker 内存。
8. 作答人与作答时间由平台记录；批次实体仅存答复内容与时间戳。

### 纯函数关键映射（无持久状态）

normalizeValue(field, raw) → string；(识别回执, files) → (rows, confidence, pending)；(rows, confidence, pending) → {rows, keys, cells, prefill}；(rows, pending, answer) → (rows', pending', changed)；(rows) → {sheets:[{rows:[九表头 + 每图一行]}]}；parseBatchRef(01) → 1。

## 故障与恢复

- **序号 CAS 冲突（并发提交）**：重读-重算-重试（有界）；key 含日期与序号保证唯一，不产生重复批次。
- **识别部分失败**：识别不出（confidence=null）→ 该格空串并进 pending；个别字段失败该行留空待核、整图失败保留一行整行待核；均不拒绝整批，既有数据不受影响。
- **执行中断与恢复点**：效果由平台按 service_step 回执驱动；批次实体是恢复点——draft 登记后任一步中断，重启后批次以已落实体状态存在（draft 可下载、可被本人撤销）。极端中断（序号 CAS 成功而批次 put 之前）会留下序号空洞：序号仍单调递增，不违反不变量；恢复策略为优先补齐批次 put，不可恢复时空洞保留。
- **sheet_write 失败**：批次已登记（draft）为既成事实，report_file 未落地时重试生成；确认作答导致值变化时以同文件名重写覆盖，最终以回执 file_id 更新批次。
- **重复提交/补正**：不做幂等合并，每次 submit 均为新批次（新序号），以最新一次为准。
- **服务重启**：无 worker 内存状态，全部从平台实体恢复，对既有数据无破坏。

## 方案取舍

1. **语言与运行器**：冻结 JavaScript/Node.js（node_test），无选择余地；handler 与 shared 均为 ESM（经 package.json `#shared/*` 子路径导入）。
2. **批次键按日期前缀、cancel 按受理日定位**：实体操作仅支持按 key 读取、无枚举查询；批次归属日=提交日、序号语义=同日序号，故 cancel 以受理日定位。已知局限：跨日撤销历史草稿不支持（返回公开短语、无状态变化）；如需支持须平台提供按属性查询能力，属 L0/L1 缺口回传确认，不在本版造轮子。
3. **行/日报内嵌而非独立实体**：减少写放大与跨实体一致性负担；D02.row、D02.report 以结构定义承接。代价是单批次实体较大（≤999 行），在契约上限内可接受。
4. **确认应用语义**：未提及=认可并移出 pending、空串=留空并保留标记——由 output_schema 的 pending 定义与首单空映射口径推导，夹具固定该口径以便评审与独立测试同口径核验。
5. **区域常量初值**：按公开合成样例版式给出（见接口与数据），实现阶段可用样例微调数值；属校准常量而非业务硬编码——识别值一律来自平台 recognize，严禁硬编码样例值或用人工答案补齐。
6. **SDK 装配细节**：runtime.handlers 值结构、service.json 扩展字段、fixtures 的 service_step 具体 schema 以 @devdesk/domain-sdk 0.6.0 模板与 devdesk-domain check 校验为准，实现期对齐；本设计锁定的是契约字段内容与编排语义，不虚构 SDK 内部字段。
7. **风险与待拍板（均非阻断）**：GLM-OCR 手写识别质量由平台引擎决定（profile=local），本设计不设兜底识别；biz_date 由受理时刻派生，时区口径在夹具中以固定 created_at 保证确定性，实现取平台时间函数并保持一致。

## 验证与演进

### AC 映射（需求 → 设计落点 → 验证方式）

| AC | 设计落点 | 验证 |
|---|---|---|
| AC-1 契约与命名一致 | domain.json / service.json 照抄契约字段与签署命名 | 结构夹具 + devdesk-domain check + 委托方构建逐字段比对 |
| AC-2 正例空映射转 formal | submit 编排 1–7 + applyAnswer | fixtures 正例 + 独立测试（隔离 Host，result_fields 逐字比对） |
| AC-3 撤销反例逐字拒绝 | cancel 编排 1–2 | fixtures 反例 + 独立测试（错误信息含短语原文） |
| AC-4 / AC-7 同日递增 + 静默草稿 | 序号 CAS + 静默分支 | fixtures 回归用例（同日第二次提交，sequence=2、status=draft） |
| AC-5 序号持久 / 重启不重置 | seq 实体 + 恢复点设计 | fixtures（重启=新回放会话续读实体）+ 独立测试 |
| AC-6 置信度策略与逐格确认 | evaluatePending + 交互数据组装 | fixtures（含作答模拟与 keys/cells/prefill 结构断言） |
| AC-8 撤销边界 | cancel 校验矩阵（本人 draft / formal / 非本人 / 已作废 / 不存在） | fixtures |
| AC-9 空批次拒绝 | submit 编排 1 | fixtures 反例（短语 + 零实体写入断言） |
| AC-10 值规范化与空值口径 | normalizeValue | shared 纯函数断言 + 正例 expected 值（2300kN/33.5m/21mm/66mm） |
| AC-11 识别纪律与缩放容差 | recognize 编排 + 相对比例区域 + rect→box | 代码走查 + box/file/null 结构断言 |
| AC-12 跨请求持久化 | 三实体六操作编排 | 代码走查（无内存态）+ fixtures effect 断言 |
| AC-13 日报与表头顺序 | buildReportDocument + sheet_write | fixtures material 回执断言 + 表头顺序断言 |
| AC-14 页面与权限边界 | 包内零 UI/entry；materials=[recognize, sheet_write] 最小声明 | 候选核验 + 委托方构建（businesses=1、has_ui=false） |
| AC-15 受管试装顺序 | 平台承载（正例 01 → 撤销反例 → 静默回归 02） | 平台受管试装回执，研发自查配合 |
| AC-16 结构检查清单 | 不变量 4/5 + 输出与交互 schema | independent_test + regression 逐项断言 |

### 回归入口与运行环境就绪核查

- **入口**：冻结 regression=`tests/package.test.mjs`（runner=node_test，timeout 120s）。该文件为托管模板：经 `@devdesk/domain-sdk/testing` 的 runPackageFixtures 自动回放 services/piling-report/fixtures/*.json，源码与链接产物各跑一遍，并按 Host 规则校验每一步 effect。实现不改该入口与冻结断言，回归覆盖通过新增 fixture 文件交付（入口自动发现），同时满足 PRD「由实现阶段维护回归」与文件头「不要手改」。
- **依赖**：@devdesk/domain-sdk 版本固定于 package.json devDependencies（0.6.0，固定来源）；基线无 node_modules 且被 .gitignore 排除，隔离容器必须安装。可执行前置方案：实现阶段首步按平台 workspace_policy 以配置的包管理路径安装依赖（npm install --prefix 指向 DEVDESK_RUNTIME_DIR/node，不装入源码目录与 Git），测试进程经托管入口支持的 DEVDESK_SDK_TESTING 环境变量或受管脚本 devdesk-domain test . 解析 SDK——两条路径均有明确容器内可见地址；实现首步以一次可装载的空跑核验真实注入方式并留痕，若两条路径均不可用则属环境故障，如实上报而非伪造成断言失败。
- **镜像与网络**：运行镜像 pi 1.6.0（sha256:02dee4be…，linux/aarch64），node_test 为冻结运行器；沙箱网络策略启用（覆盖 npm 安装所需）。测试期无需其他外部网络：recognize / sheet_write 在夹具中按 service_step 协议以模拟回执驱动，真实回执仅出现在平台候选核验与受管试装。无浏览器、字体或宿主机绝对路径依赖；临时文件写系统临时目录。
- **现有回归**：baseline_regression（平台受管）在基线上运行中，其配方与结果以平台回执为准；设计阶段不虚构其结果，规划阶段引用其已执行凭据。
- **本地口径**：本地测试模拟实际回执（material / business / 交互效果），不伪造平台回执；夹具中的识别文本是测试数据，生产代码不硬编码任何样例值、不用人工答案补齐。

### 测试策略与 Red/Green

- fixtures 按用例分文件：正例（AC-2）、撤销反例（AC-3）、同日静默回归（AC-4/AC-7）、撤销边界矩阵（AC-8）、空批次（AC-9）、规范化与结构检查（AC-10/AC-16）、确认交互与静默 pending（AC-6）；夹具内固定 created_at 与识别回执，保证 sequence=1/2、biz_date 与文件名确定性。
- Red 纪律：每个任务先交付最小可装载实现与断言夹具，使夹具产生**真实业务断言失败**（如 status/rows/短语不符）而非装载错误，再补齐实现转绿；冻结的独立工作流断言不得修改。
- 独立测试（平台承载）：委托 verification 三用例在隔离 Host 逐条运行——正例 expected 逐字相等（sequence=1、status=formal、rows 九列）、反例错误信息包含「批次不存在或不可撤销」原文、回归 sequence=2 / status=draft；结构检查按 AC-16 清单（answer_schema 文本映射、confidence 元素与类型、box 对象、九列表头顺序、值规范化）。

### 本轮必做与后续演进

- 必做：AC-1~AC-16 对应夹具与结构检查全部通过、候选核验与受管试装（AC-15）通过、项目回归绿（tests/package.test.mjs，node_test，120s）。
- 后续演进项（本轮明确不做）：跨日历史草稿撤销（依赖按属性查询的平台能力）、批次列表查询服务、多页版式适配——均不属本次委托范围，列为可选演进，不另立验收。
