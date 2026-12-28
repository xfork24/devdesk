# 领域服务规范 v1

本文规定一个领域服务对外和对内的约定：契约写在哪里、代码放在哪里、外部应用怎么调用、改动怎么验收、新版本怎么上线、用户怎么反馈。调用细节见[领域服务接入参考](domain-service-api.md)，委托开发时两侧怎么验收见[委托的验收标准](../service-package-acceptance.md)。第 1、2 节对开发 Host 和集群运行时都适用，第 3 至 6 节讲开发 Host，生产环境的调用与上线见[运行时手册](../../runtime/README.md)。

## 1. 服务契约：只定义一次

- 一个服务的契约是 `domain.json` 里 `services[]` 的一项，格式是 `schemas/domain-service.schema.json`。它和 `domain-package.schema.json` 的服务项完全相同，由契约测试保证。
- 契约写明：`id`、`version`（整数）、`title`、调用方式 `modes`（`none` 静默、`interactive` 交互）、`input_schema`、`output_schema`、交互协议 `interactions`（角色、动作、`answer_schema`）、文件范围 `min_files`/`max_files`/`materials`、查询和命令 `operations`/`resources`、对其他服务的调用 `dependencies`。
- 涉及外部能力的声明：
  - `transactions`：外部业务操作，每项写明逻辑目标、载荷格式、业务键、可否补偿、重试上限和可选的 `saga`。字段说明见[业务事务](../../runtime/transactions.md)。
  - `recognition`：识别要求，`contract` 固定为 `ocr/1`，必填 `regions` 和 `capabilities`，可选 `strategy`（`quality`、`cost`、`latency`）、`lock`（固定提供方、模型或修订）、`allow_external`、`min_quality_bps`、`min_idempotency_secs`、`reconcilable`。集群按它在部署绑定的提供方中选择。开发 Host 读取的是另一个字段 `ocr`，即按顺序尝试的本地识别引擎。
  - `resources.execution_v1`：执行时需要的效果、岗位、Skill、模型、工具、内部服务和审批人数，部署前由[预检](../../runtime/releases.md)与目标环境的授权逐项比对。
- 契约只写逻辑名和业务要求。服务地址、凭据和具体提供方由运行环境配置。
- 可选的说明字段：`description`（服务做什么、何时用）、`slo`（承诺的 `completion_p50`、`completion_p95`，单位秒，以及 `success_rate`，取值 0–1）和 `examples`（示例输入，SDK 检查时按 `input_schema` 校验）。它们显示在[领域服务页](service-page.md#领域服务页)，不属于接口：只改这些字段不影响已有的服务绑定，也不参与委托验收。承诺值没有依据时不要写。
- 下面这些都从这一份契约读，不另写一份：JSON-RPC 和 REST 两种绑定的参数校验、`service.describe` 的输出、按服务版本生成的 OpenAPI、委托的验收标准（R2–R7 就是"交付的契约等于已签契约"）、Host 运行时对输入输出的校验。

## 2. 代码：一个服务一个目录（包结构 v3）

```
domain.json                           包元数据：id、version、businesses、requires、runtime、template
services/<服务短名>/service.json       服务契约（domain-service.schema.json），id 为 <包 id>.<服务短名>
services/<服务短名>/src/handler.mjs    该服务的入口，可以 import 本目录 src/ 下的私有模块和声明过的共享库
services/<服务短名>/tests/*.test.mjs   该服务的测试（SDK test 运行，不进 ZIP）
services/<服务短名>/fixtures/*.json    按 Host 协议回放的样例（模板的包级测试入口运行，不进 ZIP）
services/<服务短名>/CHANGELOG.md       该服务的变更记录
shared/<库名>/lib.json                 { name, version（semver）, exports（公开名称） }
shared/<库名>/src/index.mjs            共享库的唯一公开入口
runtime/worker.mjs                    没有服务契约的扩展钩子；全部处理器都在 services/ 下时由 SDK 写占位
.devdesk/template.json                模板版本和托管文件哈希
ui/                                   业务页面
```

- 契约写在 `services/<服务短名>/service.json`，SDK 的 `check/test/build` 把它合并进清单的 `services[]`。ZIP 里的清单与 v2 形状相同，Host 不需要知道源码是哪种结构。`domain.json` 里内联的 `services[]` 仍然有效，但一个服务只能写在一处。
- `service.json` 可以多写三项只在源码里的字段：`uses`（`shared` 用到的共享库及 semver 约束，`services` 调用的服务）、`owns`（拥有的实体类型和资源）、`limits`（内存、超时、并发）。当前 v3 包构建器只使用 `uses` 做构建并会在合并清单时剥离这三项源码字段，不影响契约摘要；集群 Runtime 已支持读取清单中保留的 `limits.concurrency`（见[部署](../../runtime/deployment.md#runtime-专用字段)），`owns` 与完整 `limits` 透传由后续隔离阶段启用。
- `domain.json` 的 `runtime.handlers.<处理器>.entry` 写 `services/<服务短名>/handler.mjs`。这个文件由 SDK 构建生成：入口连同它的私有模块和声明过的共享库链接成一个文件，Host 的 worker 仍只挂载一个文件，协议不变。链接器逐字保留各模块源码（只去掉 import 语句和 export 关键字），所以函数源码、行为都不变。
- 导入边界在构建时检查：服务只能 import 自己的 `src/` 和 `uses.shared` 声明过的库（`#shared/<库名>`）；不能 import 其他服务、未声明的库、库的内部文件、包外文件、`node:` 模块或 npm 包。违规构建失败，并指出文件和行号。
- 每个模块在自己的 worker 里运行（worker 按包摘要和模块路径区分）。一个服务的模块加载失败或卡死，不影响同包的其他服务；模块之间不共享内存状态。
- Host 和 SDK 都要求模块是 `services/` 下的 `.mjs` 文件且在包内；SDK `test` 逐个模块握手（用链接后的单文件，与 Host 运行的字节相同），核对它导出的处理器正好是清单里归它的那些。
- 每个服务有两个摘要（`service_manifest` 的 `service_digests`，键为 `id:version`）：契约摘要是它在 `services[]` 里的条目（按键排序的紧凑 JSON 的 SHA-256），代码摘要是它的模块字节，v3 即链接后的单文件。SDK 的 `devdesk-domain digests`/`ci` 用同一算法，两边共用 `sdk/domain/tests/fixtures/service-digests.json` 用例表。改一个服务不会改变别的服务的摘要；改共享库会改变所有用到它的服务的代码摘要，`ci --baseline` 的报告按库列出受影响的服务。共用 `runtime/worker.mjs` 的旧包服务共用一个代码摘要。
- 旧包用 `devdesk-domain migrate --to v3` 迁移。迁移会把代码摘要按打包口径重新计算一次（基线切换），契约摘要不变。

## 3. 外部应用怎么调用

- 两种等价绑定，落到同一个处理入口：
  - REST（对外推荐）：`/v1/projects/{project}/services/{service}/versions/{version}/...` 和 `/v1/requests/{id}/...`，标准 HTTP 状态码，错误是 RFC 9457 `application/problem+json`，`Idempotency-Key` 请求头做幂等。每个服务版本提供生成的 OpenAPI 3.1 文档。路由表见接入参考的"REST 绑定"一节。
  - JSON-RPC：`POST /rpc` 的 `service.*` 方法，保持兼容。
- 事件：单个请求的 SSE、按服务版本（且只含调用方能看到的请求）的 SSE，以及 Webhook（HMAC-SHA256 签名，至少投递一次）。三者用同一份事件目录。
- 凭据：`Bearer ds_…`。令牌可以只覆盖一个服务版本，也可以覆盖同一业务的一组服务版本。令牌不存在时报 `unauthenticated`，过期、吊销或已轮换报 `grant_expired`，范围不符报 `permission_denied`。
- 不在本版范围：公开服务名寻址（仍按项目 id）、Host 内置 TLS、OAuth2/PKCE、调用方自助注册、生成各语言客户端。

## 4. 改动：只改被委托的服务

- 修改已有业务时，委托的验收标准带 `unchanged_services`（R10）：基线包里除被修改服务以外的每个服务，契约摘要不变；有独立模块的，模块路径和代码摘要也不变；不得删除。两侧各自从基线归档读出摘要比对。
- 软件开发的编写技能（domain-package-authoring）要求按包结构 v3 分目录，改动不得超出委托列出的服务目录，以及显式升级的共享库；提交前用 `devdesk-domain ci . --baseline <基线> --changed <服务短名,…>` 自查，未列出的服务两个摘要必须逐字节不变。编写规则以 SDK 为唯一来源（`devdesk-domain rules`）。
- 公开验收用例由 Host 在实施方候选核验时跑一次，委托方采信 Host 出具的验收回执（见验收标准文档的"验收回执"一节）。

## 5. 上线：只等被替换的服务排空

- 新包上线时，Host 比较新旧两包的每个服务：契约摘要、代码摘要、模块都相同，且不调用其他服务的服务，是"不变服务"（`steady_services`，在构建时算出并记入候选）。
- 不变服务在切换前后都可以继续处理请求：在旧包上开始的请求继续用旧包里同样的代码做完，它的业务步骤也不再因"接单版本已变化"失败。
- 被替换的服务必须先排空：H3 预核、构建和激活前都按实时的在途请求数检查，只拦被替换的服务。在途请求数是流量，不再写进上线基线指纹，所以不变服务的请求进出不会让已复核的基线失效。
- 回滚仍是整包回滚，等全部服务排空。
- 不在本版范围：按客户组织灰度、多客户同包（需要组织隔离）、上线后自动冒烟与自动回滚、向调用方推送"新版本已发布/旧版本将下线"事件。

## 6. 反馈：用户的问题带着证据进入领域接入

- 调用方对自己能看到的请求提交反馈：`service.feedback`（REST：`POST /v1/requests/{id}/feedback`），类别 `usage`（使用问题）、`data`（数据问题）、`defect`（缺陷）、`change`（需求变更）、`new`（新业务），附描述和期望结果，按 `command_id` 幂等。
- Host 自动记下这次请求的服务版本、包摘要、状态、输入和结果的摘要、错误，并在该请求上记一条 `request.feedback` 事件。
- 运营方用 `service.feedback_list` 列出某个项目的反馈并分诊。需要调整业务时，向领域接入的 `domain-onboarding.lifecycle` 提交 `intent: modify`，带上 `previous_request_id` 和要回应的 `feedback_ids`；这两项写进接入事项，后续的 H1、委托和上线都能追溯到原始反馈。
- 不在本版范围：与领域接入角色的长期沟通线程、按组织边界脱敏、自动分诊。
