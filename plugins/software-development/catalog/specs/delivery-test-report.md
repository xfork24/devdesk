# 独立测试报告规范（Test Report Specification）

## 执行记录结构

独立测试报告由平台在隔离测试环境中真实执行生成，必须完整记录：
- 核心元信息：`operation_id`、`status`、`candidate`（被测 Git 提交 SHA）、`environment`、`origin`（固定为 `external`）、`recipe`（运行器、测试文件列表与超时配置）；
- 判定字段：`assertion_failed`、`expected_failure`、`failure_type`；
- 原始执行轨迹（`execution`）：实际执行命令、工作目录、起止时间、退出码、完整 `stdout`/`stderr` 以及测试文件快照。

## 结果核验

- 报告必须与当前步骤真实发起的 `tests.run` 请求、测试配方、代码版本及终止状态一致，不接受 Agent 自述或其他步骤的结果替代。
- 严格区分业务断言失败与语法、依赖、环境、超时、取消或未知错误：只有真实触发业务断言失败的用例才构成有效 Red；Green 验证必须由同一套冻结测试在目标实现提交上全部通过。
