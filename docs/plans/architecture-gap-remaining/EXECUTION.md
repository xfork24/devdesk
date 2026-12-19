# W1–W4 遗留工作执行记录

按 [联合执行清单](../joint-execution/PLAN.md) 逐项执行。每项写：做了什么、验证、没验证什么。

## P0 准备

| 项 | 结果 |
|---|---|
| P0-1 `scripts/check/check-gap.sh` | 新增，`--fast/--mid/--full`。快速门（fmt、clippy、架构、文档、RPC 清单、Node reducer）依赖已编译时约 18 秒，冷编译约 1–2 分钟。文档检查只容忍既有的 3 条失效链接 |
| P0-2 A1 起点失败的 Node 用例 | **产品回归，不是测试过期。** 新签的 H1 取代旧定义时，`domain-onboarding` 的 reducer 在“尚未授权”分支直接发出新授权稿，没有先停掉按旧定义发出的委托，旧授权可能活到新授权批下来之前。修复：新定义（`proof` 不同）出现且有在途票据时，先 `cancel_call`，停稳后再走授权。`service_lifecycle_reducer.mjs` 11 项全过 |
| P0-3 A2 W1-10 余项 | 结论：`repository_effect_` 前缀、`git-operations` 目录、`project_migration` 的 `repository` 目录是已落盘的名字，**不改**。原因：改名要迁移已有数据，而项目基线按规则“旧库拒绝、不迁移” |
| P0-4 脚本迁出计划目录 | `domain-onboarding-orchestration/e2e-run/` 里的脚本、JSON、输入图、证据文件迁到 `tests/e2e/pile_driving/`；计划目录只留 Markdown。日志放本机 `target/e2e-archive/`（未入库） |
| P0-5 执行记录 | 本文件；`architecture-gap-acceptance/EXECUTION.md` 在 P5 创建；领域接入的记录写进 `domain-onboarding-orchestration/EXECUTION.md` |

未验证：全量 `cargo test`（按约定每阶段最多跑一次，放在阶段末）。

## P1 W3 外部平台契约

| 项 | 结果 | 验证 |
|---|---|---|
| P1-1 A3 计划预览列出受影响的在途票据 | `query.workflow.change.preview` 结果新增 `affected_tickets`：在受影响步骤上发出、仍在等待的委托（票据号、请求键、入口、目的地、修订、状态、发出的执行）。只读，不改变任何行为 | core 单测 `a_plan_preview_names_only_the_pending_tickets_of_affected_steps` |
| P1-2 A5 会签 | `composition_tests` 新增：不同主体完成会签、同一主体重复被拒（`interaction_closed`）、旧票迟到答复被拒、过期被拒。决定带 `assurance: host_session` | 3 个新测试通过 |
| P1-3 B2 `/service/feed` | 全局游标（`events` 表 rowid）、`wait=`（≤30 秒）长轮询、按范围和请求可见性过滤；游标越过不可见事件，越界游标返回 `invalid_params`；等待中的请求全局 ≤64。登记进 `rpc_contracts.json`、`service-api.schema.json`（`ServiceFeedPage`）和接入参考 | 3 个单测：顺序与续传、范围/所有者隔离、越界与 wait 上限 |
| P1-4 B3 令牌轮换与限流 | `service.rotate`（重叠窗口默认 1 小时，上限 24 小时；同主体、来源、角色、组织；一个令牌只轮换一次；签署角色不可轮换）、`service.grants`（列出，不含明文，带 `last_used_at`，最多滞后 60 秒）、同一令牌认证失败 10 次/60 秒或全部令牌合计 200 次后 `rate_limited`（429，`Retry-After: 60`），有效令牌不受影响 | credentials 3 个、throttle 3 个、composition 1 个单测 |
| P1-5 B6 余项 | 夹具网站的签署界面改为取 `interaction_link` 并显示 Host 链接，不再对签署角色调用 `respond` | 语法检查与 prettier；没有在浏览器里点过（P5 实机脚本覆盖） |
| P1-6/7 B4 `@devdesk/service-client` | `sdk/service-client/`：类型由 `generate-types.mjs` 从 `service-api.schema.json` 生成（`--check` 在测试里强制最新），客户端含 RPC 重试（429/503 遵守 `Retry-After`，网络错误指数退避）、断点续传上传（掉线后向 Host 询问已收偏移再继续，重放的块按 Host 语义接受）、下载摘要校验、SSE 断线重连（不重复事件，终态结束）、feed 长轮询、`verifyWebhook`。随 SDK 包发布（`package.sh`） | `tests/entrypoints/service_client.mjs` 10 项，对假 Host |
| P1-8 B5a 依赖选型 | 见下。选定：自写 POST-only 客户端，复用已有 `rustls`（ring），仅新增 `webpki-roots`（根证书数据，无代码依赖树） | — |
| P1-9 B5b webhook | `outbound_http`（adapters）：只允许 https 加域名，解析一次、**任一**结果非公网即拒、连接已核实的地址（防 DNS 重绑定）、不跟随重定向、头注入与超大载荷被拒；host `webhooks`：`service.webhook_create/revoke/webhooks`，事件与 outbox 行同事务写入（唯一 `(webhook, event)`），事务外投递，HMAC-SHA256 签名加时间戳，退避重试，8 次后 dead，租约到期用同一投递号重发，撤销放弃积压；账本升到 user_version 2 | adapters 8 个、host 9 个单测（含 RFC 4231 向量、各类私网/元数据/IPv6 映射地址、掉线租约） |
| P1-10 B7 IdP 断言 | `service.idp_register` + `service.respond` 带 `assertion`/`signature`：Ed25519、绑定请求/交互/修订/摘要/动作、有效期 ≤5 分钟、nonce 一次性、IdP 只能签获准的角色、只有请求所属的网站可转交；决定记 `assurance: idp_assertion` 和 `issuer`。调用方自带的内部标记被丢弃 | 6 个单测，其中 13 种错误断言逐一被拒且不留记录 |

### B5 依赖对比（P1-8）

| 方案 | 新增依赖 | 复用 `rustls` | 按地址做 SSRF 过滤 | 判断 |
|---|---|---|---|---|
| `reqwest`（rustls） | 大：`hyper`、`hyper-util`、`tower`、`h2`、`hyper-rustls` 等一批，host 已有 `hyper` 但没有客户端栈 | 是（可选） | 要自定义 DNS 解析器，重定向和代理行为要逐项关掉 | 能力远超需要，依赖审计面最大 |
| `ureq` 3 | 中：`ureq`、`ureq-proto`，自带 `rustls` 选项 | 是 | 有 `Resolver` 钩子可过滤，但连接哪个地址由库决定，不能保证连的就是核实过的那个 | 折中，但对“只连核实过的地址”控制不够 |
| **自写 POST 客户端（选定）** | 仅 `webpki-roots`（数据 crate） | 是，已有 | 完全可控：解析一次、校验全部结果、`TcpStream::connect_timeout(核实的地址)`，SNI 用域名 | 只需 POST、读状态行，约 300 行含测试，攻击面最小 |

风险：自写 HTTP/1.1 只覆盖“发一个带 Content-Length 的 POST，读状态行”，不支持分块响应体（也不读响应体）、代理、HTTP/2。webhook 场景够用；若以后需要更多，再换 `ureq`。**你可以否决这个选择**，换库只影响 `outbound_http.rs` 一个文件。

### 没有验证的

- 真实 Host 上的 webhook 投递、feed 长轮询、令牌轮换和断言签署（P5 实机门）。
- 对真实公网 HTTPS 站点的 TLS 握手（单测只覆盖了本机明文 HTTP 与地址过滤）。
- 中门（`check-gap.sh --mid`）：**通过，931 秒**（fmt、clippy、架构、文档、RPC 清单、Node 入口、全部单测、adapters 集成、engineering、host 全量）。全量门放到 P5 后台跑。
