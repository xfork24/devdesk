# 架构目标差距与系统性改进计划（第二版）

> **历史规划说明：** 本文形成于 2026-12-19，记录当时的架构差距分析与分阶段规划，**不代表当前仓库现状**（例如生产多角色集群与 PostgreSQL 按租户账号行级隔离等能力均已落地）。当前架构与运行时能力请查阅 [`docs/design/`](design/README.md) 与 [`docs/runtime/`](runtime/README.md)。

审查日期 2026-12-19，分支 `restore/cleanup-regressions`（`445dd51c`）。只读审查：源码、`schemas/`、`sql/`、`plugins/*/domain.json` 与目录。没有运行 Docker、浏览器和真实模型验收。行号为审查时的记录，标 (U) 的是未核实项。

> **实施状态：** 分支 `feat/arch-l0-l1-collab` 已按本计划完成第一批低风险步骤，进度、验证结果和偏差见 [architecture-gap-progress.md](architecture-gap-progress.md)。

## 一、范围决定（维护者确认）

| 议题 | 决定 |
|---|---|
| 组织/租户隔离（存储、密钥、成本、经验按组织分） | **暂不改。** 保留在附录 A，作为后续阶段的输入 |
| 多进程 / 多机（位置透明的服务调用、持久认领、存储端口） | **本轮不改。** 见附录 A |
| 守卫（配置不可变、预览防过期、签名、摘要） | **暂时保持移除**，之后再议。方案中不依赖这些守卫 |
| `docs/plans/` 的 84 个目录 | 历史计划，保留，不整理 |
| L0/L1 中立与可插拔 | **本轮重点，要解决**（第三节） |
| 两团队协作迭代化 | **要解决**（第四节） |
| 外部平台（L3）契约 | **要解决**（第五节） |
| 个人经验与 RSI | **要解决**（第六节） |

本轮范围用 4 个工作包：**W1 L0/L1，W2 协作，W3 L3 契约，W4 经验与 RSI**。

### 对上一版的一处更正：端到端测试

上一版写"端到端测试不是门禁"，说得不准确。实际情况：

- CI 已经在跑分段的合同和验收：`rust.yml`（fmt、clippy、`cargo test --workspace`、架构和权限检查）、`e2e.yml`（Playwright、`check-domain-onboarding.sh`，其中包含 `delegation_smoke`、`delegation_restart --nested`、服务流和签名、接入包与软件开发包的联动检查）。
- 这些使用合成数据和脚本化替身，没有接真实模型。
- **没有的是整条链路的回归**：接入包建模 → 软件开发包产出新领域包 → 验收 → 发布 → 热启动 → 新包接受调用。`tests/entrypoints/business_pair.py` 测的是两个客户模型，不是这对包。手工的真实模型联调（`tests/live/domain_onboarding`）2026-12-16 未通过，且不是门禁。
- 因此 W2 的验收场景要自己建一个"脚本化 Harness"版的整链回归，见第四节。

## 二、本轮发现的更正

深挖时发现上一版的几处不准确，已按此修正：

- `structural_improvement` **有测试**：`crates/domain/tests/structural_improvement.rs` 有 7 个。缺的是文件内单测和性质测试，仓库里没有 `proptest`。
- 现有自动注入的 `task_references` 注入的是**其他项目**同一领域的 `rsi_observations`，不是 Agent 自己的历史。自己的历史只能靠 `agent.experience.*` 工具拉取。
- Agent 的稳定身份是 `subject`（随个人方法修订保持不变），不是实例 id。
- 已有 `engineering` 之外的外部扩展桥是真的，但 **Agent 经工作流调用外部扩展工具这条路径没有任何测试**，该路径视为未验证。

## 三、W1：L0 中立，L1 可插拔

目标：`domain`、`spi`、`core` 的非测试代码里不再出现 Git、PR、合并、变基、测试恢复等工程语义；新增一个 L1（文档解析、OCR 等）不改 core 和 host，不加 cargo feature。

### 3.1 现状量化

用与架构检查相同的 `ProductionSources` 扫描（排除 `cfg(test)`，包含注释和字符串），规则 A（git、PR、rebase、mainline、worktree、test_report、test_recovery、ToolSemantics 测试标志、`DeliveryOpen/Merge`、`SourcePublication`、`candidate_regression`、`stale_target` 等）的粗计数：

| crate | 命中 | 文件 |
|---|---|---|
| domain | 10 | 5 |
| spi | 14 | 2 |
| core | 146 | 30 |
| adapters | 69 | 14 |
| host | 20 | 7 |
| 合计 | 259 | 58 |

另有 `schemas/` 24 处（4 个文件）、`crates/spi/src/rpc_contracts.json` 5 处。`kernel/core/*.json`、`sql/`、`web/src/{core,sdk}` 干净。其中约 40 处是良性（Git-URL 的技能导入、docker 的 cargo-git 缓存、`DEVDESK_GITHUB_LOCAL_AUTH`、`paired_evaluation` 里通用的 `candidate_regression` 判定），需要白名单，净数约 220。当前检查只报 3 处，因为正则太窄。

### 3.2 泄漏分类和中立替换

**A. SPI 语义标志（核心泄漏）**

| 现在 | 位置 | 中立替换 |
|---|---|---|
| `ReconciliationKind::{SourcePublication, DeliveryOpen, DeliveryMerge}` | `crates/spi/src/extensions/handler_registry.rs:28-32` | 保留"交付"这个通用概念，用扩展声明的不透明角色标签；只有 "merge / source publication" 属于泄漏 |
| `supports_test_recovery`、`evaluates_external_test_failure`、`supports_independent_red_authoring`、`is_workspace_checkpoint` | `handler_registry.rs:124-150` | `emits_verification_report`、`reports_external_verification_failure`、`preserves_workspace_continuation`、`irreversible_delivery`、`refreshable_delivery` 这类通用布尔位，名字不带工程词 |
| 消费方 | `core/workflow/recovery/test_recovery.rs`（697 行，整个是工程逻辑）、`platform_reads.rs:375`、`workflow_evaluation.rs:38,51,128`、`step_sessions.rs:474`、`workflow_observation_facts.rs:534`、`workflow_outputs.rs:158`、`platform_runtime.rs:168-177`、`workflow_rework.rs:170`、`retries.rs:181` | 逻辑迁入 L1 的恢复钩子 |

`ReconciliationKind` 以 snake_case 序列化，外部扩展可能已经使用 `delivery_merge`（U）。重命名时保留 serde 别名。

**B. core/domain 里硬编码的证据角色名**

- `delivery_evidence_step("candidate_regression" | "source_publication" | "source_regression" | "review" | "candidate_advisory" | "green")`：`retries.rs:135-139`、`configured_workflows.rs:35-37`、`workflow_readiness.rs:190-198`、`workflow_detail.rs:205`、`test_recovery.rs:96,203`、`workflow_observation_facts.rs:159`。
- `domain/workflow/mod.rs:734-755`（`delivery_evidence_step`、`uses_repository_delivery`）、`workflow_failure.rs:52`（`requires_delivery_refresh` 即 `code == "stale_target"`）。
- `retries.rs:127-200` 的 `prepare_delivery_refresh` 是完整的 PR/回归刷新算法，错误信息里写着 "PR" 和 "合并回归"。
- 持久化键：返工 `assessment` 的 `failed_test_report_id`、`private_rebase`（`platform_reads.rs:297`、`workflow_segments.rs:163`、`runtime_queries.rs:136`），读模型键 `source_publication_recovery`、`source_publication_retry_budget`（`read_value.rs:264,272`），错误码 `"git"`（`admission.rs:506`）。
- 替换：证据角色名改由扩展描述符声明；算法移到已有的钩子 `retry_target_resolution`、`on_retry_failed_step`、`inspect_step_readiness`；失败类别用通用的 `needs_refresh` 取代 `stale_target`。持久化键用 serde 别名读取旧值、新写入用新名。

**C. core 里的提示词**

- `configured_runtime.rs:486-491`：`private_rebase_instructions`，写着 "Git rebase"、`delivery-rebase/git` 路径、"Never run Git ref changes"。
- `workflow_observation_facts.rs:250-259`：`workspace_policy`、`test_execution_policy`（含 npm、"repository"、"regression tests"）。
- `controller_runtime.rs:833,858,876`：写死 `workspace.checkpoint`、`git.source.publish`、`git.delivery.open|merge`、"target branch"。
- `auto_planning.rs:245-258`：`t == "git.delivery.merge"`。
- 替换：新增 `PromptContribution` 钩子，由扩展按插槽提供文本；`auto_planning` 的特判改为描述符字段 `required_delivery_tools`。工程扩展原样提供现有文本，行为不变。

**D. 项目和工作区数据模型**

- `domain/execution/execution.rs:4-8`：`Workspace{repository, path, mainline}`，存为 `workspace_definition`（`domain/records/mod.rs:47`）。
- 消费方：`project_creation.rs:15-104`、`workspace_commands.rs:58`、`adapters/configuration/catalog.rs:187,273-280`（SQL 直接查 `$.workspace_definition.repository`）、`project_migration.rs`、`host/domains/mod.rs:828-840`、`spi/extensions/extensions.rs:37-49`（`git_connection`，只有工程扩展在用）。
- 替换：`connection: Value` 不透明，加一个由 `PlatformExtension::normalize_connection`（已存在）算出的通用身份列；`git_connection` 移到 engineering。
- 另外 `domain/delivery/deliverable.rs:42` 的格式列表含 `"diff"` 和 `"test_report"`。
- 这是风险最大的一步：涉及持久化 JSON 形状、`catalog.rs` 的 SQL、`web` 的 `RepositorySettings.tsx`、`schemas/rpc.schema.json`、`tests/performance/export_baseline.py`、`sql/project/schema-v64.sql`。放在最后做，并保留旧形状的读取兼容。

**E. adapters 和 host**

- adapters：`runtime_workers.rs:117-122`（`private_rebase`）、`docker.rs:454,1302-1311`、`domain_work_purge.rs:131,205,215`、`payload_store.rs:569`（`head_branch`）、`feature_pack/{archive,retirement}.rs`、`permissions.rs:45`（`scoped_worktree_writes`）。清理类逻辑改走 `on_entity_purge`。
- host：`handoff.rs`、`handoff/{contract,plan}.rs`、`release/extension.rs:34,201`、`sandbox.rs:94`。交给 `PackageSourceExporter`。
- 良性白名单：`integrations.rs`（24 处 Git-URL 技能导入）、`docker.rs` 的 cargo-git 缓存、`main.rs:1190`。

### 3.3 扩展接口拆分

现状：`PlatformExtension` 27 个钩子，`EngineExtension` 52 个钩子（`core/src/extension_spi/extension_spi.rs:84,732`），`WorkspaceLeaseProvider` 5 个。只有 `EngineeringEngineExtension` 实现 `EngineExtension`，`core.workspace/1` 完全不碰它。core 在 55 处调用 `registered_engine_extensions()`，**对每个项目调用所有已注册的扩展，不按包的 `requires.extensions` 过滤**。

拆分为小的能力 trait，通过一个注册句柄上的可选访问器发现（例如 `fn recovery(&self) -> Option<&dyn RecoveryAdvisor>`）：

| trait | 来自 | 备注 |
|---|---|---|
| `ExtensionLifecycle` | `execute_command`、`tick_resources`、`prepare_resources`、`stop_owned_resources`、`drive_platform_cleanup`、`execute_query` | 通用 |
| `PlatformActionDriver` | `prepare_platform_plan`、`execute_platform_action`、`reconcile_platform_action`、`validate_platform_result`、`on_platform_result_admitted`、`stop_platform_action`、`derive_platform_operations` 等 | 通用 |
| `EvidenceProvider` | `augment_observation_context`、`read_execution_evidence`、`read_output_evidence_ref`、`validate_step_output_interfaces`、`workflow_delivery_summary`、`read_execution_publication_progress` | 通用，最后一个改名为 progress |
| `RecoveryAdvisor` | `inspect_step_readiness`、`is_conflict_failure_code`（改名 `requires_judgement`）、`rework_failed_step`、`on_retry_failed_step`、`retry_target_resolution`、`recover_reconciled_attempt` 等 | 现在带工程语义，改名后通用 |
| `WorkspaceContinuity` | `workspace_revision`、`workspace_recovery_source`、`recover_workspace_continuation`、`on_turn_completed_checkpoint`（改名 snapshot）等 | |
| `ProjectBinding` | `resolve_provided_input`、`authorize_project_selection`、`validate_project_state`、`on_project_connected` 等 | 通用 |
| `PromptContribution` | 新增 | 3.2 C 的出口 |
| `PackageSourceExporter` | `provides_package_source`、`check_package_source`、`verify_baseline`、`export_candidate`、`export_package_source` | 只有 host 的 handoff 调用 |
| 平台级 | `RpcProvider`、`CredentialProvider`、`EntityLifecycle`、`ToolProvider` | `core.workspace/1` 已经只用这一层 |

第一步用 shim：原 `EngineExtension` 转发到新 trait，行为不变。**按包过滤调用**是行为变化，单独做、放最后。

### 3.4 L1 注册：让新增 L1 不改 host

**今天新增一个内置 L1 要碰的地方：**

1. 新 crate 或 `adapters` 里的模块：`ExtensionDescriptor` 加 `PlatformExtension` 实现。
2. 工具记录：`kernel/<x>/` 内嵌文件，或手写 `configuration_bundle()`。
3. RPC 合同 JSON（如果有 RPC）。
4. 注册调用。`adapters` 内的模块在 `register_core_extensions`（`adapters/src/lib.rs:221`）加一行；独立 crate 则要：`crates/host/Cargo.toml` 的可选依赖和 feature、`main.rs:1031`、`projects.rs:159/161/250` 的 cfg、`workflow_snapshot.rs:63`，还有 `scripts/quality/dependencies.py:17` 的 `LAYERS`/`HOST_FEATURE` 以及 `check-architecture.sh`。

**改法：模块 trait 加链接期收集。**

```rust
// devdesk-core::extension_spi
pub trait ExtensionModule: Send + Sync {
    fn id(&self) -> &'static str;
    fn register(&self, ctx: &mut ModuleCtx) -> Result<()>;  // descriptor、bundle、rpc、providers
    fn attach_services(&self, _root: &Path, _a: &mut ExecutionAdapters) -> Result<()> { Ok(()) }
}
#[linkme::distributed_slice] pub static BUILTIN_MODULES: [&'static dyn ExtensionModule];
pub fn register_builtin_modules(root: &Path, a: &mut ExecutionAdapters) -> Result<()>;
```

- 每个 L1 crate 用 `#[distributed_slice(BUILTIN_MODULES)]` 声明自己。host 的 cfg 站点收敛成一次 `register_builtin_modules` 调用，host 里不再出现任何 L1 的类型名。
- 注意：链接器只保留被引用的 crate，需要一个聚合 crate（只含 Cargo 行）或一行 `use x as _;`。`host` 现在是 bin-only crate（`#[path]` 模块），要先拆出 lib，才能做干净的组合根。
- 零 Rust 改动的路径是外部桥，见 3.5。

### 3.5 外部（进程外）扩展补完

现状（`adapters/src/extensions/external_extensions/`）：清单 `format=1`（`mod.rs:54-76`，`deny_unknown_fields`），Ed25519 签名加 review digest，握手 `extension.describe`，经 `extension.external.{review,register,upgrade,unregister,list}` 注册。调用方法 `prepare_tool`、`execute_tool`、`reconcile_tool`、`tick_stage`、`on_entity_purge`、`dispatch_rpc`、`core_input.*`、`workspace.*`，宿主回调只有 `host.state.*`。

缺口（`build_instance`，`mod.rs:870`）：

| 缺口 | 现状 | 要补的 |
|---|---|---|
| 处理器语义 | 只有 `read_only` 和扩展级 `requires_network`；校验器、核对、钩子、资源全部硬编码关闭 | 清单声明完整的 `ToolSemantics` 位、`reconciliation`、`requires_runtime_lease`、`optional_when_input_field_null` |
| 工具记录 | 没有 `configuration_bundle()` 覆盖，外部扩展不发布工具记录 | 清单 `tools[]` 生成 `ConfigurationRecord`，经 `register_extension_bundle` 注册（`package.rs:796-891`） |
| 校验器 | `ToolSemantics.verifier` 是 `Option<&'static dyn ReceiptVerifier>`，外部无法提供 | 声明式（`receipt_schema` 加 `verdict_path`），或 `extension.verify_receipt` RPC 加适配器 |
| 乐观并发 | `prepare_tool` 返回空 `read_set` 和空 `changes` | 允许返回读集和变更 |
| 打包 | `spawn` 只落地单个可执行文件，多文件包（Python 库、模型）跑不了；摘要只覆盖清单和该文件 | 整包 staging，清单 `files: {path: sha256}` |
| 调用环境 | `call()` 以 `workspace=None` 启动，工具无法访问项目文件；帧上限 2 MiB；超时固定 30 秒；单槽串行 | 材料读取回调、工作区挂载、分块帧、按处理器超时 |
| 内置自动启用 | 无 | `<exe>/extensions/` 下用内置发布密钥签名的包自动启用 |
| 路径验证 | **Agent 经工作流调用外部工具没有任何测试**（`wave2_wasm_and_external_l1.rs:414,915` 只直接调 `ext.prepare_tool`）。核心派发路径存在（`platform_facts.rs:233` → `extension_for_handler` → `platform_runtime.rs:~815-845`） | 补一个工作流端到端测试 |

### 3.6 文档解析和 OCR 变成 L1

**现状接线：** 工具记录 `kernel/core/tools/builtin-tool-material-process-v4.json`（一个 enum 里 19 个操作）；处理器在 `KERNEL_HANDLERS`（`handler_registry.rs:383`）；`core/platform/platform_tools.rs:40-70` 硬编码只读操作清单；派发 `platform_facts.rs:188` → `host/domains/mod.rs:164` → `material_processor::workflow_process`；另外硬编码于 `plan_scope.rs:90`、`domains/sandbox.rs:189`、`handoff/contract.rs:231`、`workflow_execution_controls.rs:790`、`entity/materials.rs:169`。Host 侧 `transport/material_processor.rs`（784 行）通过 `DEVDESK_SDK`/`DEVDESK_PYTHON` 起 `sdk/domain/lib/materials/run*.py`，材料以 base64 传入，上限 64 MiB，输出上限 96 MiB，超时 90 秒。`ocr_policy.rs`（568 行）管项目策略、授权、凭据、用量计费和回执核对。`domains/l1.rs:1-2` 明确说材料传输不要求 `requires.extensions`。使用方是 `plugins/domain-onboarding`（`requires.rpc` 列出 `material.process`，无 `requires.extensions`）；`software-development` 不用；`pile-driving-report` 在外部仓库，是否用到 (U)。

**目标分组：**

| 扩展组 | 操作 |
|---|---|
| `material.document/1` | `inspect`、`pdf_read`、`pdf_render`、`pdf_merge`、`word_read`、`word_write`、`sheet_read`、`sheet_write`、`workbook`、`workbook_read`、`image_info`、`image_transform`、`layout`、`extract`、`document_capabilities`。每个操作一个处理器，如 `material.document.pdf_read`，各自声明只读，取代 `platform_tools.rs` 的硬编码清单 |
| `material.ocr/1` | `ocr_options`、`recognize`。需要宿主回调 `host.credential.lease` 和 `host.usage.charge`（今天在 `ocr_policy.rs`）。macOS 的 `recognize.swift` 与沙箱白名单冲突 |
| `material.report/1` | `preview`、`render`。有 `render_pin` 回执和 `recovery_fingerprint` 这类有状态逻辑，最后迁，或留在 SDK |

**迁移步骤（每步保持现有包可用）：**

1. 桥接补完（3.5 的工具记录、语义、材料读取回调、整包 staging）。
2. Python SDK 打成签名的多文件包，依赖要么在包内，要么在沙箱白名单内。
3. Host 的 `material.process` 变成路由：`process_scoped` 的校验和回执保留，执行改为 `extension_for_handler("material.<group>.<op>")`，不再 `Command::new(python)`。
4. 保留 `builtin-tool-material-process:4` 记录和 `material.process` 处理器作为兼容别名，新增按组的 v5 工具记录。
5. 兼容垫片：隐含扩展表（`requires.rpc` 或 handlers 含 `material.process` 即隐含 `material.document/1` 和 `material.ocr/1`），由 `gate_extensions` 查询，使 `domain-onboarding` 不用改清单。
6. 之后把 OCR 策略和计费移成回调，删除 `material_processor` 里的 Python 路径，新包显式声明所需扩展组。

**实施发现（迁移开始后补记）：**

- `material.process` 不是扩展调用。它走 `PlatformAction::ProjectService`，由 Host 的 `project_service(engine, request)` 执行，用到整个 `Engine`：`describe_material`、`validate_material`、`read_material`、`seal_scoped_material`，以及 `ocr_policy` 的凭据、计量和回执核对。`PlatformExtension::execute_tool` 拿到的 `ExtensionContext` 没有 `Engine`，只有本轮新增的 `MaterialAccess`（读、写）。所以直接把 `material.document.*` 注册成扩展处理器，执行不了。
- 真正迁出要按这个顺序：① 把 `process_scoped` 拆成"Host 策略外壳"（校验引用、数量、范围，重放，回执，封存和格式核对）与 `execute_operation(operation, input)`；② 外壳用已有的 `MaterialAccess` 把材料交给扩展（读回调已有），扩展用 `host.material.put` 写出成品，外壳读回后再做 PK、%PDF 等格式核对；③ 只读、不涉及计费的操作先迁：`inspect`、`image_info`、`pdf_read`、`word_read`、`sheet_read`、`workbook_read`、`document_capabilities`、`layout`、`extract`；④ Python SDK 打成多文件签名包，它的第三方依赖要么随包，要么在沙箱白名单；⑤ 内置发布密钥自动启用（尚未做）；⑥ OCR 的凭据租用和计费改成宿主回调（`host.credential.lease`、`host.usage.charge`），最后迁。
- 第 ① 步已做：`process_scoped` 的执行走 `OperationExecutor`（`material_processor.rs`），测试可替换执行器，`material_seam_tests.rs` 钉住外壳规则。第 ② 步已对只读操作做完：登记了 `material.document.<操作>` 的扩展服务这些操作，拿到材料引用并经 `host.material.read` 读取，没有扩展时走 SDK，失败不回退（`material_delegate.rs`）。生成文件的操作（`workbook`、`pdf_merge`、`pdf_render`、`image_transform`、`word_write`、`sheet_write`）也已支持：扩展经 `host.material.put` 写出，外壳校验引用属于本项目、用途为 `result`、文件名正确，读回后核对摘要和容器格式。`preview`、`render`（报表组）与 OCR 仍走 SDK。Python SDK 已打成自带运行时的签名扩展（`extensions/material-document/`，见其 README），这一步没有给桥接加按文件的清单，因为运行时太大，改为固定单个压缩包的摘要。整链（真实签名外部进程 → `material.process` → 读与写）有测试：`material_chain_tests.rs`。
- 已先做的：`material.process` 的"哪些操作是只读"从 core 的硬编码移到处理器语义（`ToolSemantics.read_only_operations` 和 `effectful_when_argument`），core 的 `read_only_call` 和 `inspection_only_tool` 不再点名这个处理器和操作清单。行为不变，有单测钉住。

### 3.7 版本协商

现状：`negotiate`（`spi/src/protocol/domain_protocol.rs:200`）是精确字符串比较。`requires.extensions` 是匹配 `^…/[1-9][0-9]{0,9}$` 的字符串（`schemas/domain-package.schema.json:231,239`）。大约 13 处精确比较：`package.rs:62/457/708/814/858/867/975`、`invocation.rs:259/278/488`、`project_scope.rs:322`、`registry.rs:614` 和 `package_dependency_unavailable`（SQL 比较 `e.id||'/'||e.version`）、`service_upgrade.rs:62`。`PlatformRegistry` 本身能容纳 `foo/1` 和 `foo/2` 两个不同引用。阻碍并存的是三件事：处理器名全局唯一（`duplicate_handler`，`handler_registry.rs:470-475`）；外部注册表按 `id` 为键且 `activate` 拒绝降级；校验器合同必须与引用一致。

设计（模式改动最小）：

- 描述符加 `satisfies: Vec<u32>`，默认 `[version]`。向后兼容的 `/2` 声明 `satisfies:[1,2]`。
- `requires.extensions` 保持 `id/N` 形式，**包清单不改语法**；解析在 host 侧完成：`Capabilities::resolve(&Requires) -> Result<ResolvedExtensions>` 把每个需求映射到已注册的、`satisfies` 覆盖该需求的最高具体引用，并持久化解析结果。13 处精确比较改为读解析结果。
- 处理器命名：`/1` 保持 `id.op`；不兼容的 `/2` 用 `id.v2.op`，在 `register_extension` 里强制该前缀约定；兼容重叠的注册别名。
- 外部扩展表的键改为 `(id, version)`，对并存的主版本去掉降级拒绝。

### 3.8 开放枚举

- `HarnessProvider`（`domain/src/execution/runtime.rs:9`，6 个变体）：约 260 处引用、约 55 个文件、78 个 `HarnessProvider::X =>` 分支，主要在沙箱配方、ACP 设置和权限后端。**建议不改成数据驱动**，它不阻碍 L1。
- 交付格式已经是 `String`，只在一处校验（`deliverable.rs:42`，列表为 `markdown, diff, test_report, json, text`；同样的列表在 `schemas/rpc.schema.json:4182` 和 `web/src/kit/AgentCatalog.tsx:1529`）。分支点：`configured_runtime.rs:181`、`workflow_outputs.rs:779`、`retry_drafts.rs:153`、web 的 `DeliveryContent.tsx:255`。**只改这个**：新增面向二进制的格式（如 `file`，即 MaterialRef 列表或 `document`），并允许扩展注册 `x.<扩展id>/<名字>` 格式，约 6 处改动。

### 3.9 检查脚本

`check-architecture.py`：`ENGINEERING_VOCABULARY`（:123）区分大小写，只扫 domain、core、adapters；`DEEP_ENGINEERING_VOCABULARY`（:164）不区分大小写，扫 5 个 crate，基线 `engineering-debt-ratchet.json` 只有 3 处。两者都漏掉：散文和提示词里的 `git`、`rebase`、`mainline`、`test_report`、`test_recovery`、ToolSemantics 标志名、`Delivery*`/`SourcePublication`、`source_publication`、`candidate_regression`、`stale_target`、中文词（测试、仓库、分支、合并、回归），以及 `rpc_contracts.json`、`schemas/*.json`、`kernel/core`、`sql` 这些非 Rust 资产。

改为：一条不区分大小写的规则 A，扫 domain、spi、core、adapters、host 的代码、注释和字符串，再加对 `kernel/core`、`schemas`、`rpc_contracts.json` 的 JSON 扫描和中文词规则；保留 ratchet（只降不升）；白名单见 3.2 E。新基线毛数 259 / 58 个文件，白名单后约 220。

### 3.10 迁移顺序

每一步都保持 `cargo test --workspace` 通过。

| 步 | 内容 | 风险 |
|---|---|---|
| 0 | 新检查以只报告模式上线，记录基线 | 无 |
| 1 | spi 里 `ToolSemantics` 标志和 `ReconciliationKind` 变体改名，保留 serde 别名。约 12 个 core 站点加 engineering `lib.rs` 和 host，编译器会逐处指出 | 低 |
| 2 | 提示词钩子 `PromptContribution`；工程扩展原样提供现有文本。断言提示词文本的测试 (U) | 低 |
| 3 | 模块注册表（3.4）；把 host 的 cfg 站点收敛 | 中，要先拆 host 的 lib |
| 4 | 证据角色名改由描述符声明；`prepare_delivery_refresh` 和 `test_recovery.rs` 迁到 `RecoveryAdvisor`；持久化键加别名 | 中 |
| 5 | 扩展 trait 拆分（先 shim，最后才做按包过滤） | 中 |
| 6 | 外部桥补完（3.5） | 中 |
| 7 | `material.*` 变成 L1，含兼容垫片（3.6） | 中高 |
| 8 | 版本协商（3.7）；交付格式开放（3.8） | 中 |
| 9 | `Workspace` 的 `connection` 不透明化，`git_connection` 移出 spi | 高，最后做 |
| 10 | adapters 的清理列表改走 `on_entity_purge`；host 的 handoff 改走 `PackageSourceExporter` | 中 |

**需要协调的在途工作：** 工作区目前有未提交修改，涉及 `core/lib.rs`、`auto_planning.rs`、`domain/workflow/auto_plan.rs` 和软件开发包目录；第 2 步的提示词改动会碰 `auto_planning.rs`，要先和这批改动对齐。受影响的测试和夹具：`crates/adapters/tests/*`（通过 dev-dependency 引入 engineering）、`engineering-adapters/tests/*`、`domain/tests/auto_plan.rs`、`pure_l0_host_tests.rs`（断言工程 RPC 名不存在）；插件和 web 资产里烘进了这些名字：`plugins/software-development` 的 `operation_evidence` 键和 `runtime/worker.mjs`、`ImprovementReceipt.tsx`、`scripts/quality/pilots.json`、`tests/live/*`。

### 3.11 验收

1. 不改 core 和 host，新增一个进程外示例 L1（如 `doc.summarize/1`），领域包声明后，Agent 在工作流里调用成功。
2. 同一个扩展的 `/1` 和 `/2` 同时注册，两个包各自解析到自己需要的版本。
3. `domain-onboarding` 不改清单，仍可使用文档解析和 OCR，操作经 `material.*` 扩展组执行。
4. 架构检查的新基线从约 220 降到 0（白名单除外），且 `pure_l0_host_tests` 通过。

## 四、W2：两个团队的协作改成对话

### 4.1 今天的票据状态机

源账本命名空间 `devdesk.workflow.delegation.v1`，位于源项目库。键：`out:{id}`（源票据）、`in:{id}`（接收方镜像）、`root:{root}`（门闸 `{pending[], remaining, latest_by_key}`）、`job:{id}`（outbox）、`entry:{name}`、`parent:{owner}`、`package:{id}`、`candidate:{id}:{h}`。`id = hash("delegation.v1", source, root, request_key, revision)`（`core/delegation/mod.rs:188`）。

| 状态 | 进入 | 触发 | 位置 |
|---|---|---|---|
| offered | — | `workflow.delegation.offer` 工具或控制器 `call` | `core/delegation/mod.rs:417`、`service.rs:110` |
| received / ready | offered | `ledger::receive`（`mod.rs:772`）：入口 `automatic` 则 `ready`，否则 `received` | `host/domains/delegation.rs:1083-1090` |
| ready | received | 操作员 `accept`；否则 `rejected` | `delegation.rs:287`、`mod.rs:681` |
| starting | ready | `advance` → `begin()` 写目标实体和选择 | `delegation.rs:494,1091` |
| running | starting | `start_reserved` 设置 `target_root` | `delegation.rs:550,1095` |
| waiting_input | running | `observe` → `find_question` 发现 WaitingInput 步骤 | `delegation.rs:729,1159` |
| answer_pending | waiting_input | 操作员 `answer`（intent `supplement`）或控制器 `answer` | `delegation.rs:347`、`service.rs:52` |
| running | answer_pending | `deliver_answer` 发 `workflow.step.input`；被拒回到 waiting_input | `delegation.rs:637,1123-1132` |
| reported | running | 目标根 Completed | `delegation.rs:1150-1161` |
| blocked / failed | running | 目标 Failed → blocked；Cancelled → failed | `delegation.rs:1157-1158` |
| accepted | reported | 操作员 `review` 或控制器 `adopt` | `mod.rs:971` |
| cancelling | 多个状态 | 操作员 `cancel`；`answer` 且 intent 为 `change_requirements`；服务停止；控制器 `cancel` | `delegation.rs:339,364`、`service.rs:79` |
| cancelled | cancelling | `advance` 停子并写证明 | `delegation.rs:933-1070` |
| expired | 非 cancelling | 截止时间到 | `delegation.rs:921` |

`accepted`、`cancelled`、`rejected` 是终态。`admitted` 在 `wait_state`（`mod.rs:564`）被读取，但我没有找到写入方。服务来源的票据由 `services/controller.rs::drive` 驱动。

每张票据存：身份和路由（`id, source, root, member, execution, plan_revision, owner, parent, chain, deadline, digest, events[≤512]` 等）、`request{destination, entry, request_key, revision, data, deadline, budget}`、`source_basis{confirmation_id, output_id, digest, authorization_digest, contract, extension, public_blueprint}`（只能由 Host 设置，`mod.rs:431`）、接收方字段、对话字段 `question/answer/last_answer/rejected_answer`（单个）、报告字段、变更与停止字段。**票据没有 JSON Schema**，只有 RPC 参数有（`schemas/rpc.schema.json:7716-7723`）。

### 4.2 六项改动

**(f) 去掉对 `software-development` 的硬编码（第一步，机械）**

- 硬编码点：`lifecycle.rs:566,575,595,609,812,903`；`web/src/kit/DelegationAuthorizationPanel.tsx:110,114,261,279,284`；`handoff.rs:10-11`（`sdk.domain-package.v1/v2` 常量）；`lifecycle.rs:700-703,775-779`（用 `contract.is_object()` 选入口）。
- 查找链：消费方 `authorize.fixed.services[intent]` 给出服务 → `service_catalog` 取该服务的 `delegation_entry`（提供方 `domain.json:1493,1588,1683`）→ 提供方 `domain.json` 新增顶层 `delegation_entries[{name, type_ref, workflow:{definition|default}, origin_field, result_ports, services}]`，经 `DomainPackages::delegation_entry(name) → (domain_id, decl)` 解析 → 候选项目来自 `packages.projects(domain_id)`。
- web：去掉回退，由 Host 提供 `provider_domain`、`entry_type_ref`、`entry_workflow_ref`。
- `check-architecture.py`：删除 `KNOWN_DOMAIN_REFERENCES` 中 `lifecycle.rs` 的条目（`:25-30`），否则脚本报"stale"。`sdk.domain-package.*` 不触发规则（不是包名）。web 端的包名检查是新增的，`check-web-boundaries.mjs` 目前只检查导入 (U)。
- 协议搬迁范围：**可以搬**的是 H1 合同与提示词（`contract.rs`）、候选检查、SDK 构建与签名（`handoff.rs`）、基线与计划检查，进 L1 扩展，扩展 SPI 已有 `provides_package_source`、`export_candidate`、`verify_baseline`、`check_package_source`（`handoff.rs:65`、`engineering-adapters/src/lib.rs:217`）。**留在 Host 的**是通用闸门原语：票据账本和 `source_basis` 守卫、`decision-source`/`required-decision` 标签与 `decide|authorize|rework|respond` 绑定（`gates.rs`）、`release/*`（约 9k 行，含 H1/H2/H3 的 kind 字符串）。这一轮不搬 `release/*`。

**(c) 票据绑定发起步骤，计划修订不再误杀（第二步，是 amend 的前提）**

- 现在有四处按计划修订相等性检查：`core/delegation/mod.rs:891`（恢复）、`:1017`（审阅/采纳）、`service.rs:55`（控制器答复）、`services/controller.rs:262`（驱动时停止）。
- 票据已经存了 `member`、`execution`，服务票据还有 `node`；`active_execution_matches`（`mod.rs:795`）已处理重试链；计划变更会把未变执行以同一 id 沿用（`workflow_change_commit.rs:698-702,842`）。
- 改法：把计划修订相等替换为 `issuer_alive(root, ticket)`：member 在当前计划里有相同 `node_id`（或相同 execution id）的步骤。所有新票据都存 `node`。没有 `node` 的旧票据按冻结行为用严格相等。只有发起步骤被移除或替换（`replaced_execution_ids`）才停。
- 计划变更的不变式：(1) 预览列出节点被替换或移除的在途票据；(2) 应用时对 `root:{root}`（`pending` 集合）做读集见证，并发的 offer 或 adopt 得到 revision_conflict 重试；(3) 应用时没有票据处于 `starting` 或 `cancelling`；(4) 重绑的票据记录 `rebound[{change_id, from_exec, to_exec}]`，`update()` 禁止改 `execution`（`mod.rs:658-667`），要用专门函数；(5) 只有计划里被删除的才取消。
- 未验证：运行中或等待输入的发起执行在计划变更时是否总是 `restored_executions`（看 `workflow_change_preview.rs` 约 :774）。

**(a) 消息线程与结构化提问**

- 现状：单个 `question` 和 `answer`，每轮覆盖。服务来源的提问是纯文本，最多 500 字符且只允许一个 `?`（`service.rs::service_question`，`PublicQuestion` 是 `deny_unknown_fields {question}`）；服务来源的答复只收文本（`delegation.rs:316`）；问题 id 哈希了计划修订（`delegation.rs:788`），子计划一变问题 id 就变。
- 新增：追加式行 `msg:{id}:{seq}`，字段 `{seq, from: "source"|"target", kind, reply_to, body:{text, options[{id,label}], refs[{type: clause|model_revision|material|delivery, id}], model_revision}, materials[MaterialRef], at, by, digest}`。问题种类：`clarify_fact | confirm_decision | choose_option | request_material | challenge_model`。票据加 `thread{last_seq, open_question_seq, rounds}`。
- 保留 `question/answer/last_answer` 作为当前未决消息的投影，旧读取方（`inspect_projection` `mod.rs:148`、`wait_state` `mod.rs:562`、控制器 `prompt`）继续可用。
- 初始限制：轮数 ≤ 16、同时只有一个未决问题、文本 ≤ 8192、选项 ≤ 8、引用 ≤ 16、材料 ≤ 32（沿用现有）、线程 ≤ 256 KB。
- 触点：`service.rs::service_question` 解析结构化 `@question{question,kind,refs,options,model_revision}`；`delegation.rs::dispatch` 的 answer 分支加 `choice`、`refs`、`thread_seq`，已签 H1 允许时服务来源也可带材料；`deliver_answer` 把选择序列化进 `workflow.step.input` 文本，问题 id 去掉计划 id，计划 id 放进 `binding`；`query.workflow_delegation` 增加 `thread` 视图；RPC 合同改 `rpc_contracts.json`、`schemas/rpc.schema.json`、`invocation.rs:411`、`sdk/domain/catalog.json`。旧票据没有 `thread`，按 `last_seq=0` 处理（代码本身基于 `Value`，自然兼容）。
- 测试：多轮问答、超限、同一 `command_id` 重放、缺 `thread` 的旧票据。

**(d) 澄清和模型评审带事项上下文，答复变成新的模型修订**

- 现状：`business-clarification` 和 `model-review` 只收 `{title, request, acceptance}`（`additionalProperties:false`）；`consultation` 处理器（`worker.mjs:1100-1196`）每次起一个全新、无关联的单步事项；被委托的子项目根本不能调用服务（`service.rs:124-139`、`mod.rs:392`），只能用 `needs_input` 文本提问。
- 设计：把结构化线程问题路由给接入方，由生命周期 reducer 在 `snapshot.questions` 里看到（`worker.mjs:~735`）。上下文以 `matter{request_id, root, model_revision, delegation_id, question_seq, clauses[]}` 传入，发布为 `domain-onboarding.model-review` v2，保留 v1（服务按 id 加版本区分）。`matter` 由 Host 从 `parent:{owner}` → `in:{id}` 注入，研发侧无法伪造。
- 结果：`{kind: "fact"|"model_change", ...}`。`model_change` 时调用新的 worker 操作 `reviseModel`（`workflow.step.rework`，复用 `returnStep` 的 `return_inputs` 绑定，目标 `outline`），升 `s.model_revision`（`worker.mjs:546`），触发 H1 重签（`:708-711`），随后发 `amend`。
- 给 `source_basis` 加 `model_revision`（该字段目前不在 H1 定义里）。

**(e) 验收失败回到建模，上限可配**

- 现状：`returnStep.fixed.return_inputs` 只有 `definition→draft`；`gates.rs::return_target`（:164）对 H2 回退到本闸门自己的执行；H2 选 `retest` 去 `repair_target`（`gates.rs:299`，即带 `decision-source:current-definition` 的步骤，也就是 `implement`），只能重新发出修复；`onboarding-v4.json` 的 `rework_policies` 只有 `definition_review {entry_step: interview, max_reworks: 5}`。
- 设计：新 `onboarding-v5` 工作流：验收步骤增加来自 `outline` 的 `draft` 输入，`return_inputs.acceptance_model: "draft"`；新增策略 `acceptance_remodel`，自带 `max_reworks`。`return_target` 按 `kind[:target]` 取值。H2 决定的 schema（`worker.mjs:~940`）增加 `target: "implementation"|"model"`。`gates.rs:546-552` 的负载不变。返工预算由 `consume_native_rework_budgets`（`workflow_rework.rs:275`）自动扣。
- 上限冻结在工作流修订里（`domain/workflow/mod.rs:149`，校验 `:861`），要改就发新修订；`human_driven` 返工绕过上限（`workflow_rework.rs:274`）。24 次探索调用上限是 `worker.mjs:320` 的字面量，"额外授权"提示也无法提高。改为 `domain.json` 的 `services[].limits.exploration_calls`，加项目覆盖实体和操作员 `extend` 动作，保留硬上限。

**(b) `amend`：把新的模型修订送进在途的子工作流**

- 现状：`change_requirements`（`delegation.rs:332-345`、`service.rs:300-310`）把票据置为 `cancelling`，子工作流被取消，H1 重签，再发新修订；`handoff.rs::check_replacement`（:106）要求前一张票据是 `cancelled` 且 `confirmation_id/output_id/digest` 全新。子项目的合同在 `begin()` 里被冻结进 Feature 实体的 `implementation_context` 文本（`delegation.rs:404`、`contract::feature` `contract.rs:111`），该实体用 `require_unstarted` 创建；背景上下文只允许人工编辑（`entity/material_commands.rs:33-54`）。接入方现在的 H1 变更已经是 cancel-and-reissue（`worker.mjs:693-704`）。
- 新增源状态 `amending`（running → amending → running），`amending` 期间观察到的报告丢弃（同 `superseded_report`，`delegation.rs:1041`）。票据加 `basis_revision`（默认 1）和 `amendments[{seq, basis, supersedes, reason, status: pending|applied|rejected}]`。**票据 id 保持不变**，不随 `basis_revision` 变。
- 新 RPC `workflow.delegation.amend{delegation_id, expected_revision, command_id, basis_ref, reason}` 以及控制器动作 `amend`（`service.rs::execute`）。Host 用同一套 `request_data`/`contract::feature` 代码按新 `source_basis` 重建 `data`。守卫：新 `confirmation_id` 必须不同、同一 `request_key`、H1 的 `decisions::active` 守卫（同 `lifecycle.rs:953 offer`）。
- 子工作流如何消费：用现有的计划变更操作 `SetInputs`（`planning/workflow_change_preview.rs:883`）给 Feature 实体一个新修订。代价是 `inputs != old.inputs`（`:1105`）会给所有步骤播种，子工作流在同一个根上完整重启，子树取消（`workflow_change_commit.rs:860-873`）。分两步改进：先给工程工作流加一个可选的 `amendments` 输入端口（Feature v23，只被 `requirements` 消费）；再让 L0 只对变更的端口重新播种（改 `workflow_change_preview.rs:1100-1106` 和 `:1335`）。冻结在 v22 的子项目没有该端口，票据按冻结计划记录 `amend_mode: "port"|"restart"|"unsupported"`，`unsupported` 回落到旧的取消路径。
- 越过不可回退点（已合并、已构建或 `reported`）：拒绝 amend，改发 `package-change` 或 `package-repair` 票据，带 `source_basis.supersedes = old.confirmation_id`，基线为已交付的提交。需放宽：`handoff.rs:50-55`（repair 要求相同 `source_basis`）、`handoff.rs:220-221`（`validate_repair`）、`check_replacement`（当 `supersedes` 匹配时允许前一张为 `accepted`）、`contract.rs:97-107`（`baseline_commit == change.commit`）、`repair.rs::intent`。
- 测试：running、waiting_input、blocked 三个状态下 amend；amend 与报告赛跑；对冻结在 v22 的子项目 amend；针对新 H1 的 repair。

### 4.3 实施顺序

1. (f) 去硬编码，机械且风险低。
2. (c) 票据绑定发起步骤，是 amend 的前提。
3. (a) 线程存储和结构化提问。
4. (e) `onboarding-v5` 和 `return_target` 的建模回退路径，上限可配。
5. (d) `matter` 上下文、`model-review` v2、`reviseModel`。
6. (b) `amend`，先做 `restart` 模式。
7. (b) L0 按端口重新播种，加 Feature v23 的 `amendments`。
8. 针对新 H1 的 repair。

每一步一次提交，附被触及 crate 的单测。

### 4.4 整链验收场景

1. 接入事项到达 H1，研发收到票据。
2. 研发提一个结构化的 `choose_option` 问题。
3. 接入方的答复暴露模型变更。
4. 接入方重签 H1 → `amend`；子工作流重启或重跑 `requirements`，票据一直处于 `running`。
5. 中途改一次根计划，不应停掉票据。
6. 研发报告 → H2 以 `target:model` 失败 → 建模回退 → 新 H1。
7. 发出取代式 repair 票据 → H2 通过 → 发布 → 热启动 → 新包立即能接受服务调用。

**测试工具：** 最快的是主机 crate 里的 Rust 测试，使用脚本化的 `ports::Harness`，参考 `crates/adapters/tests/support/phase_gate.rs` 和 `crates/host/src/workspace/adapter_injection_tests.rs`，两个夹具包已有 `tests/fixtures/domain-packages/*-current.zip`；"两个项目的 Workspace 加注入 Harness"是否已有 (U)。确定性的 Python 路径是 `tests/entrypoints/delegation_smoke.py`、`delegation_restart.py`（已在 `check-domain-onboarding.sh` 中）。真实模型版 `tests/live/domain_onboarding/change_requests.py` 不进门禁。需要的夹具：分析师（`@study`）、工程 PM（`@question{…}`）、H2 评审的脚本化回复，以及两个已发布入口的项目。

## 五、W3：外部平台（L3）接入契约

### 5.1 现状表面（来自代码）

- RPC 都经 `dispatch`（`services/mod.rs:190`）；带 `ds_` bearer 的 `POST /rpc` 走 `services::external_rpc`（`main.rs:~482`、`http.rs:16`）。
- 可用 bearer 的方法：`list`、`describe`、`query`、`command`、`submit`、`upload.begin|commit|cancel`、`get`、`list_requests`、`files`、`respond`、`cancel`、`acknowledge`。仅本地操作员：`bind`、`target`、`trace`、`publish`、`grant`、`revoke`。bearer 参数里约 25 个保留键（`actor`、`role`、`owner`、`scope`、`organization`、`payer`…）会被拒绝（`mod.rs:~200`）。
- HTTP 路由（`main.rs:1487-1489`）：`POST /service/chunk`、`GET /service/file`（带 ETag）、`GET /service/events`（SSE，`Last-Event-ID` 或 `?cursor=` 续传，全局 64 路，250 ms 轮询，终态事件后关闭）。
- 提交回执（`requests.rs:~115`）：`{request_id, status:"queued", interaction_mode, version, digest, cursor:1, revision:1, events}`。快照（`requests.rs:22-53`）含 `request_id, cursor, files[]` 以及 `input, project_id, service, version, status, interaction_mode, progress, branches, revision, interaction, result, error, acknowledged, digest, created_at, decisions, pending, effects`，签署角色看到的 `input` 为 null。事件：`{request_id, seq, revision, type, status, time_ms, detail}`。
- 事件类型：`request.accepted|started|completed|failed|cancelling|cancelled`、`progress`、`message`、`file.available`、`interaction.required|closed|resolved`、`delivery.acknowledged`、`call.accepted|progress`、`controller.accepted|answered|delivered|failed|cancelled`。`detail` 在各个 `tx.save` 站点是自由的 `json!`。
- 授权：`Access::authorize`（`mod.rs:82`）加载 grant（以 hash(token) 存于 `entries(kind='grant')`），校验范围匹配和未过期，构造 `owner = hash(scope, source, subject[, org])`；`Access::check`（`mod.rs:120`）是逐请求可见性规则；`requests::signer()`（`requests.rs:16`）是签署集 `approver`、`developer_authorizer`、`release_approver`；`routing::apply`（`routing.rs:~119`）要求交互角色等于 grant 角色，并阻止已作为 `reviewer` 的人再签署同一请求，签署人还必须匹配评审草稿的 `sha256`。
- 错误：`failure()`（`main.rs:92`）只映射 `method_not_found`→-32601、`invalid_params`→-32602，其余全部 -32000 加 `data.code`；`/rpc` 总是 HTTP 200；缺凭据 401；`chunk` 和 `file` 的错误一律 403（`http.rs:66`）；`events` 首次轮询失败一律 403，达到上限 429，坏游标 400，流中途出错静默结束。bearer 没有失败限流 (U)。Host 头必须等于 `app.authority`（`main.rs:126`），反向代理后要转发。

### 5.2 `service.*` 的 schema

- 事实：`rpc.schema.json`（8611 行）有 58 个 `allOf` 的 `{if: method 常量|枚举|模式, then: params}` 条目，只有参数，没有结果和事件 schema；`service.*` 一条都没有；`rpc_contracts.json:2361-2532` 只有访问、范围、前置条件。`rpc_contract_inventory.py`（`check.sh:13`）强制：源码中每个 RPC 字符串字面量都在清单里、HTTP 路由与清单完全一致、变更操作必须有前置条件。
- 做法：
  - `$defs` 新增 `ServiceScope`、`ServiceSubmit`、`ServiceRespond`、`ServiceReceipt`、`ServiceSnapshot`、`ServiceEvent`（按 `type` 做 `oneOf`，每个类型有各自的 `detail`）、`ServiceFileMeta`、`ServiceError`；每个 bearer 方法一个 `allOf` 条目，`additionalProperties:false`，仅本地的方法同样处理。
  - 结果放进新文件 `schemas/service-api.schema.json`，`$defs` 键用 `service.get#result` 这类，并加进 `package.sh` 的 sdk 和 web 拷贝列表（约 :140）。
  - 事件目录用 Rust `const EVENT_TYPES`（`services/store.rs`），`save` 拒绝不在其中的类型，配单测；把每种类型的 `detail` 固定下来（`calls.rs:317`、`controller.rs` 里有临时形状）。
- 错误分类（`/service/*` 用新的 `error_http(code)`，`/rpc` 继续 HTTP 200 加 JSON-RPC 码）：

  | 码 | HTTP | 含义 |
  |---|---|---|
  | `unauthenticated` | 401 | 缺失或未知 token |
  | `grant_expired` | 401 | token 过期或被撤销 |
  | `permission_denied` | 403 | 角色或可见性拒绝 |
  | `not_found` | 404 | 跨所有者访问仍用 `permission_denied`，不泄露存在性 |
  | `invalid_params` | 400 | |
  | `idempotency_conflict` / `revision_conflict` | 409 | |
  | `interaction_closed` / `interaction_expired` | 409 / 410 | |
  | `storage_busy` | 503 加 `Retry-After` | |
  | `rate_limited` | 429 | |

  今天 `denied()` 是单一错误码，拆开是行为变化，放在 `error_version` 字段后面。
- 要扩展的检查和测试：`rpc_contract_inventory.py`（新 RPC、新路由 `/service/feed`、webhook 方法）、`rpc_contracts.json`、Rust 的 `failure()` 映射、新 `tests/entrypoints/service_schema.py`（把真实响应对 schema 验证，借 `service_stream.py` 风格和 `domain_services.py` 的 Client/External）、加到 `check.sh`、`check-docs.py` 链接检查。

### 5.3 客户端 SDK

现状：`web/src/sdk` 只给 iframe 用（`domain-services.ts` 的 `serviceEnvelope`）；`sdk/domain` 是包作者工具链；唯一的外部客户端是测试夹具 `tests/fixtures/domain-services/site/server.py` 的 Python `External`（461 行）。

- 新包 `sdk/service-client`，名称 `@devdesk/service-client`，纯 TypeScript、ESM、Node 24 且浏览器安全、零依赖。
- 只**生成类型**：`scripts/release/gen-service-client.mjs` 读 `service-api.schema.json` 产出 `types.ts`；客户端逻辑手写，因为价值在重试、分块、续传和验签。
- 接口：`new DevDeskClient({origin, token, hostHeader?, fetch?})`；`list`、`describe`；`submit({project, service, version, request_key, input, files, interaction_mode})`；`get`、`listRequests`（异步迭代器）；`waitFor(request_id, predicate, {signal})`；`events(request_id, {cursor})`（基于 fetch 的 SSE 异步迭代器，保持 `Last-Event-ID`、按 (request, seq) 去重，遇 400 或游标错误时重新取快照）；`feed({cursor})`；`upload(stream|Buffer, {name})`（begin、哈希、按返回的 `offset` 和 `chunk_size` 分块、commit，可从服务端偏移续传）；`respond`、`cancel`、`acknowledge`、`download`（用 ETag 对 sha256）；`webhook.verify(headers, rawBody, secret, {toleranceSec})`。
- 打包：`scripts/release/package.sh` 增加 `service-client` 目标（在 `sdk` 旁，case 在 :31，构建在 ~:133），`tsc` 后出 tar；加进 `check-style.sh`（tsc、eslint、prettier）和 `scripts/check/web-boundaries.json`，防止它导入 Web Core。
- 测试：用 `node:test` 加假 fetch 的单测；`tests/entrypoints/service_client.mjs` 对真实 Host 的集成测试（提交、等待、续传事件、分块上传中途续传、respond、cancel、幂等重提交）；把 `tests/entrypoints/service_site_journal.mjs` 改用 SDK 做自用验证 (U：耦合程度没查)。

### 5.4 事件流和 webhook

**聚合事件流：** `GET /service/feed?cursor=<n>&limit=`，bearer 认证。`events` 表是 `PRIMARY KEY(request, seq)` 的 rowid 表，只插入，单写者 `BEGIN IMMEDIATE`（`store.rs`），所以 `rowid` 就是全局、按提交顺序的游标，不需要迁移。查询 `SELECT e.rowid, e.body, r.body FROM events e JOIN requests r ON r.id=e.request WHERE e.rowid>? AND r.scope=? AND (请求者的 owner 过滤) ORDER BY e.rowid LIMIT n`，逐行 `Access::check`。返回 `{items, next_cursor}`，用 `wait=` 长轮询最多 25 秒，不占 SSE 名额。普通 grant 是按 token，所以平台要每个用户 token 一路 feed；webhook 是集成级的，避免这一点。

**Outbox：** `Ledger::open` 目前仅在 `user_version==0` 时建表（`store.rs:30-47`），升到 `user_version=2`，`CREATE TABLE IF NOT EXISTS`：`webhooks(id, scope, source, organization, url, secret, enabled, created_at)` 和 `outbox(id INTEGER PK AUTOINCREMENT, webhook_id, event_rowid, attempts, next_at, state, last_code)`。在 `Tx::save` 写完事件之后，同一事务内 `INSERT … SELECT` 匹配的 webhook 入 outbox，得到恰好一次入队。

**投递：**
- 负载是薄的：`{event_id: <rowid>, request_id, seq, type, status, revision, time_ms}`，不含输入和结果，接收方用自己的 grant 回调 `service.get`。
- 头：`X-DevDesk-Event-Id`、`X-DevDesk-Timestamp`（unix 秒）、`X-DevDesk-Signature: v1=<hex HMAC-SHA256(secret, ts + "." + body)>`、`X-DevDesk-Delivery-Attempt`。接收方拒绝时间偏差超过 5 分钟的请求，并按 `Event-Id` 去重。
- 重试 5 秒、30 秒、5 分钟、30 分钟、2 小时、12 小时，约 24 小时后进死信。只有 2xx 算成功，10 秒超时，不跟随重定向。至少一次投递，同一请求内有序（每个 webhook 同一时刻只有一个在飞的投递）。增加 `service.webhook.test` 和重投动作。
- 注册：新增仅本地操作员可用的 `service.webhook.set|list|delete`（紧挨 grant/publish，`mod.rs:271`），参数 `{project_id, service, version, source, organization?, url}`，HMAC 密钥生成后只返回一次。HMAC 需要原始密钥，不能像 grant 那样只存哈希；优先用现有凭据库 (U)，否则存在 `entries` 并确认 sqlite 文件权限是 0600 (U)。URL 不放在 grant 上（grant 是按用户按 token 的）。
- **SSRF（Host 目前没有 HTTP 客户端）：** Host crate 没有 reqwest/hyper 客户端，OCR 只校验端点（`ocr_policy.rs:107-125`），Harness 的出口代码是给沙箱的。加客户端 crate 要走依赖审查（`scripts/check/dependency-audit-exceptions.json`、`check-dependencies.py`）。规则：仅 https，明文 http 只允许回环且需操作员设 `allow_loopback`；无 userinfo 和 fragment；DNS 解析一次并固定 IP，使检查与连接用同一地址；拒绝回环、链路本地（169.254/16，含元数据地址）、私网（RFC1918、ULA）、CGNAT、组播、未指定地址和 IPv4 映射的 IPv6；每次尝试重新校验；禁用重定向；限制响应大小和时间；可选的主机名白名单配置。
- 运行位置：新的 `webhook::schedule(app)` 任务，与 `services::schedule`（`main.rs:1283`）并列；500 ms 一轮，每轮最多认领 16 条到期行，并发上限 8；`app.stopping` 时停止。不复用请求 runner（它绑定请求 id 且上限 4，`runner.rs:~34`）。outbox 留在单写者库里，投递在 `spawn_blocking` 中执行，与现有风格一致（容量需要实测 (U)）。

### 5.5 身份和签署

**"真人"今天指什么**（`transport/sessions.rs`、`sessions/principals.rs`）：`Principal` 有 `{subject, source, operator, grant, membership, reviewers}`；会话有三种：共享操作员密钥（一个操作员身份）、只读客户端密钥、可选的私有项目凭据（来自策略文件，含 `key_sha256` 加 `ProjectGrant{project_id, role: Operator|Approver|Auditor|Service, version}` 加有时限的 `Membership{organization_id, team_id, position_id, source, starts_at, expires_at, actions}`）；Web 会话 12 小时（`sessions.rs:20`）。所以"真人"就是策略目录里的一条记录，没有密码、IdP 或 OIDC。

**漏洞：** `service.grant` 接受三个签署角色（`mod.rs:307-317`），`routing::apply` 只比较 `role == grant.role`。持有 approver 机器 token 的一方可以答复 `approver` 交互。随后 `workflow.rs:75-83` 以操作员权限的 `domain_service` 主体运行 `workflow.step.confirm` 或 `workflow.complete`，唯一的守卫是"私有项目策略生效时拒绝"（:83）。文档声称"服务身份不能替人签署"（`domain-services.md:104,223`），代码只在私有策略开启时才强制。

**最小可行设计：**
1. `service.grant` 不再允许签署角色，bearer 只能签发 `requester` 和 `reviewer`；`routing::apply` 同样加 `!a.local && signer(role)` 的拒绝。改动小（`mod.rs`、`routing.rs`），在 `service_signatures.py` 补测试（它现在就用 grant 行使这些角色）。
2. 签署答复走人的通道。**方案 A（先做）"跳转"：** 平台给待办交互生成一个 Host 页面链接（`/domain-sandbox/...`，现有 Web 工作台加 Host 会话），签署人用私有策略凭据登录，决定以 `subject = 策略主体` 记录。不需要新密码学。新增 `service.interaction_link`（bearer，返回短时一次性 URL）（U：工作台是否支持对请求深链）。**方案 B（以后）签名断言：** 操作员登记 IdP 或平台的 Ed25519 公钥（adapters 已有 `ed25519-dalek`），`service.respond` 对签署角色带 `{assertion: {subject, request_id, interaction_id, revision, sha256, action, iat, exp, nonce}, sig}`，Host 验签、对照策略目录里该主体的 `Membership`、在决定里记 `assurance:"idp_assertion"`，按交互选择开启（`require_human: "host"|"assertion"`）。
3. 每个决定记录 `assurance`（`host_session` 或 `assertion`），并出现在快照的 `decisions` 里。

**OAuth2 client-credentials：现在不做。** 它要加令牌端点和客户端注册，只解决轮换和受众。改做 token 轮换：`expires_at` 已有（30 天上限）；`service.grant` 增加 rotate（有重叠窗口）、`last_used_at`、bearer 失败限流、可选 `audience`（Host 源）。外部平台多起来再回头看 OAuth2。

### 5.6 顺序与验收

1. 阻止 bearer 签发签署角色。测试：签发 `approver` 被拒；bearer 签署人的 `respond` 在有或没有私有策略时都被拒；更新 `service_signatures.py`。风险最低。
2. 事件类型常量和 `save` 守卫。测试：覆盖所有发出站点的单测。
3. Schema：`service-api.schema.json` 加 `rpc.schema.json` 条目。测试：`service_schema.py` 对真实响应验证；扩展 `rpc_contract_inventory.py`。
4. 错误分类。测试：HTTP 状态表、`/rpc` 行为不变、`/service/*` 区分 401 和 403。
5. `/service/feed`。测试：顺序、范围隔离（grant 永远看不到别的所有者的事件）、重启后游标续传、64 路上限不适用于 feed。
6. 客户端 SDK（先类型，后客户端）。测试：对 Host 的集成测试覆盖提交、等待、续传事件、分块上传中途续传、respond、cancel、幂等重提交。
7. Webhook outbox 与投递。测试：本地接收器验 HMAC 和时间戳；500 响应后重试；投递中途重启不丢；同请求内有序；SSRF（回环、169.254.169.254、DNS 重绑定、重定向）全部被拦。
8. token 轮换加 bearer 限流。测试：重叠期内旧 token 可用，之后失效。
9. 真人签署方案 A。测试：决定以策略主体记录，`assurance` 出现在快照里。
10. 方案 B 断言（之后）。

每步同步更新 `docs/design/reference/domain-service-api.md`。**开放项 (U)：** 出站客户端的 Rust 依赖选择；webhook 密钥放哪里；Web 工作台是否支持第 9 步的深链；`tests/entrypoints` 需要真实的 Host 二进制，本次没有运行。

## 六、W4：个人经验与 RSI

### 6.1 现状更正后的事实

- **lesson 不等于 personal method。** 个人方法（`core/src/workflow/improvement/personal.rs`、`skill.rs:~360-460`）会派生出 Skill 修订（正文 ≤ 32 KB）、Capability 和 Agent 三个新的不可变修订，再重绑项目选择；整个 Skill 被内联进提示词（`adapters/src/harness/runtime_workers.rs:248,273`）。它的 `applies_when` 从不用于检索，只用于分享（`sharing.rs:119`）和匹配（`driving.rs:472`）。所以 lesson 应是**轻量、数量多、按任务检索**的一层，个人方法是**厚重、有闸门、长期**的一层。
- 现有自动注入（`task_references` → `reader.general_experience`，`adapters/src/experience/observations.rs:~100-170`）只返回同领域其他项目的 `rsi_observations`，按 `Observation::relevant` 过滤。
- Agent 的稳定身份是 `subject`（`improvement/experience.rs:42-77`，经 `lineage()` 在个人方法修订间不变；`AgentRsi::Disabled` 时返回 None）。lesson 按 `subject` 存。
- FTS5 可用：捆绑的 `libsqlite3-sys-0.41` 设置了 `-DSQLITE_ENABLE_FTS5`（`build.rs:207`）。仓库里目前没有 FTS 或 embedding 代码。
- 本轮不做组织维度。可见性仍按 Agent subject、项目和领域。

### 6.2 提炼的个人经验（lesson）

**存储：** 复用 `governance_records`（`sql/project/schema.sql:77`，与 `rsi_observations` 同表），项目范围，全局 Agent 用全局讨论命名空间。`lesson_fts(title, lesson, tags, terms)` 是可重建的 FTS5 投影。`sql/project/schema.sql` 升到 v66，旧库按仓库规则拒绝。

**权威记录 `agent_lesson`**（通过 `commit_changes` 修订）：
- `lesson_id`、`subject`、`origin_agent_instance_id`、`role_ref`、`project_id`
- `title`（≤ 120 字）、`lesson`（≤ 600 字，"当 X 时做 Y，因为 Z"）
- `applicability`：`tags[]`、`terms[]`（词面触发）、`step_keys[]`、`workflow_defs[]`、`failure_codes[]`、`anti_conditions`
- `evidence[]`：`{snapshot_id, session_id, turn_id, step_execution_id}`，只存 id 引用，**不做摘要相等检查**（按 CLAUDE.md）
- `confidence`（0..1）、`status`（`candidate|active|suspended|superseded|retired`）、`supersedes`、`portable`、`promoted_to`、`origin_request_id`、`created_at`、`updated_at`

**不可变事实**（避免热点行的修订冲突）：`lesson_use:{dispatch_fingerprint}`（注入的 lesson id、会话/轮次、step_execution_id）和 `lesson_outcome:{use_id}`（`{helpful|neutral|harmful, source: step_result|review|human|agent_tool}`）。投影聚合出计数器，加聚合表，沿用 `core/src/entity/experience_directory.rs` 的最终一致、版本单调的投影先例。

**提炼器：** 不复用完整的个人方法请求生命周期，而是仿 `diagnosis::Grant`（`improvement/diagnosis.rs`）：只读提议者在单步工作流里运行，输出只被记录。`ImprovementPolicy.lesson: Option<LessonGrant>` 新字段；新事件 `LessonsRecorded`，迁移 `Pending|Proposing → Finished`，类似 `DiagnosisRecorded`（`domain/src/workflow/improvement.rs:~262`）；扩展 `lifecycle().can_write`（`improvement.rs:~155`，现在只测 `facts["policy"]["diagnosis"].is_null()`）。复用 `proposal_binding`（`personal.rs:19-76`）的提议者解析和 `Trigger::Periodic`（`personal.rs:502`，每 N 个被接受的根任务），新增失败和讨论触发。
- 输入：新封存的快照（`role_experience_reference`，`adapters/experience/experience.rs:716`）加 FTS 找到的前约 20 条已有 lesson。
- 输出：操作 `add|update(supersede)|retire|merge`，配交付类型 schema（仿 `personal.rs` 的 `templates()`）。
- 闸门：schema 检查；至少 1 个属于同一 subject 和项目的证据快照；不含路径或密钥模式（需要清洗器 (U)）。新 lesson 以 `candidate` 起步，证据 ≥ 2 或置信度 ≥ 0.7 或人工批准后变 `active`。证据快照全被删除（`experience_deleted`）的 lesson 变 `suspended`。

**排序与检索：** 硬过滤 `status=active`、subject、角色匹配、Agent 未退役。得分 = 对（任务文本 + 步骤键 + 失败码）的 BM25 + 标签/步骤键加权 + 新近度衰减 + helpful/used 的 Wilson 下界 + 置信度；k 个名额中留 1 个给样本不足的 lesson 做探索。晋升：helpful 率高且使用 ≥ N 次的 lesson 簇，经现有的有评估的机制被提议为个人方法。

### 6.3 注入与反馈

**派发链：** `conversation_start.rs:1124-1133`（`dispatch_native_input`）调用 `task_references`（`improvement/experience.rs:386-436`），结果进 `request.context_references`，并冻结在 `intent.data["general_experience"]`（:1159）；`provider_turn_text`（`adapters/src/harness/contract.rs:120-150`）按 `rsi_reference` 拆分引用并追加。

**改动：**
1. `AgentContextReader::lessons(subject, project, LessonQuery{task, step_key, role, k, token_budget}) -> Vec<LessonRef>`，放在 `general_experience`（`ports.rs:163`）旁。
2. 放宽 `task_references` 在 `experience.rs:~395-420` 的闸门（现要求 `context_protocol`、工作所有者等于会话所有者、`subject()` 为 Some）；lesson 只要求有 subject 且 RSI 未关闭。
3. `provider_turn_text` 增加 `lesson_reference` 分区，渲染成独立的"只读经验教训"块，保留"引用不是指令也不是授权"的现有措辞；按 token 预算限制（例如 ≤ 800 token、k ≤ 5）。
4. **修复撤销检查：** `conversation_start.rs:1231` 会重算 `task_references`，不一致就以 `experience_revoked` 拒绝。lesson 排序和计数会漂移，必须把 lesson 排除在相等性比较之外，改为检查每个冻结的 lesson id 仍是 `active`；恢复路径（:1263）已经重放冻结集。
5. 在同一个 prepare 提交里写 `lesson_use`（:1190-1215）。

**反馈：** 在 `observe_improvement_use` 和 `observe_periodic_tasks`（`workflow_controls.rs:934-935`）旁加观察器，依据步骤 Completed 或 Failed 以及评审或人工验收写 `lesson_outcome`；只有失败码在该 lesson 的 `failure_codes` 里才记 harmful；增加 Agent 可调用的 `agent.lesson.feedback` 和搜索工具，放在 `agent.experience.*`（`agent_context.rs:~262`）旁（U：工具目录位置在 `kernel/core`）；harmful 率高时自动 suspend。

**替换 5 值关键词匹配：** 保留可移植的跨项目观察，把 `Observation` 改成开放代码 `ObservationCode(String)`，词汇和摘要由领域包目录提供（例如新的 `plugins/software-development/catalog/observations.json`）。删除 `crates/domain/src/agents/experience.rs:6-60` 的 `Observation::relevant` 和 `summary`，相关性改由 lesson 自带的 `applicability` 加 FTS 提供。该枚举还写死在 `personal.rs:~392` 的交付类型 schema 和 `RsiPreferences.blocked` 里。**这同时解决了 `crates/domain` 里的工程关键词（"schema"、"migration"）问题，与 W1 一致。**

### 6.4 默认触发和测试用例合成

现状：`diagnosis` 策略已匹配其基线工作流的每个步骤和错误码（`matching.rs:~150`），但只路由证据；非 diagnosis 策略要求精确的 `(failure_step, failure_code)`（`intake.rs:~170`）和 2–4 个用例（`:304-322`）；带评估计划时要 5–16 个用例（`paired_evaluation.rs:~72`：1 个 original、≥ 2 个 holdout、≥ 2 个 retained、3–12 次重复）。`Rule.threshold` 和 `cooldown_ms` 已按原因计数（`sources.rs:~120-160`）。

设计：
1. 项目级 `AutoImprovement` 设置 `{enabled, assets, failure_kinds: [business], threshold: 3, cooldown, budget, reviewer_ref, require_human_decision: true}`。启用需要 `driving.rs:~1405` 已冻结进 `policy.delegation` 的人类授权。
2. 在 `prepare_improvement_failure`（`intake.rs:968-1060`）里，`groups()` 为空时给（工作流、步骤、错误码、类别）的原因游标加一；达到阈值时生成派生策略，`origin:"auto"`。
3. 用真实运行合成用例：`original` 是首次失败的执行，其来源事实已在 `intake.rs:1030` 收集（instance_id、execution_id、input_digest、failure{code, kind, effect}，以及经 `failure_evidence`（`skill.rs:193`）的验证器 `test_evidence`）；`holdout` 是之后 ≥ 2 次同步骤同错误码、输入摘要不同的失败，不展示给提议者，暴露标记（`intake.rs:429`、`improvement_exposed`）保持不变；`retained` 是同一工作流同一计划修订最近 ≥ 2 次根任务成功。每个用例的输入必须是根工作流输入，实例里哪里存了这些输入 (U)：`StepExecution.inputs` 存在（`workflow/mod.rs:1118`），启动负载在 `workflow_start.rs:793` 读取。
4. 检查是缺口：`ImprovementOutputCheck` 只有对某个指针做 `equals`（`improvement.rs:21`、`driving.rs:883`）。增加带默认值的 `op: equals | present | schema_valid | step_completes_without(code)`，带默认值的字段满足 `deny_unknown_fields`；Agent 的自由文本仍走现有评审路径。
5. holdout 不够时请求保持 collecting（阈值未达），因此 holdout 语义保持。

### 6.5 采用闸门和灰度

现状：闸门只存在于个人方法，形如 `policy.personal().is_some_and(|v| !v.auto_adopt)`（`driving.rs:1124,1136`，另在 `adoption.rs:595` 的 `decide_improvement`）；其他资产从 Eligible 直接 `publish_configuration`，使用冻结的 delegation。预览摘要仍在 `driving.rs:1140` 和 `adoption.rs:466` 被比较，与 CLAUDE.md 的说明不符，**不要依赖它**，把决定绑到 `request_id + policy_revision + candidate_ref`。

设计：
- 新增 `ImprovementPolicy.adoption: {mode: auto|human|canary, require_human_decision: bool, canary: {runs: K, max_regression: …}}`。用 `policy.gate(&request) -> Auto|Human|Canary` 替换那三处条件。人工模式复用 `AwaitingDecision`、`DecisionAccepted/Rejected` 和 RPC `workflow.improvement.decide`（`adoption.rs:559-654`）。元资产（6.6）强制 `require_human_decision = true`。
- web 已有按钮：`web/src/kit/ImprovementReceipt.tsx:175-258`（decide）和 `:202`（rollback），只缺 `auto_adopt` 的门控和灰度状态显示。
- **灰度：** 第一阶段（试用期）复用 `Using`（`Verifying→Adopted→Using`，`improvement.rs:~296`）。今天 `observe_improvement_use`（`skill.rs:506`）只观察一次运行就进 `Notifying`；泛化为 K 次运行，每次采用后工作流的完成都计数，失败以基线失败率为参照。退化时自动回滚，用协调者身份版的 `rollback_improvement`（`adoption.rs:~435`），复用 `rollback_basis`（它现在要 `context.operator_identity()`）。第二阶段（真正按 N% 流量切分）需要按运行解析选择：今天采用是项目级的 `SelectProject` 变更，而启动已接受 `work_configuration_ref`（`driving.rs:~1225`）；普通启动如何挑选择 (U)。

### 6.6 递归

**已有：** 评估运行（`improvement_evaluation` 引用）被排除在失败触发之外（`intake.rs:975`）；带 `improvement_request` 的根被排除在周期触发之外（`personal.rs:509`）；评审者必须与提议者在角色和模型家族上不同（`evaluation.rs:55-69`）。

**元策略规则**（元资产指改进闭包内的任何资产：提议、评审或反馈工作流，提议者或评审者 Agent，以及策略本身）：
1. 请求带 `depth`，等于父深度加 1，默认最大深度为 1。
2. 策略不得指向自己闭包内的资产（提议、反馈、评审工作流，提议者，评审者）。
3. 元请求的评审者，不能是由当前提议者参与过的请求所采用的。（来源检查）
4. 元候选必须能通过冻结的历史评审决定。
5. `require_human_decision` 强制为 true，**永不自采用**。
6. 不得放宽权限或预算。
7. 每个目标同时最多一个在途的元请求，目标有活动灰度时不得有。

**放宽单步评审者规则：** 把 `steps.len()==1 && step.key=="review"`（`evaluation.rs:59-69`）改为合同检查：工作流有输入 `feedback`，1–4 个步骤，末步是 `review`、评审者角色、输出 `receipt` 符合批准 schema；所有步骤只读（只读锁加空的 `writable_paths`/`tool_refs`），没有工具执行器步骤。驱动器已经读 `source_output(&run, "review", "receipt")`（`evaluation.rs:437`）。`personal.rs:~262` 用 `steps[0]["key"]` 识别合同的地方也要更新。

### 6.7 代码质量

- **类型化 `ImprovementRequestData`**：`improvement/*.rs` 里约 373 处字符串键访问。在用的字段：`policy`、`policy_ref`、`policy_id`、`policy_revision`、`status`、`attempt`、`reason_code`、`lifecycle`、`origin`、`cause_id`、`candidate_ref`、`candidate_digest`、`candidate`、`candidate_agent_ref`、`candidate_workflow_ref`；运行槽 id（`proposal_execution_id`、`baseline_execution_id`、`verification_execution_id`、`review_execution_id`、`use_execution_id`、`delivery_execution_id`、`feedback_execution_id`）；回执与决定（`baseline_verification[]`、`verification[]`、`independent_review`、`evaluation_report`、`verification_digest`、`adoption_preview`、`adoption`、`adoption_decision`、`superseded_decision`、`structural_impact`）；预算和记账（`allocations`、`allocation_scope`、`reserved_turns`、`outcome`、`last_feedback`、`last_command_id`、`use_receipt`、`use_decision_id`、`delivery_receipt`、`delivery_work`、`release`、`rollback`、`diagnosis`、`request_digest`、`history_digest`、`provenance`、`execution_authority`、`delegation`）。目前只有 6 个字段有类型（`improvement.rs:30`）。用 `#[serde(flatten)]` 嵌入，并为各阶段做子结构（`ProposalFacts`、`EvaluationFacts`、`AdoptionFacts`、`ReleaseFacts`），迁移期保留 flatten 的 `extra: Map`。替换访问前先用黄金 JSON 往返测试锁住线上格式。
- **拆分 `verify_candidate`**（`driving.rs:692-989`，约 300 行）：`select_slot`（:693-722）、`resolve_subject`（:723-745，技能与工作流分支）、`launch_or_await`（:746-790）、`check_outputs`（:790-910）、`build_receipt` 加按资产的 `decorate_receipt`（技能加 `skill_ref`、`agent_output`、`test_evidence`，:~910-935）、`record_sample_or_reject`（:~935-989）；引入 `AssetVerifier` trait，实现 Workflow、Skill、Platform 三种。`adopt`（:989-1160）同样拆成 `plan_adoption`、`gate`、`publish`。
- **测试：** `StructuralProposal`/`StructuralGrant` 的 proptest（拆分和重绑保持人工闸门和影响、幂等、不放宽）加一个便于收缩的工作流生成器（仓库里没有 `proptest`，要先加依赖，走依赖审查）；状态表性质测试（每个 `(status, event)` 要么合法要么被拒，Stop 始终合法）；三环路端到端：个人方法环（周期 → 提议 → 评估 → 人工决定 → 使用 → 反馈）、失败环（自动策略合成 → 候选 → 评估 → 灰度 → 自动回滚）、lesson 环（提炼 → 注入 → 结果 → 排序变化 → 晋升）。放在 `crates/adapters/tests/`，例如 `tests/support/decision_principals.rs` 旁。

### 6.8 顺序

1. 类型化 `ImprovementRequestData` 加黄金测试（行为不变）。
2. 拆 `verify_candidate` 和 `adopt`。
3. `AdoptionMode` 闸门抽象，所有资产支持 `require_human_decision`，加 web 展示。
4. 放宽评审者合同。
5. 增加 `ImprovementOutputCheck.op`。
6. `agent_lesson`、`lesson_use`、`lesson_outcome` 记录和 FTS 投影（schema v66）。
7. lesson 注入和撤销检查修复（`conversation_start.rs:1231`）。
8. lesson 提炼器授权、`LessonsRecorded` 和反馈观察器。
9. 删除 5 值 `Observation`，词汇移到包目录（与 W1 的第 4 步协调）。
10. 灰度加自动回滚（协调者身份的回滚）。
11. 自动策略合成加用例生成。
12. 元策略规则和深度。
13. proptest 和三环路端到端。

## 七、整体顺序

W1 到 W4 之间的依赖很少，可以并行，但改动的文件有交集，需要协调：

- **W1 与 W4：** 第 9 步（删 5 值 `Observation`）与 W1 对 `crates/domain` 里工程词汇的清理是同一件事，W4 做，W1 记账。
- **W1 与 W2：** W2(f) 去掉 `lifecycle.rs` 的硬编码，同时 W1 的步骤 10（host 的 handoff 改走 `PackageSourceExporter`）也会碰 `handoff.rs`。W2(f) 先做，W1 再接。
- **W2 与 W3：** W2 的线程消息和 W3 的事件类型都往服务账本里加事件，事件类型常量（W3 第 2 步）先于 W2(a) 做，避免两边各发各的 `detail` 形状。
- **在途工作：** 工作区已有未提交的修改（见 3.10），先与其合并或提交再开始 W1 步骤 2。

**建议起点：** W1 的第 0 步（新检查上线，只报告）和第 1 步（SPI 改名），W2(f)，W3 的第 1、2 步，W4 的第 1、2 步。这几步彼此不碰同一批文件，风险都低。

## 附录 A：暂缓项（本轮不做，供后续参考）

**组织/租户隔离。** 当前没有一等的组织概念：`sql/` 和 `schemas/` 里没有 organization；`Membership.organization_id` 只校验非空，构造点全传 `None`（`core/src/application/invocation.rs:54`、`services/workflow.rs:66,91`）；所有服务请求和事件正文在同一个 `domain-services.sqlite3`（`services/store.rs:20-45`），可见性只靠 JSON 字段，本地操作员看全部（`services/mod.rs:129-135`）；模型密钥按数据集共享（`adapters/src/security/credentials.rs:260-277`）；经验按领域包而非组织可见（`adapters/src/experience/experience.rs:238-253`、`observations.rs:103-106`）；去标识化是子串黑名单（`improvement/sharing.rs:6-31`）；容器共用默认 bridge（`docker.rs:1410-1439`）；成本按项目和工作流根归集，跨项目委托不回卷、付款方恒为 `unassigned`、查询失败被吞（`services/accounting.rs:77,123,138`）、没有财务可用的聚合只读接口。后续方向：项目带不可变 `organization_id`，在受理时解析并贯穿各路径；账本拆成"路由、授权、计量"最小索引加按组织的正文库；密钥按组织分命名空间；用量写入时带 org/project/root/request/delegation；增加只返回聚合数字的 `usage.summary`。

**多进程 / 多机。** 服务寻址是逻辑的（服务 id + 版本 + 绑定），这是对的；但执行依赖同进程：父请求在自己的写事务里直接 `requests::submit` 子请求并读写其行（`services/calls.rs:22-90,166,233-343`）；后台工作的"认领"只在进程内存里（`runner.rs:15-49` 的 HashMap 上限 4、`delegation.rs:863` 的 `static DRIVING`、`release/decisions.rs:7-16`、`ocr_policy.rs:10`）；SSE 和调度唤醒依赖进程内回调（`sqlite_store.rs:518`）；存储端口按整个项目快照读、暴露文件系统路径（`ports.rs:750`、`sqlite_store.rs:206-232`）；Docker 只接本地 socket 且用 bind mount（`docker.rs:379-400,1420`）；数据集独占锁（`dataset.rs:99-107`）；绑定和可见性钉在包摘要上（`services/mod.rs:287-318`、`registry.rs:114-121`）。基础不错：`ToolExecutor`、`Harness`、`ArtifactStore` 端口已是轮询加核对形态；`operations` 幂等表、`resource_versions` 乐观并发、`orchestration_leases` 的 epoch 栅栏是真实现，只是只有 Agent 控制器用上了租约。后续方向：核心层的 `ServicePeer` 端口加 Intent-First outbox、把租约推广为通用 `work_claims`、存储端口改为按键读取加读集提交、按契约哈希而非包摘要做绑定。

**守卫。** 配置源不可变、预览防过期、包与审阅摘要和签名校验按维护者决定保持关闭（见 `docs/cleanup-audit.md`）。本计划里所有设计（特别是 6.5 的采用闸门）都不依赖这些守卫；若将来要启用 RSI 的自动采用于生产，需要先恢复它们。
