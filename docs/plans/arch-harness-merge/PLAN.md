# `arch-independency` 与 `harness-integration` 合入 `main` 计划

| 项 | 内容 |
|---|---|
| 日期 | 2026-11-29 |
| 状态 | **已完成**（已于 `/Users/hengliu/workspace/devdesk` 的 `main` 分支完成双分支合入并通过全部合流门禁，详见[执行报告](EXECUTION.md)） |
| 共同基线 | `main@444ebea8`（`refine README.md`） |
| 待合入分支 1 | `arch-independency@a8455eea`（领先 `main` 48 次提交；P0–P2 已完成，门禁 0–2 通过） |
| 待合入分支 2 | `harness-integration@e592a327`（领先 `main` 7 次提交；Pi/mcode/OpenCode/ZCode 五 Harness 接入、全局库 v25、跨 Harness 软件工程 Standard 与模板重置恢复已完成） |

## 1. 合入顺序与策略

采用**先合入 `arch-independency`（结构与测试基线）、再合入 `harness-integration`（新增能力与语义整合）**的两步 `--no-ff` 策略：

1. **在 `main` 上先落盘本合入计划**，保证合流口径可追溯。
2. **合入 `arch-independency`**：确立新目录与制品基线（`kernel/core` + `kernel/engineering`、清单格式 2 与 `@devdesk/domain-sdk`、`web/src/{sdk,kit,core}` + `plugins/software-development/web`、正式制品测试体系与单体模式移除），无冲突落地。
3. **合入 `harness-integration`**：将五 Harness 运行时、宿主 MCP 桥、全局库 v24→v25 升级、安装期保留已退役出厂修订、项目目录独立模板重置恢复与「跨 Harness 软件工程」Standard 整合到新架构基线上，逐一解决文本冲突与语义交叠，不回退单体测试模式或旧目录路径。

## 2. 预检冲突清单与解决原则

通过 `git merge-tree --write-tree arch-independency harness-integration` 预检，全部冲突分为三类：

### 2.1 目录迁移冲突（34 处，机械归位）

| 冲突文件 | 处理策略 |
|---|---|
| `plugins/core/{harnesses,model-providers,models,tools}/*.json`（32 个新增出厂源） | 全部归位到 `kernel/core/` 对应子目录 |
| `kernel/core/manifest.json` | 合并 `arch-independency` 的 43 个内核工具与 `harness-integration` 新增的 32 个 Harness / Model Catalog / Model Provider / Model / Native Tool 源 |
| `plugins/core/reference-usage.json`（modify/delete） | 删除旧路径；合并完成后用 `python3 scripts/check/configuration_usage.py --write` 重生成 `kernel/core/reference-usage.json` |
| `tests/fixtures/configuration/engineering-catalog.json`（modify/delete） | 保持删除（P2 T-6 已移除单体工程目录）；核对 `harness-integration` 在该文件中的增量是否均已包含在 `kernel/core/` 中 |

### 2.2 文本内容冲突（12 处）

| 编号 | 文件 | 解决策略 |
|---|---|---|
| C1 | `crates/adapters/examples/export_runtime_recipes.rs` | 保留 `arch-independency`（经公开 `packaged_runtime` 读取且已按 `HARNESS_PROVIDERS` 遍历） |
| C2 | `crates/adapters/src/domain_packages.rs` | 融合两方：`arch-independency` 的格式 2 协商/扩展组/`kernel_sources` + `harness-integration`（`84e2767e`）的 `installed_root` 保留已退役出厂修订校验与单测 |
| C3 | `crates/adapters/src/lib.rs` | 合并模块声明（保留 `harness_acp`、`harness_acp_setup`、`harness_bridge`、`harness_pi`、`global_migration` 与 `arch-independency` 的导出及 `test-fixtures` 配置，不恢复 `fixture-catalog`） |
| C4 | `crates/core/src/configuration_publication.rs` | 融合两方：`validate_domain_configuration` 合并为四参（`namespace, bundle, kernel_sources, installed_catalog`）；保留 `adopt_domain_sources` 的并发重试与 `e592a327` 的模板重置恢复逻辑 |
| C5 | `plugins/software-development/build.py` | 保留 `arch-independency` 的声明式 `devdesk-domain build` 封装（维护 S-4/S-6 独立构建）；将 `mixed_harness.py` 派生的 25 个源物化为 `plugins/software-development/catalog/` 声明式文件，并兼容 `probe_mixed_harness_workflow.py` 的 `extra_sources` / `source` 导入 |
| C6 | `plugins/software-development/README.md` | 合并 0.6.0 格式 2 说明与「跨 Harness 软件工程」可选 Standard 岗位表 |
| C7 | `web/src/kit/RuntimeSettings.tsx` | 合并 `arch-independency` 的 SDK/kit 导入与 `harness-integration` 的多 Harness 设置及 `Codex Harness` 展示名 |
| C8 | `tests/browser/software-development/model-providers.spec.ts` | 采用正式制品夹具与 `harness-integration` 的多 Harness 断言；移除针对旧单体夹具的 `readFileSync("../../plugins/core/...")` 临时补丁（正式 Host 的 `kernel/core/` 已原生包含全部服务商） |
| C9 | `tests/entrypoints/domain_client.py` | 保留 `arch-independency` 的 0.6.0 通用断言，补入 `harness-integration` 对 `workflow-mixed-harness-feature:1` 与 `workflow-mixed-harness-task:1` 派生一致性的校验 |
| C10 | `docs/design/reference/integrations.md` | 合并两方文档更新（54 平台处理器 / 领域工具 + 新 Harness 接入说明） |
| C11 | `docs/design/run-binary.md` | 合并 0.6.0 制品矩阵 + 新 Harness 准备/构建说明 |
| C12 | `docs/plans/README.md` | 合并两方计划索引条目并登记本合入计划 |

## 3. 语义交叠核对清单（即使文本自动合并也必须逐项核对）

对应 `arch-independency/PLAN.md` §0.5 与 `harness-shared-foundation/PLAN.md` §8 的 11 处交叠，重点核查以下 8 项隐式语义交叠：

1. **领域工具（`domain_tools`）接入新 Harness 桥与 Pi 隧道**
   - 核查 `crates/adapters/src/harness.rs`（`dynamic_tools`）、`harness_pi.rs`（`tool_definitions`：讨论会话同样须屏蔽 `lock.domain_tools`，工作流步骤放行并避免与内置工具重名）、`harness_bridge.rs`（`expose_tools` 与按名分派）与 `harness_acp.rs`，确保 `implementation: "domain"` 工具在全部 6 种 Harness 上冻结、注册、权限校验与调用行为一致。
2. **软件开发包声明式物化「跨 Harness 软件工程」Standard（保持 S-4 / S-6 独立构建）**
   - 将 `mixed_harness.py` 派生的 25 个配置源（2 个工作流、1 个 Standard、6 个角色、2 个权限配置、7 个 Capability、7 个 Agent）基于 `arch-independency` 最新的 `workflow-feature-development:6` / `workflow-task-development:5`（含 `provided_by`、`engineering-tool-*` 与新交付证据合同）物化进 `plugins/software-development/catalog/`，同步 `catalog/manifest.json`、`catalog/defaults.json`、`catalog/reference-usage.json`，确保 `devdesk-domain check` 与独立构建演练 100% 通过。
   - 保留 `mixed_harness.py` 的常量导出并让 `tests/live/probe_mixed_harness_workflow.py` 在声明式目录上工作。
3. **全局目录采用 + 独立模板重置恢复（`5beb0a08` × `e592a327` × `84e2767e`）**
   - 核查 `crates/core/src/{configuration_catalog,configuration_publication,templates}.rs` 与 `crates/host/src/{workspace,templates}.rs`，确保：
     - 全局目录变更 RPC 仍按 `global_catalog_mutation` 采用活动领域源；
     - 项目目录从独立模板重置恢复后仍能正确处理活动领域包源；
     - 已安装领域包对已退役出厂修订的引用继续被保护。
4. **`Codex Harness` 展示名统一（`071f119a`）与浏览器用例断言**
   - 检查 `tests/browser/` 与 `crates/` 测试中是否断言旧名称 `"Codex"`，同步为 `"Codex Harness"` 或对应准确标签。
5. **前端边界与 SDK ESLint 合规**
   - `harness-integration` 自动合入到 `plugins/software-development/web/src/{App,RoleConversation}.tsx` 与 `web/src/kit/*.tsx` 的改动必须满足 `check-web-boundaries.mjs`（0/0）和 `@devdesk/domain-sdk/eslint`（0 警告、禁 `fetch`/`EventSource`/`location`/`history`）。
6. **`schemas/rpc.schema.json` 与 `permissions/` 资产**
   - 确认 provider 枚举（新增 pi/mcode/opencode/zcode）与 `DomainToolDefinition` 共存；确认 `permissions/backends/manifest.json` 与 `check-permissions.sh` 一致。
7. **`tests/entrypoints/native_acceptance.py` 与 `tests/support/runtime.rs`**
   - 确认不回退 `fixture-catalog`，同时保留 `harness-integration` 新增的 `pi_harness.py` 与 `harness_g0.py` 入口。
8. **派生制品与夹具刷新**
   - 更新 `kernel/core/reference-usage.json`、`plugins/software-development/catalog/reference-usage.json`、`tests/fixtures/domain-packages/software-development-current.zip`、`web/dist/core`、`target/web/software-development.zip` 与 `devdesk-domain-sdk-0.6.0.tar.gz`。

## 4. 合流验收门禁

合流提交前必须全部通过以下验证，并将实际结果与未验证范围记录到同目录 `EXECUTION.md`：

1. **静态与边界守卫**：`check-architecture.sh`、`check-web-boundaries.mjs`（0/0）、`check-defaults.sh`、`check-permissions.sh`、`check-docs.py`、`rpc_contract_inventory.py`、`check-style.sh`（含双 ESLint / 双 `tsc` / Prettier / Clippy / Web Core 构建）。
2. **Rust 全量工作区测试**：`cargo test --workspace --locked` 全部套件 0 失败（含新增的 `global_migration`、五 Harness、`84e2767e`、`e592a327` 与全部领域包测试）。
3. **Node 与 Python 轻量测试**：5 组 Node 单测、Python live 单测、`host_launcher.py`。
4. **正式制品合同测试**：debug 正式 Host 的 6 组 entrypoint 合同（含 `dataset_protocol.py` v24→v25 校验与 `template_reset.py`）+ release 正式 Host 合同。
5. **领域包端到端与独立构建**：`domain_packages.mjs`（含 `domain_client.py` 对跨 Harness 工作流与格式 2 的双重校验）+ `package.sh sdk` 隔离目录独立构建演练。
6. **浏览器全量测试**：35 个 spec（160 例）在正式 Host + 正式 Web Core + 合并后的 `software-development.zip` 上通过。
7. **文档与未决项同步**：产出 `docs/plans/arch-harness-merge/EXECUTION.md`，并在 `docs/plans/arch-independency/PLAN.md` 中更新 `U9`（记录已于 P2 后完成与 `harness-integration` 合流，再进入 P3）。
