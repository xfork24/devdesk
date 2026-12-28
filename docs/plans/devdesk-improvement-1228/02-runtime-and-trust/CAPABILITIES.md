# 行业包交付与目标能力矩阵

[第二轮](PLAN.md) · [执行证据](RESULTS.md) · [服务 API](../../../design/reference/domain-service-api.md)

以第二轮 Host、服务版本 1 的对照包及执行声明 `resources.execution_v1.version=1` 为基准。未声明 execution_v1 的兼容包仍受目标预检和运行时检查约束，不能使用要求显式声明的会签能力。目标提供的权限只是上限，还要满足包声明、依赖闭包、当前授权和请求身份。

开发验收要求项目绑定可解析、执行及恢复可追溯，记录修订与实际 ZIP 摘要。交给生产的是行业包、所需服务版本、权限与目标剖面、冻结输入和预期业务结果。研发包 `software-development`、`domain-onboarding` 保留在开发 Host。生产独立验证签名与兼容性，绑定部署岗位、模型、内部服务和目标，复跑同一摘要及业务判例。模拟回执不能用作真实入账凭据。

| 操作与限制 | 范围、授权和执行方 | 结果、恢复动作 | 复验入口 |
|---|---|---|---|
| workflow 的项目 DAG、委托、项目发布和 wait.until=workflow | 开发专用，项目权限与授权工作流由开发 Host 执行 | 工作流引用和决定回执，恢复原实例。生产拒绝项目操作，拆成明确的岗位或外部服务后重新交付 | children offered、内核 production_gate |
| workflow.step.dispatch 配 workflow | 可迁移的是声明的岗位轮次。v1 要求 command、输入 Schema、固定 role 和 spec、岗位与模型清单。开发可用冻结回执，生产由部署绑定的 Agent 执行 | 等待 waiting_agent，按原轮次核对交付与迟到回执。开发预演不证明真实模型可用 | execution、parity same、configuration |
| business 的项目查询、状态和项目命令，例如 query.domain.extension_targets | 开发专用，由项目 Host 按授权 RPC 执行 | 返回项目基线。生产拒绝并列服务、操作名和目标。更换操作后重新预检 | children offered 的 project_only |
| business 的 query.domain.entity + state_get、domain.entity.put + state_put | 两端，服务按包声明访问自己的 key，写入必须带预期修订 | 读到数据与版本，写入取得新版本。冲突按契约重新读取或停止。未声明操作在执行前失败 | states、parity same |
| interaction 的 requester、reviewer | 两端，由相应主体答复，不带 quorum。v1 动作和答复符合声明。内部服务还需转交权限 | 保留问题、修订、动作与答复，恢复原待办，拒绝过期答复 | children both、parity same |
| interaction 的 approver | 生产要求 v1，quorum 等于声明 max_quorum，范围 1 至 25。按授予的签署身份计票 | 未满足条件保留待办，超限或角色组合不合法在派发前拒绝 | capability::effect、production_gate、configuration |
| developer_authorizer、release_approver、interaction 或 complete 的 publish_key | 项目签署仅开发可用。生产不接受项目发布条件 | 保留原项目批准证据，生产须改走独立发布审批 | production_gate、offer |
| transaction 声明与本地许可 | 开发 Host 在许可范围记录计划、执行和撤销。两端均按声明校验操作 | 未知结果先核对，不用新键盲重发。对照可观察的执行和撤销次数 | parity order、service_transactions |
| transaction 的真实目标和入账争议 | 生产专用，transaction_targets 须满足声明，授权审批、Adapter 和对账人分工 | 未知时核对原流水，争议阻断取消。获权人可处理残余并留下金额、理由和责任人 | saga-manual disputed、U |
| 材料与 OCR | 第二轮生产预检允许 sheet_write、recognize，第三轮按维护者决定新增 workbook，仍需对应授权与供应商配置。开发扩展不自动迁移 | 费用未知记住取消，原证明核清前不发新动作。重启后沿用原请求和摘要 | parity ocr、service_ocr c5 |
| 包内子服务、信号等待 | 显式服务版本和转交授权。内部服务限计算、交互、等待与内部调用，不能借父请求越权 | waiting_child、waiting_signals 按原调用键、信号来源恢复，迟到结果不能改变已生效决定 | children、delegated、S |
| 错配的 effect 和 target、动态越权或未知依赖 | 不支持。声明可见时预检拒绝，只有处理器运行时才确定的组合在准备动作前拦截 | 根据错误修正声明或绑定，重新预检。未声明业务操作由包作者修复，不自动重试 | offer、production_gate、parity same |

## 使用方法

以同一个 Host 和目标剖面执行以下命令。剖面只包含目标能力，无需部署密钥。没有目标参数时可以构建开发专用包。显式指定目标时预检临时 ZIP，构建拒绝不覆盖既有输出。签名会改变 ZIP，最终以交付文件的摘要和目标准入回执为准。

```sh
node sdk/domain/cli/devdesk-domain.mjs compile-model "$MODEL" --out "$SOURCE" --target "$PROFILE" --host "$HOST"
node sdk/domain/cli/devdesk-domain.mjs check "$SOURCE" --target "$PROFILE" --host "$HOST"
node sdk/domain/cli/devdesk-domain.mjs build "$SOURCE" --out "$ZIP" --target "$PROFILE" --host "$HOST"
node sdk/domain/cli/devdesk-domain.mjs preflight "$ZIP" --target "$PROFILE" --host "$HOST"
```

[内核](../../../../crates/core/src/service_runtime/capability.rs)判定操作与参数组合，[部署预检](../../../../crates/host/src/cluster/offer.rs)补齐环境和依赖事实，[SDK](../../../../sdk/domain/cli/devdesk-domain.mjs)调用目标 Host。离线预检通过只说明静态要求满足。第三轮还要对选定行业包核验实际身份、真实目标流水、故障恢复及独立复算。
