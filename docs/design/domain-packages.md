# 领域包与客户端扩展

DevDesk 0.6 分别发布 Host、Web Core、领域 SDK、软件开发 ZIP 和电商出库 ZIP。Host 从空领域启动，可在运行时安装所需的 ZIP。内核提供 Model、Harness、Sandbox、工作流与权限。工程扩展随 Host 装配，通过领域包的依赖声明启用。

## 构建与运行依赖

| 发布目标 | 源码位置 | 职责 |
|---|---|---|
| `host` | `crates/host/` 及其 Rust 依赖 | 持有数据和执行状态，安装、激活及运行领域包，提供 HTTP、JSON-RPC 和 SSE。可作为 API 服务独立启动 |
| `web` | 根目录 `web/` | Web Core 外壳及 `@devdesk/web-sdk`、`@devdesk/web-kit` 的浏览器运行时。Host 用 `--web-dir` 指定目录并提供静态文件 |
| `sdk` | `sdk/domain/` | 领域作者使用的 `@devdesk/domain-sdk`，包含 CLI、Schema、Host 能力快照、处理器引导、Web 类型与构建配置 |
| `software-development` | `plugins/software-development/` | 软件工程配置、处理器及页面，声明 Git 和测试扩展 |
| `ecommerce-outbound` | `plugins/ecommerce-outbound/` | 电商出库配置、处理器及页面，使用通用内核能力 |

```mermaid
flowchart TB
    subgraph Build["构建与发行"]
        HS["devdesk-host"] -->|"capabilities --print"| SDK["sdk · 领域 SDK"]
        WS["web · Web Core 源码"] -->|"生成 TypeScript 声明"| SDK
        SDK -->|"校验和打包"| SD["software-development.zip"]
        SDK -->|"校验和打包"| EC["ecommerce-outbound.zip"]
    end
    subgraph Run["安装与运行"]
        H["devdesk-host"]
        W["浏览器 · Web Core"]
        UI["活动领域页面"]
        Worker["活动领域 Worker"]
        H -->|"按 --web-dir 提供静态文件"| W
        W -->|"调用 RPC、订阅 SSE"| H
        W -->|"动态加载页面"| UI
        UI -->|"导入 Web SDK / Kit"| W
        H -->|"按需调用领域处理器"| Worker
    end
    SD -->|"安装、校验与激活"| H
    EC -->|"安装、校验与激活"| H
```

两个 ZIP 分别构建、安装和版本化。发布 SDK 时，Host 生成 `catalog.json`，Web 源码生成 `.d.ts`；这两类输入随 SDK 一起交付，领域作者可以用解包的 SDK 和自己的领域目录独立构建。领域页面打包时保留对共享 Web 模块的外部引用。部署领域 Web 工作台使用 Host、Web Core 和选定的 ZIP，SDK 用在开发端。 [发布脚本](../../scripts/release/package.sh) · [独立构建 CI](../../.github/workflows/domain-release.yml)

## ZIP 内容

| 内容 | 职责 |
|---|---|
| `manifest.json` | 包 ID、版本、格式与协议版本、依赖声明、文件 SHA-256，以及可选的扩展绑定、运行时或呈现目标 |
| `configurations/` | 不可变源定义和默认选择，以及实体 Schema、工作流绑定和引用索引 |
| `runtime/` | 可选 JavaScript 处理器、输入输出合同关联和运行辅助文件 |
| `ui/` | 可选客户端贡献声明与目标专属资产 |

格式由[领域包 Schema](../../schemas/domain-package.schema.json)、[对象定义](../../schemas/domain-entity-types.schema.json)和[客户端贡献](../../schemas/domain-contributions.schema.json)共同描述。软件开发包声明 Feature、Task 和仓库对象、工程扩展、交付证据及页面。电商出库包声明订单、销售单、发货单、签收凭证等对象和三个履约工作流，仅采用内核能力。见[软件开发清单](../../plugins/software-development/domain.json)和[电商出库使用流程](ecommerce-outbound.md)。

## 依赖与协商

领域包使用清单格式 2、`domain_protocol` 2，并在 `requires` 中声明依赖：最低 Host 版本 `host`、调用的平台处理器 `handlers`、需要的扩展组 `extensions`，以及可选的 RPC `rpc`。`GET /capabilities` 以同样的名字列出本 Host 提供的全部内容：`package_format`、`domain_protocol`、`platform_handlers`、`core_inputs`、`extensions`、`rpc`。`core_inputs` 是每个包都能用的内核输入；`extensions` 的每一项是一个扩展组，带自己的 `handlers`、`core_inputs` 与 `hooks`。构建工具从包的实际引用推导 `handlers`。

安装时先核对格式与协议，再逐项核对依赖。失败时错误指明缺什么：

| 错误码 | 含义 |
|---|---|
| `domain_protocol_unsupported` | 包的格式或协议版本不是本 Host 接受的版本 |
| `host_version_unsupported` | 包要求的最低 Host 版本高于当前版本 |
| `handler_unsupported` | 本 Host 没有列出的平台处理器，或处理器声明了能力目录里没有的内核输入 |
| `extension_unavailable` | 本 Host 没有列出的扩展组；或包使用了某个扩展组提供的工具、内核输入、钩子与资源，却没有声明依赖该组 |
| `rpc_unsupported` | 本 Host 没有列出的 RPC |

浏览器另按呈现目标协商。两个领域目前都声明 `web.react`、`sdk: 1` 和 `kit: "0.6"`。Web Core 从活动贡献目录解析绑定，再从 Host 的 `/domain-assets/{epoch}/{digest}/…` 动态导入页面及样式。领域页面模块加载失败或超过 12 秒时，页面提示原因并提供重新载入当前地址的入口。前端版本不匹配时工作台仍可管理领域。 [Web SDK 契约](web-sdk.md#3-清单声明) · [页面加载](../../web/src/core/DomainWorkbench.tsx)

Git、GitHub 与测试属于扩展组 `engineering.git/1` 和 `engineering.tests/1`。只有声明依赖的包才能发布这些处理器上的工具定义、把处理器列为交付的生产者、声明该组的内核输入（Git 组为 `engineering.git.head` 与 `engineering.git.snapshot`），或在清单的 `extensions` 下把处理器绑定到该组的钩子。内核输入以能力目录中的名称书写，名称带着提供它的扩展组。Git 组提供 `worktree_branch` 和 `pull_request_creation` 钩子。测试组提供 `test_discovery` 钩子、`reporters` 和 `authoring_guidance` 资源集合。软件开发包的 `authoring_guidance.independent_red` 在指定 Agent 为独立 Red 提供测试配方时作为自检指导随任务发送。 [工程扩展描述符](../../crates/engineering/src/lib.rs)

处理器在 `core` 中声明一个内核输入，内核在调用前准备好数据，放进请求的 `core` 字段。每个包都能用的内核输入列在 `/capabilities` 的 `core_inputs`，目前是 `domain.entities`：处理器用 `entities` 选择要读取的对象类型和数量上限（`types`、`max_items`，默认 100，最多 200），类型必须由本包声明。内核返回该项目中这些类型的对象，每条带有与 `query.domain.entities` 相同的 `workflow` 摘要；超过数量上限或总大小超过 512 KiB 时停止，并用 `truncated` 说明有对象没有给出。扩展组的内核输入随组发布，例如 `engineering.git.head`、`engineering.git.snapshot`，包需要先声明依赖该组。

工具定义按归属发布。内核目录 `kernel/core` 发布内核处理器的工具定义（`builtin-` 前缀），对所有项目可用；工程扩展目录 `kernel/engineering` 发布工程处理器的工具定义（`engineering-` 前缀），领域包声明了对应扩展组时，Host 才在项目的配置目录里提供它们。领域包只发布两类工具定义：自己的工具，以及采用关系。采用内核或工程的工具时 `implementation` 为 `platform`，处理器须在本 Host 的能力目录里，并列入 `requires.handlers`；引用工程工具而没有声明它所在的扩展组，安装时返回 `extension_unavailable` 并指明该组。领域自己的工具 `implementation` 为 `domain`：名称在包的命名空间下，`handler` 指向包内注册的处理器，输入 Schema 就是处理器的输入。它既可以作为工作流的工具执行器步骤（参数按处理器的输入绑定），也可以被 Capability 采用后由 Agent 直接调用：调用名是 `devdesk_` 加上把点换成下划线的工具名，经与平台只读工具相同的准入，由领域处理器在沙箱里执行。领域工具在 Agent 的冻结工具锁里单独成一类，既不算内核工具，也不算接入工具。基线中唯一的入口 `domain.read` 及其固定的 `{handler, input}` 参数已移除。

工作流可以用 `operation_evidence` 为自己的操作声明证据门禁。合同的 `checks` 以被守护的操作为键：工具的 `qualified_name`，或 `$completion`。工具步骤执行前和工作流完成前，内核把 `{contract, operation, context, facts}` 交给合同的 `verifier`（本包注册的处理器），验证器返回 `{allowed, reason}`。拒绝时工具不执行、流程不完成，原因保留在步骤上。`facts` 是合同 `sources` 列出的步骤产物，每条由内核封存并绑定产生它的步骤执行；条目的形状由内核的 `EvidenceFact` 定义，包在验证器的输入 Schema 里描述同一形状。标注了 `platform_operation` 或 `human_confirmation` 的来源，内核同时核对对应的平台调用或人工确认记录。`context` 声明验证器需要的字段及其来源：`owner` 是工作归属对象，`input` 是工作流输入（带 `port`），`arguments` 是被守护操作的参数，`platform` 是内核对该操作的了解，目前只有仓库交付合同从中取得来源分支与目标；字段可以用 JSON `pointer` 取值。验证器的回答按事实的摘要记录，事实不变时再次尝试直接沿用，不重复询问。软件开发的 `git.delivery` 合同按同一规则书写，只是它的 `platform` 来源和子流程核对仍在内核的工程部分里。

工作流的输入可以声明提供者：输入端口上写 `provided_by`，取值为扩展组，例如 `engineering.tests/1`。启动时内核只为声明了提供者的输入自动取值。提供者必须是该扩展组登记提供的输入（`GET /capabilities` 里每个扩展组的 `provided_inputs`），否则发布工作流时返回 `invalid_configuration`；项目所属的领域包必须声明依赖该组，否则启动时返回 `extension_unavailable`。调用方不能用别的值覆盖内核提供的输入。目前唯一的提供者是测试组的 `test_configuration`，取值为项目选定的测试配置或识别出的配置。输入的名字本身不再触发任何自动填充。

## 安装、激活和版本

安装核对清单、逐文件摘要、引用和包定义。「领域管理」支持多选 ZIP 并逐个导入，失败项按文件显示。用户可在 Host 运行时显式激活已安装的包。活动目录记录包 ID、摘要和活动代次，整个工作台共享一个活动领域。切换更新代次，客户端重新发现贡献。「领域管理」的「卸载」调用 `domain.deactivate`，停止当前领域并保留安装记录和 ZIP，可随后重新激活。切换与停用检查在途工作流和待核对的仓库操作。已移除项目搁置的仓库接入核对可在重新打开项目后继续。

取消请求已生效、所有执行与核对任务均已停止时，流程为「需要核对」的历史记录可以随项目保留，领域仍可正常卸载或切换。重新激活后，可在原步骤查看回执并点击「核对执行结果」检查原操作。核对保留取消状态，且不会重试或恢复调度。

「删除」默认适用于当前未激活的版本，确认后调用 `domain.uninstall` 移除 Host 中的包记录和 ZIP 数据。已有客户端也可通过该 RPC 删除活动包，Host 默认会拒绝仍有工作流正在执行的领域。排队、阻塞、等待输入或审批，以及执行已停下的暂停流程均可通过该 RPC 移除包。项目活动导致的 `domain_busy` 会显示项目名称。

每个版本的「删除」按钮后有独立的「强制」复选框。勾选后，该行的激活、卸载和删除会跳过项目活动检查，并可在确认后直接删除活动包。操作仍核对活动代次和适用的包校验。强制操作保留项目数据、工作流修订和仓库操作记录，工作流保留原状态。重新激活或重新导入同一领域包后可继续打开原项目。

核心工作台读取核心配置与未绑定领域的项目。领域工作台携带活动 `domain_epoch`，读取当前包的源修订和同领域的项目目录。项目归属使用清单中的领域 ID。打开 GitHub 仓库时按领域 ID、仓库和主分支复用项目，包括曾被移除但保留数据的项目。同一领域的各版本共享项目、对象和历史记录。项目登记保留原包摘要及领域身份，卸载后仍可恢复归属。旧登记可从已登记的外部数据目录恢复领域身份，也可通过导入原 ZIP 恢复。无扩展组的同领域更新，在原运行文件、处理器、对象结构及已有源文件保持一致时，可以在流程尚未结束时更新界面并追加源修订。

项目的接入信息对内核不透明。`domain.project.create` 带 `connection` 时，活动包的 `project_connection` 处理器解析它，返回的结果原样保存为项目的 `connection`，领域页面从 `query.workspace` 读回。只有声明了 `engineering.git/1` 的包，内核的工程部分才从接入信息里读出仓库与主分支，据此登记仓库、复用或接管 GitHub 项目；工程适配器负责与仓库交互。`domain.project.remove` 对任何领域项目可用，项目里有在途的领域工作流或待核对的仓库操作时拒绝。项目库版本为 64。v63 及更早的项目库须归档并重建，新版继续读取 v64 中冻结的工作流和对象记录。

选定项目之前即可读取包内修订。项目建立时采用包内源定义，执行使用冻结的源修订和交付约束。仅供领域对象工作流使用的源定义由对象入口调用，日常配置目录只列出可选配置。软件开发的 Repository Preflight 属于仓库对象入口。更新 ZIP 使用新版本；同 ID、同版本的不同内容会被拒绝。兼容格式与协议下的版本回切由发布验收用例检验。

包内 Role 和用户在领域工作台创建的 Role 新修订都按领域显示。旧 Host 发布到全局库的包内 Role 副本仍可由所属领域工作台读取。

从旧数据集接回的项目库可能带有历史执行所引用的全局配置修订。领域工作台的当前目录以 Host 和活动包的定义为准，这些旧副本按历史修订读取。项目级配置仍按自身作用域显示。

Host 默认使用 `./data` 作为数据父目录。Core 在 `data/core` 保存领域登记库、全局配置和讨论库、凭据、共享缓存以及 Core 项目。每个领域默认将项目库、仓库、执行记录和产物写到 `data/<领域 ID>/projects/<project-id>`，同一领域的不同包版本使用同一目录。

领域工作台可通过 `DomainStorageSection` 在「设置 → 数据与运行」显示生效目录。留空使用 Host 数据父目录，填写其他父目录时也会按领域 ID 分配子目录。Host 校验子目录归属，拒绝把 Core、领域或项目自身目录当作父目录。每个项目在创建时绑定实际位置。保存设置、激活及启动时会接回归属相符且兼容的项目，保留 ID 和项目锁。更换目录后，新项目写入新位置，仍在原位置的项目继续使用已登记的路径。

## 运行端与前端

建议每个领域随包发布自己的 Role、Capability、Agent、Workflow、Delivery、Spec 和 Standard，并在工作台提供 Agent 角色讨论。这是一项设计约定。空领域使用内置的 DevDesk 管理员和基础维护标准，工作台可从「流程与规范」运行一个独立的基础测试。该流程由 Rust 调度，调用内核的 `materials.capture` 生成回执并等待人工确认，无需模型凭据。领域项目的配置选项来自领域与项目目录，基础自检专用定义由空领域工作台提供。 [内置基础测试流程](../../kernel/core/workflows/builtin-devdesk-workflow-smoke-v1.json)

独立 Host 可以同时配置同一领域数据目录，各自使用自己的全局设置和凭据。项目库的独占锁由打开项目的 Host 持有。目录加载会跳过其他 Host 正在使用的项目，其他项目可照常打开。同一个 Host 支持多个 Web 前端同时操作它管理的项目。

保存外部领域数据目录或启动已有配置的 Host 时，会扫描目录中的项目库。通过数据协议、项目 ID 和本地仓库路径校验的未登记项目，用原 ID 加入当前 Host 的项目列表。当前 Host 已移除的项目保持隐藏。再次保存目录可以重试接入此前被占用的项目。

「打开 GitHub 项目」按仓库和主分支匹配已登记项目。如果没有可复用的登记，会在当前领域数据目录的 `projects/<project-id>` 中查找可兼容的旧项目数据库。将完整项目目录拷回原路径后可保留原项目 ID、仓库和历史。遇到多个匹配目录或仓库路径不符时，Host 提示核对目录。

领域包的运行入口是纯模块，只导出处理器表：`export const handlers = { "<包>.<处理器>": (input, core) => 结果 }`，自身不读写标准输入输出。容器里运行的是内核的引导模块：它读取请求、加载入口、按名称调用处理器并写回结果，激活时的握手也由它应答，所以入口导出的处理器必须与清单一致。处理器拒绝或失败时抛出 Error；带 `code` 属性（小写字母、数字、下划线）的错误连同信息由 Host 以 `domain_handler_rejected` 返回调用方，`data.context` 里是处理器的代码。没有代码的错误记为 `handler_failed`。入口、引导模块和传输本身的问题记为 `domain_worker_failed`。Host 在调用前后按处理器声明的 Schema 验证输入与返回值。验证器的拒绝不是错误，仍是正常结果。

沙箱边界写在 `GET /capabilities` 的 `worker` 里，领域作者可以直接读到：没有网络，文件系统只读且只挂载引导模块与入口，内存 128 MiB、1 CPU、48 个进程，宿主侧 15 秒，入口是单个文件，不能有本地 import 和 npm 依赖。Host 负责持久化、调度与外部操作的授权，工程适配器执行 Git 操作。

呈现目标声明 `renderer`、它所用的 Web SDK 主版本 `sdk`，以及使用组件套件时对应的 Web Core 版本 `kit`（`major.minor`）。Web Core 只加载 `sdk` 与自身一致、且 `kit` 与自身版本一致的目标，否则提示领域包与 Web Core 版本不兼容。绑定可以用 `home: true` 标记进入领域时打开的首页。Web Core 使用 `web.react` SDK 1 将活动包的 ES 模块装进同一 React 树。组件获取当前项目、导航、RPC 和订阅上下文。领域页共用布局和主题，以包提供的样式表扩展。执行脚本与核心前端共用浏览器上下文，前端资源请求需要匹配当前包摘要和代次。

非浏览器客户端通过 `query.domain.active` 和 `/domain-events` 读取相同代次及贡献目录。它可以用通用动作、字段和数据查询自行呈现，也可以实现包声明的专属呈现目标。项目操作与事件订阅使用相同的作用域规则。原生客户端无需加载 Web 资产。

开发包时使用[内核 SDK 契约](kernel-sdk.md)和[Web SDK 契约](web-sdk.md)。协议示例见[RPC 参考](reference/rpc.md)，安装与兼容矩阵见[运行指南](run-binary.md)，跨端制品验收见[测试索引](../../tests/README.md)。
