# 任务创建报告规范（Task Creation Report Specification）

## 交付内容

记录平台依据已批准任务计划（Task Plan）实际创建的任务实体清单。`tasks`（或 `created`）列表保存每项任务的真实系统 `id`、`feature_id`、计划 `key`、标题、任务说明及解析后的依赖任务 ID；存在前置依赖时，同时保留 `dependency_keys` 以便追溯原始计划键。

## 核验要求

- 将创建结果与冻结 Task Plan 逐项比对，确认计划 `key` 与系统 `id` 一一对应、所属 `feature_id` 一致，且依赖关系全部可解析、无重复、无环。
- 报告必须来自平台任务创建工具（`entities.create`）的真实执行回执，不得由人工或 Agent 自行拼造。
