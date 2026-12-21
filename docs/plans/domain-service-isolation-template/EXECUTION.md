# 执行记录：S0–S3（代码层面）

**状态：2026-12-21 已实现，只做了初步验证。** 没有跑全量测试、`check.sh` 和端到端验收，也没有把包装进运行中的 Host。S4、S5 和服务级回滚不在本期。

## 1. 各项结果

| 项 | 结果 | 说明 |
|---|---|---|
| S0.1 读取 service.json | 完成 | `sdk/domain/lib/layout.mjs` 的 `mergeServices` 把 `services/<短名>/service.json` 合并进清单 `services[]`；ZIP 清单形状不变，Host 不改 |
| S0.2 schema | 完成 | `domain-service.schema.json` 与 `domain-package.schema.json` 的服务项同时增加 `uses`/`owns`/`limits`，契约测试 `the_service_contract_schema_is_the_manifest_service_item` 通过。`domain.json` 的 `template` 由 SDK 校验（`{id, version}`），**没有**加进清单 schema：清单不带它，Host 的 `Manifest` 是 `deny_unknown_fields` |
| S0.3 v2/v3 共存 | 完成 | 内联 `services[]` 照旧可用；同一服务两处都写、目录名与 id 不符、处理器 `entry` 与目录不符都报错 |
| S1.1 按服务链接 | 完成 | `sdk/domain/lib/bundle.mjs`，见 §2.1 |
| S1.2 导入边界 | 完成 | 构建时检查，违规报 `文件:行号` |
| S1.3 代码摘要口径 | 完成 | Host 的 `service_digests` 本来就按入口文件字节求摘要，链接后自然一致。SDK 新增 `lib/service-digests.mjs`（同一算法），两边共用用例表 `sdk/domain/tests/fixtures/service-digests.json`：SDK 测试和 `devdesk-adapters` 的 `service_digests_agree_with_the_sdk_case_table` 都通过 |
| S1.4 共享库影响 | 完成 | 链接结果第三行记录每个模块的源码摘要；`devdesk-domain ci/digests --baseline` 输出 `shared_impact`（库 → 受影响服务），`--changed` 未列出却受影响的服务让 `ci` 失败 |
| S2.1 逻辑进 SDK | 完成 | `devdesk-domain ci`（check → test → build → 摘要/R10）、`digests`；测试夹具 `@devdesk/domain-sdk/testing`（`sdk/domain/testing.mjs`） |
| S2.2 模板 | 完成 | `sdk/domain/templates/package-v3/`，见 §2.2 |
| S2.3 命令 | 完成 | `init`（默认 v3）、`add-service`、`add-shared`、`template upgrade`（整份覆盖 + `diff -u`）、`template refresh-sdk`（维护者用）、`rules [--check/--write]`、`migrate --to v3`；`check` 发现托管文件被改即失败 |
| S2.4 生成器 | 部分 | `compile-model` 的服务模型（`service-model.mjs`）改为生成 v3，并写入模板托管文件；`service-page` 能读 v3 的 service.json。`report-package.mjs` 与领域模型生成的是**工作流步骤 worker**（`model.workers`，如 `<id>.settle`），不是领域服务，没有服务目录可拆，仍是包级 `runtime/worker.mjs`；v3 正好把没有服务契约的处理器留在包级模块，所以未改 |
| S2.5 新仓库首个提交 | 完成 | `crates/engineering-adapters/src/github/repositories.rs`：仍用 `auto_init` 建仓（GitHub 的 Git data API 不接受空仓库），随后写入模板树、创建无父提交并强制把默认分支指过去，模板成为仓库唯一的首个提交；作者和日期固定，重试得到同一个提交；日志记 `seed_commit`。模板由 `include_bytes!` 内嵌，测试核对内嵌清单与 SDK 模板目录逐个文件一致。包 id 暂用仓库名（`domain.json` 不是托管文件，开发者按已签 id 改） |
| S2.6 编写技能 v8 | 完成 | `domain-package-authoring-v8.md`，规则区块由 `devdesk-domain rules --write` 生成，SDK 测试核对它与规则源一致。级联：orchestration:20，developer 能力 3 个、team-manager 能力 2 个、对应 agent 4 个、defaults、manifest、usage-index（`check --write`） |
| S3.1 软件开发包 | 完成 | 8 个服务各自成目录；共享库 `technical-task`（可行性、方案比较、原型、复验）和 `delivery-observer`（三个受托交付）。扩展钩子见 §3 |
| S3.2 领域接入包 | 完成 | `intake`、`business-clarification`、`model-review` 各自成目录；`consultation` 为共享库；`lifecycle` 拆成服务内私有模块 `context/study/inspect/decision/delivery/handler.mjs`；`runtime/worker.mjs` 删除，由 SDK 写占位 |
| S3.3 外部日报包 | 未做 | `pile-driving-report` 不在本仓库。迁移工具用本仓库两个包的 HEAD 版本代为验证（§4） |
| S3.4 前后对比 | 完成 | 12 个服务契约摘要全部相同；代码摘要一次性基线切换（§5） |

## 2. 实现要点

### 2.1 链接器（不用第三方打包器）

计划写的是用 SDK 依赖的 Vite（rollup/esbuild）。实际 SDK 没有任何 npm 依赖，也没有锁文件：`vite.mjs` 只是给包的 UI 用的配置函数，Vite 装在包自己的 `node_modules`；SDK 说明里写明构建只需要 SDK 制品、Node 和 Python。另外软件开发包的原型和复验服务把 `evaluate`、`groupRows`、`sum` 三个函数的**源码文本**算进 `candidate_sha256`，任何会重排或压缩代码的打包器都会改变这个业务结果（已发出的原型在新包上无法复验）。

所以 `lib/bundle.mjs` 是一个零依赖、逐字保留源码的链接器：词法切分（字符串、模板、正则、注释），只去掉 import 语句（保留换行）和 export 关键字，依赖模块包进立即执行函数，按依赖顺序排列，入口模块放在顶层并保留它的 export。支持的写法和边界规则写在 `devdesk-domain rules` 第 2 节和 `MODULE_RULES`。已核对：迁移前后原型的 `candidate_sha256` 相同，复验、可行性、方案比较的结果逐字相同。

### 2.2 模板与规则同源

- 托管文件：`package.json`、`build.sh`、`AGENTS.md`、`tests/package.test.mjs`、`.github/workflows/devdesk.yml`；记录在 `.devdesk/template.json`。托管文件与包 id 无关，哈希固定，所以 Host 建仓时能原样写入模板目录里的副本。
- 规则正文只在 `sdk/domain/rules/authoring.md`。`AGENTS.md` 和技能 v8 带的是由它生成的区块（区块头记规则摘要），`devdesk-domain rules --check` 和 SDK 测试核对一致。没有采用“技能只写一行引用”：实施方的仓库和沙箱里不一定有 SDK，技能需要带着规则本身。
- 测试入口不依赖 `node_modules`：`devdesk-domain test` 设 `DEVDESK_SDK_TESTING`，入口据此导入 SDK 的测试夹具；装了 npm 包时用 `@devdesk/domain-sdk/testing`。

### 2.3 只在源码里的字段

`uses`、`owns`、`limits` 写在 service.json，按 `domain-service.schema.json` 校验，但**不写进清单**：`uses` 只用于构建；`owns`、`limits` 要等 S4 由 Host 执行，提前写进清单只会改变契约摘要。S4 启用时再决定写入清单（届时服务契约摘要会变，需单独声明）。

## 3. 与计划的出入

- **扩展钩子留在 `runtime/worker.mjs`。** 计划 S3.1 写“扩展钩子单独作为一个‘扩展服务’目录”。Host 目前要求 `runtime.entry` 存在（`^runtime/…`），钩子没有服务契约，`runtime.entry` 正是包级模块的位置；改动钩子已不影响任何服务的代码摘要。另外 `tests/entrypoints/domain_delivery_evidence.mjs`、`domain_branches.mjs` 直接从 `runtime/worker.mjs` 导入 `discoverTests`、`authorizeDelivery`、`connectProject`、`listBranches`，保留后这些测试不用改。S4 去掉共享 `runtime.entry` 时再把钩子挪进 `services/`。
- **SDK 版本仍是 0.6.0。** `plugins/domain-onboarding/catalog/defaults.json` 等处固定了 `sdk_version: 0.6.0`，升版牵动面超出本期。
- **顶层 `tests/` 在 v3 下自动不进 ZIP。** 软件开发包以前把 `tests/*.test.mjs` 打进了 ZIP（没有被 `exclude`），现在不再打包。

## 4. 迁移工具验证（代替 S3.3）

`devdesk-domain migrate --to v3` 在两个包的 HEAD 副本上运行（`target/tmp/mig2/`）：

- 软件开发包：静态拆分成功。`technicalTask`、`observeDelivery` 及其依赖被识别为多服务共用，提取到 `shared/common`；`intake` 私有；6 个钩子及其闭包留在 `runtime/worker.mjs`。`test` 握手 14 个处理器 9 个模块通过。
- 领域接入包：`handlers[...] = …` 这类顶层赋值无法静态拆分，整体放进 `shared/legacy` 并记待拆；4 个服务各自从中取处理器。`test` 通过。
- 两者迁移后的契约摘要都与迁移前相同。

## 5. 基线切换（迁移发布须单独声明）

迁移只改变代码摘要的口径：以前所有服务共用 `runtime/worker.mjs` 的摘要，现在每个服务的代码摘要是它链接后的单文件。这次变化是一次性的，与业务改动无关；迁移发布不要夹带业务改动。R10 若以迁移前的包为基线，会看到全部服务“代码已变”（`digests` 报告里标 `baseline_switch`），应以迁移后的第一个包为新基线。

| 服务 | 契约摘要（前 16 位） | 契约 | 迁移前模块与代码摘要 | 迁移后模块与代码摘要 |
|---|---|---|---|---|
| `software-development.intake:1` | `4aa53ad7cd13bbe4` | 相同 | `runtime/worker.mjs` `7d934072d281` | `services/intake/handler.mjs` `e9056cd78ba4` |
| `software-development.feasibility:1` | `39e0418feedc8025` | 相同 | `runtime/worker.mjs` `7d934072d281` | `services/feasibility/handler.mjs` `daf9dc7e059d` |
| `software-development.solution-design:1` | `ee24e3a9f7751953` | 相同 | `runtime/worker.mjs` `7d934072d281` | `services/solution-design/handler.mjs` `f0b744eedcb2` |
| `software-development.prototype:1` | `e343b370f61cd0f8` | 相同 | `runtime/worker.mjs` `7d934072d281` | `services/prototype/handler.mjs` `daeeb9870c92` |
| `software-development.verification:1` | `2bd4718f167ab72d` | 相同 | `runtime/worker.mjs` `7d934072d281` | `services/verification/handler.mjs` `422b4b52e15d` |
| `software-development.package-delivery:1` | `060ef0e897e1e506` | 相同 | `runtime/worker.mjs` `7d934072d281` | `services/package-delivery/handler.mjs` `b1887225b83c` |
| `software-development.package-change:1` | `37c76db25187aef8` | 相同 | `runtime/worker.mjs` `7d934072d281` | `services/package-change/handler.mjs` `9099d7e921ee` |
| `software-development.package-repair:1` | `fec41daa76302e7d` | 相同 | `runtime/worker.mjs` `7d934072d281` | `services/package-repair/handler.mjs` `e7b84110f66d` |
| `domain-onboarding.intake:1` | `918dcd9ff17ff6ef` | 相同 | `runtime/worker.mjs` `58204cb9ef79` | `services/intake/handler.mjs` `0346a4d96a3c` |
| `domain-onboarding.lifecycle:1` | `ca68d0984420ac1a` | 相同 | `runtime/worker.mjs` `58204cb9ef79` | `services/lifecycle/handler.mjs` `3cec67957337` |
| `domain-onboarding.business-clarification:1` | `1c5b308dbff9f4ee` | 相同 | `runtime/worker.mjs` `58204cb9ef79` | `services/business-clarification/handler.mjs` `18596c06a995` |
| `domain-onboarding.model-review:1` | `a994c9294a661a84` | 相同 | `runtime/worker.mjs` `58204cb9ef79` | `services/model-review/handler.mjs` `a58c08c2a1db` |

## 6. 初步验证

环境：`DEVDESK_PYTHON` 指向带 jsonschema 的 Python，`--sdk sdk/domain`（注意不要让 `DEVDESK_SDK` 指向别的 SDK）。

- `node --test sdk/domain/tests/*.test.mjs`：16 个全部通过（链接器、边界、版本约束、布局合并、摘要用例表、R10 共享库影响、模板记录与规则区块、init→add-service→运行、托管文件检查与升级、测试夹具、迁移拆分与 legacy 退回）。
- `devdesk-domain check/test plugins/{software-development,domain-onboarding} --no-ui`：通过；握手分别为 14 个处理器 9 个模块、4 个处理器 4 个模块。
- `plugins/*/build.py --runtime-only target/web/*-runtime.zip`：两个 ZIP 都含链接后的 `services/*/handler.mjs`，不含源码，清单服务数 8 和 4。
- 行为对比：`tests/entrypoints/service_lifecycle_reducer.mjs` 分别接 HEAD worker、新源码模块、链接后的单文件运行，三次都是 11/11 且逐项相同；另记录了每次处理器调用的输入、调用后状态和输出（领域接入 110 次、软件开发 16 次），三份记录逐字节相同。原型/复验 `candidate_sha256` 及可行性、方案比较的结果前后相同。
- 新包：`init` → `add-shared` → `add-service`（两个）→ `ci` 通过；共享库升到 1.1.0 后 `ci --baseline … --changed summary` 因 `query` 受影响而失败并列出原因；跨服务 import、未声明的库报 `文件:行号`；改 `build.sh` 后 `check` 失败，`template upgrade` 恢复并显示差异。
- `compile-model`（服务模型）生成 v3 目录，`ci` 通过。
- Rust：`cargo test -p devdesk-adapters --locked --lib service_digests_agree_with_the_sdk_case_table`、`cargo test -p devdesk-adapters --locked --features test-fixtures --test schema_contracts the_service_contract_schema_is_the_manifest_service_item`、`cargo test -p devdesk-engineering-adapters --locked --lib github::repositories`（6 个）通过。

## 7. 后续（不属于本期可改的文件）

- `scripts/release/package.sh` 第 162–163 行只复制 `cli lib worker` 等：SDK 制品要加上 `testing.mjs`、`templates/`、`rules/`，否则发行版的 `init`、`rules`、测试夹具不可用。
- `tests/entrypoints/service_lifecycle_reducer.mjs`：从两个包的 `runtime/worker.mjs` 导入服务处理器，需改为合并 `services/*/src/handler.mjs` 的 `handlers`（做法见本次的对比脚本）。
- `tests/entrypoints/domain_sdk.mjs`（第 98–213、667–679 行等）和 `phase5_ecosystem_contract.mjs`：假定 `init` 生成 `runtime/worker.mjs`、`BUILD.md`，以及 `compile-model` 的服务模型生成 `runtime/worker.mjs`。改为 `init --layout v2`，或按 v3 更新断言。`tests/entrypoints/domain_service_release.py` 同理。
- `tests/e2e/pile_driving/configure_projects.py` 第 37、38、42 行仍指向旧修订（`agent-developer-pi-glm-5-3-flash:10`、`agent-team-manager-pi-glm-5-3-flash:17`、`capability-developer-pi-glm-5-3-flash:10`），应改为 `:11`、`:18`、`:11`。
- 外部 `pile-driving-report`：在其仓库运行 `devdesk-domain migrate --to v3`，核对契约摘要，再按报告把 `shared/legacy`（若出现）拆完。
- S4 时：Host 去掉对 `runtime.entry` 的强制要求后，把软件开发包的扩展钩子挪进 `services/`，删除 SDK 写占位的逻辑；决定 `owns`、`limits` 何时写进清单。
- 内核与领域接入的 `engineering-adapters` 建仓现在内嵌 SDK 模板；若以后建仓不只用于领域包，需要在 `RepositoryRequest` 上加显式开关（`crates/engineering` 不在本期范围）。
