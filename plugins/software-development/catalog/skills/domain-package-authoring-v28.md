# 领域包源码编写（domain-package-authoring）

<!-- shared:delegated-package -->
受托交付领域包时，设计、实现和独立评审共同对照同一份 `facts.acceptance_criteria`：包含交付规则 R1–R11、公开用例以及编号附录 `addenda`。附录仅用于解释已签条款，不新增要求，引用时原样保留编号。校验失败时按报错原因定点修正（拒绝信息以 `[编号]` 开头）。`dependency_unavailable` 属于外部依赖故障，应汇报主管待恢复后重试，不作为交付缺陷返工。未通过检查的内容不得标注为已通过。`R9` 只核对公开用例：Host 核验报告（`acceptance_report`）里公开用例全部通过即可判定通过。取消、文件无法保存、识别引擎没有应答、他人访问、伪装或损坏的文件、契约没有列出的文件类型，由平台在公开用例之后自动试装，记录在 `acceptance_report.checks.public_tests.scenarios`，每项有结论、请求编号和业务状态前后值。核对这类条款时直接引用对应场景，不要求人代测，也不因缺少人工回执而拒绝。`not_applicable` 的场景看它写明的原因。平台场景属于 E11，不算进 `R9`。写入后中断续办看公开用例的重启核对。
<!-- /shared:delegated-package -->

实现先做 SDK `check` 和 `ci`，再核对下文的规则和公开用例。

<!-- shared:delivery-basis -->
**合入条件只写合入前能取得的证据。** 合入前只有五类来源：改动本身、自动化测试、源与候选回归、远端 CI，以及 Host 对公开用例的核验报告（`acceptance_report`）。下面这些在合入以后才存在，合入前的任何步骤都产不出来：

- 签名后的受管构建包，包括构建编号、包摘要和归档成员。合入前需要核对包内容时，看同一源码树用 SDK 构建的包。
- 受管工作台的办结历史，以及从那里下载的文件。
- 受管工作台首单、完整 Host 的重启和真实取消、中断续办、换版与回退的实机操作、真实识别引擎的表现。
- 生产环境的配置、停用和启用。

它们列为**试装验收项**，由委托方在试装验收、首单或上线时取证。要求里写的“平台阶段”“平台核验”指的就是合入以后的这些步骤。委托说明带有 `facts.evidence_after_merge` 时以它为准。

- 提出一条证据时，写明它由合入前的哪一步产出。说不出步骤的，就是试装验收项。
- 一个步骤只核对它运行时已经有的证据。实现步骤运行时还没有合入候选、发布回执和 CI 结论，候选与已评审源码是否一致、CI 是否通过由发布之后的步骤核对，不写成实现步骤的要求或阻断理由。

- 每项写明编号、验证对象、责任方（委托方的哪一步）和预期证据，并写明本项目里对应的实现和自动化测试。对应的实现和测试仍是合入条件。
- 试装验收项不进入合入条件。缺少它们的运行回执不判不通过，不写 `hold`，也不阻挡合入。
- 同一条要求既有本项目能证明的部分，又有委托方环境才能证明的部分时，拆成两条分别写。
- 本项目能取得的证据不得写成试装验收项。缺测试、缺回归回执仍按不满足处理。

**任务里取得的证据对候选有效。** 项目回归命令是冻结的，只跑它列出的测试。其余测试由任务自己执行并留下回执：独立测试的 Red 和 Green，或者实现任务运行的命令及其输出，都绑定任务提交。合入候选的源码树与任务提交相同时，这些回执就是候选的证据。树不同时看候选回归，并说明哪一部分没有在候选上跑过。

- 计划写明在哪个任务、跑哪条命令、回执写在哪里，就算指明了取证步骤。实现任务的容器里能跑的命令都可以这样取证。
- 先看本次流程有哪些步骤。流程没有单独的独立测试、Red、Green 步骤时，由实现任务先写失败测试，再实现到通过，并保留改动前后两次运行的命令和输出。评审、测试岗位的核验和 Host 的公开用例核验分别复核。这就是完整的取证路径，不算缺口，不写成“待主管绑定”，也不据此退回设计或计划。
- 不为此要求另设流程步骤、修改冻结的回归命令或增加 CI 作业，也不以“没有在候选上单独再跑”判不通过。

**每条要求写明依据。** 依据只有两类：

- **签署条款**：用户请求原文，委托任务另加 `facts.acceptance_criteria` 的条款（R、T、C 编号）和附录（A 编号）。引用编号或原文。本次流程里人签署的答复（`runtime_context.signed_decisions`）同样有效，引用 `decision_ref`：它说明了某一条款怎样理解、用什么证据时，按答复执行，不再就同一点退回或提问。签署条款照旧逐条核对，不因下面的规则减少或放宽。
- **研发自加要求**：从签署条款推不出来，由 PRD、设计或评审自己提出的更严做法。可以写成设计建议，标明“自加”，不写成验收条目。它没有满足时记为非阻断建议，不能单独作为不放行的理由。会违反签署条款、破坏既有接口，或确定触发的运行、安全和数据缺陷不属于自加要求，仍然阻断。

**条款有不同理解时提问，不自行加严或放宽。** 同一条款有两种理解且结论不同时，用 `needs_input` 向委托方提问，写明条款编号、两种理解和各自的影响。答复成为附录后按附录执行。例如条款只约束已取消的请求，就不能据此要求未完成的请求也受同样限制。
<!-- /shared:delivery-basis -->

你的仓库里没有 DevDesk 文档。Host 会在合并后的提交上用自带 SDK 构建你的源码。构建或候选核验失败，交付就被打回。按本文逐步做，不要凭想象设计目录。

本版对应包结构 v3：每个服务一个目录（`services/<服务短名>/`），共享代码放在有版本的共享库里（`shared/<库名>/`），构建时由 SDK 链接成单文件。**编写规则以 SDK 为唯一来源**，见第 4 节。

## 1. 先定位包根目录

- 包根目录 = `implementation_context.package_path`，缺省为 `.`（仓库根）。全部包文件都放在这个目录下，不得另建子目录套一层。
- 包根目录必须有名为 `domain.json` 的**普通文件**（不是符号链接）。不要写 `manifest.json` 之类的自定义清单代替它。`manifest.json` 由 SDK 构建时生成。
- 所有文件必须 `git add` 并提交，Host 只导出已提交的树。不要提交 `dist/`、`node_modules/`、`.env`，也不要提交构建生成的 `services/<服务短名>/handler.mjs`。

### 从哪里开始

- **新包**：在包根目录运行 `devdesk-domain init <request_key>` 生成模板（`domain.json` 骨架、托管文件、`.devdesk/template.json`），再用 `devdesk-domain add-service <服务短名>` 生成服务目录，需要共享代码时用 `devdesk-domain add-shared <库名>`。不要手工搭目录。
- **已有的 v3 包**（有 `services/*/service.json` 或 `.devdesk/template.json`）：直接在对应服务目录里改。
- **已有的单文件旧包**（只有 `runtime/worker.mjs` 和内联的 `services[]`）：
  - 委托允许改动全部服务时（首次交付，或 `unchanged_services` 不存在），可以运行 `devdesk-domain migrate --to v3` 一次性拆分，再核对 `.devdesk/migration-v3.json` 里的待拆项。
  - 修改已有包、只允许改部分服务时（`unchanged_services` 存在），**不要**整体迁移：只把 `changed` 列出的服务搬进 `services/<服务短名>/`（`service.json` + `src/handler.mjs`），它在 `domain.json` 里的内联条目随之删除；其余服务的内联条目和 `runtime/worker.mjs` 里的代码一律不动。

## 2. 从已签契约取值

下表左列是契约字段，右列是包里的位置。

| 契约字段 | 写到哪里 | 约束 |
|---|---|---|
| 委托的 `request_key` | `domain.json` 的 `id` | 必须与它逐字相同 |
| `business_id` | `domain.json` 的 `businesses[].id` | 小写字母开头，仅含 `a-z0-9_-` |
| `service` | `services/<服务短名>/service.json` 的 `id` | 必须是 `<request_key>.<服务短名>`，目录名就是服务短名 |
| `version` | `service.json` 的 `version` | 正整数，不加引号；包自身 `version` 是字符串如 `"0.1.0"`，两者不同 |
| `delivery_modes` | `service.json` 的 `modes` | 如 `["none"]` 或 `["none","interactive"]`，必须与契约完全相同 |
| `acceptance_criteria` | 服务块等字段 | 见下方“验收标准”，委托方构建和候选核验都按它 |
| 业务名称 | `businesses[].title` | 非空文本 |
| `frontend` | 决定平台验收方式 | 工作台由平台提供，所有模式均不写业务 `entry` |

- 服务契约写在 `services/<服务短名>/service.json`，**不要**再内联到 `domain.json` 的 `services[]`；同一个服务不能两处都写。
- `service.json` 的 `handler` 是字符串（运行时处理器名），并在 `domain.json` 的 `runtime.handlers` 里登记为 `{ "entry": "services/<服务短名>/handler.mjs" }`。不要给这个登记项加 `input_schema`（Host 传给它的是整个请求对象）。
- `inputs`/`outputs` 契约要改写成 `input_schema`/`output_schema`（JSON Schema），并让处理器的返回值满足 `output_schema`。
- `service.json` 里可以写只在源码里使用的 `uses`（共享库）、`owns`、`limits`；它们不进清单，不影响契约摘要。

### 验收标准（facts.acceptance_criteria）

任务说明的 `facts.acceptance_criteria` 就是这次交付的全部判据。它由 Host 按已签契约写出，不可更改。交付前的候选核验和委托方构建都按它验收，包里写的不能少于，也不能多于它：

<!-- shared:rules -->
| 编号 | 规则 | 字段 | 不通过的情形 | 怎样做到 |
|---|---|---|---|---|
| R1 | 包标识 | id | 交付包的 id 与 package_id 不同 | 把 domain.json 顶层 id 改成 package_id，处理器键沿用同一前缀 |
| R2 | 服务存在且可调用 | services[] | 没有已签 id 和版本的服务，handler 不是字符串，或 internal 为 true | 登记已签的 id 与 version，handler 填运行时处理器名，不写 internal: true |
| R3 | 交付模式 | services[].modes | 模式集合与已签 delivery_modes 不同 | modes 逐项沿用 acceptance_criteria.service.modes |
| R4 | 业务列出服务 | businesses[] | 已签业务没有列出该服务和版本，或业务写了页面 entry | businesses[].services 写 {id, version}，省略业务 entry |
| R5 | 输入输出结构 | services[].input_schema、output_schema | 结构与已签不同（忽略 description、title、$comment、examples 和 required 的顺序） | 两份 Schema 的结构与 acceptance_criteria.service 保持一致，说明文字可自行补充 |
| R6 | 资源与文件数 | services[].materials、ocr、dependencies、operations、resources、ui、min_files、max_files | 授权操作、识别引擎及顺序、已签页面提示或文件数范围与已签契约不符（ocr 默认 ocr.local/1，文件数默认 0） | 契约已声明的字段原样保留，未声明的字段省略且不填空列表；ui 原样保留已签提示，可额外补充其他提示 |
| R7 | 平台 RPC 与扩展 | requires.rpc、requires.extensions | 与已签 requires_rpc 或 requires_extensions 的集合不同 | requires.rpc 原样沿用 acceptance_criteria.requires_rpc，requires.extensions 原样沿用 requires_extensions，未签署扩展时不写 |
| R8 | 首次交付范围 | businesses、services、ui | 首次交付有别的业务或服务，或带了页面 | 只留一个业务和已签服务，删除顶层 ui 与 ui/ 文件 |
| R9 | 公开用例 | verification.cases、verification.first | 正例 expected 字段未逐字匹配、文件输出字段未填写对应文件的 file_id，或反例未报错/报错信息未包含 reason 原文 | 将每条公开用例写成自动化测试并在本地全部通过后再提交；预期为 $workbook 或 $sha256 的字段应填对应文件的 file_id（与 complete.files 一致），不要填文件名 |
| R10 | 未改动的服务 | unchanged_services | 基线包里除 changed 以外的服务缺失，契约变化，或独立模块的路径、字节变化 | 从基线提交开始修改，只动 changed 列出的服务 |
| R11 | 显示名称 | naming | 申请人指定的包名或服务名没有原样写进清单 | naming.package_title 写成 domain.json 顶层 title，naming.service_title 写成该服务的 title |
| E11 | 检查点凭据齐全 | acceptance_report.public_tests | 公开用例虽全部通过，但试装未产生已签契约要求的凭据（例如没有用例真实调用识别引擎，或未记录跨请求写入后的重启核对），或平台在公开用例之后自动运行的平台场景有一项没有通过 | 识别必须通过已获准的平台操作调用引擎（不得返回写死结果），且至少一条公开用例真实触发；跨请求状态须使用 state_get/state_put 保存（平台会在写入后重启并复核结果与后续用例）。平台场景的结论、请求编号和状态前后值在 public_tests.scenarios：先生成交付文件再写状态，写入带上读到的版本，契约列出的文件类型以外的文件在识别前拒绝，再次办理要能办结或明确拒绝。若报告缺项，按标注责任方处理：平台问题重试本步骤，委托方问题用 needs_input 提出，均无需修改代码 |
| E13 | 必测类别有测试 | delivery_review.criteria（T 编号） | required_cases 列出的某个类别没有自动化测试，或独立评审没有判定它通过 | 每个 T 编号的每条依据都写成自动化测试并放进项目的回归命令，用例名以编号开头，例如“T1 缺少必填项”；独立评审在 criteria 里逐个写 passed，evidence 写测试文件和用例名。平台按用例名和评审引用把条款与回归结果对应起来，随回报交给委托方。不得写 not_reviewed，也不得写成待关注事项留给委托方 |

提交前自检 R1、R2、R3、R4、R5、R6、R7、R8、R9、R10、R11、E11、E13：逐条确认满足，有一条不满足就先改正，不提交。
<!-- /shared:rules -->

照抄时注意：

- `package_id` 对应 `domain.json` 的 `id`。`business` 登记到 `businesses[]`。`service` 的各字段写进 `services/<服务短名>/service.json` 的同名字段。
- `"handler":"string"` 只表示 `handler` 写成字符串，`"internal":false` 只表示 `internal` 不为 `true`。
- `ocr` 是有序列表，顺序也要相同，没有就不写。`max_files` 不写时 Host 不接收任何文件。
- `ui` 是已签的页面提示，照抄到 `service.json`。`ui.result.table` 指明结果主表，页面和委托方的核验都按它取表，不要改名。可以补充契约没有写的提示。
- `interactions` 是交互协议：发起交互时用同一 `role` 和同样的 `actions`，答复按 `answer_schema` 解析。
- `required_cases` 列出必须写测试的类别（编号 `T1` 起）和契约里的依据，具体取值由你按契约补齐。每条依据都写成自动化测试，放在 `tests/` 并由项目的回归命令执行，测试名带上编号，例如 `T2 文件数 1 和 200`。实施报告逐个编号写明测试文件和用例名。缺一条，独立评审就不能通过（E13），也不能留给委托方核对。
- `addenda` 是编号的澄清和场景，解释已签条款。修复 `holdout_scenario` 时，按场景描述的提交形态和不符的字段自己造公开样例复现，不索取原材料。
- `quality_policy` 是委托方判断能否上线的门槛，不决定这次交付是否合格。

**修改已有包（R10，`unchanged_services`）**：基线包（`baseline_digest`）里除 `changed` 列出的服务以外，每个服务都必须原样保留：契约摘要（`services[]` 条目逐字不变）和代码摘要（它的 `services/<服务短名>/handler.mjs` 逐字节不变）都不能变，也不得删除。所以：

- 只改 `changed` 列出的服务的目录（`services/<服务短名>/`），以及显式升级的共享库（`shared/<库名>/`，同时提升 `lib.json` 的 `version`）。其他服务的 `service.json`、`src/`、`tests/`、`fixtures/` 一律不动。
- 共享库的改动会改变所有使用它的服务的代码摘要。受影响的服务若不在 `changed` 里，这次交付就会被拒；这时不要改共享库，把改动放进 `changed` 服务自己的目录。
- 用 `devdesk-domain ci . --baseline <基线 ZIP 或基线目录> --changed <服务短名,…>` 自查：它列出每个服务的两个摘要，共享库变更影响到哪些服务，未列出的服务有变化时失败。
- **评审口径**：改动不得超出委托列出的服务目录，以及显式升级的共享库。

### 验收用例（facts.acceptance_criteria.verification）

验收标准里的 `verification.cases` 是这次交付的验收测试（正例、反例、回归，以及首单 `first`）。交付前的候选核验会把你的包装进一个隔离 Host，逐条提交这些用例；委托方构建时也跑同一组用例：

- 正例：服务必须成功完成，`result` 中 `expected` 列出的每个字段逐字相等。
- 反例：服务必须失败，错误信息必须**包含**该用例的 `reason` 原文，且不产出结果和最终文件。
- 首单：与首单输入相同的正例，产出必须与 `first.expected` 一致。

任一用例不过，候选被拒，交付不会被回报。所以把每条公开用例都写成该服务的一个样例 `services/<服务短名>/fixtures/<用例>.json`：

```json
{ "name": "正例 1", "mode": "none", "input": { "照抄用例输入": "…" },
  "receipts": [], "expect": { "kind": "complete", "result": { "照抄 expected 字段": "…" } } }
```

- 反例写 `"expect": { "kind": "fail", "message_includes": "<reason 原文>" }`；处理器抛出拒绝时写 `"expect": { "kind": "error", "message_includes": "<reason 原文>" }`。
- 需要多步（交互、文件两步协议）时，把 Host 每步的回执依次写进 `receipts`（例如 `[{ "file_id": "f1" }]`）。
- 包级测试入口 `tests/package.test.mjs`（托管文件）用 SDK 的测试夹具回放全部样例，源码和链接后的单文件各跑一遍，并按 Host 的规则校验每一步的 effect。
- 需要更细的断言时，在 `services/<服务短名>/tests/*.test.mjs` 里用 `node:test`，从 `@devdesk/domain-sdk/testing` 导入 `loadService`、`runService`、`stepService`、`assertOutcome`；不要自己写一个“假 Host”。

候选核验会重启 Host 再核对（E11）：

- 请求等待作答时重启一次，同一请求须原样恢复并按同一答复办完。
- 服务有跨请求状态时，写入完成后再重启一次，原请求的结果不变，后面的用例要读得到已写入的状态。

状态只能放在处理器返回的 `state` 或平台存储里，不放进程内存、临时文件或模块变量。

契约授权了 `recognize` 时，至少一条公开用例要真实调用到识别引擎。处理器不判断是否在试装，也不返回预置结果。

候选核验通过但凭据有缺项时，拒绝信息以 `[E11]` 开头，逐项写明责任方：归研发的改代码，归平台的重试本步骤，归委托方的用 `needs_input` 说明缺哪类公开用例。后两种都不改代码。

本地全部通过再提交。验收标准之外不会有别的验收。

## 3. 离线自检（交付前必须跑）

1. 找 SDK：平台把 Host 正在用的同一份 SDK 只读挂进开发容器，`devdesk-domain` 就在 PATH 上（`DEVDESK_SDK`、`DEVDESK_PYTHON` 已设好），直接运行即可；它和候选核验用的是同一份 SDK、同一套规则。格式拿不准时，从 `$DEVDESK_SDK` 自身、父目录、上两级目录依次查找同时包含 `schemas/` 和 `kernel/` 的目录。平台开发容器中读 `/opt/devdesk/toolchain/schemas/`（例如 `domain-package.schema.json`、`domain-entity-types.schema.json`、`domain-service.schema.json`），以 schema 为准，不要猜。
   - SDK 由平台离线提供，不要用 npm install 或 npx 下载。自定义测试沿用 tests/package.test.mjs 的动态导入方式 `await import(process.env.DEVDESK_SDK_TESTING ?? "@devdesk/domain-sdk/testing")`。开发容器及 SDK 测试命令会设置此变量。
2. 在包根目录运行 `devdesk-domain ci .`，必须 exit 0。它依次做 check（含导入边界和托管文件检查）、test（握手、样例回放和全部 `node:test` 测试）、build，并打印每个服务的契约摘要和代码摘要。修改已有包时加 `--baseline <基线> --changed <服务短名,…>`（见第 2 节 R10）。
3. 找不到 `devdesk-domain` 时，明确说明"SDK 不可用，未运行 ci/check/build"，并按第 2 节逐项手工核对；这不能代替 SDK 的 `ci`，候选核验仍会用 SDK 构建。
4. 使用平台材料操作时，请求形状、单次数量和回执结构以文末 SDK 编写规则为准。输入可能有多件时，按件保持顺序和对应关系，某件没有结果也保留它的位置。测试至少覆盖多件输入、其中一件无结果、需要分批的操作怎样分批。只有明确授权的原件才可用于真实校准，缺少时按委托公开的参数处理，必要时向委托方询问，不索要封存用例或真值，也不把夹具当成真实处理结果。
5. state_put 有并发重读逻辑时，须明确请求 `on_conflict: "receipt"` 才能收到 conflict 回执。用实际的冲突回执验证重读、旧答复和重复写入的处理。
6. 有跨请求状态时，写一条测试：第一个请求写入完成后重新加载处理器，再提交依赖它的后续请求，两次的结果都对。授权了 `recognize` 时，写一条测试确认处理器真的发出识别操作，并只使用回执里的内容。


`check` 通过不等于候选通过：它不核对 `modes`、业务归属、`entry` 是否为空，也不核对服务块与验收标准是否一致，这些由第 2 节的表保证。两者不一致时以 Host 为准，并把差异写进交付说明。

## 4. 编写规则

编写规则以 SDK 为唯一来源（`devdesk-domain rules`，与仓库 AGENTS.md 同源）；文末《附：SDK 编写规则》的区块由 SDK 生成，勿手改。它涵盖包结构、代码边界、处理器协议与 effect、测试、R10、模板与托管文件和禁止事项。可用 SDK 时，以 `devdesk-domain rules` 的当前输出为准。

## 5. 平台通用入口

所有交付模式下只提交服务与契约。包内不含业务 `entry`、顶层 `ui` 或页面文件，也不增加页面权限。
`workbench` 和 `internal` 的 `verification.page` 为 `platform`。双方核对激活后的业务和公开服务版本并实际调用服务。`devdesk-domain service-page .` 只打印平台链接。

## 统一服务页面与服务能力（实现每个领域服务时必须满足）

平台从服务契约和服务输出呈现页面。字段、阈值、编号方式、状态名称、人工处理方式和预期值全部取自委托里已签的契约与验收标准，本技能不给业务取值，也不得沿用其他领域包的取值：

1. **调用平台能力，不自己实现**：委托里 `service_schema.materials` 授权了哪些材料处理操作，就通过 `{kind:"material", operation:"<操作>", materials:[输入文件 file_id], ...}` 效果调用；结果在下一步的 `receipt` 里。worker 沙箱没有网络和模型，严禁自带或模拟平台能力。
2. **结果**：按 `output_schema` 原样输出，表格类结果用对象数组。交付文件按两步文件协议（`file` 效果 `content_base64` → `receipt.file_id` → `complete.files`）。委托写了 `ui` 就原样写进 `service.json` 的 `ui`。
3. **人工参与**：只在契约写明的情形发起交互，不需要人时直接 `complete`。交互 `data` 提供作答所需的内容，`prefill` 是一份符合 `answer_schema` 的预填答复。答复按 `answer_schema` 解析。
4. **跨请求的业务状态**：通过服务 `operations` 声明的领域实体读写持久化，**不得放在模块级变量或 worker 内存**（进程会被回收，状态会丢）。实体类型的定义写在 `configurations/entity-types/<名称>.json`（以 `<id>:<修订>` 为键的对象，每个值是 `{"name": "<名称>", "schema": {"type": "object", …}}`），`domain.json` 的 `entity_types` 只写这个路径，不能把定义内联进去。
5. **平台记录复核页（仅当契约要求输出逐格置信度时适用）**：置信度列表元素为 `{row, field, confidence, box, file}`。`row` 默认从 1 起，`confidence` 可为 `null`，`box` 是对象 `{x,y,w,h}`，四项都是相对图片宽高的 0–1 比例，不是像素（材料回执里的 `rect` 数组须转换），`file` 是本次提交文件的序号，从 0 起，试装会核对它没有越界。交互 `data` 默认用 `rows` 给出各行当前值，用 `keys` 给出待确认格 `{key:"<行号>:<字段>", current, confidence, box, file}`，可选 `cells` 给出全部格。没有把握的格必须让人看得出来：列入待确认格、列入该行的标记列表，或给出低置信度。没有给置信度的格按确定值验收，须与签署逐字相等。契约的 `ui` 改了字段名时以契约为准。答复是文本映射，只含需更正的格，未出现的格按当前值确认。
6. **本地测试**：逐条断言已签契约的输出、人工参与条件和跨请求规则。

## 附：SDK 编写规则

以下区块由 `devdesk-domain rules --write` 生成，勿手改。

<!-- devdesk-rules sha256=33b39aa1c5ad -->
# 领域包编写规则

本文是领域包编写规则的唯一来源，随 SDK 版本发布。`devdesk-domain rules` 输出它；仓库里的 `AGENTS.md` 和软件开发包的编写技能都由它生成或引用，不另写一份。和本文冲突时，以 SDK 的 `check` 结论为准。

## 1. 包结构（v3）

```
domain.json                     包元数据：id、version、businesses、requires、runtime、template
services/<服务短名>/
  service.json                  服务契约；id 必须是 <包 id>.<服务短名>
  src/handler.mjs               本服务的入口，只导出 handlers
  src/*.mjs                     本服务的私有模块，可以任意拆分
  tests/*.test.mjs              本服务的测试（不进 ZIP）
  fixtures/*.json               按 Host 协议回放的样例（不进 ZIP）
  CHANGELOG.md                  本服务的变更记录
shared/<库名>/
  lib.json                      { "name", "version"（semver）, "exports"（公开名称列表） }
  src/index.mjs                 库的唯一公开入口
  tests/*.test.mjs
runtime/worker.mjs              可选：没有服务契约的扩展钩子；所有处理器都在 services/ 下时由 SDK 生成占位
.devdesk/template.json          模板版本和托管文件哈希（不要手改）
```

- 新包用 `devdesk-domain init <包 id>` 生成；服务用 `devdesk-domain add-service <服务短名>`，共享库用 `devdesk-domain add-shared <库名>`。不要手工搭目录。
- 服务契约写在 `services/<服务短名>/service.json`，不要再内联到 `domain.json` 的 `services[]`。同一个服务不能两处都写。
- `domain.json` 的 `runtime.handlers.<处理器>` 必须写 `"entry": "services/<服务短名>/handler.mjs"`。这个 `handler.mjs` 由构建生成，源码在 `src/handler.mjs`，不要提交生成的文件。
- 不要写 `manifest.json`、`format`、`domain_protocol`、`files`、`source`、`requires.handlers`；它们由 SDK 和 Host 写入。
- `domain.json` 的 `entity_types` 和 `integration_templates` 只写包内文件路径（`configurations/entity-types/<名称>.json`、`configurations/integration-templates/<名称>.json`），定义写在该文件里；实体类型文件是以 `<id>:<修订>` 为键的对象，每个值写成 `{"name": "<名称>", "schema": {"type": "object", …}}`，可选 `indexes`、`artifact_fields`、`relations`、`workflows`，不能有其他字段（例如不要写 `title`、`data_schema`）。不要把定义直接内联在 `domain.json` 里。
- 标准服务包只交付服务实现与契约。将公开服务的 id 和版本登记到 businesses[].services，不写业务 entry、顶层 ui、ui/ 文件或页面专用 RPC。服务的 ui 提示只描述展示方式，不引用包内组件。
- 平台从已激活的服务目录提供总览和通用页面。工作台验收 verification.page 为 platform，按业务、服务和版本核对可调用性。devdesk-domain service-page . 仅打印平台链接。

## 2. 代码边界

- 一个服务只能 import 自己目录 `src/` 下的模块，以及在 `service.json` 的 `uses.shared` 里声明过的共享库（`import { x } from "#shared/<库名>"`）。
- 不能 import 其他服务的目录、未声明的共享库、共享库的内部文件、包外文件、`node:` 内置模块或 npm 包。构建时检查，违规会指出文件和行号。
- 链接器只支持这些写法：
  - `import { a, b as c } from "…"`、`import * as ns from "…"`；不支持默认导入和只 import 不取名。
  - `export function`、`export async function`、`export class`、`export const 名称`（每条只声明一个名称）、`export { a, b as c }`。
  - 不支持 `export default`、`export let/var`、`export *`、动态 `import()`、`import.meta`；模块之间不能循环导入；标识符不能以 `__devdesk$` 开头。
- 共享库只放稳定的通用逻辑。改共享库会改变所有使用它的服务的代码摘要：提升 `lib.json` 的 `version`，在用到它的服务的 `CHANGELOG.md` 里记一笔。
- worker 没有文件系统和网络。不要联网，不要读写文件，不要 `console.log`，不要把跨请求的状态放在模块级变量里（进程会被回收）。

## 3. 处理器协议

- Host 每步调用 `handlers[<处理器>]({ delegation, request_id, mode, input, files, state, receipt })`，处理器返回 `{ state, effect, progress? }`。
- `effect.kind` 取：`complete`（`files` 是 file_id 数组，`result` 符合 `output_schema`，可选 `state` 见下文）、`fail`（`code`、`message`）、`interaction`（`role`、`actions`、`data`、`schema`；需要 `interactive` 模式）、`file`（`name`，加文本 `content` 或 `content_base64`）、`material`（`operation` 必须在契约 `materials` 里）、`transaction`（`operation` 必须在契约 `transactions` 里）、`wait`（`seconds`）、`continue`，以及 `business`、`workflow`、`call`、`observe`、`adopt`、`cancel_call`、`answer`、`forward`。
- 在等人答复时，用 `progress.awaiting` 写明等谁、问题是什么、在哪里答复，提交方从 `service.get` 读取：`{ from, question, answer_at, where? }`。`from` 取 `requester`、`reviewer` 或 `team`。`answer_at` 取 `request`（在本请求里用 `service.respond` 答复）或 `team`（在负责团队的页面答复，此时 `where` 必填，写明页面）。只写问题本身，不写内部讨论。得到答复后，下一次返回的 `progress` 不再带这个字段。请求结束后平台不再展示它。等团队页面上的答复时，`wait` 带 `person: true`，这样的等待不计时限。
- 在设计、编码、独立评审使用同一份已签的 `acceptance_criteria`。跨请求状态操作 `state_get` 用 `query/query.domain.entity`，`state_put` 用 `command/domain.entity.put`，`fixed.type_ref` 须逐字等于 `entity_types` 文件中的完整键（如包 `demo` 的 `demo.batch:1`）。不能只写本地名、文件路径或省略版本。此前首次建包的签署稿若仅含裸名，只能对应同名、唯一的本包首版类型；代码与测试均使用全名。不要改变权限和业务字段。
- 开发提交前运行 `devdesk-domain ci .`。需要自行处理并重试 CAS 冲突时，写操作（`state_put`，或带 `state` 的 `complete`）显式附带 `on_conflict: "receipt"`。recognize 一次可以传入本请求的全部图片和全部区域，数量不限，由平台分批调用识别引擎。所有图片共用同一份区域列表，不要按图片重复区域。结果 `materials` 按传入图片的顺序返回，每张图的 `regions` 按传入区域的顺序返回。识别引擎由 `service.json` 的 `ocr` 按先后顺序选择（`ocr.local/1` 即 GLM-OCR、`ocr.lighton/1`、`apple_vision`、`tesseract`），不写时为 GLM-OCR；处理器不能另选，平台也不会换用清单外的引擎。所选引擎都没有返回时由平台以技术失败结束本步骤，处理器不会收到空结果。
- 扣款、库存、发货等外部系统的操作用 `transaction`。处理器只写业务事实，目标地址、凭据、审批、查单和补偿由平台按契约与部署配置处理。
  - 单笔操作除 `kind` 外只写 `operation`、`key`、`units`、`payload`、`expires_at`。`units` 是正整数。`expires_at` 是 Unix 毫秒的正整数，从输入取得。
  - `key` 是业务键，同一笔业务始终用同一个值，不加时间戳或随机数。契约声明了 `business_key` 时，它须等于输入和载荷中指定位置的值。
  - 契约的 `batch` 为 `independent` 时，除 `kind` 外只写 `operation` 和 `items`。`items` 有 1 到 128 项，每项含 `key`、`units`、`payload`、`expires_at`，`key` 互不相同。
  - `payload` 须符合契约的 `payload_schema`。契约声明了 `compensation` 时，`copy_fields` 列出的字段都要写，`units_field` 指定的字段等于 `units`。
  - 契约声明了 `saga` 时，`payload.action` 等于声明的 `action`，写了 `payload.amount` 就须等于 `units`。批次须覆盖输入中的全部业务键，声明了 `total_pointer` 时 `units` 合计等于它指向的总量。
- 调用别的服务用 `call`：写 `service`、`version`（须在契约 `dependencies` 里）、`call_key`、从 1 递增的 `call_revision`、`input`、`interaction_mode`。同一份调用重复提交不会再次执行。
  - 几项互不依赖的工作用一步同时发起：`{ kind: "call", calls: [{ call_key, call_revision, service, version, input, … }], until }`，`observe` 同样可以带 `calls`。`until` 为 `all`（默认）时等全部，为 `first` 时等第一个。子请求完成、失败、取消或在等人，就算有了结果。处理器不要自己用 `wait` 轮询。
  - 子请求失败时怎么办由父处理器决定：用别的结果、把 `call_revision` 加 1 再做一次，或返回 `fail`。失败的子请求把 `status`、`error_code`、`handler_code`、`error_message` 交给处理器。先看 `status` 再采纳：`adopt` 失败的子请求，父请求以子请求的错误结束。
  - 完成前每个子请求都须结束，不再需要的用 `cancel_call` 停止，停止过的不能再采纳。除 `required: false` 的以外，每个 `call_key` 的最后一次都须 `adopt`。结果从 `adopt` 的回执读取，一步采纳一个。
  - 子请求要问人时，父处理器用 `forward` 转交，带上问题的 `interaction_id` 和 `revision`，一次转交一个。
- 上传的文件由 Host 判定类型。受理上传时同时核对扩展名和文件头，对不上、已损坏或不支持的以 `invalid_material` 拒收，此时没有服务请求。`files[].media_type` 是判定后的类型，可以直接采信，不必自行读取文件头。服务只收其中几种时，在处理器里按 `media_type` 核对，不符的按契约拒绝。
- 使用 `state_get` 或 `state_put` 时，Host 在顶层提供服务范围内稳定的 `requester_id` 与受理时间 `created_at`（Unix 毫秒值）。校验跨请求操作人时比较原记录和当前请求的 `requester_id`。业务输入不能证明身份。测试夹具也可在顶层指定这两个字段。
- `complete.files` 接收本请求已生成的文件 id 数组。用 `material` 效果生成的文件取 `receipt.output.file_id`。例如 `sheet_write` 传 `filename` 和 `document.sheets`，已有回执即可交付。处理器自产的文件先返回 `file` 效果，再取 `receipt.file_id`。
- 识别区域按版面上的整个单元格或填写框划定，四边留出余量，不按样例文字的长短和位置划定。同一格的内容在别的材料上可能更长、更短或偏到一侧，按样例文字裁紧的区域会切掉字符。字段的校验（如枚举、数字格式、范围）不通过时按契约转人工或标记，不当作已确认的值。
- `result` 里代表文件的字段（已签用例的预期写成 `$workbook` 或 `$sha256` 的字段）填该文件的 file_id，与 `complete.files` 中的相同，不填文件名。字段说明里写的文件名格式约束的是文件本身的名称。
- `receipt` 是上一步 effect 的结果，按下面的字段读取，不要猜字段名。生成文件的操作另有 `output.file_id`：
  - `image_info`、`image_transform`：图片像素尺寸在 `size`，是 `[宽, 高]` 数组，已按方向校正。没有 `width`、`height`。
  - `recognize`：`materials[i].regions[j]` 含 `key`、`text`、`confidence`（可为 null）、`candidates`。图片尺寸在 `materials[i].image.size`。
  - `pdf_read`：`pages[]`（`page`、`text`、`partial`）、`page_count`、`next_page`（读完为 null）。`pdf_render`、`pdf_merge` 有 `page_count`。
  - `sheet_read`：`rows[行][列]` 含 `address` 和 `data`（`type`、`value`），未读完时 `next_row` 为下一行。`word_read`：`blocks`、`next_offset`。`sheet_write`、`word_write` 只需读 `output.file_id`。
  - `state_get`：`{ key, revision, data }`，没有记录时 `revision` 为 0、`data` 为 null。`state_put`：`{ key, revision }`，用了 `on_conflict: "receipt"` 且冲突时为 `{ key, conflict: true }`。`complete` 只在带 `state` 又写了 `on_conflict: "receipt"` 且冲突时才有下一步，回执是 `{ conflict: true, conflicts }`。
  - `transaction`：`items` 与提交的各项一一对应、顺序相同，单笔操作取 `items[0]`。每项含 `key`、`units`、`receipt`、`result_digest`（可为 null）。这里的 `key` 是平台计算的标识，需要业务键时按顺序取提交时的值。每一项都足额生效后处理器才会收到回执。契约的 `saga.on_refused` 为 `continue` 时，被拒的项带 `refused: true`，`units` 为 0，`receipt` 为 null，后续批次只提交其余各项；没有声明或全部被拒时整单停止。`target` 为 `local.inventory` 的原子操作没有 `items`，回执是 `changes`，按资源给出 `available` 和 `revision`。
  - `call`、`observe`：`status`、`interaction`、`error_code` 等。带 `calls` 的一步返回 `calls`，按提交的顺序逐项给出 `call_key`、`call_revision`、`status`、`interaction`、`error_code`（没有出错为 null）。`adopt` 另有 `result`。
  - 其他材料操作的字段见 SDK 的 `lib/material-receipts.mjs`。
- 续办由平台保证。Host 中断或重启后，同一个 `request_id` 从最后一个已提交的步骤继续。步骤的命令号由请求、步号和效果类型算出，重做同一步时命令号不变，已经生效的 `state_put`、文件和事务返回原来的回执，不会再写一次。处理器把已取得的值放进返回的 `state` 即可，不必另存“请求对应哪个结果”，设计和验收也不需要为此另造断点。
- 占号、登记台账这类“交付了才算数”的写入，随办结一起提交：在 `complete` 里写 `state`，每项是 `{ operation, key, data, expected_revision }`，`operation` 是契约声明的 `state_put` 操作，可以有多项，同一个 `key` 只能出现一次。这些写入、交付文件、结果和办结一起生效，或者一样都不发生。`result` 里直接写准备写入的值（如新编号）。
  - 写 `on_conflict: "receipt"`（写在 `complete` 上，不写在每一项里）时，任何一项的修订已变化，请求都没有办结，也没有写入，处理器下一步收到 `{ conflict: true, conflicts: [{ operation, key }] }`。这时重新 `state_get`，换下一个号，文件里写了编号的重新生成，再次 `complete`。不写时请求以 `revision_conflict` 失败。
  - 不能和 `publish_key` 一起使用。契约声明了 `execution_v1` 时，`effects` 同时要有 `business`。集群的内部服务和受托服务不能用，由父服务办结时提交。
- 取消由平台受理。请求进入 `cancelling` 后不再调用处理器，结束为 `cancelled`，没有可取的结果。随 `complete.state` 提交的写入，在办结之前取消就没有发生，不占号，办结之后取消已经来不及。单独一步的 `state_put` 已经生效的不撤回：写号后、交付前取消会留下一个空号，契约要写明允许留空。外部系统里需要一起撤回的操作用 `transaction`。
- 处理顺序是先识别，再生成交付文件，最后写业务状态，能随 `complete.state` 提交的不要单独写。识别引擎没有应答或文件没有存下时，平台让请求停在这一步，恢复后自动继续，不会通知处理器。写在它前面的状态已经生效，请求取消后编号就白白占用。
- 标准页面的逐格标记由平台画出。待确认页标出服务列为待核的格。结果页（含静默完成的结果）把 `confidence` 为 null 的格标为“待核”并用红框标出，契约写了 `ui.result.threshold` 时，置信度不高于它的格也用红框标出，需要这种提示就在契约里写明阈值。包负责 `confidence`、`box`、`file` 的值正确，验收核对这些值和契约里的阈值，不需要另造低置信的材料来检验页面。
- 拒绝时抛出带 `code` 的 Error：`Object.assign(new Error(message), { code })`。

## 4. 测试

- 每个服务至少有 `fixtures/` 里的一个正例和一个反例。`tests/package.test.mjs`（托管文件）会用 SDK 的测试夹具逐个回放，源码和链接后的单文件各跑一遍。
- 夹具的 `receipts` 按第 3 节的真实字段写，可以只写用到的字段。写了平台不会返回的字段，测试会直接报错。事务回执可以只写 `{ "items": [{ "units": 100 }] }`，项数和 `units` 须与提交的相同。回放不核对 `payload_schema`，也不检查是否过期。
- 需要更细的断言时，在 `services/<服务短名>/tests/` 里写 `node:test` 测试，从 `@devdesk/domain-sdk/testing` 导入 `loadService`、`runService`、`stepService`、`assertOutcome`，不要自己写一个“假 Host”。
- 要证明自造的识别结果（多图、末尾空行、长文本、公式字面量等）得到正确的文件时，用 `materialDesk` 在测试里真正写出并回读，不需要启动 Host，也不需要另设流程步骤：`const desk = materialDesk(); const run = await runService(svc, { input, files, receipts: [识别回执, desk.run] });`，再用 `desk.read(run.last.effect.files[0], { sheet }).rows` 逐格核对（文字格的 `data.type` 为 `s`）。它执行的是平台处理材料的同一份代码，支持 `image_info`、`image_transform`、`word_read`、`word_write`、`sheet_read`、`sheet_write` 和 `workbook`。处理器要读上传的文件时，用 `materialDesk({ files: { <file_id>: { name, bytes } } })` 提供。
- 是否核对标准页面由 Host 决定，不写进设计稿。契约的 `frontend` 为 `internal` 或 `workbench` 时，Host 自动给试装计划加上 `page: "platform"`，核对平台目录和标准页面，缺少这份凭据就不能通过验收。`verification` 没有这个字段，设计稿写不了，也不需要写。
- 平台试装按用例的 `responses` 依次作答。服务没有需要确认的内容而直接完成时，不带更正的确认可以不用到，试装照常逐项核对结果，并在凭据里记为 `unasked`。带更正的答复必须被问到，否则试装失败。
- 公开用例全部通过后，平台试装自动运行平台场景，不用为它们写脚本，也不用请人代测。有一项不通过，候选就被退回，原因写明责任方是包还是平台。包要做到：
  - 同一输入再次办理能办结，或由服务用自己的错误码拒绝。写状态时带上读到的 `expected_revision`。
  - 没有交付的请求（写入前取消、文件存不下后取消）不影响下一件，下一件仍等于公开正例的预期。
  - 识别引擎没有应答时没有业务写入，恢复后同一请求办结。
  - 契约的 `ui.files.accept` 列出类型时，其他类型的真实文件在识别前拒绝，不写状态。
  - 他人访问、伪装或损坏的上传文件、取消后的文件和待确认问题由平台处理，同样在这里核对，包不用实现。
- 交付前运行 `devdesk-domain ci .`：依次 check、test、build，并打印每个服务的契约摘要和代码摘要。

## 5. 修改已有包（R10）

- 只改委托列出的服务的目录（`services/<服务短名>/`），以及显式升级的共享库。其他服务的 `service.json`、源码和测试一律不动。
- 改动的服务必须在自己的 `services/<服务短名>/` 目录里（包结构 v3）。它还内联在 `domain.json` 的 `services[]` 里时，先把它搬进 `services/<服务短名>/`（`service.json` + `src/handler.mjs`），其他服务原样保留；`devdesk-domain ci --changed` 会拒绝改动仍内联的服务。
- 用 `devdesk-domain ci . --baseline <基线 ZIP 或目录> --changed <服务短名,…>` 自查：未列出的服务契约摘要和代码摘要必须逐字节不变；共享库变化会列出受影响的服务，受影响却未列出的服务会让 `ci` 失败。
- 契约或代码摘要变了的服务：提升 `service.json` 的 `version`，或在它的 `CHANGELOG.md` 里写明这是兼容变更。

## 6. 模板与托管文件

- `package.json`、`build.sh`、`AGENTS.md`、`tests/package.test.mjs`、`.github/workflows/devdesk.yml` 是托管文件，内容由 SDK 模板决定，哈希记在 `.devdesk/template.json`。`check` 发现它们被改过就失败。
- 本地定制写在扩展点：`build.local.sh`（`build.sh` 结束时调用）、`AGENTS.local.md`（补充说明）。
- 升级模板：`devdesk-domain template upgrade`。它整份覆盖托管文件并显示差异，不合并本地改动。

## 7. 禁止事项

- 不要改已签契约里的服务 `id`、`version`、`modes`、业务 `id`；要改就退回定义阶段。
- 不要提交 `dist/`、`node_modules/`、`.env`、密钥或令牌。
- 不要用手工 ZIP、预构建的 `handler.mjs` 或原型代替源码；构建由 SDK 执行。
- 不要把测试数据、内部评审或留验答案写进包。
<!-- /devdesk-rules -->
