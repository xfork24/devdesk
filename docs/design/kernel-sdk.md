# 内核 SDK 契约

| 项 | 内容 |
|---|---|
| 版本 | Host 0.6.0，领域协议 2，清单格式 2 |
| 合同来源 | [清单 Schema](../../schemas/domain-package.schema.json)、[Host 能力目录](../../crates/core/src/domain_protocol.rs) |
| 变更记录 | [架构独立性改造](../plans/arch-independency/EXECUTION.md) |

## 1. 定位与原则

内核定位为**领域无关**。它定义通用概念并提供运行它们所需的全部机制；任何具体行业的词汇都不进入内核的协议、端口和通用引擎。

| 归属 | 内容 |
|---|---|
| 内核定义 | `model`、`model_provider`、`model_catalog`、`harness`、`sandbox`、`tool`、`permission_profile`、`workflow`、`delivery_type`、`spec`、`standard`、`role`、`capability`、`agent`、`skill`，以及会话、工作流引擎、权限、存储、对象、证据门禁、只读处理器运行时、客户端协议 |
| 内置扩展模块 | 工程：Git、GitHub、测试、代码工作区。它随 Host 发布，通过与其他扩展相同的接入点注册，只有领域包声明依赖时才启用 |
| 领域包 | 流程配置、对象类型、只读处理器、页面、领域自己的工具定义 |

五条原则：

1. **单向依赖。** 领域包依赖契约；内核与扩展模块实现契约。`crates/` 的非测试代码中不出现任何领域包的标识、目录或内容形状。
2. **单一入口。** 内核向领域暴露的所有东西集中在一个目录，文档、Schema 与 Rust 校验同源。
3. **显式协商。** 领域包声明依赖，Host 暴露能力目录，安装期逐项核对。
4. **分层暴露。** 任何领域都需要的、内核随版本提供的、只有部分领域需要的，分三层并分别带版本。
5. **机器守卫。** 依赖方向和分层由检查脚本保证，不靠约定。

不做兼容层。清单格式 1 的包（含已发布的 software-development 0.5.2）被新 Host 拒绝并给出明确原因；软件开发包随内核以新格式重发。

## 2. 分层

| 层 | 内容 | 版本 | 使用者 |
|---|---|---|---|
| L0 协议核心 | 包格式、配置模型、对象类型与关系、工作流执行器、只读处理器、证据门禁、贡献、通用平台工具 | `domain_protocol` 主版本 | 所有领域 |
| L1 内核能力目录 | Host 列出自己提供的平台处理器、内核输入、RPC、worker 运行时 | 随 Host 版本 | 所有领域，用于协商 |
| L2 扩展组 | 工程等按需能力，每组一个标识和版本 | 组自带版本 | 声明依赖的领域 |

## 3. 包格式

清单格式为 2。与格式 1 的差异集中在四处：新增 `domain_protocol` 与 `requires`；工程钩子移入 `extensions`；`core` 的取值改为能力目录中的名称；呈现目标的 `api` 改为 `sdk`。

```json
{
  "format": 2,
  "id": "ecommerce-outbound",
  "version": "0.1.0",
  "domain_protocol": 2,
  "requires": { "host": "0.6.0", "handlers": ["workflow.start"], "extensions": [] },
  "files": { "runtime/worker.mjs": "<sha256>" },
  "entity_types": "configurations/entity-types/outbound.json",
  "runtime": {
    "entry": "runtime/worker.mjs",
    "handlers": {
      "ecommerce-outbound.order.validate": {
        "core": "domain.entities",
        "entities": { "types": ["ecommerce-outbound.stock-item:1"], "max_items": 200 },
        "input_schema": {}, "output_schema": {}
      }
    }
  },
  "extensions": {},
  "ui": { "contributions": "ui/contributions.json", "targets": [] }
}
```

| 字段 | 含义 |
|---|---|
| `format` | 常量 2 |
| `domain_protocol` | 与 `/capabilities` 的 `domain_protocol` 主版本一致 |
| `requires.host` | 可选的最低 Host 版本，例如 `0.6.0` |
| `requires.handlers` | 包内工具定义和工作流引用到的平台处理器。由构建工具从包内容计算，不手工维护 |
| `requires.extensions` | 需要的扩展组，形如 `engineering.git/1` |
| `requires.rpc` | 可选。页面会调用的领域相关 RPC |
| `runtime.project_connection` | 保留。解析项目接入参数的处理器，任何领域都可能需要 |
| `extensions` | 按 L2 扩展组声明的钩子，见第 6 节 |

ZIP 最多 2 MiB，解压后最多 8 MiB，最多包含 512 个 ZIP 条目。清单记录每个文件的 SHA-256，处理器名称、对象类型和贡献 ID 使用 `{id}.` 前缀。示例省略了部分资源、摘要和处理器 Schema，完整声明见[电商出库领域清单](../../plugins/ecommerce-outbound/domain.json)。

领域包的配置包清单在安装时套用与出厂资源相同的 Schema，消除两种校验深度。

## 4. 能力目录与版本协商

建立会话后，`GET /capabilities` 返回用于协商的字段。下例仅列部分可用项。

```json
{
  "version": "0.6.0",
  "domain_protocol": 2,
  "package_format": 2,
  "platform_handlers": ["configuration.catalog", "entities.create", "workflow.start"],
  "core_inputs": ["domain.entities"],
  "extensions": [
    { "id": "engineering.git", "version": 1,
      "handlers": ["git.source.publish"], "core_inputs": ["engineering.git.snapshot"],
      "hooks": ["worktree_branch", "pull_request_creation"], "provided_inputs": [] },
    { "id": "engineering.tests", "version": 1,
      "handlers": ["tests.run"], "core_inputs": [],
      "hooks": ["test_discovery"], "provided_inputs": ["test_configuration"] }
  ],
  "rpc": ["query.domain.active", "query.domain.entities"],
  "worker": { "image": "sha256:…", "runtime": "node-24", "timeout_seconds": 15, "memory_mb": 128 }
}
```

安装时的核对与错误：

| 检查 | 失败时的错误码 | 错误信息包含 |
|---|---|---|
| `format` 与 `domain_protocol` | `domain_protocol_unsupported` | 包的格式与协议版本、Host 支持的版本 |
| `requires.host` | `host_version_unsupported` | 包要求的最低版本与 Host 版本 |
| `requires.handlers` | `handler_unsupported` | 缺失的处理器名 |
| `requires.extensions` | `extension_unavailable` | 缺失的扩展组及其版本 |
| `requires.rpc` | `rpc_unsupported` | 缺失的方法 |
| 引用了扩展组提供的源或处理器，但没有声明依赖 | `extension_unavailable` | 被引用的源、它所属的扩展组 |

只有声明了 `engineering.tests/1` 的领域可以引用 `tests.run`，只有声明了 `engineering.git/1` 的领域可以使用 `engineering.git.snapshot`。离线命令 `devdesk-host capabilities --print` 将版本以 `host_version` 写入 SDK 的能力快照。

## 5. 配置模型

配置源使用 `identity:revision` 引用、根部引用字段与 `_file` 正文内联。源模型和默认选择见[配置源与工作标准](configuration.md)。

| 提供者 | 资源位置 | 标识前缀 | 何时可用 |
|---|---|---|---|
| 内核 | `kernel/core/` | `builtin-` | 始终 |
| 工程扩展模块 | `kernel/engineering/` | `engineering-` | 领域包声明了对应扩展组 |
| 领域包 | 包内 `configurations/` | `{id}.` | 包激活时 |

内核处理器的工具定义随内核发布。`configuration.*`、`workflow.*`、`project.*` 等处理器的定义从软件开发包迁到 `kernel/core/tools/`；`tests.*`、`git.*`、`workspace.*` 的定义迁到 `kernel/engineering/tools/`。领域包只发布两类工具定义：领域自己的，以及采用关系。

## 6. 扩展组

工程钩子从清单顶层移入 `extensions`，键为扩展组：

```json
"extensions": {
  "engineering.git/1": { "handlers": { "worktree_branch": "…", "pull_request_creation": "…" } },
  "engineering.tests/1": { "handlers": { "test_discovery": "…" },
                           "resources": { "reporters": { "node_test": "runtime/…" } } }
}
```

`runtime.project_connection` 可声明项目接入处理器。`engineering.git/1` 注册 Git 与工作区处理器、内核输入和 `.git` 受保护目录。`engineering.tests/1` 注册测试处理器、报告器及 `test_configuration` 输入。领域包仅能使用已声明依赖的扩展能力。各 Harness 按 provider 登记自身的项目级配置路径。

扩展描述符由 Host 装配。它列出平台处理器及 `ToolSemantics`、内核输入、钩子、资源集合和工作流输入提供者。安装时核对绑定的钩子、资源集合及处理器 Schema。若钩子指定内核输入，绑定处理器必须声明相同的输入。领域包通过包清单使用扩展。

执行前还会核对当前项目是否声明该处理器所属的扩展组，配置目录中存在工具定义并不授予执行资格。内核按 `ToolSemantics` 判断只读调用、网络、运行时租约、工作区快照和副作用核对类别。新增工程实现通过扩展注册这些属性，业务包通过 `requires.extensions` 采用。 [处理器注册](../../crates/core/src/handler_registry.rs) · [工程描述符](../../crates/engineering/src/lib.rs)

## 7. 处理器运行时

**入口是纯模块。** 领域入口只导出处理器表，不处理标准输入输出：

```js
export const handlers = {
  "ecommerce-outbound.order.validate": (input, core) => { /* 返回结果或抛出 DomainError */ },
};
```

读写标准输入输出、校验、错误封装由内核提供并挂载进容器的引导模块完成。基线中“处理器列表必须按字典序返回”“不能向标准输出写任何别的内容”等隐式规则随之消失。

**错误可以传回。** 处理器可以抛出带代码和信息的错误，Host 将其映射为 RPC 错误 `domain_handler_rejected`，保留代码与信息。验证器拒绝放行不是错误，仍是正常结果 `{allowed: false, reason}`。

处理器沙箱的限制可从能力目录的 `worker` 读取。

| 项 | 取值 |
|---|---|
| 网络 | 无 |
| 文件系统 | 只读；只挂载入口与引导模块 |
| 资源 | 内存 128 MiB、1 CPU、48 个进程 |
| 时间 | 宿主侧 15 秒 |
| 依赖 | 单文件，无本地 import 和 npm 依赖 |

**内核输入是开放的。** `core` 的取值来自能力目录：

| 名称 | 提供者 | 选择声明 | 返回 |
|---|---|---|---|
| `domain.entities` | 内核 | `types`、`max_items` | 本项目内这些类型的对象及工作流摘要，最多 200 项、512 KiB，截断时返回 `truncated` |
| `engineering.git.head` | 工程扩展 | 无 | `{"head":"<oid>"}` |
| `engineering.git.snapshot` | 工程扩展 | `git_snapshot` 中声明文件和搜索条件 | 包含提交标识、文件读取结果和搜索结果的仓库快照 |

`domain.entities` 为领域处理器提供项目内的通用对象输入。电商出库处理器用它读取库存、仓库和承运商。 [电商出库流程](ecommerce-outbound.md)

## 8. 工作流扩展点

工作流支持 `agent`、`tool`、`workflow` 和 `control` 四类执行器，并由内核管理人工确认、补充输入、返工、评审策略和调度预算。

**领域工具成为一等工具。** 工具定义新增 `implementation: "domain"`，带领域命名空间下的 `qualified_name` 和 `handler`：

```json
{ "type": "tool", "identity": "ecommerce-outbound.tool-order-validate", "revision": 1,
  "data": { "qualified_name": "ecommerce-outbound.order-validate", "implementation": "domain",
            "handler": "ecommerce-outbound.order.validate", "input_schema": {}, "output_schema": {} } }
```

它既可以作为工具执行器步骤，也可以被 Capability 采用后由 Agent 直接调用。基线中唯一的入口 `domain.read` 及其固定的 `{handler, input}` 参数随之移除。

领域工具在 Agent 调用路径上是单独的一类，不能落进既有两类的任何一类。它进入冻结锁的工具集合，按 `qualified_name` 匹配；调用走平台只读准入，需要工作流执行归属或 controller 授权；由领域处理器执行，并受第 7 节的沙箱限制。原生工具通道和宿主工具桥使用冻结的工具定义与调用名称。

工作流以 `operation_evidence` 声明门禁。以下示例来自[订单接纳工作流](../../plugins/ecommerce-outbound/catalog/workflows/ecommerce-outbound.workflow-order-placement-v2.json)。

```json
"operation_evidence": {
  "order-acceptance": {
    "verifier": "ecommerce-outbound.order.authorize",
    "context": { "order_number": { "from": "input", "port": "order", "pointer": "/order_number" } },
    "sources": {
      "order_check": { "source": { "step": "validate", "port": "order_check", "pointer": "" } },
      "order_review": { "source": { "step": "review", "port": "order_review", "pointer": "" }, "human_confirmation": true },
      "corrected_order": { "source": { "step": "review", "port": "corrected_order", "pointer": "" } },
      "sales_order": { "source": { "step": "accept", "port": "sales_order", "pointer": "" } }
    },
    "checks": {
      "ecommerce-outbound.order-accept": ["order_check", "order_review", "corrected_order"],
      "$completion": ["order_check", "order_review", "corrected_order", "sales_order"]
    }
  }
}
```

| 项 | 含义 |
|---|---|
| `verifier` | 本包注册的处理器 |
| `context` | 通过 JSON Pointer 从归属对象、工作流输入、操作参数或平台事实取值 |
| `sources` | 事实来自哪个步骤端口，可标注它须是平台操作或人工确认 |
| `checks` | 以工具的 `qualified_name` 或 `$completion` 为键，列出操作需要的证据 |

触发时机：步骤派发前，以及工作流完成前。验证器收到 `{contract, operation, context, facts}`，返回 `{allowed, reason}`。拒绝时步骤进入阻塞并保留原因，事实没有变化之前不自动重试。`facts` 条目有 JSON Schema，并与 Rust 类型做一致性测试。若合同 `sources` 指向带执行条件（`condition != Always`）的步骤且该步骤合法进入 `skipped`，内核在工具派发与 `$completion` 校验中跳过其必需性检查并从 `facts` 中省略该条目，由领域验证器按业务条件决定是否放行（P3 实测补齐）。

工作流输入可以通过 `provided_by` 指定提供它的扩展组。扩展已启用且登记了相应输入时，Host 自动填充该输入，例如工程测试的 `test_configuration`。

**对象与归属。** 内核的工作归属只有两种：项目和领域对象。Feature、Task 不再是内核类型，它们成为软件开发包的对象类型。授权的 Agent 或工具步骤可调用 [`entities.create`](reference/tools-and-primitives.md#领域对象与输入材料)，在项目内批量创建对象和关系。

## 9. 对象与项目

| 接口 | 说明 |
|---|---|
| `domain.entity.put`、`query.domain.entity` | 人工读写，类型不可变，工作流提交的对象不可覆盖。读取使用项目库当前修订 |
| `domain.entity.delete` | 人工按确切修订删除。引用目标、已有流程记录的对象和工作流提交的产物受保护，删除结果保留版本标记 |
| 对象类型、关系、工作流绑定 | 关系按声明校验类型与基数，关系图必须无环。工作流完成时用已接纳的产物创建交付对象 |
| `query.domain.entities` | 按类型分页列出对象，每页最多 100 条，附带在途和最近一次工作流的摘要 |
| `domain.project.create` | 领域可用 `project_connection` 处理器解析项目接入信息 |
| `domain.project.remove` | 无在途工作流时移除领域项目 |

项目是工作范围：标识、标题、所属领域、存储位置和配置。仓库、主分支这些是工程扩展对接入信息的解释，不是内核的概念。

## 10. 领域包的构建与脚手架

**SDK 制品。** 内核构建额外产出一个制品 `devdesk-domain-sdk-<版本>`，包含：

| 内容 | 用途 |
|---|---|
| `schemas/` | 包格式、贡献、对象类型、配置包与配置源的 JSON Schema |
| `worker/bootstrap.mjs` | 处理器引导模块，与 Host 内置的是同一份 |
| `web/` | 从 Web Core 源码生成的 Web SDK 和 Kit 类型声明。运行时 ES 模块随 Web Core 发布，见 [Web SDK 契约](web-sdk.md) |
| `vite.mjs`、`eslint.mjs`、`tsconfig.web.json` | 领域页面的构建、边界检查和 TypeScript 基线 |
| `catalog.json`、`kernel/` | Host 能力快照、内核和工程扩展的配置资源 |
| `cli/` | `devdesk-domain` 命令行工具 |

**领域目录是声明式的。** 每个领域包根目录有一个 `domain.json`，描述标识、版本、依赖、处理器声明、扩展钩子和呈现目标。配置源仍然按类型放在 `catalog/`。两个内置领域的 `build.py` 调用 SDK CLI 封装运行端、配置和已构建的 Web 资产。

**`devdesk-domain` 命令：**

| 命令 | 作用 |
|---|---|
| `init <id>` | 生成 `domain.json` 和最小 `ping` 处理器。页面与构建配置可按[上手指南](../onboard/README.md#3-给同一个包加一个-web-页面)加入 |
| `check` | 归属与引用闭合、命名空间、引用索引、Schema；从源引用推导 `requires.handlers`，用 `--write` 更新引用索引 |
| `build` | 校验并生成 ZIP；以 Host 安装校验作为最终判定 |
| `verify --url <host>` | 建立 Host 会话后核对格式、协议与 `requires`。需要连接密钥时设置 `DEVDESK_VERIFY_ACCESS_TOKEN` |

独立构建需要 SDK 制品、领域目录、Node 24、Python 及 `jsonschema`，Web 工具依赖从领域的 `web/package.json` 安装。CI 用这组输入为两个领域分别构建 ZIP。

在仓库中可用 `./scripts/release/package.sh sdk` 生成 `devdesk-domain-sdk-*.tar.gz`。以下示例在独立构建目录执行，假定其中已有 `plugins/ecommerce-outbound` 源码和 SDK 压缩包。软件开发包采用相同步骤。

```bash
mkdir -p sdk/domain
tar -xzf devdesk-domain-sdk-0.6.0.tar.gz -C sdk/domain --strip-components 1
export DEVDESK_SDK="$PWD/sdk/domain"
npm --prefix plugins/ecommerce-outbound/web install
npm --prefix plugins/ecommerce-outbound/web run lint
npm --prefix plugins/ecommerce-outbound/web run typecheck
node sdk/domain/cli/devdesk-domain.mjs check plugins/ecommerce-outbound
python3 plugins/ecommerce-outbound/build.py "$PWD/ecommerce-outbound.zip"
```

需要核对目标 Host 时，在同一目录调用 `node sdk/domain/cli/devdesk-domain.mjs verify plugins/ecommerce-outbound --url http://127.0.0.1:4317`，按实际监听地址替换 URL。安装和激活可以在「领域管理」完成。发布者生成 SDK 时需要 Host 和 Web 源码，领域作者使用解包后的制品即可。 [发布脚本](../../scripts/release/package.sh) · [运行指南](run-binary.md#领域工作台独立发行)

引用索引算法只保留一份实现，位于 `devdesk-domain`。内核现有的 Python 检查脚本改为调用它。Harness 扩展计划引用的 `scripts/check/configuration_usage.py --write` 保留等价入口。

## 11. 安装与执行边界

- 安装时 Host 校验包内容、配置闭包及权限。SDK 的静态检查可以提前发现构建和引用问题，Host 还会校验贡献的 `projection`、权限配置的访问模式和步骤工具授权与 Agent 能力的关系。
- `rework_policies` 由带结构化 `content_checks` 的评审结果驱动，经 `workflow.rework.preview` 预览。证据门禁拒绝会报告原因。未声明评审策略的流程可以使用 `workflow.step.rework`。
- 项目库基线为 v64。Feature 和 Task 是软件开发包声明的对象，打开 v63 及更早的项目库需要保留原库并另建项目。详见[运行指南](run-binary.md#数据与退出)。
