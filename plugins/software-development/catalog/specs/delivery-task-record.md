# 单项任务记录规范（Task Record Specification）

## 任务身份与字段

作为 Task 子工作流的冻结输入，单项任务记录必须携带确切的 `id`、`feature_id`、计划 `key`、`title`、`instructions` 以及依赖列表 `dependencies`（引用真实的系统 Task ID）。

## 核验要求

- 任务记录必须准确对应上游任务创建回执及所属 Feature，能够完整追溯原始规划条目与本任务的执行边界。
- 每个 Task 子流程仅接收自身对应的单项任务记录，完整的任务创建总报告由父流程（Feature）统一持有。
