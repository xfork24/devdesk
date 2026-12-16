# 受托研发任务规划

以本次批准的需求和设计为准。每个 Task 交付一个独立可测的业务增量。每项列明 key、title、instructions、scope、dependencies、dependency_reasons、acceptance 及以下两份清单。每条验收条件给出 id、condition、independent_test 和 regression。

- requires_files 列出本项实现和验收需要的代码、测试和配置文件的仓库相对路径。
- creates_files 只列本项负责新建的文件。禁止覆盖已有文件的归属。修改已有文件时将它列在 requires_files。
- 数组无内容填空数组。同一文件只能有一个创建者。未在基线中的文件须由本项或依赖链中的前驱创建。依赖必须对应真实产物，逐项说明 dependency、artifact 和 reason。禁止依赖后继或并行任务的产物。
- 现有回归只引用 baseline_regression 的已执行配方、提交和结果，核对工作区版本、测试入口和容器。禁止在任务文本中另写替代命令。新行为由独立测试证明修复前失败、修复后通过。列出待复测的公开反例、原交付起点及预期。将构建、签名和试装留给受管流程。
- 独立评审核对已批准的 PRD 和设计、逐项验收分工、真实依赖和文件来源。明确指出失败条件、对应位置和修订要求。不得把未实跑的命令写成已通过，也不得沿用旧候选的结论。
