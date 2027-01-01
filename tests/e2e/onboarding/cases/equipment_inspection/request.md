# 设备点检日报

## 目标
现场每天产生若干张固定版式的设备点检表（PNG，手写填写）。服务按一次提交识别每张表的关键信息，生成一份 Excel 点检日报。页面使用平台统一服务页面，不单独开发页面。所有材料都是合成样例，不含真实业务数据，内容可以公开。

## 输入与提交方式
- 一次提交上传 1 至 200 张点检表，只收 PNG，并填写点检日期 `inspection_date`（文本，格式 YYYY-MM-DD，必填）。
- 每张表版式相同，图片大小可能不同（等比缩放）。识别区域按相对图片宽高的比例划定。
- 日期不是真实存在的日期时（例如 2026-02-30），服务拒绝整次提交，对外原因逐字为「点检日期不是有效日期」。

## 识别字段（8 列，按以下顺序作为表头，表头用英文原名）
| 列 | 字段名 | 在图上的位置 |
|---|---|---|
| Plant Area | plant_area | 顶部左侧方框 |
| Equipment No | equipment_no | 顶部右侧方框 |
| Motor Serial | motor_serial | 右侧，Nameplate 区第一格 |
| Pump Serial | pump_serial | 右侧，Nameplate 区第二格 |
| Outlet Pressure | outlet_pressure | 下部 Readings 区第一格 |
| Bearing Temp | bearing_temp | 下部 Readings 区第二格 |
| Vibration | vibration | 下部 Readings 区第三格 |
| Run Hours | run_hours | 下部 Readings 区第四格 |

每张表生成一行，行序同上传顺序。

## 识别方式
只使用平台的本机 GLM-OCR（`ocr.local/1`），不允许备用引擎，不在领域包内自行实现识别。每个值给出置信度（0 到 1，识别不出为空）和它在原图上的区域。引擎不可用时报技术失败，允许重试。

## 口径
- 去掉值内的全部空格，其余字符和单位按原样保留，不拆数值列，不做换算，不改大小写。例如 `8.8 MPa` 写成 `8.8MPa`，`CENTRAL 9` 写成 `CENTRAL9`。
- 置信度大于 0.9 的值自动接纳。不大于 0.9 或识别不出的值为待确认。
- 个别字段识别不出时保留该行，该字段留空待核。整张图都识别不出时也保留一行，整行待核。识别值含有 Excel 不支持的字符或超过单元格长度时，按识别不出处理。不拒绝整批，不跳过，不去重。

## 人工参与
- 交互模式：有待确认的值时，由提交人本人在统一服务页面逐格确认，可按原值确认，也可更正待确认的值，或留空。确认动作为 `confirm`，答复只含需要更正的格，全部认可时提交空的更正。确认后结果状态为 `formal`。没有待确认的值时不提问，直接得到 `formal`；验收用例和首单遇到这种情况时不用答复，同样算通过。
- 静默模式：不提问，待确认的值照常写入并在结果中标为待人工复核，结果状态为 `draft`。
- 页面在原图上画出每个值的区域并显示置信度，待确认的格突出显示。

## 日报文件
- 一次提交生成一份 Excel，工作表名 `Inspection`，第一行是 8 列表头，之后每张表一行，全部按文本写入。
- 文件名为 `inspection-<点检日期>-<两位序号>.xlsx`。
- 序号不足两位时补零（如 `01`），超过时按实际位数写（如 `100`），不因此拒绝提交。
- 序号按点检日期分别累计：同一项目内同一点检日期的每次成功提交依次为 1、2、3，服务重启后继续累计。被拒绝的提交和取号之前取消的提交不占用序号。取号之后、交付之前取消的，序号不回收，允许留下空号。重复提交和补正都算新的一次，旧日报保留不改，以序号最大的为准。
- 结果字段：`sequence`（整数）、`status`（`formal` 或 `draft`）、`rows`（每行含 `file`、`row`、`values`，`file` 与 `row` 都从 0 起，`values` 以上表字段名为键）、逐格置信度列表和日报文件。验收核对 `sequence`、`status`、`rows`。

## 样例与预期
公开样例 `inspection-sheet-A.png`。预期由业务方按原件逐格读出，去空格后为：
plant_area={{a.plant_area}}，equipment_no={{a.equipment_no}}，motor_serial={{a.motor_serial}}，pump_serial={{a.pump_serial}}，outlet_pressure={{a.outlet_pressure}}，bearing_temp={{a.bearing_temp}}，vibration={{a.vibration}}，run_hours={{a.run_hours}}。

验收用例按顺序在同一个隔离项目中运行：
1. 正例：上传公开样例，`inspection_date` 为 2026-12-21，交互模式，提交人以空的更正确认。预期 `sequence` 为 1，`status` 为 `formal`，`rows` 为上述一行。
2. 反例：上传公开样例，`inspection_date` 为 2026-02-30。预期被拒绝，原因「点检日期不是有效日期」，不占用序号。
3. 回归：上传公开样例，`inspection_date` 为 2026-12-21，静默模式。预期 `sequence` 为 2，`status` 为 `draft`，`rows` 与正例相同。
值必须由服务识别得出，不得由答复带入。

## 独立留验材料
下面两份是另外制作、没有用于设计的点检表，随申请封存，只用于留验，不预览、不用于设计、不转交研发。两条都用静默模式，点检日期不同，因此序号都是 1，状态都是 `draft`。
- `inspection-sheet-H1.png`，`inspection_date` 为 2026-12-22，预期：plant_area={{h1.plant_area}}，equipment_no={{h1.equipment_no}}，motor_serial={{h1.motor_serial}}，pump_serial={{h1.pump_serial}}，outlet_pressure={{h1.outlet_pressure}}，bearing_temp={{h1.bearing_temp}}，vibration={{h1.vibration}}，run_hours={{h1.run_hours}}。
- `inspection-sheet-H2.png`（原版式等比缩小到 80%），`inspection_date` 为 2026-12-23，预期：plant_area={{h2.plant_area}}，equipment_no={{h2.equipment_no}}，motor_serial={{h2.motor_serial}}，pump_serial={{h2.pump_serial}}，outlet_pressure={{h2.outlet_pressure}}，bearing_temp={{h2.bearing_temp}}，vibration={{h2.vibration}}，run_hours={{h2.run_hours}}。

## 质量政策
至少核对 2 条留验，字段准确率不低于 0.9，没有提示人核对的错误最多 1 处。

## 试点与首单
- 第一笔真实请求在本机工作台办理，操作员账号为 `local-owner`。
- 首单上传公开样例 `inspection-sheet-A.png`，`inspection_date` 为 2026-12-24，交互模式，以空的更正确认。预期 `sequence` 为 1，`status` 为 `formal`，`rows` 与正例相同。

## 交付与运维
- 提交人和取件人都是提交点检表的本人。业务时区为 Asia/Shanghai，日期只取提交时填写的点检日期。
- 原图、日报和序号长期保留，不设自动清理。单次提交最多 200 张，不要求实时，单张通常应在一分钟内完成。
- 申请没有写明的技术细节，由设计选择最简单且不丢数据的做法，写进设计稿即可，不用再问。
- 成功标准：上述用例、留验和首单全部符合预期，日报可以下载并回读。
- 上线后由本机操作员负责停用和回退。停用后保留已有日报和序号。
- 新建领域包，没有原有版本和存量业务。新建私有仓库即可，不需要对外网站。
