# 材料处理：表单、明细与核算

本页说明 `material.process` 的表单定位（`layout`、`extract`）、置信度校准、变长明细和多表核算。文档与表格的基础操作见[文档、图像与 Excel](office-materials.md)，识别引擎见 [OCR](ocr.md)。这些操作由开发 Host 提供，集群运行时目前只支持 `recognize` 和 `sheet_write`。

新工作流和 Agent 绑定 [`builtin-tool-material-process:6`](../../kernel/core/tools/builtin-tool-material-process-v6.json)。修订 6 与修订 5 的参数相同，补充了各操作的文件数说明。修订 5 的操作与修订 4 相同，只收紧了 `materials` 的写法：每项要么只写短引用 `{"ref": "..."}`，要么写 `material_id` 和 `sha256`，两种写法不能混用。`render` 只接受完整引用。已绑定修订 4 的包继续可用。

工作台在领域清单声明 `material.process`。Host 负责项目、授权、原件和命令回执，处理在隔离进程中进行。字段名、单位、阈值和签署人由领域决定。

## 查询目标环境

先发送 `document_capabilities` 和 `ocr_options`，两者都用空材料数组。需要 `material_version >= 4` 和对应的 `operations`、`report_versions`。PDF 还要看 `pdf` 下的本机组件。项目校准表有独立的 `calibration_version`。能力查询不识别文件，也不计费。不要用 Host 版本号判断能力，同一版本号可能对应不同构建。

所有 RPC 请求包含项目编号、独立的 `command_id`、操作和封存引用数组。重放须使用同一组输入。工作流由 Host 派生命令编号，识别、渲染页和定位操作会返回该编号。Web 调用方使用自己传入的编号。保存每一步的编号，不要自行拼接前序回执。`layout` 和 `extract` 只接受能核对操作种类、项目、原件、修订、摘要和结果完整性的回执，缺少这些证据的旧识别结果需要重新识别。

## 固定表单

假设 `call` 已绑定项目和领域代次，`pin` 是已封存的单帧图片，`ocr` 包含已授权的 `profile` 和 `policy_revision`。下面展示一张收货单如何读取数量。

```js
const request = (operation, command_id, extra) =>
  call("material.process", { operation, command_id, materials: [pin], ...extra })
const ids = Array.from({length: 4}, () => crypto.randomUUID())
await request("recognize", ids[0], { ocr })
const layout = await request("layout", ids[1], {
  document: {
    ocr_command: ids[0],
    templates: [{
      id: "slip", mode: "frame", anchors: ["Goods receipt"],
      regions: [{ key: "qty", rect: [0.6, 0.2, 0.25, 0.07] }]
    }]
  }
})
if (!layout.matched) throw Error(layout.issue)
const regions = layout.regions.map(({key, rect}) => ({key, rect}))
await request("recognize", ids[2], { ocr, regions })
const result = await request("extract", ids[3], {
  document: {
    layout_command: ids[1], ocr_command: ids[2],
    fields: [{key: "qty", type: "integer"}]
  }
})
```

- 候选版面 1–16 个，每个声明 1–12 个区域。锚点全中且不命中排除词才匹配。可声明 `aliases` 做单字符替换，原文保持不变。版式多解、识别冲突、边界不可靠或区域越界都停止自动定位。
- `mode` 可选完整边框 `frame`、上下横线 `horizontal` 或页面坐标 `page`。矩形采用左、上、宽、高，数值归一至 0–1。`reference` 是模板中印刷框所在的矩形，`aspect` 给出框的宽高比范围。已知方向可传 `rotation` 为 0、90、180 或 270。人工定位可传从内容左上角开始的顺时针 `quad`，四角已包含方向。
- 候选包含原值 `raw`、类型、规范化值 `value`、可选疑点和来源。来源保留模板编号、帧、四角、实际矩形和命令编号。不同原件、字段集合或矩形不匹配会被拒绝。图片原始方向由 EXIF 校正。分区识别使用四角的外接矩形，严重倾斜可先通过 `image_transform` 校正并保留变换。
- 对照原件复核时同时看分值、`issue`、候选分歧和业务校验。领域保存机器候选及人工决定，续跑使用冻结的识别方案与阈值。单个候选通过不代表业务流程已审批。

## 校准与盲测

在离线环境运行 `node sdk/domain/cli/devdesk-domain.mjs process-materials labels.json`。输入包含 `operation: "calibrate"`、`samples`、可选的 `min_samples` 和 `threshold`。训练不通过项目 RPC 执行。每条标注需包含以下内容。

| 字段 | 含义 |
|---|---|
| `original_sha256`、`key`、`split` | 原件摘要、字段、train 或 test。所有派生裁剪沿用同一原件摘要。禁止跨集复用或同组重复标注 |
| `engine`、`provider`、`model`、`revision`、`confidence_source` | 取自引擎候选，修订使用字符串。视觉模型自评与引擎分、词级最低分单独统计 |
| `language`、`script`、`field_type` | 与运行请求一致的语言、书写类型和字段类型。可另给 `layout` 拆分盲测统计 |
| `confidence`、`correct`、`eligible` | 0–1 原始分或 null、独立核对的布尔标签、是否通过评分以外的条件。最后一项默认 true |

按上述维度将原始分划为十段，1.0 落在最后一段。各段至少要有 30 份独立训练原件才发布经验正确率，可调整下限，最小为 2。盲测按组报告样本数、缺分、满分错误示例、每段正确率、原始分与校准分的覆盖、复核量及误放率。无自动通过时误放率为空。校准表不能替代独立业务留样。

管理员检查适用范围后，将输出的 `table` 放在 [OCR 配置](ocr.md) 的 `projects[项目编号].calibration`，保留原有 `profiles`。选择校准时在 `recognize` 请求中同时传 `ocr` 与 `calibration`。例如下面的 `version` 取自当前项目的能力查询。

```js
const calibration = {
  version: options.calibration_version,
  language: "en", script: "handwritten", fields: {qty: "number"}
}
```

`fields` 必须覆盖当次所有区域。未选择时沿用原始分。选择后保留 `confidence`、`confidence_source` 和每个候选的 `calibrated_confidence`。缺少原始分、分段样本不足或引擎修订变化时，校准分为空，转人工复核。授权或表版本漂移会拒绝旧选择。仅按未舍入的有效分值和领域阈值比较，等于阈值也达标。

## 变长明细与混排 PDF

`extract` 一次读取一份原件。下例为请求中的 `document`。

```json
{
  "fields": [{"key": "number", "label": "编号"}],
  "table": {
    "columns": [
      {"key": "sku", "label": "物料"},
      {"key": "received", "label": "实收", "type": "number"}
    ],
    "continue_rows": true
  },
  "offset": 0,
  "size": 50
}
```

- 读取 XLSX 时用 `sheet` 指定工作表。DOCX 保存部件、段落或表格行列。CSV、TXT、MD 和 PDF 文本支持逗号、制表符、竖线、分号或 `spaces`（连续至少两个空白）。字段类型为 text、integer、number、date。表头前可识别相邻的标签和值，或同一单元格内的冒号标签。
- 相同表头能重复出现。跨页续行仅在明确启用且相邻两页的字段恰好互补、下一页缺首列时合并。隐藏行、公式、合并单元格、模糊表头或列数异常需核对。数值 0 与空值分别保留。
- 图片传 `ocr_command` 引用整图识别。扫描 PDF 先用 `pdf_render` 完整渲染目标页，再显式对返回图片执行项目授权的 `recognize`，填入 `scans: [{page, render_command, ocr_command}]`。Host 核对 PDF、页码、整页渲染、图片及识别回执。未指定的页优先读取原生文字，缺失文字标为 `needs_ocr`。本机 Tesseract 可按词框恢复清晰的行与空隙。其他引擎需要保留行界和列分隔。
- 每次最多读 12 页，默认返回 50 行，上限 200 行。检查 `next_page`、`next_offset`、`partial`、`needs_review` 和 `issues`。同一页段内行号稳定。新增页段从 1 开始，应连同原件、页段和定位信息一起保存。禁止将某个分页结果直接作为完整台账。样例见[混排 PDF 到 Excel 和 Word 的测试](../../tests/entrypoints/ocr_host.py)。

## 单表与多表核算

[规则 v2](../../sdk/domain/lib/materials/plan-v2.schema.json) 使用 `version: 2`。从[三表样例](../../tests/entrypoints/material_v4.py)的 `reconciliation()` 获取完整规则和输入，使用 `build-report` 构建独立领域包。`process-materials` 支持本机试算和制表。

1. 每个 `source` 指定唯一的 `id`、精确文件名 `name`、工作表、按次序排列的键列、业务日列、数量列和单位。可用 `unit_column` 逐行核对单位。含可选模板总计最多 8 个文件。业务日使用单个 ISO 日期。
2. 每源独立汇总，同组多行只计入一次。缺键默认拒绝，只有显式选择 `missing: "zero"` 才补零并记录缺失键。`metrics` 依次定义 sum、count、add、subtract、multiply 或 divide。二元指标的左右来源分别为 `source` 和 `right`。加减必须同单位，分母不能为零。合计默认保留精度，计数为整数，二元运算默认两位。可声明 0–8 位精度和 half_up、half_even 或 down 舍入。
3. 输出列按键列、指标顺序排列。按规则、业务日、有序原件摘要和结果行计算 `projection_digest`。需要锁定试算时，将该值传给 `render.expected_projection`，不一致会在生成文件前被拒绝。模板另以 `template_sha256` 固定。制表后独立读取源表，用有理数复算，再回读 Excel 的数值和类型，Host 核验文件摘要并封存。
4. 回执包括样例输出行、来源单元格、计数、排除及缺键摘要。报表 `partial` 表示回执仅列样例，成品仍按完整封存输入核算。溯源时可按原件摘要和规则重新读取全表。[双表计划](grouped-reports.md)（规则 v1）仍受支持。`build-report` 为两种规则的包都绑定当前最高修订的 `material.process`。

[Web 类型](../../web/src/sdk/material-processing.ts) · [实施记录](../plans/l1-material-capabilities/EXECUTION.md)
