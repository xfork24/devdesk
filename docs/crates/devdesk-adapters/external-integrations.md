# HTTP、MCP、OAuth 与 Skill 接入

本专题把用户采用的外部集成来源、项目账户绑定与工具定义转化为受管沙箱内的外部调用。Rust 层负责参数与 Schema 校验、凭据注入、OAuth 生命周期、Docker 容器管理与结果审计；实际 HTTP / MCP 协议传输由独立受管脚本执行。

## 1. 受管执行入口与运行时资产

- **[integrations.rs](../../../crates/adapters/src/integrations/integrations.rs)**：`NativeTools` 实现 `devdesk_core::ports::ToolExecutor`。在启动容器前核验工具定义、输入 Schema、项目账户绑定、权限 Profile 与运行资源；随后在调用方所属 Docker 沙箱中执行并通过 `poll` / `inspect` / `cancel` 管理生命周期。
- **[runtime/tool-worker.mjs](../../../crates/adapters/runtime/tool-worker.mjs)**：独立受管 Node 执行器（与配置目录严格隔离），受 `max_result_bytes`（默认 1 MiB）与 `timeout_ms`（默认 30s）约束，并显式跟踪远端副作用状态（初始 `effect = 'not_applied'`），防止将外部协议逻辑混入用户 JSON 配置作为任意脚本运行。

## 2. 协议支持与 OAuth 2.0（PKCE S256）

| 能力 | 实现模块与安全约束 |
|---|---|
| HTTP / OpenAPI | 固定服务来源、输入映射、受管认证 Header 注入（禁止工具参数覆盖认证头）、结果体量与文件完整性校验；校验目标地址、私网 DNS 解析与重定向边界 |
| MCP | 固定协议版本、目录发现（远端工具目录变更需重新发布，禁止在原工具身份下静默替换描述）、请求 ID 关联，并拒绝未支持的双向交互 |
| OAuth（PKCE S256） | **[integration_oauth.rs](../../../crates/adapters/src/integrations/integration_oauth.rs)**：生成 PKCE S256 challenge 与 state，经 Host `/oauth/integrations/callback` 接收授权码，完成令牌交换、刷新、撤销与原操作身份核对 |
| 出站 Webhook | [outbound_http.rs](../../../crates/adapters/src/integrations/outbound_http.rs)：只允许向公网地址发送 HTTPS POST，不跟随重定向 |
| 双 Host 通信 | [peer_link.rs](../../../crates/adapters/src/integrations/peer_link.rs)：经本机套接字或双向认证 TLS 传输，发送载荷前先验证监听方 |
| Skill 包导入 | 校验 Markdown、ZIP 归档与固定 Git commit 材料，保留来源与依赖元数据，准备只读容器挂载 |

## 3. 结果审计与未知副作用边界

- 调用结果保留原始 `call_id`、结构化响应、产物文件与远端效果分类；写操作超时或容器异常中断绝不视为“未发生”，而是保留 `Unknown` 交给 `core` 的核对路径处理。
- Schema 校验失败仅返回定位路径与有界错误摘要，绝不将敏感参数正文或认证头写入日志或错误信息。

相关验证：[tool_integrations.rs](../../../crates/adapters/tests/tool_integrations.rs)、[integration_operations.rs](../../../crates/adapters/tests/integration_operations.rs)。安全设计见[安全设计](../../design/security.md)。
