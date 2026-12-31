# CLI 与打包参考

`@devdesk/domain-sdk` 提供两个命令：`devdesk-domain` 负责领域包的开发、校验、构建、签名和预检，`usage-index.mjs` 计算配置目录的反向引用索引。

## 1. 命令总览

```bash
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" <command> [options]
```

npm bin 名为 `devdesk-domain`，下文以此代称。参数写错时打印用法并以 `1` 退出。任何命令加 `--help` 或 `-h` 只打印用法，不执行。

### 服务包

| 子命令 | 作用 |
|---|---|
| `init <id> [DIR] [--layout v2\|v3] [--runtime mjs\|wasm]` | 生成包结构 v3 的仓库。`--layout v2` 或 `--runtime wasm` 生成单文件 Worker 的旧结构 |
| `add-service <服务短名> [DIR] [--business B] [--title T] [--shared a,b]` | 生成 `services/<服务短名>/` 骨架，登记处理器和业务 |
| `add-shared <库名> [DIR]` | 生成 `shared/<库名>/` 骨架 |
| `check [DIR] [--write]` | 装配并校验领域包。`--write` 同时刷新引用索引 |
| `test [DIR]` | 先 `check`，再验证每个模块的 `describe` 响应，并运行 `tests/`、`services/*/tests/`、`shared/*/tests/` 下的 `*.test.mjs` |
| `build [DIR] [--out FILE] [--sign-key PEM] [--key-id ID] [--publisher NAME]` | 先 `check`，再写出确定性 ZIP。给出私钥时同时签名 |
| `ci [DIR] [--baseline ZIP\|DIR] [--changed a,b] [--out FILE]` | 依次 check、test、build，输出每个服务的契约摘要和代码摘要。给出基线时按 R10 对比 |
| `digests [DIR\|ZIP] [--baseline ZIP\|DIR]` | 只输出摘要及与基线的差异 |
| `keygen [--out-private FILE] [--out-public FILE]` | 生成 Ed25519 密钥对，默认写入当前目录的 `publisher.ed25519.pem`（权限 `0600`）和 `publisher.ed25519.pub`。任一文件已存在时报错，不覆盖 |
| `sign ZIP --key PEM [--out FILE] [--key-id ID] [--publisher NAME]` | 为已有 ZIP 签名。省略 `--out` 时覆盖原文件 |
| `verify [DIR\|ZIP] [--url HOST] [--public-key B64]` | 核对 ZIP 签名，或核对目标开发 Host 的能力 |
| `preflight ZIP --target FILE --host BIN [--inventory]` | 按集群部署配置离线预检 |
| `dev [DIR] [--url HOST] [--watch]` | 测试并构建。指定 Host 时审阅、安装并激活到该 Host |
| `service-page [DIR] [--service ID]` | 输出服务在平台上的页面链接 |
| `rules [--check FILE \| --write FILE]` | 输出编写规则，或核对、刷新文件中的规则区块 |
| `template upgrade [DIR]` | 整份覆盖托管文件并显示差异 |
| `template refresh-sdk` | 维护者使用：改动模板或规则后刷新 SDK 内置模板 |
| `migrate --to v3 [DIR]` | 把单文件 Worker 的旧包拆成包结构 v3，并写出迁移报告 |

`check`、`test`、`build`、`ci`、`dev` 都接受 `--sdk DIR`、可重复的 `--asset DIR:PREFIX` 和 `--no-ui`。

### 目标系统

| 子命令 | 作用 |
|---|---|
| `target init DIR [--name NAME]` | 从模板生成一个目标适配器。目录必须为空 |
| `target check --route FILE --credential FILE [--ca FILE] [--samples FILE] [--restart CMD] [--renew CMD] [--ledger CMD] [--only a,b] [--out FILE]` | 对测试环境中的目标逐项检查协议要求 |

用法、检查项和退出码见[接入目标系统](target-adapter.md)。领域仓库自带的构建 SDK 不含这两个命令。

### 领域模型与配置型包

| 子命令 | 作用 |
|---|---|
| `discover [--url HOST \| --catalog FILE]` | 输出 Host 能力、可用工具及其输入输出契约 |
| `compile-model MODEL --out DIR` | 校验领域模型并生成领域包源码 |
| `compile-rules SESSION (--global \| --project ID) --digest HASH --url HOST --out DIR` | 读取已确认的讨论规则并生成设计稿 |
| `select-model DIR --project ID --url HOST [--approve HASH] [--rollback FILE]` | 预演或按摘要采用目标团队，回退使用上次的采用回执 |
| `merge-team BASE --patch FILE [--current FILE]` | 预览团队定义与业务增量的合并和冲突 |
| `extend-team SOURCE --patch FILE --baseline-package ZIP --out DIR` | 保留原有目录，把新增业务装配到独立的源码副本 |
| `check-team FILE [--package DIR\|ZIP]` | 核对团队定义、制品与可选的项目证据 |
| `process-materials REQUEST.json` | 本地分析材料、试算或制表 |
| `build-report PLAN.json --out FILE.zip [--manifest FILE] [--source-dir DIR] [--sign-key PEM] [--previous-archive ZIP]` | 由[报表规则](grouped-reports.md)生成领域包并构建 |
| `joint-start FILE --url HOST`、`joint-report FILE --url HOST`、`joint-compare LEFT RIGHT` | 联合交付的启动、导出和对账，见[双域演练](../onboard/business-pair.md) |

## 2. 服务包命令

### 2.0 包结构 v3、基础模板与托管文件

`init` 默认从 `sdk/domain/templates/package-v3/` 生成仓库。构建、边界检查、摘要和测试夹具的实现都在 SDK，仓库只保留下列文件。

| 文件 | 性质 | 作用 |
|---|---|---|
| `domain.json` | 只写一次 | 包 `id`、`version`、处理器、业务，以及只存在于源码的 `template` |
| `package.json` | 托管 | 固定 SDK 版本，`imports` 把 `#shared/<库>` 映射到 `shared/<库>/src/index.mjs` |
| `build.sh` | 托管 | `./build.sh [build\|ci\|check\|test]` 调用同名子命令，结束时调用可选的 `build.local.sh` |
| `.github/workflows/devdesk.yml` | 托管 | CI 只运行 `./build.sh ci` |
| `tests/package.test.mjs` | 托管 | 回放每个服务的 `fixtures/*.json`，源码和链接后的单文件各跑一遍 |
| `AGENTS.md` | 托管 | 由 SDK 规则生成。本地补充写在 `AGENTS.local.md` |
| `.devdesk/template.json` | 记录 | 模板与 SDK 版本，以及每个托管文件的 SHA-256 |
| `.devdesk/ci/sdk.tar.gz` 与 `.sha256` | 随模板升级 | `build.sh` 未找到 `DEVDESK_SDK` 时校验并解压使用，不进入服务包 |
| `BUILD.md`、`.gitignore` | 只写一次 | 构建说明与忽略规则 |

- `check` 发现托管文件被改动或缺失就失败。`template upgrade` 整份覆盖，不做三方合并。
- `add-service` 生成 `service.json`、`src/handler.mjs`、两个 `fixtures/`、`tests/handler.test.mjs` 和 `CHANGELOG.md`，并登记 `runtime.handlers.<id>.process.entry` 与业务。
- 仓库自带的 SDK 由维护者用 `package.sh sdk-template` 更新，已建仓库用新版 SDK 的 `template upgrade` 取得。随附版本比契约旧时，`check` 会报 `Additional properties are not allowed`，也可以设置 `DEVDESK_SDK` 临时指向新版。
- 自带 SDK 缺少 Python 校验依赖时，`build.sh` 在临时虚拟环境按锁定哈希安装，需要访问包索引。离线构建方式见 [v3 构建说明](../../sdk/domain/templates/package-v3/BUILD.md)。

构建 v3 包时：

- `services/<服务短名>/service.json` 合并进清单的 `services[]`。`uses`、`owns`、`limits` 只留在源码，其中 `owns`、`limits` 目前不强制执行。
- `src/handler.mjs` 连同私有模块和 `uses.shared` 声明的共享库链接成 ZIP 内的 `services/<服务短名>/handler.mjs`。支持的写法见 `devdesk-domain rules`，违规时报 `文件:行号`。
- `shared/`、顶层 `tests/`、`package.json`、`AGENTS*.md`、`build.local.sh`，以及服务目录中的 `src/`、`tests/`、`fixtures/`、`service.json`、`CHANGELOG.md` 不进入 ZIP。
- 每个处理器都有自己的 `entry` 且 `runtime.entry` 不存在时，SDK 写入一个空的占位模块。

`migrate --to v3` 按 `runtime.handlers` 拆分旧 Worker。只被一个服务使用的声明进入该服务，多个服务共用的提取到 `shared/common/`，没有服务契约的处理器留在 `runtime.entry`。无法拆分的写法原样放进 `shared/legacy/`，并记入 `.devdesk/migration-v3.json`。迁移后契约摘要不变，代码摘要重新计算一次。

通过领域接入新建 GitHub 仓库时，Host 用同一份模板写入首个提交。平台在合入前核对候选分支的 `push` 与 `pull_request` 两次运行，合入后按实际 SHA 再核对一次 `push`，每次都要求 `.github/workflows/devdesk.yml` 的 `ci` 作业成功。发布凭据需要 Actions 读取权限。CI 失败时在 GitHub 重跑，流程沿用原提交继续。

### 2.1 `init` 的旧结构

- `<id>` 必须匹配 `^[A-Za-z0-9][A-Za-z0-9._-]{0,139}$`。省略 `[DIR]` 时写入 `./<id>`。目标目录已有 `domain.json` 时中止。
- `--layout v2` 生成 `runtime/worker.mjs`，示例处理器 `<id>.ping` 返回 `{ "pong": "<id>.ping" }`。适合只有处理器、没有服务契约的包。
- `--runtime wasm` 生成可直接运行的 `runtime/worker.wasm`、`Cargo.toml` 和 `src/lib.rs`。修改 Rust 源码后重新编译：

```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/devdesk_domain_worker.wasm runtime/worker.wasm
devdesk-domain test .
```

### 2.2 `check`

- `--asset DIR:PREFIX`：把外部构建目录的文件挂载到 ZIP 的 `PREFIX`，与 `domain.json` 的 `assets` 叠加。相对路径按领域包目录解析。
- `--no-ui`：去掉顶层 `ui` 声明和 `ui/` 下的文件，得到只含运行端的包。
- `--capabilities FILE --capabilities-sha256 HASH`：改用导入的能力快照协商，见[能力发现与领域模型](#能力发现与领域模型)。

`check`、`build` 按下列阶段汇总全部问题：

1. 装配目录，跳过隐藏文件、`node_modules`、`__pycache__`、`schemas`、`README.md`、`build.sh`、`BUILD.md`、`dist` 和 `exclude` 列出的顶层目录。v3 包同时检查导入边界并链接服务模块。
2. 转换 `catalog/`：核对源类型、路径、重复修订和未收录文件，内联 `*_file` 正文，计算引用索引。
3. 核对包格式与领域协议。WASM 入口另查导入表和 ABI v1 导出。
4. 比对已保存的引用索引，过期时提示运行 `check --write`。
5. 用一个 Python 进程离线校验清单、服务契约、对象类型、工作流和集成模板的 Schema，以及服务 `examples` 是否满足 `input_schema`。
6. 对照 SDK 的 `catalog.json` 协商 `requires.handlers`、`requires.extensions` 与 `requires.rpc`。
7. 核对工具：`domain` 工具须在本包命名空间且处理器已注册，`platform` 工具须由 Host 提供，属于扩展组的还须声明依赖。
8. 核对样式：声明了 `styles` 时必须有 `ui.style_prefix`，每个选择器都带该前缀。
9. 核对 v3 的托管文件是否与模板记录一致。

成功后打印处理器数和自带前端目标数。处理器数与公开服务数没有对应关系。

### 2.3 `build` 与 `sign`

默认输出为仓库根目录的 `dist/<id>-<version>.zip`。Git 尚未跟踪 `domain.json` 时，写入该文件旁的 `dist/`。

- `catalog/` 编译为 `configurations/`，每个源写成 `configurations/<子目录>/<identity>-v<revision>.json`，另生成 `manifest.json`、`defaults.json` 与 `usage.json`。`*_file` 引用的正文以 `{` 开头时按 JSON 对象内联，其他按字符串内联。
- 处理器 Schema 中任意层级的 `{"$file": "相对包根目录的路径"}` 展开为目标 JSON。
- 扫描全部源定义中的 `tool_ref`、`tools`、`tool_refs`，把平台工具的处理器名与手工声明的 `requires.handlers` 合并去重。
- ZIP 条目按路径排序，Deflate 等级 9，DOS 时间固定为 `1980-01-01 00:00:00`。相同输入得到逐字节一致的归档。

签名写入包内的 `domain.sig.json`，因此签名后的 ZIP 摘要与未签名时不同。`build --sign-key` 默认的 `key_id` 为 `<id>-key`、`publisher` 为 `<id>`，`sign` 的默认值为 `publisher-key-1` 与 `third-party`。目标环境按这两个值和公钥核对信任，发布时应显式填写。

### 2.4 `verify`

- 传入 ZIP：核对包内 Ed25519 签名，未签名时报错。`--public-key` 要求签名来自指定公钥。加 `--url` 时另向开发 Host 请求权限审阅。
- 传入目录：必须给出 `--url`。CLI 建立会话并读取 `/capabilities`，核对包格式、领域协议和 `requires`。该模式不接受 `--asset` 和 `--no-ui`。

### 2.5 `preflight`

`compile-model`、`check`、`build` 均可追加 `--target target.json --host ./devdesk-host`。生成或检查的候选会先按该目标预检，失败不发布新目录或 ZIP。纯项目模型没有公开服务时先按开发流程生成并补齐处理器，再对最终包做目标检查。要求签名或固定摘要的部署可能拒绝未签名的中间产物，交付前应始终核对实际签名 ZIP。参见[操作与授权矩阵](../plans/devdesk-improvement-1228/02-runtime-and-trust/CAPABILITIES.md)。

预检判断签名包能否在给定的集群部署上执行。它调用 `devdesk-host --role preflight`，与 Control、Runtime 使用同一套校验，不启动服务，也不写状态。

```bash
devdesk-domain preflight service.zip --target target.json --host ./devdesk-host --inventory
devdesk-domain preflight service.zip --target target.json --host ./devdesk-host
```

- ZIP 必须是第一个参数。`--host` 是 `devdesk-host` 可执行文件，可用环境变量 `DEVDESK_SDK_HOST` 代替。
- `target.json` 使用部署配置的字段，至少包含 `service` 与整数 `version`。
- `--inventory` 只打开包并列出能力清单，输出 `checked: false`。
- 不带 `--inventory` 时继续核对，全部通过后输出 `checked: true`。契约写出的需要先与部署比较：扩展、材料操作、业务操作、交互角色、内部服务授权、外部依赖、岗位和事务目标，缺少的一次全部列出。随后核对信任。能力快照和技能只对声明了 `resources.execution_v1` 的服务核对。处理器返回了契约没有声明的效果，要到执行时才会发现。

输出为 `{ digest, inventory, checked }`。`inventory.services` 按调用路径列出每个服务的 `needs`，形如 `handler:<处理器>`、`effects:complete`、`transaction:<操作>:<目标>`，部署方据此填写能力快照的 `grants`。

| 错误 | 原因 |
|---|---|
| `package_unsupported` | 部署不提供包需要的能力。每行给出服务、原因码和全部名称，Host 的标准输出同时给出 `missing` 列表 |
| `digest_not_authorized` | `target.json` 既没有固定该摘要，也没有匹配的公钥 |
| `transaction_target_incompatible` | 缺少事务目标，或目标的能力、币种、键空间不符 |
| `capability_denied`，`reason: missing_or_revoked_grant` | 快照没有授予 `operation` 指出的能力 |
| `invalid_capability_snapshot` | 服务声明了 `execution_v1`，但部署没有能力快照 |
| `capability_denied`，`reason: expired_or_missing_snapshot_or_declaration` | 快照过期、被撤销或格式不对 |
| `unsupported_cluster_effect` | 声明了集群不支持的 `answer` |
| `explicit_allowlist_required` | 服务没有声明 `execution_v1`，而部署提供了能力快照、设置了 `require_execution_v1` 或配置了跨包 `dependencies` |

离线回放由 Host 直接提供：`devdesk-host --role preflight --replay HISTORY.json` 读取保存的请求历史，用当前规则重算每一步并与历史比较，不调用处理器、模型或工具。用法见[日常运维](../runtime/operations.md#排查请求)。CLI 不转发该参数。

目标配置的完整字段见[发布与升级](../runtime/releases.md)。

### 2.6 `dev`

`dev --url` 依次测试、构建、审阅、安装并激活，成功后输出新的 `epoch`。`--watch` 在文件变化后重复这一过程。它面向本机开发 Host，不能用于集群。

## 3. 领域模型与配置型包

### 能力发现与领域模型

`discover` 默认读取 SDK 自带的快照，`--url` 对照目标 Host，`--catalog` 使用离线文件。输出含处理器所属层、扩展、运行前置条件、RPC 的访问类型与作用域，以及已发布工具的输入输出 Schema。旧快照缺少的详情标为 `null`。

可以把输出保存成文件，在 `compile-model`、`compile-rules`、`build-report`、`build`、`check` 或 `test` 后加 `--capabilities FILE --capabilities-sha256 HASH`。摘要须由目标环境另行确认。未启用或未发布的修订不会回退到本机工具。安装、项目授权和会话权限仍由 Host 判定，见[能力协商](kernel-sdk.md#3-capabilities-能力快照与协商规则)。

`compile-model` 读取符合[领域模型 v1 Schema](../../schemas/domain-model-v1.schema.json)的 JSON，生成角色、实体与关系、交付及 Spec、工具流程和人工确认。同一输入与 SDK 得到相同结果。修改已有语义时，同时递增模型源修订和包版本。

```bash
devdesk-domain compile-model editorial.json --out editorial
devdesk-domain check editorial
devdesk-domain build editorial --out editorial.zip
```

- `entry.workflow`、`entry.mode` 和实体的 `workflows` 生成 Standard 与默认启动配置，`submissions` 把结果端口映射到输出实体。
- `role_profiles` 选择岗位模型与 Harness，`tools` 引用 `bindings` 中确切的工具修订。缺少引用或能力时报告位置。
- 步骤用 `after`、`arguments`、`when` 表达依赖、输入和条件。`content_checks` 要求引用实际输入，输出 `approve`、`summary` 与 `checks`。`evidence` 逐字段对照字面值或根输入。
- `goal: true` 额外生成由 `agent_auto` 规划的业务目标页。固定流程的门禁只约束该流程，要约束自动规划需传入已确认的 `rule_handoff`。
- 定制源码目录时，写出前调用 `refreshCatalogDigest(files)` 同步来源摘要。

[制版校核示例](../../tests/fixtures/domain-models/production.json)包含岗位、Skill、人工审核和纯 Worker。

### 交互服务的补问、送审和交付

从[寄送单模型](../../tests/fixtures/domain-models/dispatch-review.json)开始。它只收集样品编号和站点。漏填站点时由申请人补充，服务生成待签 JSON 文件，签署人按同一份稿件作决定。批准后交付原文件，拒绝后该单终止。已取消或拒绝的请求必须用新业务键重提。

在仓库根目录执行下列命令。使用发行归档时将 `cli` 指向解包后的 `cli/devdesk-domain.mjs`，把模型参数改为本地文件。

```sh
d=$(mktemp -d)
cli=sdk/domain/cli/devdesk-domain.mjs
node "$cli" compile-model tests/fixtures/domain-models/dispatch-review.json --out "$d/source"
node "$cli" test "$d/source"
node "$cli" build "$d/source" --out "$d/dispatch.zip"
node "$cli" service-page "$d/source"
```

`kind: "service"` 的直接交付仍使用 `modes: ["none"]`。需要上述流程时选择 `["interactive"]`，配置 `file` 和 `review`。只支持以下明确的约定。

- `field` 是可省略、映射到结果的文本字段。`example` 包含它的有效值。处理器只在缺值时显示 `question`，签署时显示 `signoff` 与送审稿的映射结果。只把允许向签署人提供的字段放入 `mapping`。
- `exits.supplement` 为 `["confirm"]`，`exits.signoff` 为 `["approve", "reject"]`。取消走平台的 `service.cancel`。需要额外阶段、多个签署人、外部副作用或自定义拒绝路径时使用 v3 服务处理器和独立判例。
- 编译输出中的 `services/prepare/fixtures/review.json` 列出阶段、出口和样例回执。测试分别回放源码与链接后处理器。回执是本地示例，不能用来替代正式签署。
- 实际安装前按[目标预检](#25-preflight)在最终制品上核对摘要、执行权限、`quorum:1` 与角色动作。开发 Host 从部署方指定的 `DEVDESK_EXECUTION_PROFILE` 读取授权。清单仅描述需求，授权须独立核定。部署后通过 `service-page` 输出的工作台地址选择项目并提交。

### 采用、更新与切回

先按签名和安装流程激活生成包并建立项目。以下命令面向没有预置流程的目标团队，已采用 Standard 的项目使用规范采用预演。

```bash
devdesk-domain select-model team --project "$PROJECT" --url "$HOST" > preview.json
devdesk-domain select-model team --project "$PROJECT" --url "$HOST" --approve "$REVIEWED_DIGEST" > adopted.json
devdesk-domain compile-model revised.json --base-model team/.model.json --project "$PROJECT" --url "$HOST" --out candidate
devdesk-domain test candidate
devdesk-domain build candidate --out candidate.zip
```

- 编译器读取项目已采用的 Agent、Capability 与 Skill 修订，基线必须与活动包对应。双方都改了同一项、改变签核门禁或删除项目时，输出冲突路径、差异和摘要。
- 用 `--decisions decisions.json` 逐项裁决，文件按路径映射到 `{"digest":"原差异摘要","choose":"team","reason":"…"}`，`choose` 也可取 `incoming`。
- `--adopted-model FILE` 代替项目读取，只用于离线演练。
- 激活候选包后重新预演、核对 `preview_digest` 再采用，并保存新的采用回执。`--rollback 回执文件` 预演切回上一选择，同样用 `--approve` 提交。切回保留在途记录、原交付和外部效果。

`.model.json`、`.model-merge.json` 和 `.discussion-rules.json` 留在编译目录，不进入 ZIP，应按原项目的材料权限保存。

### 单一登记业务的直接装配

对单个固定流程、标量字段和实体结果的模型，`--record-workbench` 生成总览、登记表单和分页记录。它与自定义 `--workbench` 互斥。

```bash
node sdk/domain/cli/devdesk-domain.mjs compile-model tests/fixtures/domain-models/intake-register.json --out /tmp/incoming-register --record-workbench
(cd /tmp/incoming-register && ./build.sh)
```

### 团队型包的声明、生成和检查

SDK 在构建时读取 `domain.json.workbench` 装配页面。它必须有唯一的 `web.react` 首页、有效导出和明确的 `requires.rpc`，构建不会替包授予权限。可选页面为 `components`、`actors`、`workflows`、`projects`、`execution`、`discussion`、`improvement`、`requests`、`history`、`settings`。首页自带工作列表时，用 `detailPages: ["execution"]` 声明执行详情从首页进入。项目设置中选择 Standard 与入口 Workflow 需要声明 `query.project_standard_preview`，未声明时只读。

```sh
out=$(mktemp -d)
definition=tests/fixtures/domain-teams/production.json
node sdk/domain/cli/devdesk-domain.mjs check-team "$definition"
node sdk/domain/cli/devdesk-domain.mjs compile-model tests/fixtures/domain-models/production.json \
  --definition "$definition" --workbench tests/fixtures/domain-teams/production-workbench.json \
  --out "$out/src"
node sdk/domain/cli/devdesk-domain.mjs build "$out/src" --out "$out/production.zip"
node sdk/domain/cli/devdesk-domain.mjs check-team "$definition" --package "$out/production.zip"
```

- `check-team` 接受结构化定义或含 `blueprint` 的已解决交付，输出摘要、实现分组和引用检查。`--before FILE` 对比早期修订。文件本身不能证明真人已签署。
- `compile-model --definition` 逐项核对定义，结果写入本地 `.team-check.json`。已有项目用 `--base-model` 处理差异。
- 签署时尚无引用的条目，用 `--implementation FILE` 传入 `{"definition_sha256":"…","refs":{"D06.reader":["example.reader:1"]}}`。清单不能替换已签的精确修订。
- `check-team FILE --package ZIP --url HOST --project ID` 对照激活制品、项目选择和 Host 能力，`--execution ID[,ID…]` 核对已完成流程的执行器与输入输出。
- `--intake-project ID --root ID` 读取接入项目的签署状态，`--engineering-project ID` 与 `--platform-project ID` 输出关联记录，`--change FILE` 生成变更草案。这些命令不提交委托，也不修改项目。

### 已有领域包新增业务

先在接入包选择目标，核对基线和业务边界。原包需在 `domain.json.workbench.source` 公开 `repository`、完整的 `commit`、`package_path` 和 `engineering`，如有已签署的公开定义，另提供 `blueprint` 与 `confirmation`。这些内容随 ZIP 分发，不要放入内部材料或凭据。

```sh
devdesk-domain merge-team base.json --patch changes.json --current latest.json
devdesk-domain extend-team production --patch addition.json --baseline-package production.zip --out candidate
devdesk-domain build candidate --out candidate.zip
devdesk-domain check-team confirmed.json --package candidate.zip --baseline-package production.zip
```

1. `merge-team` 按稳定编号合并。增量含 `domain`、`base_revision`、`items` 和允许修改的 `change`，省略的条目保留。双方改同一项或丢失引用时输出 `conflicts` 并返回非零状态。
2. `extend-team` 在原仓库旁创建副本，跳过 Git 元数据、构建目录、本地环境文件和依赖。原源码须与基线 ZIP 对应。`files` 只允许新增 `ui/web/` 页面，v3 包的源码用 `modules` 提交 `services/<短名>/src/*.mjs`，只限本次列出的服务。可选的 `catalog`、`entities`、`role_agent_bindings`、`standard_ref` 用于新增配置、对象和默认绑定。
3. 发布前为新提交提供对应的 `source` 并签名。新处理器、权限变化或数据迁移需要另行开发和试装。

`addition.json` 的最小形式如下。页面模块 `ui/web/proof.mjs` 导出 `Proof`，接收 `businessId` 和 `workflowRefs`。

```json
{
  "domain": "production",
  "digest": "原包 ZIP 的 64 位 SHA-256",
  "version": "1.1.0",
  "business": {
    "id": "proof",
    "label": "审校登记",
    "entry": "ui/web/proof.mjs",
    "export": "Proof",
    "workflows": ["production.print:1"]
  },
  "files": ["ui/web/proof.mjs"]
}
```

### 领域包首页与业务标签

- 纯服务包用 `businesses[].services` 登记公开服务及版本，不声明业务 `entry` 或顶层 `ui`。Web Core 在包名下列出服务，包名打开服务总览。
- 含专用工作台的包，SDK 把 `web.react` 首页装配为「业务总览」，每项业务对应一个标签。源码没有 `workbench` 时，原首页成为标识为 `overview` 的首项业务。`tab=<业务标识>` 直接打开对应业务。
- 「添加新业务」跳转到已启用的领域接入包，并携带来源领域。
- `workbench.businessLayout` 可指定 `label` 和首页组件的导出名 `export`，由该组件复用 `BusinessDirectory`。自带完整导航的包设置 `workbench: false`，采用专用首页的包设置 `workbench.businessLayout: false`。
- 启用 `settings` 页后，`"projectSettings": {"export": "ProjectPreferences"}` 把首页模块导出的组件显示在团队设置上方。组件通过 `useDomain()` 读取项目与代次，用已声明的 RPC 保存并回读。
- `workbench.businesses` 的第一项对应原首页，不重复写 `entry` 与 `export`。`workbench.upgrade` 用 `digest` 和 `business` 指明基线 ZIP 与新增业务，变更基线后必须重新比对。
- 单日选择框默认取浏览器当天日期。自定义页面从 `/assets/devdesk-ui.mjs` 导入 `localDateInputValue` 初始化，已有记录和用户改过的值优先。

## 4. 隔离试装

配置型定义由[领域试装器](../../sdk/domain/lib/materials/domain_trial.py)按 `verification` 执行，需要 `workflow_ref`、`input_type`、`output_type`、`result_fields` 和 `cases`。每例含 `kind`、`input`、`expected`、`reason`。正例和独立留样比对实际值，反例必须按指定原因拒绝且没有结果。原业务回归用 `entry` 指定原规范。正式入口由 Agent 调度时另需 `trial_entry`。文件输入写 `{"$file":{"name":"…","content_base64":"…","sha256":"…"}}`，预期写 `{"$sha256":"…"}`。示例见 [`domain_trial.py`](../../tests/entrypoints/domain_trial.py)。

### 领域服务的隔离试装

`verification.kind` 为 `service` 时由[服务试装器](../../sdk/domain/lib/materials/service_trial.py)执行。

- 结果字段逐字比较。文件可写 `{"$sha256":"…"}`，内容可预知的工作簿写 `{"$workbook":{"sheets":[{"name":"…","columns":["…"],"rows":[["…",1]],"start":"A1"}]}}`，试装器下载正式文件并逐格核对。`start` 缺省为 `A1`，日期写 `{"date":"2026-01-02"}`，没有签署的工作表不核对。`$workbook` 只用于 `cases`。
- 没有签 `$workbook` 时，`workbooks[].signed_table` 说明成品是否重复了已签结果表，只供复核参考。
- 第一条进入交互的正例会在等待作答时重启隔离 Host，同一请求必须恢复并完成。声明了跨请求状态的服务，办结后再重启核对一次。
- 公开用例全部通过后，[service_scenarios.py](../../sdk/domain/lib/materials/service_scenarios.py) 在同一个隔离 Host 里自动运行[平台场景](../design/service-package-acceptance.md#平台场景)：再次办理、三个时点的取消、文件无法保存、识别引擎没有应答、他人访问、伪装的文件、损坏的图片和契约没有列出的文件类型。结论写入 `trial.scenarios`，不通过的项目不会中断试装，由 Host 按 `owner` 决定退回还是重试。只有留验的试装不运行。
- `verification.quality_policy` 只用于 `holdout`。表中带置信度的格与已签值不等时，若列入标记、`pending`、待确认列表，或置信度为空、不高于 `ui.result.threshold`，算已提示，否则算未提示的错误。缺少或多出的行全部算未提示的错误。没有置信度的格和表外字段须逐字相等。汇总写入 `trial.quality`。
- 外部依赖不可用时不等平台自动重试，直接以 `dependency_unavailable`、`trial_transport` 或 `trial_unavailable` 结束，反例也不例外。恢复后重试，不算交付缺陷。
- 单条用例没有总时限，请求长时间没有变化才判为超时。

### 隔离试装的 Host 设置

| 设置 | 含义 |
|---|---|
| `DEVDESK_TRIAL_WEB_ROOT` | 网页源码目录的绝对路径，已执行 `npm ci` |
| `DEVDESK_TRIAL_BROWSER_BIN` | Chromium 可执行文件的绝对路径 |

两项都要设置，由 Host 传给试装器，领域包和用例不能指定。`scripts/dev/run-host.py` 在两项都未设置时填入当前仓库的 `web/` 和 Playwright 的 Chromium。没有设置时，页面核对结论为“未验证”。

## 5. `usage-index.mjs`

该命令计算 `spec`、`skill`、`tool`、`delivery_type` 的反向引用和 `workflow` 端口映射，内核检查脚本与领域打包共用同一实现。

```bash
node sdk/domain/cli/usage-index.mjs kernel/core           # 打印索引
node sdk/domain/cli/usage-index.mjs --check kernel/core   # 过期时退出 1
node sdk/domain/cli/usage-index.mjs --write kernel/core   # 写回 manifest.json 指定的 usage_index
cat sources.json | node sdk/domain/cli/usage-index.mjs --stdin
```

## 6. 环境变量、SDK 查找与退出码

| 变量 | 作用 | 默认值 |
|---|---|---|
| `DEVDESK_SDK` | 包含 `catalog.json` 的 SDK 根目录 | 按下述顺序查找 |
| `DEVDESK_SDK_HOST` | `preflight` 使用的 `devdesk-host`，`package.sh sdk` 也用它生成能力快照 | 未设置 |
| `DEVDESK_PYTHON` | 运行 Schema 校验器的 Python | `python3` |
| `DEVDESK_VERIFY_ACCESS_TOKEN` | 连接 Host 的密钥，远程 Host 必须设置 | 未设置，本机 Host 读取密钥文件 |
| `DEVDESK_VERIFY_BOOTSTRAP_FILE` | 本机 Host 的连接密钥文件 | `~/.devdesk-host-auth/<端口>.token` |
| `TEMPDIR`、`TMPDIR` | Schema 校验临时目录，前者优先 | `/tmp` |

SDK 按 `--sdk`、`DEVDESK_SDK`、CLI 所在的 SDK 根目录、当前目录的顺序，取第一个包含 `catalog.json` 的目录。`schemas/`、`kernel/` 和引导模块在该目录或向上两层内查找。

| 工具 | 退出码 | 含义 |
|---|---|---|
| `devdesk-domain` | `0` / `1` | 成功 / 校验失败、参数错误、网络错误或异常 |
| `usage-index.mjs` | `0` / `1` / `2` | 成功或索引最新 / 索引过期或异常 / 缺少目录参数 |

## 相关文档

- [SDK 总览](README.md) · [内核 SDK 契约](kernel-sdk.md)
- [上手指南](../onboard/README.md) · [发布与升级](../runtime/releases.md)
