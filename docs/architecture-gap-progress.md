# 架构改进进度（worktree `devdesk-arch`，分支 `feat/arch-l0-l1-collab`）

计划见 [architecture-gap-plan.md](architecture-gap-plan.md)。基于 `restore/cleanup-regressions` 的 `445dd51c`。第一批已提交为 `0efe44e8`。主工作区未改动。

## 已完成

| 步骤 | 内容 | 验证 |
|---|---|---|
| W1-0 | `check-architecture.py` 新增宽口径工程词汇 ratchet，基线 `engineering-wide-ratchet.json`，`--tighten-ratchet` 同时处理两个基线 | `check-architecture.py` 通过；`test_architecture_checker.py` 14 个通过 |
| W1-1 | SPI 改名：`ToolSemantics` 四个标志（`emits_verification_report`、`reports_external_verification_failure`、`supports_independent_check_authoring`、`preserves_workspace_continuation`）；`ReconciliationKind::{StatePublication, DeliveryFinalize}`，线上取值保持 `source_publication`、`delivery_merge`。宽 ratchet 251 → 232 | `cargo check --workspace --all-targets` 通过 |
| W2(f) | 新增 `DomainPackages::delegation_provider(entry)`；`release/lifecycle.rs` 不再写死 `software-development`；Web 面板不再写死包名，使用 Host 返回的 `provider_domain`；删除 `KNOWN_DOMAIN_REFERENCES` 的例外 | `cargo check -p devdesk-host` 通过；架构检查通过 |
| W3-2 | `services/store.rs` 新增 `EVENT_TYPES`，`save` 里 `debug_assert!` 校验 | `cargo test -p devdesk-host` 通过 |
| W3-1（部分） | 决定记录增加 `assurance`（`host_session` 或 `bearer_grant`），出现在快照 `decisions` 里 | 同上 |
| W3-3 | 新增 `schemas/service-api.schema.json`（回执、快照、事件、错误、HTTP 状态表）；打进 SDK 包的拷贝清单；Host 单测核对事件类型清单与错误状态表和 schema 一致 | `services::` 31 个测试通过 |
| W3-4 | `/service/chunk`、`/service/file`、`/service/events` 在请求头 `X-DevDesk-Error-Version: 2` 时按错误码返回 400/401/404/409/410/429/503（503 带 `Retry-After`），不带头保持 403 | `http.rs` 3 个新单测；`rpc_contract_inventory.py` 通过（登记 `request.progress`） |
| W4-3 | `ImprovementPolicy.require_human_decision`（默认 false，false 时不出现在冻结的策略 JSON 里，旧策略字节不变）。`requires_human_decision()` 统一了 `driving.rs`（2 处）和 `adoption.rs` 的采用闸门：个人方法未开 `auto_adopt` 或策略要求人工决定时，采用都等待 `workflow.improvement.decide`。平台发布不适用（它没有操作员决定状态）。`rpc.schema.json` 加了同名可选字段 | `improvement/tests.rs` 新增 1 个单测；全量测试见下 |
| W1-2 | `EngineExtension::contribute_prompt(slot, facts, target)` 新钩子（`PromptSlot::{StepObservation, StepInput}`，`PromptFacts`）。`workspace_policy`、`test_execution_policy`、`independent_test_self_check`、`private_rebase_instructions` 的文字移入 `crates/engineering/src/prompt_contribution.rs`，core 只命名插槽和给出中立事实；`has_independent_red_consumer` 改名 `has_independent_check_consumer`。文本逐字不变。宽 ratchet 232 → 217 | engineering 新增 3 个单测；全量见提交说明 |
| W1-0b | 架构检查改进：① 宽口径加 `WIDE_BENIGN_USES` 良性白名单（Git-URL 技能导入、cargo-git 缓存、容器仓库名、`candidate_regression` 判定、"rebase the callback" 动词），按行匹配，条目不再命中即报 stale，基线 217 → 196；② 新增 `extension_coupling_errors`：domain/spi/core/adapters 生产代码不得点名可选扩展的工具（名单从 `kernel/engineering/tools` 读出）、不得假设某个扩展一定已注册（`registered_engine_extensions().first()`、字面量 `engine_extension_by_id("…")`），现存 2 处登记在 `KNOWN_EXTENSION_COUPLING` 并写明移除方式；③ ratchet "可收紧"不再逐行报错，合并成一条提示，`check-architecture.sh` 透传参数，可直接 `--tighten-ratchet` | `test_architecture_checker.py` 19 个通过（新增 5 个） |
| W1-3（简化） | 新增 Host 的组合根 `crates/host/src/composition.rs`：`register_builtin_extensions()` 和 `execution_adapters(root)` 是 Host 生产代码里唯一点名 L1 crate 的地方（原来是 `main.rs`、`projects.rs` 两处 cfg 站点）。架构检查新增规则，其他任何 Host 生产文件点名 `devdesk_engineering*` 都失败。**没有引入 `linkme`**：`devdesk-core` 是 `forbid(unsafe_code)`，分布式切片展开出来的 `link_section` 属性会被拒绝，而且这需要新增依赖。所以新增一个 L1 现在要改：`Cargo.toml` 的依赖和 feature，加上 `composition.rs` 里的两行，不是零改动 | host 193 个通过；`--no-default-features` 156 个通过；检查脚本单测 20 个 |
| W1-6（部分） | 外部扩展桥：清单 `handlers[]` 可声明 `requires_runtime_lease`、`reconciliation`、`optional_when_input_field_null`；新增 `tools[]`，由清单生成工具记录并作为配置包随扩展注册，替换或卸载时撤回（`core` 的 `replace/unregister_platform_extension` 现在同步管理扩展的包）。`ReconciliationKind::DeliveryOpen` 改名 `DeliveryStart`（线上取值不变）。新增端到端用例 `external_tool_workflow.rs`：签名、握手、真实子进程、工作流步骤调用、回执、卸载后工具记录消失。**未做**：回执校验器（外部无法提供 `ReceiptVerifier`）、乐观并发读集、多文件整包、材料读取回调和工作区挂载、分块帧和按处理器超时、内置自动启用、Agent 经外部进程调用的用例（Agent 调平台工具的通用路径已有测试，但没有接外部进程） | `external_tool_workflow` 1 个、`tool_records` 3 个通过 |
| W1-6b | 外部桥的前置：① 清单 `files` 多文件整包（每个文件按 SHA-256 固定，注册时和每次启动前都核对，改动即拒绝，数量/大小有上限）；② 宿主回调 `host.material.read`，只允许读本次调用参数里点名的材料，1 MiB 分块，经核心的授权与摘要核对，为此在 `ExtensionContext` 增加 `materials: Option<&dyn MaterialReader>`，`Engine` 实现它；③ 处理器 `timeout_secs`（1–600）；④ 修复上一提交引入的问题：处理器新增字段无条件序列化，会改变旧清单的 review digest，现在默认值不序列化，并有单测钉住。新增端到端用例：多文件整包、3 块读取 2.5 MiB 材料并核对摘要、越权读取被拒、处理器超时、改动附加文件后拒绝启动。**仍未做**：外部扩展写出二进制成品（需要 `host.material.put` 和分块输出帧）、工作区挂载给工具调用、回执校验器、内置自动启用 | `external_tool_workflow` 共 2 个、`tool_records` 5 个通过 |
| W1-6c | `host.material.put`：声明 `writes_materials` 的处理器可分块写出文件并封存为项目材料（核心 trait 改名 `MaterialAccess`，增加 `seal_material`，用 `extension:<id>` 隔离键，重试得到同一材料）。限制：按顺序、1 MiB 一块、每次调用最多 8 个文件合计 64 MiB；只读处理器不能声明；审阅摘要新增 `writes_project_materials` 标记。端到端：2.5 MiB 材料取反后写回并读回核对，重试得到同一 material_id，未声明的处理器写入被拒。**调用超时后已封存的材料会保留**（内容寻址，重试复用，不是泄漏）。仍未做：工作区挂载、回执校验器、内置自动启用 | `external_tool_workflow` 2 个、`tool_records` 6 个通过 |
| W1-7（开始） | 材料处理迁移的第一步：`material.process` 的只读操作清单从 core 移到处理器语义（`ToolSemantics.read_only_operations`、`effectful_when_argument`），`read_only_call` 和 `inspection_only_tool` 改为按语义判断，不再点名处理器和操作；3 个单测钉住（只读操作、OCR 参数使识别有副作用、只读工具判定）。`inspection_only_tool` 的判定略放宽：从"枚举恰为 inspect"变为"枚举全部是声明的只读操作且不能选计费参数"。**迁出本身没有做**：发现 `material.process` 由 Host 的 `project_service(engine, …)` 执行，依赖整个 `Engine`（材料校验、封存、OCR 凭据与计量），而扩展调用拿不到 `Engine`。具体顺序见计划 3.6 的"实施发现" | `material_semantics_tests` 3 个通过 |
| W1-7 步骤 1 | 材料处理迁移的接缝：`material_processor.rs` 的 `process_scoped` 保留 Host 策略（校验、重放、回执、OCR 意图、封存与格式核对），执行改走 `OperationExecutor`（`Operation{name,input,context}`），现有唯一实现是 SDK（Python）；三处调用统一到 `run_operation`；成品核对抽成 `seal_result`。行为不变。测试里可用 `with_executor` 换成假执行器，因此外壳的规则不再依赖 Python。新增 `material_seam_tests.rs` 5 个：执行器只拿到固定的材料字节和白名单参数；同一命令重放不再执行、改输入被拒；成品必须是名字承诺的容器（错容器、摘要不符、未回读、非 base64、无成品都不封存，同命令可重试）；输入被拒归为"未应用"且不留回执；发现类操作每次执行且不记录 | `material_seam` 5 个、`material_recovery` 2 个通过 |
| 文档 | `docs/design/reference/domain-service-api.md` 增加结果、事件、错误契约和 `assurance` 说明；`docs/crates/*/files.md` 用 `check-docs.py --write` 重新生成 | `check-docs.py` 只剩 3 条既有的失效链接 |

## 决定与偏差

- **没有禁止 bearer 签发签署角色。** `domain_services.py`、`service_signatures.py`、`service_composition.py`、`service_handoff.py`、`service_races.py` 以及 `composition_tests.rs` 都依赖"站点为每个经理签发 approver token"这一已支持的模式。直接禁止会让这些端到端用例失效，并改变产品行为。本轮先记录 `assurance`，是否禁止、用什么替代路径（跳转到 Host 会话、签名断言）需要维护者决定。
- 主 checkout 里有未提交的修改（`auto_planning.rs`、`core/lib.rs`、`domain/workflow/auto_plan.rs`、软件开发包目录），不在本 worktree 里。

## 待做

W1 其余步骤、W2 (a)–(e)(b)、W3 的 schema、错误码、feed、SDK、webhook、W4、整链脚本化回归。
