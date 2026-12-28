# 交付物校验（Deliverable Validation）

## 适用场景

在提交任何结构化交付物或内容评审报告（`content_checks`）前，对照冻结的输出合同与规范进行格式、定位与完整性自检，避免因格式或引用错误触发无效退回。

## 工作方法

### 1. 先核对输出合同
- 长篇 Markdown、开发实现报告优先走 output_contract.text_submissions。按端口给出的参数用 spec.lint 保存一次正文，收到 structure_valid=true 后把 output_reference 原样放入 outputs 的对应端口。不要重复写正文或把对象编码成字符串。分段时按 draft_revision 修改，最后仅交完整成稿的引用。没有该声明时遵循原端口合同。
- 使用公开材料时优先只传 available_materials 中本步骤的 ref。recognize 的 regions 在顶层，inspect 不传区域。交付时按正式合同保留确切材料身份。
- 提交前先确认当前步骤冻结的 `outputs`、`output_contract` 与关联 `Spec`。
- 简单 Markdown 交付物可直接对照必需标题与内容规则自检；涉及结构化 JSON Schema 或出现校验报错时，必须核对当前端口的确切 Delivery 定义与完整草稿。

### 2. 校验内容评审报告（`content_checks`）
- 提交 `content_checks` 评审报告前，必须调用已授权的 `spec.lint`，传入确切的 `delivery_ref`（复制自 `outputs.<port>.definition.id` 或 `check_report_contract.lint.delivery_ref`）以及完整的报告草稿 `value`。
- `checks` 数组必须与 `outputs.<port>.required_checks` 一一对应，每个 `key` 出现且仅出现一次（可用 `content_report_required_checks` 复核）；不要将通用格式检查混入目标检查集合。
- 定位证据严格使用 `content_report_sources` 提供的真实 `source_ref`、`value_digest` 与定位器：
  - Markdown 输入优先使用对应段落的 `sections[].locator`，行号或字符区间不得超出真实 `line_count` 与 Unicode `character_count`；
  - JSON 等结构化输入使用 `json_pointer`；
  - 若填写可选的 `quote`，内容必须与所定位区间逐字相等。
- 根据 `spec.lint` 返回的诊断修正草稿，保留真实来源、摘要与必要证据并再次校验；只有当 `structure_valid` 与 `content_report_valid` 同时为 `true` 时，才提交报告。若工具不可用或无法修正，如实报告实际诊断。

### 3. 区分质量缺陷与材料缺失
- 依据现有材料已能明确判定的错误、矛盾或遗漏，应直接提交 `approve: false` 与准确定位证据，交由团队经理安排返工；仅在缺少必要业务事实或人类决策时才请求补充输入。
- 允许使用机械计算核对数据示例，但计算与格式校验结果仅证明本次核对本身，不替代业务语义判断。

### 4. 按平台要求补正格式
- 平台指出答复的格式缺陷时，已完成的工作有效，不重做，也不再运行工具核验。只回 `{"repairs":[{"path","value"}]}`，`path` 以整个封套为根，`value` 为 null 表示删除该字段。
- 上一轮不是完整的 JSON 时，重交完整封套，正文照抄。发现实质错误时如实说明，不借补正改结论。
