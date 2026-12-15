# 领域服务接入参考

本页对应单 Host 的 [服务实现](../../../crates/host/src/services/mod.rs)、[包清单](../../../schemas/domain-package.schema.json)和[独立网站示例](../../../tests/fixtures/domain-services/site/server.py)。整体职责见[领域平台](../domain-platform.md)。协议号、包版本与服务版本各自独立。以下请求均经 `POST /rpc`，使用带 `id` 的 JSON-RPC 2.0。

## 发布和身份

1. 管理员安装并激活经过审查的领域 ZIP，创建或选择属于该领域的项目。核对受管 SDK、项目的 L1 配置与授权。正式 Host 需要将 `DEVDESK_SDK` 指到解压的 SDK 根目录，并用 `DEVDESK_PYTHON` 指定装好材料依赖的 Python。
2. 可信操作员使用 Host 会话调用 `service.publish`。参数为 `project_id`、`service`、整数 `version` 和布尔 `enabled`。发布绑定包摘要。激活新包后显式发布新摘要。停止受理时设为 `false`，保留既有请求的查看、答复、取消和下载。
3. 操作员用 `service.grant` 为网站后端签发限定项目、服务和版本的凭据。除三项范围外还需 `source`、`subject`、`role`，可选 `ttl_seconds`。默认一天，最多 30 天。返回 `grant_id`、`token`、`expires_at`。只在签发响应中返回明文。撤销用 `service.revoke` 和相同范围、`grant_id`。
4. 网站后端为每个用户选择与已认证身份匹配的凭据，设置 HTTP 头 `Authorization: Bearer <token>`。凭据不得转交浏览器或放入 URL。服务凭据不能用于管理操作或通用 Host RPC。浏览器只连接自己的同源网站后端。跨网络部署需为后端与 Host 配置受保护的传输和可信反向代理。

| 角色 | 可执行操作 |
|---|---|
| `requester` | 自己的上传、草稿、受理、状态、事件、取件、签收和取消 |
| `reviewer` | 同来源中指派给复核角色的待办与已参与的请求，按待办合同提交补充或修改 |
| `approver` | 同来源中的送审稿与审批，不能下载原件。不能以发起人或本单复核人的身份代签 |
| 自带工作台 | 通过现有 Host 会话、项目、包和页面租约校验。业务操作再核对声明的目标、版本、读写类别、受限字段和已有权限 |

这是网站后端代表已认证人员调用的模式。测试站点的具名账号和自动点击是模拟人员决定。部署方负责核实网站登录身份及角色归属。配置专用项目签署策略时，服务签署路径拒绝使用普通网站授权代替更严格的人员策略。

## 发现、短操作与提交

`service.list` 只需 `project_id`。其他调用均带 `project_id`、`service` 和整数 `version`。先用 `service.describe` 读取输入、输出、文件数量和允许的模式。公开响应隐藏内部处理器、底层 RPC 和材料操作绑定。

| 调用 | 参数与结果 |
|---|---|
| `service.query` | 对清单声明的主体私有资源传 `resource`、`target`，返回 `value` 和 `revision`，初始版本为 0 |
| `service.command` | 传同一资源、`expected_revision`、`command_id` 和 `input`。校验资源 Schema 后条件写入。重放同一命令返回原回执 |
| 自带工作台的 `service.query/command` | 携带清单中声明的 `operation` 和 `input`。由 Web SDK 映射，Host 重新解析并执行原有会话和沙箱检查。外部凭据不能自由选择工作台底层 RPC |
| `service.submit` | 传 `request_key`、`input`、有序 `files`，可选 `interaction_mode`。省略模式为 `none`，仅支持交互的服务须显式传 `interactive`。返回编号、冻结摘要、有效模式、游标及事件路径 |
| `service.get`、`service.list_requests` | 单笔用 `request_id`。列表接受 `limit` 及返回的 `next_cursor` 作为 `cursor`。每笔包含 `status`、`revision`、`progress`、`interaction`、`files`、`result` 和 `error` |

在项目、服务版本、来源和主体范围内，重试提交应使用原来的请求键和同一份输入、模式、文件顺序。成功受理后断开 HTTP 不会取消任务。改动同键输入会收到 `idempotency_conflict`。更换服务版本会进入独立范围。

## 文件、事件和决定

1. `service.upload.begin` 传 `name`、`size`、`sha256`、`command_id`，得到 `upload_id`、`offset`、`chunk_size`、`expires_at`。每块用 `POST /service/chunk`，查询参数含三项范围、上传编号、偏移量、该块 SHA-256，正文是原始字节。按回执中的新偏移量续传。单文件上限 64 MiB。
2. `service.upload.commit` 或 `service.upload.cancel` 传 `upload_id`。提交核对完整文件后返回 `file_id`。在 `service.submit` 中传字符串数组 `files`，不用本机路径。
3. `GET /service/events` 带三项范围与 `request_id`。事件 ID 是从 1 开始的请求内 `seq`。重连可用 `Last-Event-ID` 或 `cursor`。到达终态事件再关闭流。客户端以请求和序号防重，遇到无效游标用快照重新定位。单 Host 当前最多 64 个服务订阅。请求查询、答复和取消使用不同通道。
4. `service.respond` 传 `request_id`、`interaction_id`、待办的 `revision`、`command_id`、`action` 和符合 `interaction.schema` 的 `answer`。送审还必须传 `sha256`。过期或已关闭的待办、错误版本或错误摘要均不得生效。选择退回要重新审阅新版。可声明 `ttl_seconds` 和审批所需的不同主体数量 `quorum`。
5. `service.files` 以 `request_id` 及可选分页返回 `input`、`intermediate`、`final`。使用 `GET /service/file`，传同一范围、请求、`file_id`、`revision`，核对响应 ETag 与文件 SHA-256。下载后另调 `service.acknowledge`，传请求、文件、修订、摘要及命令键。签收不代替审批。
6. `service.cancel` 只需请求编号和命令键，可附 `reason`。所有未终结请求均可申请取消。先存入 `cancelling`、关闭待办，再核对在途的子进程、工作流和已发生费用。终态为 `cancelled`、`completed` 或 `failed`。终态后取消只返回已有结论。

## 领域实现和恢复

在 `domain.json` 顶层声明 `services`。无界面服务可参考[来件登记](../../../tests/fixtures/intake/build.py)与[处理器](../../../tests/fixtures/intake/service.mjs)。一个服务包含本包命名空间内的 `id`、正整数版本、标题、允许模式、输入 Schema 和注册的 Worker 处理器。可另列材料能力、短操作及结果 Schema。

Worker 以 `request_id/mode/input/files/state/receipt` 为输入，每次返回新状态、进度和一个效果。Host 负责授权、执行与保存回执。可用效果包括 `material`、`file`、`interaction`、`workflow`、`business`、`wait`、`continue`、`complete` 和 `fail`。新领域的字段、文档模板、质量判定、签署前置条件和呈现逻辑留在包内。通用内核不识别具体领域 ID。

请求账本位于数据集的 `core/domain-services.sqlite3`。事件、决定、重放索引、交付版本和请求状态使用同一事务。材料及原工作流签署仍由项目库保存。备份或回退必须连同领域注册表、项目库和文件一起处理。在途请求使用受理时的服务处理器，原包不可取时报告阻塞。先停新单并排空或核清副作用，再切换运行版本。

当 `pending=receipt_unknown` 时不得重发计费操作。受管 OCR 配置可指定私有 `receipt_directory` 和各引擎的 Ed25519 公钥 `receipt_public_key`。经可信通道导入原幂等键对应的签名凭证，核对来源、模型、版本、额度与全部可能计费的尝试。凭证缺失或不匹配则继续待核对。格式及反例见[提供方模拟](../../../tests/entrypoints/service_ocr.py)。
