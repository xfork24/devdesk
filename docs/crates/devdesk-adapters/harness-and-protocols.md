# Harness 协议与 Docker 容器

这里把 core 的 SessionStart、TurnDispatch 等请求转换成真实进程操作。理解顺序是 Harness 端口实现 → 协议连接 → Docker 资源，不要从一条 Docker 命令推断业务状态。

## 会话启动

[harness.rs](../../../crates/adapters/src/harness.rs) 提供受管 Harness 和路由实现，[harness_startup.rs](../../../crates/adapters/src/harness_startup.rs) 处理启动阶段。请求携带确定的会话、运行安装、权限和连接信息。

适配器为会话准备私有目录及运行输入，使用 DockerSandbox 创建容器，再由 JsonlProcess 建立协议连接。安装镜像可共享，状态和连接按会话区分。

会话恢复按 Harness 提供方和适配器协议主版本判断兼容性。同协议的 Host 重新构建后，会话可继续使用原有上下文。构建摘要用于审计和运行时协议探测缓存，冻结权限资产仍需匹配。

## 协议转换

[jsonl.rs](../../../crates/adapters/src/jsonl.rs) 管理请求 ID、读写、等待和消息帧。Docker 的 attach_command 生成 `docker start --attach --interactive`，使 Host 经标准输入输出连接容器内程序。

| core 操作 | 供应商转换 |
|---|---|
| 打开或恢复会话 | Codex `thread/start` 或 `thread/resume`，DSH 会话准备，Pi 固定会话 ID 后读取 `get_state`，OpenCode、mcode 和经桥转换的 ZCode 使用 ACP `session/new` 或 `session/load` |
| dispatch_turn | Codex `turn/start`，DSH 与 ACP `session/prompt`，Pi `prompt`。ZCode 桥把 ACP 请求转成原生 `session/send` |
| poll_session | 将通知、响应、交互和终态转换成 ConversationObservation |
| answer_tool_call | 回复 Codex / DSH 原工具请求、Pi 扩展对话，或 OpenCode、mcode、ZCode 的 MCP 请求 |

[harness_pi.rs](../../../crates/adapters/src/harness_pi.rs) 将 Pi 的输入接纳、消息增量、工具与 `agent_settled` 映射为消费及终态观察。启动时先核对冻结权限扩展的装载确认。宿主工具的参数、授权和回执仍走 core 的工具执行路径。

[harness_acp.rs](../../../crates/adapters/src/harness_acp.rs) 负责 ACP v1 握手、模型核对、恢复、流式输出、审批和终态。ACP 的 `session/prompt` 在轮次结算时应答，运行中的更新按当前轮次送入 core。[harness_acp_setup.rs](../../../crates/adapters/src/harness_acp_setup.rs) 为三个驱动装配各自的会话配置与冻结策略。ZCode 还通过[容器内协议桥](../../../permissions/backends/zcode/bridge.mjs) 订阅原生事件，将输入接纳、消息与停止转换到公共 ACP 路径。

[harness_bridge.rs](../../../crates/adapters/src/harness_bridge.rs) 在主 API 之外监听 MCP。worker 在提示派发前把令牌绑定到唯一轮次。调用入队会唤醒调度，核心按冻结工具锁执行并保存回执。相同请求 ID 和参数可取得原回执，换参或迟到调用会被拒绝。取消和终态撤销该轮令牌。ACP 日志按协议结构脱敏，正式回执留在 core 的审计链。

已选 Skill 以只读方式挂载。MiniMax Code 通过它原生支持的 `/state/mcode/skills` 读取文件，Host 按同一份冻结权限检查工具及文件路径。

驱动能力以 [HarnessTraits](../../../crates/domain/src/runtime.rs) 和 [适配器能力注册](../../../crates/adapters/src/harness.rs) 为准。六种驱动分别登记身份、会话历史归属和工具传输，并可在获得根编排权限后派发业务步骤。更改驱动时核对断网握手、输入接纳、工具、取消和恢复，再更新模板、Schema 和验证入口。

`provider_turn_text` 选择已经准备好的任务输入；供应商线程恢复时避免把同一历史正文再重复注入。协议日志和正式响应应分别处理。

## Docker 原语

[docker.rs](../../../crates/adapters/src/docker.rs) 定义 ContainerSpec、ContainerReceipt 和 DockerSandbox。ContainerSpec 包含项目、会话、操作身份、镜像、挂载、网络和命令。operation_id 同时帮助识别同一操作的容器。

create/inspect/start/attach 完成启动，logs/logs_split 读取输出，stop 核对不再运行，remove 在停止后删除并核对结果。移除容器不删除共享镜像。Agent 不获得 Docker socket。

权限在实际挂载和进程环境中落实。路径检查、敏感错误脱敏和资源身份核验是适配器责任，但“是否允许派发这个步骤”已经由 core 判断。

## 中断时看什么

连接断开、进程退出和工作流完成是不同事件。适配器返回观察结果，core 决定是否需要核对、失败或接纳。stop/cleanup 接口应提供实际停止与移除信息，不能仅返回“已发送停止命令”。

验证入口：harness.rs 中的协议转换测试、[docker_resources.rs](../../../crates/adapters/tests/docker_resources.rs)、[原生验收脚本](../../../tests/entrypoints/native_acceptance.py)。原生协议检查不等于真实模型推理成功。
