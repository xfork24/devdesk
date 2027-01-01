# AGENTS.md

托管文件：由 `devdesk-domain template upgrade` 整份覆盖，不要手改。本仓库自己的补充说明写在 `AGENTS.local.md`。

下面的编写规则由 SDK 生成，与 `devdesk-domain rules` 的输出相同；SDK 升级后运行 `devdesk-domain template upgrade` 刷新。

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
