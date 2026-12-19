# W1–W4 遗留工作执行计划

> 2026-12-19 起按 [三计划联合执行清单](../joint-execution/PLAN.md) 逐项执行，记录写回本目录。

基线：已合入 `restore/cleanup-regressions`（原开发分支 `feat/arch-l0-l1-collab`，worktree `devdesk-arch` 已不再使用）。已完成的部分见 [architecture-gap-progress.md](../../architecture-gap-progress.md)，原始设计见 [architecture-gap-plan.md](../../architecture-gap-plan.md)。验收方式见 [architecture-gap-acceptance-plan.md](../architecture-gap-acceptance/PLAN.md)。

范围不变：组织隔离和多进程不做；`docs/plans/` 不动；签名和摘要类守卫不恢复。

## 0. 当前状态

| 工作包 | 完成度 | 说明 |
|---|---|---|
| W1 L0/L1 | 约 75% | 剩 4 项，其中 3 项是“算法迁移或大重构”，价值/风险比低 |
| W2 协作 | 约 60% | (f)(c)(a)(e) 做了；(d)(b) 没做，且依赖真实 Host 验证 |
| W3 L3 契约 | 约 50% | 事件类型常量、schema、错误码协商、`assurance`、签署角色仅限 Host（B1）、Host 深链（B6）做了；feed、SDK、webhook、轮换、IdP 断言没做 |
| W4 经验与 RSI | 约 5% | 只做了 `require_human_decision`；lesson、触发合成、灰度、递归、类型化全没做 |

**提交状态**：`b00ea068` 之后的改动（W1-4 小版本、W2 的 (c)(a)(e)、链式测试、B1/B6、文档）已按 A0 拆成三个提交，未推送。

**已知遗留缺陷**：`tests/entrypoints/service_lifecycle_reducer.mjs` 里有 1 个用例在分支起点就失败（`only an authorized current H1 may bind a ticket…`，期望 `cancel_call`，实际 `file`），与本轮无关，需要判断是测试过期还是产品回归。

## 1. 排序原则

1. 先做**不需要真实 Host 才能验证**的，再做需要的。
2. 先做**影响面小、能独立验收**的，再做跨层的。
3. 每个条目一次提交，附验收命令（见验收计划的“快速门”）。
4. 需要你拍板的事集中放在第 6 节，不在中途停下问。

## 2. 阶段 A：收口（低风险）

| # | 内容 | 验收 |
|---|---|---|
| A0 | **已完成**：提交当前工作区，拆成 3 个提交：W1-4 小版本；W2 (c)(a)(e) 与链式测试；B1/B6 与文档 | 快速门固定部分通过 |
| A1 | 判定并处理那个起点就失败的 Node 用例 | `node --test tests/entrypoints/service_lifecycle_reducer.mjs` 全绿，或标记为已知失败并写明原因 |
| A2 | W1-10 余项的结论落文档：`repository_effect_` 前缀、`git-operations` 目录、`project_migration` 的 `repository` 目录是已落盘的名字，记为“不改，原因：需要数据迁移” | 文档 |
| A3 | W2(c) 余项：计划预览里列出受影响的在途票据（只读，不改变行为） | 单测 |
| A4 | **B1/B6 脚本补验**：`domain_services.py`、`service_composition.py`、`service_handoff.py`、`service_signatures.py`、`service_races.py` 已改为经 Host 会话签署（`HostSigner`），**从未运行**。要在真实 Host 上跑一遍，修掉暴露的问题，尤其是 `service_races.py` 的 `organizations` 分支（本地会话没有组织）和重启后沿用会话 | 实机门：上述 5 个脚本通过 |
| A5 | **会签覆盖缺口**：`service_signatures.py` 去掉了“多签署人完成会签、过期票、撤销共同签署人”三段（单个 Host 操作员无法扮演多个签署主体）。用 Rust 测试补回：在 `composition_tests.rs` 里直接构造多个本地 `Access`（不同 `subject`，`local: true`）调用 `routing::respond`，覆盖会签完成、同主体重复被拒、旧票迟到答复被拒 | `cargo test -p devdesk-host --locked composition_tests` |

## 3. 阶段 B：W3 外部平台契约（每项独立，可逐项交付）

W3 已完成：事件类型常量与 `save` 守卫、`service-api.schema.json`、错误码协商（`X-DevDesk-Error-Version: 2`）、签署决定的 `assurance`。

| # | 内容 | 规模 | 风险 | 需要真实 Host |
|---|---|---|---|---|
| B1 | **已完成**（Rust 单测通过；端到端脚本未验证，见 A4/A5）：`service.grant` 拒绝三类签署角色，`respond` 对非本地会话拒绝签署角色 | S | 低 | 脚本需要 |
| B2 | `/service/feed`：全局游标、`wait=` 长轮询、范围隔离 | M | 低 | 否，Rust 单测可覆盖 |
| B3 | token 轮换（重叠窗口、`last_used_at`）和 bearer 失败限流 | M | 低 | 否 |
| B4 | 客户端 SDK `@devdesk/service-client`：先生成类型，再写客户端（重试、分块续传、SSE 续传） | L | 低 | 集成测试需要 |
| B5 | Webhook outbox 与投递，含 SSRF 规则。**你已决定必须支持**。先出出站 HTTP 客户端的依赖对比方案（现有：`axum` 服务端、adapters 里有 `rustls`；依赖审计是 `scripts/check/check-dependencies.py`，例外文件 `dependency-audit-exceptions.json` 目前为空），再做 outbox | L | 高：Host 目前没有出站 HTTP 客户端，要走依赖审查 | 部分 |
| B6 | **已完成**（Rust 单测通过；未在浏览器里点过）：`service.interaction_link` 返回 Host 深链；决定 `assurance` 为 `host_session`。余项：`tests/fixtures/domain-services/site/app.js` 的签署界面还在直接调用 `respond`，应改成跳转到链接 | M | 工作台页面对 `service_request` 参数的支持已核对，实际点击未跑 | 是 |
| B7 | 方案 B（IdP 签名断言） | L | 中 | 否 |

建议：B2、B3 先做（Host 内部、可单测）；B4 的类型生成随后；B5 前先出依赖选择方案；B7 暂缓（B6 已解决“谁签署”，IdP 断言是更强的身份保证，等有需求再做）。

## 4. 阶段 C：W4 经验与 RSI（按原计划 6.8 的顺序）

W4 已完成：`ImprovementPolicy.require_human_decision`（采用闸门统一，`rpc.schema.json` 加了同名可选字段）。

| # | 内容 | 规模 | 风险 |
|---|---|---|---|
| C1 | 类型化 `ImprovementRequestData`（先写黄金 JSON 往返测试，行为不变） | L | 中：约 373 处字符串键访问 |
| C2 | 拆 `verify_candidate` / `adopt`（`AssetVerifier` trait） | M | 中，依赖 C1 |
| C3 | `AdoptionMode` 闸门（auto/human/canary），所有资产支持 `require_human_decision`，Web 展示 | M | 中 |
| C4 | 放宽单步评审者合同（`evaluation.rs:59-69`） | S | 低 |
| C5 | `ImprovementOutputCheck.op`（`equals/present/schema_valid/step_completes_without`） | S | 低 |
| C6 | `agent_lesson` / `lesson_use` / `lesson_outcome` 存储与 FTS5 投影，SQLite 项目基线升到 v66 | L | 高：升基线，旧库按规则拒绝 |
| C7 | lesson 注入与撤销检查修复（`conversation_start.rs:1231`） | M | 高：改派发链 |
| C8 | lesson 提炼器授权、`LessonsRecorded`、反馈观察器 | L | 中 |
| C9 | 删 5 值 `Observation`，词汇移到包目录 | M | 中：改交付类型 schema |
| C10 | 灰度加自动回滚（协调者身份回滚） | L | 高 |
| C11 | 自动策略合成与用例生成 | L | 高 |
| C12 | 元策略规则与深度 | M | 中 |
| C13 | proptest 与三环路端到端 | L | 低，但依赖前面所有项 |

建议：C4、C5 先做（小且独立）；C1→C2→C3 作为一组；C6–C8（lesson）是 W4 产品价值最高的部分，但会升 SQLite 基线，需你确认后单独做；C10–C12 依赖真实环境，放最后。

## 5. 阶段 D：W1 / W2 余项

| # | 内容 | 建议 |
|---|---|---|
| D1 | W1-4 算法迁移（目标刷新、候选测试证据等移入 engineering crate） | **不做**，除非要引入第二个 L1 扩展。现在已解决“core 点名角色名”，剩下的是算法位置问题 |
| D2 | W1-5 扩展 trait 拆分（`EngineExtension` 52 钩子、`PlatformExtension` 27 钩子） | **推迟**：机械改动大，没有调用方受益 |
| D3 | W1-9 `Workspace.connection` 不透明化 | **推迟**：碰 project 实体、落盘数据和 Web，风险最高 |
| D4 | W1-6 余项：外部扩展的回执校验器、乐观并发读集、工作区挂载 | 只有外部扩展要做 git/测试这类有副作用的工具时才需要，**按需** |
| D5 | W1-7 余项：OCR 与报表组迁出 SDK 路径；Linux bubblewrap 下验证扩展；真实运行 `package.sh host`；带编译密钥的真实 Host 启动 | 发布前必须验证的是后两项 |
| D6 | W2(d) `matter` / `model-review` v2 / `reviseModel` | 先有 5.1 的夹具 |
| D7 | W2(b) `amend` | 同上；另外要先验证 `SetInputs` 计划变更的预览→暂停→应用能否走通（现有测试从未用过它） |
| D8 | W2(a) 余项：控制器来源的结构化答复、`request_material` 路径、Web 答复界面 | 随 D6 |
| D9 | W2(e) 余项：探索额度的项目级覆盖实体；拆开 `acceptance_remodel` 与 `definition_review` 的额度 | 小，可做 |
| D10 | W1-0 目标余项：宽口径工程词汇 ratchet 现在是 48 个文件 / 170 处，原计划目标是降到白名单以外约 0。剩下的多数是 W1-4 算法（D1）、已落盘名字（A2）和工程扩展自己的文件，所以随 D1 一起处理，不单独做。每个提交仍只许降不许升 | 随 D1；平时由快速门保证不回升 |
| D11 | W1-3 完整版（`linkme` 模块注册表）：**不做**。`devdesk-core` 是 `forbid(unsafe_code)`，分布式切片展开的 `link_section` 会被拒绝，且要新增依赖。现状是“组合根”简化版：新增内置 L1 要改 `Cargo.toml` 和 `composition.rs` 两行。进程外扩展走外部桥，零 Rust 改动 | 已决定，仅记录 |
| D12 | W1-11 验收 1、2 的专项用例：计划要求“不改 core 和 host，新增一个进程外示例 L1（如 `doc.summarize/1`），领域包声明后 Agent 在工作流里调用成功”，以及“同一扩展 `/1` 和 `/2` 同时注册，两个包各自解析到自己需要的版本”。现有 `material_chain_tests`、`external_tool_workflow`、`satisfies` 单测各覆盖一部分，但没有一条用例把这两句话原样走完 | 补两个测试，放 `crates/adapters/tests/`；需要 Agent 的那条用注入 Harness |
| D13 | **范围外，只记录**：组织/租户隔离和多进程/多机（设计文档附录 A）。不在本计划内，也不做占位设计 | — |

### 5.1 D6/D7 的前置夹具

需要“两个项目的 Workspace + 真实领域包 + 注入 Harness”的夹具。现状：Rust 里没有现成的，Python 脚本要真实 Agent。做法：在 `crates/host` 里用 `Workspace::open_with_adapters` 和 `packages.activate_for_test`，参考 `tests/support/peers.rs` 的确定性 Harness。这是一个独立的 L 级工作，建议单独立项，不与 D6/D7 绑在同一次交付。

## 6. 决定记录与待决事项

**已决定**：

1. B1 禁止 bearer 签发签署角色，连同 B6 真人签署，并同步脚本（已做，见 A4/A5）。
2. C6 同意升 SQLite 项目基线到 v66（lesson 存储用）。
3. D1/D2/D3 接受“不做/推迟”。
4. D6/D7 单独立项建夹具（5.1），夹具建好后再做 D6/D7/D8。
5. Webhook（B5）必须支持。

**待决**：

1. **B5：出站 HTTP 客户端的 Rust 依赖选择。** 我先出对比（体积、TLS 后端是否复用 `rustls`、是否支持按目标地址做 SSRF 过滤、依赖审计结果），你选定后再动手。

## 7. 推荐的下一步

按“风险低、独立、能很快验收”的顺序：**A5 → A1 → C4 → C5 → B2 → B3 → D9**。这一串不需要真实 Host，每项用快速门即可验收。A4 要真实 Host，攒到有环境时一起做。B5 先出依赖对比。之后在 W3 的 B4、W4 的 C1–C3、C6–C8（lesson，已批准升 v66）和 5.1 的夹具之间排序。
