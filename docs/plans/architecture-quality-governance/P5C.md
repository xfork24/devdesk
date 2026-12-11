# P5c DevDesk Manager 的平台改进

[原始验收方案与输入](acceptance/README.md)

DevDesk Manager 的第 2 版保留原 Role，通过新的 L0 Capability 声明 `platform` 改进对象。默认使用 Codex Harness 与 GPT‑6.2 Sol High。宿主从已提交的流程失败或 Agent 经验对话创建请求，保留具体来源，并用冻结的 Capability 执行提案。

项目操作员先指定诊断流程、允许登记的领域对象类型和正式交付流程。软件开发包验证诊断交付，使用普通的 `entities.create` 登记 Feature。完成登记后，Host 从实际活动领域读取已授权的工作流绑定，冻结确切包和 Feature 后启动正常的工程流程。独立评审、测试与人工确认继续使用原流程。交付完成后向原 DevDesk Manager 反馈确切交付回执。制品验证、部署版本和回退另以运行记录为据。

试点使用实际 Host 的认证 `/capabilities?detail=1` 响应复现缺口。已有 RPC 能力列表可发现改进 API，外部消费者还需要确切的改进对象目录，以区分 Workflow、Skill 和平台改进支持。独立验收比较详细 HTTP 和 CLI、旧格式客户端与轻量目录、延迟以及切回基线后的历史。

[能力定义](../../../kernel/core/capabilities/builtin-devdesk-capability-administrator-v2.json) · [验收入口](../../../tests/live/p5c_platform_improvement.py)

## 当前回执

DevDesk Manager 从实测失败生成了 L0 诊断，登记了 Feature，并启动 Software Development 的 Feature Development v17。实际会话冻结为 `builtin-devdesk-agent-administrator:2`、Codex Harness 与 GPT‑6.2 Sol High。需求的独立评审五项通过，按操作员对专用分支的委托核对两份原件后通过人工门禁。

首次设计派发报告源码导出超过 2,000 个文件。试点提交有 2,130 个常规 Git 文件，约 30.7 MiB，且两个已跟踪的大文件超过通用命令的 1 MiB 输出限制。恢复 Host 的导出使用独立文件数和总字节预算，沿用原 Feature 和需求确认，通过现有技术重试重新派发。

首轮设计独立评审发现，冻结 PRD 的逐值比较会把新 Host 正常生成的 `lifecycle.instance_id` 判为不兼容。核对旧进程原始响应、恢复 Host 的三次真实认证请求和生命周期源码后，通过工程流程记录了验收口径决定。各 Host 验证实例标识的有效性和进程内稳定性。HTTP 其余字段和 CLI 仍按原口径逐值比较。 [原始请求](acceptance/p5c/design-clarification-request.json) · [现场核对](acceptance/p5c/design-clarification-observed.json) · [决定回执](acceptance/p5c/design-clarification-decision.json)

独立设计复审和任务计划评审各通过五项检查。两次人工确认均绑定原产物。正式 Task 使用同一个冻结的 Node 回归入口。断网、只读的 Docker 预检在原提交上执行该入口，实际通过一项。候选制品另外执行原场景、独立保留用例、兼容性和性能验证。 [设计复审](acceptance/p5c/design-final-review.json) · [任务计划](acceptance/p5c/feature-task-plan.json) · [容器预检](acceptance/p5c/node-container-preflight.json)

独立测试工程师生成的测试在基线因描述符缺失触发业务断言，实测 1 项失败。同一源文件、摘要和配方在初版 Task 实现提交的隔离容器中实测 1 项通过。该提交构建的 Host 通过行为与性能预检。同时，独立文档检查发现新增 SPI 文件后清单过期。团队主管按正式变更流程增加生成清单的写入范围，保留原独立测试和基线回执。已封存上一版实现提交并恢复隔离 Task 的冻结起点，团队主管在新计划下实际重派。 [基线回执](acceptance/p5c/task-independent-red.json) · [初版实现回执](acceptance/p5c/task-independent-green.json) · [制品预检](acceptance/p5c/task-host-preflight-result.json) · [文档检查对照](acceptance/p5c/task-independent-docs-comparison.json) · [工作区恢复](acceptance/p5c/task-worktree-recovery.json)

重新封存的任务提交通过同一独立测试和仓库文档检查。独立复评核对了工程流程绑定的实际签署资料。Task 源提交和实际合并候选分别通过 2 项隔离回归。Task PR 合入此次授权的临时 Feature 分支，合并提交与候选回执的 SHA 一致。 [复审](acceptance/p5c/task-approved-review.json) · [合并候选回归](acceptance/p5c/task-approved-merge_regression.json) · [合入回执](acceptance/p5c/task-approved-merge.json) · [Task PR #2](https://github.com/xfork24/devdesk/pull/2)

Feature 的源提交和实际合并候选 `0023ad61b9f272d4887385c7f3ba708db9686e43` 各通过 2 项正式回归。候选 Host 从该提交构建，SPI 单元测试 7 项通过，架构和文档检查通过。独立验收覆盖原场景、认证与未认证保留用例、HTTP 与 CLI 一致性、旧领域包和改进 RPC。在每端点每制品 200 次的同机采样中，轻量接口 p95 从 1.95 ms 到 2.09 ms，详情接口从 2.02 ms 到 2.15 ms，均在已签署试点阈值内。轻量响应保持 10,732 字节，详情从 59,481 字节增至 59,564 字节。 [Feature PR #3](https://github.com/xfork24/devdesk/pull/3) · [制品验收摘要](acceptance/p5c/feature-independent-candidate-summary.json) · [原始采样](acceptance/p5c/feature-host/RESULT.json)

产品验收原绑定的 Pi 服务商缺少隔离数据集凭据。隔离 Host 已使用仓库脚本签名并在原端口恢复运行，钥匙串可用，试点服务商的凭据仍未配置。现有角色重绑预演会重新派发全部 20 个节点。候选验收材料已通过原门禁绑定到产品验收的新计划中，保留了上游评审与确切候选。产品发布意见、Feature 合入、实际采用、回退和改进反馈回流仍待执行。 [隔离 Host 凭据状态](acceptance/p5c/product-acceptance-credential-status-live-signed.json) · [重绑预演](acceptance/p5c/product-acceptance-operator-preview.json) · [材料绑定签署](acceptance/p5c/product-acceptance-bind-proof-decision.json) · [应用后的流程核对](acceptance/p5c/product-acceptance-current-check.json)

平台改进提案可以读取请求中的冻结失败，试跑中的五类项目与工作流读取调用在普通流程步骤被权限路由拒绝。原始调用与 Agent 的说明保留在诊断会话中。
