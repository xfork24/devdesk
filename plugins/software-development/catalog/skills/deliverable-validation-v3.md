# 交付物校验（Deliverable Validation）

## 适用场景

在提交任何结构化交付物或内容评审报告（`content_checks`）前，对照冻结的输出合同与规范进行格式、定位与完整性自检，避免因格式或引用错误触发无效退回。

## 工作方法

### 1. 先核对输出合同
- **长文本优先走引用提交**：长篇 Markdown 与开发实现报告若声明了 `output_contract.text_submissions`，先按端口参数调用 `spec.lint` 保存一次正文，待返回 `structure_valid=true` 后将 `output_reference` 原样填入对应输出端口（不要重复粘贴正文，也不要把 JSON 对象编码成字符串）。分段编写时按 `draft_revision` 增量修改，最终只提交完整成稿的引用；未声明该能力时遵循原端口合同。
- **公开材料优先传短引用**：调用材料操作时优先只传 `available_materials` 中本步骤提供的 `ref`；`recognize` 的 `regions` 写在顶层，`inspect` 不传区域参数；交付物中须按正式合同保留完整的材料身份。
- 提交前核对当前步骤冻结的 `outputs`、`output_contract` 与关联 `Spec`。
- 简单 Markdown 交付物可直接对照必需标题与内容规则自检；涉及结构化 JSON Schema 或出现校验报错时，必须核对当前端口的精确 Delivery 定义与完整草稿。

### 2. 校验内容评审报告（`content_checks`）
- 提交 `content_checks` 评审报告前，必须调用已授权的 `spec.lint`，传入确切的 `delivery_ref`（复制自 `outputs.<port>.definition.id` 或 `check_report_contract.lint.delivery_ref`）以及完整的报告草稿 `value`。
- `checks` 数组必须与 `outputs.<port>.required_checks` 一一对应，每个 `key` 出现且仅出现一次（可用 `content_report_required_checks` 复核）；不要将通用格式检查混入目标检查集合。
- 定位证据严格使用 `content_report_sources` 提供的真实 `source_ref`、`value_digest` 与定位器：
  - Markdown 输入优先使用对应段落的 `sections[].locator`，行号或字符区间不得超出真实 `line_count` 与 Unicode `character_count`；
  - JSON 等结构化输入使用 `json_pointer`；
  - 若填写可选的 `quote`，内容必须与所定位区间逐字相等。
- 根据 `spec.lint` 返回的诊断修正草稿，保留真实来源、摘要与必要证据并再次校验；只有当 `structure_valid` 与 `content_report_valid` 同时为 `true` 时，才提交报告。若工具不可用或无法修正，如实报告实际诊断。

### 3. 区分质量缺陷与材料缺失
- 依据现有材料已能明确判定的错误、矛盾或遗漏，应直接提交 `approve: false` 并附准确定位证据，交由团队主管安排返工；仅在缺少必要业务事实或人工决策时才请求补充输入。
- 允许使用机械计算核对数据示例，但计算与格式校验结果仅证明本次核对本身，不替代业务语义判断。

### 4. 按平台要求补正格式
- 当平台指出输出格式缺陷时，此前已完成的工作仍然有效，无需重做，也不要再运行工具核验。仅返回 `{"repairs":[{"path","value"}]}`（`path` 以整个顶层 JSON 封套为根，`value` 为 `null` 表示删除该字段）。
- 若上一轮输出不是完整的 JSON，则重新提交完整封套并原样保留正文。若核对中发现实质性错误，如实说明，不得借格式补正偷改结论。
