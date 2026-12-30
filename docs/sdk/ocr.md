# 项目 OCR 引擎与调用回执

`material.process` 提供两个识别操作：`ocr_options` 查询可用引擎，`recognize` 执行识别。工作流绑定工具 `builtin-tool-material-process:6`，工作台通过项目授权的 RPC 调用，领域服务通过 `material` effect 调用。岗位 Agent 的模型和 OCR 模型各自配置。业务字段、可接受的候选、复核与发布条件留在领域包。

本页描述开发 Host 上的引擎、配置和回执。集群由 Control 统一选择识别提供方，见[在集群里运行](#在集群里运行)。表单定位、校准分和结构化明细见[表单、明细与核算](material-v4.md)。

## 先查询，再选择

```json
{"operation":"ocr_options","materials":[],"command_id":"discover-1"}
```

RPC 同时传当前 `project_id` 和领域的 `domain_epoch`。工具调用由 Host 补齐项目及命令身份。发现操作重新探测本机依赖，校验配置和凭据，不发送图片，也不调用模型。返回 `policy_revision`、`default_profile` 和 `profiles`。每个选项有稳定的 `id`、显示名 `label`、有序的 `engines`、`available`、`status` 和 `reason`。

- `ready` 表示本机依赖探测通过。Apple Vision 需要 macOS、Swift 与 Vision。Tesseract 需要英文语言包，安装了简体中文时同时使用。
- `configured` 表示可选择的模型配置通过本地检查，服务连通、识别效果与费用仍需用获准样本实测。
- `unavailable` 表示应按提示补充授权或安装依赖，也可以走人工录入。

```json
{
  "operation":"recognize",
  "command_id":"receipt-1",
  "materials":[{"material_id":"<封存材料编号>","sha256":"<完整 SHA-256>"}],
  "regions":[{"key":"title","rect":[0,0,0.5,1]}],
  "ocr":{"profile":"scan","policy_revision":"<上次查询返回的修订>"}
}
```

只给新命令分配新编号。相同命令在校验当前授权和材料后复用已封存的结果。如果请求发出后 Host 意外中断，先用批次和请求编号核对服务商记录，避免重复收费。当前授权修订变化后需要重新选择。流程中的显式 OCR 配置按可能产生费用的调用授权。

领域服务由契约的 `ocr` 决定引擎，见[领域服务怎样选择引擎](#领域服务怎样选择引擎)。其他调用未传 `ocr` 时使用 `local`，依次尝试本地模型、Apple Vision 和 Tesseract。也可单独选择 `apple_vision` 或 `tesseract`。省略 `regions` 表示整图。图片和区域的数量不限，所有图片共用同一份区域列表，区域的 `key` 互不相同。矩形按 EXIF 纠正后的图片左上角归一化，依次为左、上、宽、高。多帧文件先用 `image_transform` 选帧，PDF 先用 `pdf_render` 选页，将生成的 PNG 引用交给同一操作。PDF 文字层读取中的可选扫描模式仍仅使用本机 Tesseract。

固定表单在扫描时可能有不同的页边距。本机默认 `recognize` 可在 `document.form_frame` 传入参考页表格外边框的相对坐标 `[x,y,w,h]`。仍按参考页整图定义各 `regions[].rect`。平台逐页寻找横竖线，按本页表格位置换算各区域，并在回执中返回实际的 `rect`。未检测到可靠边框时保留原区域。画框时应使用回执坐标。该选项不与显式 `ocr` 或 `calibration` 合用，避免改变获准向外传输的区域。服务契约用 `ocr` 选定本机引擎时仍可使用。

一次引擎调用能处理的图片数、区域数和时间只在 [limits.json](../../sdk/domain/lib/materials/limits.json) 里定义，Host 编译时读入，SDK 运行时读取。Host 据此把一次请求拆成多次引擎调用，再按输入顺序合并成一份回执。请求编号、预算和图片序号按整次请求计算，与拆分方式无关。服务、技能和工作流不需要自行分批。

## 引擎没有返回时

连不上、超时、引擎不可用或返回 HTTP 错误时，结果不会记为“识别为空”。任何一个区域没有得到任何引擎的回答，或整页只得到无法解析的内容时，整次识别失败，不产生回执：

| 项目 | 取值 |
|---|---|
| 错误码 | `dependency_unavailable` |
| 类别与效果 | 技术失败（`technical`），未生效（`not_applied`） |
| 报错内容 | 引擎与模型名、原因、怎样恢复 |
| 重试 | 引擎恢复后用原命令或新请求重试。平台不探测、不等待 |

- 引擎读过但没有文字的区域仍是正常的空结果。方案里排在后面的引擎读到了，也算有结果。
- 因预算跳过的区域不属于引擎故障，回执的 `attempts` 写明 `budget_exceeded`。
- 按次计费的引擎可能已收到请求时，效果为未知，须先核对回执。确认没有发出任何请求时按未生效处理，可以直接重试。
- 缺少文档工具或工具超时（如 `pdftotext`、`tesseract`）使用同一个错误码。
- 领域服务的步骤以该错误码失败，请求的 `error` 另带 `kind: "technical"` 和 `retryable: true`。隔离试装遇到时报告技术失败，不算交付缺陷。

## 本地 OCR 模型（L1 扩展 `ocr.local/1`、`ocr.lighton/1`）

Host 启动后始终提供这两个内置 L1 扩展。用哪个引擎由领域包在服务契约里选择。两者都对接回环地址上的 Ollama `/api/chat`：

| 扩展 | 模型 | 提示词 |
|---|---|---|
| `ocr.local/1` | GLM-OCR 0.9B，`glm-ocr:latest` | `Text Recognition:` |
| `ocr.lighton/1` | LightOnOCR-3 4B，`maternion/LightOnOCR-3:4b` | `Transcribe the text in this image.`，关闭思考（`think: false`） |

```bash
ollama pull glm-ocr:latest
ollama pull maternion/LightOnOCR-3:4b
```

### 领域服务怎样选择引擎

在 `service.json` 里写 `ocr`，值是有序的引擎列表，可选 `ocr.local/1`、`ocr.lighton/1`、`apple_vision`、`tesseract`：

```json
{ "materials": ["recognize"], "ocr": ["ocr.local/1"] }
```

- 不写 `ocr` 等同于 `["ocr.local/1"]`，只用 GLM-OCR。
- 平台只调用列出的引擎，按顺序尝试。允许在 GLM-OCR 不可用时改用别的引擎，就把它写在后面，例如 `["ocr.local/1", "ocr.lighton/1"]`。
- 列出的引擎都没有回答时，步骤以 `dependency_unavailable` 失败，可以重试。平台不会改用没有列出的引擎。
- 选择写在契约里，处理器不能另选引擎，传 `ocr` 会被拒绝。唯一的例外是需要先查询、再由用户选方案的服务：契约的 `materials` 授权 `ocr_options` 且不写 `ocr`，处理器才能传 `profile` 和 `policy_revision`。
- `ocr` 只约束 `recognize`。`inspect` 读取图片或扫描 PDF、`pdf_read` 开启 `document.ocr` 时，仍使用本机 Tesseract 提取文字。必须由指定引擎读出的内容请用 `recognize`。
- 接入委托的验收标准用 `service_schema.ocr` 写明引擎。交付包的 `ocr` 与它不一致时按 R6 退回，隔离试装的识别结果不是由选定引擎读出时不算识别证据。

服务以外的直接调用（岗位 Agent、工具）不带 `ocr` 时仍使用 `local` 方案：GLM-OCR、LightOnOCR、Apple Vision、Tesseract 依次尝试。

### 覆盖模型名或地址（可选）

| 变量 | 默认值 |
|---|---|
| `DEVDESK_LOCAL_OCR_MODEL` | `glm-ocr:latest` |
| `DEVDESK_LOCAL_OCR_ENDPOINT` | `http://127.0.0.1:11434/api/chat`，只接受回环地址 |
| `DEVDESK_LIGHTON_OCR_MODEL` | `maternion/LightOnOCR-3:4b` |
| `DEVDESK_LIGHTON_OCR_ENDPOINT` | 同上 |

这些变量只替换某个引擎背后的模型名或地址，不决定用哪个引擎。某个设置无效只影响它自己。

### 调用行为

- 每个扩展另提供一个同名、只用它的选项（`ocr.local`、`ocr.lighton`），可在 `recognize` 的 `ocr.profile` 中显式选择。`ocr_options` 实时探测模型服务，并以模型摘要作为 `revision`。
- 每次调用首次用到某个模型时，先发一次不带图片的加载请求（最长 40 秒，并为后续引擎留出 15 秒），再逐区域识别。加载失败时，该模型在本次调用中视为不可用，区域交给方案里的下一个引擎。所有引擎都没有回答时整次识别失败。
- 每个区域单独请求，温度为 0，并请求逐词概率。置信度取识别文本中最低的单词概率，`confidence_source` 为 `token_min`。一个存疑字符就让整格存疑。空白区域返回空文本，交给下一个引擎。
- 输出会规整成页面上的字符：去掉 Markdown 代码围栏；数学排版的读数（LightOnOCR 常见，如 `300 \times 300`、`\mathrm{TT} \mathrm{F} 3-21940`）会去掉 `$…$`、`\mathrm{}`、`\frac{}{}` 等标记，并删除数学模式里的空格，得到 `300×300`、`TTF3-21940`。HTML 表格按单元格展开为文字。模型返回的 `<figure>` 图片描述不算读数，按空结果处理。
- 回执记录 `engine: "local_model"`、扩展引用（`ocr.local/1` 或 `ocr.lighton/1`）、模型名与摘要，以及提示和生成的 token 数。不产生费用，裁剪图不离开本机。
- 领域包声明 `requires.extensions: ["ocr.local/1"]` 表示激活时必须有该扩展。接入委托交付的包也可以声明，集合须与已签的 `requires_extensions` 一致（R7）。只为选择 OCR 引擎不需要声明它，写 `ocr` 即可。
- 实机验收与三引擎对比：`python tests/entrypoints/ocr_local_models.py --host <devdesk-host>`。它启动一次性 Host，经 `material.process` 分别用 `ocr.local`、`ocr.lighton`、`tesseract` 识别打桩记录上标注好的字段，输出准确率、字符错误率与耗时。

## 在集群里运行

集群的 `material` effect 支持 `recognize` 和 `sheet_write`，没有 `ocr_options`、`layout`、`extract` 等操作。需要这些操作的服务只能在开发 Host 上运行。

识别由谁执行分两种情况：

- 契约写了 `recognition`：按声明的能力、区域、质量、费用和锁定条件，从部署登记的候选中选一个。`contract` 固定为 `ocr/1`，`capabilities` 必须包含 `image-input`，是否允许外部服务由 `allow_external` 决定。
- 契约没有 `recognition`，部署也没有配置候选：沿用 `ocr` 列出的引擎顺序。

```json
{
  "materials": ["recognize"],
  "ocr": ["ocr.local/1"],
  "recognition": {
    "contract": "ocr/1",
    "capabilities": ["image-input"],
    "regions": ["local"],
    "allow_external": false
  }
}
```

候选、连接和费用上限由部署方配置，见[能力绑定](../runtime/capabilities.md)。下一节的 `DEVDESK_OCR_CONFIG` 只用于开发 Host。

## Host 私有配置

将 `DEVDESK_OCR_CONFIG` 设为 Host 用户可读的绝对路径。Unix 文件权限用 `0600`。配置按项目 ID 隔离，Host 每次受控调用都重新读取。下面以两个回环服务为例，地址、模型修订和费用均为示例，模型服务需自行部署。只使用内置本机引擎时可省略文件。

```json
{
  "projects": {
    "<项目 ID>": {
      "concurrency": 2,
      "profiles": [{
        "id": "scan",
        "label": "文字识别，疑点交给视觉模型",
        "budget_micros": 2000,
        "max_attempts": 2,
        "min_confidence": 0.8,
        "review_missing_confidence": true,
        "engines": [
          {
            "kind":"ocr_model", "provider":"local-ocr",
            "model":"scan-2", "revision":"2.1", "deployment":"local",
            "endpoint":"http://127.0.0.1:9081/ocr",
            "capabilities":["image-input"], "cost_micros":0
          },
          {
            "kind":"vision_llm", "provider":"local-vision",
            "model":"vision-2026-01", "revision":"2026-01", "deployment":"local",
            "endpoint":"http://127.0.0.1:9082/v1/chat/completions",
            "capabilities":["image-input","structured-output"],
            "credential_env":"DEVDESK_OCR_KEY_VISION", "cost_micros":100
          }
        ]
      }]
    }
  }
}
```

- 每项目可配置 16 组策略，并发上限为 1 至 8 个模型批次。每组按顺序取前 `max_attempts` 个引擎，最多 4 个。可以穿插 `{"kind":"tesseract"}` 或 `{"kind":"apple_vision"}`。仅对失败、空白、低于阈值或配置要求复核的无评分区域继续尝试。
- `cost_micros` 是单个区域一次请求的费用上界，`budget_micros` 是一次调用的总上限，统一使用项目计价货币的百万分之一。每次调用前先预留，失败也保留预留额。超过预算跳过该请求。计费服务应同时配置服务端限额，按真实账单校验上界。
- 独立服务使用专用的 `DEVDESK_OCR_KEY_*` 环境变量名。也可提供精确的 `model_ref`、`harness_ref` 和已绑定的 `credential_ref`，由 Host 校验目录修订、服务地址和凭据归属。视觉模型必须支持图片及结构化输出。密钥仅交给受管处理器。领域包、工作流和上传材料均不能指定服务地址、密钥或文件路径。
- `local` 服务必须使用回环 IP。其他地址要求 HTTPS、`deployment: "external"`，并在策略上显式设置 `allow_external: true`、`allowed_purposes: ["input"]` 与精确矩形清单，如 `allowed_rects: [[0,0,0.5,1]]`。可用 `allowed_sha256` 再限定获准原件。只有确实允许发送任意区域时才设置 `allow_full_image: true`。主引擎和回退引擎都经过同样的检查，禁用环境代理与 HTTP 重定向。

## 服务约定与证据

专用模型使用 JSON POST。请求包含 `model`、`revision`、`mime_type` 和 `image_base64`。服务返回相符的 `model`、`revision`、原文 `text` 和可选的 `confidence`、`box`、`words`、`lines`、`cells`、`usage`。评分取 0 至 1，位置为裁剪图像素坐标。每个词、行或单元格也使用 `text` 和可选的评分、位置。

视觉模型使用兼容 Chat Completions 的图片消息及 JSON 对象输出。响应的 `model` 须与请求一致，消息内容形如 `{"text":"原文","confidence":0.86}`。允许省略评分或返回 `null`。使用固定版本的模型名称，回执中的视觉模型 `revision` 来自项目配置。识别仅发送裁剪区域和固定的转写指令，不传文件名、区域名称和业务规则。模型返回内容始终作为数据。

回执包含 `profile`、`policy_revision`、`batch_id`、批次预算及预留费用。每份材料记录封存编号、修订、摘要、图像方向、尺寸、区域变换、各候选和分歧。每次尝试的 `request_id` 同时作为 HTTP 幂等键，`attempts` 记录实际引擎、模型、耗时、服务商提供的计量和回退原因。缺失的位置或置信度为 `null`，候选冲突时保留全部原文。调用方应把识别失败、缺失和分歧显式提供给业务复核。

## L1 评分与复核

`material.process` 的 `recognize` 操作在每个区域和候选上提供 `confidence`（0 至 1 或 `null`）和 `confidence_source`。分值与当前读数绑定。多引擎结果存在分歧时保留原文和各自的分值。存量回执可能没有来源字段。

| 来源 | 评分依据 |
| --- | --- |
| `engine` | 引擎给出的区域分。Apple Vision 适配器取该区域各行首选读数的最低分。 |
| `min_words`、`min_lines`、`min_cells` | 没有区域分时，依次检查词、行、单元格。整组文本按顺序拼接并去掉空白后必须与区域文本相符，且所有非空项都有分值，取最低分。Tesseract 先把百分制词分换算为 0 至 1。 |
| `token_min` | 本地 OCR 模型给出的逐词概率中的最低值。 |
| `model_estimate` | 视觉模型给出的整段转写自评。展示时带“估”，不保证与其它引擎的分值等价。 |
| `unavailable` | 缺少可用评分，保留 `null`，与零分区分。 |

新增引擎在 [L1 识别适配器](../../sdk/domain/lib/materials/ocr_engines.py) 中将读数接入 `candidate`，统一校验取值和记录来源。引擎方案的 `min_confidence` 控制是否继续调用后备引擎。业务包按项目阈值和字段校验结果决定哪些值要人工复核。

Web Kit 的 `MaterialReview` 接受 `showScores`。给每个字段传入 `rect`、`confidence`、`confidenceSource`、`disagreement`，可在原图上显示或隐藏分值。设为 `status: "automatic"` 的字段不要求点击确认，编辑时包应把对应字段切回 `pending`。缩放和标注只影响预览。

可选参数 `confidenceThreshold` 采用 0 到 1 之间的比值，须大于 0。传入该次识别使用的阈值后，原图框线、分值文字和候选文字按未舍入的置信度着色。达到阈值为蓝色，低于阈值或无评分为红色。手动确认、改值或留空不会改变原始置信度及其颜色。复核状态仍由业务包单独决定。

`MaterialPicker` 和 `MaterialReview` 共享图片视窗。点按或长按加减按钮、滚动鼠标滚轮可缩放，拖动可平移，「查看全图」恢复初始视图。复核时可用「定位字段」居中显示当前选区。传入 `onRegion` 时，材料预览默认进入框选模式，切换到「移动图片」后可以平移。框选坐标始终以原始图片像素为准。

## 本地验证

```sh
cargo build --locked -p devdesk-host
.venv/bin/python -B tests/entrypoints/ocr_host.py --host target/debug/devdesk-host
```

测试使用临时项目、合成图片和两个回环 HTTP 协议模拟端点。它会运行探测可用的本机引擎，并检查预算、回退、去重、授权撤销和文档产物回读。真实模型的效果与费用需另行授权实测。
