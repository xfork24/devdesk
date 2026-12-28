# 调度 / 默认 agent / 重试 / 整数版本 / 域接入委托：静态审查报告

> **历史快照说明：** 本文为 2026-12-18 对 `restore/cleanup-regressions` 分支的静态审查记录，**不描述当前代码现状**（例如当前 SQLite 项目库基线已升至 v66，软件开发默认工作流已升至 v30）。现行架构与规则见 [`docs/design/`](design/README.md) 与 [`CLAUDE.md`](../CLAUDE.md)。

- 日期：2026-12-18
- 范围：分支 `restore/cleanup-regressions` 的工作区（含未提交的恢复改动）。只做静态代码审查，**没有运行任何测试或构建**。
- 方法：5 个并行只读审查，主线程对关键证据行逐条回读核对。
- 标记约定：**【核实】** = 主线程亲自回读源码确认；**【报告】** = 子审查读到、主线程未逐行复核；**【推断】** = 静态推演，需用测试确认。

## 0. 结论总览

| # | 你的认识 | 结论 | 一句话 |
|---|---|---|---|
| 1 | 两个包都有 manual / rust / agent / agent_auto 四种调度，都可行 | **基本成立** | 四种链路在代码上都闭合；但 `rust` 不是包里的 Rust 业务代码，而是平台通用 DAG 调度器；升级预检实际只放行 rust 与"等于包默认值"的模式 |
| 2 | agent_auto 是默认，自由动态调度预定义 agent | **成立，有两处弱化** | 默认值无冲突来源；但 Standard 义务集已成死代码，工具/子 workflow 白名单是全项目可见集 |
| 3 | 每个项目每个 role 的 agent 有默认值，未确认则用默认 | **部分成立** | 两个包的 role 全有默认 agent；但默认值在首次启动时拷贝成"每项目一份"，之后不再跟随包；数据模型里没有"默认 / 已确认"标记 |
| 4 | 失败步骤重试时，agent 能知道此前轮次的具体错误 | **大体成立** | 失败原因由内核注入执行 agent 的任务 JSON（不靠调度 agent 转述）；但重试是**新 session**，且 shell stderr 不在历史里 |
| 5 | 版本仅依赖整数，无其它隐式检查 | **不成立** | 引用解析本身是纯整数精确匹配；但在它之上有 5 类额外检查，且"同 revision 内容变了"在现网数据里已经真实存在，会触发版本类报错 |
| 6 | 域接入委托软件开发，验证并热加载，二者默认 agent_auto | **部分成立** | 链路闭合；但被委托子 workflow 的模式取自目标项目已保存配置，不继承、不固定；链路含大量必须人工的门，不是无人值守 |

**最该先处理的两件事（均与"版本报错"直接相关）：**

1. **P0-1 同 `identity:revision` 内容变了，升级时要么报"已发布配置和锁不可更改"，要么被静默覆盖，两种行为并存。** 现网数据里已有实例。
2. **P0-2 `source_immutable_update` 触发器已被删除，且运行时每次开库还主动 `DROP`。** 数据库层已无"同 revision 内容不可变"的保护。

此外 **P1-1（推断）**：即使内容完全相同，只要项目库里某 identity 有 ≥2 个 revision，再次采纳包源也可能误报同一个错。

---

## 1. 四种调度方式（认识 1）

### 1.1 命名

全仓没有 `agent_workflow` 这个 mode 字符串。合法值只有 `manual | rust | agent | agent_auto`（`crates/domain/src/workflow/workflow_driver.rs:48-55`【核实】）。前端把 `agent` 称作"工作流式 Agent 调度"。Rust 枚举、`schemas/orchestration.schema.json:860-867`、`web/src/sdk/rpc-types.ts:5` 一致【报告】。

### 1.2 四种 mode 实际含义

| mode | 计划来源 | 谁推进 step |
|---|---|---|
| manual | 预置 workflow，启动时冻结 | 人。启动时不建 `workflow_driver` 记录（`controller_definitions.rs:228-230`） |
| rust | 预置 workflow，启动时冻结 | 平台通用确定性调度器 `drive_rust_workflows`（`workflow_driving.rs:477-790`）。**不是包内 Rust 业务代码** |
| agent | 预置 workflow，启动时冻结 | 一个主管 Agent（controller） |
| agent_auto | 无预置图；先预留计划，再由规划 Agent 提交 `inputs.plan` | 与 agent 共用同一 controller 运行时（`agent_driver()`，`workflow_driver.rs:72-74`） |

agent 与 agent_auto 的分叉点：`workflow_start.rs:293/330/342/426-433`、`workflow_driving.rs:114`。

### 1.3 可行性矩阵（静态）

| mode | software-development | domain-onboarding |
|---|---|---|
| manual | 可行 | 可行 |
| rust | 可行（包内已有 `verification.run` 固定 `mode:rust` 用例） | 可行（**推断**：调度器通用，未见该包专门用例） |
| agent | 可行（`orchestrator_role_ref=team-manager:2`，默认绑定存在） | 可行（`plan.coordinator:1`，默认绑定存在） |
| agent_auto | 启动链路闭合；计划质量取决于 LLM，无法静态确认 | 同左；该包 entity 绑定 `outputs` 为空，agent_auto 只收到"result"文本交付契约（**推断**） |

没有"只放行 agent_auto、拒绝 agent"的启动路径。

### 1.4 问题

- **P1-1 agent_auto 的 Standard 义务集成了死代码**【核实】：`auto_planning.rs:833` 为 `let required = Value::Null;`，于是 `AgentPlanProposal::refine/refine_phases`（`auto_plan.rs:110-228`）与 `Proposal::apply` 的非 generated 分支在生产路径不可达，只剩单元测试调用。`git log -S` 只命中 `690b8ceb`（12-18 checkpoint）。影响：Standard（如 `engineering-delivery:22`）要求的独立评审、测试、覆盖，内核不再强制，只靠 prompt 劝说。需确认产品意图：要么删死代码，要么恢复 `required` 的计算。
- **P1-2 域包升级预检实际上只放行 rust，以及"等于新包默认模式的 agent_auto/manual"**【核实】：`host/domains/release/impact.rs:129-139`。已有项目若选了 `agent`，或选 `manual` 而包默认是 agent_auto，预检报"目标包未保留已有项目的规范和工作流，需单独迁移"。agent 模式在升级流程里等于被拒。
- **P1-3 agent / agent_auto 运行中重规划默认要人签**【报告】：默认 profile `human_operations:["apply"]`（`builtin-permission-harness-full-access-v2.json:44-46`），`workflow_authorization.rs:180-184` 对 Controller 命中时要求签名请求。"动态"主要体现在初始计划。
- P2：`max_turns_per_wakeup` 等已是遗留字段，下发前被移除（`controller_runtime.rs:883-884`），却仍被校验为必填 1..=64；`workflow.driver.select` 禁止切入 agent_auto（`workflow_driving.rs:113-116`【核实】）且两个包与前端都没有入口；`adapters/domain_packages/lifecycle.rs:322,349` 把 `orchestration_modes` 写死四个值，前端据此的 `autoAvailable` 门禁形同虚设；`rpc_contracts.json` 的 `sites` 路径大面积过时。

---

## 2. agent_auto 默认与"预定义 agent"（认识 2）

### 2.1 默认值来源（均为 agent_auto，未发现冲突）

`OrchestrationSelection::default()`（`workflow_driver.rs:40-46`【核实】）；两个包的 `catalog/defaults.json`；`builtin_defaults.rs:111-118`；`adoption/standards.rs:108-111,253-257`；前端 `ProjectSettings.tsx`、`WorkbenchSetup.tsx`；SDK `model-revision.mjs:345`、`model-team.mjs:103`【报告】。

例外（不影响这两个包）：`sdk/domain/lib/report-package.mjs:43` 默认 `rust`；`impact.rs:292` 的 `report_config` 缺省回落 `rust`。

### 2.2 "自由调度预定义 agent"的约束边界【报告】

已约束：agent 节点的 `role_ref` 必须在冻结的 `role_agent_bindings` 内（`auto_plan.rs:405-409`）；权限引用需在白名单；节点数 ≤24；`required_outputs` 必须全部绑定。

**未约束（口子）**：`allowed_tools` 是项目内所有可见的 platform/domain 工具、`allowed_workflows` 是所有可见且非 `runtime-plan-` 的 workflow（`auto_planning.rs:~296-337`），不限制在规划 Agent 或被绑定 Agent 自己的 capability 内；`required_skill_refs` 只校验存在且可见；`confirmation` 默认 `automatic`。

规划失败 3 次后（`plan_exhausted()`）controller 暂停，不会自动降级到其它 mode，需人工续期或取消预留。

---

## 3. role 默认 agent（认识 3）

### 3.1 事实

- 两个包每个 role 都有默认 agent：software-development 8 条绑定、domain-onboarding 7 条；所有 workflow 引用的 role 均在表内；agent、capability、model、harness 引用均可解析【报告，脚本核对】。`kernel/core/defaults.json` 无 role 默认，所以未装包的裸项目没有默认。
- 包内默认不会悬空：安装时 `validate_domain_configuration` 对每个 binding 做 `resolve_agent` 并对全部 workflow 编译【报告】。

### 3.2 默认值何时变成"项目副本"

| 阶段 | 语义 |
|---|---|
| 项目从未启动过 | 动态：UI 现算包默认（`DomainTeamSettings.tsx:46-48,141`） |
| 首次显式启动 | `ensure_project_configuration` 把默认拷成 `project_configuration` v1（`builtin_defaults.rs:196-228`【核实】），此后**不再跟随包** |
| 已固定 `work_configuration_ref` 的启动 | 只用项目已存绑定，包默认被剔除（`workflow_start.rs:729-753`） |
| 其它领域启动 | 包默认补缺，项目值覆盖（`workflow_start.rs:754-760`） |

未绑定时不会静默跳过，也不会卡住，而是 `workflow.start` 编译阶段硬报 `configuration_required: Role X 未绑定 Agent`（`configured_workflows.rs:1079-1085`【核实】）。

### 3.3 问题

- **P1-A1 没有"默认 vs 已确认"标记**：`ProjectConfiguration.role_agent_bindings` 只是 `role → ref`；UI 一次保存会把全部 role 都固化。升级时无法区分"从未动过的旧默认"和"用户确认过的选择"。试点项目采纳逻辑（`impact.rs:233-249`）把已存值整体当作用户选择。
- **P1-A2（推断）包升级新增 role 后，已固定配置的项目启动会报"Role X 未绑定 Agent"**，报错也不提示这是包升级所致。
- P2：`query.configuration_defaults` 任何一个默认 agent 失效则整个查询失败，无降级（`builtin_defaults.rs:152-160`）；默认值被解析成"最新 revision"，与包 manifest 钉死的 revision 可能不同（**推断**）；编排 role 缺绑定时 Rust 驱动静默不交接（`workflow_driving.rs:570-576`）。

---

## 4. 失败重试携带失败原因（认识 4）

### 4.1 结论：大体成立，但机制与你描述的略有不同

**失败原因是内核直接读失败记录注入执行 agent 的任务 JSON，不依赖调度 agent 转述。**

链路（均为【报告】，其中 session 清空点已【核实】）：失败记录 `WorkflowFailure`（`workflow_evaluation.rs:859-882`）→ `prepare_native_retry` 创建后继执行（`retries.rs`；`next.failure=None`、`session_id=None`，`retries.rs:663-670`【核实】）→ 写不可变 `workflow_repair_attempt`，含 `source_failure{code,source_ref,kind,effect,message}`（message ≤2048）→ 新会话构造 `runtime_context.retry_instruction / repair_history / step_session / manager_retry` → `task_input_with_renderer` 渲染进任务 JSON（`configured_runtime.rs`）→ `conversation.send`。

调度 agent 的 `reason` 作为 `retry_instruction.action`（"修复动作"）一并进入；对 Agent/Tool/`needs_manager` 失败，controller 必须带非空 `reason`。

### 4.2 与你的描述不同之处

1. **重试是新的 harness session**，没有对话上下文延续；旧信息只通过任务 JSON 里的 `step_session.prior_rounds` 传递。例外：`workflow.step.input` 与 agent 自修走同一 session。
2. **累计而非只带上一次**：`prior_rounds` 含该逻辑步骤全部历史轮次（预算 96 KiB），并强制新输出合同包含 `failure_resolutions`，要求逐条回应未解决失败。
3. **harness 内 shell 的 stderr 不在历史里**：历史只取 `user/assistant` 消息和平台工具调用；失败消息来自 harness 状态事件（≤4096），是否含 stderr 取决于各 harness 适配器（未逐个确认）。
4. manual / rust / agent / agent_auto 构造执行 agent prompt 的路径相同，只有"谁发起重试"和 `phase` 不同。Rust 驱动**只自动重试**技术性且未应用的失败（`Technical + NotApplied`），Agent 业务失败不自动重试（有测试断言）。

### 4.3 问题

- P1-B1（推断）：人工重试不填 reason 且失败消息为空 → `action` 为空 → "恢复动作不能为空"，无法重试。
- P2-B2（推断）：Rust 驱动 `action` 固定为"Rust 驱动选择实际共同就绪集合"，第二次自动重试可能触发 `duplicate_repair_action`。
- P2：不同位置截断上限不一致（4096/2048/1024）且无 `truncated` 标记；reconciliation 重放时 controller 发起的重试 `phase` 被记为 `human` 并绕过"必须给 reason"；任务 JSON 超 512 KiB 会让重试派发失败。
- 测试缺口：有"任务 JSON 含上次错误"的断言（`adapters/tests/orchestration.rs:6654-6662` 等），但没有覆盖 Rust 驱动自动重试 Agent 步骤、空消息、超长截断。

---

## 5. 整数版本依赖（认识 5）——**不成立**

### 5.1 好的部分【报告】

- 规范引用是 `identity:N`，**没有 `v` 前缀**（`:v4` 会被拒）。规范解析 `parse_source_reference`（`domain/configuration/source.rs:61-85`）整数精确；SQL 为 `revision INTEGER CHECK>0`，主键 `(identity,revision)`。
- 依赖约束全部是精确 `=`，没有 `>=`/范围；没有 semver 或包版本号比较（包 `version` 只做标识符格式校验，同版本重装、降级均可）；`manifest.files` 的逐文件 SHA-256 已不校验；升级不再要求排空在途工作；签名默认只做"声明了则必须有效"。
- 没有构建期强制 bump 检查。

### 5.2 除整数 revision 之外的额外检查

| # | 位置 | 检查 | 是否违背预期 |
|---|---|---|---|
| A | `governance.rs:412-417`【核实】 | 同 id 旧记录 `immutable` 时要求整条 `ConfigurationRecord` 相等 → "已发布配置和锁不可更改" | **违背** |
| C | `configuration_publication.rs:705-721`【核实】 | 包源无条件覆盖同 id 记录后再调 A | **违背** |
| D | `resource_commits/write.rs:121`【报告】 | `ON CONFLICT(identity,revision) DO UPDATE`，静默覆盖 | **违背** |
| E | `catalog_sync.rs:160-164`、`templates.rs:508-515`【报告】 | 全局覆盖项目 / 工厂更新，静默覆盖；与 A/C 行为不一致 | **违背（不一致）** |
| F | `permission_profile.rs`、`permission_profiles.rs`【报告】 | 权限 target/binding/profile 按 `content_hash` 固定 | **违背**：同 revision 内容变则绑定失效 |
| G | `formal_sessions.rs:502-518`【报告】 | 会话创建时冻结 `composition_hash`，续跑比对 | **违背** |
| H/I | `session_assembly.rs:97`、`experience.rs:681-686`【报告】 | 同 id 内容哈希必须一致；跨库聚合要求一致 | **违背** |
| L | `catalog_clock` CAS【报告】 | 任何 source 写入都推进时钟，放大 `revision_conflict` | 并发控制，不违背但放大冲突 |
| M | `lifecycle.rs` epoch【报告】 | 每次包激活 epoch+1；旧客户端 `domain_epoch_conflict` / `stale_domain_epoch`；iframe 页面 `permission_denied` | 部分：与 concept 版本无关，包升级必换 |
| P/O | agent_instance head 门控、模板 generation 门控【报告】 | 非整数 revision 的隐式规则 | 部分 |
| S | 外部扩展注册表【报告】 | 同版本 `payload_digest` 变则拒绝 | 作用于扩展包，非 concept |
| Q | schema `user_version` | v25 / v65 不匹配则拒绝打开 | 与 concept 无关，旧数据直接拒绝 |

### 5.3 现网证据：同 revision 内容不同已真实存在

- **【核实】** `dist/software-development-0.6.73.zip` 内 `software-development.workflow-feature-development-v22.json` 是 **21 个 step**，工作区 `plugins/software-development/catalog/workflows/builtin-workflow-feature-development-v22.json` 同一 `identity:revision` 是 **4 个 step**。两者包版本号都是 0.6.73。
- **【报告，对数据库拷贝的只读比对】** 已安装 `domain-onboarding 0.5.3` 与工作区相比，24 个 `domain-onboarding.cap.role.engineer.*:2` capability 的 `skills` 列表不同（对应提交 `2cedf660` 改内容未升 revision）；`workflow-task-development:18` 同理。共约 26 个条目。

这与你说的"之前测试里经常出现版本相关的报错"吻合。

### 5.4 场景推演

| 场景 | 现状 | 符合预期？ |
|---|---|---|
| S1 包版本号变，concept revision 全不变 | review/install/activate 放行；digest、epoch 变；在途 run 冻结不受影响；旧客户端需刷新。**前提**：不触发 P1-1 | 基本符合（受 P1-1 影响） |
| S2 skill X v1→v2，agent A 仍引 X:1 | 解析精确，A 不受影响；**前提**：包必须自带 X:1；若引用的是**内核** revision，而内核每个 identity 只有一个 revision，包引用旧版则安装失败 | 符合，有脆弱点 |
| S3 新包只含最新 revision，旧 revision 被移除 | 库内旧行不会被删（`source_no_delete` 仍在），在途 run 冻结不受影响；**但**新建工作要求项目选中的 `workflow_ref` 在当前包 sources 内且在 entity-types 有绑定，否则 `workflow_revision_unavailable` 或"当前配置的 Workflow 未获此工作类型授权" | **不符合** |
| S4 内容变了 revision 没变 | 构建器不报错；项目采纳路径报"已发布配置和锁不可更改"，共享同步/工厂更新/SQL upsert 静默覆盖；覆盖后会话、权限绑定的哈希锁再失配，且在途 run 读到被改写的内容 | **不符合** |

S3 的具体例子：工作区 catalog 同时带 `workflow-feature-development:21` 与 `:22`，但 `entity-types/engineering.json:467` 只绑定 `:22`（task 只绑 `:18`），固定在 `:21`/`:17` 的项目会被拦下【报告】。

### 5.5 问题

- **P0-1 同 revision 内容变更：报错与静默覆盖并存。** 见 5.2 A/C/D/E 与 5.3。
- **P0-2 `source_immutable_update` 触发器已被剥离，且运行时主动删除**【核实】：`sql/global/schema.sql` 与 `sql/project/schema.sql` 只剩 `source_no_delete` 与时钟触发器；`adapters/storage/dataset.rs:146`、`adapters/configuration/catalog.rs:64` 每次开库 `DROP TRIGGER IF EXISTS source_immutable_update`；`source_store.rs:79` 同样。即使手工加回也会被删。
- **P1-1（推断）`adopt_domain_sources` 比较整条记录，含派生字段 `supersedes`，内容相同也会误报。** 机制【核实】：
  1. 库内源记录由 `into_record()` 构造，`supersedes: None`（`source.rs:99`）；
  2. 加载后按同 identity 的低 revision 回填 `supersedes = Some(前一版)`（`source_store.rs:255-266`）；
  3. 包内记录 `supersedes` 恒为 `None`；
  4. `ConfigurationRecord` 整体 `PartialEq`（`governance.rs:118-134`），`governance.rs:413-415` 比 `old == r`。

  触发条件：项目库里某 identity ≥2 个 revision，再次采纳同一个包。`domain.workflow.start`、`project.configuration.update` 等每次都会采纳（`domains/mod.rs:440,879,988,1066,1084`）。`templates.rs:508-515` 已改成只比 `source()`，说明同类问题出现过，`adopt_domain_sources_once` 漏改。**强烈建议先写 3 步测试确认**（采纳含 X:1 的包 → 升级加入 X:2 → 再采纳一次）。
- **P0-3（由 S3 提炼）包与已有项目固定的旧 workflow revision 不同步时，新建工作失败**：见 5.4 S3。
- **P1-2 内容哈希耦合**：权限绑定、会话 composition、跨库聚合以内容哈希为锚（表中 F/G/H/I）。
- **P1-3 启动与安装路径不一致**：Host 启动对每个已启用包 `Package::read(...)?`，失败直接让 `DomainPackages::open` 报错、Host 起不来（`registry.rs:281`）；`review/install` 用 `Package::read(bytes, None)` 而 `activate` 用 `Some(root)`（`registry.rs:489,543` vs `lifecycle.rs:459`），引用"内核已移除、数据集保留的原厂 revision"的包会 review 失败、activate 成功【报告】。
- **P1-4 旧服务请求用当前内核重新校验旧 ZIP**（`invocation.rs:27-35`）【报告】。
- P2：6-7 处手写 `rsplit_once(':')` 与严格解析器不一致（如 `credential_updates.rs:100-107` 接受 `03`）；`material_processor.rs:41-45`、`candidates.rs:30`、`holdout.rs:26` 对 tool revision 精确字符串硬编码；`catalog_clock` 放大 `revision_conflict`；`refresh_configuration_views` 对单个 agent 的 role/capability ref 缺失会整个返回错误；ZIP ≤2 MiB、≤1024 条目的规模上限在保留全部历史 revision 时会逐步逼近（目前约 2 倍余量）。

### 5.6 守卫状态对照（CLAUDE.md）

| 守卫 | 工作区实际状态 |
|---|---|
| `source_immutable_update` | **缺失**且主动 DROP（P0-2） |
| `source_no_delete` | 存在 |
| `preview_hash/preview_digest` | **存在**（`workflow_change_commit.rs:209`、`manager_publication.rs:167` 等）【报告】。与 CLAUDE.md"已剥离"不符，但它们守的是计划变更/返工/自改进，不在包安装路径上 |
| content/package digest | 内容摘要存在；清单逐文件 SHA-256 被有意跳过（`package.rs:151`）；`check_release_successor`、`validate_upgrade` 只比 `id` |
| package signature | 校验逻辑存在，仅当包带 `domain.sig.json` 才校验；已装三包均无签名 |

### 5.7 硬编码 revision（对 CLAUDE.md 的修正）

CLAUDE.md 称 `...workflow-feature-development:21` / `standard-engineering-delivery:21` 回落"指向被删 revision"。**在当前工作区不成立**：`:21` 仍在 plugin catalog 中。真正的问题是它们**不是当前绑定**（默认是 `:22`/`:22`/`:18`），回落到 `:21` 时 entity-types 无绑定而失败。位置：`host/domains/release/lifecycle.rs:583,888`【核实 583】；前端 `DelegationAuthorizationPanel.tsx:114` 已是 `:22`，前后端不一致。测试夹具里也有 `:21` 引用：`tests/support/defaults.rs:9`、`adapters/tests/support/feature_intake.rs:9`、`engineering-adapters/tests/configured_workflows.rs:10640-10648`、`tests/entrypoints/controller_services_live.py:74-83`、`tests/live/domain_onboarding/engineering_trial.py:89-90` 等。

---

## 6. 域接入 → 软件开发 → 验证 → 热加载（认识 6）

### 6.1 链路【报告，关键点已核实】

| 阶段 | 发起者 | 是否闭合 | 缺口 |
|---|---|---|---|
| 业务定义 H1 | 人 | 是 | 人工门 |
| 研发授权 + 发布接单入口 | 项目负责人，主工作台 | 是 | iframe 内不可做；入口 `workflow_ref` 发布时冻结 |
| 发起委托 | 工程师 **agent** 调 `workflow.delegation.offer` | 是 | 目标 workflow 不由发起方指定，来自目标项目发布的入口 |
| 绑定票据 | 接入域 `domain-onboarding.lifecycle` 服务 worker | 条件闭合 | v2 入口票未绑定 `service_binding` 就不启动 |
| 目标接单 | 入口 `automatic:true` 自动，否则人点 accept | 是 | |
| 启动软件开发工作流 | Host（`delegation::begin`） | 是 | 目标项目当前选择须等于入口 `workflow_ref`（`delegation.rs:530-538`【核实】） |
| 开发 | `feature-development:22`（4 个人工确认） | 是 | 需软件开发侧人工确认 |
| 回报与受管构建 | Host `handoff::attach` | 是 | 仅设置 `DEVDESK_DOMAIN_SIGN_KEY` 才签名 |
| 签收 / 验证 | 协调员 `workflow.delegation.adopt`；`verify_delivery`；`package.prepare:2` | 是 | 升级后继检查已被削弱 |
| 业务验收 H2、上线 H3 | 人 | 是 | |
| 热加载 | H3 后 `package.release` → Host 状态机 | 是 | 有在途运行即拒绝，无排空/迁移；失败回滚仅 service 计划自动，其余人工 reconcile |
| 回到接入工作流 | `awaiting_first → handed_over` | 是 | |

### 6.2 "默认 agent_auto"只部分成立

- 两个包默认值都是 agent_auto，`mod.rs:974` 的 `m != "agent_auto"` 只作用于"业务目标入口"（`user_request`，写死 `agent_auto`），不是委托路径。
- **被委托的软件开发子 workflow 的模式取自目标项目已保存的配置**（`host/domains/mod.rs:395-403`；委托启动传 `(Some(selected), None)`，`delegation.rs:559-566`），不继承父 workflow，也没有固定。目标项目被改成 manual/rust/agent，子工作流就跟着变，父侧只表现为"等待研发"。
- 委托路径内没有硬编码 manual/rust；相邻路径 `services/offers.rs:68` 的 `delegate_start` 固定 `mode:"rust"`，用于 feasibility/solution-design 等服务委托，与包交付无关。

### 6.3 问题

- **P1 签名缺失在最后一步才失败**：未设置 `DEVDESK_DOMAIN_SIGN_KEY` 或发布信任时，产物 unsigned，一路通过研发与 H2，直到 `package.release` 要求 `signature=="trusted"`（`release.rs:1204`）才失败，无前置自检。
- **P1 热加载失败多为人工恢复**：`release.rs:1824-1829` 有在途运行直接报错并置 `blocked`，不自动重试；只有 `rollback_on_failure==true` 的 service 计划自动回滚。
- **P1 委托入口"就绪"检查不核对 `workflow_ref` 有效性**（`lifecycle.rs:631-635`），包升级或目标项目换选择后，`begin` 才失败。
- **P1 `:21` 硬编码回落与测试漂移**：见 5.7。
- **P1 "自动化"被夸大**：研发授权、H1/H2/H3、接单入口发布、feature-development 的 4 个人工确认、`workflow.release.reconcile` 都要人。agent_auto = 主管 agent 编排，不等于无人值守。
- P2：目标项目模式不受父约束；采纳要求原计划修订不变，agent_auto 主管等待期间 `change.apply` 产生新修订会被拒（**推断**）；`DELEGATION.md` 与 `skill.engineer-v2` 仍写 `feature-development:20`、`onboarding:2/3`，实际为 `:22`、`:4`。
- 未发现 `workflow.improvement.*` 被已删除代码牵连而必然失败：默认 workflow 无 improvement 引用；`domain.json` 的 `requires.rpc` 与工作区 contracts 一致。风险在于混用两条线（main 的 plugins + 本分支 crates）。
- 隔离：未做组织级存储/密钥/成本隔离（与 CLAUDE.md 一致）。包注册表全局，签名密钥是 Host 级环境变量，候选目标项目为全部 software-development 项目。

---

## 7. 汇总问题清单（按优先级）

### P0
1. **P0-1** 同 `identity:revision` 内容变更：采纳路径报错 / 共享同步与 SQL upsert 静默覆盖，行为不一致，现网已有约 26 个实例。
2. **P0-2** `source_immutable_update` 被删且运行时主动 DROP。
3. **P0-3** 包的 workflow/entity-types 绑定与已有项目固定的旧 revision 不同步 → 新建工作失败（`feature:1` 只绑 `:22`，catalog 却带 `:21`）。

### P1
4. **P1-1（推断）** `adopt_domain_sources_once` 因 `supersedes` 误报；先写测试确认。
5. 权限绑定、会话 composition、跨库聚合以内容哈希为锚。
6. Host 启动时单包校验失败使整个 Host 起不来；review/install 与 activate 的数据集根不一致；旧服务请求重校验旧 ZIP。
7. role 默认值：无默认/已确认标记；升级新增 role 使已固定项目无法启动。
8. 升级预检实际只放行 rust 与"等于包默认值"的模式。
9. agent_auto 的 Standard 义务集成为死代码；工具/子 workflow 白名单过宽；运行中重规划默认需人签。
10. 域接入：签名失败太晚；入口 `workflow_ref` 就绪检查不足；热加载失败多为人工；硬编码 `:21` 回落。
11. 重试：空失败消息时人工重试可能无法进行。

### P2
遗留字段、`rpc_contracts.json` 路径过时、手写引用解析器不一致、tool revision 精确字符串硬编码、截断上限不一致且无标记、文案不一致、文档漂移（`DELEGATION.md` 等）、ZIP 规模上限。

## 8. 建议的处理顺序

1. **先定同 revision 内容策略并全链路统一**：推荐"同 revision 内容必须一致，不同则明确拒绝并提示 bump；内容相同则幂等跳过"。同时恢复 `source_immutable_update` 触发器并删除三处运行时 `DROP`（`dataset.rs:146`、`catalog.rs:64`、`source_store.rs:79`；其中 `source_store.rs:79` 的 `update_builtin_codex_name` 需改为 bump revision 而非原地改名）。
2. **修 `adopt_domain_sources_once` 的比较口径**：只比 `SourceDefinition`（identity、revision、type、name、scope、refs、data），忽略 `supersedes/created_at/revision`；补 3 步测试。
3. **把权限绑定、会话 composition 的内容哈希降为审计字段**，以 `identity:revision` 为锚。
4. **构建期/CI 加一道检查**：与上一已发布包比对同 `identity:revision` 内容，不一致则构建失败，把 S4 前移。同时在构建期校验"包内每个 workflow revision 能被实体类型绑定，或明确标注 archived"，并约定包必须保留已有项目可能固定的 revision（或运行时按冻结绑定解析旧 revision）。
5. 修 `lifecycle.rs:583,888` 回落（读 defaults 或取绑定集合最大 revision），并刷新测试夹具里的 `:21`。
6. 给 role 绑定加 `source: default|user` 与来源包版本。
7. 域接入：发布前置签名自检；入口就绪检查核对 `workflow_ref`；在途运行类热加载失败做有界重试。
8. 其余 P2 随手清理。

## 9. 未验证 / 不确定

- 所有"推断"项（尤其 P1-1、P1-A2、P1-B1、P2-B2、`agent_auto` 在 domain-onboarding 上的计划质量、rust 模式在 domain-onboarding 的完整跑通）都需要运行测试确认。
- 激活流程是否在 `activate_for_release` 内触发 `adopt_domain_sources`（决定"激活成功、首次开工才报错"是否成立）未确认。
- 默认 coordinator / team-manager agent 是否都满足 `require_planner` 未逐个核对。
- harness 状态事件的 `message` 是否含 stderr，取决于各适配器，未逐个确认。
- 本报告没有逐条核对 `cargo test` 当前 23 个失败测试与上述问题的对应关系。
- 现网数据库对比（26 个条目）来自子审查对数据拷贝的只读比对；主线程只独立核实了 `feature-development:22` 一例（21 step vs 4 step）。
- 本报告没有改动任何源码。

---

## 10. 修复记录（2026-12-19）

规则：**概念只由 `identity:revision` 标识，不检查内容；同一引用再次写入永不报错，后写入的内容生效。** 与第 8 节"恢复触发器"的建议相反，按此规则**不恢复** `source_immutable_update`。

| 问题 | 处理 |
|---|---|
| P0-1 / P1-1 同 revision 报错 | `governance.rs`：source 类记录不再要求"已发布后整条相等"（新增 `is_source_definition`）；`configuration_publication.rs`：内容相同保留原记录，不同则替换并保留派生的 `supersedes`；变更比较改为只比 `source()` |
| 隐藏的第三道检查 | `resource_commits/write.rs`：重写已存在的 source 不再要求同时提交 head，只有新增 revision 才要求 |
| P0-2 触发器 | 不恢复；`dataset.rs`、`catalog.rs`、`source_store.rs` 里的 `DROP TRIGGER IF EXISTS source_immutable_update` 保留，用于清理旧数据集 |
| 内容哈希耦合 | 去掉会话 `composition_hash` 比对（`formal_sessions.rs`、`session_commands.rs`）、"实例依赖内容冲突"（`session_assembly.rs`）、"来源库内容冲突"（`experience.rs`）；`PermissionTargetRef` 只按 `kind + revision_id` 相等，`content_hash` 仅作审计；`permission_contract` 与 `validate_frozen_permission_lock` 不再比对目录内容与锁内哈希 |
| P0-3 `:21` 回落 | `release/lifecycle.rs`：入口 workflow 取已绑定的最高 revision，再回落到包默认值，不再写死 `:21`。实体类型只绑定当前 workflow revision 是包自身的约定（含历史打包版本），本次未改 |

**测试**：新增 `crates/adapters/tests/source_revision_identity.rs`（3 个），先失败后通过；其中第 3 次采纳（内容完全相同、该 identity 已有两个 revision）失败，证实了 P1-1 的推断。`cargo test --workspace --locked --no-fail-fast`：1336 通过 / 0 失败；`cargo check --workspace --all-targets` 与 `cargo clippy --workspace --all-targets -- -D warnings` 均无警告。没有回放修复前的全量基线，所以 CLAUDE.md 旧文所称的 23 个失败测试，是否由本次改动修复，无法归因。

**未处理（需要决定方向）**：agent_auto 的 Standard 义务集（`auto_planning.rs:833`）与工具/子 workflow 白名单。`690b8ceb` 的改动并不只是置空 `required`，而是把"按 Standard 展开计划单元再 refine"整体替换成"自由编排 + `build_compose_contract` 契约"，同时去掉了 `source_digest`、`request_digest`、"规划期间领域包已变化"等校验。所以 `refine` 路径是被替换后遗留的死代码。

### 10.1 agent_auto：清理死代码并收窄白名单（2026-12-19）

方向（用户确认）：保留自由编排，清理死代码，收窄白名单。

| 项 | 处理 |
|---|---|
| Standard 义务集死代码 | 删除 `AgentPlanProposal::refine` / `refine_phases`（`domain/workflow/auto_plan.rs`）；规划请求里恒为 `null` 的 `required` 键及其 `is_null()` 分支一并去掉（`auto_planning.rs` 的 `materialize` / `apply` / `planning_submission`、`workflow_start.rs`）。`apply` 里 `constrain(..., true)` 恒按生成计划处理。对应的两个只测 `refine` 的断言删除，`planning_units` 的断言保留 |
| 工具白名单 | 新增 `core/workflow/planning/plan_scope.rs`。计划节点可引用：① 基础 workflow 的 Tool 步骤已使用的工具；② 数据面工具（`workspace.*`、`git.*`、`tests.*`、`material.*`、`entities.*`、`project.*`、`spec.*`、领域工具）；③ 项目已绑定的外部工具。管理面命名空间 `workflow.` / `configuration.` / `package.` / `query.` / `agent.` / `harness.` 默认排除，基础 workflow 自己用到的除外（例如 domain-onboarding 的 `package.prepare` / `package.release`） |
| 子 workflow 白名单 | 只允许基础 workflow 已有的子 workflow 步骤所指向的 workflow；不再是"项目内所有可见 workflow"，也就不能把基础 workflow 自己再嵌进计划 |

**未处理**：没有恢复 Standard 义务强制。独立评审、测试、覆盖等要求目前只能靠规划 prompt 与 `discussion_rules` 约束，没有契约层校验。

**验证**：`plan_scope` 5 个单元测试通过；`cargo test --workspace --locked --no-fail-fast` 1343 通过 / 0 失败，doctest 重跑通过（第一次出现 `can't find crate devdesk_core` 是工作区被另一个会话并行构建所致）。`clippy -D warnings` 当前被另一个会话尚未提交的测试（`auto_plan.rs` 中 `compose_gives_unprofiled_agent_nodes_the_base_agent_budget`，`field_reassign_with_default`）拦下，不属于本次改动。`plan_scope` 是纯函数测试，`build_compose_contract` 的接线靠既有 agent_auto 集成测试覆盖，没有新增接线级测试。

### 10.2 内核工具归类测试与 Standard 义务的结果级校验（2026-12-19）

**取代 10.1 中的“未处理”一条**：义务不再只靠 prompt，契约层按结果校验，且允许豁免。

| 项 | 处理 |
|---|---|
| 工具归类测试 | `plan_scope.rs` 新增 `every_kernel_platform_tool_is_classified_as_data_or_management`：遍历 `kernel/*/tools/*.json`，每个 `platform` 工具必须带管理面前缀，或列入 `DATA_PLANE_TOOLS`；列表里有内核已不存在的工具也会失败。新增工具未归类时 CI 失败，不会被默认放行。已用改名一个条目的方式验证该测试会失败 |
| 义务的定义 | 不新增“评审/测试”概念。义务就是基础 workflow 已有的守卫：每个步骤 `completion` 规则的每个并列条件，加上每条 `review_policy`（连同其 `rework_policy`）。新文件 `domain/workflow/obligations.rs` |
| 判定方式 | 只看结果：计划产出了被守卫的步骤（对应交付类型），就必须同时有守卫点名的另一半，否则视为未满足。完全不涉及的守卫仍静默忽略。基础 workflow 中与别的步骤共用交付类型的步骤无法按结果匹配，不强制 |
| 独立性 | `Independent{author, reviewer}` 重映射后，两个节点由同一 `role_ref` 担任也判为未满足（同一角色绑定同一 Agent，运行时无法满足独立性） |
| 豁免与留痕 | 计划可带 `waivers:[{obligation, reason}]`。豁免必须有 1–1024 字节理由、对应真实的未满足义务、不得重复。被豁免义务所涉及的步骤强制 `confirmation: human`，Agent 步骤的任务说明追加“已豁免基础流程义务 …：理由”。未豁免的未满足义务会让规划被拒绝，错误信息列出义务 id 和缺少的交付 |
| 让规划者事先知道 | `compose_catalog.obligations`：`[{id, summary, steps:{基础步骤: 需要产出的交付类型}}]`；规划 prompt 增加了说明 |
| 顺带修复 | 守卫重映射此前只改写 `step` 字段，`Before{first,second}`、`Independent{author,reviewer}` 引用的步骤名不会随计划节点改名，计划节点与基础步骤同名以外的情况要么被拒要么失效。现在这四个字段也一并重映射（`composed_plan_carries_the_independence_guard_under_its_own_step_keys` 覆盖） |

**验证**：`cargo test --workspace --locked --no-fail-fast` 1355 通过 / 0 失败；`obligations` 10 个单元测试（含两个经 `compose_with_contract` 的端到端用例）；`cargo clippy` 对 lib/bin 目标无警告，`core`、`adapters`、`engineering-adapters`、`host` 的全部目标无警告。`devdesk-domain` 的测试目标仍被另一个会话尚未提交的测试拦下（`auto_plan.rs` 的 `compose_gives_unprofiled_agent_nodes_the_base_agent_budget`，`field_reassign_with_default`），不属于本次改动。

**限制**：① 义务只在基础 workflow 能提供 `step_profiles` 时存在（目前 `build_compose_contract` 仅对领域绑定的工作调用 `inherit_base_profiles`）；② 没有用真实的 software-development 基础 workflow 跑过完整 agent_auto 规划，只有单元与端到端的合成夹具，真实流程里可能出现需要豁免的义务比预期多的情况，需要观察第一批实际运行；③ 基础 workflow 的守卫挂在末端步骤上（只能引用先于它的步骤），义务 id 里的序号是该守卫在 `All` 里的下标，基础 workflow 换 revision 后可能变化，豁免只对当次计划有效，不跨 revision 沿用。
