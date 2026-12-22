# 领域包源码编写（domain-package-authoring）

仅软件包交付委托适用。设计、实现、独立评审须逐项对照同一份 facts.acceptance_criteria（R1–R10）。设计先核对清单可安装性、字段、文件上下限、操作与公开用例。entity_types 键和 domain.state 的 fixed.type_ref 必须是完整的 包ID.实体名:版本，name 保留短名。实现先做 SDK check 和 ci。评审读取工作区检查点 acceptance_report，引用同一源码的 Host 已通过项，不重跑同项。失败按原因定点修正，环境故障报主管，未通过不得声称已通过。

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

委托里随需求描述一起给出**验收标准**，在任务说明的 `facts.acceptance_criteria` 里。它由 Host 按已签契约写出，不可更改。委托方构建时和你交付前的候选核验，都按它验收：你交付的包满足它，委托方就通过并继续往下走。包里写的不能少于，也不能多于它。

| 验收标准字段 | 包里怎么写 |
|---|---|
| `package_id` | `domain.json` 的顶层 `id` |
| `business` | `businesses[]` 登记签署的业务和服务版本，省略业务的 `entry` |
| `service.id`、`service.version` | `services/<服务短名>/service.json`；验收标准里的 `"handler":"string"` 表示 `handler` 写成字符串，`"internal":false` 表示 `internal` 不得为 `true`（写 `false` 或不写均可） |
| `service.modes` | `service.json` 的 `modes`，集合相同 |
| `service.input_schema`、`service.output_schema` | 原样写入同名字段（`description`、`title`、`$comment`、`examples` 不参与比对，`required` 顺序无关） |
| `service.materials`、`service.dependencies` | 原样写入；验收标准里是空数组就不写 |
| `service.ocr` | 原样写入（有序的识别引擎列表，顺序也要相同）；验收标准里没有就不写，平台默认只用 GLM-OCR（`ocr.local/1`） |
| `service.operations`、`service.resources` | 原样写入；验收标准里是 `null` 就不写 |
| `service.min_files`、`service.max_files` | 原样写入整数（没有上限）。`max_files` 不写则 Host 不接收任何文件 |
| `service.interactions` | 原样写入（交互协议）。处理器按它发起交互：同一 `role`、同样的 `actions`，答复按 `answer_schema` 解析；验收用例的 `responses` 就按它作答 |
| `requires_rpc` | `domain.json` 的 `requires.rpc`，集合相同 |
| `requires_extensions` | `domain.json` 的 `requires.extensions`，集合相同；验收标准里没有或是空数组就不写 |
| `first_package` | 首次交付才有：只有一个业务、只有这一个服务，`has_ui` 为 `first_package.has_ui` |
| `unchanged_services` | 修改已有包时才有（R10），见下 |

**修改已有包（R10，`unchanged_services`）**：基线包（`baseline_digest`）里除 `changed` 列出的服务以外，每个服务都必须原样保留：契约摘要（`services[]` 条目逐字不变）和代码摘要（它的 `services/<服务短名>/handler.mjs` 逐字节不变）都不能变，也不得删除。所以：

- 只改 `changed` 列出的服务的目录（`services/<服务短名>/`），以及显式升级的共享库（`shared/<库名>/`，同时提升 `lib.json` 的 `version`）。其他服务的 `service.json`、`src/`、`tests/`、`fixtures/` 一律不动。
- 共享库的改动会改变所有使用它的服务的代码摘要。受影响的服务若不在 `changed` 里，这次交付就会被拒；这时不要改共享库，把改动放进 `changed` 服务自己的目录。
- 用 `devdesk-domain ci . --baseline <基线 ZIP 或基线目录> --changed <服务短名,…>` 自查：它列出每个服务的两个摘要，共享库变更影响到哪些服务，未列出的服务有变化时失败。
- **评审口径**：改动不得超出委托列出的服务目录，以及显式升级的共享库。

把 `facts.acceptance_criteria.service` 存成仓库外的 JSON 文件（例如 `/tmp/service_schema.json`），逐项与 `service.json` 对照。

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

本地全部通过再提交。验收标准之外不会有别的验收；留验用例不决定这次交付是否合格。

## 3. 离线自检（交付前必须跑）

1. 找 SDK：平台把 Host 正在用的同一份 SDK 只读挂进开发容器，`devdesk-domain` 就在 PATH 上（`DEVDESK_SDK`、`DEVDESK_PYTHON` 已设好），直接运行即可；它和候选核验用的是同一份 SDK、同一套规则。格式拿不准时，从 `$DEVDESK_SDK` 自身、父目录、上两级目录依次查找同时包含 `schemas/` 和 `kernel/` 的目录。平台开发容器中读 `/opt/devdesk/toolchain/schemas/`（例如 `domain-package.schema.json`、`domain-entity-types.schema.json`、`domain-service.schema.json`），以 schema 为准，不要猜。
   - SDK 由平台离线提供，不要用 npm install 或 npx 下载。自定义测试沿用 tests/package.test.mjs 的动态导入方式 `await import(process.env.DEVDESK_SDK_TESTING ?? "@devdesk/domain-sdk/testing")`。开发容器及 SDK 测试命令会设置此变量。
2. 在包根目录运行 `devdesk-domain ci .`，必须 exit 0。它依次做 check（含导入边界和托管文件检查）、test（握手、样例回放和全部 `node:test` 测试）、build，并打印每个服务的契约摘要和代码摘要。修改已有包时加 `--baseline <基线> --changed <服务短名,…>`（见第 2 节 R10）。
3. 找不到 `devdesk-domain` 时，明确说明"SDK 不可用，未运行 ci/check/build"，并按第 2 节逐项手工核对；这不能代替 SDK 的 `ci`，候选核验仍会用 SDK 构建。
4. 使用平台材料操作时，请求形状、单次数量上限和回执结构以文末 SDK 编写规则为准。输入可能有多件时，按件保持顺序和对应关系，某件没有结果也要保留它的位置。测试至少覆盖多件输入、其中一件无结果、超过单次上限的分批。只有明确授权的原件才可交给 material.process 做真实校准。缺少原件时先核对委托提供的公开参数，必要时向委托方询问。禁止索要封存用例或真值，也不能把夹具等同于真实处理结果。
5. state_put 有并发重读逻辑时，须明确请求 `on_conflict: "receipt"` 才能收到 conflict 回执。用实际的冲突回执验证重读、旧答复和重复写入的处理。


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
5. **平台记录复核页（仅当契约要求输出逐格置信度时适用）**：置信度列表元素为 `{row, field, confidence, box, file}`。`row` 默认从 1 起，`confidence` 可为 `null`，`box` 是对象 `{x,y,w,h}`（材料回执里的 `rect` 数组须转换），`file` 是本次提交文件的序号，从 0 起，试装会核对它没有越界。交互 `data` 默认用 `rows` 给出各行当前值，用 `keys` 给出待确认格 `{key:"<行号>:<字段>", current, confidence, box, file}`，可选 `cells` 给出全部格。契约的 `ui` 改了字段名时以契约为准。答复是文本映射，只含需更正的格，未出现的格按当前值确认。
6. **本地测试**：逐条断言已签契约的输出、人工参与条件和跨请求规则。

## 附：SDK 编写规则

以下区块由 `devdesk-domain rules --write` 生成，勿手改。

<!-- devdesk-rules sha256=260cceed5d6c -->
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
- `effect.kind` 取：`complete`（`files` 是 file_id 数组，`result` 符合 `output_schema`）、`fail`（`code`、`message`）、`interaction`（`role`、`actions`、`data`、`schema`；需要 `interactive` 模式）、`file`（`name`，加 `content` 或 `content_base64`）、`material`（`operation` 必须在契约 `materials` 里）、`wait`（`seconds`）、`continue`，以及 `business`、`workflow`、`call`、`observe`、`adopt`、`cancel_call`、`answer`、`forward`。
- 在设计、编码、独立评审使用同一份已签的 `acceptance_criteria`。跨请求状态操作 `state_get` 用 `query/query.domain.entity`，`state_put` 用 `command/domain.entity.put`，`fixed.type_ref` 须逐字等于 `entity_types` 文件中的完整键（如包 `demo` 的 `demo.batch:1`）。不能只写本地名、文件路径或省略版本。此前首次建包的签署稿若仅含裸名，只能对应同名、唯一的本包首版类型；代码与测试均使用全名。不要改变权限和业务字段。
- 开发提交前运行 `devdesk-domain ci .`。需要自行处理并重试 CAS 冲突时，写操作显式附带 `on_conflict: "receipt"`。recognize 一次可以传入本请求的全部图片和全部区域，数量不限，由平台分批调用识别引擎。所有图片共用同一份区域列表，不要按图片重复区域。结果 `materials` 按传入图片的顺序返回，每张图的 `regions` 按传入区域的顺序返回。识别引擎由 `service.json` 的 `ocr` 按先后顺序选择（`ocr.local/1` 即 GLM-OCR、`ocr.lighton/1`、`apple_vision`、`tesseract`），不写时为 GLM-OCR；处理器不能另选，平台也不会换用清单外的引擎。所选引擎都没有返回时由平台以技术失败结束本步骤，处理器不会收到空结果。
- 使用 `state_get` 或 `state_put` 时，Host 在顶层提供服务范围内稳定的 `requester_id` 与受理时间 `created_at`（Unix 毫秒值）。校验跨请求操作人时比较原记录和当前请求的 `requester_id`。业务输入不能证明身份。测试夹具也可在顶层指定这两个字段。
- `complete.files` 接收本请求已生成的文件 id 数组。用 `material` 效果生成的文件取 `receipt.output.file_id`。例如 `sheet_write` 传 `filename` 和 `document.sheets`，已有回执即可交付。处理器自产的文件先返回 `file` 效果，再取 `receipt.file_id`。
- 拒绝时抛出带 `code` 的 Error：`Object.assign(new Error(message), { code })`。

## 4. 测试

- 每个服务至少有 `fixtures/` 里的一个正例和一个反例。`tests/package.test.mjs`（托管文件）会用 SDK 的测试夹具逐个回放，源码和链接后的单文件各跑一遍。
- 需要更细的断言时，在 `services/<服务短名>/tests/` 里写 `node:test` 测试，从 `@devdesk/domain-sdk/testing` 导入 `loadService`、`runService`、`stepService`、`assertOutcome`，不要自己写一个“假 Host”。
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
