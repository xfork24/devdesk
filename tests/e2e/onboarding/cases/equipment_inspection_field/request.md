# 点检日报增加油位

## 目标
修改已上线的设备点检日报服务。现场换用了新版点检表，Readings 区最下面多了一格 Lube Level（油位）。服务要多识别这一格，并在日报中多写一列。这是对原有业务的修改，不新增业务，不新增服务。所有材料都是合成样例，不含真实业务数据，内容可以公开。

## 要改的内容
- 识别字段由 8 个增加到 9 个，新字段排在最后：表头 `Lube Level`，字段名 `lube_level`，在图上位于下部 Readings 区第五格，Run Hours 的正下方。
- 新字段的口径与其他字段相同：去掉值内的全部空格，单位按原样保留，不换算。例如 `62 mm` 写成 `62mm`。置信度、人工核对、标注区域和留空的规则也相同。
- 更正拒绝原因：现用版本返回的原因前面有内部编号，后面带着日期。日期无效时，对外原因只能是「点检日期不是有效日期」这几个字，前后都不加内容。
- 日报的表头和每一行都相应增加到 9 列。结果字段 `rows` 的 `values` 增加 `lube_level`，逐格置信度列表同样增加这一格。

## 不变的内容
- 原有 8 个字段的名称、顺序和图上位置不变，输入、提交方式、两种交付方式、识别引擎、确认方式、日期校验规则、文件名、工作表名和序号规则都不变，以原服务已签的契约为准。
- 启用新版后只提交新版点检表，旧版表不再提交，不需要识别表的版本。
- 已生成的日报和已用的序号原样保留，不补列，不重算。新版沿用原来的序号继续累计。

## 样例与预期
公开样例 `inspection-sheet-B.png` 是新版点检表。预期由业务方按原件逐格读出，去空格后为：
plant_area={{b.plant_area}}，equipment_no={{b.equipment_no}}，motor_serial={{b.motor_serial}}，pump_serial={{b.pump_serial}}，outlet_pressure={{b.outlet_pressure}}，bearing_temp={{b.bearing_temp}}，vibration={{b.vibration}}，run_hours={{b.run_hours}}，lube_level={{b.lube_level}}。

验收用例按顺序在同一个隔离项目中运行：
1. 正例：上传公开样例，`inspection_date` 为 2026-12-21，交互模式，提交人以空的更正确认。预期 `sequence` 为 1，`status` 为 `formal`，`rows` 为上述一行，含 `lube_level`。
2. 反例：上传公开样例，`inspection_date` 为 2026-02-30。预期被拒绝，对外原因逐字等于「点检日期不是有效日期」，不占用序号。
3. 回归：上传公开样例，`inspection_date` 为 2026-12-21，静默模式。预期 `sequence` 为 2，`status` 为 `draft`，`rows` 与正例相同。原有 8 个字段的值也在这一行里核对。
值必须由服务识别得出，不得由答复带入。

## 独立留验材料
下面两份是另外制作、没有用于设计的新版点检表，随申请封存，只用于留验，不预览、不用于设计、不转交研发。两条都用静默模式，点检日期不同，因此序号都是 1，状态都是 `draft`。
- `inspection-sheet-H3.png`，`inspection_date` 为 2026-12-22，预期：plant_area={{h3.plant_area}}，equipment_no={{h3.equipment_no}}，motor_serial={{h3.motor_serial}}，pump_serial={{h3.pump_serial}}，outlet_pressure={{h3.outlet_pressure}}，bearing_temp={{h3.bearing_temp}}，vibration={{h3.vibration}}，run_hours={{h3.run_hours}}，lube_level={{h3.lube_level}}。
- `inspection-sheet-H4.png`（原版式等比缩小到 80%），`inspection_date` 为 2026-12-23，预期：plant_area={{h4.plant_area}}，equipment_no={{h4.equipment_no}}，motor_serial={{h4.motor_serial}}，pump_serial={{h4.pump_serial}}，outlet_pressure={{h4.outlet_pressure}}，bearing_temp={{h4.bearing_temp}}，vibration={{h4.vibration}}，run_hours={{h4.run_hours}}，lube_level={{h4.lube_level}}。

## 质量政策
至少核对 2 条留验，字段准确率不低于 0.9，没有提示人核对的错误最多 1 处。

## 试点与首单
- 第一笔真实请求在本机工作台办理，操作员账号为 `local-owner`。
- 首单上传公开样例 `inspection-sheet-B.png`，`inspection_date` 为 2026-12-25，交互模式，以空的更正确认。这个日期以前没有提交过，预期 `sequence` 为 1，`status` 为 `formal`，`rows` 与正例相同。

## 交付与运维
- 在原仓库和原领域包上修改，发布为新版本，替换现用版本。原有服务标识不变。
- 上线后由本机操作员负责停用和回退。回退到上一版本时，已有日报和序号都保留。
- 成功标准：上述用例、留验和首单全部符合预期，日报可以下载并回读，表头为 9 列。
