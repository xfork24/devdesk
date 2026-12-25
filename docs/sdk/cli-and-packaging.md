# CLI 与打包参考

`@devdesk/domain-sdk` 提供两个命令行入口：`devdesk-domain`（领域包脚手架、校验、打包与远端能力核对）和 `usage-index.mjs`（配置目录反向引用索引计算与校验）。

## 1. `devdesk-domain` 命令总览

入口脚本为 `sdk/domain/cli/devdesk-domain.mjs`（npm bin 名为 `devdesk-domain`）：

```bash
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" <command> [options]
```

| 子命令 | 语法 | 作用 |
|---|---|---|
| `init` | `devdesk-domain init <id> [DIR] [--layout v2\|v3] [--runtime mjs\|wasm]` | 从基础模板生成包结构 v3 的领域包；`--layout v2` 或 `--runtime wasm` 生成单文件 worker 的旧结构 |
| `add-service` | `devdesk-domain add-service <服务短名> [DIR] [--business B] [--title T] [--shared a,b]` | 生成 `services/<服务短名>/` 骨架并登记处理器和业务 |
| `add-shared` | `devdesk-domain add-shared <库名> [DIR]` | 生成 `shared/<库名>/` 骨架 |
| `template upgrade` | `devdesk-domain template upgrade [DIR]` | 整份覆盖托管文件并显示差异，不合并本地改动 |
| `template refresh-sdk` | `devdesk-domain template refresh-sdk` | 维护者用：改动模板或规则后刷新 SDK 内置模板 |
| `rules` | `devdesk-domain rules [--check FILE \| --write FILE]` | 输出编写规则（SDK 是唯一来源）；`--write` 刷新文件里的规则区块 |
| `ci` | `devdesk-domain ci [DIR] [--baseline ZIP\|DIR] [--changed a,b] [--out FILE]` | 依次 check、test、build，打印每个服务的两个摘要；给基线时做 R10 对比 |
| `digests` | `devdesk-domain digests [DIR\|ZIP] [--baseline ZIP\|DIR]` | 只打印每个服务的契约摘要、代码摘要和与基线的对比 |
| `migrate` | `devdesk-domain migrate --to v3 [DIR]` | 把单文件 worker 的旧包拆成包结构 v3，并写迁移报告 |
| `service-page` | `devdesk-domain service-page [DIR] [--service ID]` | 输出服务在平台上的页面链接 |
| `check` | `devdesk-domain check [DIR] [--write] [--sdk DIR] [--asset DIR:PREFIX ...] [--no-ui]` | 装配并校验领域包。`--write` 可刷新引用索引 |
| `test` | `devdesk-domain test [DIR] [--sdk DIR]` | 逐个模块（v3 为链接后的单文件）验证 Worker 的 `describe` 响应，并运行 `tests/`、`services/*/tests/`、`shared/*/tests/` 下的 `*.test.mjs` |
| `build` | `devdesk-domain build [DIR] [--out FILE] [--sdk DIR] [--asset DIR:PREFIX ...] [--no-ui] [--sign-key PEM] [--key-id ID] [--publisher NAME]` | 执行完整 `check` 后写出确定性 ZIP 归档，给出私钥时同时签名 |
| `keygen` | `devdesk-domain keygen [--out-private FILE] [--out-public FILE]` | 生成 Ed25519 发布者密钥对，默认写入当前目录的 `publisher.ed25519.pem` 和 `publisher.ed25519.pub` |
| `sign` | `devdesk-domain sign ZIP --key PEM [--out FILE] [--key-id ID] [--publisher NAME]` | 签名已有领域 ZIP，省略 `--out` 时覆盖原文件 |
| `dev` | `devdesk-domain dev [DIR] [--url HOST] [--watch]` | 校验、测试和构建，指定 Host 时推送开发更新 |
| `verify` | `devdesk-domain verify [DIR\|ZIP] [--url HOST] [--public-key B64]` | 核对 ZIP 签名或对照目标 Host 检查包的格式、协议与依赖 |
| `discover` | `devdesk-domain discover [--url HOST \| --catalog FILE] [--sdk DIR]` | 输出 Host 能力、可用工具及其输入输出契约的 JSON |
| `merge-team` | `devdesk-domain merge-team BASE --patch FILE [--current FILE]` | 预览既有定义与业务增量的合并和冲突 |
| `extend-team` | `devdesk-domain extend-team SOURCE --patch FILE --baseline-package ZIP --out DIR` | 保留原有目录并将新增业务装配到独立的源码副本 |
| `check-team` | `devdesk-domain check-team FILE [--package DIR\|ZIP]` | 核对结构化定义、工程分组、制品与可选的项目和执行证据 |
| `compile-model` | `devdesk-domain compile-model MODEL --out DIR [--sdk DIR]` | 校验领域模型并将配置源写到新的领域包源码目录 |
| `process-materials` | `devdesk-domain process-materials REQUEST.json` | 本地分析材料、编译、试算或制表。支持路径的模式只供本机调试 |
| `build-report` | `devdesk-domain build-report PLAN.json --out FILE.zip [--manifest FILE.json] [--source-dir DIR] [--sign-key PEM] [--previous-archive ZIP]` | 校验[双表日报规则](grouped-reports.md)、生成可启动的领域包、执行契约测试并构建归档。增量构建可保留项目所用的旧版规范和流程 |
| `compile-rules` | `devdesk-domain compile-rules SESSION --project ID --digest HASH --url HOST --out DIR` | 读取同范围内最新已确认的规则。全局讨论用 `--global` 取代 `--project ID` |
| `joint-start`、`joint-report` | `devdesk-domain joint-start FILE --url HOST`、`devdesk-domain joint-report FILE --url HOST` | 联合交付中启动本方工作、导出本方对账数据，见[双域演练](../onboard/business-pair.md) |
| `joint-compare` | `devdesk-domain joint-compare LEFT RIGHT` | 核对两方导出的对账数据 |
| `select-model` | `devdesk-domain select-model DIR --project ID --url HOST [--approve HASH] [--rollback FILE]` | 预演或按摘要采用目标团队。回退使用上次采用回执 |

### 能力发现与领域模型

可以把 `discover` 的 JSON 保存到文件，并在 `compile-model`、`compile-rules`、`build-report`、`build`、`check` 或 `test` 后加 `--capabilities FILE --capabilities-sha256 HASH`。传入由目标环境另行确认的 `capabilities_sha256`。导入会核对来源、格式、协议、扩展版本、已登记的处理器和工具契约。未启用或未发布的修订不会自动回退到本机工具。摘要证明内容与批准版本一致，项目授权、运行依赖和实际是否可执行还需通过 Host 启动和试装验证。

生成器通过 `entry.workflow`、`entry.mode` 和实体上的 `workflows` 产生 Standard 及默认启动配置。实体的 `submissions` 把结果端口映射到输出实体及归属关系。`role_profiles` 选择岗位模型与 Harness，并以 `tools` 引用 `bindings` 中已有的确切 Tool。定制源码目录时，在最终写出前调用 `refreshCatalogDigest(files)` 以同步来源摘要和生成测试。目录摘要将无序枚举排序，`--describe` 的额外诊断仅进入能力快照摘要。

`discover` 默认读取 SDK 自带的快照。使用 `--url` 可对照目标 Host，使用 `--catalog` 可固定离线输入。新 Host 在 `/capabilities?detail=1` 与 `capabilities --describe` 上提供版本化的详情，包含处理器所属层、扩展、运行前置条件和 RPC 的访问类型、作用域及版本前置条件。SDK 增加已发布工具修订的输入输出 Schema，并以所选 Host 的实际处理器登记标记可用性。旧快照仍可使用，详情标为 `null`。安装、包声明、项目启用和会话权限仍由各自的 Host 接口判定。 [能力协商](kernel-sdk.md#3-capabilities-能力快照与协商规则)

`compile-model` 消费 [领域模型 v1 Schema](../../schemas/domain-model-v1.schema.json) 所描述的 JSON，可生成角色、实体与关系、交付及其 Spec、平台工具流程和人工确认要求。业务动作通过 `bindings` 解析到确切的工具源修订。缺少引用或能力时报告发生的位置。同一输入与 SDK 下可重复生成相同的配置。修改已有语义时同时递增模型的源修订和包版本，保持历史执行可读。

```bash
devdesk-domain compile-model editorial.json --out editorial
devdesk-domain check editorial
devdesk-domain build editorial --out editorial.zip
```

[制版校核示例](../../tests/fixtures/domain-models/production.json)包含岗位、Skill、人工审核和纯 Worker。`goal: true` 额外生成独立业务目标页，按当前项目岗位和权限由 `agent_auto` 规划。固定流程的门禁只约束该流程。需要对全自动规划施加讨论规则时，请传递原项目已确认的 `rule_handoff`，首次计划和运行中修订均核对原义务。已指定项目岗位修订的规则不能改绑后重新发布。

生成的业务主管配备执行详情读取、原执行结果核对和等待步骤补件工具，可将平台返回的确切材料引用转交原执行。恢复继续使用该步骤的原版本与权限，业务决定沿用签核门禁。已有团队需通过配置采用相应主管修订，历史执行保留原绑定。

步骤用 `after`、`arguments` 和 `when` 表达依赖、输入和条件，字段选择限已声明的顶层字段。`content_checks` 要求引用实际输入，输出 `approve`、`summary` 和 `checks` 报告。`evidence` 可以逐字段对照字面值或根输入。Host 在签署和完成前将封存回执交给生成的领域验收器。Worker 不持有外部写入权限。外部回执须来自已绑定的平台操作。生成器在临时目录完成配置和闭包校验，再发布到新的输出目录。

### 采用、更新与切回

先按正常签名和安装流程激活生成包并建立项目。以下命令面向无预置流程的目标团队。采用已有 Standard 的项目继续使用规范采用预演。

```bash
devdesk-domain select-model team --project "$PROJECT" --url "$HOST" > preview.json
devdesk-domain select-model team --project "$PROJECT" --url "$HOST" --approve "$REVIEWED_DIGEST" > adopted.json
devdesk-domain compile-model revised.json --base-model team/.model.json --project "$PROJECT" --url "$HOST" --out candidate
devdesk-domain test candidate
devdesk-domain build candidate --out candidate.zip
```

编译器读取项目已采用的确切 Agent、Capability 与 Skill 修订。基线必须与活动包对应。相同来源的 Skill 正文改进可保留。角色集合、工具授权、模型或 Skill 集合变化需要在原配置入口核对。双方都改了同一项、改变签核门禁或删除项目时，命令输出冲突路径、差异和摘要。可通过 `--decisions decisions.json` 提供逐项裁决，文件按路径映射到 `{"digest":"原差异摘要","choose":"team","reason":"保留已采用的校核要求"}`。`choose` 也可以取 `incoming`。离线演练用 `--adopted-model FILE` 代替项目读取，不能据此覆盖已有项目选择。

签署并激活候选包后，对 `candidate` 重复预演、核对 `preview_digest` 及采用，保存新的采用回执。加 `--rollback 新的采用回执文件` 可预演切回上一选择，并用新的 `--approve` 摘要提交。提交前复核包、活动代次和项目版本，提交后读回岗位绑定。切回生成新的项目选择记录，保留在途记录、原交付和外部效果。外部补偿需另行决定。

`.model.json`、`.model-merge.json` 和 `.discussion-rules.json` 保留在编译目录，不进入 ZIP。请按原项目的材料权限保存。包内 `configurations/defaults.json` 记录来源摘要和变更路径。包摘要、激活和采用回执分别由 Host 返回。

### 单一登记业务的直接装配

对单个固定流程、标量字段和实体结果的模型，可用 `--record-workbench` 生成业务总览、登记表单和分页记录。表单根据输入实体字段生成。复杂交互、定制适配器及已有工程的增量交给领域仓库实现。该选项与自定义 `--workbench` 互斥。

```bash
node sdk/domain/cli/devdesk-domain.mjs compile-model tests/fixtures/domain-models/intake-register.json --out /tmp/incoming-register --record-workbench
(cd /tmp/incoming-register && ./build.sh)
```

[隔离试装](../../sdk/domain/lib/materials/domain_trial.py)读取定义的 `verification`。提供正式 `workflow_ref`、`input_type`、`output_type`、`result_fields` 和 `cases`。每例包含 `kind`、`input`、`expected` 和 `reason`。正例和独立留样比对实际值，反例必须按指定原因拒绝且没有结果。原业务回归可用 `entry` 指定原规范、工作流、输入输出及核验字段。正式入口由 Agent 调度时，另需声明 `trial_entry`，包含固定试装用的 `standard_ref`、`workflow_ref`、`input_type` 和 `output_type`，保留正式项目的调度配置。文件输入用 `{"$file":{"name":"…","content_base64":"…","sha256":"…"}}`，文件预期用 `{"$sha256":"…"}`。平台从隔离项目回读实际字节核验并封存。参阅[登记示例和反例](../../tests/entrypoints/domain_trial.py)。

### 领域服务的隔离试装

服务类定义（`verification.kind = "service"`）由[服务试装器](../../sdk/domain/lib/materials/service_trial.py)执行：

- **结果字段**逐字比较。文件字段可以写 `{"$sha256":"…"}`。成品是工作簿且内容可以预知时，写 `{"$workbook":{"sheets":[{"name":"…","columns":["…"],"rows":[["…",1]],"start":"A1"}]}}`，试装器下载正式文件，逐格核对表头、列顺序、行数、行顺序、值和类型。日期写 `{"date":"2026-01-02"}`，`start` 缺省为 `A1`，没有签署的工作表不核对。`$workbook` 只用于 `cases`，首单 `first` 用 `$sha256` 或省略。
- 没有签 `$workbook` 时，试装记录的 `workbooks[].signed_table` 说明成品是否重复了已签结果表，供复核参考，不影响结论。写表操作自己的声明只能证明平台照写，不能证明写对了。
- **重启**：第一条走到交互的正例在等待作答时重启隔离 Host，同一个请求必须原样恢复并继续完成。声明了跨请求状态的服务，另在办结后重启并核对原结果。
- **留验质量政策**：`verification.quality_policy` 存在时，只对 `holdout` 用例按政策判定。结果表中带置信度的格计为一个字段，与已签值相等为命中。不相等的格若列在该行的标记列表、`pending` 或交互的待确认列表里，或置信度为空、不高于 `ui.result.threshold`，算已提示，否则算未提示的错误。缺少或多出的行，其字段全部算未提示的错误。结果表里没有置信度的格，以及表以外的已签字段，仍须逐字相等。汇总写入 `trial.quality`：`policy`、`samples`、`fields`、`matched`、`accuracy`、`unflagged_errors`、`passed`。
- **技术失败**：外部依赖不可用时，试装以该错误码结束（`dependency_unavailable`、`trial_transport`、`trial_unavailable`），反例也不例外。恢复依赖后重试，不算交付缺陷。
- **时限**：单条用例没有总时限，请求长时间没有任何变化才判为超时。试装器定期向 Host 报告进展，Host 的时限从最近一次进展算起。

### 隔离试装的 Host 设置

| 设置 | 含义 |
|---|---|
| `DEVDESK_TRIAL_WEB_ROOT` | 网页源码目录的绝对路径，已执行 `npm ci` |
| `DEVDESK_TRIAL_BROWSER_BIN` | Chromium 可执行文件的绝对路径 |

两项都要设置，由 Host 传给试装器，领域包和用例不能指定。开发启动脚本 `scripts/dev/run-host.py` 在两项都没有设置时，填入当前仓库的 `web/` 和 Playwright 的 Chromium。其他方式启动的 Host 由操作者设置。没有设置时页面核对结论为“未验证”。

## 2. 子命令详解

### 2.0 包结构 v3、基础模板与托管文件

`init` 默认从 SDK 内置模板 `sdk/domain/templates/package-v3/` 生成仓库。模板只放必须存在于仓库里的东西，构建、边界检查、R10 摘要和测试夹具的逻辑都在 SDK：

| 文件 | 性质 | 作用 |
|---|---|---|
| `domain.json` | 骨架，只写一次 | 包 id、version 和 `template`（`{ id, version }`，只在源码里，不进清单） |
| `package.json` | 托管 | 固定 SDK 版本；`scripts` 只调用 `devdesk-domain`；`imports` 把 `#shared/<库>` 映射到 `shared/<库>/src/index.mjs` |
| `build.sh` | 托管 | `./build.sh [build\|ci\|check\|test]`，找到 SDK 后调用同名子命令，结束时调用可选的 `build.local.sh` |
| `.devdesk/ci/sdk.tar.gz` 和 `sdk.tar.gz.sha256` | 随模板升级 | 构建脚本先校验归档，再解压到临时目录，两者均不进入服务包 |
| `BUILD.md` | 只写一次 | 本地构建、依赖及离线构建说明 |
| `.github/workflows/devdesk.yml` | 托管 | CI 只运行 `./build.sh ci` |
| `tests/package.test.mjs` | 托管 | 包级测试入口：用 `@devdesk/domain-sdk/testing` 回放每个服务的 `fixtures/*.json`，源码和链接后的单文件各跑一遍 |
| `AGENTS.md` | 托管 | 由 SDK 规则生成的编写规则区块；本地补充写在 `AGENTS.local.md` |
| `.devdesk/template.json` | 记录 | 模板 id、版本、SDK 版本和每个托管文件的 SHA-256 |

- `check` 发现托管文件被本地改过或缺失就失败，并指出扩展点（`build.local.sh`、`AGENTS.local.md`）。
- `template upgrade` 整份覆盖托管文件并显示 `diff -u` 差异，同时更新记录和 `domain.json` 的 `template`。不做三方合并。
- 示例服务、共享库不放进模板，用 `add-service`、`add-shared` 按需生成。`add-service` 生成 `service.json`、`src/handler.mjs`、`fixtures/ok.json` 与 `fixtures/empty.json`、`tests/handler.test.mjs` 和 `CHANGELOG.md`，并在 `domain.json` 登记 `runtime.handlers.<id>.process.entry` 和业务。
- 模板的托管文件与包 id 无关，所以哈希固定。领域接入新建 GitHub 仓库时，Host 把同一份模板作为首个提交写入（`engineering-adapters` 内嵌 `sdk/domain/templates/package-v3/`，仓库名作为临时包 id）。改了模板或规则后，维护者运行 `devdesk-domain template refresh-sdk` 刷新模板目录里的 `AGENTS.md` 和 `.devdesk/template.json`，然后运行 `./scripts/release/package.sh sdk-template` 刷新构建 SDK 和校验文件。将这两个文件一同提交。SDK 测试和 Rust 测试会核对模板和建仓内容。

领域接入或修改服务时，平台在合入前核对候选分支的 `push` 和 `pull_request` 两次 GitHub Actions。合入后，平台按目标分支和实际合入 SHA 再核对一次 `push`。每次都要求托管工作流 `.github/workflows/devdesk.yml` 和本次运行的 `ci` 作业成功。发布凭据需要 Actions 读取权限。仓库的其他分支保护规则继续生效。

运行排队或执行期间，流程等待原提交的结果。合入前 CI 失败可在 GitHub 重跑后重试原步骤。目标分支 CI 失败会暂停交付，重跑成功后核对原合入并继续同步。复用历史成果也会核对目标提交。首次建仓可单独提交模板，每次申请在主干合入一个业务提交。

克隆 v3 仓库后，使用 Bash、Node.js 24+ 和 Python 3.12+ 直接运行 `./build.sh`。若缺少 Python 校验依赖，脚本在临时虚拟环境中按锁定哈希安装，需要访问包索引或镜像。预装校验依赖后可离线运行。显式设置的 `DEVDESK_SDK` 优先。详见 [v3 构建说明](../../sdk/domain/templates/package-v3/BUILD.md)。

v3 的构建：

- `services/<服务短名>/service.json` 合并进清单 `services[]`；`uses`、`owns`、`limits` 只在源码里，不写进清单。
- `services/<服务短名>/src/handler.mjs` 连同私有模块和 `uses.shared` 声明的共享库链接成 `services/<服务短名>/handler.mjs`（ZIP 内）。链接器零依赖，逐字保留模块源码；支持的写法和边界规则见 `devdesk-domain rules` 第 2 节，违规时报 `文件:行号`。链接结果第三行记录各模块的源码摘要，R10 报告据此列出“共享库变更 → 受影响的服务”。
- 只在源码里的路径不进 ZIP：`shared/`、顶层 `tests/`、`package.json`、`AGENTS*.md`、`build.local.sh`，以及服务目录里的 `src/`、`tests/`、`fixtures/`、`service.json`、`CHANGELOG.md`。
- 每个处理器都有自己的 `entry` 且 `runtime.entry` 文件不存在时，SDK 写一个空的占位模块（Host 仍要求 `runtime.entry` 存在）。

`migrate --to v3` 按 `runtime.handlers` 拆分单文件 worker：只被一个服务用到的顶层声明搬进该服务的 `src/handler.mjs`，被多个服务用到的提取到 `shared/common/`，没有服务契约的处理器（扩展钩子）连同其依赖留在 `runtime.entry`。看不懂的写法（顶层有声明以外的语句等）把原 worker 原样放进 `shared/legacy/`，每个服务从中取自己的处理器，并在 `.devdesk/migration-v3.json` 记待拆。迁移后契约摘要不变，代码摘要按打包口径重算一次。

### 2.1 `init <id> [DIR] [--layout v2|v3] [--runtime mjs|wasm]`

默认（v3）见 2.0。下面是 `--layout v2` 与 `--runtime wasm` 的旧结构。

新建工程后，在 `domain.json` 所在目录运行 `./build.sh`。旧版工程自带 [构建说明](../../sdk/domain/lib/project/BUILD.md) 和忽略 `dist/` 的 `.gitignore`。初始化会保留已有脚本、说明和忽略规则。`compile-model`、`compile-rules` 和 `build-report --source-dir` 导出的源码也包含这些文件。

- **包 ID 校验**：`<id>` 必须匹配 `^[A-Za-z0-9][A-Za-z0-9._-]{0,139}$`。未传 `[DIR]` 时默认在当前工作目录下创建 `./<id>`；若目标目录已存在 `domain.json` 则报错中止。
- 两种骨架都包含 `domain.json` 和 `tests/handlers.test.mjs`。`<id>.ping` 接收空对象，返回 `{ "pong": "<id>.ping" }`。
- `--layout v2` 搭配默认的 `--runtime mjs` 生成 `runtime/worker.mjs`，导出 `handlers` 表。
- `--runtime wasm` 生成预编译的 `runtime/worker.wasm` 以及配套的 `Cargo.toml` 和 `src/lib.rs`。可以立即用 Node 24+ 和现有的 Python Schema 校验环境运行 `check`、`test` 和 `build`。Rust 源码、锁文件和 `target/` 目录由 `exclude` 保留在本地。

在生成的目录内修改 Rust 处理器后，用以下命令更新 WASM 入口。清单或处理器名称变更时一并更新 `domain.json` 和测试。

```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/devdesk_domain_worker.wasm runtime/worker.wasm
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" test .
```

### 2.2 `check [DIR] [--write] [--sdk DIR] [--asset DIR:PREFIX ...] [--no-ui]`

`[DIR]` 默认为当前目录 `.`。可选参数：

- `--write`：当校验全部通过且 `catalog/manifest.json` 声明了 `usage_index` 时，将最新计算出的反向引用索引写回对应文件（此时跳过“引用索引已过期”检查）。
- `--sdk DIR`：显式指定 SDK 目录。
- `--asset DIR:PREFIX`（可重复）：将外部构建目录 `DIR` 中的普通文件挂载到 ZIP 内的 `PREFIX` 路径下（与 `domain.json` 中 `assets` 数组叠加）。相对路径按领域包目录解析，不按当前工作目录；源目录本身会被排除出顶层遍历，避免重复收录。
- `--no-ui`：剥离顶层 `ui` 声明及包内 `ui/` 下的所有文件，用于生成或检查纯运行时（runtime-only）领域包。

校验成功后，CLI 按装配后的清单分别统计 L2 的 `runtime.handlers` 和自带 L3 的 `ui.targets`。使用 `--no-ui` 时前端目标为零。外部 L3 独立部署，不参与统计。处理器数量与公开的领域服务数量没有一一对应关系。

#### 校验阶段

`check`（以及 `build` 写入 ZIP 前）依次执行以下检查并汇总所有问题：

1. **目录装配与 `catalog/` 转换（`lib/package.mjs`）**：
   - 扫描包目录（跳过隐藏文件、`node_modules`、`__pycache__`、`catalog`、`schemas`、`domain.json`、`README.md`、`build.sh`、`BUILD.md`、`dist` 以及 `domain.json` 的 `exclude` 列表）。
   - 解析 `catalog/manifest.json`：校验源类型合法、路径无越界、源 `type` 与分类一致、无重复 `identity:revision`、无未收录的孤立文件；内联 `*_file` 正文并生成 `configurations/` 文件集合与实时引用索引。
   - 解析处理器 Schema 中的 `{"$file": "..."}` 相对引用，并自动推导 `requires.handlers` 与全量文件 SHA-256。
2. **格式与协议版本核对**：先于 Schema 校验核对包格式及协议版本。入口为 `.wasm` 时，检查装配后的模块存在、二进制有效、没有导入，并导出 ABI v1 要求的内存与函数。
3. **引用索引新鲜度核对**：若 `catalog/manifest.json` 声明了 `usage_index` 且未传 `--write`，逐字段比对磁盘上保存的索引与实时计算结果，不一致时提示运行 `devdesk-domain check --write`。
4. **JSON Schema 批量校验（`lib/validate.py`）**：启动单个 Python 进程离线调用 `jsonschema`，校验生成的 `manifest.json`（对照 `domain-package.schema.json`），以及当声明了 `entity_types` 时校验对象类型定义文件（对照 `domain-entity-types.schema.json`）。v3 的服务契约、工作流源和集成模板也分别按对应 Schema 校验。
5. **能力目录协商（`lib/sdk.mjs` `negotiate()`）**：对照 SDK 中的 `catalog.json` 逐项检查 `requires.handlers`、`requires.extensions` 与 `requires.rpc`。
6. **工具命名空间与扩展依赖核对（`toolProblems()`）**：遍历包发布的及工作流/能力引用的全部工具：
   - `implementation: "domain"`：要求 `qualified_name` 具备 `{id}.` 前缀且 `handler` 已在本包 `runtime.handlers` 注册。
   - `implementation: "platform"`：要求 `qualified_name` 存在于 `catalog.platform_handlers`；若归属某个扩展组且包声明了扩展组集合，要求已声明依赖该扩展组。
7. **CSS 样式前缀守卫（`styleProblems()`）**：当任一 `ui.targets[].styles` 非空时，要求必须声明 `ui.style_prefix`；剥离注释后解析顶层及 `@media`/`@supports`/`@container` 内一层的所有选择器，确认每个逗号分隔的选择器均包含 `.${style_prefix}[a-z0-9][a-z0-9-]*`。

### 2.3 `build [DIR] [--out FILE] [--sdk DIR] [--asset DIR:PREFIX ...] [--no-ui]`

先运行完整的 `check`，通过后调用 `lib/zip.mjs` 写入 ZIP。默认输出为仓库根目录下的 `dist/<id>-<version>.zip`。如果 Git 尚未跟踪 `domain.json`，则使用该文件旁的 `dist/`。显式传入 `--out FILE` 可以指定其他路径。

包根目录的 `build.sh`、`BUILD.md`、`.gitignore` 和 `dist/` 留在源码侧，重复打包不会收进旧 ZIP。需要发布的前端资源可通过 `assets` 或 `--asset` 显式映射。

#### 打包变换与确定性 ZIP 规则

- **`catalog/` → `configurations/` 转换**：
  - 源定义按原有子目录结构写入 `configurations/<subdir>/<identity>-v<revision>.json`。
  - 源定义 `data` 中以 `_file` 结尾的字段会被移除并内联为去掉 `_file` 后缀的同名字段；若引用的文件内容以 `{` 开头则解析为 JSON 对象内联，否则按 UTF-8 字符串内联。
  - 生成标准化的 `configurations/manifest.json`（固定指向 `defaults.json` 与 `usage.json`）、`configurations/defaults.json` 与实时计算出的 `configurations/usage.json`。
- **`{"$file": "..."}` 引用展开**：`runtime.handlers.<name>.{input_schema,output_schema}` 中任意层级的 `{"$file": "相对包根目录路径"}` 都会在生成 `manifest.json` 时展开为目标 JSON 内容。
- **`requires.handlers` 自动推导**：`adoptedHandlers()` 递归扫描包内所有源定义中的 `tool_ref`、`tools` 与 `tool_refs`，结合 SDK 携带的 `kernel/core`、`kernel/engineering` 工具表及本包工具定义，提取所有 `implementation === "platform"` 的 `qualified_name`，与 `domain.json` 手工声明的 `requires.handlers` 合并排序去重。
- **确定性 ZIP（`lib/zip.mjs`）**：
  - 无第三方依赖，仅用 Node 内置 `node:zlib`（`crc32`、`deflateRawSync`）。
  - 所有条目按 UTF-8 路径名升序写入，设置 UTF-8 标志位（`0x0800`）、Deflate 压缩等级 **9**，DOS 时间固定为 `00:00:00`（`0`）、日期固定为 **`1980-01-01`**（`0x21`）。同一输入在不同机器与时间打包均产出逐字节一致的 ZIP。

### 2.4 `verify [DIR|ZIP] [--url HOST] [--public-key B64] [--sdk DIR]`

传入 ZIP 时核对包内的 Ed25519 签名，未签名的 ZIP 会报错。`--public-key` 要求签名来自指定公钥，加 `--url` 则另向 Host 请求权限审阅。

传入目录时必须给出 `--url`，核对目标运行中的 Host 是否满足本领域包的全部运行前提。目录模式不接受 `--asset` 和 `--no-ui`，页面产物须已在包内或由 `domain.json` 的 `assets` 引入：

1. 使用本地 SDK 装配领域包以计算完整的 `manifest`（含自动推导的 `requires.handlers`）。
2. 向 `<host>/session` 发送 `POST` 请求建立会话（超时 15 秒，禁止重定向），以 `{"access_token": "..."}` 提交连接密钥。密钥依次取自 `DEVDESK_VERIFY_ACCESS_TOKEN`、`DEVDESK_VERIFY_BOOTSTRAP_FILE` 指向的文件和本机 Host 的默认密钥文件，后两者只用于回环地址。
3. 携返回的会话 Cookie 请求 `GET <host>/capabilities`。
4. 核对 `package_format`、`domain_protocol` 与 `negotiate(catalog, manifest.requires)`；全部满足输出确认信息，否则逐条列出缺失能力。

### 2.5 `test [DIR] [--sdk DIR]`

`test` 先运行 `check`，再发送 `describe`，核对 JSON-RPC 版本、请求 ID、`api: 2` 和与清单一致的处理器列表。WASM 通过独立 Node 进程执行握手，单次超时 15 秒。目录中的 Node 测试可使用 `DEVDESK_WORKER_BOOTSTRAP` 或 `DEVDESK_WASM_RUNNER` 调用相应的 Worker。[Worker 运行时契约](worker-runtime.md#7-wasm-abi-v1)

### 团队型包的声明、生成和检查

SDK 在构建时读取 `domain.json.workbench`，按声明顺序装配页面。必须有唯一的 `web.react` 首页、有效导出和明确的 `requires.rpc`。构建不会替包授予权限。省略 `workbench` 时保留原有入口。可选页面为 `components`、`actors`、`workflows`、`projects`、`execution`、`discussion`、`improvement`、`requests`、`history`、`settings`。首页自带工作列表时，可用 `detailPages: ["execution"]` 声明执行详情从首页进入，侧栏不再单独列出。项目设置可选择 Standard、入口 Workflow 和各岗位的 Agent，前两项需声明 `query.project_standard_preview`，未声明时只读。

执行详情的「输出产物」从已完成步骤的结构化交付值中提取本项目的 `purpose: "result"` 材料引用。包需声明 `query.domain.workflow` 及材料读取和接收权限。交付值可嵌套完整的 `MaterialRef`，下载时由材料桥核对项目、版本、元数据和内容摘要。

在 DevDesk 仓库根目录，用[制版示例](../../tests/fixtures/domain-teams/production.json)和[装配声明](../../tests/fixtures/domain-teams/production-workbench.json)检查一份非工程包。对独立 SDK，可将下列命令里的 `node sdk/domain/cli/devdesk-domain.mjs` 换成 `devdesk-domain`，并指定自己的输入路径。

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

- `check-team` 接受结构化定义或含 `blueprint` 的完整已解决交付。输出定义摘要、实现分组、按目标分开的 Feature 草案及引用检查。`--before FILE` 对比同一领域早期修订。定义样例可离线检查，文件本身不能证明真人已签署。
- `compile-model` 仍使用领域模型作为可执行配置输入。`--definition` 逐项核对，`--workbench` 提供首页和显式 RPC 列表。生成目录必须是新目录。核对结果写入本地 `.team-check.json`，不进入 ZIP。已有项目继续用 `--base-model` 做差异和冲突处理，保留人工维护的代码与测试。
- 对签署时尚无引用的条目，可通过 `--implementation FILE` 传入 `{"definition_sha256":"…","refs":{"D06.reader":["example.reader:1"]}}`。清单不能替换已签的精确修订。编译和交付检查都使用同一份清单。
- `check-team FILE --package ZIP --url HOST --project ID` 对照激活制品、安装目录、项目选择和 Host 能力。用 `--execution ID[,ID…]` 核对目标项目的已完成流程、执行器、输入摘要和输出编号。缺步骤时拒绝，条件分支仍需分别举证。制品完整性与发布者签名继续使用 `verify`。工具已登记不等于项目已授权。
- 增加 `--intake-project ID --root ID` 读取接入项目的签署状态，增加 `--engineering-project ID` 和可选的 `--platform-project ID` 输出关联记录。再用 `--change FILE` 生成变更草案。输入包含 `item`、`summary` 和 `kind`，后者可选 `data`、`configuration`、`skill`、`requirement`、`domain` 或 `platform`。输出由调用方留存，命令不会提交委托或更改项目。

### 已有领域包新增业务

先在接入包选择目标，核对基线和业务边界。只有已签名且受 Host 信任的来源才能作为委托依据。在原包的 `domain.json.workbench.source` 中公开 `repository`（组织/仓库）、`commit`（完整提交号）、`package_path`（相对包路径）和 `engineering`（原软件开发项目编号）。如有已签署的完整公开定义，配对提供 `blueprint` 与 `confirmation`。这些内容随 ZIP 分发，请勿放入内部材料、访问凭据或私有项目覆盖。缺失可信来源时仍可访谈。

1. 按稳定编号合并定义。增量文件含 `domain`、`base_revision`、`items` 和允许修改的原条目编号数组 `change`。省略的条目保留。遇到双方修改同一项或丢失原引用时，输出 `conflicts` 并返回非零状态。把解决后的完整定义、共享范围和新旧业务反例交给接入团队独立复核和签署。
2. 按原包源码和基线 ZIP 装配候选副本。增量中的 `files` 相对于增量 JSON 所在目录，只允许新增 `ui/web/` 页面文件。v3 包的服务源码用 `modules` 提交（`services/<短名>/src/*.mjs`，只限本次增量所列服务的目录），不接受整块替换 worker 的 `runtime`。可选的 `catalog` 是内联配置源数组，`entities`、`role_agent_bindings` 用于新增对象和默认绑定，`standard_ref` 可选择包含全部旧根流程的新标准。变更生成目录时旧模型授权失效。发布新版本前，另行提供新提交对应的 `source` 并签名。
3. 复核升级。以下命令在原仓库旁创建副本，保留人工文件并跳过 Git 元数据、构建目录、本地环境文件和依赖。原源码须与基线 ZIP 对应。仅需配置的变更可直接构建。新处理器、权限变化或数据迁移需另行开发和试装。

```sh
devdesk-domain merge-team base.json --patch changes.json --current latest.json
devdesk-domain extend-team production --patch addition.json --baseline-package production.zip --out candidate
devdesk-domain build candidate --out candidate.zip
devdesk-domain check-team confirmed.json --package candidate.zip --baseline-package production.zip
```

`addition.json` 示例中的摘要和版本请替换为实际值。页面模块在同目录下的 `ui/web/proof.mjs` 中导出 `Proof`，接收 `businessId` 和 `workflowRefs`。允许多个业务共用同一条已声明的工作流。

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

纯服务包用 `businesses[].services` 登记公开服务及其版本，无需打包页面、声明业务 `entry` 或顶层 `ui`。Web Core 在包名下直接列出服务，包名打开服务总览。`service-page` 只输出平台链接。服务总览和侧栏共用 `businesses[].services`，不重复展示项目下拉框、总览标签或新增业务入口。需要扩展服务时可从领域接入包发起。

对于包含专用工作台的包，SDK 默认将 `web.react` 首页装配为「业务总览」，每项业务对应一个标签，公共页面只展示一次。即使源码没有声明 `workbench`，原首页也会成为首项业务，名称取自入口标题，标识默认为 `overview`。直接访问 `tab=<业务标识>` 可打开对应业务。切换业务时保留已打开的页面，切换项目时隔离状态。没有 Web 首页的包和 `--no-ui` 构建不受影响。

「添加新业务」由工作台跳转到已启用并声明接收入口的领域接入包，携带来源领域和可选的项目标识。接入项目选择已有领域包进行扩展。新版本激活后，首页和标签栏从同一业务清单读取新增项。生成总览不增加 RPC 权限。

需要定制文案时可在 `workbench.businessLayout` 指定 `label` 和首页模块的组件导出名 `export`，由该组件复用 Web Core 的 `BusinessDirectory`。`business-overview` 保留给总览。已自带完整导航的特殊包可显式设置 `workbench: false`，已有通用工作台且采用专用首页的包可设置 `workbench.businessLayout: false`。新布局需要包含 `BusinessDirectory` 的 Web Core。

单日选择框默认使用浏览器所在时区的当天日期。自定义页面从 `/assets/devdesk-ui.mjs` 导入 `localDateInputValue`，用 `useState(localDateInputValue)` 在首次打开表单时初始化。已有记录、草稿和有效的指定日期优先。保留用户手动修改或清空后的值。日期范围、时间筛选不套用该默认值。SDK 生成的报表页已应用此规则，已发布的旧包需重新构建并启用。

启用 `settings` 页后，业务包可在 `workbench` 中添加 `"projectSettings": {"export": "ProjectPreferences"}`。首页模块导出同名 React 组件，在当前项目的通用团队设置上方显示。组件通过 `useDomain()` 读取项目及代次，使用包已声明的 RPC 保存业务参数并回读核对。未选择项目时不会挂载。使用此入口需要支持 `projectSettings` 的 SDK 和 Web Core。

手工维护的源码也可直接声明 `workbench.businesses`。第一项的 `id` 对应原首页，不重复写 `entry` 与 `export`。其余项各自声明页面，`workflows` 可包含多条精确入口流程引用，`required` 只检查已声明的 RPC。公共目录由 `pages` 统一装配。升级时用 `workbench.upgrade` 的 `digest` 和 `business` 指明基线 ZIP 和新增业务标识。`extend-team` 和 `check-team --baseline-package` 对照基线核对旧版契约、原入口和业务顺序，Host 激活时只核对领域标识一致。变更基线后必须重新比对，避免覆盖并行升级。

## 3. `usage-index.mjs` 反向引用索引工具

`sdk/domain/cli/usage-index.mjs` 封装了配置目录反向引用索引的唯一权威实现（覆盖 `spec`、`skill`、`tool`、`delivery_type` 的引用关系及 `workflow` 端口映射），既被 `scripts/check/configuration_usage.py` 用于检查内核目录，也被 `lib/package.mjs` 用于领域打包。

```bash
# 打印计算出的引用索引 JSON
node sdk/domain/cli/usage-index.mjs kernel/core

# 校验目录中 manifest.json 声明的 usage_index 文件是否为最新
node sdk/domain/cli/usage-index.mjs --check kernel/core

# 重新计算并写回 usage_index 文件
node sdk/domain/cli/usage-index.mjs --write kernel/core

# 从标准输入读取源定义 JSON 数组并输出索引 JSON
cat sources.json | node sdk/domain/cli/usage-index.mjs --stdin
```

模式说明：
- `--check`：一致时退出 `0`，过期时打印提示并退出 `1`。
- `--write`：将格式化 JSON 写回 `manifest.json` 指定的 `usage_index` 路径（未声明则抛错）。
- `--stdin`：不访问磁盘目录，直接对 stdin 传入的源定义数组运行 `usageIndex()` 并输出 `{ schema_version: 1, references: ... }`。

## 4. 环境变量、SDK 发现顺序与退出码

### 环境变量

| 变量名 | 作用 | 默认值 |
|---|---|---|
| `DEVDESK_SDK` | 指定包含 `catalog.json` 的 SDK 根目录 | 未设置时按发现优先级回退 |
| `DEVDESK_PYTHON` | `check`/`build` 调用 `lib/validate.py` 时使用的 Python 解释器路径 | `python3` |
| `DEVDESK_VERIFY_ACCESS_TOKEN` | `verify`、`dev`、`discover` 等连接 Host 的命令提交的连接密钥，远程 Host 必须设置 | 未设置（本机 Host 读取密钥文件） |
| `DEVDESK_VERIFY_BOOTSTRAP_FILE` | 本机 Host 的连接密钥文件 | `~/.devdesk-host-auth/<端口>.token` |
| `TEMPDIR` / `TMPDIR` | Schema 校验临时目录父路径（优先 `TEMPDIR`，次之 `TMPDIR`） | `/tmp` |

### SDK 目录发现优先级（`lib/sdk.mjs` `loadSdk()`）

按以下顺序查找首个包含 `catalog.json` 的目录，并从该目录向上最多 2 层定位 `schemas/`、`kernel/` 与处理器引导模块（`worker/bootstrap.mjs` 或仓库内的 `crates/adapters/runtime/domain-worker.mjs`）：

1. CLI 参数 `--sdk <DIR>`
2. 环境变量 `DEVDESK_SDK`
3. 当前 SDK 包自身根目录（`lib/sdk.mjs` 向上两级）
4. 当前工作目录 `process.cwd()`

### 退出码

| 工具 | 退出码 | 含义 |
|---|---|---|
| `devdesk-domain` | `0` | 命令成功完成 |
| `devdesk-domain` | `1` | 任意校验失败、参数错误、网络错误或未捕获异常 |
| `usage-index.mjs` | `0` | 输出/写入成功，或 `--check` 结果为最新 |
| `usage-index.mjs` | `1` | `--check` 检测到存储索引已过期（或运行时抛错） |
| `usage-index.mjs` | `2` | 缺少必填的 `<catalog-directory>` 位置参数 |

## 相关文档

- [SDK 总览](README.md)
- [内核 SDK 契约](kernel-sdk.md)
- [领域开发者上手指南](../onboard/README.md)
