# 执行后架构复审与验收报告（Phase 0 → Phase 5）

- **对应计划**：[PLAN.md](PLAN.md)
- **复审日期**：2026-12-10
- **基线提交**：`da5f787b`（自 `9d621e81` 起累计 5 个阶段提交：`b97f893f` → `70524726` → `59464fde` → `88fa1016` → `da5f787b`）
- **后续残留清理计划**：[领域中立残留清零与规模演进计划](../domain-agnostic-residual-cleanup/PLAN.md)

---

## 一、总体复审结论

1. **架构分层合理性**：**已达成目标。** 系统形成严格的 **L0（纯领域无关核）→ L1（可插拔扩展）→ L2（声明式领域包）** 三层结构，由 `check-architecture.sh` 与 `--no-default-features` 双模式编译门禁强约束。
2. **领域中立度**：**编译期与运行期架构达到 ~99% 领域中立。**
   - `cargo tree -p devdesk-host --no-default-features` 依赖树中 **0 个** `devdesk-engineering*` crate。
   - `crates/domain/src/`（生产代码）与 `web/src/core/` 中 **0 条**工程/GitHub/PR/PRD 残留。
   - `scripts/check/check-architecture.sh` 工程词汇 **0 hits**，深层工程债务棘轮由改造前的 **132 files / 665 hits** 彻底归零为 **0 files / 0 hits**。
   - 经对 L0 生产代码逐行扫描，仍有 **4 处细小的工程字段/投影毛刺**（见第四节），已单列后续清理计划，不阻碍当前零工程依赖构建与第三方接入。
3. **大规模第三方领域包接入能力**：**核心底座已足够稳定、灵活，可正式冻结核心边界并开始批量接入。**
   - 90% 以上行业领域包（电商履约、财务、法务、供应链/WMS、CRM、工单运维、设计协作、内容生产等）可做到 **0 行 Rust 改动**，仅凭独立外部仓库 + `@devdesk/domain-sdk` 完成脚手架初始化、校验、测试、Ed25519 签名、审阅、安装、多域并发运行与零中断热更新。

---

## 二、改造后 Crate 规模与依赖边界实测

### 2.1 代码规模快照（`da5f787b`）

| 层级 | Crate / 目录 | 文件数 | Rust 行数 | 职责与隔离状态 |
|---|---|---:|---:|---|
| L0 纯领域模型 | `crates/domain` | 28 | 9,667 | 纯值对象、不可变配置、DAG 工作流、权限、`IntegrationTemplate`、`AgentRuntimeBinding`、类型化 `ErrorCode`（生产代码 0 工程残留） |
| L0 领域无关内核 | `crates/core` | 127 | 65,447 | 7 个职责子目录 + 6 个正交存储 Trait + 可执行 L1 SPI + 统一 Intent-First 核对引擎 + 实体 8 索引与 OCC `entities.patch` |
| L0 基础设施适配 | `crates/adapters` | 82 | 51,824 | 多领域并发 SQLite 隔离、`global.sqlite3` 零污染、常驻禁网 Docker Worker 池、纯 Rust RFC 8032 Ed25519 验签、内置非 Git `core.workspace/1` |
| L0 宿主装配 | `crates/host` | 20 | 15,500 | 通过可选 Cargo feature `builtin-engineering` 装配工程扩展；纯 L0 构建零工程 crate 依赖 |
| L1 工程扩展 | `crates/engineering` | 17 | 10,542 | 独立软件工程状态机、23 条工程 RPC 契约、`kernel/engineering` 嵌入源 |
| L1 工程适配 | `crates/engineering-adapters` | 10 | 7,654 | Git CLI / GitHub / Docker 测试运行器适配器 |
| L0 前端壳层 | `web/src/core/` | — | — | 多领域并发导航与按域资产/SSE；0 条工程硬编码 |

### 2.2 关键瘦身成果

- **Phase 0**：净减 4,617 行（删除离线迁移层、未接线死模块、旧协议双轨与 11 条 retired RPC）。
- **Phase 1**：`crates/core/src/` 由 143 个平铺文件重构为 12 个主干文件 + 7 个子目录；`EngineeringStore` 上帝 Trait 拆分为 6 个正交端口 Trait；删除冗余微模块与零调用死方法。
- **Phase 2**：~10,000 行工程状态机与全部 Git/PR/Test 模型迁出核心；移除 `UnavailableRepositoryAdapter`、`WorkspaceViewProvider`、`github_projects.rs`、`project.open_github` 与私有 Git rebase 脚本；项目库直切统一干净基线。
- **Phase 3**：删除全局单活动域约束与 `adopt_domain_sources_globally`；消除非活动项目重复解压 2 MiB ZIP BLOB。
- **Phase 5**：通过 `role_runtime_bindings` 解耦 Role 与 Harness/Model，将 `plugins/software-development/catalog/agents/` 从 **161 文件瘦身至 7 文件（-95.7%）**、`capabilities/` 从 **184 文件瘦身至 7 文件（-96.2%）**，共删除 **331 个**笛卡尔积冗余 JSON 文件（总源定义 413 → 82，ZIP 体积 330 KB → 125 KB，单 Phase 净减 20,157 行）。

### 2.3 纯 L0 依赖树校验

```text
devdesk-host v0.6.0 (--no-default-features)
├── devdesk-adapters v0.6.0
│   ├── devdesk-core v0.6.0
│   └── devdesk-domain v0.6.0
├── devdesk-core v0.6.0
└── devdesk-domain v0.6.0
```

---

## 三、全量验收门禁汇总

| 验收维度 | 校验命令 / 用例 | 结果 |
|---|---|---|
| 格式与静态分析 | `cargo fmt --all --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo clippy -p devdesk-host --no-default-features --all-targets --locked -- -D warnings` | ✅ 零告警通过 |
| 架构与债务门禁 | `./scripts/check/check-architecture.sh` | ✅ 工程词汇 **0 hits**，深层工程债务 **0 files / 0 hits** |
| 默认配置与契约 | `./scripts/check/check-defaults.sh`、`rpc_contract_inventory.py`、`check-docs.py` | ✅ `core-v5` 94 源、`software-development-11` 82 源、`ecommerce-outbound-2` 80 源；**281 核心 + 23 工程** RPC；107 文档全绿 |
| Rust 单元与集成 | `devdesk-domain`(31)、`devdesk-core --lib`(58)、`devdesk-engineering`、`devdesk-engineering-adapters --lib`(23)、`devdesk-host --no-default-features`、`devdesk-host`(90)、`domain_packages`(26)、`configuration_resources`(22)、`entities_create`(2)、`extension_spi`(1) | ✅ 全部通过 |
| Phase 4 专项验收 | `crates/adapters/tests/phase4_l2_capabilities.rs` | ✅ Mock ERP/WMS HTTP 超时只读 GET 自动 Reconcile（POST 零重试）+ `operation_evidence` 门禁 + 5,100 SKU SQL 覆盖索引 + OCC 原子 `entities.patch` + `core.workspace/1` 全通 |
| Phase 5 规模与信任 | `crates/adapters/tests/phase5_scale_and_trust.rs`（0.54s）、`tests/entrypoints/phase5_ecosystem_contract.mjs`（2.89s） | ✅ 20 并发领域热升级 + 常驻池复用/LRU 驱逐 + 外部独立目录仅凭 SDK 完成 21 个 Ed25519 签名包全生命周期 + 100 并发 SSE 活跃前端 + 100 并发 RPC 查询全绿 |
| 实机入口与前端 | `http_contract.py`、`lifecycle_contract.py`、`event_tail_contract.py`、`dataset_protocol.py`、`template_reset.py`、Node 边界测试（15/15）、`npm --prefix web run typecheck` | ✅ 全部通过 |

---

## 四、实测发现的 4 处残留毛刺与 3 项客观演进边界

### 4.1 生产代码中的 4 处残留工程痕迹

虽然上述 4 处不影响 `--no-default-features` 零工程依赖编译，也未阻止任意非工程领域运行，但为实现 100% 领域洁癖与未来多 L1 扩展共存，已记录并纳入后续清理计划：

1. **项目配置顶层键名 `test_configuration`**：
   - 位置：`crates/core/src/configuration/standards.rs:227-236`、`crates/core/src/workflow/configured_workflows.rs:417-438`。
   - 现状：实际校验已完全委托给 `EngineExtension::resolve_provided_input / validate_provided_input("verification_configuration", ...)`，但外层 JSON 键名仍保留 `test_configuration`，尚未泛化为多扩展通用的 `extension_configurations` 映射。
2. **平台准备阶段预派生 3 个工程操作键**：
   - 位置：`crates/core/src/platform/platform_preparation.rs:448`。
   - 现状：`operations` 对象仍硬编码预生成 `base` / `candidate` / `pull_request` 三个确定性 ID，语义属于 `engineering.git` 发布流程。
3. **工作流读模型残留 Git/PR 交付摘要 SQL 投影**：
   - 位置：`crates/adapters/src/read_models.rs:457-476`、`crates/core/src/read_models.rs:391-413`。
   - 现状：`delivery_summary` 直接 `json_extract` 提取 `pull_request_url`、`pull_request_number` 并按 `handler='git.delivery.merge'` 关联观测记录。
4. **权限审阅以 `"engineering."` 前缀判定高风险扩展**：
   - 位置：`crates/adapters/src/domain_packages.rs:826-834`。
   - 现状：`permission_review` 硬编码 `ext.starts_with("engineering.")` 打 `privileged_extension` 标签，应改为读取 `ExtensionDescriptor` 自身声明的 `privileged: bool` 元数据。

### 4.2 规模化生态的 3 项客观演进边界（非缺陷，按需演进）

1. **重度本地原语（新 L1 扩展）为编译期 Rust 插件**：绝大多数第三方通过 L2 ZIP 包热安装即可零改动接入；若需新增宿主原生能力（如本地串口、专有二进制编解码、GPU 算子），需编写独立 Rust 扩展 crate 并在 Host 装配层注册（不改 `domain`/`core`/`adapters`），暂不支持 `.so` / WASM Component 动态加载。
2. **单机超百并发领域包的容器内存底噪**：常驻 Docker 池对 20~30 个并发领域表现优异；若未来单机常驻 **100+ 并发领域包**，可直接在 `crates/adapters/src/domain_packages/worker.rs` 已抽象的 `WorkerBackend` 上新增进程内 WASM 后端，不影响上层协议。
3. **跨实体复杂分析查询**：`domain_entity_index` 面向工作流驱动与单类型高吞吐检索（最多 8 个覆盖索引字段），不支持跨实体 SQL JOIN / `GROUP BY`；重度 BI 报表类领域应通过 `integration_template` 对接外部数据库或分析服务。

---

## 五、结论与下一步

当前核心架构已具备作为长期稳定底座的条件，可直接开始批量接入第三方领域包。针对第四节识别出的 4 处残留毛刺与 3 项演进边界，已另立专项计划：[领域中立残留清零与规模演进计划](../domain-agnostic-residual-cleanup/PLAN.md)。
