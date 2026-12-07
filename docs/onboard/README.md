# DevDesk 领域开发者上手指南

本指南面向准备实现新领域的开发者。先用发行版 SDK 做一个可安装的 ZIP，验证处理器和浏览器页面，再按业务逐步加入对象、工作流和 Agent。示例使用 DevDesk 0.6 的清单格式 2、领域协议 2、Web SDK 主版本 1 和 Web Kit 0.6。

## 1. 从哪里扩展

**领域**是一套围绕某种业务发布的规则和界面，例如电商出库。**项目**是领域内的数据、配置和执行边界，例如一家店铺。**领域对象**是项目内由类型和 JSON Schema 定义的记录，例如订单和发货单。领域 ID 决定项目归属，同一领域的兼容包版本使用同一项目目录。

| 组件 | 职责 | 开发者的入口 |
|---|---|---|
| Host 与通用内核 | 管理项目、对象、配置、工作流、调度、会话、权限、产物和历史，提供 HTTP、JSON-RPC 与 SSE | 通过已公开的 RPC 和平台工具读写业务状态 |
| 领域 ZIP | 发布源定义与默认配置，可附带领域对象、JS 处理器及客户端贡献 | 在自己的 `domain.json`、`catalog/`、`runtime/` 和 `ui/` 实现业务 |
| 内置扩展组 | Git、GitHub、工作树和测试等工程能力由 Host 装配 | 有对应依赖才声明 `engineering.git/1` 或 `engineering.tests/1`，并采用该组发布的工具 |
| Web Core | 提供认证、路由、侧栏、项目选择和共享 React 运行时 | 以 `DomainLayout` 挂载领域页面，用 `useDomain()` 获取请求和项目上下文 |
| 领域 SDK | 提供 `devdesk-domain`、Schema、Host 能力快照、引导模块、Web 类型和构建配置 | 在开发机或 CI 校验源码并构建 ZIP |

```mermaid
flowchart LR
  Source["领域源码"] --> SDK["领域 SDK 校验并打包"]
  SDK --> ZIP["领域 ZIP"]
  ZIP --> Host["Host 安装、激活与调度"]
  Host --> Worker["受限 Worker 处理领域规则"]
  Host --> Web["Web Core 加载活动领域页面"]
  Web -->|RPC 与 SSE| Host
  Native["其他客户端"] -->|RPC 与 SSE| Host
```

部署浏览器工作台使用 **Host、Web Core、选定的领域 ZIP**。开发端使用 **领域 SDK 和领域源码**。页面编译时使用 SDK 内的 TypeScript 声明，浏览器运行时从 Web Core 加载 `/assets/devdesk-ui.mjs` 和 `/assets/devdesk-kit.mjs`。 [制品依赖图](../design/domain-packages.md#构建与运行依赖) · [Web SDK 契约](../design/web-sdk.md)

### 配置怎样进入一次执行

| 概念 | 领域中如何使用 |
|---|---|
| Role、Capability、Agent | Role 声明职责。Capability 组合 Model、Harness、Skill 和允许采用的工具。Agent 把 Role 与 Capability 绑定起来 |
| Workflow、Step | Workflow 声明有依赖的步骤、输入输出端口及调度规则。步骤可以执行 Agent、工具、子流程或控制动作。调度可使用 `manual`、`rust`，满足编排能力时可使用 `agent` |
| Delivery、Spec、Standard | Delivery 定义产物格式和允许的来源，Spec 定义内容检查，Standard 固定入口 Workflow 及其规范依赖 |
| Harness、Sandbox、Permission | Harness 管理模型程序和会话协议，Sandbox 定义运行环境，Permission 及绑定约束进程与工具访问 |
| 对象、交付和证据 | 领域为对象声明关系和可启动的 Workflow。执行冻结对象输入，完成时以已接纳的产物提交交付对象。需要业务门禁时声明 `operation_evidence` |

源定义由 `identity:revision` 引用。修改已发布源时创建新修订并显式采用。启动时 Host 固定本次使用的源、输入和运行绑定，历史执行继续读取原修订。项目库存放业务事实和执行状态，活动目录由当前包、内核和项目自己发布的配置组成。 [配置与冻结](../design/configuration.md) · [工作流与确认](../design/workflow.md)

### 选择合适的扩展点

| 需要解决的问题 | 推荐入口 |
|---|---|
| 建立业务对象和项目内关系 | 在包内注册对象类型和关系，页面使用 `domain.entity.put`、`query.domain.entity` 或 `query.domain.entities` |
| 执行可复验的计算、解析或门禁 | 在 `runtime.handlers` 声明输入和输出 Schema，在 Worker 的 `handlers` 表实现逻辑 |
| 在流程或 Agent 中采用自己的处理器 | 发布 `implementation: "domain"` 的 Tool，匹配包内 `handler`，由步骤的 `tool_ref` 或 Capability 的 `tools` 采用 |
| 查询项目对象、指定仓库事实或运行测试 | 采用 Host 能力目录中的内核输入及平台工具，按需声明扩展组和权限 |
| 连接企业 HTTP 或 MCP 服务 | 走受管接入，配置来源、账户、项目绑定和实际授权 |
| 增加侧栏、业务页或其他客户端投影 | 声明贡献及呈现绑定。Web 页面使用共享 SDK，通用客户端按贡献目录读取声明式投影 |

Worker 由 Host 放入只读、禁网的 Docker 沙箱，仅挂载入口与引导模块。入口使用单个 ES 模块，导出处理器表。Host 负责真实业务写入、外部操作和授权，Worker 从声明允许的 `core` 输入读取数据。Web 贡献与 Web Core 同源执行，安装的 Web 代码应来自可信来源。 [处理器与扩展合同](../design/kernel-sdk.md) · [外部接入](../design/reference/integrations.md)

## 2. 构建并调用第一个领域包

准备同一发行版本的 Host、Web Core 和领域 SDK。示例使用 Node 24 和 Python 3.12，Schema 校验依赖 `jsonschema`。运行示例需要 Host 所在机器的 Docker Engine 和固定 Worker 镜像。本练习使用新数据目录，无需模型、GitHub 账户或仓库。已有工程源码时，可通过仓库的 `scripts/release/package.sh` 生成这些制品。 [发行和启动](../design/run-binary.md#领域工作台独立发行) · [发布脚本](../../scripts/release/package.sh)

### 初始化工作目录

在一个新目录执行以下命令。将 SDK 压缩包路径替换为实际位置。后续构建命令都在这个目录执行。

```bash
mkdir -p sdk/domain plugins
tar -xzf /path/to/devdesk-domain-sdk-0.6.0.tar.gz \
  -C sdk/domain --strip-components 1
export DEVDESK_SDK="$PWD/sdk/domain"
python3 -m venv .venv
. .venv/bin/activate
python -m pip install 'jsonschema==4.26.0'
export DEVDESK_PYTHON="$PWD/.venv/bin/python"

domain_cli() { node "$DEVDESK_SDK/cli/devdesk-domain.mjs" "$@"; }
export DEMO_DOMAIN="$PWD/plugins/onboard-demo"
domain_cli init onboard-demo "$DEMO_DOMAIN"
domain_cli check "$DEMO_DOMAIN"
domain_cli build "$DEMO_DOMAIN" --out "$PWD/onboard-demo-0.1.0.zip"
```

`init` 创建 `domain.json` 和 `runtime/worker.mjs`。它声明 `onboard-demo.ping`，接收空对象并返回 `{"pong":"onboard-demo.ping"}`。可先用发行 SDK 自带的引导模块检查入口和返回值。

```bash
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"invoke","params":{"handler":"onboard-demo.ping","input":{}}}' |
  node "$DEVDESK_SDK/worker/bootstrap.mjs" "$DEMO_DOMAIN/runtime/worker.mjs"
```

`check` 使用 SDK 校验格式、Schema、引用索引和能力声明。`build` 重新校验并生成 ZIP，写出清单、每个文件的 SHA-256 和从引用推导的平台处理器依赖。`--out` 接收 ZIP 文件路径。Host 安装时还会验证包资源和配置闭包，激活时检查声明与 Worker 实际导出。 [CLI 实现](../../sdk/domain/cli/devdesk-domain.mjs)

### 用本地 Host 安装和验证

在另一终端启动 Host，使用你刚创建的目录作为开发区，并将二进制及 Web Core 路径换成实际解压位置。

```bash
cd /path/to/your/development-directory
/path/to/devdesk-host --data "$PWD/dev-data" \
  --web-dir /path/to/devdesk-core-web-0.6.0 --port 4317
```

这里的 `dev-data` 是数据父目录。Core 使用 `dev-data/core`，激活示例领域后，它的项目数据使用 `dev-data/onboard-demo`。包的不同版本沿用同一领域目录。

回到构建终端，先验证目标 Host 能力，再使用它提供的固定镜像引用准备 Docker Worker。以下命令使用默认的本机连接。连接需要密钥的 Host 时，CLI 从 `DEVDESK_VERIFY_ACCESS_TOKEN` 读取密钥，客户端在会话请求中传入密钥。 [远程连接](../design/run-binary.md#远程连接)

```bash
export DEMO_HOST_URL="http://127.0.0.1:4317"
domain_cli verify "$DEMO_DOMAIN" --url "$DEMO_HOST_URL"

cookie_file="$(mktemp)"
curl -fsS -c "$cookie_file" -H 'Content-Type: application/json' \
  -d '{}' "$DEMO_HOST_URL/session" >/dev/null
worker_image="$(curl -fsS -b "$cookie_file" "$DEMO_HOST_URL/capabilities" |
  python -c 'import json, sys; print(json.load(sys.stdin)["worker"]["image"])')"
rm -f "$cookie_file"
docker image inspect "$worker_image" >/dev/null 2>&1 || docker pull "$worker_image"
```

在浏览器打开 Host 地址，进入「领域管理」，选择 `onboard-demo-0.1.0.zip` 并点击「导入」，随后激活。选择器也支持一次导入多个 ZIP，激活仍是单独操作。这个版本只包含处理器，可通过下面的客户端请求验证已激活的包。

```bash
node --input-type=module <<'JS'
const base = process.env.DEMO_HOST_URL;
const session = await fetch(new URL("/session", base), {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: "{}",
});
if (!session.ok) throw new Error("Session failed: " + session.status);
const cookie = session.headers.get("set-cookie").split(";", 1)[0];
async function rpc(method, params = {}) {
  const response = await fetch(new URL("/rpc", base), {
    method: "POST",
    headers: { "content-type": "application/json", cookie },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
  });
  if (!response.ok) throw new Error("HTTP " + response.status);
  const reply = await response.json();
  if (reply.error) throw new Error(JSON.stringify(reply.error));
  return reply.result;
}
const { active, epoch } = await rpc("query.domain.active");
if (active?.id !== "onboard-demo") throw new Error("Activate onboard-demo first");
const reply = await rpc("query.domain.invoke", {
  epoch, handler: "onboard-demo.ping", input: {},
});
if (reply.pong !== "onboard-demo.ping") throw new Error(JSON.stringify(reply));
console.log(reply);
JS
```

应看到 `{ pong: 'onboard-demo.ping' }`。这里验证了 Host 认证、活动代次、Docker Worker、处理器 Schema 和实际 RPC 回执。 `verify` 的通过只说明目标 Host 声明了包所需的能力。 [RPC 与 SSE 合同](../design/reference/rpc.md)

## 3. 给同一个包加一个 Web 页面

保留已有处理器。在 `$DEMO_DOMAIN/domain.json` 顶层加入以下 `exclude`、`ui`，并把 `version` 改为 `0.1.1`。同一 ID 和版本已安装时，Host 要求内容摘要一致。新版本可以和旧版本一起安装。

```json
{
  "version": "0.1.1",
  "exclude": ["web"],
  "ui": {
    "contributions": "ui/contributions.json",
    "targets": [{
      "renderer": "web.react",
      "sdk": 1,
      "kit": "0.6",
      "bindings": [{
        "contribution": "onboard-demo.home",
        "entry": "ui/web/workbench.mjs",
        "export": "Home",
        "home": true
      }]
    }]
  }
}
```

在领域目录下创建 `ui/contributions.json`、`web/entry.tsx`、`web/vite.config.mjs` 和 `web/tsconfig.json`。

**`ui/contributions.json`**

```json
[
  {
    "id": "onboard-demo.home",
    "kind": "page",
    "context": "global",
    "title": "Onboard Demo",
    "query": "onboard-demo.ping",
    "fields": [{ "key": "pong", "label": "处理器回执" }]
  }
]
```

**`web/entry.tsx`**

```tsx
import { ActionButton, DomainLayout, useDomain, useState } from "@devdesk/web-sdk";

export function Home() {
  const { invoke } = useDomain();
  const [message, setMessage] = useState("");
  return (
    <DomainLayout navigation={null}>
      <main>
        <h1>Onboard Demo</h1>
        <ActionButton type="button" onClick={async () => {
          try {
            const reply = await invoke("onboard-demo.ping", {});
            setMessage(JSON.stringify(reply));
          } catch (error) {
            setMessage(String(error));
          }
        }}>
          调用处理器
        </ActionButton>
        <p role="status">{message}</p>
      </main>
    </DomainLayout>
  );
}
```

**`web/vite.config.mjs`**

```js
import { resolve } from "node:path";
import { createDomainConfig } from "../../../sdk/domain/vite.mjs";

export default createDomainConfig({
  entry: resolve(import.meta.dirname, "entry.tsx"),
  outDir: resolve(import.meta.dirname, "../ui/web"),
});
```

**`web/tsconfig.json`**

```json
{
  "extends": "../../../sdk/domain/tsconfig.web.json",
  "compilerOptions": {
    "baseUrl": ".",
    "paths": {
      "@devdesk/web-sdk": ["../../../sdk/domain/web/sdk/domain-sdk.d.ts"],
      "@devdesk/web-kit": ["../../../sdk/domain/web/kit/kit-main.d.ts"],
      "react": ["./node_modules/@types/react"],
      "react/*": ["./node_modules/@types/react/*"],
      "react-dom/*": ["./node_modules/@types/react-dom/*"]
    }
  },
  "include": ["entry.tsx"]
}
```

安装前端开发依赖，完成类型检查和生产构建，再把页面和处理器一起打包。

```bash
(
  cd "$DEMO_DOMAIN/web"
  npm init -y
  npm pkg set type=module scripts.build="vite build" \
    scripts.typecheck="tsc --noEmit -p tsconfig.json"
  npm install 'react@^19' 'react-dom@^19'
  npm install -D 'vite@^7' 'typescript@~5.9' '@types/react@^19' '@types/react-dom@^19'
  npm run typecheck
  npm run build
)
domain_cli check "$DEMO_DOMAIN"
domain_cli verify "$DEMO_DOMAIN" --url "$DEMO_HOST_URL"
domain_cli build "$DEMO_DOMAIN" --out "$PWD/onboard-demo-0.1.1.zip"
```

在同一个 Host 导入并激活 `0.1.1`。应自动打开「Onboard Demo」，点击「调用处理器」会显示 JSON 回执。Vite 会把 React 和共享运行时保留为外部依赖，将领域代码生成到 `ui/web/`。该输出目录会在每次构建时清空，因此 CSS 源文件宜另存并随构建复制，或用 `--asset 目录:包内路径` 纳入 ZIP。CSS 类使用在清单声明的领域前缀。 [领域 Vite 配置](../../sdk/domain/vite.mjs) · [实际电商入口](../../plugins/ecommerce-outbound/web/entry.tsx)

## 4. 从示例走向业务领域

| 在源目录维护 | 在 ZIP 中发布 |
|---|---|
| `domain.json` 中的版本、依赖、处理器、对象类型路径和呈现绑定 | SDK 生成 `manifest.json`，附上格式、协议与文件摘要 |
| `catalog/manifest.json` 登记的源及 `catalog/defaults.json` | SDK 转为 `configurations/` 下的源、默认值和引用索引 |
| `runtime/worker.mjs`、`ui/contributions.json` 与 Web 构建产物 | 处理器和贡献按包内路径发布。用 `exclude` 排除 Web 源码等构建输入 |

1. **定义目录。** 在 `catalog/manifest.json` 按类型登记源文件，编写 `catalog/defaults.json`。例如用 `role_agent_bindings` 把确切 Role 修订绑定到 Agent 修订，让工作或项目绑定优先、包默认补齐。使用包命名空间，如 `onboard-demo.role-inspector:1`。启用仓库内的引用索引时，用 `domain_cli check "$DEMO_DOMAIN" --write` 刷新。 [实际电商目录](../../plugins/ecommerce-outbound/catalog/manifest.json) · [默认绑定](../../plugins/ecommerce-outbound/catalog/defaults.json)
2. **定义对象、流程和交付。** 在 `domain.json` 注册对象 Schema 和关系，把对象输入及交付端口映射到确切 Workflow 修订。用 `domain.project.create` 创建隔离项目，用 `domain.entity.put` 登记对象，再以项目、对象、原修订和 `workflow_ref` 启动执行。核对步骤结果、人工确认、`domain_submission.entities` 和对象关系。 [电商对象类型](../../plugins/ecommerce-outbound/entity-types/outbound.json) · [下单流程](../../plugins/ecommerce-outbound/catalog/workflows/ecommerce-outbound.workflow-order-placement-v2.json)
3. **按需接入 Agent 和外部能力。** 本地先用 Rust 调度和可复验步骤核对业务输入输出，再准备真实模型、Harness、Sandbox 和权限。需要 Git 或测试时参考软件开发包的依赖声明。连接企业服务可配置 HTTP 或 MCP 接入。 [软件开发清单](../../plugins/software-development/domain.json) · [模型与 Harness](../design/reference/integrations.md#harness-与模型服务)
4. **接入共享工作台。** 业务页放在侧栏上部，通用页依次建议提供「角色讨论」「流程与规范」「角色与代理」「基础组件」「历史记录」「设置」。领域发布自己的 Role、Capability、Agent、Workflow、Delivery、Spec、Standard 并提供讨论页是软约定。使用 Kit 的 `RoleConversation`、`ConfigurationPage`、`AgentCatalog` 和 `CallHistory` 时，传入 `useDomain()` 的请求和当前项目。Workflow 默认显示列表，带 `workflow_id` 的链接打开指定修订。 [电商通用页实现](../../plugins/ecommerce-outbound/web/src/OutboundWorkbench.tsx)
5. **支持其他客户端。** 对需要通用渲染的页面声明 `projection: true`、项目上下文、公开查询及字段。客户端通过 `query.domain.active` 发现贡献和当前 `epoch`，通过 `query.domain.contribution` 读取该项目的投影，并监听 `/domain-events` 重新发现活动领域。 [贡献 Schema](../../schemas/domain-contributions.schema.json) · [协议参考](../design/reference/rpc.md#领域包接口)

领域 Web 页面用 `project.select` 和 `navigate` 切换项目或贡献，用 `route` 管理自己的查询参数。SDK 为配置、请求和事件提供 `domain_epoch`，领域 RPC（如 `domain.workflow.start`）则显式传 `epoch`。若处理器声明 `core: "domain.entities"`，使用 `request("query.domain.invoke", { epoch, project_id: project.id, handler, input })` 传入项目。清理页面卸载时的自有订阅和计时器。业务写入保留原修订及 `command_id`，同一操作重试用原命令身份核对结果。 [领域上下文](../design/web-sdk.md#4-契约条目) · [并发与重试](../design/data-and-recovery.md)

## 5. 调试和发布

| 可见问题 | 优先验证 |
|---|---|
| `check` 报无法找到源或索引过期 | 第一个缺失的确切修订、所属命名空间、登记文件和扩展组。刷新已声明的引用索引后重新检查 |
| ZIP 通过构建但激活失败 | `verify` 核对目标 Host 的能力。检查固定 Docker 镜像、入口路径、`handlers` 与清单握手，以及处理器错误码 |
| 浏览器没有加载新页面 | 核对活动包 ID、版本、摘要及代次，检查 `renderer`、`sdk`、`kit`、贡献、导出名和资产路径，查看浏览器 Console 和 Network |
| 请求返回 `domain_epoch_conflict` | 重新获取活动目录和当前项目，依据新代次重新读取。核对目标对象和准备提交的原修订 |
| 流程停住或未产生交付对象 | 用项目 ID、执行 ID、步骤 ID 定位历史，分别核对等待输入、人工确认、证据门禁、权限和实际产物。经确认再重试或返工 |
| Agent 打不开或工具不可用 | 检查采用的 Agent/Capability 修订、模型服务凭据、Harness 及 Sandbox 是否准备完成，以及该执行冻结的权限和工具 |

日常调试循环为 **改源 → 检查 → 重建 Web 资产和 ZIP → 导入 → 激活 → 用独立项目回归**。工作台的「卸载」会停用活动领域并保留 ZIP，「删除」会移除未激活的安装包并保留项目。发布使用新版本号。要替换本地同版本测试 ZIP，先结束在途工作，再卸载和删除旧测试包。需要并行调试时让各 Host 使用自己的数据集。 [安装与版本](../design/domain-packages.md#安装激活和版本) · [运行排查](../design/run-binary.md#按症状排查)

Host 接受的 ZIP 最多 2 MiB，解压后最多 8 MiB，条目数最多 512。发布前先用发行 SDK 从独立目录构建，再在目标 Host/Web Core 上实际安装、激活并走通主要业务路径。核对 ZIP 摘要、权限和门禁、项目作用域、历史读取，以及切换版本后的恢复。把本地规则校验、真实 Worker 测试和真实模型或外部服务验收分别记录。 [包格式与限制](../design/kernel-sdk.md#3-包格式) · [领域制品验收](../../tests/README.md#领域制品验收) · [安全与凭据](../design/security.md) · [代码手册](../crates/README.md)
