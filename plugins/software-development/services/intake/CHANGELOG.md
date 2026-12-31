# software-development.intake

## v1

- 2026-12-31：使用标准 engineering-delivery:36、流程 feature-development:36 和 task-development:29。任务合入后整体评审不通过时，主管自行追加一轮修复。交付后在委托方环境里才能取得的验证列为试装验收项，不作为合入条件；研发自加的要求不能单独作为不放行的理由。输入和输出不变。
- 2026-12-31：使用标准 engineering-delivery:35、流程 feature-development:35。任务计划可登记的文件数量不再设上限。输入和输出不变。
- 2026-12-31：使用标准 engineering-delivery:34、流程 feature-development:34 和 task-development:28。任务计划要求每个任务自己从 Red 走到 Green，并写明平台回执由哪一步取得。输入和输出不变。
- 2026-12-31：使用流程 feature-development:33 和 task-development:27。交付规则 R9 写明只核对公开用例，完整 Host 里的取消、中断和识别无响应由委托方试装取证。契约不变。
- 2026-12-30：使用流程 feature-development:32 和 task-development:26，并发上限提到 8。必测类别逐条编号，独立评审全部判定通过后才能交付。契约不变。
- 2026-12-30：等待期间由平台在流程或调用有变化时唤醒，不再按几秒的间隔轮询。契约不变。
- 2026-12-30：步骤失败后由团队重开，请求继续等待并说明原因；流程取消或办结而没有签署时才失败。契约不变。
- 2026-12-24：契约写明服务简介、字段说明、表单提示和示例输入。输入、输出和处理行为不变。
- 2026-12-21：从单文件 runtime/worker.mjs 迁到包结构 v3 的独立目录。契约不变；代码摘要按打包口径重新计算（一次性基线切换）。
