# 文档、图像与 Excel

`material.process` 读写同一项目内已封存的材料。领域工作台在清单中声明该 RPC 后调用，工作流或 Agent 绑定 `builtin-tool-material-process:5`，领域服务在契约的 `materials` 中列出操作并通过 `material` effect 调用。相同命令 ID 可重放相同输入。

表单定位、校准分、变长明细和多表核算见[表单、明细与核算](material-v4.md)。集群运行时只支持 `recognize` 和 `sheet_write`，其余操作只在开发 Host 可用。

在「基础组件 → Extended Tools」按名称、方法或接口检索当前 Host 的服务。目录通过 `query.domain.l1_catalog` 读取扩展注册和本地依赖，不传材料。选定项目后，若领域包已声明相应权限，可查看[获准的 OCR 模型、本地引擎和回退方案](ocr.md)。项目策略和实际授权由 Host 核对。配置模型不代表已调用或验证远程服务。

目录先传 `include_runtime: false` 获取可检索的工具与操作，后台再读取本机材料处理器状态。省略该参数仍返回完整探测结果。工作台在同一连接内复用进行中的探测和 60 秒内的有效结果，可手动刷新。项目授权和 OCR 方案单独查询，不进入这份缓存。

## 文档操作

请求包含 `project_id`、`command_id`、`operation`、已封存的 `materials` 引用数组。下表的选项放在 `document` 中。生成文件时另在顶层给出后缀匹配的 `filename`。生成结果返回新材料引用，保留原件。

| 操作 | 材料 | 用法 |
|---|---|---|
| `document_capabilities` | 空数组 | 获取文档操作、图片格式、PDF 本地依赖、OCR 和读取限制。 |
| `pdf_read` | 1 份 PDF | `page` 从 1 开始，每次 `limit` 最多 12 页。`ocr` 默认 `off`，可设为 `empty` 或 `all` 在本机识别扫描层。检查文本截断标志。 |
| `pdf_render`、`pdf_merge` | 1 份或 2–8 份 PDF | 渲染指定页或选区到 PNG，或按提交顺序合并为 PDF。依赖 Poppler。发送到获准的 OCR 模型需要对 PNG 单独调用 `recognize`。 |
| `image_info`、`image_transform` | 1 张图片 | 支持 PNG、JPEG、BMP、WebP、TIFF 等，HEIC/HEIF 依赖 macOS 的 sips。按 `frame` 选帧，校正方向后可用归一化 `rect` 或四点 `quad`、旋转 `degrees` 与 `long_edge`。变换返回 PNG 与坐标映射。 |
| `word_read`、`word_write` | 读取 1 份 DOCX，写入可选 1 份模板 | 按 `offset`、`limit` 读取有序段落、表格、页眉页脚和图片索引。用 `blocks` 新建段落或表格，用 `replace` 替换模板中的双花括号占位符。 |
| `sheet_read`、`sheet_write` | 读取 1 份 XLSX，写入可选 1 份模板 | 用 `sheet`、`range`、`row` 和 `limit` 分页，每次至多读取 10,000 格。公式与缓存值分开，不执行公式。写入支持多表、多个不重叠区域、日期和格式，完成后回读检查。 |

例如，新建表格时将下列内容作为 `document`，目标文件名使用 `.xlsx`。零、空白和日期各自保留类型。

```json
{"sheets":[{"name":"收件","start":"B2","rows":[[0,null,{"date":"2026-12-15"}]]}]}
```

工作台可复用 Kit 的 `runMaterialBatch` 和 `MaterialReview`。业务包保存材料清单、命令编号、人工决定与回执，刷新后据此恢复。处理器不维护业务字段或业务日。

## 识别与原有工作簿操作

| 操作 | 输入 | 输出 |
| --- | --- | --- |
| `recognize` | `materials` 为 PNG 或 JPEG。省略 `regions` 时识别全图。传入时每项为 `{key, rect}`，坐标是相对于纠正方向后的图像左上角的 `[x, y, width, height]`，各分量按图像宽高归一化 | 按提交顺序返回 `materials`。每项有文件名、SHA-256、识别引擎和各区域的文本、置信度、坐标。单件识别失败时附 `error` |
| `workbook` | `filename` 为成品 XLSX 文件名，`workbook.sheets` 的每项包含 `name`、`columns` 和按列排列的 `rows`。可用文字、数值、布尔值和 `null`。Host 要求 `materials: []`，来源由业务清单关联 | 返回 `{sha256, sheets, verified, output}`。`output` 是同项目已封存的工作簿引用。`sha256` 和 `output.sha256` 均为 XLSX 文件字节的摘要。`sheets` 每项包含 `{name, rows}`，行数从表头下一行开始计数。`verified: true` 表示处理器已回读并校验值、类型和格式 |
| `workbook_read` | 一份已封存的 XLSX。可选 `range` 指定 `sheet`、`first_row`、`first_column`、`rows`、`columns`。行列坐标从 1 开始，默认从第一张工作表的 A1 读取至多 20 行 24 列 | 返回工作表名、使用范围信息和所选区域的行。空单元格为 `null`，其他单元格为 `{type, value}`。日期和时间用 ISO 字符串，公式以文本读出 |

识别可以一次提交任意数量的图片和区域，所有图片共用同一份区域列表。平台按[引擎单次容量](../../sdk/domain/lib/materials/limits.json)分批，结果按提交顺序返回。单个文件不超过 64 MiB。引擎没有返回时整次识别失败，见 [OCR 说明](ocr.md#引擎没有返回时)。默认的引擎顺序见 [OCR 说明](ocr.md#先查询再选择)。识别置信度来自模型，领域包按实际材料制定复核或留空规则。

区域 `key` 由调用方提供。每个标识须唯一，包含 1 至 48 个可打印字符，且至少包含一个非空白字符。处理结果原样返回该标识。

`workbook_read` 单次读取最多 200 行、64 列和 4,096 个单元格，可按坐标继续分页。生成时每张工作表最多 64 列、5,000 行，合计至多 50,000 个单元格，工作表数量不另设上限。写入以等号开头的字符串时会保持文本类型。读取公式时仅返回公式文本，由调用方决定如何处理。

生成工作簿时，可在工作表中提供与 `columns` 等长的 `number_formats`，让数值列应用 Excel 显示格式。例如 `[null, "0.00"]` 让第二列显示两位小数并保留数值类型。文本、空单元格及表头沿用默认格式。
