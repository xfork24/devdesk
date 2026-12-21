# 领域包内服务隔离与领域包基础模板计划

**状态：2026-12-21 S0–S3 已在代码层面实现，只做了初步验证；S4、S5 未实施。** 执行情况、与本文的出入和基线切换记录见 [EXECUTION.md](EXECUTION.md)。下文仍是方案原文。依据 `restore/cleanup-regressions`（`b33f2197`）的源码盘点编写，行号以该提交为准。

**评审决定（2026-12-21）**：
- **本期范围。** 先从代码层面解决问题。本期做 S0–S3，即契约文件化、共享库与构建打包、模板与脚手架、迁移现有包。S4（运行隔离与权限收窄）和 S5（版本规则与发布指针）放到后续期。
- **服务级回滚不做。** 改用向前修复（§2.4），原方案转入 [长期架构改进储备](../arch-upgrade/service-level-rollback.md)。
- **模板升级不做三方合并。** 改为托管文件整份覆盖（§2.5）。
- **逻辑放进 SDK，模板保持最薄。** 模板只放必须存在于仓库里的东西；规则正文以 SDK 为唯一来源（§2.5）。

本计划接着 [领域服务生命周期](../domain-service-lifecycle/PLAN.md) 的 P1"服务独立"往下做。那里阶段 C 已经实现了按服务分模块、每个服务两个摘要和 R10 未改服务检查（见其 §8.8）。尚未完成、并由本计划接手的有三项：
- `shared/` 共享代码；
- 按服务划分存储、目录、UI 和权限；
- 一个可以作为研发起点的基础模板。

## 0. 目标

1. **代码隔离。** 同一个领域包里，每个服务的代码、契约、测试、目录（catalog）和页面都在自己的目录中。服务之间没有隐式依赖，只能通过"显式声明、带版本的共享库"或者"服务调用"互相使用。改动一个服务时，可以机器证明其他服务没有变化。
2. **运行隔离。** 每个服务有独立的 worker、独立的状态命名空间和独立的资源配额，权限也按服务收窄。
3. **独立演进。** 每个服务有自己的版本和变更记录。发布单元仍是整包，但未改动的服务在发布时保持原样；出问题的服务用向前修复的方式单独回退。
4. **从模板开始。** 新的领域包仓库从统一的基础模板生成，包括目录结构、构建、测试、CI、Agent 编写指引和示例服务，不再从空仓库开始。模板有版本，已有的包可以升级模板。

**非目标**：
- 把每个服务拆成独立的包或独立的发布单元。Host 的安装、`domain_epoch` 和项目绑定仍以包为单位，理由见 §2.4。
- 一份 H1 签多个服务（生命周期计划里的 G-IN5），单独排期。

## 1. 现状

| 层面 | 现状 | 隔离程度 |
|---|---|---|
| 代码 | 两个内置包和外部日报包都是单文件 `runtime/worker.mjs`：软件开发包 779 行，领域接入包 1262 行，日报包 644 行。软件开发包里 4 个服务共用工厂 `technicalTask`（`worker.mjs:432`），3 个服务共用 `observeDelivery`（`:675`）。领域接入包的 `onboardingService` 是一个约 1000 行的函数（`:165-1157`），两个咨询服务共用 `consultation`（`:1162`） | 无 |
| 按服务分模块 | Host 已支持 `runtime.handlers.<h>.entry = services/<svc>/*.mjs`（`domain_packages/package.rs:272-292`），每个模块单独起 worker（`worker.rs:98-103`，测试见 `:916-983`）。目前没有包在用 | 运行时强制，但只有模块这一级 |
| 共享代码 | worker 只挂载一个文件作为 `/entry.mjs`（`worker.rs:165-171`），服务模块不能 import 任何东西。编写技能也写明"模块之间不能互相 import" | 被迫二选一：复制粘贴，或者全写在一个大文件里 |
| 契约 | `services[]` 全部内联在 `domain.json` 中。`schemas/domain-service.schema.json` 提到了 `services/<id>/service.json`，但 SDK 和 Host 都没有加载它 | 无 |
| 存储 | 实体类型、`domain_projects`、`domain_storage`、`domain_epoch` 都按包划分；`domain_entity_index` 的键是 `(project_id, type_ref)`；只有请求状态是按请求存的 | 无 |
| 模块状态 | worker 池的键不含项目，模块级状态在项目之间共享（生命周期计划第 363 行） | 无 |
| 目录 | `catalog/` 在包内按类型平铺；身份只有包前缀，没有服务前缀 | 无 |
| UI | 每个页面一个 iframe，但软件开发包的 3 个页面共用同一个 Vite 包；每个页面都拿到包级的 `requires.rpc` 和完整服务列表（`release/lifecycle.rs:393-399`） | 只隔离到页面这一级 |
| 版本 | 服务有整数 `version` 和两个摘要（`service_upgrade.rs:134-160`），有 R10 未改检查和 `steady()` 排空；但发布时所有服务一起前移到新摘要（`services/release.rs:303-319`），回滚只能整包回滚 | 只能检测，无法独立 |
| 脚手架 | `devdesk-domain init`（`sdk/domain/cli/devdesk-domain.mjs:605-658`）只生成 `domain.json`、单文件 worker 和一个 ping；`compile-model`、`service-model.mjs`、`report-package.mjs` 也都生成单文件；领域接入新建的仓库只有 GitHub 的 `auto_init` README（`engineering-adapters/src/github/repositories.rs:187`）；"模板"只是编写技能里的一段文字（`domain-package-authoring-v7.md` §3-4） | 没有模板 |

**结论。** 运行时这一层已经具备"按服务分模块"的能力，但代码组织、构建、存储、目录、UI 和权限都还停留在包这一级。最关键的缺口是**没有共享代码机制**：作者只能要么复制，要么继续写单文件。

## 2. 设计

### 2.1 包结构 v3

```
domain.json                      # 只有包元数据：id、version、businesses、requires、template；不再内联服务
services/
  <service-id>/
    service.json                 # 服务契约（domain-service.schema.json），并增加 uses/owns/limits，见下
    src/
      handler.mjs                # 本服务入口，导出 handlers
      ...                        # 本服务私有模块，可以任意拆分
    tests/                       # 单元测试、契约测试、验收用例（不进 ZIP）
    fixtures/
    catalog/                     # 本服务专属的 skill/spec/workflow/tool/agent（可选）
    ui/                          # 本服务的页面（可选）
    CHANGELOG.md
shared/
  <lib-name>/
    lib.json                     # { name, version, exports }
    src/*.mjs
    tests/
catalog/                         # 包级共享目录：角色、通用 skill 等
ui/                              # 包级壳页面（可选）
entity-types/                    # 包级实体类型，每个类型声明 owner 服务
.devdesk/template.json           # 生成本仓库的模板 id 和版本
```

`service.json` 在 `domain-service.schema.json` 的基础上新增以下字段：

```json
{
  "id": "acme.report.generate",
  "version": 3,
  "uses": { "shared": { "pdf-layout": "^1.2.0" }, "services": [{ "service": "acme.report.query", "version": 1 }] },
  "owns": { "entity_types": ["acme.report.daily-report"], "resources": ["draft"] },
  "limits": { "memory_mb": 128, "timeout_s": 15, "concurrency": 2 }
}
```

### 2.2 共享代码：构建时打包，运行时不变

- 现在的约束是"worker 只挂载一个文件"，这个约束**保留**。SDK 的 `build` 用 rollup 或 esbuild（SDK 已依赖 Vite）把每个服务的 `src/handler.mjs` 连同它声明的 `shared/` 库打成单文件 `services/<id>/handler.mjs`，放进 ZIP。Host 和 worker 的协议都不需要改。
- **导入边界在构建时强制。** 服务只能 import 自己目录下的模块，以及在 `uses.shared` 中声明过的库。不能 import 其他服务的目录，也不能 import 未声明的 `shared/` 库。做法参照 `scripts/check/check-web-boundaries.mjs`，违规即构建失败。
- **共享库有版本。** `lib.json` 带 semver。库的变更会改变所有使用它的服务的代码摘要，从而在 R10 中显式出现，评审能看到"改了共享库 X，影响服务 A、B"。这就是有意保留的耦合：可见、可审，并由版本约束。
- **代码摘要的口径。** 每个服务的代码摘要按"打包后的单文件"计算。不变的服务即使和别的服务在同一个包里，摘要也逐字节一致。

### 2.3 运行隔离与权限收窄

| 项 | 改动 | 位置 |
|---|---|---|
| worker 键 | 每个服务都有自己的入口（v3 下不再有共享的 `runtime.entry`）；增加可选的 `isolation: "project"`，启用时把项目加进 `WorkerKey`，模块状态不再跨项目共享 | `crates/adapters/src/domain_packages/worker.rs:98-103` |
| 资源配额 | `service.json.limits` 覆盖全局常量（内存、超时、并发）；Host 设上限，服务只能在上限以内调整 | `worker.rs:22-40` |
| 状态命名空间 | 实体类型声明 `owner`。只有 owner 服务可以写；其他服务只能经 owner 的 operations 或声明过的依赖来读写。`resources` 已经是按服务的，保持不变 | `entity-types` schema、`domain_entities` 写入校验 |
| 页面权限 | 每个 UI binding 声明自己服务的 `services` 和 `rpc` 子集；`query.domain.sandbox` 只发放这个子集，不再发放包级全集 | `crates/host/src/domains/release/lifecycle.rs:393-399`、`domains/sandbox.rs` |
| 目录前缀 | `services/<id>/catalog/` 中的身份在构建时加上 `<package>.<service>.` 前缀；包级 `catalog/` 保留 `<package>.` 前缀 | SDK build、`usage-index` |

### 2.4 版本与发布

- **发布单元仍是整包。** Host 的 `domain_epoch`、`domain_projects` 和沙箱租约都以包摘要为键。拆成服务级包会让 `epoch` 语义和跨服务一致性变复杂，收益又小于成本。
- **每个服务有自己的版本和 CHANGELOG。** SDK 的 `check` 要求：代码摘要或契约摘要变了的服务，必须提升 `version` 或在 CHANGELOG 中记录兼容变更；摘要没变的服务不得改动 `version`。
- **未改动的服务不前移。** `services/release.rs:303-319` 改为：只把摘要发生变化的服务的发布指针前移到新包。摘要不变的服务，指针仍指向它原来的包摘要（内容与新包相同），在途请求不受影响。
- **回退一个服务：向前修复，不做服务级回滚。** 在包仓库里把出问题的服务目录 revert 到上一版，重新构建并发布一个新的包版本。R10 证明其他服务逐字节不变，`steady()` 保证它们的在途请求不受影响。代码隔离完成后，一次发布通常只改一两个服务，整包回滚与服务级回滚的效果基本相同。服务级回滚需要 Host 同时维持两个活动包摘要，还要处理数据降级和不同版本混搭的兼容，成本高、用处小，已转入 [长期架构改进储备](../arch-upgrade/service-level-rollback.md)。

### 2.5 基础模板：逻辑在 SDK，模板最薄

**原则。** 模板里的每一行都会复制到 N 个仓库，变成 N 份需要升级的副本。所以逻辑放在有版本的 SDK（`@devdesk/domain-sdk`）里，各仓库依赖同一份 SDK；模板只放**必须存在于仓库里**的东西。示例代码和可选部件由命令按需生成，不放进模板，免得每个仓库里留一份死代码。

模板以 SDK 内置目录 `sdk/domain/templates/package-v3/` 发布，跟随 SDK 版本，不另建独立的模板仓库。

| 放进模板 | 不放进模板，改为…… |
|---|---|
| 目录约定：`services/`、`shared/`、`tests/`、`.devdesk/template.json` | — |
| `domain.json` 包元数据骨架（`businesses`、`requires`、`template` 字段） | — |
| `package.json`：固定 SDK 版本，`scripts` 只调用 `devdesk-domain` | 构建、边界检查、R10 摘要、按服务测试的逻辑：**放 SDK** |
| 一行调用的 `build.sh` 和 CI（`devdesk-domain ci`） | CI 的具体步骤：**放 SDK** 的 `ci` 子命令 |
| 一个导入 SDK 测试夹具的测试入口 | 测试夹具实现（模拟 Host 的 `service_step` 与 effect 校验）：**放 SDK**，例如 `@devdesk/domain-sdk/testing` |
| `AGENTS.md`（托管文件，由 SDK 生成） | 编写规则正文：**以 SDK 为唯一来源**，`devdesk-domain rules` 输出；编写技能也引用这一来源，不再各写一份 |
| — | 示例服务：`devdesk-domain add-service` 按需生成 |
| — | 示例共享库：`devdesk-domain add-shared` 按需生成 |
| — | UI 脚手架、catalog 样例、WASM 骨架：`add-ui`、`add-catalog`、`init --runtime wasm` 按需生成 |

**规则来源统一。** 仓库里的 `AGENTS.md`、编写技能和 Host 侧检查引用的都是同一份带版本的 SDK 规则。生产者和检查者的规则不会各自漂移。

**托管文件与模板升级（不做三方合并）。**
- `.devdesk/template.json` 记录模板版本和每个托管文件的哈希，例如 `{ "id": "devdesk-package", "version": "1.0.0", "managed": { "build.sh": "<sha256>", ... } }`。
- `devdesk-domain template upgrade` 整份覆盖托管文件，并把差异展示出来，不做合并。
- `devdesk-domain check` 发现托管文件被本地改过就报错，要求把定制挪到扩展点：`build.sh` 末尾调用可选的 `build.local.sh`，`AGENTS.md` 引用可选的 `AGENTS.local.md`。
- 因为逻辑都在 SDK，模板本身很少需要改，升级模板基本等同于升级 SDK 版本。三方合并（基准还原、JSON 合并、冲突解决）暂不做；只有出现大量本地定制、确实需要合并时再评估。

配套命令：

| 命令 | 作用 |
|---|---|
| `devdesk-domain init <id>` | 从模板生成新包，默认 v3 |
| `devdesk-domain add-service <service-id>` | 生成 `services/<id>/` 骨架（`service.json`、`src/handler.mjs`、测试入口、`CHANGELOG.md`），并登记到业务 |
| `devdesk-domain add-shared <lib>` | 生成共享库骨架（`lib.json`、`src/`、`tests/`） |
| `devdesk-domain migrate --to v3` | 把单文件 v2 包拆成 v3：按 `runtime.handlers` 拆出入口，把共用函数提取到 `shared/`，把内联的 `services[]` 写成 `service.json`，并生成迁移报告。不能自动拆分的部分原样放进 `shared/legacy/`，标记待拆 |
| `devdesk-domain template upgrade` | 整份覆盖托管文件并展示差异 |
| `devdesk-domain rules` | 输出当前 SDK 版本的编写规则，用来生成 `AGENTS.md` |

领域接入新建仓库时，不再用 `auto_init` 只生成一个 README，而是把 `init` 的产物作为首个提交推送（`engineering-adapters/src/github/repositories.rs:187`）。

## 3. 分阶段实施

**本期做 S0–S3。** 这四个阶段只涉及 SDK、模板、编写技能和包本身，Host 不需要改。S4、S5 放到后续期。

### S0 契约文件化（SDK 侧，Host 不变）

| 工作项 | 内容 |
|---|---|
| S0.1 | SDK 的 `build/check/test` 读取 `services/<id>/service.json`，合并进清单中的 `services[]`。输出的 ZIP 清单与今天完全相同，Host 不需要改 |
| S0.2 | 给 `domain-service.schema.json` 增加 `uses`、`owns`、`limits`（可选）；`domain.json` 增加 `template` |
| S0.3 | 允许 v2 的内联写法与 v3 共存；同一个服务不能同时内联又有 `service.json` |

### S1 共享库与构建打包

| 工作项 | 内容 |
|---|---|
| S1.1 | SDK build：按服务打包成单文件，产物放在 `services/<id>/handler.mjs`，源码不进 ZIP |
| S1.2 | 导入边界检查（构建时） |
| S1.3 | 代码摘要改为"打包后单文件"口径；`service_digests`（`service_upgrade.rs:134-160`）与 SDK 的 `auditServices` 使用同一算法，并用共享用例表保证两边结果一致 |
| S1.4 | R10 报告列出"共享库变更 → 受影响的服务" |

### S2 模板与脚手架

| 工作项 | 内容 |
|---|---|
| S2.1 | 构建、检查、测试夹具、CI 的逻辑收进 SDK：`devdesk-domain ci` 子命令和 `@devdesk/domain-sdk/testing` |
| S2.2 | `sdk/domain/templates/package-v3/`：只放 §2.5 表中"放进模板"的部分；托管文件清单与哈希 |
| S2.3 | 命令：`init`、`add-service`、`add-shared`、`template upgrade`（整份覆盖）、`rules`；`check` 检查托管文件是否被改 |
| S2.4 | `compile-model`、`service-model.mjs:253`、`report-package.mjs:295` 改为生成 v3 |
| S2.5 | 领域接入新建仓库时把 `init` 产物作为首个提交 |
| S2.6 | 编写技能升级到 v8：规则正文以 SDK 的 `devdesk-domain rules` 为唯一来源，技能只引用它；评审口径改为"改动不得超出委托列出的服务目录，以及显式升级的共享库" |

### S3 迁移内置包与外部日报包

| 工作项 | 内容 |
|---|---|
| S3.1 | 软件开发包：8 个服务拆分到各自的目录；`technicalTask` 和 `observeDelivery` 提取为两个共享库；扩展钩子（`discoverTests`、`authorizeDelivery`）单独作为一个"扩展服务"目录 |
| S3.2 | 领域接入包：把约 1000 行的 `onboardingService` 按阶段拆成服务私有的多个模块；`consultation` 提取为共享库；`intake` 单独成目录 |
| S3.3 | 外部 `pile-driving-report`：用 `migrate --to v3` 迁移，同时验证迁移工具 |
| S3.4 | 迁移前后对比每个服务的契约摘要（应相同）和行为测试（应全部通过）；代码摘要允许变化，因为打包口径变了，属于一次性基线切换 |

### S4 运行隔离与权限收窄（Host 侧，后续期）

| 工作项 | 内容 |
|---|---|
| S4.1 | `limits` 生效，并且 Host 设上限 |
| S4.2 | `isolation: "project"` 时把项目加进 worker 键 |
| S4.3 | 实体类型 `owner` 校验：非 owner 服务的直接写入被拒绝 |
| S4.4 | 页面租约按 binding 发放 `services/rpc` 子集 |
| S4.5 | 目录身份加服务前缀（只影响新修订，旧修订照常可读） |

### S5 版本规则与发布指针（后续期）

| 工作项 | 内容 |
|---|---|
| S5.1 | SDK 版本规则检查（§2.4） |
| S5.2 | 发布时只前移有变化的服务的指针 |

服务级回滚不在本计划范围内，见 [长期架构改进储备](../arch-upgrade/service-level-rollback.md)。

## 4. 验收

| 编号 | 场景 | 通过条件 |
|---|---|---|
| V1 | 从模板新建 | `devdesk-domain init` 生成的仓库能直接通过 `check/test/build`，CI 全绿；领域接入新建的仓库首个提交就是模板 |
| V2 | 改一个服务 | 在三个服务的包里只修改服务 A，B 和 C 的契约摘要与代码摘要逐字节不变，Host 的 R10 放行，发布后 B 和 C 的指针不前移 |
| V3 | 越界导入 | 服务 A import 服务 B 的模块，或 import 未声明的共享库，构建失败并指出文件和行号 |
| V4 | 共享库变更 | 共享库从 1.2.0 升到 1.3.0，R10 报告列出受影响的服务，未声明为修改的服务若受影响则被拒绝 |
| V5 | 运行隔离 | 服务 A 模块加载失败或超出资源限制，服务 B 正常；启用 `isolation: project` 后，项目之间看不到彼此的模块状态 |
| V6 | 权限收窄 | 服务 A 的页面调用服务 B 的 operation 被拒绝（除非声明了依赖） |
| V7 | 迁移 | 三个现有包迁到 v3 后，契约摘要不变，原有测试和端到端用例全部通过 |
| V8 | 模板升级 | 模板从 1.0.0 升到 1.1.0，`template upgrade` 只覆盖托管文件，服务目录不受影响；托管文件被本地改过时 `check` 报错并指出文件 |
| V9 | 规则同源 | 仓库 `AGENTS.md`、编写技能和 SDK `check` 使用的规则版本一致；修改 SDK 规则后，三处同时生效 |

本期（S0–S3）的验收是 V1–V4、V7、V8、V9；V5、V6 随 S4 验收。

## 5. 风险

| 风险 | 对策 |
|---|---|
| 迁移时打包口径变化，触发一次全量"代码已变" | S3.4 把这次变化记录为基线切换，在迁移发布中单独声明，不和业务改动混在一起 |
| 共享库变成"新的大文件" | 共享库有版本、有 owner，并检查依赖数量；评审口径要求共享库只放稳定的通用逻辑 |
| 实体类型 owner 校验影响现有跨服务写入 | S4.3 先只告警一个版本，再改为拒绝 |
| 模板、编写技能、检查各有一份规则 | 规则正文只在 SDK，`AGENTS.md` 由 SDK 生成，技能只引用它（呼应"生产者和检查者规则一致"） |
| 托管文件被禁止修改，作者觉得受限 | 提供 `build.local.sh`、`AGENTS.local.md` 等扩展点；确实不够用时再加扩展点，不开放改托管文件 |

## 6. 工作量粗估

本期：S0 约 1 周；S1 约 1.5 周；S2 约 1.5 周；S3 约 2 周。
后续期：S4 约 2 周；S5 约 1 周。
