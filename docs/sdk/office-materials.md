# OCR 与 Excel

领域包可在项目作用域内调用 `material.process`。Web 贡献须在清单中声明该 RPC。工作流或 Agent 绑定 `builtin-tool-material-process:2` 可使用以下操作。调用使用同一项目内已封存的材料引用。相同命令 ID 可重放相同输入。

| 操作 | 输入 | 输出 |
| --- | --- | --- |
| `recognize` | `materials` 为 PNG 或 JPEG。省略 `regions` 时识别全图。传入时每项为 `{key, rect}`，坐标是相对于纠正方向后的图像左上角的 `[x, y, width, height]`，各分量按图像宽高归一化 | 按提交顺序返回 `materials`。每项有文件名、SHA-256、识别引擎和各区域的文本、置信度、坐标。单件识别失败时附 `error` |
| `workbook` | `filename` 为成品 XLSX 文件名，`workbook.sheets` 的每项包含 `name`、`columns` 和按列排列的 `rows`。可用文字、数值、布尔值和 `null`。可传至多 8 件来源材料，也可传空数组 | 返回 `{sha256, sheets, verified, output}`。`output` 是同项目已封存的工作簿引用。`sha256` 和 `output.sha256` 均为 XLSX 文件字节的摘要。`sheets` 每项包含 `{name, rows}`，行数从表头下一行开始计数。`verified: true` 表示处理器已回读并校验值、类型和格式 |
| `workbook_read` | 一份已封存的 XLSX。可选 `range` 指定 `sheet`、`first_row`、`first_column`、`rows`、`columns`。行列坐标从 1 开始，默认从第一张工作表的 A1 读取至多 20 行 24 列 | 返回工作表名、使用范围信息和所选区域的行。空单元格为 `null`，其他单元格为 `{type, value}`。日期和时间用 ISO 字符串，公式以文本读出 |

每批材料最多 8 件，合计不超过 64 MiB。OCR 每张图片最多 12 个区域。macOS 优先使用 Apple Vision，运行环境也可配置 Tesseract OCR。识别置信度是模型信号，领域包应按实际材料制定复核或留空规则。

区域 `key` 由调用方提供。每个标识须唯一，包含 1 至 48 个可打印字符，且至少包含一个非空白字符。处理结果原样返回该标识。

Excel 单次读取最多 200 行、64 列和 4,096 个单元格，可按坐标继续分页。生成支持至多 8 张工作表，每张最多 64 列、5,000 行，合计至多 50,000 个单元格。写入以等号开头的字符串时会保持文本类型。读取公式时仅返回公式文本，由调用方决定如何处理。

生成工作簿时，可在工作表中提供与 `columns` 等长的 `number_formats`，让数值列应用 Excel 显示格式。例如 `[null, "0.00"]` 让第二列显示两位小数并保留数值类型。文本、空单元格及表头沿用默认格式。
