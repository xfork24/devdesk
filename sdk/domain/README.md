# 领域 SDK

领域 SDK 是构建领域包所需的全部输入：包格式 Schema、处理器引导模块、引用索引实现和 `devdesk-domain` 命令行工具。构建一个领域包只需要 SDK 制品、领域包目录、Node 和 Python（带 jsonschema）——不需要内核源码、Web 源码或本仓库的脚本。

| 路径 | 内容 |
|---|---|
| `cli/devdesk-domain.mjs` | 包开发、校验和签名命令，集群部署的离线预检 `preflight`，以及 `discover` 与 `compile-model` |
| `cli/usage-index.mjs` | 配置目录的引用索引；内核的检查脚本与领域包的构建共用这一份实现 |
| `lib/` | 包装配（读取 `domain.json` 与 `catalog/`）、引用索引、无依赖的 ZIP 读写 |
| `lib/layout.mjs`、`lib/bundle.mjs` | 包结构 v3：读取 `services/<服务>/service.json` 与 `shared/<库>/`，把每个服务链接成单文件并检查导入边界 |
| `lib/service-digests.mjs` | 每个服务的契约摘要和代码摘要（与 Host 同一算法）及 R10 对比 |
| `lib/transaction.mjs` | `@devdesk/domain-sdk/transaction`：生成并检查外部业务事务的 effect。v3 服务不能导入 npm 包，用法见[处理器指南](../../docs/onboard/runtime-handlers.md#外部业务事务) |
| `templates/package-v3/` | 基础模板；`lib/template.mjs` 负责 init、add-service、add-shared 和 template upgrade |
| `target/` | 目标系统的适配器模板与一致性测试（`devdesk-domain target`），见[接入目标系统](../../docs/sdk/target-adapter.md)。只进入 SDK 发行包，不进入领域仓库自带的构建 SDK |
| `rules/authoring.md` | 领域包编写规则的唯一来源（`devdesk-domain rules`） |
| `testing.mjs` | `@devdesk/domain-sdk/testing`：按 Host 的 service_step 协议运行服务并校验 effect |
| `tests/` | SDK 自身的单元测试（`node --test sdk/domain/tests/*.test.mjs`） |
| `worker/bootstrap.mjs` | 处理器引导模块，与 Host 内置的是同一份 |
| `schemas/` | 包格式、贡献、对象类型与配置源 Schema |
| `kernel/` | 内核目录与工程扩展目录（构建工具从中读取处理器工具定义） |
| `catalog.json` | 发行时由 `devdesk-host capabilities --describe` 生成的能力目录 |

```bash
./scripts/release/package.sh sdk          # 产出 devdesk-domain-sdk-<版本>.tar.gz
node sdk/domain/cli/devdesk-domain.mjs init <id>            # 包结构 v3，随后 add-service / add-shared
node sdk/domain/cli/devdesk-domain.mjs ci <DIR>              # check、test、build 和每个服务的摘要
node sdk/domain/cli/devdesk-domain.mjs check plugins/software-development --write
node sdk/domain/cli/devdesk-domain.mjs build plugins/software-development \
  --asset "$PWD/target/web/software:ui/web" --out dist/software-development.zip
```

新建的 v3 仓库在 `.devdesk/ci/` 携带构建 SDK 及校验文件，克隆后直接执行 `./build.sh`，运行 `./build.sh ci` 可检查、测试并构建。平台建仓和 SDK 初始化使用同一份模板。环境要求与离线构建方式见[构建说明](templates/package-v3/BUILD.md)。

维护者修改模板、规则或构建逻辑后，先运行 `node sdk/domain/cli/devdesk-domain.mjs template refresh-sdk`，再运行 `./scripts/release/package.sh sdk-template` 更新模板随附的 SDK。该压缩包复用发行版组装步骤，省略 Web 类型和模板内部的旧 SDK。已建仓库通过新版 SDK 的 `template upgrade` 同步脚本、配套 SDK 及哈希，仓库自有说明不会被覆盖。

`check` 按最终装配清单分别显示 L2 领域处理器和 L3 自带前端目标数。外部前端独立发布。`--no-ui` 用于检查和构建不含自带 L3 的 ZIP。`check` 校验格式与协议、Schema、扩展组协商、领域工具的命名空间与处理器、引用索引新鲜度（`--write` 刷新）。上述构建命令复用 `target/web/software` 中的 Web 产物，`--asset` 的相对目录按领域包目录解析，因此这里传绝对路径。完整契约与工具链参考见[领域开发 SDK 文档](../../docs/sdk/README.md)，首次开发可按[领域包上手指南](../../docs/onboard/README.md)搭建项目。回归测试见 `node --test tests/entrypoints/domain_sdk.mjs`，发行与独立构建见[测试索引](../../tests/README.md)。

## 读取确认的业务规则

由操作员在工作台核对并确认规则后，从「查看 DSL 与版本依据」复制会话 ID 和本轮摘要。使用该会话所属的 Host 和全新输出目录。

```sh
node sdk/domain/cli/devdesk-domain.mjs compile-rules "$SESSION" --global --digest "$DIGEST" --url "$HOST" --out "$DEST"
```

项目内讨论将 `--global` 替换为 `--project "$PROJECT"`。命令向 Host 查询当前确认，核对作用域、摘要、依赖顺序后，复用模型编译器输出对象、规范与交付类型。原文、约束、正反例、决定人及来源保留在 `discussion-rules.json`，应按原材料权限保管。输出仅供设计和审阅，不生成授权、执行器或工作流。派工前必须在原 Host 重新核对当前确认，跨项目传递另需授权。

## 再生成时保留项目改进

`compile-model` 携带 `--base-model`、`--url` 和 `--project` 时读取已保存的项目选择，以共同基线核对当前采用和新需求。固定流程通过 Host 核实 Standard 快照与覆盖项，将可精确表达的工具来源字段映射回模型。遇到同一字段双改、无法解释的结构变化或包含项目常量的改动时停止，避免覆盖现有规则。固定流程的上线继续使用对应的规范采用与发布流程。

对无固定流程的目标团队，项目内的个人 Skill 保留原引用。生成包只记录这组引用的摘要。若岗位职责、运行授权或对应的生成技能冲突，需要先在当前项目核对。执行 `select-model` 查看预演时，`project_methods` 会列出待保留的引用。批准确切预演后，SDK 在项目内绑定新岗位和原 Skill，再切换项目选择。原选择可通过采用回执回退。具体演练见[改进与再生成试验](../../tests/live/domain_onboarding/RSI.md)。

## 材料处理

当前工具是 `builtin-tool-material-process:6`。使用前从目标项目查询 `document_capabilities` 和 `ocr_options`，核对 `material_version`、`report_versions` 与授权修订。接口见[材料处理指南](../../docs/sdk/material-v4.md)。`process-materials` 可离线处理样例并评估校准表，`build-report` 可编译[多表规则 v2](lib/materials/plan-v2.schema.json)。项目内材料回执由 Host 按命令编号核对。

## 无页面服务和受管变更

在已有 `workbench.pages` 中声明 `"improvement"` 并授权 `query.workflow_improvement`，即可启用「系统改进」。例如 `"pages": ["execution", "improvement", "settings"]`。使用自定义工作台时从 `@devdesk/web-kit` 引入 `ImprovementWorkspace`，传入当前项目的 `request`、`projectId` 和 `route`，切换项目时按项目 ID 重建组件。设置页用 `ProjectImprovement` 的 `settingsOnly` 模式。写入权限单独声明，详见[改进查询合同](../../docs/design/reference/rpc.md)。

L2 业务身份由 `domain.json` 顶层 `businesses` 定义。每个业务有唯一的 `id`、`title` 和 `services`，后者逐项引用同包服务的 `id` 和整数 `version`。同一服务版本只能属于一项业务。服务契约、处理器和权限仍写入顶层 `services`。需要内置 L3 时，业务 `entry` 必须指向已绑定的页面文件。外部网站只使用服务协议。旧工作流、双表报表及由工作台生成的旧业务目录继续走原路径。

以下声明可保存为 `receipt.json`。它将输入的 `name` 映射为 `label`，拒绝空白名称，返回结构化结果和可下载的 JSON 回执。

```json
{
  "schema_version": 1, "kind": "service",
  "domain": {"id": "records-check", "version": "1.0.0", "revision": 1},
  "business": {"id": "echo", "title": "记录回执"},
  "service": {
    "id": "records-check.echo", "version": 1, "title": "记录验证", "modes": ["none"],
    "input_schema": {"type": "object", "additionalProperties": false, "required": ["name"], "properties": {"name": {"type": "string"}}},
    "output_schema": {"type": "object", "additionalProperties": false, "required": ["label"], "properties": {"label": {"type": "string"}}}
  },
  "mapping": {"label": "name"}, "nonempty": ["name"],
  "file": "receipt.json", "example": {"name": "Trial"}, "frontend": "external"
}
```

```bash
node sdk/domain/cli/devdesk-domain.mjs compile-model receipt.json --out records
node sdk/domain/cli/devdesk-domain.mjs test records
node sdk/domain/cli/devdesk-domain.mjs build records --out records-1.0.0.zip
```

`compile-model` 生成独立处理器和契约单测，默认不创建页面、岗位或工作流。可省略 `file`。指定 `frontend: "internal"` 时生成使用同一 L2 的试用页，并声明 `query.workspace`。此声明只支持标量字段映射、非空检查和直接交付。需要代码、交互或额外运行能力时走受托研发。模型须内联输入输出 Schema，禁止引用本地文件。

### 增设与修改

```bash
node sdk/domain/cli/devdesk-domain.mjs extend-team records \
  --baseline-package records-1.0.0.zip --patch change.json --out records-next
```

增量声明提供 `domain`、原 ZIP 的 `digest`、递增的三段 `version`、`business` 和修改范围内的 `services`。`intent` 为 `extend` 时业务标识必须全新，`modify` 时必须命中原业务。v2 包提供 `runtime` 时，`entry` 相对增量声明所在目录，指向完整的沙箱 MJS 模块，`handlers` 仅需补充新增处理器。v3 包不接受 `runtime`：`services` 中的契约写入 `services/<短名>/service.json` 并登记处理器，源码用 `modules` 列出，每项是相对增量声明所在目录的 `services/<短名>/src/*.mjs`，只能属于本次 `services` 所列的服务，不能改其他服务或 `shared/`。SDK 在新目录装配。旧处理器、其他业务、授权、原实体和目录修订必须保留。同一服务版本不能改变输入输出或扩大权限。受管升级保留旧 ZIP，重新提交时按新包执行，在途工作须先排空。

研发合入后，Host 在隔离导出中将仓库、工程项目、合入提交、相对目录和公开定义写入顶层 `source`，再用受管 SDK 构建、签名和核验。源码比对只允许这项受管来源信息存在差异。签名可信的来源才可以作为后续受管变更依据。

### 验证和交接

H1 的 `contract` 固定业务、服务、版本、交付模式、页面形态和权限。在 `service_schema` 明列输入输出 Schema、文件数及授权的操作、材料、依赖、资源，`requires_rpc` 列出获准的底层方法。未声明的附加权限默认为空。

`verification.kind` 为 `service` 时，至少填写 `business_id`、`service`、`version`、`result_fields`、`cases`、`pilot` 和 `first`。为正例、反例、独立留验分别提供不同输入和明确预期。拒绝样例的 `expected` 为空对象，`reason` 是应返回的业务原因。扩展或修改还需对既有服务逐项提供 `regression`，必要时用 `entry` 指定旧服务名、版本和待校验字段。上传样例通过 `files` 提供封存的名称、Base64 内容与 SHA-256，下载预期使用 `{"$sha256":"文件的 SHA-256"}`。试装执行器在临时 Host 上通过独立服务凭据提交、重放、查询和下载。每份回执绑定项目、候选摘要、请求号、输入、预期和实际输出。

H2 绑定试装通过的具体构建，H3 再核对原始签署、签名信任、活动摘要、项目配置、在途工作及服务授权。受管激活后，只有符合 `pilot.source`、`pilot.subject`、可选 `pilot.organization` 且持有项目对应 requester 授权的试点人员可以从网站发起首单。凭据单独签发，试点时限为 60 至 86400 秒。按 `first.input` 和可选的 `first.file_sha256` 上传并提交，查询结果、下载全部约定文件。Host 核对 `first.expected` 后更新批准范围内的服务映射，进入 `awaiting_discovery`。原试点账号重新调用 `service.list`，核实正式版本可见后进入 `handed_over`。接入工作流仍须核对独立验收岗的交接结论。仅在已签计划显式设置 `rollback_on_failure: true` 时自动回退，撤销或过期的凭据不会因此恢复。

[独立技术检查](../../tests/entrypoints/domain_service_release.py) 的 `--sdk-only` 只做本地装配、变更和错误候选检查。传入 `--host` 和 `--out` 后另启隔离 Host，验证服务请求与热切换。真实接入签署、委托和网站交接仍由接入验收核对。
