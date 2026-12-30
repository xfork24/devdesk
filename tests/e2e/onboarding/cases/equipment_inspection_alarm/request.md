# 点检日报增加振动报警

## 目标
修改已上线的设备点检日报服务，在日报最后多写一列，标出振动超限的设备。这一列由服务计算，不在点检表上。这是对原有业务的修改，不新增业务，不新增服务。所有材料都是合成样例，不含真实业务数据，内容可以公开。

## 要改的内容
- 日报在 `Lube Level` 之后增加第 10 列，表头 `Vibration Alarm`，字段名 `vibration_alarm`，文本。结果字段 `rows` 的 `values` 同样增加这个字段。
- 取值按确认后的 `vibration` 计算：数值大于 2.8 时为「是」，不大于 2.8 时为「否」。`vibration` 的格式是一个不带正负号的十进制数后面跟 `mm/s`，例如 `3.4mm/s`。留空或不是这个格式时，`vibration_alarm` 为空文本，该行照常保留。
- 这一列没有置信度，不进入逐格置信度列表，也不需要人确认或更正。提交人更正了 `vibration` 时，按更正后的值重新计算。

## 不变的内容
- 识别字段（9 个，最后一个为 `lube_level`）、图上位置、输入、提交方式、两种交付方式、识别引擎、确认方式、日期校验、文件名、`report_name`、工作表名和序号规则都不变，以原服务已签的契约为准。
- 已生成的日报原样保留，不补列，不重算。新版沿用原来的序号继续累计。

## 样例与预期
公开样例 `inspection-sheet-D.png`。预期由业务方按原件逐格读出并计算，去空格后为：
plant_area={{d.plant_area}}，equipment_no={{d.equipment_no}}，motor_serial={{d.motor_serial}}，pump_serial={{d.pump_serial}}，outlet_pressure={{d.outlet_pressure}}，bearing_temp={{d.bearing_temp}}，vibration={{d.vibration}}，run_hours={{d.run_hours}}，lube_level={{d.lube_level}}，vibration_alarm={{d.vibration_alarm}}。

验收用例按顺序在同一个隔离项目中运行，核对 `sequence`、`status`、`rows` 和 `report_name`：
1. 正例：上传公开样例，`inspection_date` 为 2026-12-21，交互模式，提交人以空的更正确认。预期 `sequence` 为 1，`status` 为 `formal`，`rows` 为上述一行，`report_name` 为 `20261221-inspection-001.xlsx`。
2. 反例：上传公开样例，`inspection_date` 为 2026-02-30。预期被拒绝，原因「点检日期不是有效日期」，不占用序号。
3. 回归：上传公开样例，`inspection_date` 为 2026-12-21，静默模式。预期 `sequence` 为 2，`status` 为 `draft`，`rows` 与正例相同，`report_name` 为 `20261221-inspection-002.xlsx`。
值必须由服务识别或计算得出，不得由答复带入。恰好等于 2.8、留空和格式不符三种情形由研发用合成数据测试。

## 独立留验材料
下面两份是另外制作、没有用于设计的点检表，随申请封存，只用于留验，不预览、不用于设计、不转交研发。两条都用静默模式，点检日期不同，因此序号都是 1，状态都是 `draft`。
- `inspection-sheet-H7.png`，`inspection_date` 为 2026-12-22，`report_name` 预期为 `20261222-inspection-001.xlsx`，其余预期：plant_area={{h7.plant_area}}，equipment_no={{h7.equipment_no}}，motor_serial={{h7.motor_serial}}，pump_serial={{h7.pump_serial}}，outlet_pressure={{h7.outlet_pressure}}，bearing_temp={{h7.bearing_temp}}，vibration={{h7.vibration}}，run_hours={{h7.run_hours}}，lube_level={{h7.lube_level}}，vibration_alarm={{h7.vibration_alarm}}。
- `inspection-sheet-H8.png`（原版式等比缩小到 80%），`inspection_date` 为 2026-12-23，`report_name` 预期为 `20261223-inspection-001.xlsx`，其余预期：plant_area={{h8.plant_area}}，equipment_no={{h8.equipment_no}}，motor_serial={{h8.motor_serial}}，pump_serial={{h8.pump_serial}}，outlet_pressure={{h8.outlet_pressure}}，bearing_temp={{h8.bearing_temp}}，vibration={{h8.vibration}}，run_hours={{h8.run_hours}}，lube_level={{h8.lube_level}}，vibration_alarm={{h8.vibration_alarm}}。

## 质量政策
至少核对 2 条留验，字段准确率不低于 0.9，没有提示人核对的错误最多 1 处。

## 试点与首单
- 第一笔真实请求在本机工作台办理，操作员账号为 `local-owner`。
- 首单上传公开样例 `inspection-sheet-D.png`，`inspection_date` 为 2026-12-27，交互模式，以空的更正确认。这个日期以前没有提交过，预期 `sequence` 为 1，`status` 为 `formal`，`rows` 与正例相同，`report_name` 为 `20261227-inspection-001.xlsx`。

## 交付与运维
- 在原仓库和原领域包上修改，发布为新版本，替换现用版本。原有服务标识不变。
- 上线后由本机操作员负责停用和回退。回退到上一版本时，已有日报和序号都保留。
- 成功标准：上述用例、留验和首单全部符合预期，日报可以下载并回读，表头为 10 列。
