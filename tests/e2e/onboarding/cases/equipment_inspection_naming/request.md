# 点检日报调整文件名

## 目标
修改已上线的设备点检日报服务，只调整日报的文件命名，便于按日期排序归档。这是对原有业务的修改，不新增业务，不新增服务。所有材料都是合成样例，不含真实业务数据，内容可以公开。

## 要改的内容
- 文件名由 `inspection-<点检日期>-<两位序号>.xlsx` 改为 `<八位点检日期>-inspection-<三位序号>.xlsx`。八位日期不含连字符，序号不足三位时前面补 0。例如点检日期 2026-12-21 的第 1 份为 `20261221-inspection-001.xlsx`。
- 序号不足三位时补零（如 `001`），超过时按实际位数写（如 `1000`），不因此拒绝提交。
- 结果增加文本字段 `report_name`，值为本次日报的文件名，与下载到的文件名完全一致。

## 不变的内容
- 识别字段（9 个，最后一个为 `lube_level`）、表头、图上位置、输入、提交方式、两种交付方式、识别引擎、确认方式、日期校验、工作表名和序号规则都不变，以原服务已签的契约为准。
- `sequence` 仍是整数，不随文件名改变写法。
- 已生成的日报保留原文件名，不重命名。新版沿用原来的序号继续累计。

## 样例与预期
公开样例 `inspection-sheet-C.png`。预期由业务方按原件逐格读出，去空格后为：
plant_area={{c.plant_area}}，equipment_no={{c.equipment_no}}，motor_serial={{c.motor_serial}}，pump_serial={{c.pump_serial}}，outlet_pressure={{c.outlet_pressure}}，bearing_temp={{c.bearing_temp}}，vibration={{c.vibration}}，run_hours={{c.run_hours}}，lube_level={{c.lube_level}}。

验收用例按顺序在同一个隔离项目中运行，核对 `sequence`、`status`、`rows` 和 `report_name`：
1. 正例：上传公开样例，`inspection_date` 为 2026-12-21，交互模式，提交人以空的更正确认。预期 `sequence` 为 1，`status` 为 `formal`，`rows` 为上述一行，`report_name` 为 `20261221-inspection-001.xlsx`。
2. 反例：上传公开样例，`inspection_date` 为 2026-02-30。预期被拒绝，原因「点检日期不是有效日期」，不占用序号。
3. 回归：上传公开样例，`inspection_date` 为 2026-12-21，静默模式。预期 `sequence` 为 2，`status` 为 `draft`，`rows` 与正例相同，`report_name` 为 `20261221-inspection-002.xlsx`。
值必须由服务识别得出，不得由答复带入。

## 独立留验材料
下面两份是另外制作、没有用于设计的点检表，随申请封存，只用于留验，不预览、不用于设计、不转交研发。两条都用静默模式，点检日期不同，因此序号都是 1，状态都是 `draft`。
- `inspection-sheet-H5.png`，`inspection_date` 为 2026-12-22，`report_name` 预期为 `20261222-inspection-001.xlsx`，其余预期：plant_area={{h5.plant_area}}，equipment_no={{h5.equipment_no}}，motor_serial={{h5.motor_serial}}，pump_serial={{h5.pump_serial}}，outlet_pressure={{h5.outlet_pressure}}，bearing_temp={{h5.bearing_temp}}，vibration={{h5.vibration}}，run_hours={{h5.run_hours}}，lube_level={{h5.lube_level}}。
- `inspection-sheet-H6.png`（原版式等比缩小到 80%），`inspection_date` 为 2026-12-23，`report_name` 预期为 `20261223-inspection-001.xlsx`，其余预期：plant_area={{h6.plant_area}}，equipment_no={{h6.equipment_no}}，motor_serial={{h6.motor_serial}}，pump_serial={{h6.pump_serial}}，outlet_pressure={{h6.outlet_pressure}}，bearing_temp={{h6.bearing_temp}}，vibration={{h6.vibration}}，run_hours={{h6.run_hours}}，lube_level={{h6.lube_level}}。

## 质量政策
至少核对 2 条留验，字段准确率不低于 0.9，没有提示人核对的错误最多 1 处。

## 试点与首单
- 第一笔真实请求在本机工作台办理，操作员账号为 `local-owner`。
- 首单上传公开样例 `inspection-sheet-C.png`，`inspection_date` 为 2026-12-26，交互模式，以空的更正确认。这个日期以前没有提交过，预期 `sequence` 为 1，`status` 为 `formal`，`rows` 与正例相同，`report_name` 为 `20261226-inspection-001.xlsx`。

## 交付与运维
- 在原仓库和原领域包上修改，发布为新版本，替换现用版本。原有服务标识不变。
- 上线后由本机操作员负责停用和回退。回退到上一版本时，已有日报和序号都保留。
- 申请没有写明的技术细节，由设计选择最简单且不丢数据的做法，写进设计稿即可，不用再问。
- 成功标准：上述用例、留验和首单全部符合预期，日报可以下载并回读，下载到的文件名与 `report_name` 一致。
