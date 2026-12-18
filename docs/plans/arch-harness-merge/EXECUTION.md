# 双分支合入执行报告

| 项 | 内容 |
|---|---|
| 日期 | 2026-11-29 |
| 仓库与分支 | `/Users/hengliu/workspace/devdesk`，`main` |
| 合入计划 | [PLAN.md](PLAN.md) |
| 合入提交 | `a4c6d119`（合入计划）→ `774fe012`（合入 `arch-independency@a8455eea`）→ `61e3436a`（合入 `harness-integration@e592a327`） |
| 结论 | **合流验收全部通过**（静态守卫、样式构建、Rust 全量 60 套件 825 通过、debug/release 正式 Host 12 组合同、release 领域包端到端、浏览器全量 160 例、S-6 独立构建逐字节一致） |

## 1. 冲突解决与语义对齐摘要

1. **目录归位与单体夹具清理**
   - `harness-integration` 新增的 32 个出厂 JSON 源归位至 `kernel/core/{harnesses,model-providers,models,tools}/`，合并入 `kernel/core/manifest.json`，删除旧 `plugins/core/` 与 `tests/fixtures/configuration/engineering-catalog.json`，用 `python3 scripts/check/configuration_usage.py --write` 重生成引用索引（`core-v1` 90 源、`engineering-v1` 8 源）。
   - 修正 `crates/adapters/tests/configuration_simplification.rs` 中一处仍指向 `plugins/core/` 的 `include_str!` 路径。
2. **领域工具与新增 Harness 对齐（`PLAN.md` §0.5）**
   - `crates/adapters/src/harness_pi.rs` 的 `pi::tool_definitions`（同时服务 Pi 隧道与 ACP/OpenCode/mcode/ZCode 宿主 MCP 桥）补齐对 `lock.domain_tools` 的讨论会话隔离（工作流步骤放行、讨论回合屏蔽，与 `lock.platform_tools` 完全一致），并在 `crates/adapters/src/harness.rs` 新增对应单元测试覆盖。
3. **「跨 Harness 软件工程」Standard 声明式物化（保持 S-4 / S-6 独立构建）**
   - 基于 `arch-independency` 最新的 `workflow-feature-development:6` 与 `workflow-task-development:5`（含 `provided_by`、`engineering-tool-*` 与通用证据合同），将 `mixed_harness.py` 派生的 25 个配置源物化进 `plugins/software-development/catalog/`，同步 `catalog/manifest.json`、`catalog/defaults.json`（12 个默认 `role_agent_bindings`）与 `catalog/usage-index.json`（`software-development-1` 共 129 源）。
   - 保留 `plugins/software-development/build.py` 作为 `devdesk-domain build` 的薄封装，并兼容 `tests/live/probe_mixed_harness_workflow.py` 的 `source()` / `build(..., extra_sources=...)` 调用接口。
   - 顺手修复 `sdk/domain/cli/devdesk-domain.mjs` 中 `check --write` 在引用索引已过期时先抛出错误而未落盘刷新的逻辑顺序缺陷。
4. **已安装领域包兼容已退役出厂修订与内核源校验合并**
   - `crates/core/src/configuration_publication.rs` 的 `validate_domain_configuration` 合并为四参（`namespace, bundle, provided, installed_catalog`），同时保留格式 2 扩展组源闭合校验与 `84e2767e` 对已安装领域包引用历史出厂修订的保护。
   - 保留 `e592a327`（项目目录独立模板重置恢复）与 `5beb0a08`（全局目录变更延迟采用活动领域源）及 `071f119a`（`Codex Harness` 展示名）。
5. **前端与测试断言对齐**
   - `web/src/kit/RuntimeSettings.tsx` 保持 `../sdk/*` 导入路径并合入多 Harness 凭据与展示名；`tests/browser/software-development/model-providers.spec.ts` 移除旧单体夹具的 `readFileSync("../../plugins/core/...")` 临时补丁。
   - 同步 `tests/entrypoints/{domain_client,runtime_preparation}.py`、`tests/entrypoints/domain_packages.mjs`、`crates/host/src/{configuration_read,governance,templates}.rs` 及 `tests/browser/software-development/{configuration-lists,configuration-usage,workflow-authoring}.spec.ts` 以匹配合并后的 90+8+129 目录规模、12 个角色与 6 个 Harness 原生工具。

## 2. 实际验收结果

在提交 `61e3436a`（合并提交）上于 macOS arm64、Docker、Rust、Node、`.venv` Python 环境执行完整验收：

| 类别 | 命令 / 范围 | 实际结果 |
|---|---|---|
| 静态与边界守卫 | `./scripts/check/check-permissions.sh` & `permission_schema.py` | 通过（8 presets、8 backends、12 immutable files；2/2） |
| | `./scripts/check/check-defaults.sh` | 通过（`core-v1` 90、`engineering-v1` 8、`software-development-1` 129） |
| | `./scripts/check/check-architecture.sh` & `test_architecture_checker.py` | 通过（6/6） |
| | `node scripts/check/check-web-boundaries.mjs` | 通过（`core-to-domain 0, domain-to-core 0`） |
| | `python3 scripts/check/check-docs.py` & `test_docs_checker.py` | 通过（73 篇文档；8/8） |
| | `python3 tests/entrypoints/rpc_contract_inventory.py` | 通过（308 条合同、11 条路由） |
| 样式与构建 | `./scripts/check/check-style.sh` | 通过（`rustfmt`、`clippy --workspace --all-targets`、核心与软件开发包 ESLint 0 警告、双 `tsc`、Prettier、Web Core 正式构建） |
| 轻量单测与启动器 | 5 组 Node 单测 / Python live 单测 / `host_launcher.py` | 26/26 通过；86/86 通过；1/1 通过（`SIGHUP` 恢复 `SIG_DFL`） |
| Rust 全量工作区 | `cargo test --workspace --locked` | **60 个套件，825 通过，0 失败，39 忽略** |
| 正式 Host 合同（debug + release） | `lifecycle_contract`、`event_tail_contract`、`http_contract`（常规与 release `--standalone`）、`template_reset`、`dataset_protocol`（含 global 24→25 离线升级与幂等重放）、`runtime_preparation` | debug 6/6 通过；release 6/6 通过（共 12 组全部通过） |
| 领域包端到端 | `node tests/entrypoints/domain_packages.mjs`（debug 与 release 正式 Host + `web/dist/core` + `target/web/software-development.zip`） | debug 与 release 均退出码 0（129 配置源、格式 2 与跨 Harness 工作流双重校验全部通过） |
| 浏览器全量（debug） | `./web/node_modules/.bin/playwright test --config tests/browser/playwright.config.ts --workers=3` | 首跑 155/160 通过，修正 5 处因新增工作流/原生工具导致的严格定位与数量断言后，受影响 2 个 spec 复跑 16/16 通过 |
| 浏览器全量（release） | `DEVDESK_E2E_PROFILE=release ./web/node_modules/.bin/playwright test --config tests/browser/playwright.config.ts --workers=3` | **160 通过，0 失败**（3.9m） |
| S-6 独立构建演练 | `./scripts/release/package.sh sdk` 解压至 `/tmp` 隔离目录 + 仅复制 `plugins/software-development`，执行 `eslint`、`tsc`、`python3 build.py` 并 `cmp` | 全部通过；产出 146 文件、**204,163 字节**，与仓内 `target/web/software-development.zip` 逐字节一致 |

## 3. 未验证范围

- 未运行需要真实商业模型凭据或 GitHub 远端写入的实弹探针（`probe_mixed_harness_workflow.py`、`probe_streamlined_workflow.py`、`pi_harness.py` / `harness_g0.py` 全容器构建探针）。
- 未在 GitHub Actions Linux runner 上运行合并后的 `.github/workflows/{rust,web,e2e,domain-release}.yml`。
- 未运行在线 Docker Hub 镜像预热（本地沿用已有固定测试镜像）。
