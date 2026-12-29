# HTTP、认证、SSE 与 CLI 入口

[main.rs](../../../crates/host/src/main.rs) 是进程入口。参数里有 `--role` 时转到[集群角色](cluster-roles.md)，否则执行离线运维命令或启动开发 Host。本页说明开发 Host 的路由、鉴权、事件流和命令行。RPC 参数见[RPC 参考](../../design/reference/rpc.md)。

## 1. HTTP 路由

| 方法与路径 | 处理器 | 职责 |
|---|---|---|
| `GET /session/audit` | `audit_page` | 分页读取会话审计记录 |
| `GET /connection` | `connection` | 返回连接策略、认证需求与公开地址信息 |
| `POST /session`、`DELETE /session` | `session`、`revoke_session` | 建立认证会话（签发/核验浏览器连接 Cookie）与撤销会话 |
| `POST /rpc` | `rpc` | 统一 JSON-RPC 入口（校验 `id` 与对象参数，附带提交回执与受控错误诊断） |
| `GET /oauth/integrations/callback` | `integration_oauth_callback` | 接收外部集成 OAuth 2.0（PKCE S256）回调 |
| `POST /setup` | `setup` | 在 `--setup` 模式下选择数据目录并初始化打开 `Workspace` |
| `POST /shutdown` | `shutdown` | 经 `Lifecycle` 校验后发起受控停机与 worker 排空 |
| `POST /drain`、`GET /drain` | `drain::start`、`drain::status` | 排空停机：不再开始新轮次，等运行中的轮次和已接纳的写入结束后退出，不设截止时间。有写入在途时返回 `active_writers` |
| `GET /capabilities` | `capabilities` | 汇总 `domain_protocol::Capabilities::current()`、worker 限制、7 种 Harness、Docker 沙箱与生命周期状态 |
| `GET /events` | `events` | 按项目或全局作用域订阅有界业务事件失效 SSE 尾流（`HEAD` 供页面桥核对授权） |
| `GET /domain-events` | `domains::events` | 订阅目录时钟和已启用领域的各自代次 |
| `GET /domain-assets/{domain_id}/{epoch}/{digest}/{*path}` | `domains::asset` | 按领域、代次、包摘要及安全相对路径读取同源领域资源 |
| `GET /domain-sandbox/{domain_id}/{epoch}/{digest}/{contribution}` | `domain_sandbox::frame` | 验证绑定后返回带独立 CSP 的隔离页面 |
| `GET /sandbox-assets/{asset_token}/{*path}` | `domain_sandbox::asset` | 按短时资产令牌提供允许加载的资源 |
| `POST /service/chunk`、`GET /service/{file,events,feed}` | `services::*` | 领域服务的分块上传、文件下载、事件与变更流 |
| `/v1/projects/{project}/services/{service}/versions/{version}/...`、`/v1/requests/{request}/...` | `services::rest::*` | 领域服务 REST 接口：服务描述、OpenAPI、提交、查询、命令、上传、结果与交互。见[领域服务 API](../../design/reference/domain-service-api.md) |
| `POST /materials/chunk`、`POST /materials/content` | `materials::*` | 材料分块上传与取回，每块重新核验会话、项目与领域租约 |
| `GET /artifacts/{id}` | `artifact` | 按明确项目作用域与产物 ID 核验 SHA-256 后流式返回封存产物（拒绝任意宿主路径） |

启动时提供 `--web-dir DIR`，Host 会托管打包好的 Web Core 静态资源。未指定时只提供协议接口。

## 2. 安全边界：Host / Origin / Cookie / Bearer 认证

- **监听规则**：默认监听 `127.0.0.1:4317`。监听非回环地址时，必须用 `--public-url http(s)://主机:端口` 指定客户端连接地址（不含路径、账号或查询参数），并设置环境变量 `DEVDESK_ACCESS_TOKEN`（32–512 位非空白 ASCII 字符）。本机监听未设置该变量时，Host 使用本机连接密钥文件，路径可用 `--bootstrap-file` 指定。
- **服务调用者**：`/v1` 接口使用 Bearer 令牌，不建立 Host 会话。
- **请求鉴权**：受保护的浏览器路由核对 `Host`、`Origin` 和认证会话 Cookie。隔离 iframe 使用页面资产令牌。Web Core 持有独立的桥接凭证，Host 按包声明、领域代次和项目归属校验经桥接的请求。参见[领域页面授权代码](../../../crates/host/src/domains/sandbox.rs)。
- **诊断日志**：`rpc` 对存储错误（`storage` / `storage_busy`）、领域对象清除阻断（`domain.entity.purge`）与慢失败保留结构化诊断，不记录凭据或请求正文。

## 3. 共享事件尾流与准入

- `EventHub` 订阅存储提交提示，按作用域维护有界失效尾流。有界窗口以外的游标收到 `stream.reset`，随后从权威查询恢复。旧式精确历史回放共用有界的历史页与变更唤醒。见 [事件中心](../../../crates/host/src/transport/event_hub.rs)。
- `ConfigurationClock` 通过 `watch` 广播配置目录时钟，工作台的目录通知及全局失效提示共享同一连接。
- `EventAdmission` 分别限制浏览器 HTTP/1 连接池（4）、认证会话（384）、进程（512）和精确回放（16）的并发流。响应结束或客户端离开时释放已占用的额度。见 [事件准入](../../../crates/host/src/transport/event_admission.rs)。

## 4. CLI 子命令与启动选项

下面是开发 Host 的全部命令。`--role` 的参数见[部署](../../runtime/deployment.md)与[发布与升级](../../runtime/releases.md)。

```bash
# 启动常驻服务（--setup 允许在 Web 初始化页选择数据目录；--prepare-credentials 要求启动前凭据校验通过）
devdesk-host [--data PATH | --setup] [--host IP] [--port 4317] \
             [--public-url http(s)://HOST:PORT] [--web-dir DIR] [--bootstrap-file PATH] [--prepare-credentials] \
             [--builtin-packages DIR [--enable-builtin-packages]] \
             [--trial-web-root DIR --trial-browser FILE]

# 以 JSON 打印本 Host 能力快照（供 Domain SDK 构建期核对与发布归档使用）
devdesk-host capabilities --print
# 同上，并附处理器与 RPC 的说明信息
devdesk-host capabilities --describe

# Linux 沙箱策略（AppArmor 等）打印、检查与安装
devdesk-host sandbox-policy --print|--check|--install

# macOS 钥匙串条目显式交互授权（支持 github、integration-secret:<UUID> 或模型凭据引用）
devdesk-host --data PATH --authorize-credential REFERENCE

# 离线存储升级
devdesk-host storage plan --data PATH
devdesk-host storage migrate --data PATH
devdesk-host storage upgrade-global --data PATH
devdesk-host storage rollback --data PATH

# 备份、恢复到新目录、核对后准入
devdesk-host storage backup --data PATH --out BACKUP
devdesk-host storage restore --data PATH --from BACKUP
devdesk-host storage admit --data PATH --reconciliation FILE

# 打印版本
devdesk-host --version
```

相关验证：`tests/entrypoints/http_contract.py`、`tests/entrypoints/event_tail_contract.py`、`tests/entrypoints/lifecycle_contract.py`。安全架构见[安全设计](../../design/security.md)。
