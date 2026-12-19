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

## P2 W4 经验与 RSI

| 项 | 结果 | 验证 |
|---|---|---|
| P2-1 C4 评审合同 | `review_workflow_contract`：输入 `feedback`，1–4 个步骤，末步 `review` 且输出 `receipt`，全部步骤由评审角色执行、只读锁、无可写路径和工具；`validate_reviewer` 对每一步检查只读锁 | core 3 个单测 |
| P2-2 C5 检查操作 | `ImprovementOutputCheck.op`：`equals`（默认，序列化时省略以保持旧字节不变）、`present`、`schema_valid`、`step_completes_without`；`rpc.schema.json` 同步 | domain 3 个、driving 内联检查 |
| P2-3/4 C1 类型化 | 先提交黄金 JSON 往返测试，再引入 `ImprovementRequestData`（带 `extra` flatten，保留未知字段，`reason_code` 区分“缺省”和“null”）。**只在 `run()` 槽位和候选摘要检查处采用**，其余约 370 处字符串键访问没有逐一替换（行为不变前提下收益小、风险大） | domain 6 个测试 |
| P2-5 C2 拆分 | `verify_candidate` 抽出 `check_outputs`（逐项检查，返回 `CheckedOutputs`）和 `verify_skill_runtime`（Skill 岗位验收：冻结 Agent、模型和 Harness 一致、精确 Skill、普通使用、失败证据）；`adopt` 抽出 `plan_skill_adoption` 和 `plan_workflow_adoption`。**没有引入 `AssetVerifier` trait**：三类资产的差别集中在两处，函数拆分已经可读，trait 只会多一层间接 | core improvement 17 个单测；adapters `orchestration improvement` 14 个集成测试 |
| P2-6 C3 采用方式 | `AdoptionMode {auto, human, canary}` 加进策略（`auto` 不序列化，旧策略字节不变），`human` 等同 `require_human_decision`；`rpc.schema.json` 加字段；回执页显示“采用方式”。`require_human_decision` 对所有资产早已生效 | core 单测、`tsc`、prettier |
| P2-7 C9 观察词汇 | `Observation` 由 5 值枚举改成开放键新类型，反序列化时按词汇表校验；词汇、触发词和摘要移到数据文件 `crates/domain/src/agents/observations.json`，Rust 代码里不再有 `schema`/`migration` 这类工程词。交付类型 schema 的枚举由词汇表生成，`rpc.schema.json` 改为键模式。**没有搬到 `plugins/software-development/catalog/`**：词汇表要在 Host 启动时可用，而领域包目录由包生命周期管理，改动面大；换一个领域时提供另一个 JSON 即可 | domain 2 个测试；adapters `governance` 经验用例；`check-defaults.sh` |
| P2-8 C6 lesson 存储 | 项目库基线 **v65 → v66**。**偏离设计：没有建 FTS5 表和聚合表。** lesson、使用事实、结果事实都是治理记录（`agent_lesson`、`lesson_use`、`lesson_outcome`），基线只加三个按 subject/状态/lesson 编号的部分索引。原因：FTS5 虚拟表带影子表，会让 `v64→v66` 迁移逻辑（按表比对）变复杂；每个 subject 的 active lesson 数量有限，排名在内存里做（BM25 加字面词、步骤键、失败码、新近度、Wilson 下界、置信度，留一个名额给样本不足的 lesson）。使用与结果事实以 `use_id` 为键、不可变，热点 lesson 不产生修订冲突 | domain 8 个排名/校验测试；adapters `lessons` 集成测试（存储、按 subject 检索、聚合、重复写入被拒）；`project_storage` 里 v64、v65 库被拒绝；`schema_migration` 目标改为 v66 |
| P2-9 C7 注入 | `task_lessons` 不要求上下文协议和工作所有者，只要有 subject 且 RSI 未关闭；lesson 与使用事实在同一次派发准备提交里写入，并冻结在 `intent.data["lessons"]`；恢复路径把冻结的 lesson 并入原请求以核对摘要；`provider_turn_text` 把 lesson 渲染成独立的“只读经验教训”块。**撤销检查**：发送前只检查每条冻结的 lesson 是否仍为 `active`，排名和计数漂移不再触发 `experience_revoked` | core 测试“排名漂移不撤销、失去 active 才撤销”；adapters 渲染测试。**没有跑通整条派发的集成测试**（要真实会话、绑定和注入 Harness），P5/P6 的真实 Host 里才会走到 |
| P2-10 C8 提炼 | 已做：`LessonOperation`（add/update/retire/merge）及其校验（提议者不能自带身份、状态或 subject）；`plan_lesson_operations`/`apply_lesson_proposal`（证据快照须属于该 Agent、新 lesson 以 candidate 起步，证据≥2 或置信度≥0.7 或人工批准才 active；update/merge 把旧的置为 superseded；幂等）；`LessonsRecorded` 转移（仅 Proposing→Finished，且带 lesson 授权的请求不能发布资产）；`judge_lesson_outcome`（有害率达 40% 且使用≥5 次自动 suspended，停用后不再被检索）。**未做**：`ImprovementPolicy.lesson` 授权字段、周期/失败/讨论触发、驱动器把提议者输出接到 `apply_lesson_proposal`、`observe_*` 观察器和 Agent 工具 `agent.lesson.*`。原因：这些要同时改匹配、准入和驱动器三处，没有真实 Host 无法验证 | domain 3 个、adapters 3 个集成测试（增改合并退役、越权被拒、有害结果自动停用） |
| P2-11 C10 灰度回滚 | `canary_rollback`：以协调者身份（`improvement-coordinator`）调用既有回滚，用刚重算的预演，幂等（已回滚则跳过）；采用后真实使用失败且策略为 `canary` 时，先回滚再记录失败。**没有 K 次运行和基线失败率比较**，只对“使用失败”这一个信号 | 编译与单测；**没有整条采用→使用失败→回滚的测试** |
| P2-12 C11 自动合成 | **未做。** 需要在 `prepare_improvement_failure` 里计数、用真实运行合成用例，并依赖真实失败数据 | — |
| P2-13 C12 元策略 | `improvement_meta`：七条规则的纯判定（深度、人工确认、评审者来源、冻结历史、不放宽、在途唯一），策略校验接入第 2 条（目标不得在自己的闭包内）。其余几条没有接进准入，因为需要枚举项目内所有策略和在途请求 | domain 3 个测试 |
| P2-14 C13 测试 | 状态表全域测试：每个 `(资产, 状态, 事件)` 要么合法要么被拒，确定、不改资产与策略、仅采用会改策略修订，终态不接受任何事件。**没有引入 `proptest`**（依赖审查未做，穷举已覆盖状态表）；三环路端到端未做 | domain 2 个测试 |

### 没有验证的

- lesson 注入、结果观察、canary 回滚都没有在真实 Host 上走过。
- 提炼器没有接到策略和驱动器，当前只有网关函数，没有人调用它。
- C11 没做；C12 只接了一条规则；C13 没有 proptest 和三环路。

### 门（P2 检查点）

中门分两段跑完：单元测试全过；adapters 集成、engineering、host 合计 1056 个用例，只有 1 个失败——`workflows.rs` 里断言项目库版本为 65 的用例，随基线升级改为 66，并把“上一版库被拒绝”的用例从只测 v55 扩到 v55 和 v65，重跑 13/13 通过。门里另外暴露两处自己引入的问题：`domain` 层不得使用 `std::sync`（架构检查），所以观察词汇改为按需解析；`schema.sql` 里 lesson 索引必须放在“源依赖索引”块之前（有测试按标记截取该块）。
