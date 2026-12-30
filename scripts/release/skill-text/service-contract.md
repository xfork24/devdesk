平台为每个领域服务提供统一服务页面，内容完全来自服务契约。领域包不开发页面：业务不写 `entry`，包内不带页面、组件或顶层 `ui`。需要调整展示时，在 `service_schema.ui` 写声明式提示。

**业务规则只来自本次申请。** 字段、阈值、编号方式、文件类型、状态名称、人工处理方式和预期值，都由业务方确认后写进本次签署的契约与验收用例。不自拟业务取值，也不沿用其他领域的取值或例子。

`service_schema` 与蓝图按实际业务写清下面各项。与本服务无关的写明不适用，不增加业务没有要求的能力。

1. **输入**：`input_schema` 每个字段写中文说明、默认值和枚举。接收文件时写 `min_files`、`max_files`，业务接受的媒体类型写在 `service_schema.ui.files.accept`，不写进 `materials`。
2. **平台能力**：平台已提供的能力一律写 `method: reference`，`refs` 写所用能力的准确修订，并在 `service_schema.materials` 授权对应的材料处理操作。不得把平台能力标成 `domain` 让领域包自己实现，领域包的代码运行在没有网络和模型的沙箱里。
3. **识别**：授权了 `recognize` 时，在 `service_schema.ocr` 按先后顺序写服务使用的引擎：`ocr.local/1`（GLM-OCR）、`ocr.lighton/1`（LightOnOCR）、`apple_vision`、`tesseract`。不写时使用 GLM-OCR。平台只调用所列引擎，全部没有响应时报技术失败并可重试。需求指定了引擎时照写，是否允许备用引擎由业务方确认。`recognize` 可一次传入全部图片和区域，平台自动分批，结果按传入顺序返回。
4. **扩展**：选择识别引擎不需要声明扩展。只有包必须依赖某个 L1 扩展时，才在契约写 `requires_extensions`。
5. **结果**：`output_schema` 写清每个字段的含义和可否为空。以下提示都写在 `service_schema.ui.result`：给人看的字段写 `fields`，中文列名写 `labels`，仅供程序使用的字段不罗列。除置信度列表外有多个对象数组时，`table` 必须写明哪一个是给人看的主表，页面和留验核对都按它取表。
6. **人工参与**：写清哪些情形需要人处理、由谁处理、可做哪些动作，以及不需要人时怎样直接结束。
7. **跨请求的业务状态**：后一次请求依赖前一次结果时，用 `service_schema.operations` 声明的领域实体读写，不能放在进程内存。每个操作名对应一个对象，读写取同一个 `fixed.type_ref`，格式为 `<包ID>.<实体名>:<版本>`：`{"load":{"kind":"query","target":"query.domain.entity","effect":"state_get","fixed":{"type_ref":"demo.batch:1"}},"save":{"kind":"command","target":"domain.entity.put","effect":"state_put","fixed":{"type_ref":"demo.batch:1"}}}`。`requires_rpc` 列出所用的 RPC，每项都要有调用它的命名操作。
8. **验收用例**：必须能真实检验服务自身的能力。应由服务识别、计算或推断得出的结果只能写在 `expected` 中，不得由输入或人工交互答复带入。人工原值确认与人工更正须拆成两条独立用例；涉及跨请求状态规则时，须增加一条依赖前一次结果的后续用例。
9. **平台保证的行为**：中断后同一请求续办且不重复写入、标准页面的逐格标记、试装按 `responses` 作答的规则，都以领域 SDK 的 `rules/authoring.md` 第 3、4 节为准，直接引用即可。不为它们自造断点、低置信材料或另一套受管入口，评审也不据此退回。契约只在有待核内容时才问人的，正例照常写不带更正的确认，服务直接完成时可以不用到。
10. **引用依据**：引用平台产物时写产物编号和字段路径。评审从 `runtime_context.review_cited_inputs` 读取被引用产物的冻结原值并核对，不要求作者另外转交。

**逐格置信度（仅当服务输出它时适用）**：列表元素为 `{row, field, confidence, box, file}`。`confidence` 可为 null，`file` 是本次提交文件的序号，从 0 起，`box` 为 `{x, y, w, h}`，四项都是相对图片宽高的比例，写 `{type: number, minimum: 0, maximum: 1}`，不用像素。逐格更正的答复用文本映射，键为“行号:字段”，只填需要更正的格。
